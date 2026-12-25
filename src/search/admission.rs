//! How many workers a search runs, from what they add while it is running.
//!
//! The machine is shared, so its speed moves: a rate measured a few seconds
//! ago is not a fair baseline for one measured now. Workers that seem to add
//! too little rest, and the search is measured without and with them, one
//! after the other. If they still add too little they rest again, a little
//! longer each time, so a burst of other work costs a search those seconds
//! and not its workers.

use super::{Admission, AdmissionReport, AdmissionStep, MemorySample};
use std::{ops::Range, thread, time::Duration};

/// The workers of a search, as admission sees and steers them. They are
/// numbered in the order they were started.
pub(crate) trait Crew {
    fn start(&mut self, workers: usize);
    /// Ask workers to rest after their current attempts, or to go on.
    fn rest(&mut self, workers: Range<usize>, rest: bool);
    /// A worker that wakes waits through the delays the others took meanwhile.
    fn catches_up(&self) -> bool;
    /// Ask workers to end after their current attempts.
    fn retire(&mut self, workers: Range<usize>);
    fn resting(&self, worker: usize) -> bool;
    /// It finished an attempt since it was started or last woken.
    fn played(&self, worker: usize) -> bool;
    fn ended(&self, worker: usize) -> bool;
    /// It ended before its first attempt, and not for want of delays.
    fn failed_to_start(&self, worker: usize) -> bool;
    /// The search has ended, or has no delay left to hand out.
    fn over(&self) -> bool;
    /// Attempts finished by all workers.
    fn finished(&self) -> u32;
    fn memory(&self, worker: usize) -> Option<MemorySample>;
    fn now(&self) -> Duration;
    /// Let a moment pass.
    fn wait(&mut self);
}

/// What became of admission, for the report.
#[derive(Debug, Default)]
struct Admitted {
    /// Workers kept running.
    pub admitted: usize,
    pub reason: String,
    pub steps: Vec<AdmissionStep>,
    pub memory: Option<MemorySample>,
}

impl Admitted {
    pub fn fixed(workers: usize) -> Self {
        Self {
            admitted: workers,
            reason: "fixed count".into(),
            ..Self::default()
        }
    }

    /// The memory left beside `worker`, if it is too little for another.
    fn memory_limit(&mut self, crew: &impl Crew, worker: usize) -> Option<String> {
        let sample = crew.memory(worker)?;
        self.memory = Some(sample);
        memory_limit(sample)
    }
}

/// A new count is measured over at least this long and 20 attempts for each
/// worker, and at most `MAX_WINDOW`.
const MIN_WINDOW: Duration = Duration::from_secs(1);
/// The same for a count compared with another.
const PAIR_WINDOW: Duration = Duration::from_secs(2);
const MAX_WINDOW: Duration = Duration::from_secs(30);

/// How long workers rest after a comparison they lost: twice as long each
/// time, and at first this long. When the workers that ran all along were no
/// faster or slower than before, the machine is steady and the comparison is
/// likely to come out the same. They wake sooner when the rate of the others
/// changes, but never before the first of these, doubled each time, is over.
const MIN_REST: Duration = Duration::from_secs(2);
const MAX_REST: Duration = Duration::from_secs(120);

/// How often memory is read while workers rest.
const MEMORY_EVERY: Duration = Duration::from_secs(1);

const SEARCH_ENDED: &str = "the search ended while admitting";

/// Start the workers of a hunt, all at once or as many as pay, and say what
/// became of that.
pub(crate) fn staff(crew: &mut impl Crew, mode: Admission, requested: usize) -> AdmissionReport {
    let cpu_limit = thread::available_parallelism()
        .map_or(1, |cpus| cpus.get())
        .saturating_sub(1)
        .max(1);
    staff_within(crew, mode, requested, cpu_limit)
}

