//! What a hunt met and must not lose: the plan it plays, each find, and what
//! the player decided about it.
//!
//! Everything here is a folder in the player's session, published like a
//! revision: staged, flushed, renamed, and read back.
//!
//! ```text
//! hunts/hunt-ID/plan.json        what each worker of a hunt will play
//! finds/checkpoint-ID/find.json  what was met; never rewritten
//! finds/checkpoint-ID/state.json undecided, caught, or set aside
//! ```
//!
//! A find is named by its engine checkpoint, and the way there from power-on
//! is that checkpoint's route. The checkpoint comes first and its label names
//! the Pokemon, so a find whose record was never written is still a find. A
//! state that is missing or cannot be read is undecided.
//!
//! The functions take a session's folder. The caller owns the session, by its
//! lock or through its worker.

use super::{
    Manifest, Session, branches_for,
    checkpoint::{self, Origin, Receipt},
    durable,
    evidence::{self, Way},
    read_manifest, remove_settled_branch,
    store::{self, publish, unique_name},
};
use crate::{
    Result,
    game::{self, Dvs, Game, gen2_shiny},
    search,
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    fs,
    path::{Path, PathBuf},
};

pub const SCHEMA: u32 = 1;
const MAX_RECORD: usize = 65536;
/// Starts the label of every checkpoint a wild hunt keeps. Before finds had
/// a state this was the whole label.
pub const LABEL: &str = "hunt-match";
const HUNTS: &str = "hunts";
const FINDS: &str = "finds";
const FIND: &str = "find.json";
const STATE: &str = "state.json";
/// Which older match checkpoints the player has been told about.
const OLDER: &str = "older-matches.json";

/// The label of a find's checkpoint: the species, and four hexadecimal digits
/// for Attack, Defense, Speed, and Special.
pub fn label(species_index: u8, dvs: &Dvs) -> String {
    format!(
        "{LABEL} {species_index} {:x}{:x}{:x}{:x}",
        dvs.attack, dvs.defense, dvs.speed, dvs.special
    )
}

fn from_label(label: &str) -> Option<(u8, Dvs)> {
    let (species, dvs) = label.strip_prefix(LABEL)?.trim_start().split_once(' ')?;
    let packed = u16::from_str_radix(dvs, 16)
        .ok()
        .filter(|_| dvs.len() == 4)?;
    Some((
        species.parse().ok()?,
        Dvs::from_packed(packed.to_be_bytes()),
    ))
}

/// Why a hunt stopped for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// It is what was hunted.
    Match,
    /// Shiny, and not the target.
    OtherShiny,
    /// Shiny, in a kind of battle the hunt cannot catch in.
    UnplayedShiny,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Find {
    pub schema_version: u32,
    pub session_id: String,
    pub game_id: String,
    pub rom_sha256: String,
    /// Its checkpoint in this session. For an Odd Egg that is the point in
    /// front of the Day-Care Man, and `delay` says how long to wait there.
    pub checkpoint: String,
    pub delay: Option<u32>,
    /// The hunt that met it. Catching one of a hunt's finds settles them all.
    pub hunt: String,
    /// The worker that met it, from 0, and the frames that worker waited.
    pub worker: u32,
    pub wait: u32,
    /// The player's revision the hunt played from; 0 is the starting save.
    pub base_revision: u64,
    pub base_save_sha256: String,
    /// Frames from power-on.
    pub frame: u64,
    pub kind: Kind,
    /// As the command line takes them. Empty when only the checkpoint is left.
    pub method: String,
    pub map: String,
    pub target: String,
    pub frames: u64,
    pub species_index: u8,
    pub level: Option<u8>,
    pub shiny: bool,
    pub dvs: Dvs,
    pub held_item: Option<u8>,
    pub memory_sha256: Option<String>,
    /// The worker's branch it was copied from.
    pub origin: Option<Origin>,
}

impl Find {
    pub fn target_met(&self) -> bool {
        self.kind == Kind::Match
    }

    /// Best first: the target, then a shiny, then the DV total, then the
    /// lower worker and the older checkpoint, so that the order is fixed.
    pub fn rank(&self) -> impl Ord + use<> {
        let total = search::score(&self.dvs).0;
        Reverse((
            self.target_met(),
            self.shiny,
            total,
            Reverse((self.worker, self.checkpoint.clone())),
        ))
    }

    /// Whether this is the encounter at `frame` of a run from `base_save`.
    pub fn is_at(
        &self,
        base_save: &str,
        frame: u64,
        species: Option<u8>,
        dvs: Option<Dvs>,
    ) -> bool {
        self.base_save_sha256 == base_save
            && self.frame == frame
            && Some(self.species_index) == species
            && Some(self.dvs) == dvs
    }

