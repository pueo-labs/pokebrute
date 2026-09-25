//! Starter search for Yellow and Crystal. Candidates come from ordinary
//! gameplay: each attempt restores the same pre-starter checkpoint, waits a
//! distinct number of frames, then advances the dialogue until the starter
//! (Yellow's Pikachu from Oak, or a Crystal starter from Elm) joins the party.
//! DVs are read exactly from memory (memory-assisted policy); nothing writes
//! game memory.

use crate::{
    Result,
    client::Client,
    game::Dvs,
    observation::{Observation, Scene},
    protocol::Segment,
    routine::{self, A, B, DOWN, Driver, START, UP, WorkerDriver},
    session,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Instant,
};

pub const REPORT_SCHEMA: u32 = 1;
pub const BASE_LABEL: &str = "before starter";
const PIKACHU: u8 = 0x54;
/// Frames of dialogue allowed for one attempt after its delay.
const ATTEMPT_BUDGET: u64 = 6000;
/// Longest idle wait in one attempt request. Ladder remainders stay below
/// `LADDER_STEP`; the request holds the wait plus the first chunk.
pub const MAX_DELAY: u32 = 6000;

/// Minimum Attack, Defense, Speed, and Special DVs (0-15 each), and
/// optionally Gen 2 shininess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub attack: u8,
    pub defense: u8,
    pub speed: u8,
    pub special: u8,
    #[serde(default)]
    pub shiny: bool,
}

impl Target {
    pub fn parse(text: &str) -> Result<Self> {
        if text == "shiny" {
            return Ok(Self {
                attack: 0,
                defense: 0,
                speed: 0,
                special: 0,
                shiny: true,
            });
        }
        let values: Vec<u8> = text
            .split(',')
            .map(|value| value.trim().parse::<u8>())
            .collect::<std::result::Result<_, _>>()?;
        match values[..] {
            [attack, defense, speed, special] if values.iter().all(|&v| v <= 15) => Ok(Self {
                attack,
                defense,
                speed,
                special,
                shiny: false,
            }),
            _ => Err("Target must be shiny or four DVs from 0 to 15: ATK,DEF,SPD,SPC".into()),
        }
    }

    pub fn met(&self, dvs: &Dvs) -> bool {
        dvs.attack >= self.attack
            && dvs.defense >= self.defense
            && dvs.speed >= self.speed
            && dvs.special >= self.special
            && (!self.shiny || crate::game::gen2_shiny(dvs))
    }

    /// Candidate ranking: shininess first when the target asks for it, then
    /// the DV total.
    fn rank(target: Option<Self>, dvs: &Dvs) -> (bool, (u32, u8)) {
        let shiny = target.is_some_and(|target| target.shiny) && crate::game::gen2_shiny(dvs);
        (shiny, score(dvs))
    }
}