pub(crate) fn staff_within(
    crew: &mut impl Crew,
    mode: Admission,
    requested: usize,
    cpu_limit: usize,
) -> AdmissionReport {
    let done = match mode {
        Admission::Fixed => {
            crew.start(requested);
            Admitted::fixed(requested)
        }
        Admission::Measured => admit(crew, requested, cpu_limit),
    };
    let count = |workers| u32::try_from(workers).unwrap_or(u32::MAX);
    AdmissionReport {
        mode,
        requested: count(requested),
        admitted: count(done.admitted),
        reason: done.reason,
        cpu_limit: count(cpu_limit),
        steps: done.steps,
        memory_available: done.memory.map(|sample| sample.available),
        worker_resident: done.memory.map(|sample| sample.worker_resident),
    }
}

/// Start one worker, then as many more as pay. Returns when the count is
/// settled or the search is over; no worker is left resting.
fn admit(crew: &mut impl Crew, requested: usize, cpu_limit: usize) -> Admitted {
    let mut done = Admitted::default();
    crew.start(1);
    // The workers started last, which rest or are kept together.
    let mut newest = 0..1;
    let mut before: Option<AdmissionStep> = None;
    done.reason = loop {
        done.admitted = newest.end;
        // The first attempt includes a worker's startup and plan learning.
        let ready = until(crew, |crew| {
            newest
                .clone()
                .all(|worker| crew.played(worker) || crew.ended(worker))
                || newest.clone().any(|worker| crew.failed_to_start(worker))
        });
        let failed = newest
            .clone()
            .filter(|&worker| crew.failed_to_start(worker))
            .count();
        if failed > 0 {
            done.admitted -= failed;
            break "a worker failed during startup while admitting".into();
        }
        let measured = ready.then(|| measure(crew, newest.end, MIN_WINDOW));
        let Some(mut now) = measured.flatten() else {
            break SEARCH_ENDED.into();
        };
        done.steps.push(now.clone());
        if let Some(before) = &before
            && short(before, &now).is_some()
        {
            // Waking workers that catch up costs the others little while most
            // of the CPUs are free. Beyond that it costs more the longer they
            // rested, so only the end of other work is worth it.
            let costly = crew.catches_up() && newest.end * 2 > cpu_limit;
            match compare(crew, &newest, before.attempts_per_second, costly, &mut done) {
                Ok(with) => now = with,
                Err(reason) => break reason,
            }
        }
        if newest.end >= requested {
            break "requested count reached".into();
        }
        if newest.end >= cpu_limit {
            break format!(
                "CPU budget reached: {cpu_limit} workers, with one logical CPU kept for the foreground"
            );
        }
        if let Some(reason) = done.memory_limit(crew, newest.end - 1) {
            break reason;
        }
        let more = group(newest.end, requested, cpu_limit, done.memory);
        newest = newest.end..newest.end + more;
        before = Some(now);
        crew.start(more);
    };
    crew.rest(0..newest.end, false);
    done
}