    /// Stands for a find of which only the folder is left to read. The player
    /// still has to decide about it.
    fn unread(checkpoint: &str, manifest: &Manifest) -> Self {
        Self {
            schema_version: SCHEMA,
            session_id: manifest.session_id.clone(),
            game_id: manifest.game_id.clone(),
            rom_sha256: manifest.rom_sha256.clone(),
            checkpoint: checkpoint.into(),
            delay: None,
            hunt: checkpoint.into(),
            worker: 0,
            wait: 0,
            base_revision: 0,
            base_save_sha256: String::new(),
            frame: 0,
            kind: Kind::UnplayedShiny,
            method: String::new(),
            map: String::new(),
            target: String::new(),
            frames: 0,
            species_index: 0,
            level: None,
            shiny: false,
            dvs: Dvs::from_packed([0, 0]),
            held_item: None,
            memory_sha256: None,
            origin: None,
        }
    }

    /// What its checkpoint alone says. None when it is not a find's.
    fn from_receipt(receipt: &Receipt, game_id: &str) -> Option<Self> {
        let (species_index, dvs) = from_label(&receipt.label)?;
        let shiny = gen2_shiny(&dvs);
        Some(Self {
            schema_version: SCHEMA,
            session_id: receipt.session_id.clone(),
            game_id: game_id.into(),
            rom_sha256: receipt.rom_sha256.clone(),
            checkpoint: receipt.id.clone(),
            delay: None,
            hunt: receipt.id.clone(),
            worker: 0,
            wait: 0,
            base_revision: receipt.save_revision,
            base_save_sha256: receipt.save_sha256.clone(),
            frame: receipt.frame,
            // What was asked for went with the record. Either way it is kept.
            kind: if shiny { Kind::OtherShiny } else { Kind::Match },
            method: String::new(),
            map: String::new(),
            target: if shiny {
                "shiny".into()
            } else {
                format!("species:{species_index}")
            },
            frames: 20_000,
            species_index,
            level: None,
            shiny,
            dvs,
            held_item: None,
            memory_sha256: None,
            origin: receipt.origin.clone(),
        })
    }
}

/// What the player decided about a find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Undecided,
    /// The first published revision that holds it.
    Caught {
        revision: u64,
    },
    SetAside,
}

#[derive(Serialize, Deserialize)]
struct StateFile {
    schema_version: u32,
    checkpoint: String,
    #[serde(flatten)]
    state: State,
}

fn state_bytes(checkpoint: &str, state: State) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec_pretty(&StateFile {
        schema_version: SCHEMA,
        checkpoint: checkpoint.into(),
        state,
    })?)
}

/// A find that was read back from the disk of the session it names, with its
/// checkpoint and the way there. Only this module makes one, so holding it is
/// what allows other workers to be stopped or a ball to be thrown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept(Find);

impl Kept {
    pub fn find(&self) -> &Find {
        &self.0
    }
}

/// A find as a listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub find: Find,
    pub state: State,
    /// What of it cannot be read. It is listed all the same.
    pub trouble: Option<String>,
}

fn folder(session: &Path, checkpoint: &str) -> Result<PathBuf> {
    Ok(session
        .join(FINDS)
        .join(evidence::checkpoint_name(checkpoint)?))
}

fn load(session: &Path, checkpoint: &str) -> Result<Find> {
    let find: Find = serde_json::from_slice(&game::read_bounded(
        &folder(session, checkpoint)?.join(FIND),
        MAX_RECORD,
        "find",
    )?)?;
    if find.schema_version != SCHEMA || find.checkpoint != checkpoint {
        return Err("The find's record does not match its folder".into());
    }
    Ok(find)
}