/// Sum of the four stored DVs, with derived HP as a tie-breaker.
pub fn score(dvs: &Dvs) -> (u32, u8) {
    (
        u32::from(dvs.attack)
            + u32::from(dvs.defense)
            + u32::from(dvs.speed)
            + u32::from(dvs.special),
        dvs.hp,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub index: u32,
    /// Idle frames after the base checkpoint before the first press,
    /// counting the ladder rung the attempt restored.
    pub delay: u32,
    /// None when the attempt ended without a stable, valid starter record.
    pub dvs: Option<Dvs>,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub attempt: u32,
    pub delay: u32,
    pub dvs: Dvs,
    /// Checkpoint just after the starter joined, preserved before the next
    /// attempt.
    pub checkpoint: String,
    /// Branch session holding the checkpoint; None for the searched session.
    pub session: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub schema_version: u32,
    pub game_id: String,
    pub policy: String,
    pub base_checkpoint: String,
    pub target: Option<Target>,
    pub target_met: bool,
    pub stop_reason: String,
    /// Isolated workers used; attempts are split by delay across them.
    pub workers: u32,
    pub attempts: Vec<Attempt>,
    /// Attempts with exact DVs.
    pub completed: u32,
    /// Distinct DV outcomes among completed attempts. Every attempt used a
    /// distinct input schedule; equal DVs do not show a repeated RNG sequence.
    pub distinct_outcomes: u32,
    pub duplicate_outcomes: u32,
    pub best: Option<Candidate>,
    pub frames: u64,
    pub elapsed_ms: u128,
}

/// Oak's lab facing the Eevee Poke Ball, the last point of free control
/// before the starter scene, reached by map-view navigation.
pub fn route_to_starter(driver: &mut impl Driver) -> Result<Observation> {
    routine::start_new_game(driver, 30_000)?;
    for (map, x, y) in [
        (routine::REDS_HOUSE_2F, 7, 1),
        // One step past the door tile leaves the house.
        (routine::REDS_HOUSE_1F, 3, 8),
        // Oak stops the player at the north exit and walks them to the lab.
        (routine::PALLET_TOWN, 10, 0),
    ] {
        routine::navigate_to(driver, map, x, y, 6000)?;
    }
    routine::advance_until(driver, 20_000, |o| {
        o.scene == Scene::Overworld
            && routine::position(o).is_some_and(|p| p.0 == routine::OAKS_LAB)
    })?;
    routine::navigate_to(driver, routine::OAKS_LAB, 7, 4, 3000)?;
    let observation = driver.run(&[
        Segment {
            keys: UP,
            frames: 3,
        },
        Segment {
            keys: 0,
            frames: 20,
        },
    ])?;
    if routine::position(&observation) != Some((routine::OAKS_LAB, 7, 4))
        || observation.scene != Scene::Overworld
        || observation
            .party
            .as_ref()
            .is_none_or(|party| !party.is_empty())
    {
        return Err("Route did not end facing the Poke Ball with an empty party".into());
    }
    Ok(observation)
}

/// The first Pokemon in an otherwise empty party at level 5: Yellow's
/// Pikachu or a Crystal starter from Elm.
fn received_starter(observation: &Observation) -> Option<Dvs> {
    match observation.party.as_deref() {
        Some([member]) if member.level == 5 && is_starter(observation, member.species_index) => {
            Some(member.dvs)
        }
        _ => None,
    }
}

fn is_starter(observation: &Observation, species: u8) -> bool {
    if observation.game_id == crate::game::Game::Crystal.id() {
        CRYSTAL_STARTERS
            .iter()
            .any(|starter| starter.species() == species)
    } else {
        species == PIKACHU
    }
}

/// Crystal starter Poke Balls on Elm's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CrystalStarter {
    Chikorita,
    Cyndaquil,
    Totodile,
}

pub const CRYSTAL_STARTERS: [CrystalStarter; 3] = [
    CrystalStarter::Chikorita,
    CrystalStarter::Cyndaquil,
    CrystalStarter::Totodile,
];

impl CrystalStarter {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "chikorita" => Ok(Self::Chikorita),
            "cyndaquil" => Ok(Self::Cyndaquil),
            "totodile" => Ok(Self::Totodile),
            _ => Err("Starter must be chikorita, cyndaquil, or totodile".into()),
        }
    }

    pub fn species(self) -> u8 {
        match self {
            Self::Chikorita => 152,
            Self::Cyndaquil => 155,
            Self::Totodile => 158,
        }
    }

    /// Ball position on the table in Elm's lab (pret maps/ElmsLab.asm).
    fn ball_x(self) -> u8 {
        match self {
            Self::Cyndaquil => 6,
            Self::Totodile => 7,
            Self::Chikorita => 8,
        }
    }
}

const NEW_BARK_TOWN: u8 = 4;
const ELMS_LAB: u8 = 5;

