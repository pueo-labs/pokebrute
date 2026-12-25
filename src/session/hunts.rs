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
//! A session settles only the branches that its own plans name and that are
//! beside it. The plan says where the session was. That place is told and
//! never looked at; a session of that name beside this one shows a copy, which
//! leaves the branches alone.
//!
//! A plan is read from disk and may be damaged or made up, so it alone never
//! leads to a deletion. A folder is removed only from beside the session,
//! under a name of the form this program gives, and when its own manifest
//! ties it to the plan or it is what a removal that was cut short left.
//! Everything else is named and stays.

use super::{
    Claimed, REMOVING, Session, branches_for,
    checkpoint::{self, Origin, Receipt},
    claim, durable, evidence,
    finds::{self, Find, Kept, MAX_RECORD, SCHEMA},
    is_branch_name, read_manifest, same_folder,
    store::{publish, unique_name},
};
use crate::{
    Result,
    game::{self, Game},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

const HUNTS: &str = "hunts";
const PLAN: &str = "plan.json";
const SETTLED: &str = "settled.json";

/// The longest wait a hunt can be told to start with, almost five hours of
/// play.
pub const MAX_WAIT: u32 = 1 << 20;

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
    /// A hunt from the save of revision `from`, with one branch for each
    /// wait.
    pub fn new(
        session: &Session,
        engine: &Engine,
        asked: &Asked,
        waits: &[u32],
        from: u64,
    ) -> Result<Self> {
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
            base_revision: from,
            base_save_sha256: game::sha256(&session.revision_save(from)?),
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
        let mut plan = Self::new(session, engine, asked, &[], session.revision())?;
        plan.seats.push(Seat {
            wait,
            branch: String::new(),
        });
        Ok(plan)
    }

    /// Put the plan on disk in the session it is for, and read it back.
    pub fn publish(self, session: &Session) -> Result<Planned> {
        self.sound()?;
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

    /// Whether it says only what this program writes. Its branches have names
    /// this program gives, and one worker alone has none. The rest goes into
    /// commands that are printed for the player to run.
    fn sound(&self) -> Result<()> {
        let game = Game::from_id(&self.game_id).ok_or("Unsupported session game")?;
        let names: BTreeSet<_> = self.seats.iter().map(|seat| &*seat.branch).collect();
        let alone = self.seats.len() == 1 && names.contains("");
        if !alone
            && (names.len() != self.seats.len()
                || names.iter().any(|name| !is_branch_name(game, name)))
        {
            return Err("The hunt's plan names folders no hunt makes".into());
        }
        plain(&self.method, &self.map, &self.target)
    }

    /// Whether each of its waits meets all that the same wait of `earlier` did,
    /// and stops for it.
    fn plays_again(&self, earlier: &Self) -> bool {
        let how = |plan: &Self| {
            (
                plan.base_save_sha256.clone(),
                (plan.engine.clone(), plan.bridge_sha256.clone()),
                (plan.method.clone(), plan.map.clone(), plan.target.clone()),
            )
        };
        how(self) == how(earlier)
            && self.frames >= earlier.frames
            && (!self.pass_shinies || earlier.pass_shinies)
    }

    fn branches(&self) -> BTreeSet<String> {
        self.seats.iter().map(|seat| seat.branch.clone()).collect()
    }

    /// The wait of its first worker. Each further one waits a frame more.
    pub fn first_wait(&self) -> u32 {
        self.seats.first().map_or(0, |seat| seat.wait)
    }
}

/// Whether these are a method, a map, and a target as the command line has
/// them. An empty one is a find's of which only the checkpoint is left.
pub(super) fn plain(method: &str, map: &str, target: &str) -> Result<()> {
    let word = |text: &str, more: &str| {
        text.chars()
            .all(|c| c.is_ascii_alphanumeric() || more.contains(c))
    };
    if word(method, "-") && word(map, "_") && word(target, "-:") {
        Ok(())
    } else {
        Err("A map, a method, or a target is not one this program knows".into())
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
    plan.sound()?;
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

/// The lowest wait from which `workers` waits in a row were in no earlier
/// hunt's plan from this save, so that a hunt that is started again plays new
/// trials. It depends on what was planned and never on what was met. `played`
/// says that wait 0 has trials from before hunts had plans.
pub fn free_waits(
    session: &Path,
    base_save_sha256: &str,
    workers: usize,
    played: bool,
) -> Result<u32> {
    let mut used: BTreeSet<u32> = played.then_some(0).into_iter().collect();
    for id in hunt_ids(session)?.0 {
        // The waits of a plan that cannot be read are not known. Trials that
        // are played twice for that are counted as repeats.
        if let Ok(plan) = load_plan(session, &id)
            && plan.base_save_sha256 == base_save_sha256
        {
            used.extend(plan.seats.iter().map(|seat| seat.wait));
        }
    }
    let workers = u32::try_from(workers)?;
    let mut first = 0u32;
    for wait in used {
        if wait >= first.saturating_add(workers) {
            break;
        }
        first = first.max(wait.saturating_add(1));
    }
    if first.saturating_add(workers) > MAX_WAIT.saturating_add(1) {
        return Err(format!(
            "Hunts from this save have used too many of the waits up to {MAX_WAIT} to leave {workers} in a row. Save in the game somewhere else, or name a --wait to play one again"
        )
        .into());
    }
    Ok(first)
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
            // Not the hash of the save: the game keeps scratch values in save
            // RAM, so what a checkpoint holds differs from the revision.
            && plan.base_revision == receipt.save_revision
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
    /// It never reported. This stays until it is played again or the player
    /// sets it aside: having been told of it is not enough, because whoever
    /// says so cannot know that it was read.
    cut_short: bool,
    /// The waits after which an encounter was read and never written down.
    lost: BTreeSet<u32>,
    /// The waits that a later hunt played again, up to a find that it kept or
    /// to the end.
    #[serde(default)]
    replayed: BTreeSet<u32>,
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
    super::no_link(&session.join(HUNTS))?;
    super::no_link(&session.join(HUNTS).join(hunt))?;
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
/// made, are accounted for. The waits in `through` were played to the end, or
/// to a find that is kept, which also makes up for them in an earlier hunt
/// that met the same.
pub fn finished(session: &Path, plan: &Plan, lost: &[u32], through: &[u32]) -> Result<()> {
    let root = session.parent().ok_or("The session has no folder")?;
    let gone = plan
        .seats
        .iter()
        .filter(|seat| places(root, &seat.branch).is_empty())
        .map(|seat| seat.branch.clone());
    change(session, &plan.id, |settled| {
        settled.branches.extend(gone);
        settled.cut_short = false;
        settled.lost = lost.iter().copied().collect();
    })?;
    if through.is_empty() {
        return Ok(());
    }
    for id in hunt_ids(session)?.0 {
        if id != plan.id
            && let Ok(earlier) = load_plan(session, &id)
            && plan.plays_again(&earlier)
        {
            let again = earlier.seats.iter().map(|seat| seat.wait);
            let again: Vec<u32> = again.filter(|wait| through.contains(wait)).collect();
            change(session, &id, |settled| {
                if settled.cut_short
                    || !settled.lost.is_empty()
                    || !settled.branches.is_superset(&earlier.branches())
                {
                    settled.replayed.extend(again);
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

    /// Whether it may be removed once everything in it is home, or why it
    /// stays. An error when it is not what its plan says: a session that
    /// started from this save.
    ///
    /// Only a removal leaves a folder without a manifest, and it gives it
    /// another name first.
    fn check(&self) -> Result<Option<&'static str>> {
        if !fs::symlink_metadata(self.folder)?.is_dir() {
            return Err("It is a link or a file, and not the folder of a worker".into());
        }
        super::no_links(self.folder)?;
        if fs::symlink_metadata(self.folder.join("session.json")).is_err() {
            let name = self.folder.file_name().and_then(|name| name.to_str());
            let aside = name.is_some_and(|name| name.starts_with(REMOVING));
            return Ok(if !aside {
                Some("It has no session.json that says it is a worker's")
            } else if !only_a_workers(self.folder, 0)? {
                Some("It holds something that no worker writes")
            } else {
                None
            });
        }
        let manifest = read_manifest(self.folder)?;
        let plan = self.plan;
        let from = format!("{}{:020}", super::FROM_REVISION, plan.base_revision);
        let known = manifest.session_id == self.id()
            && (&manifest.game_id, &manifest.rom_sha256) == (&plan.game_id, &plan.rom_sha256)
            && manifest.parent.is_some_and(|parent| {
                (parent.session_id, parent.checkpoint, parent.save_sha256)
                    == (plan.session_id.clone(), from, plan.base_save_sha256.clone())
            });
        if known {
            Ok(None)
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

/// Whether a folder holds nothing but what a worker's branch is made of: no
/// link, and no name that it does not write there.
fn only_a_workers(folder: &Path, depth: usize) -> Result<bool> {
    const FILES: [&str; 11] = [
        "game.gb",
        "working.sav",
        "writer.lock",
        "session.json",
        "receipt.json",
        "state.bin",
        "save.sav",
        "find.json",
        "state.json",
        "route.json",
        evidence::START,
    ];
    for entry in fs::read_dir(folder)? {
        let (entry, name) = entry.map(|entry| (entry.file_type(), entry.file_name()))?;
        let Some(name) = name.to_str() else {
            return Ok(false);
        };
        // An unfinished publication: a folder, or a file with its name in it.
        let staged = name.strip_prefix(".pending-");
        let ours = if entry?.is_dir() {
            let known = match depth {
                0 => ["checkpoints", "finds", "routes", "revisions"].contains(&name),
                1 => {
                    staged.is_some_and(super::store::is_unique)
                        || name.starts_with("revision-")
                        || evidence::checkpoint_name(name).is_ok()
                }
                _ => false,
            };
            known && only_a_workers(&folder.join(name), depth + 1)?
        } else {
            // A link is neither a file nor a folder here.
            fs::symlink_metadata(folder.join(name))?.is_file()
                && FILES
                    .iter()
                    .any(|file| name == *file || staged.is_some_and(|rest| rest.starts_with(file)))
        };
        if !ours {
            return Ok(false);
        }
    }
    Ok(true)
}

/// What came of a branch whose finds are all home.
#[derive(Debug, Default)]
pub struct Home {
    pub finds: Vec<Kept>,
    /// Why its folder is still there, when it is not this one's to remove.
    pub stays: Option<&'static str>,
}

/// Copy everything a worker's branch found into the player's session, read it
/// back there, and only then remove the branch. On any error it stays.
///
/// The branch's writer lock is held from before the first look. A worker that
/// still plays has it, and then nothing is touched.
pub fn settle(parent: &Path, branch: &Branch) -> Result<Home> {
    let stays = branch.check()?;
    let mut kept = Vec::new();
    let mark = |kept: &[Kept]| {
        change(parent, &branch.plan.id, |settled| {
            // What its worker could not write at first is home after all.
            settled.branches.insert(branch.id().into());
            if !kept.is_empty() {
                settled.lost.remove(&branch.plan.seats[branch.worker].wait);
            }
        })
    };
    if stays.is_some() {
        // Nothing is written there. Taking the lock would, unless a worker
        // made it.
        let locked = branch.folder.join("writer.lock").is_file();
        let _claimed = locked.then(|| claim(branch.folder)).transpose()?;
        bring_home(parent, branch, &mut kept)?;
        mark(&kept)?;
        return Ok(Home { finds: kept, stays });
    }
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
    // A full disk must not keep a folder that holds nothing more. Without the
    // mark the hunt is named once more as unsettled.
    let marked = mark(&kept).is_ok();
    claimed.remove()?;
    if !marked {
        let _ = mark(&kept);
    }
    Ok(Home {
        finds: kept,
        stays: None,
    })
}

/// Where a branch can be beside a session: under its name, or set aside by a
/// removal that was cut short. A link there is not followed.
fn places(root: &Path, branch: &str) -> Vec<PathBuf> {
    if !Game::ALL.iter().any(|&game| is_branch_name(game, branch)) {
        return Vec::new();
    }
    [root.join(branch), root.join(format!("{REMOVING}{branch}"))]
        .into_iter()
        .filter(|folder| fs::symlink_metadata(folder).is_ok())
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
    /// Every find in it is in this session. It stays because it is not this
    /// session's to remove, and nothing waits for it.
    pub home: bool,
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

impl Left {
    /// Whether it may hold a find that is waited for.
    pub fn open(&self) -> bool {
        !self.set_aside && !self.home
    }
}

impl Recovered {
    /// Whether a folder that may hold a find of this session is not settled.
    pub fn open(&self) -> bool {
        self.branches.iter().any(Left::open)
            // One of them may be the damaged plan's.
            || (!self.unreadable.is_empty() && !self.strangers.is_empty())
    }
}

/// Whether the session at `folder` is the one that made this plan.
fn holds(folder: &Path, plan: &Plan) -> bool {
    super::no_links(folder).is_ok()
        && read_manifest(folder).is_ok_and(|manifest| manifest.session_id == plan.session_id)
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
        named.extend(plan.branches());
        let unsettled = |seat: &&Seat| !settled.branches.contains(&seat.branch);
        // Where the session was then is only told, and never looked at: the
        // plan is a file that anybody can have written. Its last name is
        // looked for beside this session.
        let was = plan.folder.as_deref();
        if let Some(other) = was.and_then(super::last_name).map(|name| root.join(name))
            && super::no_link(&other).is_ok()
            && !same_folder(&other, folder)
            && holds(&other, &plan)
        {
            // This folder is a copy. The branches are the other one's.
            if plan.seats.iter().any(|seat| unsettled(&seat)) {
                recovered.elsewhere.push((plan.clone(), other));
            }
            continue;
        }
        let mut cut_short = settled.cut_short || !settled.lost.is_empty();
        let mut missing = false;
        for (worker, seat) in plan.seats.iter().enumerate() {
            let places = places(root, &seat.branch);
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
                let branch = Branch {
                    folder: &place,
                    plan: &plan,
                    worker,
                };
                // One that was gone through before and stays says nothing new.
                let known = !unsettled(&seat) && matches!(branch.check(), Ok(Some(_)));
                if !known {
                    cut_short = true;
                    // On disk before the branch goes. On a full disk this is
                    // said once, by the look that settles it.
                    let _ = change(folder, &id, |settled| settled.cut_short = true);
                }
                let result = same_base(session, &plan).and_then(|()| settle(folder, &branch));
                match result {
                    Ok(home) => {
                        if !known {
                            recovered.finds.extend(home.finds);
                        }
                        recovered.branches.extend(home.stays.map(|why| Left {
                            hunt: id.clone(),
                            why: why.into(),
                            busy: false,
                            set_aside: settled.set_aside,
                            home: true,
                            folder: place,
                        }));
                    }
                    Err(error) => recovered.branches.push(Left {
                        hunt: id.clone(),
                        why: error.to_string(),
                        busy: error.is::<super::InUse>(),
                        set_aside: settled.set_aside,
                        home: false,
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
            let was = was.map(Path::new);
            let place = was
                .and_then(Path::parent)
                .filter(|place| place != &Path::new(""));
            let place = place.or(was).unwrap_or(root).to_owned();
            recovered.missing.push((plan, place));
        } else if cut_short {
            recovered.hunts.push(plan);
        }
    }
    // A worker stops at its first find, so one with a find at home lost
    // nothing, and neither did one that was played again.
    // A folder that cannot be read says so when the finds are listed.
    let home = finds::met_by(folder).unwrap_or_default();
    let made_up = |settled: &Settled, wait: u32| {
        settled.replayed.contains(&wait) || home.contains(&(settled.hunt.clone(), wait))
    };
    let Recovered {
        hunts,
        lost,
        missing,
        ..
    } = &mut recovered;
    missing.retain(|(plan, _)| {
        let settled = settled(folder, &plan.id);
        let open =
            |seat: &Seat| !settled.branches.contains(&seat.branch) && !made_up(&settled, seat.wait);
        plan.seats.iter().any(open)
    });
    hunts.retain(|plan| {
        let settled = settled(folder, &plan.id);
        let unmet = |wait: &u32| !made_up(&settled, *wait);
        let gone: BTreeSet<u32> = settled.lost.iter().copied().filter(unmet).collect();
        let open = !gone.is_empty()
            || (settled.lost.is_empty() && plan.seats.iter().any(|seat| unmet(&seat.wait)));
        if open {
            lost.insert(plan.id.clone(), gone);
        }
        open
    });
    for branch in branches_for(folder)? {
        let name = branch.file_name().and_then(|name| name.to_str());
        let name = name.map(|name| name.strip_prefix(REMOVING).unwrap_or(name));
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
        let plan = Plan::new(session, &engine, &asked, waits, session.revision()).unwrap();
        (*plan.publish(session).unwrap()).clone()
    }

    fn started(session: &Session, plan: &Plan, worker: usize) -> PathBuf {
        branch_revision(session, &plan.seats[worker].branch, plan.base_revision).unwrap()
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
        // Its one worker's find is here, so nothing of it is lost.
        assert_eq!(recovered.hunts, []);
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
                assert_eq!(listed(&session), before, "{gone}, {moved}");
                assert!(!recovered.open(), "{gone}, {moved}");
                if moved {
                    assert_eq!(recovered.branches, [], "{gone}");
                    assert!(!branch.exists() && !aside(&branch).exists());
                } else {
                    // A removal gives it another name first, so this is not
                    // what one left.
                    assert!(recovered.branches[0].home && branch.exists());
                    fs::remove_dir_all(&branch).unwrap();
                    assert_eq!(recover(&session).unwrap().branches, []);
                }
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

    /// Every file and folder under `folder`, with what the files hold.
    fn everything(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let kind = fs::symlink_metadata(&path).unwrap();
            found.push((path.clone(), fs::read(&path).unwrap_or_default()));
            if kind.is_dir() {
                found.extend(everything(&path));
            }
        }
        found.sort();
        found
    }

    /// A plan is only a file. Whatever it names, nothing is deleted, moved, or
    /// written that is not known to be a worker's.
    #[test]
    fn a_plan_that_names_other_folders_touches_none_of_them() {
        let (scratch, session) = session("hunts-made-up");
        let sessions = session.directory.parent().unwrap().to_owned();
        let home = scratch.0.join("home");
        let good = || crate::session::branch_name(Game::Crystal).unwrap();
        let mut cases = vec![
            ("Documents".to_owned(), home.join("Documents")),
            ("..".to_owned(), home.join("Documents")),
            ("crystal-branch-1".to_owned(), home.join("crystal-branch-1")),
            (
                "yellow-branch-1-2-3".to_owned(),
                sessions.join("yellow-branch-1-2-3"),
            ),
        ];
        // Names of the right form: at the place the plan says the session
        // was, beside the session, and as a removal would leave it.
        let [there, here, aside] = [good(), good(), good()];
        cases.push((there.clone(), home.join(there)));
        cases.push((here.clone(), sessions.join(here)));
        cases.push((aside.clone(), sessions.join(format!("removing-{aside}"))));
        for (branch, victim) in cases {
            fs::create_dir_all(victim.join("checkpoints")).unwrap();
            fs::write(victim.join("game.gb"), b"a game").unwrap();
            fs::write(victim.join("taxes.txt"), b"precious").unwrap();
            let mut plan = planned(&session, &[0]);
            plan.seats[0].branch = branch.clone();
            plan.folder = home.join("anything").to_str().map(str::to_owned);
            let file = session.directory.join(HUNTS).join(&plan.id).join(PLAN);
            fs::write(file, serde_json::to_vec(&plan).unwrap()).unwrap();
            let before = (everything(&home), everything(&victim));
            let recovered = recover(&session).unwrap();
            set_aside(&session.directory, &plan.id).unwrap();
            recover(&session).unwrap();
            assert_eq!((everything(&home), everything(&victim)), before, "{branch}");
            let there = recovered.branches.iter().any(|left| left.folder == victim);
            let gone = [(plan.clone(), home.clone())];
            let named = there || recovered.missing == gone;
            assert_eq!(there, named && !victim.starts_with(&home), "{branch}");
            assert!(named || recovered.unreadable.contains(&plan.id), "{branch}");
            assert!(!recovered.open());
            // A plan with a made-up name is not written in the first place.
            plan.id = format!("hunt-{}", unique_name().unwrap());
            let hunt = session.directory.join(HUNTS).join(&plan.id);
            assert_eq!(plan.publish(&session).is_ok(), named);
            assert_eq!(hunt.exists(), named);
            let _ = fs::remove_dir_all(hunt);
        }
    }

    /// Neither a branch that is a link nor a link in one is followed.
    #[test]
    #[cfg(unix)]
    fn a_link_in_the_place_of_a_branch_is_left_alone() {
        use std::os::unix::fs::symlink;
        let (scratch, session) = session("hunts-links");
        let victim = scratch.0.join("victim");
        fs::create_dir(&victim).unwrap();
        fs::write(victim.join("session.json"), b"precious").unwrap();
        let plan = planned(&session, &[0, 1, 2, 3]);
        // A whole branch that somebody keeps elsewhere, and a link to it.
        let kept = scratch.0.join("kept");
        let branch = started(&session, &plan, 3);
        checkpoint(&branch, A);
        fs::rename(&branch, &kept).unwrap();
        symlink(&kept, &branch).unwrap();
        let whole = everything(&kept);
        let place = |worker: usize| session.directory.with_file_name(&plan.seats[worker].branch);
        symlink(&victim, place(0)).unwrap();
        symlink(&victim, aside(&place(1))).unwrap();
        fs::create_dir(aside(&place(2))).unwrap();
        symlink(&victim, aside(&place(2)).join("checkpoints")).unwrap();
        let before = everything(&victim);
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.branches.len(), 4);
        assert_eq!(everything(&victim), before);
        assert_eq!(everything(&kept), whole);
        assert!(place(0).exists() && aside(&place(1)).exists() && aside(&place(2)).exists());
        assert!(remove_branch(&place(0)).is_err());
        assert_eq!(everything(&victim), before);
    }

    /// The program was killed while it made a branch.
    #[test]
    fn a_branch_that_was_never_finished_is_removed() {
        let (_scratch, session) = session("hunts-unfinished");
        let plan = planned(&session, &[0]);
        let folder = aside(&session.directory.with_file_name(&plan.seats[0].branch));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("game.gb"), b"half").unwrap();
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.branches, []);
        assert!(!folder.exists());
        // It never has its own name before it is whole.
        let branch = started(&session, &plan, 0);
        assert!(branch.join("session.json").is_file() && !folder.exists());
        // It records no import, so an earlier build reads it too.
        assert_eq!(
            crate::session::manifest_at(&branch).unwrap().schema_version,
            3
        );
        assert!(branch_revision(&session, &plan.seats[0].branch, 0).is_err());
        assert!(branch_revision(&session, "crystal-branch-x", 0).is_err());
    }

    /// The plan has the path the session was opened by. Through another mount
    /// or link that is another path to the same folder, and no copy.
    #[test]
    #[cfg(unix)]
    fn a_session_opened_by_another_path_is_not_a_copy() {
        let (scratch, session) = session("hunts-mounts");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let alias = scratch.0.join("alias");
        std::os::unix::fs::symlink(session.directory.parent().unwrap(), &alias).unwrap();
        let mut other = plan.clone();
        let name = session.directory.file_name().unwrap();
        other.folder = alias.join(name).to_str().map(str::to_owned);
        let file = session.directory.join(HUNTS).join(&plan.id).join(PLAN);
        fs::write(file, serde_json::to_vec(&other).unwrap()).unwrap();
        let recovered = recover(&session).unwrap();
        assert!(recovered.elsewhere.is_empty());
        assert_eq!(recovered.finds.len(), 1);
        assert!(!branch.exists());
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
    fn a_moved_session_names_the_old_place_and_does_not_look_there() {
        let (scratch, session) = session("hunts-moved");
        let plan = planned(&session, &[0]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        let old = session.directory.parent().unwrap().to_owned();
        let session = moved(&scratch, session);
        let before = everything(&old);
        for _ in 0..2 {
            let recovered = recover(&session).unwrap();
            assert_eq!(recovered.missing, [(plan.clone(), old.clone())]);
            assert!(recovered.finds.is_empty() && recovered.branches.is_empty());
            assert_eq!(everything(&old), before);
        }
        // Moved as well, it is found, and its find comes home.
        let name = session.directory.with_file_name(&plan.seats[0].branch);
        fs::rename(&branch, &name).unwrap();
        let recovered = recover(&session).unwrap();
        assert_eq!((recovered.finds.len(), recovered.missing.len()), (1, 0));
        assert_eq!(listed(&session), 1);
        assert!(!name.exists());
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
            planned(&session, &[5]);
            let newer = recover(&session).unwrap().missing;
            for (newer, _) in newer.iter().filter(|(newer, _)| newer.id != plan.id) {
                finished(&session.directory, newer, &[], &[]).unwrap();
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

    /// Whatever place a plan names, only a name beside the session is used.
    #[test]
    fn a_plan_leads_to_no_other_place() {
        let (scratch, session) = session("hunts-places");
        let far = scratch.0.join("far");
        fs::create_dir(&far).unwrap();
        // A copy of the session with the plan and a finished branch, far away.
        let mut plan = planned(&session, &[0]);
        copy(&session.directory, &far.join("other"));
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        fs::rename(&branch, far.join(&plan.seats[0].branch)).unwrap();
        let before = everything(&far);
        let file = session.directory.join(HUNTS).join(&plan.id).join(PLAN);
        let far = far.join("other").to_str().unwrap().to_owned();
        for place in [&far, r"\\host\share\other", r"C:\other", "..", "/", ""] {
            plan.folder = Some(place.into());
            fs::write(&file, serde_json::to_vec(&plan).unwrap()).unwrap();
            let recovered = recover(&session).unwrap();
            assert_eq!(recovered.missing.len(), 1, "{place}");
            assert_eq!(recovered.missing[0].0, plan);
            assert!(recovered.finds.is_empty() && recovered.elsewhere.is_empty());
        }
        assert_eq!(everything(&scratch.0.join("far")), before);
        // One of that name beside the session is the one that made the plan.
        plan.folder = Some(far);
        fs::write(&file, serde_json::to_vec(&plan).unwrap()).unwrap();
        let other = session.directory.with_file_name("other");
        copy(&session.directory, &other);
        let recovered = recover(&session).unwrap();
        assert_eq!(recovered.elsewhere, [(plan, other)]);
    }

    /// Links in a session or in a branch lead nowhere.
    #[test]
    #[cfg(unix)]
    fn a_link_in_a_session_is_not_written_through() {
        use std::os::unix::fs::symlink;
        let (scratch, session) = session("hunts-links");
        let plan = planned(&session, &[0]);
        let out = scratch.0.join("out");
        fs::create_dir(&out).unwrap();
        fs::write(out.join(SETTLED), b"somebody's own").unwrap();
        fs::write(out.join("state.json"), b"somebody's own").unwrap();
        let before = everything(&out);

        let hunt = session.directory.join(HUNTS).join(&plan.id);
        let aside = scratch.0.join("aside");
        fs::rename(&hunt, &aside).unwrap();
        symlink(&out, &hunt).unwrap();
        assert!(set_aside(&session.directory, &plan.id).is_err());
        fs::remove_file(&hunt).unwrap();
        fs::rename(&aside, &hunt).unwrap();
        set_aside(&session.directory, &plan.id).unwrap();

        let directory = session.directory.clone();
        drop(session);
        let id = checkpoint(&directory, A);
        let session = Session::open(&directory).unwrap();
        let find = session.directory.join("finds").join(&id);
        let _ = fs::remove_dir_all(&find);
        fs::create_dir_all(find.parent().unwrap()).unwrap();
        symlink(&out, &find).unwrap();
        assert!(finds::set_aside(&session.directory, &id).is_err());
        assert_eq!(everything(&out), before);

        // A branch with one stays, and nothing is brought from behind it.
        let plan = planned(&session, &[1]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        fs::rename(branch.join("checkpoints"), &aside).unwrap();
        symlink(&aside, branch.join("checkpoints")).unwrap();
        fs::remove_file(&find).unwrap();
        let recovered = recover(&session).unwrap();
        assert!(recovered.branches[0].why.contains("is a link"));
        assert!(recovered.finds.is_empty() && branch.exists());
    }

    /// The plan of one worker alone, which has no branch.
    fn alone(session: &Session, wait: u32) -> Plan {
        let mut plan = planned(session, &[wait]);
        let file = session.directory.join(HUNTS).join(&plan.id).join(PLAN);
        plan.seats[0].branch.clear();
        fs::write(file, serde_json::to_vec(&plan).unwrap()).unwrap();
        plan
    }

    /// The hunts that are named, with what they lost, and that they still are
    /// after more looks and another hunt.
    fn open(session: &Session) -> Vec<(String, Vec<u32>)> {
        let recovered = recover(session).unwrap();
        recovered
            .hunts
            .iter()
            .map(|plan| {
                let lost = recovered.lost[&plan.id].iter().copied();
                (plan.id.clone(), lost.collect())
            })
            .collect()
    }

    /// A hunt that never reported, or that lost an encounter, stays named
    /// whatever is looked at or planned, until it is played again or let go.
    #[test]
    fn a_hunt_stays_named_until_it_is_played_again_or_set_aside() {
        let (_scratch, session) = session("hunts-alone");
        let first = alone(&session, 3);
        let named = |lost: &[u32]| vec![(first.id.clone(), lost.to_vec())];
        assert_eq!(open(&session), named(&[]));
        finished(&session.directory, &first, &[], &[]).unwrap();
        assert_eq!(open(&session), []);
        finished(&session.directory, &first, &[3], &[]).unwrap();
        assert_eq!(open(&session), named(&[3]));

        // None of these meets what it met.
        let other = |change: &dyn Fn(&mut Plan), wait: u32, through: &[u32]| {
            let mut plan = alone(&session, wait);
            change(&mut plan);
            finished(&session.directory, &plan, &[], through).unwrap();
        };
        other(&|_| {}, 4, &[4]);
        other(&|_| {}, 3, &[]);
        other(&|plan| plan.frames -= 1, 3, &[3]);
        other(&|plan| plan.target = "shiny".into(), 3, &[3]);
        other(&|plan| plan.pass_shinies = true, 3, &[3]);
        other(&|plan| plan.base_save_sha256.clear(), 3, &[3]);
        other(&|plan| plan.engine.push('+'), 3, &[3]);
        assert_eq!(open(&session), named(&[3]));
        other(&|plan| plan.frames += 1, 3, &[3]);
        assert_eq!(open(&session), []);

        let second = alone(&session, 5);
        assert_eq!(open(&session).len(), 1);
        set_aside(&session.directory, &second.id).unwrap();
        assert_eq!(open(&session), []);
    }

    /// Of several workers each has to be played again, or have its find here.
    #[test]
    fn every_wait_of_a_hunt_is_made_up_for_by_itself() {
        let (_scratch, session) = session("hunts-made-up-for");
        let plan = planned(&session, &[0, 1, 2]);
        let branch = started(&session, &plan, 1);
        checkpoint(&branch, A);
        assert_eq!(recover(&session).unwrap().missing.len(), 1);
        for (wait, left) in [(0, 1), (2, 0)] {
            let again = alone(&session, wait);
            finished(&session.directory, &again, &[], &[wait]).unwrap();
            assert_eq!(recover(&session).unwrap().missing.len(), left);
        }
    }

    /// Two encounters were lost, and one of them came home after all.
    #[test]
    fn a_lost_wait_is_not_waited_for_once_its_find_is_home() {
        let (_scratch, session) = session("hunts-lost-home");
        let plan = planned(&session, &[0, 1]);
        let branch = started(&session, &plan, 0);
        checkpoint(&branch, A);
        finished(&session.directory, &plan, &[0, 1], &[]).unwrap();
        assert_eq!(open(&session), [(plan.id.clone(), vec![1])]);
        // On disk too, also when the find is not here any more.
        assert_eq!(settled(&session.directory, &plan.id).lost, [1].into());
    }

    /// The game keeps scratch values in save RAM, so a checkpoint's differs
    /// from the revision it was played from. It is the same hunt's find.
    #[test]
    fn a_find_belongs_to_its_plan_whatever_its_save_ram_holds() {
        let (_scratch, session) = session("hunts-scratch");
        let plan = alone(&session, 3);
        let mut ram = session.save.clone();
        ram[0x07] ^= 0xff;
        let label = finds::label(A.0, &Dvs::from_packed(A.1));
        session
            .checkpoint("engine", 9, &label, &state(), &ram)
            .unwrap();
        let find = finds::list(&session.directory).unwrap().remove(0).find;
        assert_eq!((&find.hunt, find.wait), (&plan.id, 3));
        assert_eq!(find.base_save_sha256, plan.base_save_sha256);
        assert_eq!(open(&session), []);
        // Without its plan, the save it names still has the right hash.
        fs::remove_dir_all(session.directory.join(HUNTS)).unwrap();
        let find = finds::list(&session.directory).unwrap().remove(0).find;
        assert_eq!(find.base_save_sha256, plan.base_save_sha256);
    }

    #[test]
    fn a_hunt_from_an_older_revision_leaves_the_session_as_it_is() {
        let (_scratch, mut session) = session("hunts-older");
        let old = session.save.clone();
        session.persist(&crystal_save(&[STARTER, B])).unwrap();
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
        let plan = Plan::new(&session, &engine, &asked, &[0], 0).unwrap();
        let plan = (*plan.publish(&session).unwrap()).clone();
        let branch = started(&session, &plan, 0);
        assert_eq!(Session::open(&branch).unwrap().save, old);
        checkpoint(&branch, A);
        assert_eq!(recover(&session).unwrap().finds.len(), 1);
        assert_eq!(session.revision(), 1);
        let find = finds::list(&session.directory).unwrap().remove(0).find;
        assert_eq!(find.base_revision, 0);
        assert!(session.moved_past(&old, 0));
        assert!(Plan::new(&session, &engine, &asked, &[0], 7).is_err());
    }

    #[test]
    fn a_later_hunt_from_the_same_save_takes_the_lowest_free_waits() {
        let (_scratch, mut session) = session("hunts-waits");
        let next = |session: &Session, workers| {
            let base = game::sha256(session.newest_save());
            free_waits(&session.directory, &base, workers, false)
        };
        assert_eq!(next(&session, 1).unwrap(), 0);
        let base = game::sha256(session.newest_save());
        assert_eq!(free_waits(&session.directory, &base, 1, true).unwrap(), 1);
        planned(&session, &[0, 1, 2]);
        assert_eq!(next(&session, 1).unwrap(), 3);
        planned(&session, &[7]);
        planned(&session, &[4]);
        assert_eq!(next(&session, 1).unwrap(), 3);
        assert_eq!(next(&session, 2).unwrap(), 5);
        assert_eq!(next(&session, 3).unwrap(), 8);
        // One that was named at the very end uses up nothing else.
        planned(&session, &[MAX_WAIT]);
        assert_eq!(next(&session, 3).unwrap(), 8);
        let most = MAX_WAIT as usize - 8;
        assert_eq!(next(&session, most).unwrap(), 8);
        let error = next(&session, most + 1).unwrap_err().to_string();
        assert!(error.contains("too many of the waits"), "{error}");
        // Another save plays other encounters after every wait.
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        assert_eq!(next(&session, 3).unwrap(), 0);
    }

    /// What is in a plan is printed in commands, so nothing else than names
    /// gets into one, also not into one that is only read.
    #[test]
    fn a_plan_holds_only_plain_names() {
        let (_scratch, session) = session("hunts-plain");
        let good = planned(&session, &[0]);
        let changes: [fn(&mut Plan); 3] = [
            |plan| plan.map = "ROUTE_29; touch PWNED #".into(),
            |plan| plan.method = "grass $(id)".into(),
            |plan| plan.target = "species:1'".into(),
        ];
        for change in changes {
            let mut plan = good.clone();
            change(&mut plan);
            let file = session.directory.join(HUNTS).join(&plan.id).join(PLAN);
            fs::write(file, serde_json::to_vec(&plan).unwrap()).unwrap();
            assert!(load_plan(&session.directory, &plan.id).is_err());
            plan.id = format!("hunt-{}", unique_name().unwrap());
            assert!(plan.publish(&session).is_err());
        }
    }

    /// A branch is never removed with something in it that was saved,
    /// exported, sealed, or proven there.
    #[test]
    fn a_branch_with_a_result_of_its_own_stays() {
        let (_scratch, session) = session("hunts-results");
        for folder in ["exports", "keeps", "proofs"] {
            let plan = planned(&session, &[0]);
            let branch = started(&session, &plan, 0);
            fs::create_dir_all(branch.join(folder).join("something")).unwrap();
            let recovered = recover(&session).unwrap();
            assert!(recovered.open(), "{folder}");
            assert!(branch.join(folder).join("something").is_dir());
            fs::remove_dir_all(&branch).unwrap();
        }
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