fn load_state(session: &Path, checkpoint: &str) -> State {
    folder(session, checkpoint)
        .and_then(|folder| game::read_bounded(&folder.join(STATE), MAX_RECORD, "find state"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<StateFile>(&bytes).ok())
        .filter(|file| file.schema_version == SCHEMA && file.checkpoint == checkpoint)
        .map_or(State::Undecided, |file| file.state)
}

/// Keep `find` in `session`, whose checkpoint is already there, with the way
/// to it, and read all of it back. A second call finishes a first one that
/// was cut short.
pub fn record(session: &Path, find: &Find, way: Option<&Way>) -> Result<Kept> {
    if let Some(way) = way {
        evidence::save_route(session, &find.checkpoint, way)?;
    }
    if load(session, &find.checkpoint).ok().as_ref() != Some(find) {
        publish(
            &session.join(FINDS),
            evidence::checkpoint_name(&find.checkpoint)?,
            &[
                (FIND, &serde_json::to_vec_pretty(find)?),
                (STATE, &state_bytes(&find.checkpoint, State::Undecided)?),
            ],
        )?;
    }
    read_back(session, find, way)
}

fn read_back(session: &Path, find: &Find, way: Option<&Way>) -> Result<Kept> {
    checkpoint::load_verified(
        &session.join("checkpoints"),
        &find.checkpoint,
        &find.session_id,
        &find.rom_sha256,
    )?;
    if load(session, &find.checkpoint)? != *find {
        return Err("The find reads back differently".into());
    }
    if let Some(way) = way
        && evidence::load_route(session, &find.checkpoint)? != *way
    {
        return Err("The way to the find reads back differently".into());
    }
    Ok(Kept(find.clone()))
}

fn names(directory: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        if let Some(name) = name.to_str().filter(|name| !name.starts_with(".pending-")) {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}

fn receipt(session: &Path, id: &str) -> Result<Receipt> {
    let receipt: Receipt = serde_json::from_slice(&game::read_bounded(
        &session.join("checkpoints").join(id).join("receipt.json"),
        MAX_RECORD,
        "checkpoint receipt",
    )?)?;
    if receipt.id != id {
        return Err("The checkpoint's receipt does not name it".into());
    }
    Ok(receipt)
}

/// The checkpoints of `session` that are finds, whether or not their record
/// was written. One that cannot be read counts when it has a record.
fn marked(session: &Path) -> Result<Vec<String>> {
    let mut found = names(&session.join(FINDS))?;
    for id in names(&session.join("checkpoints"))? {
        if !found.contains(&id)
            && receipt(session, &id).is_ok_and(|receipt| from_label(&receipt.label).is_some())
        {
            found.push(id);
        }
    }
    Ok(found)
}

/// Whether a session holds a find or an older match checkpoint. A checkpoint
/// that cannot be read may be one.
pub(super) fn held_by(session: &Path) -> Result<bool> {
    if !names(&session.join(FINDS))?.is_empty() {
        return Ok(true);
    }
    Ok(names(&session.join("checkpoints"))?
        .iter()
        .any(|id| receipt(session, id).map_or(true, |receipt| receipt.label.starts_with(LABEL))))
}

/// Every find in the session, best first. One whose record or checkpoint
/// cannot be read is listed with what is wrong with it.
pub fn list(session: &Path) -> Result<Vec<Entry>> {
    let manifest = read_manifest(session)?;
    let mut entries = Vec::new();
    for id in marked(session)? {
        let checked = checkpoint::load_verified(
            &session.join("checkpoints"),
            &id,
            &manifest.session_id,
            &manifest.rom_sha256,
        );
        let find = load(session, &id).or_else(|error| {
            receipt(session, &id)
                .ok()
                .and_then(|receipt| Find::from_receipt(&receipt, &manifest.game_id))
                .ok_or(error)
        });
        let mut trouble = checked.err().map(|error| error.to_string());
        let find = find.unwrap_or_else(|error| {
            trouble = Some(format!("Its record cannot be read: {error}"));
            Find::unread(&id, &manifest)
        });
        entries.push(Entry {
            state: load_state(session, &id),
            trouble,
            find,
        });
    }
    entries.sort_by_key(|entry| entry.find.rank());
    Ok(entries)
}

/// Write a find's state and read it back.
fn decide(session: &Path, find: &Find, state: State) -> Result<()> {
    if load(session, &find.checkpoint).is_err() {
        let folder = folder(session, &find.checkpoint)?;
        if folder.exists() {
            // The record is damaged and stays as it is; the state beside it
            // is written all the same.
        } else {
            record(session, find, None)?;
        }
    }
    durable::replace(
        &folder(session, &find.checkpoint)?.join(STATE),
        &state_bytes(&find.checkpoint, state)?,
    )?;
    if load_state(session, &find.checkpoint) != state {
        return Err("The find's state reads back differently".into());
    }
    Ok(())
}

/// The player does not want this one now. Nothing is deleted and it can still
/// be caught.
pub fn set_aside(session: &Path, checkpoint: &str) -> Result<Find> {
    let entry = list(session)?
        .into_iter()
        .find(|entry| entry.find.checkpoint == checkpoint)
        .ok_or_else(|| format!("{checkpoint} is not a find of this session"))?;
    match entry.state {
        State::Caught { revision } => {
            return Err(format!("{checkpoint} was already caught, in revision {revision}").into());
        }
        State::SetAside => {}
        State::Undecided => decide(session, &entry.find, State::SetAside)?,
    }
    Ok(entry.find)
}

/// How many Pokemon with this species and these DVs a save's party holds.
fn count(game: Game, find: &Find, save: &[u8]) -> Result<usize> {
    let summary = game.inspect_save(save)?;
    Ok(summary
        .party
        .iter()
        .filter(|member| member.species_index == find.species_index && member.dvs == find.dvs)
        .count())
}

/// The published revisions after the find's own start that hold it: their
/// party has one more such Pokemon than the save the hunt played from.
pub fn held_in(session: &Path, find: &Find) -> Result<Vec<u64>> {
    let manifest = read_manifest(session)?;
    let game = Game::from_id(&manifest.game_id).ok_or("Unsupported session game")?;
    let root = session.join("revisions");
    let read = |sequence: u64, path: &Path| {
        store::read_revision(path, &manifest.session_id, game, sequence).map(|(_, save)| save)
    };
    let (revisions, _) = store::published(&root)?;
    let before = if find.base_revision == 0 {
        game::read_bounded(&session.join("working.sav"), game.save_bytes(), "save")?
    } else {
        let sequence = find.base_revision;
        read(sequence, &root.join(format!("revision-{sequence:020}")))?
    };
    let before = count(game, find, &before)?;
    // A damaged revision holds nothing that can be shown.
    Ok(revisions
        .into_iter()
        .filter(|&(sequence, ref path)| {
            sequence > find.base_revision
                && read(sequence, path)
                    .and_then(|save| count(game, find, &save))
                    .is_ok_and(|after| after > before)
        })
        .map(|(sequence, _)| sequence)
        .collect())
}

/// Note a catch that is saved, published, and read back here from `revision`.
/// The hunt it came from is settled: its other undecided finds are set aside,
/// and returned.
pub fn caught(session: &Path, checkpoint: &str, revision: u64) -> Result<Vec<Find>> {
    let entries = list(session)?;
    let entry = entries
        .iter()
        .find(|entry| entry.find.checkpoint == checkpoint)
        .ok_or_else(|| format!("{checkpoint} is not a find of this session"))?;
    if !held_in(session, &entry.find)?.contains(&revision) {
        return Err(format!("Revision {revision} does not hold {checkpoint}").into());
    }
    if entry.state != (State::Caught { revision }) {
        decide(session, &entry.find, State::Caught { revision })?;
    }
    let mut others = Vec::new();
    for other in &entries {
        if other.find.hunt == entry.find.hunt
            && other.find.checkpoint != checkpoint
            && other.state == State::Undecided
        {
            decide(session, &other.find, State::SetAside)?;
            others.push(other.find.clone());
        }
    }
    Ok(others)
}

/// Mark undecided finds that a published revision already holds: they were
/// caught in the window, or by a run that ended before it could say so. The
/// others of the same hunt stay undecided, because nobody was told of them.
pub fn reconcile(session: &Path) -> Result<Vec<Entry>> {
    let mut entries = list(session)?;
    for entry in &mut entries {
        // A find that was set aside can be caught later too, and that run may
        // have ended between the save and this record. Without the save it
        // started from nothing shows that it was caught.
        if !matches!(entry.state, State::Caught { .. })
            && let Ok(held) = held_in(session, &entry.find)
            && let Some(&revision) = held.first()
        {
            entry.state = State::Caught { revision };
            decide(session, &entry.find, entry.state)?;
        }
    }
    Ok(entries)
}

#[derive(Serialize, Deserialize)]
struct Older {
    schema_version: u32,
    checkpoints: Vec<String>,
}

/// Match checkpoints from before finds had a state. They have none, and they
/// stop nothing. With `once`, only those not named by an earlier call.
pub fn older_matches(session: &Path, once: bool) -> Result<Vec<String>> {
    let path = session.join(OLDER);
    let told = game::read_bounded(&path, 1 << 20, "older matches")
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Older>(&bytes).ok())
        .map_or_else(Vec::new, |older| older.checkpoints);
    let mut found = Vec::new();
    for id in names(&session.join("checkpoints"))? {
        if receipt(session, &id).is_ok_and(|receipt| receipt.label == LABEL) {
            found.push(id);
        }
    }
    if !once {
        return Ok(found);
    }
    let new: Vec<_> = found
        .iter()
        .filter(|id| !told.contains(id))
        .cloned()
        .collect();
    if !new.is_empty() {
        let older = Older {
            schema_version: SCHEMA,
            checkpoints: found,
        };
        durable::replace(&path, &serde_json::to_vec_pretty(&older)?)?;
    }
    Ok(new)
}

/// One worker of a hunt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Seat {
    /// Frames it waits before its first step.
    pub wait: u32,
    /// The folder of its branch, beside the player's session.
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
    /// A hunt from the session's newest save, with one seat for each wait.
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

    /// Put the plan on disk in the session it is for, and read it back.
    pub fn publish(self, session: &Session) -> Result<Planned> {
        publish(
            &session.directory.join(HUNTS),
            &self.id,
            &[("plan.json", &serde_json::to_vec_pretty(&self)?)],
        )?;
        if load_plan(&session.directory, &self.id)? != self {
            return Err("The hunt's plan reads back differently".into());
        }
        Ok(Planned(self))
    }
}