/// From a Crystal save in New Bark Town before the starter: enter Elm's lab,
/// let the introduction play, step below the chosen ball, and stop at the
/// "take this Pokemon?" YES/NO prompt, before the starter's DVs exist.
pub fn route_to_crystal_starter(
    driver: &mut impl Driver,
    starter: CrystalStarter,
) -> Result<Observation> {
    routine::continue_saved_game(driver, 8000)?;
    routine::navigate_to(driver, NEW_BARK_TOWN, 6, 3, 20_000)?;
    routine::advance_until(driver, 40_000, |o| {
        o.scene == Scene::Overworld && routine::position(o).is_some_and(|p| p.0 == ELMS_LAB)
    })?;
    routine::navigate_to(driver, ELMS_LAB, starter.ball_x(), 4, 6000)?;
    driver.run(&[
        Segment {
            keys: UP,
            frames: 3,
        },
        Segment {
            keys: 0,
            frames: 12,
        },
    ])?;
    let prompt = routine::advance_until(driver, 6000, |o| {
        o.menu
            .as_ref()
            .is_some_and(|menu| menu.cursor_line.contains("YES"))
    })?;
    if prompt.party.as_ref().is_none_or(|party| !party.is_empty()) {
        return Err("Route did not end at the starter prompt with an empty party".into());
    }
    Ok(prompt)
}

/// Wait `delay` frames, then advance dialogue in 16-press chunks until the
/// starter is in the party. The delay shares the first request so even a
/// one-frame delay is observed across two consecutive frames.
fn obtain(driver: &mut impl Driver, delay: u32) -> Result<Dvs> {
    if delay > MAX_DELAY {
        return Err(format!("Attempt delay exceeds {MAX_DELAY} frames").into());
    }
    let limit = driver.frames() + u64::from(delay) + ATTEMPT_BUDGET;
    // A makes the one decision (interacting with the ball, or YES to Elm);
    // everything after advances text with B, which also answers NO to the
    // nickname prompt instead of opening the naming keyboard.
    let press = |keys| {
        [
            Segment { keys, frames: 4 },
            Segment {
                keys: 0,
                frames: 12,
            },
        ]
    };
    let chunk: Vec<Segment> = (0..16).flat_map(|_| press(B)).collect();
    let first: Vec<Segment> = press(A)
        .into_iter()
        .chain((0..15).flat_map(|_| press(B)))
        .collect();
    let mut next = Vec::with_capacity(chunk.len() + 1);
    if delay > 0 {
        next.push(Segment {
            keys: 0,
            frames: u16::try_from(delay)?,
        });
    }
    next.extend_from_slice(&first);
    loop {
        let observation = driver.run(&next)?;
        if let Some(dvs) = received_starter(&observation) {
            return Ok(dvs);
        }
        if observation
            .party
            .as_ref()
            .is_some_and(|party| party.len() > 1)
        {
            return Err("Unexpected party contents".into());
        }
        if driver.frames() >= limit {
            return Err("The starter was not obtained within the attempt budget".into());
        }
        next.clone_from(&chunk);
    }
}

/// One attempt: restore `base`, wait `delay` frames, and obtain the starter.
pub fn search_one(driver: &mut WorkerDriver, base: &str, delay: u32) -> Result<Dvs> {
    driver.restore(base)?;
    obtain(driver, delay)
}

/// Idle frames between ladder checkpoints. An attempt with delay `d`
/// restores rung `d / LADDER_STEP` and waits the remainder, so no attempt
/// waits more than one step no matter how large its delay.
pub const LADDER_STEP: u32 = 1000;
pub const MAX_ATTEMPTS: u32 = 200_000;

/// Checkpoints at the base plus multiples of `LADDER_STEP` idle frames,
/// created on demand in the worker's own session.
struct Ladder {
    rungs: Vec<String>,
}

