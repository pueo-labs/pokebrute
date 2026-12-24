//! The plans of hunts, and how the finds of their workers come home.
//!
//! ```text
//! hunts/hunt-ID/plan.json     what each worker of a hunt will play
//! hunts/hunt-ID/settled.json  which workers' folders are accounted for
//! ```
//!
//! A plan is on disk before anything is played, and the same plan played
//! again meets the same encounters. Each worker of a hunt with several plays
//! in a branch, a session of its own beside the player's. `settle` brings
//! what a branch found into the player's session, reads it back there, and
//! only then removes the branch. It holds the branch's writer lock from its
//! first look to the last, so no worker can add a find in between.
//!
//! A session settles only the branches that its own plans name. The plan says
//! where the session was, so that a moved session still finds them and a copy
//! of one leaves them alone.

use super::{
    Claimed, Session, branches_for,
    checkpoint::{self, Origin, Receipt},
    claim, durable, evidence,
    finds::{self, Find, Kept, MAX_RECORD, SCHEMA},
    read_manifest,
    store::{publish, unique_name},
};
use crate::{
    Result,
    game::{self, Game},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const HUNTS: &str = "hunts";
const PLAN: &str = "plan.json";
const SETTLED: &str = "settled.json";

/// One worker of a hunt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seat {
    /// Frames it waits before its first step.
    pub wait: u32,
    /// The folder of its branch, beside the player's session. Empty for one
    /// worker alone, which plays in the session itself.
    pub branch: String,
}

/// Everything that decides what a hunt meets, on disk before any of it is
/// played. The same plan played again meets the same encounters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema_version: u32,
    pub id: String,
    pub session_id: String,
    /// The folder the session was in. The branches are beside it.
    #[serde(default)]
    pub folder: Option<String>,
    pub game_id: String,
    pub rom_sha256: String,
    pub engine: String,
    pub bridge_abi: u32,
    pub bridge_sha256: String,
    pub base_revision: u64,
    pub base_save_sha256: String,
    pub method: String,
    pub map: String,
    pub target: String,
    pub pass_shinies: bool,
    /// Frames each worker plays after its wait.
    pub frames: u64,
    pub seats: Vec<Seat>,
}

/// The engine a hunt plays on.
pub struct Engine<'a> {
    pub name: &'a str,
    pub abi: u32,
    pub sha256: &'a str,
}

/// What a hunt was asked for, as the command line takes it.
pub struct Asked<'a> {
    pub method: &'a str,
    pub map: &'a str,
    pub target: &'a str,
    pub pass_shinies: bool,
    pub frames: u64,
}

/// A plan that is on disk. A worker plays only from one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned(Plan);

impl std::ops::Deref for Planned {
    type Target = Plan;
    fn deref(&self) -> &Plan {
        &self.0
    }
}

impl Plan {
    /// A hunt from the session's newest save, with one branch for each wait.
    pub fn new(session: &Session, engine: &Engine, asked: &Asked, waits: &[u32]) -> Result<Self> {
        let seats: Result<Vec<Seat>> = waits
            .iter()
            .map(|&wait| {
                Ok(Seat {
                    wait,
                    branch: super::branch_name(session.game)?,
                })
            })
            .collect();
        Ok(Self {
            schema_version: SCHEMA,
            id: format!("hunt-{}", unique_name()?),
            session_id: session.manifest.session_id.clone(),
            folder: session.directory.to_str().map(str::to_owned),
            game_id: session.manifest.game_id.clone(),
            rom_sha256: session.manifest.rom_sha256.clone(),
            engine: engine.name.into(),
            bridge_abi: engine.abi,
            bridge_sha256: engine.sha256.into(),
            base_revision: session.revision(),
            base_save_sha256: game::sha256(session.newest_save()),
            method: asked.method.into(),
            map: asked.map.into(),
            target: asked.target.into(),
            pass_shinies: asked.pass_shinies,
            frames: asked.frames,
            seats: seats?,
        })
    }

    /// A hunt with one worker, which plays in the session itself.
    pub fn alone(session: &Session, engine: &Engine, asked: &Asked, wait: u32) -> Result<Self> {
        let mut plan = Self::new(session, engine, asked, &[])?;
        plan.seats.push(Seat {
            wait,
            branch: String::new(),
        });
        Ok(plan)
    }

    /// Put the plan on disk in the session it is for, and read it back.
    pub fn publish(self, session: &Session) -> Result<Planned> {
        publish(
            &session.directory.join(HUNTS),
            &self.id,
            &[(PLAN, &serde_json::to_vec_pretty(&self)?)],
        )?;
        if load_plan(&session.directory, &self.id)? != self {
            return Err("The hunt's plan reads back differently".into());
        }
        Ok(Planned(self))
    }

    /// The wait of its first worker. Each further one waits a frame more.
    pub fn first_wait(&self) -> u32 {
        self.seats.first().map_or(0, |seat| seat.wait)
    }
}

pub fn load_plan(session: &Path, id: &str) -> Result<Plan> {
    let plan: Plan = serde_json::from_slice(&game::read_bounded(
        &session.join(HUNTS).join(id).join(PLAN),
        1 << 20,
        "hunt plan",
    )?)?;
    if plan.schema_version != SCHEMA || plan.id != id {
        return Err("The hunt's plan does not match its folder".into());
    }
    Ok(plan)
}

