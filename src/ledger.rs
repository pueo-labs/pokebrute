//! What a hunt has really played, kept in the session so that a later run
//! goes on where an earlier one stopped and never reports a replay as new.
//!
//! The emulator is deterministic: the same start, method, and inputs give the
//! same outcome. A ledger holds the outcomes of one such start. It is named
//! by a hash of everything that decides them, so another ROM, engine, save,
//! or method gets its own file and two are never merged. It holds only
//! outcomes that were played. Nothing here predicts one.
//!
//! `ledger/KEY.jsonl` starts with the key and is only ever appended to:
//!
//! ```text
//! {"key":{...}}
//! {"from":0,"dvs":"3a9f....07b2"}                delays 0 to 2; dots: no DVs read
//! {"trial":5321,"species":19,"dvs":"3a9f"}       one encounter, at that frame
//! {"stop":"target met","new":3,"repeated":0}
//! ```
//!
//! A LeafGreen starter has other numbers, and which trainer it belongs to is
//! part of what was rolled, so a line names both trainer ids:
//!
//! ```text
//! {"from":0,"species":4,"trainer":[16560,1876],"starters":"6f1c2a90071c2d4e"}
//! ```
//!
//! Sixteen hexadecimal digits a delay: the personality, then the six IVs
//! packed as the game packs them.
//!
//! A line that cannot be read, such as the last one after a power cut, is
//! counted and skipped. Losing it costs a replay of what it held.

use crate::{
    Result,
    game::{self, Dvs},
    hunt,
    search::{MAX_ATTEMPTS, Roll},
};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::Write,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

pub const SCHEMA_VERSION: u32 = 1;
/// Version of the inputs a delay or a hunt plays from its starting point.
/// Raise it when a change to the search, hunt, or walking code makes the same
/// start and method press different buttons.
pub const SCHEDULE_VERSION: u32 = 1;
/// How long outcomes may wait in memory before they are written and synced.
const SYNC_EVERY: Duration = Duration::from_secs(1);
/// How long one worker keeps outcomes to itself, so that attempts do not
/// contend for a lock.
const BATCH_EVERY: Duration = Duration::from_millis(250);
/// Every delay takes four characters, or sixteen in Gen 3; the rest is room
/// for line overhead.
const MAX_BYTES: usize = 256 * 1024 * 1024;

/// Everything that decides an outcome. A change to any field is another
/// ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Key {
    pub schema_version: u32,
    pub schedule_version: u32,
    pub rom_sha256: String,
    pub engine: String,
    pub bridge_abi: u32,
    /// Hash of the native bridge file: it sets the console model and the
    /// clock, which the engine string does not name.
    pub bridge_sha256: String,
    /// SRAM at the starting point.
    pub start_sha256: String,
    /// Engine state at the starting point; None when that is power-on.
    pub state_sha256: Option<String>,
    /// `starter`, or a hunt method and its map, such as `wild_grass/ROUTE_29`.
    pub method: String,
}

impl Key {
    /// The ledger's file name without its extension.
    pub fn id(&self) -> Result<String> {
        let mut hash = game::sha256(&serde_json::to_vec(self)?);
        hash.truncate(32);
        Ok(hash)
    }
}

/// One line of the file. Exactly one kind of field is set.
#[derive(Default, Serialize, Deserialize)]
struct Line<'a> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<Key>,
    /// First delay of a run of consecutive ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<u32>,
    /// Frame or delay of one encounter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trial: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    species: Option<u8>,
    /// Four hexadecimal digits a delay: Attack, Defense, Speed, Special.
    #[serde(borrow, default, skip_serializing_if = "Option::is_none")]
    dvs: Option<&'a str>,
    /// Trainer id and secret id of every starter in the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    trainer: Option<[u16; 2]>,
    /// Sixteen hexadecimal digits a delay: personality, then packed IVs.
    #[serde(borrow, default, skip_serializing_if = "Option::is_none")]
    starters: Option<&'a str>,
    /// Why a run ended.
    #[serde(borrow, default, skip_serializing_if = "Option::is_none")]
    stop: Option<std::borrow::Cow<'a, str>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repeated: Option<u32>,
}

/// Outcomes at consecutive delays, as one line holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Run {
    pub species: Option<u8>,
    pub trainer: Option<[u16; 2]>,
    pub dvs: Option<String>,
    pub starters: Option<String>,
}

