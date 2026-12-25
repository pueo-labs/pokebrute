//! What a hunt met and must not lose: each find, and what the player decided
//! about it. `hunts` has the plans and brings the finds of workers home.
//!
//! Everything here is a folder in the player's session, published like a
//! revision: staged, flushed, renamed, and read back.
//!
//! ```text
//! finds/checkpoint-ID/find.json  what was met; never rewritten
//! finds/checkpoint-ID/state.json undecided, caught, or set aside
//! catching.json                  the find a ball is about to be thrown at
//! ```
//!
//! A find is named by its engine checkpoint, and the way there from power-on
//! is that checkpoint's route. The checkpoint comes first and its label names
//! the Pokemon, so a find whose record was never written is still a find. A
//! state that is missing or cannot be read is undecided, and so is a find
//! whose revision no longer reads back with it.
//!
//! One revision settles at most one find. Two finds can be equal in species
//! and DVs, so which one a save holds is known only from the catch that made
//! it: `intend` writes that down before the first ball.
//!
//! The functions take a session's folder. The caller owns the session, by its
//! lock or through its worker.

use super::{
    Manifest,
    checkpoint::{self, Origin, Receipt},
    durable,
    evidence::{self, Way},
    hunts, read_manifest,
    store::{self, publish},
};
use crate::{
    Result,
    game::{self, Dvs, Game, gen2_shiny},
    search,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::OnceCell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

pub const SCHEMA: u32 = 1;
pub(super) const MAX_RECORD: usize = 65536;
/// Starts the label of every checkpoint a wild hunt keeps. Before finds had
/// a state this was the whole label.
pub const LABEL: &str = "hunt-match";
const FINDS: &str = "finds";
const FIND: &str = "find.json";
const STATE: &str = "state.json";
const CATCHING: &str = "catching.json";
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

    /// Fill in what the plan of its hunt knows.
    pub(super) fn planned(&mut self, plan: &hunts::Plan, worker: usize) {
        self.hunt.clone_from(&plan.id);
        self.worker = worker.try_into().unwrap_or(u32::MAX);
        self.wait = plan.seats.get(worker).map_or(0, |seat| seat.wait);
        self.base_revision = plan.base_revision;
        self.base_save_sha256.clone_from(&plan.base_save_sha256);
        self.method.clone_from(&plan.method);
        self.map.clone_from(&plan.map);
        self.frames = plan.frames;
        if self.kind == Kind::Match || plan.target == self.target {
            self.kind = Kind::Match;
            self.target.clone_from(&plan.target);
        }
    }

    /// Whether nothing but how they were met tells the two apart.
    fn twin(&self, other: &Self) -> bool {
        self.checkpoint != other.checkpoint
            && (self.species_index, self.dvs) == (other.species_index, other.dvs)
    }

    /// What its checkpoint alone says. None when it is not a find's.
    pub(super) fn from_receipt(receipt: &Receipt, game_id: &str) -> Option<Self> {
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

/// Set aside not by the player but because another find of the same hunt was
/// caught.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instead {
    /// The find that was caught.
    pub caught: String,
    /// Whether a report that says so was written out.
    pub told: bool,
}

#[derive(Serialize, Deserialize)]
struct StateFile {
    schema_version: u32,
    checkpoint: String,
    #[serde(flatten)]
    state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instead: Option<Instead>,
}

fn state_bytes(checkpoint: &str, state: State, instead: Option<Instead>) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec_pretty(&StateFile {
        schema_version: SCHEMA,
        checkpoint: checkpoint.into(),
        state,
        instead,
    })?)
}

/// A find that was read back from the disk of the session it names, with its
/// checkpoint and the way there. Only this module makes one, so holding it is
/// what allows other workers to be stopped or a ball to be thrown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept(Find);

impl Entry {
    /// Whether a hunt may run from it when it is met again. Not when it is
    /// neither saved nor can be opened: then meeting it is the way to it.
    pub fn may_pass(&self) -> bool {
        match self.state {
            State::Undecided => false,
            State::Caught { .. } => true,
            State::SetAside => self.openable,
        }
    }
}

impl Kept {
    pub fn find(&self) -> &Find {
        &self.0
    }
}