impl Ladder {
    fn rung(&mut self, driver: &mut WorkerDriver, index: usize) -> Result<String> {
        while self.rungs.len() <= index {
            let previous = self.rungs.last().expect("the base rung exists").clone();
            driver.restore(&previous)?;
            driver.run(&[Segment {
                keys: 0,
                frames: u16::try_from(LADDER_STEP)?,
            }])?;
            let label = format!("starter ladder {}", self.rungs.len());
            self.rungs.push(driver.checkpoint(&label)?);
        }
        Ok(self.rungs[index].clone())
    }

    fn attempt(&mut self, driver: &mut WorkerDriver, delay: u32) -> Result<Dvs> {
        let rung = self.rung(driver, (delay / LADDER_STEP) as usize)?;
        search_one(driver, &rung, delay % LADDER_STEP)
    }
}

/// Attempts and the best candidate from one worker.
struct Tally {
    game: crate::game::Game,
    attempts: Vec<Attempt>,
    best: Option<Candidate>,
    frames: u64,
}

/// Run the given delays from `base`, preserving each new best in the worker
/// session before the next attempt. Stops early once `stop` is set.
fn run_attempts(
    driver: &mut WorkerDriver,
    base: &str,
    delays: impl Iterator<Item = u32>,
    target: Option<Target>,
    stop: &AtomicBool,
    session: Option<&str>,
) -> Result<Tally> {
    let start_frames = driver.frames();
    let mut tally = Tally {
        game: driver.game,
        attempts: Vec::new(),
        best: None,
        frames: 0,
    };
    let mut ladder = Ladder {
        rungs: vec![base.to_owned()],
    };
    for delay in delays {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let mut attempt = Attempt {
            index: delay,
            delay,
            dvs: None,
            failure: None,
        };
        match ladder.attempt(driver, delay) {
            Ok(dvs) => {
                attempt.dvs = Some(dvs);
                let better = tally.best.as_ref().is_none_or(|best| {
                    Target::rank(target, &dvs) > Target::rank(target, &best.dvs)
                });
                if better {
                    let checkpoint = driver.checkpoint(&format!("starter candidate {delay}"))?;
                    tally.best = Some(Candidate {
                        attempt: delay,
                        delay,
                        dvs,
                        checkpoint,
                        session: session.map(str::to_owned),
                    });
                }
                if target.is_some_and(|target| target.met(&dvs)) {
                    stop.store(true, Ordering::Release);
                }
            }
            Err(error) => attempt.failure = Some(error.to_string()),
        }
        tally.attempts.push(attempt);
    }
    tally.frames = driver.frames() - start_frames;
    Ok(tally)
}