impl Run {
    pub fn of_dvs(outcomes: impl Iterator<Item = Option<Dvs>>) -> Self {
        let mut text = String::new();
        for dvs in outcomes {
            write_dvs(&mut text, dvs.as_ref());
        }
        Self {
            dvs: Some(text),
            ..Self::default()
        }
    }

    /// The DVs of a line that holds nothing else.
    pub fn dvs(&self) -> Option<Vec<Option<Dvs>>> {
        if self.starters.is_some() || self.trainer.is_some() {
            return None;
        }
        let (groups, rest) = self.dvs.as_ref()?.as_bytes().as_chunks::<4>();
        rest.is_empty()
            .then(|| groups.iter().map(|text| read_dvs(text)).collect())?
    }
}

/// One encounter: a wild battle by its frame, or an egg by its delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Trial {
    pub species_index: Option<u8>,
    /// None when they could not be read.
    pub dvs: Option<Dvs>,
}

impl From<&hunt::Trial> for Trial {
    fn from(trial: &hunt::Trial) -> Self {
        Self {
            species_index: trial.species_index,
            dvs: trial.dvs,
        }
    }
}

/// A delay's outcome: not played, played but not read, or read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell<V>(Option<Option<V>>);

impl<V> Default for Cell<V> {
    fn default() -> Self {
        Self(None)
    }
}

impl<V: Copy> Cell<V> {
    fn new(dvs: Option<V>) -> Self {
        Self(Some(dvs))
    }

    fn played(self) -> bool {
        self.0.is_some()
    }

    fn dvs(self) -> Option<V> {
        self.0.flatten()
    }
}

fn pack(dvs: &Dvs) -> u16 {
    (u16::from(dvs.attack & 15) << 12)
        | (u16::from(dvs.defense & 15) << 8)
        | (u16::from(dvs.speed & 15) << 4)
        | u16::from(dvs.special & 15)
}

fn unpack(packed: u16) -> Dvs {
    Dvs::from_packed(packed.to_be_bytes())
}

/// Four characters: hexadecimal digits, or dots when no DVs were read.
fn write_dvs(text: &mut String, dvs: Option<&Dvs>) {
    use std::fmt::Write as _;
    match dvs {
        Some(dvs) => {
            let _ = write!(text, "{:04x}", pack(dvs));
        }
        None => text.push_str("...."),
    }
}

fn read_dvs(text: &[u8]) -> Option<Option<Dvs>> {
    if text == b"...." {
        return Some(None);
    }
    let mut packed = 0;
    for byte in text {
        packed = packed << 4 | u16::try_from(char::from(*byte).to_digit(16)?).ok()?;
    }
    Some(Some(unpack(packed)))
}

/// Delays that need not be played again, one bit each.
#[derive(Debug, Clone, Default)]
pub struct Played(Vec<u64>);

impl Played {
    pub fn contains(&self, delay: u32) -> bool {
        self.0
            .get(delay as usize / 64)
            .is_some_and(|word| word >> (delay % 64) & 1 == 1)
    }

    fn insert(&mut self, delay: u32) {
        let word = delay as usize / 64;
        if self.0.len() <= word {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (delay % 64);
    }

    /// The span from the first unplayed delay at or after `from` that holds
    /// `attempts` unplayed ones, or as many as there are.
    pub fn span(&self, from: u32, attempts: u32) -> Range<u32> {
        let mut unplayed = (from..MAX_ATTEMPTS).filter(|&delay| !self.contains(delay));
        let Some(first) = unplayed.next().filter(|_| attempts > 0) else {
            return from.min(MAX_ATTEMPTS)..from.min(MAX_ATTEMPTS);
        };
        let end = match attempts - 1 {
            0 => first + 1,
            more => unplayed
                .nth(more as usize - 1)
                .map_or(MAX_ATTEMPTS, |last| last + 1),
        };
        first..end
    }
}

/// A delay whose outcome is known, enough to play it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(bound = "")]
pub struct Known<V: Roll = Dvs> {
    pub delay: u32,
    #[serde(alias = "starter")]
    pub dvs: V,
}

impl<V: Roll> Serialize for Known<V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut form = serializer.serialize_struct("Known", 2)?;
        form.serialize_field("delay", &self.delay)?;
        form.serialize_field(V::FIELD, &self.dvs)?;
        form.end()
    }
}