/// Measure without and with the newest workers until they add enough, and
/// return the rate with them. `known` is the last rate without them. When
/// waking them is `costly`, they rest until the others become much faster. Err
/// says why admission ends instead.
fn compare(
    crew: &mut impl Crew,
    newest: &Range<usize>,
    mut known: f64,
    costly: bool,
    done: &mut Admitted,
) -> std::result::Result<AdmissionStep, String> {
    let (mut floor, mut rest) = (Duration::ZERO, Some(Duration::ZERO));
    let mut verdict = None;
    loop {
        let ended = verdict.clone().unwrap_or_else(|| SEARCH_ENDED.to_owned());
        crew.rest(newest.clone(), true);
        let parked = |crew: &_| {
            newest
                .clone()
                .all(|worker| Crew::resting(crew, worker) || Crew::ended(crew, worker))
        };
        if !until(crew, parked) {
            return Err(ended);
        }
        let from = crew.now();
        let mut looked = None;
        let mut watch = Watch::new(crew, newest.start, known, costly);
        loop {
            let now = crew.now();
            // A resting worker still takes memory. When the host runs short
            // it is given back.
            if looked.is_none_or(|looked| now - looked >= MEMORY_EVERY) {
                looked = Some(now);
                if let Some(reason) = done.memory_limit(crew, newest.end - 1) {
                    crew.retire(newest.clone());
                    done.admitted = newest.start;
                    return Err(reason);
                }
            }
            let changed = watch.changed(crew);
            if rest.is_some_and(|rest| now - from >= rest) || (changed && now - from >= floor) {
                break;
            }
            if crew.over() {
                return Err(ended);
            }
            if (0..newest.start).all(|worker| crew.ended(worker)) {
                done.admitted = newest.end;
                return Err("the workers before the newest ones ended".into());
            }
            crew.wait();
        }
        let Some(without) = measure(crew, newest.start, PAIR_WINDOW) else {
            return Err(ended);
        };
        crew.rest(newest.clone(), false);
        // They first catch up with the delays the others took meanwhile.
        let caught_up = |crew: &_| {
            newest
                .clone()
                .all(|worker| Crew::played(crew, worker) || Crew::ended(crew, worker))
        };
        if !until(crew, caught_up) {
            return Err(ended);
        }
        let Some(with) = measure(crew, newest.end, PAIR_WINDOW) else {
            return Err(ended);
        };
        let short = short(&without, &with);
        let steady = !differs(without.attempts_per_second, known);
        known = without.attempts_per_second;
        done.steps.extend([without, with.clone()]);
        if short.is_none() {
            done.admitted = newest.end;
            return Ok(with);
        }
        done.admitted = newest.start;
        verdict = short;
        floor = (floor * 2).clamp(MIN_REST, MAX_REST);
        rest = match (costly, steady) {
            (true, _) => None,
            (false, true) => Some((floor * 5).min(MAX_REST)),
            (false, false) => Some(floor),
        };
    }
}

/// More than a quarter faster or slower.
fn differs(rate: f64, known: f64) -> bool {
    (rate - known).abs() > known / 4.0
}

/// Watches the rate of the workers that run while others rest.
struct Watch {
    workers: usize,
    known: f64,
    /// Only a rate that is half as fast again counts, not every change.
    costly: bool,
    from: Duration,
    count: u32,
    /// Windows in a row that differed. One can be noise.
    different: u32,
}

impl Watch {
    fn new(crew: &impl Crew, workers: usize, known: f64, costly: bool) -> Self {
        Self {
            workers,
            known,
            costly,
            from: crew.now(),
            count: crew.finished(),
            different: 0,
        }
    }

    /// The rate has changed from the known one, for two windows by now.
    fn changed(&mut self, crew: &impl Crew) -> bool {
        let (elapsed, done) = (crew.now() - self.from, crew.finished() - self.count);
        if elapsed >= MAX_WINDOW || (elapsed >= PAIR_WINDOW && done as usize >= 20 * self.workers) {
            let rate = f64::from(done) / elapsed.as_secs_f64();
            let counts = if self.costly {
                rate >= self.known * 1.5
            } else {
                differs(rate, self.known)
            };
            self.different = if counts { self.different + 1 } else { 0 };
            (self.from, self.count) = (crew.now(), crew.finished());
        }
        self.different >= 2
    }
}

/// Wait for `condition`. False when the search was over first.
fn until<C: Crew>(crew: &mut C, condition: impl Fn(&C) -> bool) -> bool {
    loop {
        if condition(crew) {
            return true;
        }
        if crew.over() {
            return false;
        }
        crew.wait();
    }
}

