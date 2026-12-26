//! Wild hunts: what is kept when one stops, and several workers on one save.
//!
//! Every worker plays its own copy of the same published save from power-on.
//! The emulator is deterministic, so each waits its own number of frames
//! before its first step. The waits are written down before anything is
//! played and never change. This is play and nothing else: no state is
//! edited and no outcome is predicted.
//!
//! A find is on disk in the player's session, and read back from there,
//! before another worker is told to stop. `finds::Kept` is the proof of that,
//! and `Shared::found` takes nothing less.

use crate::{
    Result,
    game::{self, Dvs},
    hunt::{self, Method, Played, Reading, Target, Trial, Watch},
    ledger::Ledger,
    proof::{Recorder, Taken},
    protocol::Segment,
    routine,
    search::{
        self, Admission, AdmissionReport, MemorySample, SearchDriver, Slot,
        admission::{self, Crew},
    },
    session::{
        self, Session,
        evidence::Way,
        finds::{self, Find, Kept, Kind},
        hunts::{self, Branch, Plan, Planned},
    },
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// Frames the game may take to load a save and reach the overworld.
const LOAD_FRAMES: u64 = 6000;
/// Equal encounters in a row that make two workers' streams one stream.
const RUN: usize = 3;
/// How often a find that could not be written is tried again when no other
/// worker plays any more.
pub const LAST_TRIES: u32 = 5;

/// Work RAM and high RAM that count time and nothing else in English Crystal
/// 1.1: the game clock, the hardware clock, and the frame counters. The
/// random bytes at FFE1 and FFE2 are not among them.
const CLOCKS: [(usize, usize); 6] = [
    (0x14c3, 6),
    (0x200d, 5),
    (0x2014, 1),
    (0x2016, 1),
    (0x2018, 1),
    (0x201b, 1),
];

/// What a trial starts from. Two workers with the same key play the same
/// trials from here on. The divider register also feeds the game's random
/// numbers and the engine's bridge does not read it, so a key that is new
/// does not show that the trials are: `Trials` also compares what was met.
fn start_key(memory: &[u8]) -> String {
    let mut memory = memory.to_vec();
    for (at, length) in CLOCKS {
        if let Some(clock) = memory.get_mut(at..at + length) {
            clock.fill(0);
        }
    }
    game::sha256(&memory)
}

type Met = (u8, Dvs);

/// Every trial of a hunt, counted once whichever worker played it.
#[derive(Debug, Default)]
pub struct Trials {
    starts: BTreeMap<String, usize>,
    runs: BTreeMap<[Met; RUN], usize>,
    /// The latest encounters of each worker, unbroken by an unread one, and
    /// whether each was counted as distinct.
    latest: BTreeMap<usize, Vec<(Met, bool)>>,
    distinct: u32,
    repeated: u32,
}

impl Trials {
    /// A worker is about to play a trial from this memory. The worker that
    /// did so before, if one did.
    pub fn start(&mut self, worker: usize, memory: &[u8]) -> Option<usize> {
        // Nothing was read here, and two unread starts are not a repeat.
        if memory.is_empty() {
            return None;
        }
        let key = start_key(memory);
        let before = self.starts.get(&key).copied();
        self.starts.entry(key).or_insert(worker);
        before
    }

    /// A worker finished a trial, `known` when an earlier hunt played it
    /// already. The worker whose stream it repeats, once three encounters in
    /// a row are the same.
    pub fn met(
        &mut self,
        worker: usize,
        species: Option<u8>,
        dvs: Option<Dvs>,
        known: bool,
    ) -> Option<usize> {
        if known {
            self.repeated += 1;
        } else {
            self.distinct += 1;
        }
        let latest = self.latest.entry(worker).or_default();
        let (Some(species), Some(dvs)) = (species, dvs) else {
            latest.clear();
            return None;
        };
        latest.push(((species, dvs), !known));
        if latest.len() > RUN {
            latest.remove(0);
        }
        let met: Vec<Met> = latest.iter().map(|&(met, _)| met).collect();
        let run: [Met; RUN] = met.try_into().ok()?;
        let before = self.runs.get(&run).copied();
        self.runs.entry(run).or_insert(worker);
        if before.is_some() {
            // The first two were counted before they could be recognized.
            for (_, counted) in latest {
                if std::mem::take(counted) {
                    self.distinct -= 1;
                    self.repeated += 1;
                }
            }
        }
        before
    }

    pub fn distinct(&self) -> u32 {
        self.distinct
    }

    pub fn repeated(&self) -> u32 {
        self.repeated
    }
}

/// Follows one hunt: its ledger, the finds it may pass, and, in a hunt with
/// several workers, what the others do.
pub struct Follow<'a> {
    pub ledger: Option<Ledger>,
    /// Finds the player already decided about.
    pub decided: &'a [Find],
    /// Hash of the save this hunt plays from.
    pub base: &'a str,
    /// Whether a hunt with one worker is asked to stop.
    pub interrupted: Option<&'a dyn Fn() -> bool>,
    /// The frame and the level of the latest encounter.
    met: (u64, u8),
    /// The latest encounter, unless it is one to run from.
    read: Option<(u64, Reading)>,
    walk: Option<Walk<'a>>,
}

struct Walk<'a> {
    worker: usize,
    slot: &'a Slot,
    shared: &'a Shared<'a>,
    repeats: Option<usize>,
}

impl<'a> Follow<'a> {
    pub fn alone(ledger: Option<Ledger>, decided: &'a [Find], base: &'a str) -> Self {
        Self {
            ledger,
            decided,
            base,
            interrupted: None,
            met: (0, 0),
            read: None,
            walk: None,
        }
    }

    /// What a hunt that failed had read and would have stopped for.
    pub fn unkept(&self, plan: &Plan, target: Target, error: &str) -> Option<Lost> {
        self.read
            .filter(|&(_, read)| stops_for(target, plan.pass_shinies, read))
            .map(|read| Lost::read(plan, 0, read, error))
    }
}

impl Watch for Follow<'_> {
    fn logged(&mut self, at: u64, trial: &Trial) {
        let read = crate::ledger::Trial::from(trial);
        let ledger = self.ledger.as_mut();
        let known = ledger.is_some_and(|ledger| !ledger.trial(at, read));
        if let Some(walk) = &mut self.walk {
            let (species, dvs) = (read.species_index, read.dvs);
            let before = lock(&walk.shared.trials).met(walk.worker, species, dvs, known);
            walk.repeats = walk.repeats.or(before);
            walk.slot.finished.fetch_add(1, Ordering::Relaxed);
            walk.shared
                .progress
                .finished
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    fn standing(&mut self, fresh: bool, memory: &[u8]) -> Option<&'static str> {
        if self.interrupted.is_some_and(|interrupted| interrupted()) {
            return Some(INTERRUPTED);
        }
        let walk = self.walk.as_mut()?;
        if fresh && walk.repeats.is_none() {
            walk.repeats = lock(&walk.shared.trials).start(walk.worker, memory);
        }
        if walk.repeats.is_some() {
            return Some(REPEAT);
        }
        // Between two trials nothing is open. The game stands still while a
        // worker rests, so afterwards it plays on in the stream it was in.
        let shared = walk.shared;
        if walk.slot.rest.load(Ordering::Acquire) {
            if let Some(ledger) = &mut self.ledger {
                ledger.sync();
            }
            walk.slot.take_rest(&shared.progress.workers, || {
                (shared.interrupted)()
                    || shared.stop.load(Ordering::Acquire)
                    || walk.slot.retire.load(Ordering::Acquire)
            });
        }
        if (walk.shared.interrupted)() {
            return Some(INTERRUPTED);
        }
        if walk.shared.stop.load(Ordering::Acquire) {
            return Some(FOUND_ELSEWHERE);
        }
        walk.slot.retire.load(Ordering::Acquire).then_some(RETIRED)
    }

    fn met(&mut self, at: u64, reading: Reading, level: u8) -> bool {
        self.met = (at, level);
        let decided = self
            .decided
            .iter()
            .any(|find| find.is_at(self.base, at, reading.species_index, reading.dvs));
        self.read = (!decided).then_some((at, reading));
        if let Some(walk) = &self.walk {
            *lock(&walk.shared.read[walk.worker]) = self.read;
        }
        decided
    }
}

/// The hunt played all its frames.
pub const PLAYED: &str = "frame budget";
pub const REPEAT: &str = "repeats another worker";
pub const INTERRUPTED: &str = "interrupted";
pub const FOUND_ELSEWHERE: &str = "another worker's find was kept";
pub const RETIRED: &str = "one worker too many for this machine";

/// Why a hunt stopped, when that is a find.
pub fn kind(stop: &str) -> Option<Kind> {
    match stop {
        "match" => Some(Kind::Match),
        hunt::OTHER_SHINY => Some(Kind::OtherShiny),
        hunt::UNPLAYED_SHINY => Some(Kind::UnplayedShiny),
        _ => None,
    }
}

/// The label for the checkpoint of what stopped a hunt.
pub fn label(played: &Played) -> Result<String> {
    let reading = played.reading.unwrap_or_default();
    let (Some(species), Some(dvs)) = (reading.species_index, reading.dvs) else {
        return Err("The find's species and DVs were not read".into());
    };
    Ok(finds::label(species, &dvs))
}