pub fn load_plan(session: &Path, id: &str) -> Result<Plan> {
    let plan: Plan = serde_json::from_slice(&game::read_bounded(
        &session.join(HUNTS).join(id).join("plan.json"),
        1 << 20,
        "hunt plan",
    )?)?;
    if plan.schema_version != SCHEMA || plan.id != id {
        return Err("The hunt's plan does not match its folder".into());
    }
    Ok(plan)
}

/// Copy the find at `id` in a worker's branch into the player's session and
/// read it back there. Done before, or half done, it is finished.
pub fn import(
    parent: &Path,
    branch: &Path,
    id: &str,
    seat: Option<(&Plan, usize)>,
) -> Result<Kept> {
    let manifest = read_manifest(parent)?;
    let branch_id = branch
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Invalid branch folder")?;
    let origin = Origin {
        session_id: branch_id.into(),
        checkpoint: id.into(),
    };
    let source = checkpoint::load_verified(
        &branch.join("checkpoints"),
        id,
        branch_id,
        &manifest.rom_sha256,
    )?;
    let way = match evidence::load_route(branch, id) {
        Ok(way) => Some(way),
        Err(_) if !branch.join("routes").join(id).exists() => None,
        Err(error) => return Err(error),
    };
    let mut find = match load(branch, id) {
        Ok(find) => find,
        Err(_) => {
            // The run ended between the checkpoint and its record.
            let mut find = Find::from_receipt(&source.receipt, &manifest.game_id)
                .ok_or("The checkpoint is not a find's")?;
            match seat {
                Some((plan, worker)) => {
                    find.hunt.clone_from(&plan.id);
                    find.worker = u32::try_from(worker)?;
                    find.wait = plan.seats[worker].wait;
                    find.base_revision = plan.base_revision;
                    find.base_save_sha256.clone_from(&plan.base_save_sha256);
                    find.method.clone_from(&plan.method);
                    find.map.clone_from(&plan.map);
                    find.frames = plan.frames;
                }
                None => find.base_revision = branched_from(branch)?,
            }
            find
        }
    };
    // Reuse the copy an interrupted import made.
    let mut copy = None;
    for known in names(&parent.join("checkpoints"))? {
        if receipt(parent, &known).is_ok_and(|receipt| receipt.origin.as_ref() == Some(&origin))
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
    record(parent, &find, way.as_ref())
}

/// The revision a hunt's branch started from, from its manifest.
fn branched_from(branch: &Path) -> Result<u64> {
    read_manifest(branch)?
        .parent
        .and_then(|parent| {
            parent
                .checkpoint
                .strip_prefix(super::FROM_REVISION)?
                .parse()
                .ok()
        })
        .ok_or_else(|| "The branch does not name the revision it started from".into())
}

/// Copy everything a worker's branch found into the player's session, read it
/// back there, and only then remove the branch. On any error it stays.
pub fn settle(parent: &Path, branch: &Path, seat: Option<(&Plan, usize)>) -> Result<Vec<Kept>> {
    let mut kept = Vec::new();
    for id in marked(branch)? {
        kept.push(import(parent, branch, &id, seat)?);
    }
    // Anything marked as a match that is not among them, or a checkpoint that
    // cannot be read, may be a find.
    for id in names(&branch.join("checkpoints"))? {
        let imported = |kept: &Kept| {
            let origin = kept.0.origin.as_ref();
            origin.is_some_and(|origin| origin.checkpoint == id)
        };
        if !kept.iter().any(imported)
            && receipt(branch, &id).map_or(true, |receipt| receipt.label.starts_with(LABEL))
        {
            return Err(format!("Checkpoint {id} could not be read").into());
        }
    }
    if branch.join("session.json").exists() {
        remove_settled_branch(branch)?;
    } else {
        // Its creation or its removal was cut short. No worker plays without
        // a manifest, and what it held is accounted for above.
        durable::remove_session(branch)?;
    }
    Ok(kept)
}

/// What an earlier hunt that never reported left behind.
#[derive(Debug, Default)]
pub struct Recovered {
    /// Finds brought into the player's session.
    pub finds: Vec<Kept>,
    /// Plans of hunts that were cut short.
    pub hunts: Vec<Plan>,
    /// Branches that stay, and why.
    pub branches: Vec<(PathBuf, String)>,
    /// Plans that cannot be read.
    pub unreadable: Vec<String>,
}

/// Look for branches that earlier hunts of this session left, bring their
/// finds home, and remove what is empty.
pub fn recover(session: &Path) -> Result<Recovered> {
    let session = fs::canonicalize(session)?;
    let root = session.parent().ok_or("The session has no folder")?;
    let mut recovered = Recovered::default();
    // A copied folder has the same id and the same plans. The branches belong
    // to the session that still goes by its name.
    let id = read_manifest(&session)?.session_id;
    let owner = root.join(&id);
    if owner != session && read_manifest(&owner).is_ok_and(|other| other.session_id == id) {
        return Ok(recovered);
    }
    let mut left: Vec<(PathBuf, Option<(usize, usize)>)> = Vec::new();
    let mut plans = Vec::new();
    for id in names(&session.join(HUNTS))? {
        match load_plan(&session, &id) {
            Ok(plan) => {
                for (worker, seat) in plan.seats.iter().enumerate() {
                    let branch = root.join(&seat.branch);
                    if Path::new(&seat.branch).file_name() == Some(seat.branch.as_ref())
                        && branch.is_dir()
                    {
                        left.push((branch, Some((plans.len(), worker))));
                    }
                }
                plans.push(plan);
            }
            Err(_) => recovered.unreadable.push(id),
        }
    }
    // A branch whose plan is damaged still names this session itself.
    for branch in branches_for(&session)? {
        if branched_from(&branch).is_ok() && !left.iter().any(|(known, _)| *known == branch) {
            left.push((branch, None));
        }
    }
    for (branch, seat) in left {
        let seat = seat.map(|(plan, worker)| (&plans[plan], worker));
        if let Some((plan, _)) = seat
            && !recovered.hunts.iter().any(|known| known.id == plan.id)
        {
            recovered.hunts.push(plan.clone());
        }
        match settle(&session, &branch, seat) {
            Ok(kept) => recovered.finds.extend(kept),
            Err(error) => recovered.branches.push((branch, error.to_string())),
        }
    }
    Ok(recovered)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{session::tests::crystal_save, testkit::Scratch};

    const STARTER: (u8, [u8; 2]) = (155, [0x93, 0x4b]);
    const A: (u8, [u8; 2]) = (16, [0xff, 0xfe]);
    const B: (u8, [u8; 2]) = (19, [0xaa, 0xaa]);

    fn session(name: &str) -> (Scratch, Session) {
        let scratch = Scratch::new(name);
        let (rom, save) = (scratch.0.join("rom.gb"), scratch.0.join("import.sav"));
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, crystal_save(&[STARTER])).unwrap();
        let directory =
            super::super::prepare(&rom, Some(&save), &scratch.0.join("sessions")).unwrap();
        let session = Session::open(&directory).unwrap();
        (scratch, session)
    }

    fn state() -> Vec<u8> {
        let platform = game::Platform::GameBoy;
        let mut state = vec![7; platform.state_bytes()];
        state[..4].copy_from_slice(&platform.state_magic().to_le_bytes());
        state
    }

    /// A find of the hunt `hunt` at the session's newest save.
    fn found(session: &Session, hunt: &str, met: (u8, [u8; 2]), worker: u32) -> Find {
        let dvs = Dvs::from_packed(met.1);
        let id = session
            .checkpoint("engine", 50, &label(met.0, &dvs), &state(), &session.save)
            .unwrap();
        let receipt = receipt(&session.directory, &id).unwrap();
        let find = Find {
            hunt: hunt.into(),
            worker,
            kind: Kind::Match,
            ..Find::from_receipt(&receipt, "crystal-en-1.1").unwrap()
        };
        record(&session.directory, &find, None).unwrap();
        find
    }

    fn states(session: &Session) -> BTreeMap<String, State> {
        let entries = list(&session.directory).unwrap();
        entries
            .into_iter()
            .map(|entry| (entry.find.checkpoint, entry.state))
            .collect()
    }

    use std::collections::BTreeMap;

    #[test]
    fn the_rank_is_target_then_shiny_then_dvs_then_worker() {
        let (_scratch, session) = session("finds-rank");
        // A shiny has lower DVs than an ordinary Pokemon can.
        let ordinary = found(&session, "h", A, 0);
        let shiny = found(&session, "h", B, 3);
        let same = found(&session, "h", B, 1);
        let mut other = found(&session, "h", B, 0);
        other.kind = Kind::OtherShiny;
        let mut finds = [&other, &ordinary, &shiny, &same];
        finds.sort_by_key(|find| find.rank());
        assert_eq!(finds, [&same, &shiny, &ordinary, &other]);
    }

    #[test]
    fn catching_one_sets_the_others_of_its_hunt_aside() {
        let (_scratch, mut session) = session("finds-settle");
        let (a, b) = (found(&session, "one", A, 0), found(&session, "one", B, 1));
        let elsewhere = found(&session, "two", B, 0);
        // Not caught before a published revision holds it.
        assert!(caught(&session.directory, &a.checkpoint, 1).is_err());
        session
            .persist(&crystal_save(&[STARTER, (21, [1, 1])]))
            .unwrap();
        assert!(caught(&session.directory, &a.checkpoint, 1).is_err());
        assert!(
            states(&session)
                .values()
                .all(|state| *state == State::Undecided)
        );

        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        let others = caught(&session.directory, &a.checkpoint, 2).unwrap();
        assert_eq!(others, std::slice::from_ref(&b));
        let states = states(&session);
        assert_eq!(states[&a.checkpoint], State::Caught { revision: 2 });
        assert_eq!(states[&b.checkpoint], State::SetAside);
        assert_eq!(states[&elsewhere.checkpoint], State::Undecided);
        assert!(set_aside(&session.directory, &a.checkpoint).is_err());
    }

    /// The run ended between A's save and its report.
    #[test]
    fn a_catch_nobody_reported_is_noticed_and_the_other_find_stays_open() {
        let (_scratch, mut session) = session("finds-reconcile");
        let (a, b) = (found(&session, "one", A, 0), found(&session, "one", B, 1));
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        reconcile(&session.directory).unwrap();
        let now = states(&session);
        assert_eq!(now[&a.checkpoint], State::Caught { revision: 1 });
        assert_eq!(now[&b.checkpoint], State::Undecided);
        // The same when it was set aside before it was caught.
        set_aside(&session.directory, &b.checkpoint).unwrap();
        session.persist(&crystal_save(&[STARTER, B])).unwrap();
        reconcile(&session.directory).unwrap();
        let now = states(&session);
        assert_eq!(now[&a.checkpoint], State::Caught { revision: 1 });
        assert_eq!(now[&b.checkpoint], State::Caught { revision: 2 });
    }

    #[test]
    fn a_state_that_is_missing_or_damaged_is_undecided() {
        let (_scratch, session) = session("finds-state");
        let find = found(&session, "one", A, 0);
        let path = session.directory.join("finds").join(&find.checkpoint);
        set_aside(&session.directory, &find.checkpoint).unwrap();
        assert_eq!(states(&session)[&find.checkpoint], State::SetAside);
        for damage in [Some(&b"{"[..]), Some(b""), None] {
            match damage {
                Some(bytes) => fs::write(path.join("state.json"), bytes).unwrap(),
                None => fs::remove_file(path.join("state.json")).unwrap(),
            }
            assert_eq!(states(&session)[&find.checkpoint], State::Undecided);
        }
        // A record that cannot be read either leaves something to decide.
        let record = fs::read(path.join("find.json")).unwrap();
        let receipt = session
            .directory
            .join("checkpoints")
            .join(&find.checkpoint)
            .join("receipt.json");
        let kept = fs::read(&receipt).unwrap();
        fs::write(path.join("find.json"), b"{").unwrap();
        fs::write(&receipt, b"{").unwrap();
        let entries = reconcile(&session.directory).unwrap();
        assert_eq!(entries[0].state, State::Undecided);
        assert!(entries[0].trouble.is_some());
        set_aside(&session.directory, &find.checkpoint).unwrap();
        assert_eq!(states(&session)[&find.checkpoint], State::SetAside);
        fs::write(path.join("find.json"), record).unwrap();
        fs::write(&receipt, kept).unwrap();
        // Setting it aside deleted nothing.
        assert!(session.load_checkpoint(&find.checkpoint, "engine").is_ok());
        // Its record is gone and its checkpoint still says what it is.
        fs::remove_dir_all(&path).unwrap();
        let entries = list(&session.directory).unwrap();
        assert_eq!(entries[0].find.dvs, find.dvs);
        assert_eq!(entries[0].state, State::Undecided);
        set_aside(&session.directory, &find.checkpoint).unwrap();
        assert_eq!(states(&session)[&find.checkpoint], State::SetAside);
    }

    #[test]
    fn older_match_checkpoints_are_named_once_and_are_no_finds() {
        let (_scratch, session) = session("finds-older");
        let old = |label| {
            session
                .checkpoint("engine", 50, label, &state(), &session.save)
                .unwrap()
        };
        let first = old(LABEL);
        old("before odd egg");
        assert!(list(&session.directory).unwrap().is_empty());
        assert_eq!(
            older_matches(&session.directory, true).unwrap(),
            std::slice::from_ref(&first)
        );
        assert!(older_matches(&session.directory, true).unwrap().is_empty());
        let second = old(LABEL);
        assert_eq!(older_matches(&session.directory, true).unwrap(), [second]);
        assert_eq!(older_matches(&session.directory, false).unwrap().len(), 2);
    }

    /// Going back for B after A was saved: a new revision with B and not A,
    /// and the one with A as it was.
    #[test]
    fn going_back_publishes_the_other_find_beside_the_first() {
        let (_scratch, mut session) = session("finds-back");
        let base = crystal_save(&[STARTER, (21, [1, 1])]);
        session.persist(&base).unwrap();
        let with_a = crystal_save(&[STARTER, (21, [1, 1]), A]);
        let with_b = crystal_save(&[STARTER, (21, [1, 1]), B]);
        session.persist(&with_a).unwrap();

        assert!(session.moved_past(&base, 1));
        session.go_back(1, &base).unwrap();
        // A catch that fails saves nothing, and A stays the newest save.
        assert!(!session.would_publish(&base));
        assert_eq!(session.persist(&base).unwrap(), 2);
        assert_eq!(session.revision_save(2).unwrap(), with_a);
        // A checkpoint made here belongs to the older save.
        let id = session
            .checkpoint("engine", 50, "here", &state(), &base)
            .unwrap();
        assert_eq!(receipt(&session.directory, &id).unwrap().save_revision, 1);

        assert_eq!(session.persist(&with_b).unwrap(), 3);
        assert!(!session.gone_back());
        assert_eq!(session.revision_parent(3).unwrap(), Some(1));
        assert_eq!(session.revision_parent(2).unwrap(), Some(1));
        // Both read back after a fresh open, and both can be exported.
        let directory = session.directory.clone();
        drop(session);
        let session = Session::open(&directory).unwrap();
        assert_eq!((session.revision(), &session.save), (3, &with_b));
        for (revision, save) in [(2, &with_a), (3, &with_b)] {
            let path = session.export_revision(revision).unwrap();
            assert_eq!(&fs::read(&path).unwrap(), save);
            let receipt: serde_json::Value =
                serde_json::from_slice(&fs::read(path.with_file_name("receipt.json")).unwrap())
                    .unwrap();
            assert_eq!(receipt["revision"], revision);
        }
        assert!(session.export_revision(4).is_err());
        assert!(session.export_revision(0).is_err());
    }

    /// A copy of a session's folder does not take the finds of the original.
    #[test]
    fn only_the_session_that_was_hunted_in_settles_its_branches() {
        let (scratch, session) = session("finds-copy");
        let branch = super::super::branch_revision(&session, "crystal-branch-left").unwrap();
        let dvs = Dvs::from_packed(A.1);
        Session::open(&branch)
            .unwrap()
            .checkpoint("engine", 9, &label(A.0, &dvs), &state(), &session.save)
            .unwrap();
        let copy = scratch.0.join("sessions/copy");
        fs::create_dir(&copy).unwrap();
        for file in ["session.json", "game.gb", "working.sav"] {
            fs::copy(session.directory.join(file), copy.join(file)).unwrap();
        }
        assert!(recover(&copy).unwrap().finds.is_empty());
        assert!(branch.exists());
        assert_eq!(recover(&session.directory).unwrap().finds.len(), 1);
        assert!(!branch.exists());
        // Under another name, with the original gone, it is the session.
        assert!(recover(&copy).unwrap().finds.is_empty());
    }

    #[test]
    fn going_back_needs_the_save_the_checkpoint_names() {
        let (_scratch, mut session) = session("finds-back-wrong");
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        session.persist(&crystal_save(&[STARTER, A, B])).unwrap();
        assert!(session.go_back(1, &crystal_save(&[STARTER, B])).is_err());
        assert!(session.go_back(3, &crystal_save(&[STARTER])).is_err());
        assert!(!session.gone_back());
    }
}