/// Attempts per second with `workers` running. None when the search was over
/// first.
fn measure(crew: &mut impl Crew, workers: usize, least: Duration) -> Option<AdmissionStep> {
    let (from, count) = (crew.now(), crew.finished());
    until(crew, |crew| {
        let elapsed = crew.now() - from;
        let done = (crew.finished() - count) as usize;
        (elapsed >= least && done >= 20 * workers) || elapsed >= MAX_WINDOW
    })
    .then(|| AdmissionStep {
        workers: u32::try_from(workers).unwrap_or(u32::MAX),
        attempts_per_second: f64::from(crew.finished() - count) / (crew.now() - from).as_secs_f64(),
    })
}

/// How much of an average worker's throughput each new worker must add. Each
/// worker waits through the delays the others take, so the later ones of a
/// group always add less than the first, and a group is asked for less.
fn worthwhile(added: u32) -> f64 {
    if added == 1 { 0.5 } else { 0.2 }
}

/// Why the workers `with` has more of than `without` are not worth running.
/// None when they add enough: a single one at least half of the average
/// worker's throughput before it joined, and several a fifth each.
fn short(without: &AdmissionStep, with: &AdmissionStep) -> Option<String> {
    let added = with.workers - without.workers;
    let share = without.attempts_per_second / f64::from(without.workers);
    let gained = with.attempts_per_second - without.attempts_per_second;
    (gained < share * f64::from(added) * worthwhile(added)).then(|| {
        format!(
            "throughput stopped rising: {:.1} attempts per second with {} workers, {:.1} with {}, measured one after the other",
            without.attempts_per_second, without.workers, with.attempts_per_second, with.workers
        )
    })
}

/// Workers to start next: as many as are running, so that a search on a free
/// host reaches full speed in a few windows. It is never more than the
/// request, the CPU budget, or what the memory reading has room for beside
/// the foreground's reserve, and always at least one.
fn group(
    running: usize,
    requested: usize,
    cpu_limit: usize,
    memory: Option<MemorySample>,
) -> usize {
    let room = memory
        .filter(|sample| sample.worker_resident > 0)
        .map_or(usize::MAX, |sample| {
            usize::try_from(sample.available / sample.worker_resident)
                .unwrap_or(usize::MAX)
                .saturating_sub(1)
        });
    running
        .min(requested.min(cpu_limit).saturating_sub(running))
        .min(room)
        .max(1)
}