/// Every distinct attempt a ledger holds, whichever run played it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound = "")]
pub struct Cumulative<V: Roll = Dvs> {
    pub attempts: u32,
    /// Attempts whose outcome was read exactly.
    pub completed: u32,
    pub distinct_outcomes: u32,
    pub shinies: u32,
    pub strongest_shinies: u32,
    /// How many of those attempts, in delay order, it took to meet the first
    /// shiny, counting it. None in LeafGreen, whose search plays several new
    /// games side by side, so that delay order is not the order of play.
    pub first_shiny: Option<u32>,
    pub first_strongest: Option<u32>,
    /// The same for the first attempt that met this run's target.
    pub first_met: Option<u32>,
    pub best: Option<Known<V>>,
}

impl<V: Roll> Default for Cumulative<V> {
    fn default() -> Self {
        Self {
            attempts: 0,
            completed: 0,
            distinct_outcomes: 0,
            shinies: 0,
            strongest_shinies: 0,
            first_shiny: None,
            first_strongest: None,
            first_met: None,
            best: None,
        }
    }
}

/// What one run added to its ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound = "")]
pub struct Summary<V: Roll = Dvs> {
    pub key: String,
    pub file: String,
    /// Attempts no earlier run had played.
    pub new: u32,
    /// Attempts an earlier run had already played.
    pub repeated: u32,
    /// Repeats that came out differently. Anything but 0 means the engine did
    /// not replay exactly, and the counts here cannot be trusted.
    pub conflicts: u32,
    /// Lines that could not be read, such as one cut short by a crash.
    pub damaged_lines: u32,
    /// The delay the next run starts at.
    pub next_delay: u32,
    pub cumulative: Cumulative<V>,
    /// Why outcomes could not be written, if they could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub struct Ledger<V: Roll = Dvs> {
    id: String,
    path: PathBuf,
    file: File,
    delays: Vec<Cell<V>>,
    trials: BTreeMap<u64, Trial>,
    new: u32,
    repeated: u32,
    conflicts: u32,
    damaged: u32,
    /// Lines not written yet.
    waiting: Vec<u8>,
    /// The file may end in part of a line, so the next write starts a new one.
    torn: bool,
    synced: Instant,
    error: Option<String>,
}

