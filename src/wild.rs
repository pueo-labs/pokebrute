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
    protocol::{MAX_RUN_FRAMES, Segment},
    routine,
    search::{
        self, Admission, AdmissionReport, MemorySample, SearchDriver, Slot,
        admission::{self, Crew},
    },
    session::{
        self, Session,
        evidence::Way,
        finds::{self, Find, Kept, Kind, Plan, Planned},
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
const LAST_TRIES: u32 = 5;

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
    /// The latest encounters of each worker, unbroken by an unread one.
    latest: BTreeMap<usize, Vec<Met>>,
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

    /// A worker finished a trial. The worker whose stream it repeats, once
    /// three encounters in a row are the same.
    pub fn met(&mut self, worker: usize, species: Option<u8>, dvs: Option<Dvs>) -> Option<usize> {
        self.distinct += 1;
        let latest = self.latest.entry(worker).or_default();
        let (Some(species), Some(dvs)) = (species, dvs) else {
            latest.clear();
            return None;
        };
        latest.push((species, dvs));
        if latest.len() > RUN {
            latest.remove(0);
        }
        let run: [Met; RUN] = latest.as_slice().try_into().ok()?;
        let before = self.runs.get(&run).copied();
        self.runs.entry(run).or_insert(worker);
        if before.is_some() {
            // The first two were counted before they could be recognized.
            self.distinct -= RUN as u32;
            self.repeated += RUN as u32;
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
    /// The frame and the level of the latest encounter.
    met: (u64, u8),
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
            met: (0, 0),
            walk: None,
        }
    }
}

impl Watch for Follow<'_> {
    fn logged(&mut self, at: u64, trial: &Trial) {
        let read = crate::ledger::Trial::from(trial);
        if let Some(ledger) = &mut self.ledger {
            ledger.trial(at, read);
        }
        if let Some(walk) = &mut self.walk {
            let before = lock(&walk.shared.trials).met(walk.worker, read.species_index, read.dvs);
            walk.repeats = walk.repeats.or(before);
            walk.slot.finished.fetch_add(1, Ordering::Relaxed);
            walk.shared
                .progress
                .finished
                .fetch_add(1, Ordering::Relaxed);
        }
    }

    fn standing(&mut self, fresh: bool, memory: &[u8]) -> Option<&'static str> {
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
        self.decided
            .iter()
            .any(|find| find.is_at(self.base, at, reading.species_index, reading.dvs))
    }
}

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
}

struct Shared<'a> {
    trials: Mutex<Trials>,
    stop: AtomicBool,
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
    pub admission: AdmissionReport,
    pub elapsed: Duration,
}

/// What came of one worker, before its branch is settled.
struct Outcome {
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
    since: Instant,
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
        self.since.elapsed()
    }

    fn wait(&mut self) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Play a planned hunt. Every worker's branch is settled before this returns:
/// what it found is in the player's session, or its folder is in the report.
pub fn run<S: Stage>(stage: &S, hunt: &Hunt, progress: &Progress) -> Result<Report> {
    let plan: &Plan = hunt.plan;
    let workers = plan.seats.len();
    if workers == 0 {
        return Err("At least one worker is required".into());
    }
    let started = Instant::now();
    let shared = Shared {
        trials: Mutex::default(),
        stop: AtomicBool::new(false),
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
            shared.playing.fetch_add(1, Ordering::AcqRel);
            shared.progress.workers.fetch_add(1, Ordering::Relaxed);
            scope.spawn(move || Ok(play_seat(stage, hunt, shared, worker, slot)))
        };
        let mut team = Team {
            spawn: &spawn,
            handles: Vec::new(),
            woken: Vec::new(),
            slots: &slots,
            shared: &shared,
            memory: hunt.memory,
            since: started,
        };
        let admission = admission::staff(&mut team, hunt.admission, workers);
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
        admission,
        elapsed: started.elapsed(),
    };
    let mut kept = std::mem::take(&mut *lock(&shared.finds));
    let root = hunt.session.directory.parent();
    for (worker, outcome) in outcomes.into_iter().enumerate() {
        match outcome {
            Ok(outcome) => {
                report.seats.push(outcome.seat);
                report.lost.extend(outcome.lost);
            }
            Err(error) => report
                .seats
                .push(empty_seat(plan, worker, error.to_string())),
        }
        // Everything the branch holds, also what its worker did not live to
        // say, comes home before the branch goes.
        let branch = root
            .ok_or("The session has no containing directory")?
            .join(&plan.seats[worker].branch);
        if !branch.exists() {
            continue;
        }
        if let Some(lost) = report.lost.iter().find(|lost| lost.worker == worker) {
            report.branches.push((branch, lost.error.clone()));
            continue;
        }
        match finds::settle(&hunt.session.directory, &branch, Some((plan, worker))) {
            Ok(found) => kept.extend(found),
            Err(error) => report.branches.push((branch, error.to_string())),
        }
    }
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
) -> Outcome {
    let plan: &Plan = hunt.plan;
    let wait = plan.seats[worker].wait;
    let mut follow = Follow {
        ledger: (hunt.ledger)(wait),
        decided: hunt.decided,
        base: &plan.base_save_sha256,
        met: (0, 0),
        walk: Some(Walk {
            worker,
            slot,
            shared,
            repeats: None,
        }),
    };
    let mut held = None;
    let mut kept = None;
    let mut trouble: Option<String> = None;
    let mut tries = 0;
    let branch = session::branch_revision(hunt.session, &plan.seats[worker].branch);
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
                shared.playing.fetch_sub(1, Ordering::AcqRel);
                shared.progress.workers.fetch_sub(1, Ordering::Relaxed);
                slot.unneeded.store(true, Ordering::Release);
                // Nothing is pressed here until it is kept.
                while kept.is_none() && driver.alive() {
                    match keep(&mut driver, hunt, shared, worker, &follow, held, &branch) {
                        Ok(done) => kept = Some(done),
                        Err(error) => {
                            trouble = Some(error.to_string());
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
                Err(error) => trouble = Some(error.to_string()),
            }
        }
        Ok(played)
    });
    if held.is_none() {
        shared.playing.fetch_sub(1, Ordering::AcqRel);
        shared.progress.workers.fetch_sub(1, Ordering::Relaxed);
    }
    let lost = match (&held, kept) {
        (Some(_), Some(kept)) => {
            shared.found(kept);
            None
        }
        (Some(held), None) => {
            let reading = held.played.reading.unwrap_or_default();
            Some(Lost {
                worker,
                wait,
                species_index: reading.species_index,
                dvs: reading.dvs,
                frame: follow.met.0,
                error: trouble.unwrap_or_else(|| "it was not written".into()),
            })
        }
        (None, _) => None,
    };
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
    Outcome { seat, lost }
}

/// Wait before the next try, or say that there is none: the player asked to
/// stop, or no other worker plays any more, and it failed often enough.
fn gives_up(hunt: &Hunt, shared: &Shared, tries: u32) -> bool {
    if tries == 0 {
        return false;
    }
    let ending = (hunt.interrupted)() || shared.playing.load(Ordering::Acquire) == 0;
    if ending && tries >= LAST_TRIES {
        return true;
    }
    thread::sleep(hunt.patience.saturating_mul(tries.min(10)));
    false
}

/// From power-on: load the save, wait, and hunt.
fn walk(
    driver: &mut impl SearchDriver,
    hunt: &Hunt,
    wait: u32,
    follow: &mut Follow,
) -> Result<Played> {
    routine::continue_saved_game(driver, LOAD_FRAMES)?;
    let mut left = wait;
    while left > 0 {
        let step = left.min(MAX_RUN_FRAMES);
        driver.run(&[Segment {
            keys: 0,
            frames: u16::try_from(step)?,
        }])?;
        left -= step;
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
    let id = match &held.checkpoint {
        Some(id) => id.clone(),
        None => {
            let id = driver.checkpoint(&label(&held.played)?)?;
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
    let way = held
        .taken
        .as_ref()
        .and_then(|taken| taken.log.whole(None))
        .map(|inputs| Way {
            start: hunt.session.save.clone(),
            inputs,
        });
    let _turn = lock(&shared.writing);
    finds::record(branch, &find, way.as_ref())?;
    finds::import(&hunt.session.directory, branch, &id, Some((plan, worker)))
}