/// Hold when available memory cannot cover another worker and still leave a
/// reserve of that worker's measured resident size for the foreground.
fn memory_limit(sample: MemorySample) -> Option<String> {
    let needed = sample.worker_resident.saturating_mul(2);
    if sample.worker_resident == 0 || sample.available >= needed {
        None
    } else {
        Some(format!(
            "memory budget: {} bytes available, newest worker resident {}, with one worker of that size kept for the foreground",
            sample.available, sample.worker_resident
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Workers on a stand-in machine, with a clock of its own. `speed` gives
    /// the attempts per second of so many workers at so many seconds.
    struct Machine<S> {
        speed: S,
        clock: Duration,
        /// Attempts finished, which is a whole number only when it is read.
        finished: f64,
        workers: Vec<Worker>,
        /// Bytes available at so many seconds; a worker takes 100.
        available: fn(f64) -> u64,
        /// When the search ends.
        end: f64,
        /// When the first worker ends.
        first_ends: f64,
        /// The worker that does not start.
        broken: Option<usize>,
        catches_up: bool,
        /// Seconds that workers were resting, one worker at a time.
        rested: f64,
    }

    #[derive(Default, Clone)]
    struct Worker {
        rest: bool,
        retired: bool,
        /// When its next attempt since it was started or woken is finished.
        plays_at: f64,
    }

    impl<S: Fn(f64, usize) -> f64> Machine<S> {
        fn new(speed: S, end: f64) -> Self {
            Self {
                speed,
                clock: Duration::ZERO,
                finished: 0.0,
                workers: Vec::new(),
                available: |_| 1 << 40,
                end,
                first_ends: f64::INFINITY,
                broken: None,
                catches_up: false,
                rested: 0.0,
            }
        }

        fn running(&self) -> usize {
            let runs = |&index: &usize| {
                let worker = &self.workers[index];
                !worker.rest && !worker.retired && !self.ended(index)
            };
            (0..self.workers.len()).filter(runs).count()
        }
    }

    impl<S: Fn(f64, usize) -> f64> Crew for Machine<S> {
        fn start(&mut self, workers: usize) {
            let plays_at = self.clock.as_secs_f64() + 0.5;
            let worker = Worker {
                plays_at,
                ..Worker::default()
            };
            self.workers.resize(self.workers.len() + workers, worker);
        }
        fn rest(&mut self, workers: Range<usize>, rest: bool) {
            for worker in &mut self.workers[workers] {
                worker.rest = rest;
                worker.plays_at = self.clock.as_secs_f64() + 0.1;
            }
        }
        fn catches_up(&self) -> bool {
            self.catches_up
        }
        fn retire(&mut self, workers: Range<usize>) {
            for worker in &mut self.workers[workers] {
                worker.retired = true;
            }
        }
        fn resting(&self, worker: usize) -> bool {
            self.workers[worker].rest
        }
        fn played(&self, worker: usize) -> bool {
            let broken = self.broken == Some(worker);
            let worker = &self.workers[worker];
            !broken && !worker.rest && self.clock.as_secs_f64() >= worker.plays_at
        }
        fn ended(&self, worker: usize) -> bool {
            worker == 0 && self.clock.as_secs_f64() >= self.first_ends
        }
        fn failed_to_start(&self, worker: usize) -> bool {
            self.broken == Some(worker) && self.workers.len() > worker
        }
        fn over(&self) -> bool {
            self.clock.as_secs_f64() >= self.end
        }
        fn finished(&self) -> u32 {
            self.finished as u32
        }
        fn memory(&self, _: usize) -> Option<MemorySample> {
            Some(MemorySample {
                available: (self.available)(self.clock.as_secs_f64()),
                worker_resident: 100,
            })
        }
        fn now(&self) -> Duration {
            self.clock
        }
        fn wait(&mut self) {
            let step = Duration::from_millis(50);
            let rate = (self.speed)(self.clock.as_secs_f64(), self.running());
            self.finished += rate * step.as_secs_f64();
            let resting = self.workers.iter().filter(|worker| worker.rest).count();
            self.rested += resting as f64 * step.as_secs_f64();
            self.clock += step;
        }
    }

    fn counts(done: &Admitted) -> Vec<u32> {
        done.steps.iter().map(|step| step.workers).collect()
    }

    #[test]
    fn a_quiet_machine_is_filled_without_a_rest() {
        let mut machine = Machine::new(|_, workers| 200.0 * workers as f64, 1e9);
        let done = admit(&mut machine, 8, 15);
        assert_eq!((done.admitted, counts(&done)), (8, vec![1, 2, 4, 8]));
        assert_eq!(done.reason, "requested count reached");
        assert_eq!(machine.rested, 0.0);
        assert!(machine.clock.as_secs_f64() < 8.0, "{:?}", machine.clock);
        let mut machine = Machine::new(|_, workers| 200.0 * workers as f64, 1e9);
        let done = admit(&mut machine, 8, 3);
        assert_eq!((done.admitted, machine.workers.len()), (3, 3));
        assert!(done.reason.starts_with("CPU budget"));
    }

    #[test]
    fn a_burst_of_other_work_costs_a_search_seconds_and_not_its_workers() {
        // One worker has the machine to itself for a window. Then nine
        // seconds of other work leave two as fast as one was.
        for (from, length) in [(1.5, 9.0), (1.5, 1.0), (0.0, 9.0), (3.0, 9.0), (1.5, 40.0)] {
            let speed = move |at: f64, workers: usize| {
                let busy = (from..from + length).contains(&at);
                if busy { 140.0 } else { 270.0 * workers as f64 }
            };
            for catches_up in [false, true] {
                let mut machine = Machine::new(speed, 1e9);
                machine.catches_up = catches_up;
                let done = admit(&mut machine, 8, 15);
                assert_eq!(done.admitted, 8, "{length} s from {from}: {}", done.reason);
                let late = machine.clock.as_secs_f64() - from - length;
                assert!(late < length.max(4.0) + 16.0, "{length} s: {late} s later");
                assert_eq!(machine.running(), 8);
            }
        }
    }

    #[test]
    fn workers_that_add_nothing_rest_for_most_of_a_long_search() {
        // Four fill the machine.
        let speed = |_, workers: usize| 260.0 * workers.min(4) as f64;
        let mut machine = Machine::new(speed, 1800.0);
        let done = admit(&mut machine, 16, 15);
        assert_eq!(done.admitted, 4);
        assert!(done.reason.starts_with("throughput stopped rising: 1040.0"));
        assert_eq!(machine.workers.len(), 8, "no more were started");
        assert!(machine.rested > 0.94 * 4.0 * 1800.0, "{}", machine.rested);
        // They look for the end of the search themselves then.
        assert_eq!(machine.running(), 8);
    }

    #[test]
    fn workers_are_tried_again_though_nothing_seemed_to_change() {
        // Room for more appears, and the first worker is as fast as before.
        for catches_up in [false, true] {
            let speed = |at: f64, workers: usize| {
                let most = if at < 60.0 { 1 } else { 16 };
                270.0 * workers.min(most) as f64
            };
            let mut machine = Machine::new(speed, 1e9);
            machine.catches_up = catches_up;
            let done = admit(&mut machine, 8, 15);
            assert_eq!(done.admitted, 8, "{}", done.reason);
            let clock = machine.clock.as_secs_f64();
            assert!((60.0..120.0).contains(&clock), "{clock}");
        }
    }

    #[test]
    fn workers_that_catch_up_wake_on_a_full_machine_only_when_other_work_ends() {
        // The machine is shared: its speed swings by a third every minute.
        let speed = |at: f64, workers: usize| {
            let swing = if at % 60.0 < 30.0 { 1.0 } else { 0.7 };
            swing * 260.0 * workers.min(4) as f64
        };
        let mut machine = Machine::new(speed, 1800.0);
        machine.catches_up = true;
        let done = admit(&mut machine, 8, 15);
        assert_eq!((done.admitted, counts(&done)), (4, vec![1, 2, 4, 8, 4, 8]));

        // Other work leaves room for four, until it ends.
        let speed = |at: f64, workers: usize| {
            let (each, most) = if at < 100.0 { (150.0, 4) } else { (260.0, 16) };
            each * workers.min(most) as f64
        };
        let mut machine = Machine::new(speed, 1800.0);
        machine.catches_up = true;
        let done = admit(&mut machine, 8, 15);
        assert_eq!(done.admitted, 8);
        let clock = machine.clock.as_secs_f64();
        assert!((100.0..115.0).contains(&clock), "{clock}");
    }

    #[test]
    fn resting_workers_give_their_memory_back_when_the_host_runs_short() {
        let speed = |_, workers: usize| 260.0 * workers.min(4) as f64;
        let mut machine = Machine::new(speed, 1800.0);
        machine.available = |at| if at < 60.0 { 1 << 40 } else { 199 };
        let done = admit(&mut machine, 16, 15);
        assert_eq!(done.admitted, 4);
        assert!(done.reason.starts_with("memory budget"), "{}", done.reason);
        assert_eq!(done.memory.unwrap().available, 199);
        assert!((60.0..90.0).contains(&machine.clock.as_secs_f64()));
        assert_eq!(machine.running(), 4);
        assert!(machine.workers[4..].iter().all(|worker| worker.retired));

        // Short from the start, or once two are running, nobody joins.
        for (from, kept) in [(0.0, 1), (2.0, 2)] {
            let mut machine = Machine::new(|_, workers| 200.0 * workers as f64, 1e9);
            machine.available = if from == 0.0 {
                |_| 199
            } else {
                |at| if at < 2.0 { 300 } else { 199 }
            };
            let done = admit(&mut machine, 8, 15);
            assert_eq!((done.admitted, machine.workers.len()), (kept, kept));
            assert!(done.reason.starts_with("memory budget"));
        }
    }

    #[test]
    fn a_search_that_ends_or_loses_workers_leaves_nobody_resting() {
        for end in [0.2, 1.0, 2.0, 4.0, 6.0, 7.0, 9.0, 11.0, 20.0] {
            let mut machine = Machine::new(|_, _| 250.0, end);
            let done = admit(&mut machine, 8, 15);
            assert!(machine.workers.iter().all(|worker| !worker.rest));
            assert!(machine.clock.as_secs_f64() < end + 0.1);
            assert!((1..=2).contains(&done.admitted));
        }
        // The first worker ends while the second rests, which takes over.
        let mut machine = Machine::new(|_, _| 250.0, 1e9);
        machine.first_ends = 100.0;
        let done = admit(&mut machine, 8, 15);
        assert_eq!(done.reason, "the workers before the newest ones ended");
        assert_eq!(machine.running(), 1);
    }

    #[test]
    fn a_worker_that_does_not_start_ends_admission() {
        let mut machine = Machine::new(|_, workers| 200.0 * workers as f64, 1e9);
        machine.broken = Some(3);
        let done = admit(&mut machine, 8, 15);
        assert_eq!(done.admitted, 3);
        assert!(done.reason.starts_with("a worker failed during startup"));
    }

    fn step(workers: u32, attempts_per_second: f64) -> AdmissionStep {
        AdmissionStep {
            workers,
            attempts_per_second,
        }
    }

    #[test]
    fn a_group_must_add_a_fifth_of_a_share_each_and_one_worker_half() {
        let pays = |without: (u32, f64), with: (u32, f64)| {
            short(&step(without.0, without.1), &step(with.0, with.1)).is_none()
        };
        // Measured on Crystal: 1,041 a second with 4, 1,531 with 8.
        assert!(pays((4, 1041.0), (8, 1531.0)));
        assert!(!pays((8, 1531.0), (15, 1542.0)));
        // 5.5 per worker; the second worker adds 6.1, well over 2.75.
        assert!(pays((1, 5.5), (2, 11.6)));
        // 43.3 with 12 is 3.6 per worker; a 13th adds 0.7.
        assert!(!pays((12, 43.3), (13, 44.0)));
        assert!(!pays((3, 16.0), (4, 15.0)));
        assert!(pays((2, 22.0), (3, 34.0)) && !pays((2, 22.0), (3, 25.0)));
    }

    #[test]
    fn a_group_doubles_within_every_budget() {
        let memory = |available, worker_resident| {
            Some(MemorySample {
                available,
                worker_resident,
            })
        };
        let mut running = 1;
        let mut counts = vec![running];
        while running < 12 {
            running += group(running, 12, 15, None);
            counts.push(running);
        }
        assert_eq!(counts, vec![1, 2, 4, 8, 12]);
        assert_eq!(group(8, 16, 15, None), 7);
        // Room for five more, with one kept for the foreground.
        assert_eq!(group(8, 16, 15, memory(600, 100)), 5);
        // `memory_limit` holds before this point; one worker is the floor.
        assert_eq!(group(8, 16, 15, memory(100, 100)), 1);
        assert_eq!(group(4, 16, 15, memory(1 << 40, 0)), 4);
        // Twice the resident size covers the next worker and the reserve.
        let limit =
            |available, worker_resident| memory_limit(memory(available, worker_resident).unwrap());
        assert!(limit(40, 20).is_none() && limit(39, 20).is_some());
        assert!(limit(10, 0).is_none());
    }
}