/// The record of what stopped `worker` of a hunt, at `checkpoint` in
/// `session_id`.
pub fn find(
    plan: &Plan,
    worker: usize,
    session_id: &str,
    checkpoint: &str,
    played: &Played,
    follow: &Follow,
    taken: Option<&Taken>,
) -> Result<Find> {
    let kind = kind(played.stop).ok_or("The hunt did not stop for a find")?;
    let reading = played.reading.unwrap_or_default();
    let (Some(species_index), Some(dvs)) = (reading.species_index, reading.dvs) else {
        return Err("The find's species and DVs were not read".into());
    };
    let (frame, level) = follow.met;
    Ok(Find {
        schema_version: finds::SCHEMA,
        session_id: session_id.into(),
        game_id: plan.game_id.clone(),
        rom_sha256: plan.rom_sha256.clone(),
        checkpoint: checkpoint.into(),
        delay: None,
        hunt: plan.id.clone(),
        worker: u32::try_from(worker)?,
        wait: plan.seats.get(worker).map_or(0, |seat| seat.wait),
        base_revision: plan.base_revision,
        base_save_sha256: plan.base_save_sha256.clone(),
        frame,
        kind,
        method: plan.method.clone(),
        map: plan.map.clone(),
        target: plan.target.clone(),
        frames: plan.frames,
        species_index,
        level: Some(level),
        shiny: game::gen2_shiny(&dvs),
        dvs,
        held_item: reading.held_item,
        memory_sha256: taken.map(|taken| taken.memory_sha256.clone()),
        origin: None,
    })
}

/// Starts workers. The real one runs a process; tests play a script.
pub trait Stage: Sync {
    type Driver<'a>: SearchDriver;
    /// Run a worker on the session at `branch` from power-on for as long as
    /// `play` takes, and stop it. Its process id goes to `pid`.
    fn with<T>(
        &self,
        branch: &Path,
        pid: &AtomicU32,
        play: impl FnMut(&mut Self::Driver<'_>) -> T,
    ) -> Result<T>;
}

/// Worker processes with the real engine.
pub struct Workers<'a> {
    pub executable: &'a Path,
    pub backend: &'a Path,
}

impl Stage for Workers<'_> {
    type Driver<'a> = routine::WorkerDriver<'a>;

    fn with<T>(
        &self,
        branch: &Path,
        pid: &AtomicU32,
        mut play: impl FnMut(&mut Self::Driver<'_>) -> T,
    ) -> Result<T> {
        let mut client =
            crate::client::Client::spawn_headless(self.executable, branch, self.backend)?;
        pid.store(client.process_id(), Ordering::Release);
        let played = {
            let mut driver = routine::WorkerDriver::start(&mut client)?;
            play(&mut driver)
        };
        // A worker that is gone published nothing, and what it found is
        // settled from its folder. `play` said so already.
        let _ = client.stop();
        Ok(played)
    }
}

/// What a caller can watch while a hunt runs.
#[derive(Debug, Default)]
pub struct Progress {
    pub finished: AtomicU32,
    pub kept: AtomicU32,
    /// Workers that look for encounters now, without those that rest.
    pub workers: AtomicU32,
}

/// A hunt with several workers.
pub struct Hunt<'a> {
    /// The player's session. Its lock is held for the whole hunt.
    pub session: &'a Session,
    pub plan: &'a Planned,
    pub method: Method,
    pub target: Target,
    pub admission: Admission,
    pub memory: Option<fn(u32) -> Option<MemorySample>>,
    /// Finds the player already decided about.
    pub decided: &'a [Find],
    /// The ledger of the trials after one wait.
    pub ledger: &'a (dyn Fn(u32) -> Option<Ledger> + Sync),
    pub interrupted: &'a (dyn Fn() -> bool + Sync),
    /// How long to wait before a failed write is tried again.
    pub patience: Duration,
    /// Told of an encounter the first time that writing it down fails, while
    /// it is still tried. The run may not live to report it.
    pub trouble: &'a (dyn Fn(&Lost) + Sync),
}

struct Shared<'a> {
    trials: Mutex<Trials>,
    stop: AtomicBool,
    /// What each worker read last, with its frame. It is out of the worker's
    /// hands, so that it is known also when its thread ends in the middle.
    read: Vec<Mutex<Option<(u64, Reading)>>>,
    /// What each worker could not write down, kept here for the same reason.
    trouble: Vec<Mutex<Option<Lost>>>,
    /// More workers may still be started.
    staffing: AtomicBool,
    /// Workers that still look for encounters.
    playing: AtomicU32,
    finds: Mutex<Vec<Kept>>,
    /// Imports take turns.
    writing: Mutex<()>,
    interrupted: &'a (dyn Fn() -> bool + Sync),
    progress: &'a Progress,
}

impl Shared<'_> {
    /// Tell the others to stop. Only a find that was read back from the
    /// player's session can do that.
    fn found(&self, kept: Kept) {
        lock(&self.finds).push(kept);
        self.progress.kept.fetch_add(1, Ordering::Relaxed);
        self.stop.store(true, Ordering::Release);
    }
}

/// Counts a worker as looking for encounters until this is dropped, however
/// its thread ends.
struct Looking<'a>(&'a Shared<'a>);

impl<'a> Looking<'a> {
    fn new(shared: &'a Shared<'a>) -> Self {
        shared.playing.fetch_add(1, Ordering::AcqRel);
        shared.progress.workers.fetch_add(1, Ordering::Relaxed);
        Self(shared)
    }
}