/// The hunts of a session by name, and what else is in that folder.
fn hunt_ids(session: &Path) -> Result<(Vec<String>, Vec<String>)> {
    Ok(finds::names(&session.join(HUNTS))?
        .into_iter()
        .partition(|name| is_hunt(name)))
}

fn is_hunt(name: &str) -> bool {
    name.strip_prefix("hunt-")
        .is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

/// The first wait no earlier hunt from this save has planned, so that a hunt
/// that is started again plays new trials. It depends on what was planned
/// and never on what was met.
pub fn next_wait(session: &Path, base_save_sha256: &str) -> Result<u32> {
    let mut next = 0;
    for id in hunt_ids(session)?.0 {
        // The waits of a plan that cannot be read are not known. Trials that
        // are played twice for that are counted as repeats.
        if let Ok(plan) = load_plan(session, &id)
            && plan.base_save_sha256 == base_save_sha256
        {
            for seat in &plan.seats {
                next = next.max(seat.wait.saturating_add(1));
            }
        }
    }
    Ok(next)
}

/// The plan and the worker a checkpoint was made by, for a find whose own
/// record is not there: the branch it came from, or else the latest hunt
/// that played in the session itself from the same save.
pub(super) fn plan_of(session: &Path, receipt: &Receipt) -> Option<(Plan, usize)> {
    let made = |name: &str| -> Option<u128> { name.split('-').nth(1)?.parse().ok() };
    let mut latest = None;
    for id in hunt_ids(session).ok()?.0 {
        let Ok(plan) = load_plan(session, &id) else {
            continue;
        };
        if let Some(origin) = &receipt.origin {
            let seat = |seat: &Seat| seat.branch == origin.session_id;
            if let Some(worker) = plan.seats.iter().position(seat) {
                return Some((plan, worker));
            }
        } else if plan.seats.iter().all(|seat| seat.branch.is_empty())
            && plan.base_save_sha256 == receipt.save_sha256
            && made(&plan.id) < made(&receipt.id)
            && latest
                .as_ref()
                .is_none_or(|(known, _): &(Plan, usize)| made(&known.id) < made(&plan.id))
        {
            latest = Some((plan, 0));
        }
    }
    latest
}

/// What of a hunt is accounted for. Without the file, nothing is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settled {
    schema_version: u32,
    hunt: String,
    /// Workers' branches whose finds are home, or that were never made. The
    /// empty name is one worker alone, which has reported.
    branches: BTreeSet<String>,
    /// It never reported. This stays until another hunt is planned, because
    /// the command that says so can be cut short as well.
    cut_short: bool,
    /// The waits after which an encounter was read and never written down.
    lost: BTreeSet<u32>,
    /// The player does not wait for what is still missing.
    set_aside: bool,
}

fn settled(session: &Path, hunt: &str) -> Settled {
    game::read_bounded(
        &session.join(HUNTS).join(hunt).join(SETTLED),
        MAX_RECORD,
        "settled hunt",
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice::<Settled>(&bytes).ok())
    .filter(|settled| settled.schema_version == SCHEMA && settled.hunt == hunt)
    .unwrap_or_else(|| Settled {
        schema_version: SCHEMA,
        hunt: hunt.into(),
        ..Settled::default()
    })
}

fn change(session: &Path, hunt: &str, change: impl FnOnce(&mut Settled)) -> Result<()> {
    let before = settled(session, hunt);
    let mut after = before.clone();
    change(&mut after);
    if after != before {
        durable::replace(
            &session.join(HUNTS).join(hunt).join(SETTLED),
            &serde_json::to_vec_pretty(&after)?,
        )?;
        if settled(session, hunt) != after {
            return Err("What is settled of the hunt reads back differently".into());
        }
    }
    Ok(())
}

/// A hunt ended, and after the waits in `lost` an encounter was read and
/// never written down. All its workers whose branch is gone, or was never
/// made, are accounted for.
pub fn finished(session: &Path, plan: &Plan, lost: &[u32]) -> Result<()> {
    let root = session.parent().ok_or("The session has no folder")?;
    let gone = plan
        .seats
        .iter()
        .filter(|seat| seat.branch.is_empty() || places(root, &seat.branch).is_empty())
        .map(|seat| seat.branch.clone());
    change(session, &plan.id, |settled| {
        settled.branches.extend(gone);
        settled.cut_short = false;
        settled.lost = lost.iter().copied().collect();
    })
}

/// Another hunt is planned. What only the report of an earlier one could say
/// was said: that it was cut short, or lost an encounter. A branch that is
/// missing stays on the list.
pub fn started(session: &Path, plan: &Plan) -> Result<()> {
    for id in hunt_ids(session)?.0 {
        if id != plan.id
            && let Ok(earlier) = load_plan(session, &id)
        {
            change(session, &id, |settled| {
                settled.lost.clear();
                settled.cut_short = false;
                if earlier.seats.iter().any(|seat| seat.branch.is_empty()) {
                    settled.branches.insert(String::new());
                }
            })?;
        }
    }
    Ok(())
}

/// Stop waiting for what is missing of a hunt. Nothing is deleted.
pub fn set_aside(session: &Path, hunt: &str) -> Result<()> {
    if !is_hunt(hunt) || !session.join(HUNTS).join(hunt).is_dir() {
        return Err(format!("{hunt} is not a hunt of this session").into());
    }
    change(session, hunt, |settled| settled.set_aside = true)
}

/// A worker's branch, by the plan that names it. Its folder has another name
/// while it is removed.
#[derive(Clone, Copy)]
pub struct Branch<'a> {
    pub folder: &'a Path,
    pub plan: &'a Plan,
    pub worker: usize,
}