/// The find a checkpoint of `session` is by its label alone. The plan of its
/// hunt fills in what the label does not say.
fn from_checkpoint(session: &Path, receipt: &Receipt, game_id: &str) -> Option<Find> {
    let mut find = Find::from_receipt(receipt, game_id)?;
    if let Some((plan, worker)) = hunts::plan_of(session, receipt) {
        find.planned(&plan, worker);
    } else if let Some(save) = read_manifest(session)
        .and_then(|manifest| Saves::new(session, &manifest))
        .ok()
        .and_then(|saves| saves.save(receipt.save_revision))
    {
        // The save it was met on, and not the save RAM at the encounter, in
        // which the game keeps scratch values.
        find.base_save_sha256 = game::sha256(&save);
    }
    Some(find)
}

/// A find as a listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub find: Find,
    pub state: State,
    /// Why it is set aside, when the player did not do it.
    pub instead: Option<Instead>,
    /// The engine its checkpoint needs, when that reads back.
    pub engine: Option<String>,
    /// Whether its checkpoint reads back, so that it can be opened.
    pub openable: bool,
    /// What of it cannot be read. It is listed all the same.
    pub trouble: Option<String>,
}

fn folder(session: &Path, checkpoint: &str) -> Result<PathBuf> {
    Ok(session
        .join(FINDS)
        .join(evidence::checkpoint_name(checkpoint)?))
}

pub(super) fn load(session: &Path, checkpoint: &str) -> Result<Find> {
    let find: Find = serde_json::from_slice(&game::read_bounded(
        &folder(session, checkpoint)?.join(FIND),
        MAX_RECORD,
        "find",
    )?)?;
    if find.schema_version != SCHEMA || find.checkpoint != checkpoint {
        return Err("The find's record does not match its folder".into());
    }
    hunts::plain(&find.method, &find.map, &find.target)?;
    Ok(find)
}

fn load_state(session: &Path, checkpoint: &str) -> (State, Option<Instead>) {
    folder(session, checkpoint)
        .and_then(|folder| game::read_bounded(&folder.join(STATE), MAX_RECORD, "find state"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<StateFile>(&bytes).ok())
        .filter(|file| file.schema_version == SCHEMA && file.checkpoint == checkpoint)
        .map_or((State::Undecided, None), |file| (file.state, file.instead))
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
                (
                    STATE,
                    &state_bytes(&find.checkpoint, State::Undecided, None)?,
                ),
            ],
        )?;
    }
    read_back(session, find, way)
}