impl Drop for Looking<'_> {
    fn drop(&mut self) {
        self.0.playing.fetch_sub(1, Ordering::AcqRel);
        self.0.progress.workers.fetch_sub(1, Ordering::Relaxed);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One worker's part of a hunt.
#[derive(Debug, Clone, Serialize)]
pub struct Seat {
    pub worker: usize,
    pub wait: u32,
    pub stop: String,
    pub trials: u32,
    pub failures: u32,
    pub distinct_spreads: u32,
    /// The worker whose trials this one ran into.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeats_worker: Option<usize>,
    /// The error that ended it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ledger: Option<crate::ledger::Summary>,
}

/// An encounter that was read and could not be kept.
#[derive(Debug, Clone, Serialize)]
pub struct Lost {
    pub worker: usize,
    pub wait: u32,
    pub species_index: Option<u8>,
    pub dvs: Option<Dvs>,
    /// Frames from power-on.
    pub frame: u64,
    pub error: String,
}

impl Lost {
    pub fn new(plan: &Plan, worker: usize, played: &Played, follow: &Follow, error: &str) -> Self {
        let reading = played.reading.unwrap_or_default();
        Self::read(plan, worker, (follow.met.0, reading), error)
    }

    fn read(plan: &Plan, worker: usize, (frame, reading): (u64, Reading), error: &str) -> Self {
        Self {
            worker,
            wait: plan.seats.get(worker).map_or(0, |seat| seat.wait),
            species_index: reading.species_index,
            dvs: reading.dvs,
            frame,
            error: error.into(),
        }
    }
}

/// Whether a hunt stops for this, once it has read it.
fn stops_for(target: Target, pass_shinies: bool, reading: Reading) -> bool {
    hunt::judge(target, reading) == hunt::Verdict::Keep
        || (!pass_shinies && reading.dvs.as_ref().is_some_and(game::gen2_shiny))
}

impl Report {
    /// The waits that were played to the end, or to a find that is kept.
    pub fn through(&self) -> Vec<u32> {
        let whole = self.seats.iter().filter(|seat| {
            let found = kind(&seat.stop).is_some();
            let lost = self.lost.iter().any(|lost| lost.worker == seat.worker);
            seat.failure.is_none() && !lost && (found || seat.stop == PLAYED)
        });
        whole.map(|seat| seat.wait).collect()
    }
}

#[derive(Debug)]
pub struct Report {
    pub seats: Vec<Seat>,
    /// Every find, read back from the player's session, best first.
    pub finds: Vec<Find>,
    pub lost: Vec<Lost>,
    /// Branch folders that stay, and why.
    pub branches: Vec<(PathBuf, String)>,
    pub distinct: u32,
    pub repeated: u32,
    /// The odds a worker played at.
    pub odds: Option<&'static str>,
    pub admission: AdmissionReport,
    pub elapsed: Duration,
}

/// What came of one worker, before its branch is settled.
struct Outcome {
    odds: Option<&'static str>,
    seat: Seat,
    lost: Option<Lost>,
}

/// The workers of a running hunt, for measured admission.
struct Team<'t, 'scope> {
    spawn: &'t dyn Fn(usize) -> thread::ScopedJoinHandle<'scope, Result<Outcome>>,
    handles: Vec<thread::ScopedJoinHandle<'scope, Result<Outcome>>>,
    /// Trials each worker had finished when it was started or last woken.
    woken: Vec<u32>,
    slots: &'t [Slot],
    shared: &'t Shared<'t>,
    memory: Option<fn(u32) -> Option<MemorySample>>,
    clock: Box<dyn Fn() -> Duration + 't>,
}

impl Crew for Team<'_, '_> {
    fn start(&mut self, workers: usize) {
        let from = self.handles.len();
        self.handles
            .extend((from..from + workers).map(|worker| (self.spawn)(worker)));
        self.woken.resize(self.handles.len(), 0);
    }

    fn rest(&mut self, workers: std::ops::Range<usize>, rest: bool) {
        for worker in workers {
            let slot = &self.slots[worker];
            self.woken[worker] = slot.finished.load(Ordering::Relaxed);
            slot.rest.store(rest, Ordering::Release);
        }
    }

    /// Every worker has a stream of its own and misses nothing.
    fn catches_up(&self) -> bool {
        false
    }

    fn retire(&mut self, workers: std::ops::Range<usize>) {
        for slot in &self.slots[workers] {
            slot.retire.store(true, Ordering::Release);
        }
    }

    fn resting(&self, worker: usize) -> bool {
        self.slots[worker].resting.load(Ordering::Acquire)
    }

    fn played(&self, worker: usize) -> bool {
        self.slots[worker].finished.load(Ordering::Relaxed) > self.woken[worker]
    }

    /// A worker with a find looks no further. It may still be writing it down,
    /// and neither rests nor plays then.
    fn ended(&self, worker: usize) -> bool {
        self.handles[worker].is_finished() || self.slots[worker].unneeded.load(Ordering::Acquire)
    }

    fn failed_to_start(&self, worker: usize) -> bool {
        let slot = &self.slots[worker];
        self.handles[worker].is_finished()
            && slot.finished.load(Ordering::Relaxed) == 0
            && !slot.unneeded.load(Ordering::Acquire)
    }

    fn over(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
            || (self.shared.interrupted)()
            || self.handles.iter().all(|handle| handle.is_finished())
    }

    fn finished(&self) -> u32 {
        self.shared.progress.finished.load(Ordering::Relaxed)
    }

    fn memory(&self, worker: usize) -> Option<MemorySample> {
        search::read_memory(self.memory, &self.slots[worker])
    }

    fn now(&self) -> Duration {
        (self.clock)()
    }

    fn wait(&mut self) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Play a planned hunt. Every worker's branch is settled before this returns:
/// what it found is in the player's session, or its folder is in the report.
pub fn run<S: Stage>(stage: &S, hunt: &Hunt, progress: &Progress) -> Result<Report> {
    run_with(stage, hunt, progress, |team| {
        admission::staff(team, hunt.admission, hunt.plan.seats.len())
    })
}

/// `steward` starts the workers and decides who rests.
fn run_with<S: Stage>(
    stage: &S,
    hunt: &Hunt,
    progress: &Progress,
    steward: impl FnOnce(&mut Team) -> AdmissionReport,
) -> Result<Report> {
    let plan: &Plan = hunt.plan;
    let workers = plan.seats.len();
    if workers == 0 {
        return Err("At least one worker is required".into());
    }
    let started = Instant::now();
    let shared = Shared {
        trials: Mutex::default(),
        stop: AtomicBool::new(false),
        read: (0..workers).map(|_| Mutex::default()).collect(),
        trouble: (0..workers).map(|_| Mutex::default()).collect(),
        staffing: AtomicBool::new(true),
        playing: AtomicU32::new(0),
        finds: Mutex::default(),
        writing: Mutex::default(),
        interrupted: hunt.interrupted,
        progress,
    };
    let slots: Vec<Slot> = (0..workers).map(|_| Slot::default()).collect();
    let (outcomes, admission) = thread::scope(|scope| {
        let spawn = |worker: usize| {
            let (shared, slot) = (&shared, &slots[worker]);
            let looking = Looking::new(shared);
            scope.spawn(move || Ok(play_seat(stage, hunt, shared, worker, slot, looking)))
        };
        let mut team = Team {
            spawn: &spawn,
            handles: Vec::new(),
            woken: Vec::new(),
            slots: &slots,
            shared: &shared,
            memory: hunt.memory,
            clock: Box::new(move || started.elapsed()),
        };
        let admission = {
            // Also when the steward panics: nobody may wait for more then.
            let _staffed = Staffed(&shared.staffing);
            steward(&mut team)
        };
        let handles = team.handles;
        let outcomes: Vec<Result<Outcome>> = handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("A hunt worker's thread panicked".into()))
            })
            .collect();
        (outcomes, admission)
    });
    let mut report = Report {
        seats: Vec::new(),
        finds: Vec::new(),
        lost: Vec::new(),
        branches: Vec::new(),
        distinct: 0,
        repeated: 0,
        odds: None,
        admission,
        elapsed: started.elapsed(),
    };
    let mut kept = std::mem::take(&mut *lock(&shared.finds));
    let root = hunt.session.directory.parent();
    for (worker, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Ok(outcome) => {
                report.odds = report.odds.or(outcome.odds);
                report.seats.push(outcome.seat);
                report.lost.extend(outcome.lost);
            }
            Err(error) => {
                // It says nothing any more. What it had read says enough.
                let error = error.to_string();
                let trouble = lock(&shared.trouble[worker]).take();
                let read = lock(&shared.read[worker]).take();
                let read = read
                    .filter(|&(_, read)| stops_for(hunt.target, plan.pass_shinies, read))
                    .map(|read| Lost::read(plan, worker, read, &error));
                report.lost.extend(trouble.or(read));
                report.seats.push(empty_seat(plan, worker, error));
            }
        }
        // Everything the branch holds, also what its worker did not live to
        // say, comes home before the branch goes.
        let branch = root
            .ok_or("The session has no containing directory")?
            .join(&plan.seats[worker].branch);
        if std::fs::symlink_metadata(&branch).is_err() {
            continue;
        }
        if let Some(lost) = report.lost.iter().find(|lost| lost.worker == worker) {
            report.branches.push((branch, lost.error.clone()));
            continue;
        }
        let settled = hunts::settle(
            &hunt.session.directory,
            &Branch {
                folder: &branch,
                plan,
                worker,
            },
        );
        match settled {
            Ok(home) => {
                kept.extend(home.finds);
                let stays = home.stays.map(|why| (branch, why.to_owned()));
                report.branches.extend(stays);
            }
            Err(error) => report.branches.push((branch, error.to_string())),
        }
    }
    // Without this the next look names the hunt as one that was cut short.
    let lost: Vec<u32> = report.lost.iter().map(|lost| lost.wait).collect();
    let _ = hunts::finished(&hunt.session.directory, plan, &lost, &report.through());
    for kept in kept {
        if !report.finds.contains(kept.find()) {
            report.finds.push(kept.find().clone());
        }
    }
    report.finds.sort_by_key(Find::rank);
    let trials = lock(&shared.trials);
    (report.distinct, report.repeated) = (trials.distinct(), trials.repeated());
    drop(trials);
    Ok(report)
}

struct Staffed<'a>(&'a AtomicBool);

impl Drop for Staffed<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn empty_seat(plan: &Plan, worker: usize, failure: String) -> Seat {
    Seat {
        worker,
        wait: plan.seats[worker].wait,
        stop: "failed".into(),
        trials: 0,
        failures: 0,
        distinct_spreads: 0,
        repeats_worker: None,
        failure: Some(failure),
        ledger: None,
    }
}

/// A find in the hands of the thread that must get it onto the disk.
struct Held {
    played: Played,
    taken: Option<Taken>,
    /// Its checkpoint in the branch, once there is one.
    checkpoint: Option<String>,
}

fn play_seat<S: Stage>(
    stage: &S,
    hunt: &Hunt,
    shared: &Shared,
    worker: usize,
    slot: &Slot,
    looking: Looking,
) -> Outcome {
    let mut looking = Some(looking);
    let plan: &Plan = hunt.plan;
    let wait = plan.seats[worker].wait;
    let mut follow = Follow {
        ledger: (hunt.ledger)(wait),
        decided: hunt.decided,
        base: &plan.base_save_sha256,
        interrupted: None,
        met: (0, 0),
        read: None,
        walk: Some(Walk {
            worker,
            slot,
            shared,
            repeats: None,
        }),
    };
    let mut held: Option<Held> = None;
    let mut kept = None;
    let mut tries = 0;
    let branch =
        session::branch_revision(hunt.session, &plan.seats[worker].branch, plan.base_revision);
    let result = branch.and_then(|branch| {
        let played = stage.with(&branch, &slot.pid, |driver| -> Result<Played> {
            let mut driver = Recorder::new(driver);
            let played = walk(&mut driver, hunt, wait, &mut follow)?;
            if kind(played.stop).is_some() {
                driver.note_match();
                let held = held.insert(Held {
                    played: played.clone(),
                    taken: driver.matched().cloned(),
                    checkpoint: None,
                });
                // This worker looks no further, whatever comes of the write.
                looking = None;
                slot.unneeded.store(true, Ordering::Release);
                // Nothing is pressed here until it is kept.
                while kept.is_none() && driver.alive() {
                    match keep(&mut driver, hunt, shared, worker, &follow, held, &branch) {
                        Ok(done) => kept = Some(done),
                        Err(error) => {
                            fails(hunt, shared, worker, held, &follow, &*error);
                            tries += 1;
                            if gives_up(hunt, shared, tries) {
                                break;
                            }
                        }
                    }
                }
            }
            Ok(played)
        })??;
        // The worker is gone and the find is not kept: play the same inputs
        // again in a new one.
        while let (Some(held), None) = (&mut held, &kept)
            && !gives_up(hunt, shared, tries)
        {
            tries += 1;
            let again = stage.with(&branch, &slot.pid, |driver| {
                let mut driver = Recorder::new(driver);
                replay(&mut driver, held)?;
                keep(&mut driver, hunt, shared, worker, &follow, held, &branch)
            });
            match again.and_then(|again| again) {
                Ok(done) => kept = Some(done),
                Err(error) => fails(hunt, shared, worker, held, &follow, &*error),
            }
        }
        Ok(played)
    });
    drop(looking);
    let lost = match (&held, kept) {
        (Some(_), Some(kept)) => {
            shared.found(kept);
            None
        }
        (Some(held), None) => Some(lock(&shared.trouble[worker]).take().unwrap_or_else(|| {
            Lost::new(plan, worker, &held.played, &follow, "it was not written")
        })),
        (None, _) => None,
    };
    let odds = result.as_ref().ok().map(|played| played.odds);
    let mut seat = match result {
        Ok(played) => {
            slot.unneeded.store(true, Ordering::Release);
            Seat {
                worker,
                wait,
                stop: played.stop.into(),
                trials: slot.finished.load(Ordering::Relaxed),
                failures: played.log.failures(),
                distinct_spreads: played.log.distinct_spreads(),
                repeats_worker: follow.walk.as_ref().and_then(|walk| walk.repeats),
                failure: None,
                ledger: None,
            }
        }
        Err(error) => Seat {
            trials: slot.finished.load(Ordering::Relaxed),
            ..empty_seat(plan, worker, error.to_string())
        },
    };
    seat.ledger = follow
        .ledger
        .as_mut()
        .map(|ledger| ledger.finish(&seat.stop, None));
    Outcome { odds, seat, lost }
}