impl<V: Roll> Ledger<V> {
    /// Open or start the ledger for `key` in a session. The caller holds the
    /// session through its worker, so there is one writer.
    pub fn open(session: &Path, key: &Key) -> Result<Self> {
        let directory = session.join("ledger");
        fs::create_dir_all(&directory).map_err(|error| game::named(&directory, error))?;
        let id = key.id()?;
        let path = directory.join(format!("{id}.jsonl"));
        let created = match fs::symlink_metadata(&path) {
            Ok(found) if !found.file_type().is_file() => {
                return Err(
                    format!("The hunt ledger {} is not a regular file", path.display()).into(),
                );
            }
            Ok(_) => false,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) => return Err(game::named(&path, error).into()),
        };
        let bytes = if created {
            Vec::new()
        } else {
            game::read_bounded(&path, MAX_BYTES, "hunt ledger")?
        };
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|error| game::named(&path, error))?;
        let mut ledger = Self {
            id,
            path,
            file,
            delays: Vec::new(),
            trials: BTreeMap::new(),
            new: 0,
            repeated: 0,
            conflicts: 0,
            damaged: 0,
            waiting: Vec::new(),
            torn: bytes.last().is_some_and(|&byte| byte != b'\n'),
            synced: Instant::now(),
            error: None,
        };
        if !ledger.read(&bytes, key)? {
            ledger.line(&Line {
                key: Some(key.clone()),
                ..Line::default()
            });
            ledger.sync();
            if let Some(error) = &ledger.error {
                return Err(format!(
                    "Cannot write the hunt ledger {}: {error}",
                    ledger.path.display()
                )
                .into());
            }
            #[cfg(unix)]
            if created {
                File::open(&directory)?.sync_all()?;
                File::open(session)?.sync_all()?;
            }
        }
        Ok(ledger)
    }

    /// Load every readable line. False when the file holds none, so its key
    /// has to be written.
    fn read(&mut self, bytes: &[u8], key: &Key) -> Result<bool> {
        let mut keyed = false;
        for text in bytes.split(|&byte| byte == b'\n') {
            if text.is_empty() {
                continue;
            }
            let Ok(line) = serde_json::from_slice::<Line>(text) else {
                self.damaged += 1;
                continue;
            };
            if let Some(found) = &line.key {
                if found != key {
                    return Err(self.foreign());
                }
                keyed = true;
            } else if !keyed {
                // Outcomes with no key above them could be from any start.
                return Err(self.foreign());
            } else if !self.load(&line) {
                self.damaged += 1;
            }
        }
        Ok(keyed)
    }

    fn foreign(&self) -> Box<dyn std::error::Error + Send + Sync> {
        format!(
            "The hunt ledger {} belongs to another start, so it is not used. Move it away to begin a new one.",
            self.path.display()
        )
        .into()
    }

    /// Take one outcome line. False when it makes no sense.
    fn load(&mut self, line: &Line) -> bool {
        match (line.from, line.trial, line.dvs) {
            (Some(from), None, _) => {
                let run = Run {
                    species: line.species,
                    trainer: line.trainer,
                    dvs: line.dvs.map(str::to_owned),
                    starters: line.starters.map(str::to_owned),
                };
                let Some(outcomes) = V::read_run(&run) else {
                    return false;
                };
                let end = from as usize + outcomes.len();
                if end > MAX_ATTEMPTS as usize {
                    return false;
                }
                for (delay, dvs) in (from as usize..end).zip(outcomes) {
                    self.put(delay, dvs);
                }
                true
            }
            (None, Some(at), dvs) => {
                let Some(dvs) = dvs.map_or(Some(None), |text| {
                    (text.len() == 4)
                        .then(|| read_dvs(text.as_bytes()))
                        .flatten()
                }) else {
                    return false;
                };
                self.trials.entry(at).or_insert(Trial {
                    species_index: line.species,
                    dvs,
                });
                true
            }
            (None, None, None) => line.stop.is_some(),
            _ => false,
        }
    }

    /// Record an outcome unless one with DVs is already there.
    fn put(&mut self, delay: usize, dvs: Option<V>) {
        if self.delays.len() <= delay {
            self.delays.resize(delay + 1, Cell::default());
        }
        if self.delays[delay].dvs().is_none() {
            self.delays[delay] = Cell::new(dvs);
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The delays that have been played.
    pub fn played(&self) -> Played {
        let mut played = Played::default();
        for (delay, cell) in (0..).zip(&self.delays) {
            if cell.played() {
                played.insert(delay);
            }
        }
        played
    }

    /// The best starter played so far: by the target's ranking, then the
    /// earliest delay.
    pub fn best(&self, target: Option<V::Target>) -> Option<Known<V>> {
        let mut best: Option<Known<V>> = None;
        for (delay, dvs) in (0..).zip(self.delays.iter().map(|cell| cell.dvs())) {
            if let Some(dvs) = dvs
                && best.is_none_or(|best| dvs.rank(target) > best.dvs.rank(target))
            {
                best = Some(Known { delay, dvs });
            }
        }
        best
    }

    /// The first new game each trainer's ids were seen in.
    pub fn trainers(&self) -> BTreeMap<u32, u32> {
        let mut trainers = BTreeMap::new();
        for (delay, cell) in (0..).zip(&self.delays) {
            if let Some(trainer) = cell.dvs().and_then(|starter| starter.trainer()) {
                let game: u32 = delay / V::GAME_DELAYS;
                trainers.entry(trainer).or_insert(game);
            }
        }
        trainers
    }

    /// Encounters already played, by frame or delay.
    pub fn trials(&self) -> &BTreeMap<u64, Trial> {
        &self.trials
    }

    /// Add played delays, in any order, and queue the new ones to be written.
    pub fn add(&mut self, mut outcomes: Vec<(u32, Option<V>)>) {
        outcomes.retain(|&(delay, dvs)| {
            let known = self.delays.get(delay as usize).copied().unwrap_or_default();
            if !known.played() {
                self.new += 1;
                return true;
            }
            self.repeated += 1;
            match (known.dvs(), dvs) {
                (Some(before), Some(now)) if before != now => {
                    self.conflicts += 1;
                    false
                }
                // Read now where it was not before: worth keeping.
                (None, Some(_)) => true,
                _ => false,
            }
        });
        outcomes.sort_unstable_by_key(|&(delay, _)| delay);
        let together = |a: &(u32, Option<V>), b: &(u32, Option<V>)| {
            b.0 == a.0 + 1 && V::same_line(a.1.as_ref(), b.1.as_ref())
        };
        for run in outcomes.chunk_by(together) {
            for (delay, dvs) in run {
                self.put(*delay as usize, *dvs);
            }
            let text = V::write_run(run);
            self.line(&Line {
                from: Some(run[0].0),
                species: text.species,
                trainer: text.trainer,
                dvs: text.dvs.as_deref(),
                starters: text.starters.as_deref(),
                ..Line::default()
            });
        }
    }

    /// Add one encounter and write it if the last write is a second old.
    /// False when an earlier run played it already.
    pub fn trial(&mut self, at: u64, trial: Trial) -> bool {
        let known = self.trials.contains_key(&at);
        match self.trials.get(&at) {
            // Read now where it was not before is worth keeping. Read before
            // and not now changes nothing.
            Some(known) if known.dvs.is_some() || trial.dvs.is_none() => {
                self.repeated += 1;
                if trial.dvs.is_some() && *known != trial {
                    self.conflicts += 1;
                }
            }
            known => {
                if known.is_some() {
                    self.repeated += 1;
                } else {
                    self.new += 1;
                }
                self.trials.insert(at, trial);
                let mut text = String::new();
                if trial.dvs.is_some() {
                    write_dvs(&mut text, trial.dvs.as_ref());
                }
                self.line(&Line {
                    trial: Some(at),
                    species: trial.species_index,
                    dvs: trial.dvs.is_some().then_some(text.as_str()),
                    ..Line::default()
                });
            }
        }
        if self.synced.elapsed() >= SYNC_EVERY {
            self.sync();
        }
        !known
    }

    fn line(&mut self, line: &Line) {
        if let Ok(json) = serde_json::to_vec(line) {
            self.waiting.extend(json);
            self.waiting.push(b'\n');
        }
    }

    /// Write and sync what is waiting. A failure keeps it for the next try
    /// and is reported at the end: a full disk must not end a hunt.
    pub fn sync(&mut self) {
        self.synced = Instant::now();
        if self.waiting.is_empty() {
            return;
        }
        if self.torn {
            self.waiting.insert(0, b'\n');
            self.torn = false;
        }
        let written = self
            .file
            .write_all(&self.waiting)
            .and_then(|()| self.file.sync_data());
        match written {
            Ok(()) => {
                self.waiting.clear();
                self.error = None;
            }
            Err(error) => {
                self.torn = true;
                self.error = Some(error.to_string());
            }
        }
    }

    /// Note why the run ended, write everything, and say what it added.
    pub fn finish(&mut self, reason: &str, target: Option<V::Target>) -> Summary<V> {
        self.line(&Line {
            stop: Some(reason.into()),
            new: Some(self.new),
            repeated: Some(self.repeated),
            ..Line::default()
        });
        self.sync();
        Summary {
            key: self.id.clone(),
            file: self.path.display().to_string(),
            new: self.new,
            repeated: self.repeated,
            conflicts: self.conflicts,
            damaged_lines: self.damaged,
            next_delay: self.next_delay(),
            cumulative: self.cumulative(target),
            error: self.error.clone(),
        }
    }

    /// The first delay nobody has played. An egg's trials are its delays.
    fn next_delay(&self) -> u32 {
        let mut played = self.played();
        for &at in self.trials.keys() {
            if let Some(delay) = u32::try_from(at).ok().filter(|&delay| delay < MAX_ATTEMPTS) {
                played.insert(delay);
            }
        }
        played.span(0, 1).start
    }

    fn cumulative(&self, target: Option<V::Target>) -> Cumulative<V> {
        let mut total = Cumulative {
            best: self.best(target),
            ..Cumulative::default()
        };
        let delays = self
            .delays
            .iter()
            .filter(|cell| cell.played())
            .map(|cell| cell.dvs());
        // A ledger holds delays or encounters, and only a Game Boy hunt has
        // encounters.
        let trials = self.trials.values().map(|trial| trial.dvs);
        let mut seen = Vec::with_capacity(self.delays.len());
        for dvs in delays {
            total.count(dvs, target);
            seen.extend(dvs);
        }
        for dvs in trials {
            let dvs = dvs.and_then(V::from_dvs);
            total.count(dvs, target);
            seen.extend(dvs);
        }
        seen.sort_unstable();
        seen.dedup();
        total.distinct_outcomes = u32::try_from(seen.len()).unwrap_or(u32::MAX);
        total
    }
}

impl<V: Roll> Cumulative<V> {
    /// Count one more attempt, in delay order.
    fn count(&mut self, dvs: Option<V>, target: Option<V::Target>) {
        self.attempts += 1;
        let Some(dvs) = dvs else { return };
        self.completed += 1;
        // Workers play several new games side by side, so there the order of
        // the delays says nothing about how many attempts came first.
        let nth = (V::GAME_DELAYS == u32::MAX).then_some(self.attempts);
        if target.is_some_and(|target| dvs.met(&target)) {
            self.first_met = self.first_met.or(nth);
        }
        if dvs.is_shiny() {
            self.shinies += 1;
            self.first_shiny = self.first_shiny.or(nth);
            if dvs.is_strongest_shiny() {
                self.strongest_shinies += 1;
                self.first_strongest = self.first_strongest.or(nth);
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A ledger shared by a search's workers. Each keeps its outcomes for a
/// quarter of a second, and whichever worker finds the last write a second
/// old writes for all of them while the others play on.
pub struct Journal<V: Roll = Dvs> {
    pending: Mutex<Vec<(u32, Option<V>)>>,
    ledger: Mutex<Ledger<V>>,
}

impl<V: Roll> std::fmt::Debug for Journal<V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Journal").finish_non_exhaustive()
    }
}

impl<V: Roll> Journal<V> {
    pub fn new(ledger: Ledger<V>) -> Self {
        Self {
            pending: Mutex::default(),
            ledger: Mutex::new(ledger),
        }
    }

    fn push(&self, outcomes: &mut Vec<(u32, Option<V>)>) {
        lock(&self.pending).append(outcomes);
        if let Ok(mut ledger) = self.ledger.try_lock()
            && ledger.synced.elapsed() >= SYNC_EVERY
        {
            let pending = std::mem::take(&mut *lock(&self.pending));
            ledger.add(pending);
            ledger.sync();
        }
    }

    /// See `Ledger::finish`.
    pub fn finish(&self, reason: &str, target: Option<V::Target>) -> Summary<V> {
        let mut ledger = lock(&self.ledger);
        ledger.add(std::mem::take(&mut *lock(&self.pending)));
        ledger.finish(reason, target)
    }
}

/// One worker's outcomes on their way to the journal. Dropping it hands over
/// the rest.
pub struct Batch<'a, V: Roll = Dvs> {
    journal: Option<&'a Journal<V>>,
    outcomes: Vec<(u32, Option<V>)>,
    handed: Instant,
}

impl<'a, V: Roll> Batch<'a, V> {
    pub fn new(journal: Option<&'a Journal<V>>) -> Self {
        Self {
            journal,
            outcomes: Vec::new(),
            handed: Instant::now(),
        }
    }

    pub fn note(&mut self, delay: u32, dvs: Option<V>) {
        let Some(journal) = self.journal else { return };
        self.outcomes.push((delay, dvs));
        if self.handed.elapsed() >= BATCH_EVERY {
            self.handed = Instant::now();
            journal.push(&mut self.outcomes);
        }
    }

    /// Hand over what is held now, before a wait.
    pub fn hand_over(&mut self) {
        if let Some(journal) = self.journal
            && !self.outcomes.is_empty()
        {
            self.handed = Instant::now();
            journal.push(&mut self.outcomes);
        }
    }
}

impl<V: Roll> Drop for Batch<'_, V> {
    fn drop(&mut self) {
        if let Some(journal) = self.journal {
            journal.push(&mut self.outcomes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{search::Target, testkit::Scratch};

    fn key(method: &str) -> Key {
        Key {
            schema_version: SCHEMA_VERSION,
            schedule_version: SCHEDULE_VERSION,
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 5,
            bridge_sha256: "bridge".into(),
            start_sha256: "start".into(),
            state_sha256: Some("state".into()),
            method: method.into(),
        }
    }

    fn dvs(packed: u16) -> Option<Dvs> {
        Some(unpack(packed))
    }

    /// Delays `span`, each with its own number as its DVs.
    fn outcomes(span: Range<u32>) -> Vec<(u32, Option<Dvs>)> {
        span.map(|delay| (delay, dvs(delay as u16))).collect()
    }

    #[test]
    fn a_later_run_goes_on_after_the_first_and_counts_overlap_as_repeated() {
        let scratch = Scratch::new("ledger");
        let mut first: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        assert_eq!(first.played().span(0, 4), 0..4);
        // Workers finish out of order and leave a gap.
        first.add(vec![(2, dvs(2)), (0, dvs(0)), (1, None), (5, dvs(5))]);
        let done = first.finish("stopped by request", None);
        assert_eq!((done.new, done.repeated, done.next_delay), (4, 0, 3));
        assert_eq!(done.cumulative.attempts, 4);
        assert_eq!(done.cumulative.completed, 3);
        assert_eq!(done.error, None);

        let mut second: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        // Four unplayed delays: 3, 4, 6, and 7.
        assert_eq!(second.played().span(0, 4), 3..8);
        assert!(second.played().contains(5) && !second.played().contains(4));
        second.add(outcomes(0..8));
        let done = second.finish("budget", None);
        assert_eq!((done.new, done.repeated, done.conflicts), (4, 4, 0));
        assert_eq!((done.next_delay, done.cumulative.attempts), (8, 8));
        // Delay 1 was read this time, so it is no longer unread.
        assert_eq!(done.cumulative.completed, 8);

        // A third run that only repeats adds no attempts to the file.
        let size = |path: &Path| fs::metadata(path).unwrap().len();
        let mut third: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        let before = size(third.path());
        third.add(outcomes(0..8));
        third.sync();
        assert_eq!(size(third.path()), before);
        assert_eq!((third.new, third.repeated), (0, 8));
        // An outcome that changed is reported and does not replace the first.
        third.add(vec![(3, dvs(9))]);
        let done = third.finish("budget", None);
        assert_eq!((done.conflicts, done.cumulative.attempts), (1, 8));
        assert_eq!(third.delays[3].dvs(), dvs(3));
    }

    #[test]
    fn a_torn_or_damaged_line_costs_only_itself() {
        let scratch = Scratch::new("ledger");
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        ledger.add(outcomes(0..10));
        ledger.finish("budget", None);
        let path = ledger.path().to_owned();
        drop(ledger);
        let append = |bytes: &[u8]| {
            let mut file = OpenOptions::new().append(true).open(&path).unwrap();
            file.write_all(bytes).unwrap();
        };
        append(b"{\"from\":10,\"dvs\":\"000a0");
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        assert_eq!((ledger.damaged, ledger.played().span(0, 1).start), (1, 10));
        // What follows the torn line starts a line of its own.
        ledger.add(outcomes(10..12));
        ledger.finish("budget", None);
        // Zeros a file system may leave after a power cut, half a delay, a
        // delay past the last one, and a letter that is no digit.
        append(b"\0\0\0\0\n{\"from\":20,\"dvs\":\"000\"}\n{\"from\":4999999,\"dvs\":\"00000000\"}\n{\"from\":20,\"dvs\":\"00zz\"}\n");
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        let done = ledger.finish("budget", None);
        assert_eq!((done.damaged_lines, done.cumulative.attempts), (5, 12));

        // A file torn in its very first line gets its key again.
        fs::write(&path, b"{\"key\":{\"sche").unwrap();
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        ledger.add(outcomes(0..3));
        ledger.finish("budget", None);
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        assert_eq!(ledger.finish("budget", None).cumulative.attempts, 3);
    }

    #[test]
    fn another_start_never_shares_a_ledger() {
        let scratch = Scratch::new("ledger");
        let own = key("starter");
        let mut ledger: Ledger = Ledger::open(&scratch.0, &own).unwrap();
        ledger.add(outcomes(0..3));
        ledger.finish("budget", None);
        let changes: [fn(&mut Key); 8] = [
            |key| key.schedule_version += 1,
            |key| key.rom_sha256.push('x'),
            |key| key.engine.push('x'),
            |key| key.bridge_abi += 1,
            |key| key.bridge_sha256.push('x'),
            |key| key.start_sha256.push('x'),
            |key| key.state_sha256 = None,
            |key| key.method.push('x'),
        ];
        for change in changes {
            let mut other = own.clone();
            change(&mut other);
            let opened: Ledger = Ledger::open(&scratch.0, &other).unwrap();
            assert_ne!(opened.path(), ledger.path());
            assert_eq!(opened.played().span(0, 1).start, 0);
            // A file under the wrong name is refused, not merged.
            fs::copy(ledger.path(), opened.path()).unwrap();
            assert!(Ledger::<Dvs>::open(&scratch.0, &other).is_err());
        }
        // So are outcomes with no key above them.
        fs::write(ledger.path(), "{\"from\":0,\"dvs\":\"0000\"}\n").unwrap();
        assert!(Ledger::<Dvs>::open(&scratch.0, &own).is_err());
    }

    #[test]
    fn luck_and_the_best_come_from_every_distinct_attempt() {
        let scratch = Scratch::new("ledger");
        let shiny = Target::parse("shiny").unwrap();
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        ledger.add(vec![(0, dvs(0xffff)), (3, dvs(0x2aaa)), (4, dvs(0xfaaa))]);
        // Without a target the highest total is the best; a shiny target
        // ranks the shinies first.
        assert_eq!(ledger.best(None).unwrap().delay, 0);
        assert_eq!(ledger.best(Some(shiny)).unwrap().delay, 4);
        let done = ledger.finish("budget", Some(shiny));
        let total = done.cumulative;
        assert_eq!((total.shinies, total.strongest_shinies), (2, 1));
        // The gap at delays 1 and 2 was not played and is not counted.
        assert_eq!(
            (total.first_shiny, total.first_strongest),
            (Some(2), Some(3))
        );
        assert_eq!(total.first_met, Some(2));
        assert_eq!(total.best.unwrap().delay, 4);
    }

    #[test]
    fn encounters_are_told_apart_by_their_frame() {
        let scratch = Scratch::new("ledger");
        let met = |species, packed| Trial {
            species_index: Some(species),
            dvs: dvs(packed),
        };
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("wild_grass/ROUTE_29")).unwrap();
        ledger.trial(400, met(19, 1));
        ledger.trial(900, met(16, 2));
        ledger.finish("frame budget", None);
        let mut again: Ledger = Ledger::open(&scratch.0, &key("wild_grass/ROUTE_29")).unwrap();
        for (at, trial) in [(400, met(19, 1)), (900, met(16, 2)), (1300, met(16, 2))] {
            again.trial(at, trial);
        }
        let done = again.finish("frame budget", None);
        assert_eq!((done.new, done.repeated, done.conflicts), (1, 2, 0));
        assert_eq!(done.cumulative.attempts, 3);
        assert_eq!(done.cumulative.distinct_outcomes, 2);
    }

    #[test]
    fn workers_share_a_journal_without_losing_or_doubling_an_attempt() {
        let scratch = Scratch::new("ledger");
        let journal = Journal::new(Ledger::open(&scratch.0, &key("starter")).unwrap());
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let journal = &journal;
                scope.spawn(move || {
                    let mut batch = Batch::new(Some(journal));
                    for delay in (worker..40_000).step_by(8) {
                        batch.note(delay, dvs(delay as u16));
                    }
                });
            }
        });
        let done = journal.finish("budget", None);
        assert_eq!((done.new, done.repeated), (40_000, 0));
        let mut ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        assert_eq!(ledger.finish("budget", None).cumulative.attempts, 40_000);
        // Consecutive delays share one line, so the file stays near four
        // bytes an attempt.
        let size = fs::metadata(ledger.path()).unwrap().len();
        assert!(size < 40_000 * 5, "{size}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let scratch = Scratch::new("ledger");
        let ledger: Ledger = Ledger::open(&scratch.0, &key("starter")).unwrap();
        let path = ledger.path().to_owned();
        let elsewhere = scratch.0.join("elsewhere");
        fs::rename(&path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert!(Ledger::<Dvs>::open(&scratch.0, &key("starter")).is_err());
    }
}