pub(super) fn read_back(session: &Path, find: &Find, way: Option<&Way>) -> Result<Kept> {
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

/// Every name in a folder of the session, except unfinished publications.
pub(super) fn names(directory: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(format!(
                "Cannot read {}: {}",
                directory.display(),
                game::io_text(&error)
            )
            .into());
        }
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

pub(super) fn receipt(session: &Path, id: &str) -> Result<Receipt> {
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

/// The names in a folder that can be a checkpoint's. Whatever else is there,
/// such as a file manager's notes, is not a find. A damaged find keeps its
/// name, and so does its checkpoint.
pub(super) fn ids(directory: &Path) -> Result<Vec<String>> {
    let mut ids = names(directory)?;
    ids.retain(|name| evidence::checkpoint_name(name).is_ok());
    Ok(ids)
}

/// What is in `finds/` that cannot be a find.
pub(super) fn strays(session: &Path) -> Result<Vec<PathBuf>> {
    let folder = session.join(FINDS);
    Ok(names(&folder)?
        .iter()
        .filter(|name| evidence::checkpoint_name(name).is_err())
        .map(|name| folder.join(name))
        .collect())
}

/// The checkpoints of `session` that are finds, whether or not their record
/// was written. One that cannot be read counts when it has a record.
fn marked(session: &Path) -> Result<Vec<String>> {
    let mut found = ids(&session.join(FINDS))?;
    for id in ids(&session.join("checkpoints"))? {
        if !found.contains(&id)
            && receipt(session, &id).is_ok_and(|receipt| from_label(&receipt.label).is_some())
        {
            found.push(id);
        }
    }
    Ok(found)
}

/// The finds and the older match checkpoints of a branch. A checkpoint that
/// cannot be read may be one.
pub(super) fn held_by(session: &Path) -> Result<Vec<String>> {
    let mut held = ids(&session.join(FINDS))?;
    for id in ids(&session.join("checkpoints"))? {
        if !held.contains(&id)
            && receipt(session, &id).map_or(true, |receipt| receipt.label.starts_with(LABEL))
        {
            held.push(id);
        }
    }
    Ok(held)
}

/// Every find in the session, best first. One whose record or checkpoint
/// cannot be read is listed with what is wrong with it. A caught find counts
/// as caught only while its revision reads back and holds it.
pub fn list(session: &Path) -> Result<Vec<Entry>> {
    let manifest = read_manifest(session)?;
    let saves = Saves::new(session, &manifest)?;
    let mut entries = Vec::new();
    for id in marked(session)? {
        let mut trouble = Vec::new();
        let engine = match checkpoint::load_verified(
            &session.join("checkpoints"),
            &id,
            &manifest.session_id,
            &manifest.rom_sha256,
        ) {
            Ok(checkpoint) => Some(checkpoint.receipt.engine),
            Err(error) => {
                trouble.push(format!("Its checkpoint cannot be read: {error}"));
                None
            }
        };
        let openable = trouble.is_empty();
        let find = load(session, &id).or_else(|error| {
            // Without a folder the run ended before the record was written.
            let damaged = folder(session, &id)?.exists();
            let known = receipt(session, &id)
                .ok()
                .and_then(|receipt| from_checkpoint(session, &receipt, &manifest.game_id));
            if damaged {
                trouble.push(format!("Its record cannot be read: {error}"));
            }
            known.ok_or(error)
        });
        let find = find.unwrap_or_else(|_| Find::unread(&id, &manifest));
        let (mut state, instead) = load_state(session, &id);
        if let State::Caught { revision } = state
            && !saves.holds(&find, revision)
        {
            state = State::Undecided;
            trouble.push(format!(
                "It was caught in revision {revision}, which no longer reads back with it"
            ));
        }
        entries.push(Entry {
            state,
            instead,
            engine,
            openable,
            trouble: (!trouble.is_empty()).then(|| trouble.join(". ")),
            find,
        });
    }
    entries.sort_by_key(|entry| entry.find.rank());
    Ok(entries)
}

/// The hunt and the wait of every find in the session.
pub(super) fn met_by(session: &Path) -> Result<BTreeSet<(String, u32)>> {
    let game_id = read_manifest(session)?.game_id;
    let mut met = BTreeSet::new();
    for id in marked(session)? {
        let find = load(session, &id).ok().or_else(|| {
            let receipt = receipt(session, &id).ok()?;
            from_checkpoint(session, &receipt, &game_id)
        });
        met.extend(find.map(|find| (find.hunt, find.wait)));
    }
    Ok(met)
}

/// Write a find's state and read it back.
fn decide(session: &Path, find: &Find, state: State, instead: Option<Instead>) -> Result<()> {
    super::no_link(&session.join(FINDS))?;
    super::no_link(&folder(session, &find.checkpoint)?)?;
    if load(session, &find.checkpoint).is_err() {
        let folder = folder(session, &find.checkpoint)?;
        if folder.exists() {
            // The record is damaged and stays as it is; the state beside it
            // is written all the same.
        } else {
            record(session, find, None)?;
        }
    }
    let path = folder(session, &find.checkpoint)?.join(STATE);
    durable::replace(
        &path,
        &state_bytes(&find.checkpoint, state, instead.clone())?,
    )?;
    #[cfg(test)]
    tests::written(&path);
    if load_state(session, &find.checkpoint) != (state, instead) {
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
        State::Undecided => decide(session, &entry.find, State::SetAside, None)?,
    }
    Ok(entry.find)
}

/// A revision that reads back: the one it continued, and its save.
type Read = Option<(u64, Vec<u8>)>;

/// The session's published saves, each read when it is first asked for.
struct Saves {
    game: Game,
    session_id: String,
    start: PathBuf,
    revisions: BTreeMap<u64, (PathBuf, OnceCell<Read>)>,
}

impl Saves {
    fn new(session: &Path, manifest: &Manifest) -> Result<Self> {
        let (revisions, _) = store::published(&session.join("revisions"))?;
        Ok(Self {
            game: Game::from_id(&manifest.game_id).ok_or("Unsupported session game")?,
            session_id: manifest.session_id.clone(),
            start: session.join("working.sav"),
            revisions: revisions
                .into_iter()
                .map(|(sequence, path)| (sequence, (path, OnceCell::new())))
                .collect(),
        })
    }

    /// A revision that reads back, with the one it continued.
    fn read(&self, sequence: u64) -> Option<&(u64, Vec<u8>)> {
        let (path, read) = self.revisions.get(&sequence)?;
        read.get_or_init(|| {
            store::read_revision(path, &self.session_id, self.game, sequence)
                .ok()
                .map(|(revision, save)| (revision.parent.unwrap_or(0), save))
        })
        .as_ref()
    }

    /// The save of a revision that reads back; 0 is the starting one.
    fn save(&self, sequence: u64) -> Option<Vec<u8>> {
        if sequence == 0 {
            return game::read_bounded(&self.start, self.game.save_bytes(), "save").ok();
        }
        self.read(sequence).map(|(_, save)| save.clone())
    }

    /// How many Pokemon like `find` the party of a revision holds. None when
    /// it does not read back.
    fn count(&self, find: &Find, sequence: u64) -> Option<usize> {
        let count = |save: &[u8]| {
            let summary = self.game.inspect_save(save).ok()?;
            let like = |member: &&game::PartyMember| {
                (member.species_index, member.dvs) == (find.species_index, find.dvs)
            };
            Some(summary.party.iter().filter(like).count())
        };
        if sequence == 0 {
            return count(&game::read_bounded(&self.start, self.game.save_bytes(), "save").ok()?);
        }
        count(&self.read(sequence)?.1)
    }

    /// Whether `revision` has one more of it than the save it was met on.
    fn holds(&self, find: &Find, revision: u64) -> bool {
        self.count(find, revision)
            .is_some_and(|held| held > self.count(find, find.base_revision).unwrap_or(0))
    }

    /// Whether `revision` is the save that first holds it: one more than the
    /// save before has. A later save that still holds it is not its catch.
    fn made_by(&self, find: &Find, revision: u64) -> bool {
        revision > find.base_revision
            && self.holds(find, revision)
            && self
                .read(revision)
                .and_then(|(parent, _)| self.count(find, *parent))
                .is_some_and(|before| Some(before) < self.count(find, revision))
    }
}

/// The catch that is under way.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catching {
    schema_version: u32,
    checkpoint: String,
    /// The newest revision before it. The next one is what it saved.
    after_revision: u64,
}

/// Write down, before the first ball, which find is about to be caught, so
/// that the save it leads to counts for this one also when the run ends
/// before it can say so.
pub fn intend(session: &Path, checkpoint: &str, after_revision: u64) -> Result<()> {
    durable::replace(
        &session.join(CATCHING),
        &serde_json::to_vec_pretty(&Catching {
            schema_version: SCHEMA,
            checkpoint: evidence::checkpoint_name(checkpoint)?.into(),
            after_revision,
        })?,
    )?;
    let read = catching(session);
    if read.is_none_or(|read| {
        (read.checkpoint.as_str(), read.after_revision) != (checkpoint, after_revision)
    }) {
        return Err("The note of what is caught reads back differently".into());
    }
    Ok(())
}

fn catching(session: &Path) -> Option<Catching> {
    game::read_bounded(&session.join(CATCHING), MAX_RECORD, "catch note")
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Catching>(&bytes).ok())
        .filter(|catching| catching.schema_version == SCHEMA)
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
    let state = State::Caught { revision };
    if let Some(other) = entries
        .iter()
        .find(|other| other.state == state && other.find.checkpoint != checkpoint)
    {
        return Err(format!(
            "Revision {revision} is where {} was caught",
            other.find.checkpoint
        )
        .into());
    }
    if !Saves::new(session, &read_manifest(session)?)?.made_by(&entry.find, revision) {
        return Err(format!("Revision {revision} does not hold {checkpoint}").into());
    }
    if entry.state != state {
        decide(session, &entry.find, state, None)?;
    }
    let mut others = Vec::new();
    for other in &entries {
        if other.find.hunt == entry.find.hunt
            && other.find.checkpoint != checkpoint
            && other.state == State::Undecided
        {
            let instead = Instead {
                caught: checkpoint.into(),
                told: false,
            };
            decide(session, &other.find, State::SetAside, Some(instead))?;
            others.push(other.find.clone());
        }
    }
    durable::remove_file(&session.join(CATCHING))?;
    Ok(others)
}