/// Writing a find down failed. The first time, somebody is told at once.
fn fails(
    hunt: &Hunt,
    shared: &Shared,
    worker: usize,
    held: &Held,
    follow: &Follow,
    error: &dyn std::error::Error,
) {
    let error = error.to_string();
    let mut trouble = lock(&shared.trouble[worker]);
    if let Some(lost) = &mut *trouble {
        lost.error = error;
        return;
    }
    let lost = Lost::new(hunt.plan, worker, &held.played, follow, &error);
    // On record first, where it outlives this thread: whatever comes of
    // telling it, it is lost, and why is known.
    *trouble = Some(lost.clone());
    drop(trouble);
    (hunt.trouble)(&lost);
}

/// Wait before the next try, or say that there is none: the player asked to
/// stop, or no other worker plays any more, and it failed often enough.
fn gives_up(hunt: &Hunt, shared: &Shared, tries: u32) -> bool {
    if tries == 0 {
        return false;
    }
    // The first find can come while the others are not started yet.
    let nobody =
        shared.playing.load(Ordering::Acquire) == 0 && !shared.staffing.load(Ordering::Acquire);
    let ending = (hunt.interrupted)() || nobody;
    if ending && tries >= LAST_TRIES {
        return true;
    }
    thread::sleep(hunt.patience.saturating_mul(tries.min(10)));
    false
}

/// From power-on: load the save and stand still for `wait` frames, or until
/// the hunt is to stop. That is asked again before the first step.
pub fn load(driver: &mut impl routine::Driver, wait: u32, stop: impl Fn() -> bool) -> Result<()> {
    routine::continue_saved_game(driver, LOAD_FRAMES)?;
    let mut left = u64::from(wait);
    while left > 0 && !stop() {
        let step = left.min(routine::IDLE_FRAMES);
        driver.run(&[Segment {
            keys: 0,
            frames: u16::try_from(step)?,
        }])?;
        left -= step;
    }
    Ok(())
}

/// From power-on: load the save, wait, and hunt.
fn walk(
    driver: &mut impl SearchDriver,
    hunt: &Hunt,
    wait: u32,
    follow: &mut Follow,
) -> Result<Played> {
    if let Some(Walk { slot, shared, .. }) = follow.walk {
        load(driver, wait, || {
            (shared.interrupted)()
                || shared.stop.load(Ordering::Acquire)
                || slot.retire.load(Ordering::Acquire)
        })?;
    }
    hunt::play_logged(
        driver,
        hunt.method,
        hunt.target,
        hunt.plan.frames,
        hunt.plan.pass_shinies,
        follow,
    )
}

/// Play the inputs that led to a find in a new worker, and check that it
/// stands where the first one stood.
fn replay(driver: &mut impl SearchDriver, held: &Held) -> Result<()> {
    let taken = held
        .taken
        .as_ref()
        .ok_or("The way to the find was not recorded")?;
    let inputs = taken
        .log
        .whole(None)
        .ok_or("The way to the find is not known")?;
    for schedule in inputs.schedules() {
        driver.play(&schedule)?;
    }
    if game::sha256(driver.memory()) != taken.memory_sha256 {
        return Err("Playing the same inputs again did not lead to the find".into());
    }
    Ok(())
}