fn report(
    base: &str,
    target: Option<Target>,
    workers: u32,
    mut tallies: Vec<Tally>,
    started: Instant,
) -> Result<Report> {
    let mut attempts: Vec<Attempt> = tallies
        .iter_mut()
        .flat_map(|tally| tally.attempts.drain(..))
        .collect();
    attempts.sort_by_key(|attempt| attempt.index);
    let mut outcomes: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    for dvs in attempts.iter().filter_map(|attempt| attempt.dvs) {
        *outcomes
            .entry([dvs.attack, dvs.defense, dvs.speed, dvs.special])
            .or_default() += 1;
    }
    let completed = outcomes.values().sum::<u32>();
    // Highest score wins; ties go to the earliest attempt.
    let best = tallies
        .iter()
        .filter_map(|tally| tally.best.clone())
        .max_by(|a, b| {
            Target::rank(target, &a.dvs)
                .cmp(&Target::rank(target, &b.dvs))
                .then(b.attempt.cmp(&a.attempt))
        });
    let target_met = target.is_some_and(|target| {
        attempts
            .iter()
            .filter_map(|attempt| attempt.dvs)
            .any(|dvs| target.met(&dvs))
    });
    let distinct_outcomes = u32::try_from(outcomes.len())?;
    let game = tallies
        .first()
        .ok_or("A search needs at least one worker")?
        .game;
    if tallies.iter().any(|tally| tally.game != game) {
        return Err("Search workers reported different games".into());
    }
    Ok(Report {
        schema_version: REPORT_SCHEMA,
        game_id: game.id().into(),
        policy: "memory_assisted".into(),
        base_checkpoint: base.into(),
        target,
        target_met,
        stop_reason: if target_met {
            "target met".into()
        } else {
            "attempt budget exhausted".into()
        },
        workers,
        attempts,
        completed,
        distinct_outcomes,
        duplicate_outcomes: completed - distinct_outcomes,
        best,
        frames: tallies.iter().map(|tally| tally.frames).sum(),
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn check_attempts(attempts: u32) -> Result<()> {
    // Delays run from 0 to attempts - 1; a bound on both keeps ladders short.
    if attempts > MAX_ATTEMPTS {
        return Err(format!("At most {MAX_ATTEMPTS} attempts are supported").into());
    }
    Ok(())
}

/// Run up to `attempts` attempts from `base` in one worker, preserving each
/// new best. Attempt `n` waits `n` frames.
pub fn search(
    driver: &mut WorkerDriver,
    base: &str,
    attempts: u32,
    target: Option<Target>,
) -> Result<Report> {
    check_attempts(attempts)?;
    search_delays(driver, base, &(0..attempts).collect::<Vec<_>>(), target)
}

/// Run attempts at exactly these delays in one worker. Delays of at least
/// `LADDER_STEP` start from ladder checkpoints created on demand.
pub fn search_delays(
    driver: &mut WorkerDriver,
    base: &str,
    delays: &[u32],
    target: Option<Target>,
) -> Result<Report> {
    if delays.iter().any(|&delay| delay >= MAX_ATTEMPTS) {
        return Err(format!("Delays must be below {MAX_ATTEMPTS} frames").into());
    }
    let started = Instant::now();
    let stop = AtomicBool::new(false);
    let tally = run_attempts(driver, base, delays.iter().copied(), target, &stop, None)?;
    report(base, target, 1, vec![tally], started)
}

/// Run attempts across `workers` isolated headless workers. Each worker owns a
/// session branched from the `base` checkpoint of `parent` and takes every
/// `workers`-th delay. Candidates stay in their branch sessions; separate
/// branches are separate collections.
pub fn search_parallel(
    executable: &Path,
    backend: &Path,
    parent: &Path,
    base: &str,
    workers: usize,
    attempts: u32,
    target: Option<Target>,
) -> Result<Report> {
    check_attempts(attempts)?;
    if workers == 0 {
        return Err("At least one worker is required".into());
    }
    let started = Instant::now();
    let root = parent
        .parent()
        .ok_or("Parent session has no containing directory")?;
    let branches = (0..workers)
        .map(|_| session::branch(parent, base, root))
        .collect::<Result<Vec<_>>>()?;
    let stop = AtomicBool::new(false);
    let tallies = thread::scope(|scope| {
        let handles: Vec<_> = branches
            .iter()
            .enumerate()
            .map(|(index, (directory, checkpoint))| {
                let stop = &stop;
                scope.spawn(move || -> Result<Tally> {
                    let mut client = Client::spawn_headless(executable, directory, backend)?;
                    let mut driver = WorkerDriver::start(&mut client)?;
                    let first = u32::try_from(index)?;
                    let delays = (first..attempts).step_by(workers);
                    let session = directory.to_string_lossy().into_owned();
                    let tally = run_attempts(
                        &mut driver,
                        checkpoint,
                        delays,
                        target,
                        stop,
                        Some(&session),
                    );
                    if tally.is_err() {
                        // One failed worker ends the search instead of skewing it.
                        stop.store(true, Ordering::Release);
                    }
                    client.stop()?;
                    tally
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().map_err(|_| "Search worker thread panicked")?)
            .collect::<Result<Vec<_>>>()
    })?;
    report(base, target, u32::try_from(workers)?, tallies, started)
}

fn cursor_line(observation: &Observation) -> Option<&str> {
    observation
        .menu
        .as_ref()
        .map(|menu| menu.cursor_line.as_str())
}

/// Save through the start menu, as a player would.
pub fn save_in_game(driver: &mut impl Driver) -> Result<Observation> {
    let mut observation = routine::settle(driver, 2000)?;
    // Finish any remaining dialogue so the player has free control.
    let mut guard = 0;
    while observation.scene != Scene::Overworld {
        // B advances text and answers NO to nickname and other prompts; A
        // could open the naming keyboard or accept an unwanted offer.
        observation = driver.run(&[
            Segment { keys: B, frames: 4 },
            Segment {
                keys: 0,
                frames: 12,
            },
        ])?;
        guard += 1;
        if guard > 400 {
            return Err("Dialogue did not end before saving".into());
        }
    }
    observation = driver.run(&[
        Segment {
            keys: START,
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 30,
        },
    ])?;
    for _ in 0..8 {
        if cursor_line(&observation).is_some_and(|line| line.contains("SAVE")) {
            break;
        }
        observation = driver.run(&[
            Segment {
                keys: DOWN,
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 12,
            },
        ])?;
    }
    if !cursor_line(&observation).is_some_and(|line| line.contains("SAVE")) {
        return Err("Start menu SAVE entry was not found".into());
    }
    // Select SAVE, wait for the YES/NO prompt, and confirm YES (the default).
    observation = driver.run(&[
        Segment { keys: A, frames: 4 },
        Segment {
            keys: 0,
            frames: 16,
        },
    ])?;
    let mut waited = 0;
    while !cursor_line(&observation).is_some_and(|line| line.contains("YES")) {
        observation = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
        waited += 16;
        if waited > 1200 {
            return Err("The save prompt did not appear".into());
        }
    }
    observation = driver.run(&[
        Segment { keys: A, frames: 4 },
        Segment {
            keys: 0,
            frames: 30,
        },
    ])?;
    waited = 0;
    while !observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains("saved")))
    {
        // Crystal asks again before overwriting an existing save: advance
        // its text (the ▼ marker) and confirm YES.
        let waiting = cursor_line(&observation).is_some_and(|line| line.contains("YES"))
            || observation
                .screen_text
                .as_ref()
                .is_some_and(|lines| lines.iter().any(|line| line.ends_with('▼')));
        let keys = if waiting { A } else { 0 };
        observation = driver.run(&[
            Segment { keys, frames: 4 },
            Segment {
                keys: 0,
                frames: 26,
            },
        ])?;
        waited += 30;
        if waited > 2400 {
            return Err("The game did not confirm saving".into());
        }
    }
    // Dismiss the confirmation and let SRAM writes settle.
    driver.run(&[
        Segment { keys: A, frames: 4 },
        Segment {
            keys: 0,
            frames: 120,
        },
    ])?;
    routine::settle(driver, 2000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shiny_targets_rank_shininess_above_dv_totals() {
        let shiny = Dvs::from_packed([0xaa, 0xaa]);
        let strong = Dvs::from_packed([0xff, 0xfe]);
        let target = Target::parse("shiny").unwrap();
        assert!(target.shiny && target.met(&shiny) && !target.met(&strong));
        assert!(Target::rank(Some(target), &shiny) > Target::rank(Some(target), &strong));
        // Without a shiny target, higher DV totals still win.
        assert!(Target::rank(None, &strong) > Target::rank(None, &shiny));
        let minimums = Target::parse("15,15,15,14").unwrap();
        assert!(!minimums.shiny && minimums.met(&strong) && !minimums.met(&shiny));
        assert!(Target::parse("16,0,0,0").is_err());
        assert_eq!(CrystalStarter::parse("totodile").unwrap().species(), 158);
        assert!(CrystalStarter::parse("pikachu").is_err());
    }
}