/// A report was written out that says these were set aside by a catch.
pub fn told(session: &Path, checkpoints: &BTreeSet<String>) -> Result<()> {
    for id in checkpoints {
        if let (state, Some(instead)) = load_state(session, id)
            && !instead.told
        {
            let instead = Instead {
                told: true,
                ..instead
            };
            decide(session, &load(session, id)?, state, Some(instead))?;
        }
    }
    Ok(())
}

/// Mark finds that a published revision already holds: they were caught in
/// the window, or by a run that ended before it could say so. The others of
/// the same hunt stay undecided, because nobody was told of them.
///
/// The catch that was under way says which find its save is for. Any other
/// save counts for a find only when no equal one was met, and never twice:
/// where that leaves a doubt the find stays as it is.
///
/// What this finds out holds also when it cannot be written down, as on a
/// full disk. The error is returned with the list then, and the next call
/// finds it out again.
pub fn reconcile(session: &Path) -> Result<(Vec<Entry>, Option<String>)> {
    let mut unwritten = None;
    let mut entries = list(session)?;
    let saves = Saves::new(session, &read_manifest(session)?)?;
    let claimed = |entries: &[Entry], revision: u64| {
        let state = State::Caught { revision };
        entries.iter().any(|entry| entry.state == state)
    };
    let open = |entry: &Entry| !matches!(entry.state, State::Caught { .. });
    if let Some(catching) = catching(session) {
        let next = saves.revisions.keys().copied();
        let next = { next }.find(|&revision| revision > catching.after_revision);
        let at = entries
            .iter()
            .position(|entry| entry.find.checkpoint == catching.checkpoint && open(entry));
        if let (Some(revision), Some(at)) = (next, at)
            && saves.made_by(&entries[at].find, revision)
            && !claimed(&entries, revision)
        {
            unwritten = catch_noted(session, &mut entries[at], revision).err();
        }
        // Nobody has the session open, so that catch is over. The note stays
        // as long as it is all that says which find was caught.
        if unwritten.is_none() {
            unwritten = durable::remove_file(&session.join(CATCHING)).err();
        }
    }
    for at in 0..entries.len() {
        let find = &entries[at].find;
        if !open(&entries[at]) || entries.iter().any(|other| find.twin(&other.find)) {
            continue;
        }
        let made = saves.revisions.keys().copied();
        let made = { made }
            .find(|&revision| saves.made_by(find, revision) && !claimed(&entries, revision));
        if let Some(revision) = made {
            unwritten = catch_noted(session, &mut entries[at], revision)
                .err()
                .or(unwritten);
        }
    }
    Ok((entries, unwritten.map(|error| error.to_string())))
}