impl Branch<'_> {
    fn id(&self) -> &str {
        &self.plan.seats[self.worker].branch
    }

    fn origin(&self, checkpoint: &str) -> Origin {
        Origin {
            session_id: self.id().into(),
            checkpoint: checkpoint.into(),
        }
    }

    /// Whether it is what its plan says: a session that started from this
    /// save. One without a manifest was not finished, or half removed.
    fn check(&self) -> Result<()> {
        if !self.folder.join("session.json").exists() {
            return Ok(());
        }
        let manifest = read_manifest(self.folder)?;
        let plan = self.plan;
        let from = format!("{}{:020}", super::FROM_REVISION, plan.base_revision);
        let known = manifest.session_id == self.id()
            && manifest.parent.is_some_and(|parent| {
                (parent.session_id, parent.checkpoint, parent.save_sha256)
                    == (plan.session_id.clone(), from, plan.base_save_sha256.clone())
            });
        if known {
            Ok(())
        } else {
            Err("It is not the folder its hunt's plan describes".into())
        }
    }

    /// Whether its game was saved. A worker never saves, but the game writes
    /// its backup copy again when it loads a save whose backup is damaged,
    /// and then there is a revision with the same progress as the start.
    fn saved(&self) -> Result<bool> {
        let game = Game::from_id(&self.plan.game_id).ok_or("Unsupported session game")?;
        let start = game::read_bounded(
            &self.folder.join("working.sav"),
            game.save_bytes(),
            "starting save",
        )?;
        let (revisions, _) = super::store::published(&self.folder.join("revisions"))?;
        for (sequence, path) in revisions {
            let (_, save) = super::store::read_revision(&path, self.id(), game, sequence)?;
            if !game.same_save_block(&save, &start) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The checkpoint a worker of this branch made of its find before its process
/// died. A worker stops at its first find, so the label is enough to know it.
pub fn checkpointed(branch: &Branch, label: &str) -> Option<String> {
    let made = finds::ids(&branch.folder.join("checkpoints")).ok()?;
    made.into_iter().find(|id| {
        finds::receipt(branch.folder, id).is_ok_and(|receipt| receipt.label == label)
            && checkpoint::load_verified(
                &branch.folder.join("checkpoints"),
                id,
                branch.id(),
                &branch.plan.rom_sha256,
            )
            .is_ok()
    })
}

/// Copy the find at `id` in a worker's branch into the player's session and
/// read it back there. Done before, or half done, it is finished.
pub fn import(parent: &Path, branch: &Branch, id: &str) -> Result<Kept> {
    let manifest = read_manifest(parent)?;
    let origin = branch.origin(id);
    let source = checkpoint::load_verified(
        &branch.folder.join("checkpoints"),
        id,
        branch.id(),
        &manifest.rom_sha256,
    )?;
    let way = match evidence::load_route(branch.folder, id) {
        Ok(way) => Some(way),
        Err(_) if !branch.folder.join("routes").join(id).exists() => None,
        Err(error) => return Err(error),
    };
    let mut find = match finds::load(branch.folder, id) {
        Ok(find) => find,
        Err(_) => {
            // The run ended between the checkpoint and its record.
            let mut find = Find::from_receipt(&source.receipt, &manifest.game_id)
                .ok_or("The checkpoint is not a find's")?;
            find.planned(branch.plan, branch.worker);
            find
        }
    };
    // Reuse the copy an interrupted import made.
    let mut copy = None;
    for known in finds::ids(&parent.join("checkpoints"))? {
        if finds::receipt(parent, &known)
            .is_ok_and(|receipt| receipt.origin.as_ref() == Some(&origin))
            && checkpoint::load_verified(
                &parent.join("checkpoints"),
                &known,
                &manifest.session_id,
                &manifest.rom_sha256,
            )
            .is_ok_and(|known| known.state == source.state && known.save == source.save)
        {
            copy = Some(known);
            break;
        }
    }
    let copy = match copy {
        Some(copy) => copy,
        None => checkpoint::create(
            &parent.join("checkpoints"),
            checkpoint::Capture {
                session_id: &manifest.session_id,
                rom_sha256: &manifest.rom_sha256,
                engine: &source.receipt.engine,
                frame: source.receipt.frame,
                label: &source.receipt.label,
                save_revision: find.base_revision,
                state: &source.state,
                save: &source.save,
                origin: Some(origin.clone()),
            },
        )?,
    };
    find.session_id.clone_from(&manifest.session_id);
    find.checkpoint = copy;
    find.origin = Some(origin);
    finds::record(parent, &find, way.as_ref())
}

/// The copy of a branch's find that is in the player's session already, read
/// back. For a branch whose removal was cut short.
fn at_home(parent: &Path, origin: &Origin) -> Result<Option<Kept>> {
    for id in finds::ids(&parent.join("checkpoints"))? {
        if finds::receipt(parent, &id).is_ok_and(|receipt| receipt.origin.as_ref() == Some(origin))
            && let Ok(find) = finds::load(parent, &id)
            && let Ok(kept) = finds::read_back(parent, &find, None)
        {
            return Ok(Some(kept));
        }
    }
    Ok(None)
}

/// Bring every find of a branch home. Anything in it that may be one and can
/// neither be copied nor is home already is an error.
fn bring_home(parent: &Path, branch: &Branch, kept: &mut Vec<Kept>) -> Result<()> {
    for id in finds::held_by(branch.folder)? {
        let found = match import(parent, branch, &id) {
            Ok(found) => found,
            Err(error) => at_home(parent, &branch.origin(&id))?
                .ok_or_else(|| format!("Its checkpoint {id} could not be brought home: {error}"))?,
        };
        if !kept.contains(&found) {
            kept.push(found);
        }
    }
    Ok(())
}

/// Copy everything a worker's branch found into the player's session, read it
/// back there, and only then remove the branch. On any error it stays.
///
/// The branch's writer lock is held from before the first look. A worker that
/// still plays has it, and then nothing is touched.
pub fn settle(parent: &Path, branch: &Branch) -> Result<Vec<Kept>> {
    branch.check()?;
    let mut kept = Vec::new();
    let claimed = claim(branch.folder)?;
    bring_home(parent, branch, &mut kept)?;
    #[cfg(test)]
    tests::between("the first look", branch.folder);
    if branch.folder.join("session.json").exists() {
        if branch.saved()? {
            return Err("Its game was saved, which no worker of a hunt does".into());
        }
        claimed.nothing_kept()?;
    }
    let claimed: Claimed = claimed.set_aside()?;
    #[cfg(test)]
    tests::between("the move", &claimed.folder);
    // Nobody can open it by its name any more, and this is the last look.
    let moved = Branch {
        folder: &claimed.folder,
        ..*branch
    };
    bring_home(parent, &moved, &mut kept)?;
    let mark = || {
        change(parent, &branch.plan.id, |settled| {
            // What its worker could not write at first is home after all.
            settled.branches.insert(branch.id().into());
            if !kept.is_empty() {
                settled.lost.remove(&branch.plan.seats[branch.worker].wait);
            }
        })
    };
    // A full disk must not keep a folder that holds nothing more. Without the
    // mark the hunt is named once more as unsettled.
    let marked = mark().is_ok();
    claimed.remove()?;
    if !marked {
        let _ = mark();
    }
    Ok(kept)
}

/// Where a branch can be beside a session: under its name, or set aside by a
/// removal that was cut short.
fn places(root: &Path, branch: &str) -> Vec<PathBuf> {
    if branch.is_empty() || Path::new(branch).file_name() != Some(branch.as_ref()) {
        return Vec::new();
    }
    [
        root.join(branch),
        root.join(format!("{}{branch}", super::REMOVING)),
    ]
    .into_iter()
    .filter(|folder| folder.is_dir())
    .collect()
}

/// A branch that stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub folder: PathBuf,
    pub hunt: String,
    pub why: String,
    /// A worker still has it open and may finish.
    pub busy: bool,
    /// The player said not to wait for it.
    pub set_aside: bool,
}

/// What an earlier hunt that never reported left behind.
#[derive(Debug, Default)]
pub struct Recovered {
    /// Finds brought into the player's session.
    pub finds: Vec<Kept>,
    /// Hunts that were cut short, or that lost an encounter.
    pub hunts: Vec<Plan>,
    /// By hunt, the waits after which an encounter was lost.
    pub lost: BTreeMap<String, BTreeSet<u32>>,
    /// Branches of this session's hunts that stay.
    pub branches: Vec<Left>,
    /// Hunts with branches that are not accounted for and are nowhere, and
    /// the folder they were in.
    pub missing: Vec<(Plan, PathBuf)>,
    /// Hunts that belong to the session this one was copied from.
    pub elsewhere: Vec<(Plan, PathBuf)>,
    /// Branches that name this session and that none of its plans names.
    pub strangers: Vec<PathBuf>,
    /// Plans that cannot be read.
    pub unreadable: Vec<String>,
    /// What is in the folders for finds and hunts and is neither.
    pub strays: Vec<PathBuf>,
}

impl Recovered {
    /// Whether a folder that may hold a find of this session is not settled.
    pub fn open(&self) -> bool {
        self.branches.iter().any(|left| !left.set_aside)
            // One of them may be the damaged plan's.
            || (!self.unreadable.is_empty() && !self.strangers.is_empty())
    }
}

/// Whether the session at `folder` is the one that made this plan.
fn holds(folder: &Path, plan: &Plan) -> bool {
    read_manifest(folder).is_ok_and(|manifest| manifest.session_id == plan.session_id)
        && folder.join(HUNTS).join(&plan.id).is_dir()
}

/// Look for branches that earlier hunts of this session left, bring their
/// finds home, and remove what is empty. The caller holds the session.
pub fn recover(session: &Session) -> Result<Recovered> {
    let folder = &session.directory;
    let root = folder.parent().ok_or("The session has no folder")?;
    let (ids, strays) = hunt_ids(folder)?;
    let mut recovered = Recovered {
        // A folder that cannot be read is told of when the finds are listed.
        strays: finds::strays(folder).unwrap_or_default(),
        ..Recovered::default()
    };
    let hunts = folder.join(HUNTS);
    recovered
        .strays
        .extend(strays.iter().map(|name| hunts.join(name)));
    let mut named = BTreeSet::new();
    for id in ids {
        let settled = settled(folder, &id);
        let Ok(plan) = load_plan(folder, &id) else {
            if !settled.set_aside {
                recovered.unreadable.push(id);
            }
            continue;
        };
        named.extend(plan.seats.iter().map(|seat| seat.branch.clone()));
        let unsettled = |seat: &&Seat| !settled.branches.contains(&seat.branch);
        let was = plan.folder.as_ref().map(PathBuf::from);
        if let Some(was) = &was
            && was != folder
            && holds(was, &plan)
        {
            // This folder is a copy. The branches are the other one's.
            if plan.seats.iter().any(|seat| unsettled(&seat)) {
                recovered.elsewhere.push((plan.clone(), was.clone()));
            }
            continue;
        }
        let was = was.as_deref().and_then(Path::parent).unwrap_or(root);
        let mut roots = vec![root];
        if was != root {
            roots.push(was);
        }
        let mut cut_short = settled.cut_short || !settled.lost.is_empty();
        let mut missing = false;
        for (worker, seat) in plan.seats.iter().enumerate() {
            let places: Vec<_> = roots
                .iter()
                .flat_map(|root| places(root, &seat.branch))
                .collect();
            if places.is_empty() {
                if seat.branch.is_empty() {
                    cut_short |= unsettled(&seat);
                } else {
                    // Plans from before they named their folder say too
                    // little to tell.
                    missing |= plan.folder.is_some() && unsettled(&seat);
                }
            }
            for place in places {
                cut_short = true;
                // On disk before the branch goes. On a full disk this is said
                // once, by the look that settles it.
                let _ = change(folder, &id, |settled| settled.cut_short = true);
                let branch = Branch {
                    folder: &place,
                    plan: &plan,
                    worker,
                };
                let result = same_base(session, &plan).and_then(|()| settle(folder, &branch));
                match result {
                    Ok(kept) => recovered.finds.extend(kept),
                    Err(error) => recovered.branches.push(Left {
                        hunt: id.clone(),
                        why: error.to_string(),
                        busy: error.is::<super::InUse>(),
                        set_aside: settled.set_aside,
                        // The removal may have moved it.
                        folder: self::places(place.parent().unwrap_or(root), &seat.branch)
                            .pop()
                            .unwrap_or(place),
                    }),
                }
            }
        }
        if settled.set_aside {
            continue;
        }
        if missing {
            recovered.missing.push((plan, was.to_owned()));
        } else if cut_short {
            // Settling may have brought one of them home.
            let lost = self::settled(folder, &id).lost;
            recovered.lost.insert(id, lost);
            recovered.hunts.push(plan);
        }
    }
    for branch in branches_for(folder)? {
        let name = branch.file_name().and_then(|name| name.to_str());
        let name = name.map(|name| name.strip_prefix(super::REMOVING).unwrap_or(name));
        if name.is_none_or(|name| !named.contains(name)) && from_revision(&branch) {
            recovered.strangers.push(branch);
        }
    }
    Ok(recovered)
}

/// Whether the revision a plan starts from is this session's.
fn same_base(session: &Session, plan: &Plan) -> Result<()> {
    let base = session
        .revision_save(plan.base_revision)
        .map(|save| game::sha256(&save));
    match base {
        Ok(hash) if hash == plan.base_save_sha256 => Ok(()),
        Ok(_) => Err(format!(
            "Revision {} here is not the save that hunt played from",
            plan.base_revision
        )
        .into()),
        Err(error) => Err(format!(
            "Revision {}, which that hunt played from, cannot be read: {error}",
            plan.base_revision
        )
        .into()),
    }
}

/// Whether a branch is a hunt's: those start from a revision, and the ones
/// of a starter search from a checkpoint.
fn from_revision(branch: &Path) -> bool {
    read_manifest(branch).is_ok_and(|manifest| {
        manifest
            .parent
            .is_some_and(|parent| parent.checkpoint.starts_with(super::FROM_REVISION))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::Dvs,
        session::{
            branch_revision,
            finds::{
                State,
                tests::{A, B, STARTER, found, session, state},
            },
            remove_branch,
            tests::crystal_save,
        },
        testkit::Scratch,
    };
    use std::{cell::RefCell, fs};

    type Step = Box<dyn FnMut(&str, &Path)>;

    thread_local! {
        static BETWEEN: RefCell<Option<Step>> = const { RefCell::new(None) };
    }

    /// Lets a test act between two steps of `settle`.
    pub fn between(step: &str, folder: &Path) {
        // Taken out while it runs, because it may settle something itself.
        if let Some(mut act) = BETWEEN.take() {
            act(step, folder);
            BETWEEN.set(Some(act));
        }
    }

    fn during(act: impl FnMut(&str, &Path) + 'static) {
        BETWEEN.set(Some(Box::new(act)));
    }

    fn planned(session: &Session, waits: &[u32]) -> Plan {
        let engine = Engine {
            name: "engine",
            abi: 1,
            sha256: "bridge",
        };
        let asked = Asked {
            method: "grass",
            map: "ROUTE_29",
            target: "perfect",
            pass_shinies: false,
            frames: 1000,
        };
        let plan = Plan::new(session, &engine, &asked, waits).unwrap();
        (*plan.publish(session).unwrap()).clone()
    }

    fn started(session: &Session, plan: &Plan, worker: usize) -> PathBuf {
        branch_revision(session, &plan.seats[worker].branch).unwrap()
    }

    /// Only the checkpoint, as a worker that was killed leaves it.
    fn checkpoint(branch: &Path, met: (u8, [u8; 2])) -> String {
        let open = Session::open(branch).unwrap();
        let label = finds::label(met.0, &Dvs::from_packed(met.1));
        open.checkpoint("engine", 9, &label, &state(), &open.save)
            .unwrap()
    }

    fn aside(branch: &Path) -> PathBuf {
        let name = branch.file_name().unwrap().to_str().unwrap();
        branch.with_file_name(format!("removing-{name}"))
    }

    fn listed(session: &Session) -> usize {
        finds::list(&session.directory).unwrap().len()
    }

    /// The race of the second review: a worker of a killed hunt finishes its
    /// checkpoint after the branch was looked through. It must not be able to
    /// from the first look on.
    #[test]
    fn no_worker_gets_into_a_branch_that_is_settled() {
        let (_scratch, session) = session("hunts-race");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let steps = std::rc::Rc::new(RefCell::new(Vec::new()));
        let seen = steps.clone();
        let name = branch.clone();
        during(move |step, folder| {
            for path in [&name, folder] {
                if path.exists() {
                    assert!(Session::open(path).is_err(), "{step}: {}", path.display());
                }
            }
            assert_eq!(name.exists(), step == "the first look");
            seen.borrow_mut().push(step.to_owned());
        });
        assert_eq!(recover(&session).unwrap().finds.len(), 1);
        assert_eq!(*steps.borrow(), ["the first look", "the move"]);
        assert!(!branch.exists() && !aside(&branch).exists());
    }

    /// Whatever reaches the branch before the last look comes home too.
    #[test]
    fn the_last_look_is_after_the_branch_was_moved() {
        let (_scratch, session) = session("hunts-last-look");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        // A second checkpoint, made on another branch of the same name.
        let id = plan.seats[0].branch.clone();
        during(move |step, folder| {
            if step == "the move" {
                checkpoint::create(
                    &folder.join("checkpoints"),
                    checkpoint::Capture {
                        session_id: &id,
                        rom_sha256: Game::Crystal.rom_sha256(),
                        engine: "engine",
                        frame: 10,
                        label: &finds::label(B.0, &Dvs::from_packed(B.1)),
                        save_revision: 0,
                        state: &state(),
                        save: &fs::read(folder.join("working.sav")).unwrap(),
                        origin: None,
                    },
                )
                .unwrap();
            }
        });
        assert_eq!(recover(&session).unwrap().finds.len(), 2);
        assert_eq!(listed(&session), 2);
    }

    /// A worker that is still there has the lock. Nothing of its branch is
    /// touched, and what it writes after that is found once it is gone.
    #[test]
    fn a_branch_a_worker_has_open_is_left_alone() {
        let (_scratch, session) = session("hunts-open");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        let worker = Session::open(&branch).unwrap();
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].busy && recovered.open());
        assert!(remove_branch(&branch).is_err());
        let dvs = Dvs::from_packed(A.1);
        worker
            .checkpoint(
                "engine",
                9,
                &finds::label(A.0, &dvs),
                &state(),
                &worker.save,
            )
            .unwrap();
        drop(worker);
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.finds.len(), 1);
        assert!(!recovered.open() && !branch.exists());
        // It is named until another hunt is planned.
        assert_eq!(
            recover(&session).unwrap().hunts,
            std::slice::from_ref(&plan)
        );
        super::started(&session.directory, &planned(&session, &[1])).unwrap();
        assert_eq!(recover(&session).unwrap().hunts, []);
    }

    /// A branch is removed only when nothing in it may still be a find.
    #[test]
    fn a_branch_with_a_checkpoint_that_cannot_be_read_stays() {
        let (_scratch, session) = session("hunts-unreadable");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        let id = checkpoint(&branch, A);
        let receipt = branch.join("checkpoints").join(&id).join("receipt.json");
        let kept = fs::read(&receipt).unwrap();
        fs::write(&receipt, b"").unwrap();
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].why.contains(&id));
        assert!(!recovered.branches[0].busy && recovered.open());
        assert!(remove_branch(&branch).is_err());
        // The player goes on without it, and the folder is still there.
        set_aside(&session.directory, &plan.id).unwrap();
        assert!(!recover(&session).unwrap().open() && branch.exists());
        // Repaired, it comes home all the same.
        fs::write(&receipt, kept).unwrap();
        assert_eq!(recover(&session).unwrap().finds.len(), 1);
        assert!(!branch.exists());
        assert!(set_aside(&session.directory, "hunt-1").is_err());
        assert!(set_aside(&session.directory, "../x").is_err());
    }

    /// A kill between any two deletions of a removal.
    #[test]
    fn a_removal_that_was_cut_short_is_finished() {
        let (_scratch, session) = session("hunts-half");
        for gone in [
            "session.json",
            "checkpoints/ID",
            "checkpoints/ID/state.bin",
            "checkpoints/ID/save.sav",
            "checkpoints/ID/receipt.json",
            "finds/ID",
            "finds/ID/find.json",
            "game.gb",
        ] {
            for moved in [false, true] {
                let plan = planned(&session, &[0]);
                let branch = started(&session, &plan, 0);
                let open = Session::open(&branch).unwrap();
                let id = found(&open, &plan.id, A, 0).checkpoint;
                drop(open);
                let worker = Branch {
                    folder: &branch,
                    plan: &plan,
                    worker: 0,
                };
                import(&session.directory, &worker, &id).unwrap();
                let before = listed(&session);
                fs::remove_file(branch.join("session.json")).unwrap();
                let path = branch.join(gone.replace("ID", &id));
                if path.is_dir() {
                    fs::remove_dir_all(path).unwrap();
                } else if gone != "session.json" {
                    fs::remove_file(path).unwrap();
                }
                if moved {
                    fs::rename(&branch, aside(&branch)).unwrap();
                }
                let recovered = recover(&session).unwrap();
                assert_eq!(recovered.branches, [], "{gone}, {moved}");
                assert!(!branch.exists() && !aside(&branch).exists());
                assert_eq!(listed(&session), before, "{gone}, {moved}");
            }
        }
        // The same damage before the copy was made is not a removal.
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        let id = checkpoint(&branch, B);
        fs::remove_file(branch.join("checkpoints").join(id).join("state.bin")).unwrap();
        fs::remove_file(branch.join("session.json")).unwrap();
        assert_eq!(recover(&session).unwrap().branches.len(), 1);
        assert!(branch.exists());
    }

    fn copy(from: &Path, to: &Path) {
        fs::create_dir(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let to = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy(&entry.path(), &to);
            } else if entry.file_name() != "writer.lock" {
                fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    /// A copy that went its own way hunts under the same session id.
    #[test]
    fn the_original_leaves_the_branches_of_a_copy_alone() {
        let (scratch, session) = session("hunts-copy");
        let path = scratch.0.join("sessions/copy");
        copy(&session.directory, &path);
        let mut other = Session::open(&path).unwrap();
        other
            .persist(&crystal_save(&[STARTER, (21, [1, 1])]))
            .unwrap();
        let plan = planned(&other, &[0, 1]);
        let left = started(&other, &plan, 0);
        checkpoint(&left, A);
        // The other worker of that hunt still plays.
        let playing = started(&other, &plan, 1);
        let worker = Session::open(&playing).unwrap();

        let recovered = recover(&session).unwrap();
        assert!(recovered.finds.is_empty() && !recovered.open());
        assert_eq!(recovered.strangers.len(), 2);
        assert!(left.exists() && playing.exists());
        assert_eq!(listed(&session), 0);
        drop(worker);
        let recovered = recover(&other).unwrap();
        assert_eq!(recovered.finds[0].find().base_revision, 1);
        assert!(!left.exists() && !playing.exists());
    }

    /// A copy made after a hunt was cut short has that hunt's plan too.
    #[test]
    fn a_copy_leaves_the_branches_of_the_original_alone() {
        let (scratch, session) = session("hunts-copied-plan");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let path = scratch.0.join("sessions/copy");
        copy(&session.directory, &path);
        let other = Session::open(&path).unwrap();
        let recovered = recover(&other).unwrap();
        assert_eq!(recovered.elsewhere, [(plan, session.directory.clone())]);
        assert!(recovered.finds.is_empty() && !recovered.open() && branch.exists());
        assert_eq!(recover(&session).unwrap().finds.len(), 1);
    }

    /// Without the save the hunt played from, a find would be on record for a
    /// save it does not continue.
    #[test]
    fn a_branch_from_another_save_is_not_settled() {
        let (_scratch, mut session) = session("hunts-base");
        let first = [STARTER, (21, [1, 1])];
        session.persist(&crystal_save(&first)).unwrap();
        let mut plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let file = session.directory.join("hunts").join(&plan.id).join(PLAN);
        let write = |plan: &Plan| fs::write(&file, serde_json::to_vec(plan).unwrap()).unwrap();
        plan.base_revision = 0;
        write(&plan);
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].why.contains("not the save"));
        assert!(branch.exists() && recovered.finds.is_empty());
        // The manifest of the branch must agree as well.
        plan.base_save_sha256 = game::sha256(&session.revision_save(0).unwrap());
        write(&plan);
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].why.contains("plan describes"));
        assert!(branch.exists() && recovered.finds.is_empty());
    }

    fn moved(scratch: &Scratch, session: Session) -> Session {
        let from = session.directory.clone();
        drop(session);
        fs::create_dir(scratch.0.join("elsewhere")).unwrap();
        let to = scratch.0.join("elsewhere/s");
        fs::rename(from, &to).unwrap();
        Session::open(&to).unwrap()
    }

    #[test]
    fn a_moved_session_brings_home_what_it_left_at_the_old_place() {
        let (scratch, session) = session("hunts-moved");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let session = moved(&scratch, session);
        let recovered = recover(&session).unwrap();
        assert_eq!((recovered.finds.len(), recovered.hunts.len()), (1, 1));
        assert!(!branch.exists() && listed(&session) == 1);
        assert!(recover(&session).unwrap().missing.is_empty());
    }

    /// Branches that are nowhere are named every time, until they are found
    /// or the player gives them up.
    #[test]
    fn a_hunt_whose_branches_are_gone_is_named() {
        let (scratch, session) = session("hunts-missing");
        let plan = planned(&session, &[0, 1]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let root = session.directory.parent().unwrap().to_owned();
        let kept = scratch.0.join("kept-elsewhere");
        fs::rename(&branch, &kept).unwrap();
        let session = moved(&scratch, session);
        for _ in 0..2 {
            let recovered = recover(&session).unwrap();
            assert_eq!(recovered.missing, [(plan.clone(), root.clone())]);
            assert!(!recovered.open() && recovered.finds.is_empty());
            // Another hunt does not hide it.
            super::started(&session.directory, &planned(&session, &[5])).unwrap();
            let newer = recover(&session).unwrap().missing;
            for (newer, _) in newer.iter().filter(|(newer, _)| newer.id != plan.id) {
                finished(&session.directory, newer, &[]).unwrap();
            }
        }
        // Put back beside the session where it is now.
        let name = session.directory.with_file_name(&plan.seats[0].branch);
        fs::rename(&kept, name).unwrap();
        let recovered = recover(&session).unwrap();
        assert_eq!((recovered.finds.len(), recovered.missing.len()), (1, 1));
        set_aside(&session.directory, &plan.id).unwrap();
        assert!(recover(&session).unwrap().missing.is_empty());
    }

    /// One worker alone has no branch. Its hunt is named until it reports or
    /// the next one is planned.
    #[test]
    fn a_hunt_of_one_worker_that_never_reported_is_named() {
        let (_scratch, session) = session("hunts-alone");
        let alone = || {
            let mut plan = planned(&session, &[3]);
            let file = session.directory.join("hunts").join(&plan.id).join(PLAN);
            plan.seats[0].branch.clear();
            fs::write(file, serde_json::to_vec(&plan).unwrap()).unwrap();
            plan
        };
        let first = alone();
        assert_eq!(
            recover(&session).unwrap().hunts,
            std::slice::from_ref(&first)
        );
        finished(&session.directory, &first, &[]).unwrap();
        assert!(recover(&session).unwrap().hunts.is_empty());
        // It lost an encounter: that is said until something else is played.
        finished(&session.directory, &first, &[3]).unwrap();
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.hunts.len(), 1);
        assert_eq!(recovered.lost[&first.id], BTreeSet::from([3]));
        let second = alone();
        super::started(&session.directory, &second).unwrap();
        assert_eq!(recover(&session).unwrap().hunts, [second]);
    }

    #[test]
    fn a_later_hunt_from_the_same_save_waits_longer() {
        let (_scratch, mut session) = session("hunts-waits");
        let next = |session: &Session| {
            let base = game::sha256(session.newest_save());
            next_wait(&session.directory, &base).unwrap()
        };
        assert_eq!(next(&session), 0);
        planned(&session, &[0, 1, 2]);
        assert_eq!(next(&session), 3);
        planned(&session, &[7]);
        planned(&session, &[4]);
        assert_eq!(next(&session), 8);
        // Another save plays other encounters after every wait.
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        assert_eq!(next(&session), 0);
    }

    /// The game writes its backup copy again when that is damaged, so a
    /// worker that only walked leaves a revision with the same progress.
    #[test]
    fn a_save_the_game_repairs_leaves_no_branch_behind() {
        let (_scratch, session) = session("hunts-repair");
        let plan = planned(&session, &[0, 1]);
        let branch = started(&session, &plan, 0);
        let mut worker = Session::open(&branch).unwrap();
        let mut repaired = worker.save.clone();
        repaired[0x1300] ^= 0xff;
        assert_eq!(worker.persist(&repaired).unwrap(), 1);
        drop(worker);
        checkpoint(&branch, A);
        let recovered = recover(&session).unwrap();
        assert_eq!((recovered.finds.len(), recovered.branches.len()), (1, 0));
        assert!(!branch.exists());
        // Real progress stays.
        let branch = started(&session, &plan, 1);
        let mut worker = Session::open(&branch).unwrap();
        worker.persist(&crystal_save(&[STARTER, B])).unwrap();
        drop(worker);
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].why.contains("was saved"));
        assert!(branch.exists());
    }

    #[test]
    fn what_is_neither_a_hunt_nor_a_find_is_named_and_blocks_nothing() {
        let (_scratch, session) = session("hunts-strays");
        let hunts = session.directory.join("hunts");
        fs::create_dir_all(hunts.join("junk")).unwrap();
        fs::write(hunts.join(".DS_Store"), b"x").unwrap();
        fs::create_dir(session.directory.join("finds")).unwrap();
        fs::write(session.directory.join("finds/.directory"), b"x").unwrap();
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.strays.len(), 3);
        assert!(!recovered.open() && recovered.unreadable.is_empty());
    }

    /// With its plan damaged, a branch is known only by the session it names.
    /// It may hold a find, so hunting waits, and it is not touched.
    #[test]
    fn a_damaged_plan_blocks_while_a_branch_may_be_its() {
        let (_scratch, session) = session("hunts-damaged-plan");
        let plan = planned(&session, &[0]);
        let file = session.directory.join("hunts").join(&plan.id).join(PLAN);
        fs::write(file, b"{").unwrap();
        assert!(!recover(&session).unwrap().open());
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let recovered = recover(&session).unwrap();
        assert!(recovered.open() && recovered.finds.is_empty() && branch.exists());
        assert_eq!(recovered.unreadable, std::slice::from_ref(&plan.id));
        set_aside(&session.directory, &plan.id).unwrap();
        assert!(!recover(&session).unwrap().open() && branch.exists());
    }

    /// The record of a find is damaged or was never written. The plan says
    /// which hunt it is from and how it is met again.
    #[test]
    fn the_plan_fills_in_a_find_without_a_record() {
        let (_scratch, session) = session("hunts-fill-in");
        let plan = planned(&session, &[4, 5]);
        let branch = started(&session, &plan, 1);
        checkpoint(&branch, B);
        let kept = recover(&session).unwrap().finds.remove(0);
        let record = session
            .directory
            .join("finds")
            .join(&kept.find().checkpoint)
            .join("find.json");
        fs::write(record, b"{").unwrap();
        let entry = finds::list(&session.directory).unwrap().remove(0);
        assert_eq!(entry.state, State::Undecided);
        assert_eq!(entry.find.hunt, plan.id);
        assert_eq!((entry.find.worker, entry.find.wait), (1, 5));
        assert_eq!(
            (&*entry.find.method, &*entry.find.map),
            ("grass", "ROUTE_29")
        );
    }
}