/// Checkpoint the encounter, note it beside the checkpoint, copy both into
/// the player's session, and read them back there. A repeated call goes on
/// where the last one failed.
fn keep(
    driver: &mut impl SearchDriver,
    hunt: &Hunt,
    shared: &Shared,
    worker: usize,
    follow: &Follow,
    held: &mut Held,
    branch: &Path,
) -> Result<Kept> {
    let plan: &Plan = hunt.plan;
    let place = Branch {
        folder: branch,
        plan,
        worker,
    };
    let id = match &held.checkpoint {
        Some(id) => id.clone(),
        None => {
            // A worker that died right after it may have written one. A second
            // one would be listed as another find.
            let label = label(&held.played)?;
            let id = match hunts::checkpointed(&place, &label) {
                Some(id) => id,
                None => driver.checkpoint(&label)?,
            };
            held.checkpoint.insert(id).clone()
        }
    };
    let find = find(
        plan,
        worker,
        &plan.seats[worker].branch,
        &id,
        &held.played,
        follow,
        held.taken.as_ref(),
    )?;
    let start = hunt.session.revision_save(plan.base_revision)?;
    let way = held
        .taken
        .as_ref()
        .and_then(|taken| taken.log.whole(None))
        .map(|inputs| Way { start, inputs });
    let _turn = lock(&shared.writing);
    finds::record(branch, &find, way.as_ref())?;
    hunts::import(&hunt.session.directory, &place, &id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hunt::tests::{battle, got_away, overworld},
        observation::Observation,
        routine::Driver,
        session::{
            finds::State,
            hunts::{Asked, Engine},
            tests::crystal_save,
        },
        testkit::Scratch,
    };
    use std::{
        fs,
        sync::{Arc, atomic::AtomicU64, mpsc},
    };

    const STARTER: (u8, [u8; 2]) = (155, [0x93, 0x4b]);
    const BEST: [u8; 2] = [0xfa, 0xaa];
    const SHINY: [u8; 2] = [0xaa, 0xaa];

    fn dvs(packed: [u8; 2]) -> Dvs {
        Dvs::from_packed(packed)
    }

    /// Ordinary encounters, a different run for each `from`.
    fn ordinary(from: u8, count: u8) -> Vec<[u8; 2]> {
        (0..count).map(|index| [from, index]).collect()
    }

    /// Where a scripted game is. Only key presses and frames move it, so the
    /// same inputs lead to the same place however they are cut into runs.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Place {
        Grass,
        /// The cursor on FIGHT, on PACK, and on RUN.
        Battle(u8),
        /// Frames left of the text after a RUN.
        Away(u8),
    }

    /// Plays scripted encounters in a real session on disk. No emulator.
    struct Fake<'a> {
        stage: &'a Script,
        worker: usize,
        session: Session,
        place: Place,
        trial: usize,
        held: u8,
        frames: u64,
        memory: Vec<u8>,
        dead: bool,
    }

    type Hook = Box<dyn Fn(usize, usize) + Sync + Send>;

    #[derive(Default)]
    struct Script {
        parent: PathBuf,
        plan: Option<Plan>,
        streams: Vec<Vec<[u8; 2]>>,
        /// Give each worker's memory a mark of its own, as a register that
        /// cannot be read would.
        marked: bool,
        /// Called with the worker and its trial when a battle starts.
        met: Option<Hook>,
        /// Called with the worker before a checkpoint is written.
        checkpoint: Option<Hook>,
        /// No checkpoint can be written.
        refuses: bool,
        /// Workers whose process dies at the first checkpoint.
        dies: Vec<AtomicBool>,
        /// They die right after it is written, and nobody hears of it.
        written: bool,
        /// A new process does not end up in the memory the first one had.
        differs: bool,
        /// Frames for each worker, if not the usual 40,000.
        budget: Option<u64>,
    }

    impl Fake<'_> {
        fn frame(&mut self, keys: u8) {
            self.frames += 1;
            let pressed = keys != 0 && keys != self.held;
            self.held = keys;
            self.place = match self.place {
                Place::Grass if pressed && self.trial < self.stage.streams[self.worker].len() => {
                    if let Some(met) = &self.stage.met {
                        met(self.worker, self.trial);
                    }
                    Place::Battle(0)
                }
                Place::Battle(2) if pressed => Place::Away(9),
                Place::Battle(cursor) if pressed => Place::Battle(cursor + 1),
                Place::Away(0) => {
                    self.trial += 1;
                    Place::Grass
                }
                Place::Away(left) => Place::Away(left - 1),
                place => place,
            };
        }

        fn sample(&mut self) {
            let rest = self.stage.streams[self.worker].get(self.trial..);
            let mark = self.stage.marked.then_some(self.worker);
            self.memory = format!("{mark:?} {:?} {rest:?}", self.place).into_bytes();
            let died = self.stage.dies.get(self.worker);
            if self.stage.differs && died.is_some_and(|dies| !dies.load(Ordering::SeqCst)) {
                self.memory.push(b'!');
            }
        }

        fn observe(&self) -> Observation {
            let met = || dvs(self.stage.streams[self.worker][self.trial]);
            match self.place {
                Place::Grass => overworld(),
                Place::Battle(0) => battle(met(), "\u{25b6}FIGHT  PKMN"),
                Place::Battle(1) => battle(met(), "\u{25b6}PACK   RUN"),
                Place::Battle(_) => battle(met(), " PACK  \u{25b6}RUN"),
                Place::Away(_) => got_away(),
            }
        }
    }

    impl Driver for Fake<'_> {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            self.play(segments)?;
            Ok(self.observe())
        }

        fn frames(&self) -> u64 {
            self.frames
        }

        fn sampled(&self) -> &[u8] {
            &self.memory
        }
    }

    impl SearchDriver for Fake<'_> {
        fn game(&self) -> game::Game {
            game::Game::Crystal
        }
        fn restore(&mut self, _: &str) -> Result<()> {
            Err("not in this script".into())
        }
        fn mark(&mut self) -> Result<()> {
            Err("not in this script".into())
        }
        fn rewind(&mut self) -> Result<()> {
            Err("not in this script".into())
        }
        fn idle(&mut self, _: u64) -> Result<()> {
            Err("not in this script".into())
        }
        fn play(&mut self, segments: &[Segment]) -> Result<()> {
            if self.dead {
                return Err("the worker is gone".into());
            }
            for segment in segments {
                for _ in 0..segment.frames {
                    self.frame(u8::try_from(segment.keys).unwrap());
                }
            }
            self.sample();
            Ok(())
        }
        fn checkpoint(&mut self, label: &str) -> Result<String> {
            if let Some(checkpoint) = &self.stage.checkpoint {
                checkpoint(self.worker, self.trial);
            }
            if self.stage.refuses {
                return Err("no room".into());
            }
            let dies = self.stage.dies.get(self.worker);
            self.dead |= dies.is_some_and(|dies| dies.swap(false, Ordering::SeqCst));
            if self.dead && !self.stage.written {
                return Err("the worker is gone".into());
            }
            let platform = game::Platform::GameBoy;
            let mut state = vec![7; platform.state_bytes()];
            state[..4].copy_from_slice(&platform.state_magic().to_le_bytes());
            let id = self.session.checkpoint(
                "engine",
                self.frames,
                label,
                &state,
                &self.session.save,
            )?;
            if self.dead {
                return Err("the worker is gone".into());
            }
            Ok(id)
        }
        fn alive(&mut self) -> bool {
            !self.dead
        }
        fn memory(&self) -> &[u8] {
            &self.memory
        }
    }

    impl Stage for Script {
        type Driver<'a> = Fake<'a>;

        fn with<T>(
            &self,
            branch: &Path,
            _: &AtomicU32,
            mut play: impl FnMut(&mut Fake<'_>) -> T,
        ) -> Result<T> {
            let plan = self.plan.as_ref().unwrap();
            // Rule 1: the plan is on disk before a worker exists.
            assert_eq!(&hunts::load_plan(&self.parent, &plan.id).unwrap(), plan);
            let name = branch.file_name().unwrap().to_str().unwrap();
            let worker = plan.seats.iter().position(|seat| seat.branch == name);
            let mut fake = Fake {
                stage: self,
                worker: worker.unwrap(),
                session: Session::open(branch)?,
                place: Place::Grass,
                trial: 0,
                held: 0,
                frames: 0,
                memory: Vec::new(),
                dead: false,
            };
            Ok(play(&mut fake))
        }
    }

    struct Bench {
        scratch: Scratch,
        session: Option<Session>,
        progress: Arc<Progress>,
        interrupt: Arc<AtomicBool>,
        hung: AtomicBool,
        decided: Vec<Find>,
        /// What was told of while it was still tried.
        troubles: Mutex<Vec<Lost>>,
        /// Telling it panics.
        speechless: AtomicBool,
        /// The ledger of its first worker, which has wait 0.
        ledger: Option<crate::ledger::Key>,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let scratch = Scratch::new(name);
            let (rom, save) = (scratch.0.join("rom.gb"), scratch.0.join("import.sav"));
            fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
            fs::write(&save, crystal_save(&[STARTER])).unwrap();
            let directory =
                session::prepare(&rom, Some(&save), &scratch.0.join("sessions")).unwrap();
            Self {
                session: Some(Session::open(&directory).unwrap()),
                scratch,
                progress: Arc::default(),
                interrupt: Arc::default(),
                hung: AtomicBool::new(false),
                decided: Vec::new(),
                troubles: Mutex::default(),
                speechless: AtomicBool::new(false),
                ledger: None,
            }
        }

        fn parent(&self) -> &Path {
            &self.session.as_ref().unwrap().directory
        }

        fn folders(&self) -> usize {
            fs::read_dir(self.scratch.0.join("sessions"))
                .unwrap()
                .count()
        }

        fn run(&self, script: Script, waits: &[u32]) -> (Report, Plan) {
            self.run_with(script, waits, |team| {
                admission::staff(team, Admission::Fixed, waits.len())
            })
        }

        fn run_with(
            &self,
            mut script: Script,
            waits: &[u32],
            steward: impl FnOnce(&mut Team) -> AdmissionReport,
        ) -> (Report, Plan) {
            let session = self.session.as_ref().unwrap();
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
                frames: script.budget.unwrap_or(40_000),
            };
            let plan = Plan::new(session, &engine, &asked, waits, session.revision())
                .unwrap()
                .publish(session)
                .unwrap();
            script.parent = session.directory.clone();
            script.plan = Some((*plan).clone());
            let hunt = Hunt {
                session,
                plan: &plan,
                method: Method::WildGrass { map: "ROUTE_29" },
                target: Target::PerfectShiny,
                admission: Admission::Fixed,
                memory: None,
                decided: &self.decided,
                ledger: &|wait| {
                    let key = self.ledger.as_ref().filter(|_| wait == 0)?;
                    Some(Ledger::open(&session.directory, key).unwrap())
                },
                interrupted: &|| self.interrupt.load(Ordering::SeqCst),
                patience: Duration::from_millis(1),
                trouble: &|lost| {
                    assert!(!self.speechless.load(Ordering::SeqCst), "nobody listens");
                    lock(&self.troubles).push(lost.clone());
                },
            };
            let report = thread::scope(|scope| {
                let (over, watched) = mpsc::channel::<()>();
                scope.spawn(move || self.watch(&watched));
                let report = run_with(&script, &hunt, &self.progress, steward);
                drop(over);
                report.unwrap()
            });
            assert!(!self.hung(), "the hunt hung");
            (report, (*plan).clone())
        }

        /// Ends a hunt in which no trial was finished for a minute. That is no
        /// limit on how long a hunt takes, only on how long it stands still.
        fn watch(&self, over: &mpsc::Receiver<()>) {
            let finished = || self.progress.finished.load(Ordering::Relaxed);
            let mut last = (finished(), Instant::now());
            while over.recv_timeout(Duration::from_millis(100))
                == Err(mpsc::RecvTimeoutError::Timeout)
            {
                if finished() != last.0 {
                    last = (finished(), Instant::now());
                }
                if last.1.elapsed() > Duration::from_secs(60) {
                    self.hung.store(true, Ordering::SeqCst);
                    self.interrupt.store(true, Ordering::SeqCst);
                    return;
                }
            }
        }

        fn hung(&self) -> bool {
            self.hung.load(Ordering::SeqCst)
        }

        /// Wait for something the workers do.
        fn until(&self, team: &mut Team, what: &str, happened: impl Fn(&Team) -> bool) {
            while !happened(team) {
                if self.hung() {
                    // Everybody goes home before this fails.
                    team.rest(0..team.handles.len(), false);
                    panic!("hung before {what}");
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn streams(streams: impl Into<Vec<Vec<[u8; 2]>>>) -> Script {
        Script {
            streams: streams.into(),
            ..Script::default()
        }
    }

    /// Encounters that end no hunt, and no three of them like another worker's.
    fn many(worker: u8, count: u16) -> Vec<[u8; 2]> {
        (0..count)
            .map(|index| [(index >> 6) as u8, (index as u8) << 2 | worker])
            .map(|[high, low]| [high, if low == 0xaa { 0xab } else { low }])
            .collect()
    }

    /// Something a worker waits for in an encounter, so that it cannot play
    /// all its trials before the test has done its part, however busy the host
    /// is. It lets everybody go when the hunt hung.
    #[derive(Clone, Default)]
    struct Gate(Arc<AtomicBool>);

    impl Gate {
        fn open(&self) {
            self.0.store(true, Ordering::SeqCst);
        }

        fn pass(&self) {
            let since = Instant::now();
            while !self.0.load(Ordering::SeqCst) {
                assert!(since.elapsed() < Duration::from_secs(120), "never opened");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn trials(team: &Team, worker: usize) -> u32 {
        team.slots[worker].finished.load(Ordering::Relaxed)
    }

    /// A worker that rests goes on in its own stream, and what it finds then
    /// is what it would have found without the rest. One that is asked to
    /// rest while it stands at its find keeps that first.
    #[test]
    fn a_worker_that_rested_keeps_what_it_finds() {
        const FIND: usize = 33;
        let mut found = Vec::new();
        for asked_at in [None, Some(5), Some(FIND)] {
            let bench = Bench::new("wild-rested");
            let mut second = many(1, FIND as u16);
            second.push(BEST);
            let mut script = streams([many(0, 4000), second]);
            script.budget = Some(4_000_000);
            script.marked = true;
            // The second worker stands in this battle until it was asked.
            let (at, asked) = (mpsc::channel(), mpsc::channel::<()>());
            let gate = Mutex::new((at.0, asked.1));
            // The first one has trials left when the second one rests.
            let resting = Gate::default();
            if asked_at != Some(5) {
                resting.open();
            }
            let rests = resting.clone();
            script.met = Some(Box::new(move |worker, trial| {
                if (worker, trial) == (0, 5) {
                    rests.pass();
                }
                if worker == 1 && Some(trial) == asked_at {
                    let gate = lock(&gate);
                    gate.0.send(()).unwrap();
                    gate.1.recv().unwrap();
                }
            }));
            let (report, _) = bench.run_with(script, &[0, 9], |team| {
                let report = admission::staff(team, Admission::Fixed, 2);
                let Some(asked_at) = asked_at else {
                    return report;
                };
                at.1.recv().unwrap();
                team.rest(1..2, true);
                asked.0.send(()).unwrap();
                if asked_at == FIND {
                    bench.until(team, "the find was kept", |team| {
                        assert!(!team.resting(1));
                        team.handles[1].is_finished()
                    });
                    return report;
                }
                bench.until(team, "the rest", |team| team.resting(1));
                let rested = trials(team, 1);
                assert_eq!(rested as usize, asked_at + 1, "the open trial is played");
                let others = trials(team, 0);
                resting.open();
                bench.until(team, "20 trials of the other worker", |team| {
                    trials(team, 0) >= others + 20
                });
                assert!(team.resting(1));
                assert_eq!(trials(team, 1), rested);
                team.rest(1..2, false);
                report
            });
            assert!(report.lost.is_empty() && report.branches.is_empty());
            assert_eq!((report.finds.len(), report.finds[0].wait), (1, 9));
            assert_eq!(finds::list(bench.parent()).unwrap().len(), 1);
            assert_eq!(bench.folders(), 1);
            found.push((report.finds[0].dvs, report.finds[0].frame));
        }
        assert_eq!(found[0], found[1]);
        assert_eq!(found[0], found[2]);
    }

    /// Ctrl-C while a worker rests ends the hunt with a report. The resting
    /// worker plays no further trial, and the other one only its open one.
    #[test]
    fn a_hunt_stops_at_once_while_a_worker_rests() {
        let bench = Bench::new("wild-rest-interrupt");
        let mut script = streams([many(0, 4000), many(1, 4000)]);
        script.budget = Some(4_000_000);
        script.marked = true;
        let asked = Gate::default();
        let pass = asked.clone();
        script.met = Some(Box::new(move |worker, trial| {
            if (worker, trial) == (0, 50) {
                pass.pass();
            }
        }));
        let mut stopped = [0; 2];
        let (report, _) = bench.run_with(script, &[0, 1], |team| {
            let report = admission::staff(team, Admission::Fixed, 2);
            bench.until(team, "a trial of each", |team| {
                team.played(0) && team.played(1)
            });
            team.rest(1..2, true);
            bench.until(team, "the rest", |team| team.resting(1));
            bench.interrupt.store(true, Ordering::SeqCst);
            stopped = [trials(team, 0), trials(team, 1)];
            asked.open();
            bench.until(team, "the end of both", |team| {
                team.ended(0) && team.ended(1)
            });
            report
        });
        assert!(report.seats.iter().all(|seat| seat.stop == INTERRUPTED));
        assert!(report.seats[0].trials <= stopped[0] + 1);
        assert_eq!(report.seats[1].trials, stopped[1]);
        assert!(report.branches.is_empty());
        assert_eq!(bench.folders(), 1);
    }

    /// One of the newest workers holds a find that cannot be written while
    /// the other one rests. Neither waits for the other for good. The clock
    /// counts trials, so this machine is full with two workers however busy
    /// the real one is.
    #[test]
    fn a_find_that_cannot_be_written_leaves_nobody_resting_for_good() {
        let bench = Bench::new("wild-rest-blocked");
        fs::write(bench.parent().join("finds"), b"in the way").unwrap();
        let mut stuck = many(2, 10);
        stuck.push(BEST);
        let mut script = streams([many(0, 4000), many(1, 4000), stuck, many(3, 4000)]);
        script.marked = true;
        let clock = Arc::new(AtomicU64::new(0));
        let (progress, passes) = (bench.progress.clone(), clock.clone());
        // The workers do not run far ahead of an admission that is slow to
        // look, for as long as it looks at all.
        let (played, allowed) = (AtomicU64::new(0), Arc::new(AtomicU64::new(40)));
        let more = allowed.clone();
        script.met = Some(Box::new(move |_, _| {
            let took = match progress.workers.load(Ordering::Relaxed) {
                0 | 1 => 12_500,
                2 => 6_250,
                _ => 50_000,
            };
            passes.fetch_add(took, Ordering::Relaxed);
            let trial = played.fetch_add(1, Ordering::SeqCst);
            let since = Instant::now();
            while trial > allowed.load(Ordering::SeqCst)
                && since.elapsed() < Duration::from_millis(200)
            {
                thread::sleep(Duration::from_millis(1));
            }
        }));
        let (report, _) = bench.run_with(script, &[0, 1, 2, 3], |team| {
            let looks = more.clone();
            team.clock = Box::new(move || {
                looks.fetch_add(20, Ordering::SeqCst);
                Duration::from_micros(clock.load(Ordering::Relaxed))
            });
            let report = admission::staff_within(team, Admission::Measured, 4, 15);
            more.store(u64::MAX / 2, Ordering::SeqCst);
            report
        });
        assert!(report.admission.steps.len() > 3, "nobody rested");
        assert_eq!((report.lost.len(), report.lost[0].wait), (1, 2));
        assert_eq!(report.seats[3].stop, "frame budget");
        assert_eq!(report.branches.len(), 1);
    }

    #[test]
    fn the_same_start_is_a_repeat_whatever_its_clocks_say() {
        let mut memory = vec![0u8; 0x2000 + 0x7f];
        let mut trials = Trials::default();
        assert_eq!(trials.start(0, &memory), None);
        // Game time, the hardware clock, and the frame counter.
        for clock in [0x14c3, 0x14c8, 0x200d, 0x2018, 0x201b] {
            memory[clock] = 9;
        }
        assert_eq!(trials.start(1, &memory), Some(0));
        // The random bytes are not clocks.
        for random in [0x2061, 0x2062] {
            let mut other = memory.clone();
            other[random] = 1;
            assert_eq!(trials.start(1, &other), None);
        }
        // Two starts that were not read are not the same start.
        assert_eq!(trials.start(2, &[]), None);
        assert_eq!(trials.start(3, &[]), None);
    }

    #[test]
    fn a_stream_shifted_by_five_is_a_repeat_at_its_third_trial() {
        let first = ordinary(1, 20);
        let mut trials = Trials::default();
        for &met in &first {
            assert_eq!(trials.met(0, Some(16), Some(dvs(met)), false), None);
        }
        let copied: Vec<_> = first[5..]
            .iter()
            .map(|&met| trials.met(1, Some(16), Some(dvs(met)), false))
            .take_while(Option::is_none)
            .collect();
        assert_eq!(copied.len(), 2);
        assert_eq!((trials.distinct(), trials.repeated()), (20, 3));
    }

    #[test]
    fn two_equal_encounters_or_an_unread_one_between_are_not_a_repeat() {
        let mut trials = Trials::default();
        let mut meet = |worker, met: Option<u8>| {
            trials.met(
                worker,
                met.map(|_| 16),
                met.map(|met| dvs([met, met])),
                false,
            )
        };
        for met in [1, 2, 3, 4] {
            assert_eq!(meet(0, Some(met)), None);
        }
        for met in [Some(1), Some(2), None, Some(3), Some(4), Some(1)] {
            assert_eq!(meet(1, met), None);
        }
        assert_eq!((trials.distinct(), trials.repeated()), (10, 0));
    }

    #[test]
    fn two_workers_with_the_same_wait_are_caught_at_the_first_trial() {
        let bench = Bench::new("wild-same-wait");
        let same = ordinary(1, 8);
        let (report, _) = bench.run(streams([same.clone(), same]), &[4, 4]);
        let mut trials: Vec<_> = report.seats.iter().map(|seat| seat.trials).collect();
        trials.sort_unstable();
        // One played them all and the other none of them.
        assert_eq!(trials, [0, 8]);
        assert_eq!((report.distinct, report.repeated), (8, 0));
        let stopped = report.seats.iter().find(|seat| seat.trials == 0).unwrap();
        assert_eq!(stopped.stop, REPEAT);
        assert_eq!(stopped.repeats_worker, Some(1 - stopped.worker));
    }

    #[test]
    fn a_repeat_the_memory_does_not_show_is_caught_by_the_third_trial() {
        let bench = Bench::new("wild-same-stream");
        let same = ordinary(1, 8);
        let mut script = streams([same.clone(), same]);
        script.marked = true;
        let (report, _) = bench.run(script, &[0, 1]);
        let stopped: Vec<_> = report
            .seats
            .iter()
            .filter(|seat| seat.stop == REPEAT)
            .collect();
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].trials, 3);
        assert_eq!((report.distinct, report.repeated), (8, 3));
    }

    #[test]
    fn a_worker_that_runs_into_another_ones_trials_stops() {
        let bench = Bench::new("wild-shifted");
        let first = ordinary(1, 20);
        let mut script = streams([first.clone(), first[5..].to_vec()]);
        script.marked = true;
        let (report, _) = bench.run(script, &[0, 1]);
        let stopped = report.seats.iter().filter(|seat| seat.stop == REPEAT);
        assert_eq!(stopped.count(), 1);
        // Every encounter is counted once, whoever met it first.
        assert_eq!((report.distinct, report.repeated), (20, 3));
    }

    /// Rule 3: finds of the same moment are all kept, and ranked.
    #[test]
    fn finds_at_the_same_moment_are_all_kept_best_first() {
        let bench = Bench::new("wild-two");
        let mut script = streams([vec![[1, 1], SHINY], vec![[2, 2], BEST], vec![[3, 3], BEST]]);
        // Otherwise the third is a repeat of the second.
        script.marked = true;
        let together = std::sync::Barrier::new(3);
        script.checkpoint = Some(Box::new(move |_, _| {
            together.wait();
        }));
        let (report, plan) = bench.run(script, &[0, 1, 2]);
        let found: Vec<_> = report
            .finds
            .iter()
            .map(|find| (find.worker, find.kind, find.target_met()))
            .collect();
        assert_eq!(
            found,
            [
                (1, Kind::Match, true),
                (2, Kind::Match, true),
                (0, Kind::OtherShiny, false)
            ]
        );
        assert!(report.lost.is_empty() && report.branches.is_empty());
        // Read back from the player's session, and no folder is left.
        let listed = finds::list(bench.parent()).unwrap();
        assert_eq!(listed.len(), 3);
        assert_eq!(bench.folders(), 1);
        for (entry, find) in listed.iter().zip(&report.finds) {
            assert_eq!((&entry.find, entry.state), (find, State::Undecided));
            assert_eq!(entry.trouble, None);
            assert_eq!((&find.hunt, find.base_revision), (&plan.id, 0));
            assert_eq!((find.level, find.wait), (Some(5), find.worker));
            let way = session::evidence::load_route(bench.parent(), &find.checkpoint).unwrap();
            assert_eq!(way.start, bench.session.as_ref().unwrap().save);
            assert!(way.inputs.frames() >= find.frame);
        }
    }

    /// Rule 2: while a find is not in the player's session, nobody is told to
    /// stop. The write is tried again, and once it holds they stop.
    #[test]
    fn others_play_on_until_a_find_is_kept() {
        let bench = Bench::new("wild-blocked");
        let blocked = bench.parent().join("finds");
        fs::write(&blocked, b"in the way").unwrap();
        let mut script = streams([vec![BEST], ordinary(1, 200)]);
        let told = Gate::default();
        let stopped = told.clone();
        let list = bench.parent().to_owned();
        script.met = Some(Box::new(move |worker, trial| {
            if (worker, trial) == (1, 20) {
                fs::remove_file(&blocked).unwrap();
            }
            if (worker, trial) == (1, 22) {
                stopped.pass();
                // It was on disk before anybody was told.
                assert_eq!(fs::read_dir(list.join("finds")).unwrap().count(), 1);
            }
        }));
        let (report, _) = bench.run_with(script, &[0, 1], |team| {
            let report = admission::staff(team, Admission::Fixed, 2);
            bench.until(team, "the others were told", |team| {
                team.shared.stop.load(Ordering::SeqCst)
            });
            told.open();
            report
        });
        assert_eq!(report.finds.len(), 1);
        assert_eq!(report.seats[0].stop, "match");
        assert_eq!(report.seats[1].stop, FOUND_ELSEWHERE);
        // It played on, and only the open encounter to its end once told.
        assert!((21..=23).contains(&report.seats[1].trials));
        assert_eq!(bench.folders(), 1);
    }

    /// Rule 4 and a disk that stays full: the branch stays, the report names
    /// it, and the next look brings the find home.
    #[test]
    fn a_find_that_cannot_be_copied_stays_in_its_branch() {
        let bench = Bench::new("wild-stays");
        let blocked = bench.parent().join("finds");
        fs::write(&blocked, b"in the way").unwrap();
        let (report, plan) = bench.run(streams([vec![[1, 1], BEST]]), &[0]);
        assert!(report.finds.is_empty());
        assert_eq!(report.lost.len(), 1);
        assert_eq!(report.lost[0].dvs, Some(dvs(BEST)));
        assert_eq!(report.branches.len(), 1);
        assert!(report.branches[0].0.ends_with(&plan.seats[0].branch));
        // Nobody else removes it either.
        assert!(session::remove_branch(&report.branches[0].0).is_err());

        let recovered = hunts::recover(bench.session.as_ref().unwrap()).unwrap();
        assert_eq!(recovered.branches.len(), 1);
        fs::remove_file(blocked).unwrap();
        let recovered = hunts::recover(bench.session.as_ref().unwrap()).unwrap();
        assert!(recovered.branches.is_empty());
        // It was lost, and is not any more.
        assert!(recovered.hunts.is_empty());
        assert_eq!(recovered.finds[0].find().dvs, dvs(BEST));
        assert_eq!(
            (finds::list(bench.parent()).unwrap().len(), bench.folders()),
            (1, 1)
        );
    }

    /// A worker that dies between its checkpoint and the word of it. Played
    /// again, that is one find and not two.
    #[test]
    fn a_checkpoint_of_a_worker_that_died_is_not_made_twice() {
        let mut script = streams([vec![[1, 1], [2, 2], BEST]]);
        script.dies = vec![AtomicBool::new(true)];
        script.written = true;
        let bench = Bench::new("wild-twice");
        let (report, _) = bench.run(script, &[0]);
        assert_eq!(report.finds.len(), 1);
        assert!(report.lost.is_empty() && report.branches.is_empty());
        assert_eq!(finds::list(bench.parent()).unwrap().len(), 1);
        assert_eq!(bench.folders(), 1);
    }

    /// A worker that dies after its find was read: a new one plays the same
    /// inputs to the same place.
    #[test]
    fn a_find_whose_worker_died_is_played_again() {
        let bench = Bench::new("wild-died");
        let mut script = streams([vec![[1, 1], [2, 2], BEST]]);
        script.dies = vec![AtomicBool::new(true)];
        let (report, _) = bench.run(script, &[7]);
        assert!(report.lost.is_empty() && report.branches.is_empty());
        assert_eq!(report.finds.len(), 1);
        assert_eq!((report.finds[0].dvs, report.finds[0].wait), (dvs(BEST), 7));
    }

    /// The new worker must stand where the first one stood. When it does not,
    /// what it stands at is not kept as the find.
    #[test]
    fn a_replay_that_ends_somewhere_else_is_not_kept() {
        let bench = Bench::new("wild-differs");
        let mut script = streams([vec![[1, 1], BEST]]);
        script.dies = vec![AtomicBool::new(true)];
        script.differs = true;
        let (report, plan) = bench.run(script, &[7]);
        assert!(report.finds.is_empty());
        assert_eq!(report.lost.len(), 1);
        assert!(report.lost[0].error.contains("did not lead to the find"));
        assert!(finds::list(bench.parent()).unwrap().is_empty());
        // Named until something else is played, with the way to meet it again.
        for _ in 0..2 {
            let recovered = hunts::recover(bench.session.as_ref().unwrap()).unwrap();
            assert_eq!(recovered.hunts.len(), 1);
            assert!(!recovered.open());
        }
        hunts::finished(bench.parent(), &plan, &[7], &[]).unwrap();
        let recovered = hunts::recover(bench.session.as_ref().unwrap()).unwrap();
        assert_eq!(recovered.hunts, [plan]);
    }

    /// Somebody hears of a find at the first write that fails, not at the end.
    #[test]
    fn a_find_that_cannot_be_written_is_told_at_once() {
        let bench = Bench::new("wild-told");
        let blocked = bench.parent().join("finds");
        fs::write(&blocked, b"in the way").unwrap();
        let mut script = streams([vec![[1, 1], BEST], ordinary(1, 100)]);
        script.marked = true;
        let (report, _) = bench.run(script, &[3, 4]);
        let troubles = lock(&bench.troubles);
        assert_eq!(troubles.len(), 1, "told once");
        assert_eq!((troubles[0].worker, troubles[0].wait), (0, 3));
        assert_eq!(troubles[0].dvs, Some(dvs(BEST)));
        assert_eq!(report.lost.len(), 1);
        fs::remove_file(blocked).unwrap();
        // One that is written at the first try is no trouble.
        drop(troubles);
        let bench = Bench::new("wild-untold");
        bench.run(streams([vec![BEST]]), &[0]);
        assert!(lock(&bench.troubles).is_empty());
    }

    /// The thread that holds a find panics: while it writes it, or while it
    /// says that it could not. The find is lost and is reported as that, and
    /// the other worker plays on to the end.
    #[test]
    fn a_seat_that_panics_with_a_find_is_a_find_that_is_lost() {
        for telling in [false, true] {
            let bench = Bench::new("wild-panic");
            let mut script = streams([vec![[1, 1], BEST], ordinary(1, 100)]);
            script.marked = true;
            let blocked = bench.parent().join("finds");
            if telling {
                fs::write(&blocked, b"in the way").unwrap();
                bench.speechless.store(true, Ordering::SeqCst);
            } else {
                script.checkpoint = Some(Box::new(|worker, _| {
                    assert!(worker != 0, "a panic of the test's own");
                }));
            }
            let (report, plan) = bench.run(script, &[3, 4]);
            assert_eq!(report.lost.len(), 1, "{telling}");
            let lost = &report.lost[0];
            assert_eq!((lost.worker, lost.wait), (0, 3));
            assert_eq!(lost.dvs, Some(dvs(BEST)));
            assert!(report.seats[0].failure.is_some());
            // The disk's error, not that of the thread that told of it.
            assert_eq!(lost.error.contains("panicked"), !telling, "{}", lost.error);
            assert_eq!(report.seats[1].trials, 100);
            let recovered = hunts::recover(bench.session.as_ref().unwrap()).unwrap();
            assert_eq!(recovered.hunts, std::slice::from_ref(&plan), "{telling}");
            if !telling {
                assert_eq!(recovered.lost[&plan.id], [3].into());
            }
        }
        // One that had read nothing to stop for lost nothing.
        let bench = Bench::new("wild-panic-ordinary");
        let mut script = streams([ordinary(1, 5)]);
        script.met = Some(Box::new(|_, trial| {
            assert!(trial != 3, "a panic of the test's own");
        }));
        let (report, _) = bench.run(script, &[0]);
        assert!(report.lost.is_empty() && report.seats[0].failure.is_some());
    }

    /// The first worker's find cannot be written while the others are not
    /// started yet. They are waited for.
    #[test]
    fn a_blocked_find_does_not_end_a_hunt_that_is_still_staffed() {
        let bench = Bench::new("wild-staffing");
        let tries = Arc::new(AtomicU32::new(0));
        let tried = tries.clone();
        let mut script = streams([vec![BEST], ordinary(1, 50), ordinary(2, 50)]);
        script.marked = true;
        script.refuses = true;
        script.checkpoint = Some(Box::new(move |_, _| {
            tried.fetch_add(1, Ordering::SeqCst);
        }));
        let (report, _) = bench.run_with(script, &[0, 1, 2], |team| {
            team.start(1);
            // Long after the find has failed as often as it may at the end.
            bench.until(team, "the find was tried", |_| {
                tries.load(Ordering::SeqCst) > LAST_TRIES
            });
            assert!(!team.handles[0].is_finished());
            team.start(2);
            admission::staff(team, Admission::Fixed, 0)
        });
        assert_eq!(report.seats.len(), 3);
        assert_eq!((report.seats[1].trials, report.seats[2].trials), (50, 50));
        assert_eq!(report.lost.len(), 1);
    }

    /// Admission must not take a worker for one that did not start because it
    /// was done before its first trial was over.
    #[test]
    fn a_worker_that_is_done_at_once_did_not_fail_to_start() {
        let failed = |script: Script| {
            let bench = Bench::new("wild-at-once");
            let mut failed = None;
            bench.run_with(script, &[0], |team| {
                team.start(1);
                bench.until(team, "the only worker ended", |team| {
                    team.handles[0].is_finished()
                });
                assert_eq!(team.slots[0].finished.load(Ordering::Relaxed), 0);
                failed = Some(team.failed_to_start(0));
                admission::staff(team, Admission::Fixed, 0)
            });
            failed.unwrap()
        };
        let mut short = streams([ordinary(1, 5)]);
        short.budget = Some(1);
        assert!(!failed(short));
        let mut broken = streams([ordinary(1, 5)]);
        broken.met = Some(Box::new(|_, _| panic!("a panic of the test's own")));
        assert!(failed(broken));
    }

    /// A rest can be long, and the hunt can be killed in it.
    #[test]
    fn a_worker_writes_its_ledger_before_it_rests() {
        let mut bench = Bench::new("wild-rest-ledger");
        let word = |text: &str| text.to_owned();
        let key = crate::ledger::Key {
            schema_version: crate::ledger::SCHEMA_VERSION,
            schedule_version: crate::ledger::SCHEDULE_VERSION,
            rom_sha256: word("rom"),
            engine: word("engine"),
            bridge_abi: 1,
            bridge_sha256: word("bridge"),
            start_sha256: word("start"),
            state_sha256: None,
            method: word("grass/ROUTE_29"),
        };
        bench.ledger = Some(key.clone());
        let mut script = streams([many(0, 300)]);
        let asked = Gate::default();
        let pass = asked.clone();
        script.met = Some(Box::new(move |_, trial| {
            if trial == 100 {
                pass.pass();
            }
        }));
        let (report, _) = bench.run_with(script, &[0], |team| {
            team.start(1);
            bench.until(team, "a few trials", |team| team.finished() > 3);
            team.rest(0..1, true);
            asked.open();
            bench.until(team, "the rest", |team| team.resting(0));
            let written = Ledger::<Dvs>::open(bench.parent(), &key).unwrap();
            assert_eq!(written.trials().len(), team.finished() as usize);
            assert!(team.finished() < 300);
            team.rest(0..1, false);
            admission::staff(team, Admission::Fixed, 0)
        });
        assert_eq!(report.seats[0].trials, 300);
    }

    /// One worker too many is told to go. It does, and the other plays on.
    #[test]
    fn a_retired_worker_plays_no_more() {
        let bench = Bench::new("wild-retired");
        let mut script = streams([many(0, 400), many(1, 4000)]);
        script.marked = true;
        let retired = Gate::default();
        let pass = retired.clone();
        script.met = Some(Box::new(move |worker, trial| {
            if (worker, trial) == (1, 100) {
                pass.pass();
            }
        }));
        let (report, _) = bench.run_with(script, &[0, 1], |team| {
            team.start(2);
            bench.until(team, "both played", |team| team.played(0) && team.played(1));
            team.retire(1..2);
            retired.open();
            admission::staff(team, Admission::Fixed, 0)
        });
        assert_eq!(report.seats[1].stop, RETIRED);
        assert!(report.seats[1].trials <= 101);
        assert_eq!(
            (report.seats[0].trials, &*report.seats[0].stop),
            (400, PLAYED)
        );
        assert_eq!(report.through(), [0]);
    }

    /// The wait before the first step can be hours. A hunt that is stopped
    /// does not sit it out.
    #[test]
    fn a_long_wait_ends_when_the_hunt_does() {
        let frames = Arc::new(AtomicU64::new(0));
        struct Still(Arc<AtomicU64>);
        impl Driver for Still {
            fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
                let played = segments.iter().map(|segment| u64::from(segment.frames));
                self.0.fetch_add(played.sum(), Ordering::Relaxed);
                Ok(overworld())
            }
            fn frames(&self) -> u64 {
                self.0.load(Ordering::Relaxed)
            }
        }
        load(&mut Still(frames.clone()), 0, || false).unwrap();
        let loaded = frames.swap(0, Ordering::Relaxed);
        let stopped = || frames.load(Ordering::Relaxed) >= loaded + 1000;
        load(&mut Still(frames.clone()), hunts::MAX_WAIT, stopped).unwrap();
        let played = frames.swap(0, Ordering::Relaxed);
        assert!(played <= loaded + 1000 + routine::IDLE_FRAMES, "{played}");
        load(&mut Still(frames.clone()), 5000, || false).unwrap();
        assert_eq!(frames.load(Ordering::Relaxed), loaded + 5000);
    }

    /// Trials an earlier hunt played are repeats, and a run that turns out to
    /// be another worker's takes back only what was counted.
    #[test]
    fn trials_of_an_earlier_hunt_are_not_distinct() {
        let mut trials = Trials::default();
        let mut meet = |worker, met: u8, known| {
            trials.met(worker, Some(16), Some(dvs([met, met])), known);
            (trials.distinct(), trials.repeated())
        };
        assert_eq!(meet(0, 1, true), (0, 1));
        assert_eq!(meet(0, 2, false), (1, 1));
        assert_eq!(meet(0, 3, false), (2, 1));
        assert_eq!(meet(1, 1, true), (2, 2));
        assert_eq!(meet(1, 2, false), (3, 2));
        assert_eq!(meet(1, 3, false), (2, 4));
    }

    /// Ctrl-C stops every worker, and not one that has just met something.
    #[test]
    fn an_interrupt_waits_for_the_encounter_that_is_open() {
        let bench = Bench::new("wild-interrupt");
        let interrupt = Gate(bench.interrupt.clone());
        let mut script = streams([vec![[1, 1], BEST], ordinary(2, 200)]);
        script.met = Some(Box::new(move |worker, trial| match (worker, trial) {
            // It comes while this encounter is open.
            (0, 1) => interrupt.open(),
            // The other worker has not played everything by then.
            (1, 50) => interrupt.pass(),
            _ => {}
        }));
        let (report, _) = bench.run(script, &[0, 1]);
        assert_eq!(report.finds.len(), 1);
        assert_eq!(report.seats[1].stop, INTERRUPTED);
        assert!(report.seats[1].trials <= 51);
        assert_eq!(finds::list(bench.parent()).unwrap().len(), 1);
    }

    /// A find the player set aside does not stop the same hunt again.
    #[test]
    fn a_decided_find_is_passed_when_it_is_met_again() {
        let mut bench = Bench::new("wild-decided");
        let stream = vec![[1, 1], BEST, [2, 2], SHINY];
        let (report, _) = bench.run(streams([stream.clone()]), &[0]);
        let first = &report.finds[0];
        finds::set_aside(bench.parent(), &first.checkpoint).unwrap();
        bench.decided = vec![first.clone()];
        let (report, _) = bench.run(streams([stream]), &[0]);
        assert_eq!(report.finds[0].dvs, dvs(SHINY));
        assert_eq!(report.seats[0].trials, 4);
    }
}