fn catch_noted(session: &Path, entry: &mut Entry, revision: u64) -> Result<()> {
    entry.state = State::Caught { revision };
    entry.instead = None;
    decide(session, &entry.find, entry.state, None)
}

#[derive(Serialize, Deserialize)]
struct Older {
    schema_version: u32,
    checkpoints: Vec<String>,
}

/// Match checkpoints from before finds had a state. They have none, and they
/// stop nothing. With `untold`, only those that no report has named.
pub fn older_matches(session: &Path, untold: bool) -> Result<Vec<String>> {
    let told = game::read_bounded(&session.join(OLDER), 1 << 20, "older matches")
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Older>(&bytes).ok())
        .map_or_else(Vec::new, |older| older.checkpoints);
    let mut found = Vec::new();
    for id in ids(&session.join("checkpoints"))? {
        if receipt(session, &id).is_ok_and(|receipt| receipt.label == LABEL) {
            found.push(id);
        }
    }
    found.retain(|id| !(untold && told.contains(id)));
    Ok(found)
}

/// A report that names these older matches was written out.
pub fn older_told(session: &Path, named: &[String]) -> Result<()> {
    let untold = older_matches(session, true)?;
    if !untold.iter().any(|id| named.contains(id)) {
        return Ok(());
    }
    let mut checkpoints = older_matches(session, false)?;
    checkpoints.retain(|id| named.contains(id) || !untold.contains(id));
    let older = Older {
        schema_version: SCHEMA,
        checkpoints,
    };
    durable::replace(&session.join(OLDER), &serde_json::to_vec_pretty(&older)?)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        session::{Session, tests::crystal_save},
        testkit::Scratch,
    };

    pub const STARTER: (u8, [u8; 2]) = (155, [0x93, 0x4b]);
    pub const A: (u8, [u8; 2]) = (16, [0xff, 0xfe]);
    pub const B: (u8, [u8; 2]) = (19, [0xaa, 0xaa]);

    pub fn session(name: &str) -> (Scratch, Session) {
        let scratch = Scratch::new(name);
        let (rom, save) = (scratch.0.join("rom.gb"), scratch.0.join("import.sav"));
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, crystal_save(&[STARTER])).unwrap();
        let directory =
            super::super::prepare(&rom, Some(&save), &scratch.0.join("sessions")).unwrap();
        let session = Session::open(&directory).unwrap();
        (scratch, session)
    }

    pub fn state() -> Vec<u8> {
        let platform = game::Platform::GameBoy;
        let mut state = vec![7; platform.state_bytes()];
        state[..4].copy_from_slice(&platform.state_magic().to_le_bytes());
        state
    }

    /// A find of the hunt `hunt` at the session's newest save.
    pub fn found(session: &Session, hunt: &str, met: (u8, [u8; 2]), worker: u32) -> Find {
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
        let entries = reconcile(&session.directory).unwrap().0;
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
        assert_eq!(entries[0].trouble, None);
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
        // Asking is not telling: a report has to have been written.
        assert_eq!(
            older_matches(&session.directory, true).unwrap(),
            std::slice::from_ref(&first)
        );
        older_told(&session.directory, &["checkpoint-1-2-3".into()]).unwrap();
        assert_eq!(older_matches(&session.directory, true).unwrap().len(), 1);
        older_told(&session.directory, &[first]).unwrap();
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

    /// Item 14 of the second review: what is shown for it is its checkpoint's.
    #[test]
    fn a_damaged_record_is_listed_with_what_is_wrong() {
        let (_scratch, session) = session("finds-record");
        let find = found(&session, "one", A, 0);
        let path = session.directory.join("finds").join(&find.checkpoint);
        fs::write(path.join("find.json"), b"{").unwrap();
        let entries = list(&session.directory).unwrap();
        assert_eq!(entries[0].find.dvs, find.dvs);
        assert!(entries[0].openable);
        let trouble = entries[0].trouble.as_ref().unwrap();
        assert!(trouble.contains("record cannot be read"), "{trouble}");
    }

    /// What a file manager leaves in the folder is no find. A folder with a
    /// checkpoint's name is one, whatever is left in it.
    #[test]
    fn a_stray_file_is_named_and_a_damaged_find_is_not_ignored() {
        let (_scratch, session) = session("finds-stray");
        let folder = session.directory.join("finds");
        fs::create_dir(&folder).unwrap();
        for stray in [
            ".directory",
            ".DS_Store",
            "Thumbs.db",
            "checkpoint-1 (copy)",
        ] {
            fs::write(folder.join(stray), b"x").unwrap();
        }
        assert!(list(&session.directory).unwrap().is_empty());
        assert_eq!(strays(&session.directory).unwrap().len(), 4);
        // A damaged find may be only a name, even of a file.
        fs::create_dir(folder.join("checkpoint-1-2-3")).unwrap();
        fs::write(folder.join("checkpoint-1-2-4"), b"").unwrap();
        let entries = list(&session.directory).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| {
            entry.state == State::Undecided && entry.trouble.is_some() && !entry.may_pass()
        }));
    }

    /// Two workers can meet the same species with the same DVs.
    const TWIN: (u8, [u8; 2]) = (16, [0xfa, 0xaa]);

    #[test]
    fn one_revision_settles_one_of_two_equal_finds() {
        let (_scratch, mut session) = session("finds-twins");
        let (a, b) = (
            found(&session, "one", TWIN, 0),
            found(&session, "two", TWIN, 1),
        );
        // Saved in the window, or by a run nobody noted: it is not known
        // which of the two it was.
        session.persist(&crystal_save(&[STARTER, TWIN])).unwrap();
        reconcile(&session.directory).unwrap();
        assert!(
            states(&session)
                .values()
                .all(|state| *state == State::Undecided)
        );
        caught(&session.directory, &a.checkpoint, 1).unwrap();
        // Neither that save nor a later one that still holds it is B's.
        assert!(caught(&session.directory, &b.checkpoint, 1).is_err());
        session
            .persist(&crystal_save(&[STARTER, TWIN, (21, [1, 1])]))
            .unwrap();
        assert!(caught(&session.directory, &b.checkpoint, 2).is_err());
        reconcile(&session.directory).unwrap();
        let now = states(&session);
        assert_eq!(now[&a.checkpoint], State::Caught { revision: 1 });
        assert_eq!(now[&b.checkpoint], State::Undecided);
        // The second one, caught too, is in the save twice.
        session
            .persist(&crystal_save(&[STARTER, TWIN, (21, [1, 1]), TWIN]))
            .unwrap();
        caught(&session.directory, &b.checkpoint, 3).unwrap();
        assert_eq!(
            states(&session)[&b.checkpoint],
            State::Caught { revision: 3 }
        );
    }

    /// The run ended between the save and its note. What was written before
    /// the ball says which of the two it was.
    #[test]
    fn a_catch_that_was_noted_first_is_counted_for_its_own_find() {
        let (_scratch, mut session) = session("finds-intent");
        let twins = [
            found(&session, "one", TWIN, 0),
            found(&session, "one", TWIN, 1),
        ];
        for (at, find) in twins.iter().enumerate().rev() {
            // A catch that saved nothing counts for nothing, also later.
            intend(&session.directory, &find.checkpoint, session.revision()).unwrap();
            let before = states(&session);
            reconcile(&session.directory).unwrap();
            assert_eq!(states(&session), before);
            assert!(!session.directory.join(CATCHING).exists());

            intend(&session.directory, &find.checkpoint, session.revision()).unwrap();
            let mut party = vec![STARTER];
            party.resize(3 - at, TWIN);
            session.persist(&crystal_save(&party)).unwrap();
            reconcile(&session.directory).unwrap();
            let revision = session.revision();
            assert_eq!(
                states(&session)[&find.checkpoint],
                State::Caught { revision }
            );
        }
        let now = states(&session);
        assert_eq!(now[&twins[1].checkpoint], State::Caught { revision: 1 });
        assert_eq!(now[&twins[0].checkpoint], State::Caught { revision: 2 });
        // A name that is no checkpoint's is not written down.
        assert!(intend(&session.directory, "../x", 2).is_err());
    }

    #[test]
    fn a_find_is_caught_only_while_its_revision_reads_back() {
        let (_scratch, mut session) = session("finds-damaged-catch");
        let find = found(&session, "one", A, 0);
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        caught(&session.directory, &find.checkpoint, 1).unwrap();
        let save = session
            .directory
            .join("revisions/revision-00000000000000000001/save.sav");
        let kept = fs::read(&save).unwrap();
        fs::write(&save, b"").unwrap();
        let reconciled = reconcile(&session.directory).unwrap().0;
        for entries in [list(&session.directory).unwrap(), reconciled] {
            assert_eq!(entries[0].state, State::Undecided);
            assert!(!entries[0].may_pass());
            assert!(entries[0].trouble.as_ref().unwrap().contains("revision 1"));
        }
        fs::write(&save, kept).unwrap();
        assert_eq!(
            states(&session)[&find.checkpoint],
            State::Caught { revision: 1 }
        );
    }

    /// The others of a caught find's hunt are set aside before anybody can say
    /// so, and are marked as that until a report has said it.
    #[test]
    fn what_a_catch_sets_aside_is_untold_until_it_is_told() {
        let (_scratch, mut session) = session("finds-untold");
        let (a, b) = (found(&session, "one", A, 0), found(&session, "one", B, 1));
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        caught(&session.directory, &a.checkpoint, 1).unwrap();
        let other = |session: &Session| {
            let entries = reconcile(&session.directory).unwrap().0;
            let mut entries = entries.into_iter();
            entries
                .find(|entry| entry.find.checkpoint == b.checkpoint)
                .unwrap()
        };
        let instead = |told| Instead {
            caught: a.checkpoint.clone(),
            told,
        };
        for _ in 0..2 {
            let entry = other(&session);
            assert_eq!(entry.state, State::SetAside);
            assert_eq!(entry.instead, Some(instead(false)));
        }
        let ids = [a.checkpoint.clone(), b.checkpoint.clone()].into();
        told(&session.directory, &ids).unwrap();
        let entry = other(&session);
        assert_eq!(
            (entry.state, entry.instead),
            (State::SetAside, Some(instead(true)))
        );
        // What the player sets aside needs no telling.
        let c = found(&session, "two", B, 0);
        set_aside(&session.directory, &c.checkpoint).unwrap();
        let entries = list(&session.directory).unwrap();
        let entry = entries
            .iter()
            .find(|entry| entry.find.checkpoint == c.checkpoint);
        assert_eq!(entry.unwrap().instead, None);
    }

    /// On a full disk the list is right all the same, and says that it is not
    /// written. The note of the catch stays until it is.
    #[test]
    fn a_catch_that_cannot_be_noted_is_listed_all_the_same() {
        let (_scratch, mut session) = session("finds-unwritten");
        let twins = [found(&session, "one", A, 0), found(&session, "two", A, 0)];
        intend(&session.directory, &twins[1].checkpoint, 0).unwrap();
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        // Nothing can be renamed over a folder.
        let state = session.directory.join(FINDS).join(&twins[1].checkpoint);
        let state = state.join(STATE);
        fs::remove_file(&state).unwrap();
        fs::create_dir(&state).unwrap();
        for written in [false, false, true] {
            if written {
                fs::remove_dir(&state).unwrap();
            }
            let (entries, error) = reconcile(&session.directory).unwrap();
            assert_eq!(error.is_none(), written, "{error:?}");
            let caught = entries
                .iter()
                .filter(|entry| entry.state == State::Caught { revision: 1 });
            let caught: Vec<_> = caught.map(|entry| &entry.find.checkpoint).collect();
            assert_eq!(caught, [&twins[1].checkpoint]);
            assert_eq!(session.directory.join(CATCHING).exists(), !written);
        }
    }

    /// A record with something in it that no command line takes is damaged,
    /// because it is printed in a command to run.
    #[test]
    fn a_record_that_would_not_quote_is_not_used() {
        let (_scratch, session) = session("finds-quote");
        let find = found(&session, "one", A, 0);
        let file = session.directory.join(FINDS).join(&find.checkpoint);
        let mut made_up = find.clone();
        made_up.map = "ROUTE_29; touch PWNED #".into();
        fs::write(file.join(FIND), serde_json::to_vec(&made_up).unwrap()).unwrap();
        let entry = list(&session.directory).unwrap().remove(0);
        assert_eq!(entry.find.map, "");
        assert!(entry.trouble.unwrap().contains("record cannot be read"));
    }

    /// A find that is neither saved nor can be opened is not run from.
    #[test]
    fn a_find_that_does_not_open_is_not_passed() {
        let (_scratch, mut session) = session("finds-pass");
        let find = found(&session, "one", A, 0);
        let passes = |session: &Session| list(&session.directory).unwrap()[0].may_pass();
        assert!(!passes(&session));
        set_aside(&session.directory, &find.checkpoint).unwrap();
        assert!(passes(&session));
        let state = session
            .directory
            .join("checkpoints")
            .join(&find.checkpoint)
            .join("state.bin");
        fs::write(state, b"short").unwrap();
        assert!(!passes(&session));
        session.persist(&crystal_save(&[STARTER, A])).unwrap();
        reconcile(&session.directory).unwrap();
        assert!(passes(&session));
    }

    /// `record` answers for what is on the disk, not for what it wrote.
    #[test]
    fn a_find_is_kept_only_when_it_reads_back() {
        let (_scratch, session) = session("finds-read-back");
        let find = found(&session, "one", A, 0);
        let way = Way {
            start: session.save.clone(),
            inputs: crate::proof::Inputs::decode("0:9").unwrap(),
        };
        assert!(record(&session.directory, &find, Some(&way)).is_ok());
        let checkpoint = session
            .directory
            .join("checkpoints")
            .join(&find.checkpoint)
            .join("state.bin");
        let kept = fs::read(&checkpoint).unwrap();
        fs::write(&checkpoint, b"short").unwrap();
        assert!(record(&session.directory, &find, None).is_err());
        fs::write(&checkpoint, kept).unwrap();
        assert!(record(&session.directory, &find, None).is_ok());
        // A route that is there and says something else.
        let route = session
            .directory
            .join("routes")
            .join(&find.checkpoint)
            .join("start.sav");
        fs::write(route, vec![0; game::SAVE_SIZE]).unwrap();
        assert!(record(&session.directory, &find, Some(&way)).is_err());
    }

    /// A state that does not read back was not decided.
    #[test]
    fn a_decision_counts_only_when_it_reads_back() {
        let (_scratch, session) = session("finds-decide");
        let find = found(&session, "one", A, 0);
        // The file is replaced and still says something else: the disk lies.
        BEFORE_READ.set(Some(Box::new(|path| fs::write(path, b"{").unwrap())));
        assert!(set_aside(&session.directory, &find.checkpoint).is_err());
        assert_eq!(states(&session)[&find.checkpoint], State::Undecided);
        set_aside(&session.directory, &find.checkpoint).unwrap();
        assert_eq!(states(&session)[&find.checkpoint], State::SetAside);
    }

    type Damage = Box<dyn FnOnce(&Path)>;

    thread_local! {
        static BEFORE_READ: std::cell::RefCell<Option<Damage>> = const { std::cell::RefCell::new(None) };
    }

    /// Lets a test damage a state between its write and its reading.
    pub fn written(path: &Path) {
        if let Some(damage) = BEFORE_READ.take() {
            damage(path);
        }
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
