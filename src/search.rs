//! Starter search. This file plays the Game Boy games; `leafgreen` plays
//! LeafGreen, and `roll` names what differs. Candidates come from ordinary
//! gameplay: each attempt restores the same pre-starter checkpoint, waits a
//! distinct number of frames, then advances the dialogue until the starter
//! (such as Yellow's Pikachu from Oak, or a Crystal starter from Elm) joins the
//! party. Its values are read exactly from memory (memory-assisted policy); nothing writes
//! game memory.

use crate::{
    Result,
    client::Client,
    game::Dvs,
    ledger::{self, Batch, Journal, Played},
    observation::{Observation, Scene},
    proof::{Inputs, Recorder, Taken},
    protocol::Segment,
    road::{self, Stage, Trip, Went, hopped},
    routine::{self, A, B, DOWN, Driver, START, UP, WorkerDriver},
    session,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub(crate) mod admission;
pub mod leafgreen;
mod roll;
pub use roll::{Attempt, Candidate, Roll};

pub const REPORT_SCHEMA: u32 = 2;
pub const BASE_LABEL: &str = "before starter";

/// Proven #144 Crystal arrival x pre-roll wait split keeping total idle wait
/// within 510 frames (8.54 s at 59.7275 Hz) across 65,536 combinations.
pub const SHORT_WAIT_ARRIVALS: u32 = 256;
pub const SHORT_WAIT_ROLLS: u32 = 256;
pub const SHORT_WAIT_SPACE: u32 = SHORT_WAIT_ARRIVALS * SHORT_WAIT_ROLLS;
pub const SHORT_WAIT_MAX_FRAMES: u32 = (SHORT_WAIT_ARRIVALS - 1) + (SHORT_WAIT_ROLLS - 1);
pub const SHORT_WAIT_MAX_SECONDS: f64 = SHORT_WAIT_MAX_FRAMES as f64 / 59.7275;

/// One Crystal bedroom-arrival x pre-roll-wait coordinate from #144.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortWaitPoint {
    pub arrival_frames: u32,
    pub roll_wait_frames: u32,
}

impl ShortWaitPoint {
    pub fn total_wait_frames(self) -> u32 {
        self.arrival_frames + self.roll_wait_frames
    }
}

/// Map a linear delay index `0..65_536` into the #144 arrival x wait grid.
pub fn short_wait_point(delay: u32) -> Option<ShortWaitPoint> {
    if delay >= SHORT_WAIT_SPACE {
        return None;
    }
    Some(ShortWaitPoint {
        arrival_frames: delay / SHORT_WAIT_ROLLS,
        roll_wait_frames: delay % SHORT_WAIT_ROLLS,
    })
}

/// Summary emitted by a Crystal #144 two-stage short-wait starter search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShortWaitReport {
    pub starter: String,
    pub arrivals_played: u32,
    pub attempts: u32,
    pub distinct_outcomes: usize,
    pub max_wait_frames: u32,
    pub max_wait_seconds: f64,
    pub found: Option<(ShortWaitPoint, Dvs)>,
    pub best: Option<(ShortWaitPoint, Dvs)>,
}

/// One `(arrival, pre-roll wait)` coordinate paired with its rolled DVs.
pub type ShortWaitOutcome = (ShortWaitPoint, Dvs);

/// Result of searching pre-roll waits for one Crystal bedroom arrival.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortWaitArrivalResult {
    pub attempts: Vec<ShortWaitOutcome>,
    pub matched: Option<ShortWaitOutcome>,
}

/// Search Crystal starters on one worker using the #144 bedroom-arrival x
/// pre-roll-wait split starting from `bedroom_cp` (`PLAYERS_HOUSE_2F`).
pub fn search_short_wait_crystal_on_arrival(
    driver: &mut impl SearchDriver,
    bedroom_cp: &str,
    starter: CrystalStarter,
    arrival: u32,
    first_wait: u32,
    max_attempts: u32,
    target: Option<Target>,
) -> Result<ShortWaitArrivalResult> {
    driver.restore(bedroom_cp)?;
    if arrival > 0 {
        driver.idle(u64::from(arrival))?;
    }
    route_to_crystal_starter(driver, starter)?;
    approach_roll(driver)?;
    driver.mark()?;

    let mut seen = None;
    let mut attempts = Vec::new();
    let mut matched = None;
    for wait in first_wait..SHORT_WAIT_ROLLS {
        if attempts.len() as u32 >= max_attempts {
            break;
        }
        driver.rewind()?;
        if wait > 0 {
            driver.idle(u64::from(wait))?;
        }
        let dvs = receive(driver, &mut seen)?;
        let point = ShortWaitPoint {
            arrival_frames: arrival,
            roll_wait_frames: wait,
        };
        if target.is_some_and(|want| want.met(&dvs)) {
            matched = Some((point, dvs));
            attempts.push((point, dvs));
            break;
        }
        attempts.push((point, dvs));
    }
    Ok(ShortWaitArrivalResult { attempts, matched })
}
const PIKACHU: u8 = 0x54;
/// Frames of dialogue allowed for one attempt after its delay.
const ATTEMPT_BUDGET: u64 = 6000;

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
    /// What "perfect" means for a game's starter. Crystal: the best shiny
    /// there is, 15/10/10/10, because a shiny's Defense, Speed, and Special
    /// are always 10. Yellow has no shinies: 15 in all four DVs.
    pub fn perfect(game: crate::game::Game) -> Self {
        match game {
            crate::game::Game::Crystal => Self {
                attack: 15,
                defense: 10,
                speed: 10,
                special: 10,
                shiny: true,
            },
            _ => Self {
                attack: 15,
                defense: 15,
                speed: 15,
                special: 15,
                shiny: false,
            },
        }
    }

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
        // `shiny:ATK,DEF,SPD,SPC` asks for a Gen 2 shiny with at least these
        // DVs, such as shiny:15,10,10,10 for the strongest shiny there is.
        let (shiny, text) = match text.strip_prefix("shiny:") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let values: Vec<u8> = text
            .split(',')
            .map(|value| value.trim().parse::<u8>())
            .collect::<std::result::Result<_, _>>()?;
        let target = match values[..] {
            [attack, defense, speed, special] if values.iter().all(|&v| v <= 15) => Self {
                attack,
                defense,
                speed,
                special,
                shiny,
            },
            _ => {
                return Err(
                    "Target must be shiny, four DVs from 0 to 15 (ATK,DEF,SPD,SPC), or shiny:ATK,DEF,SPD,SPC"
                        .into(),
                );
            }
        };
        // A Gen 2 shiny has Defense, Speed, and Special of exactly 10, so a
        // shiny target above that could never be met.
        if shiny && (target.defense > 10 || target.speed > 10 || target.special > 10) {
            return Err("No Gen 2 shiny has Defense, Speed, or Special above 10; the strongest is shiny:15,10,10,10".into());
        }
        Ok(target)
    }

    pub fn met(&self, dvs: &Dvs) -> bool {
        dvs.attack >= self.attack
            && dvs.defense >= self.defense
            && dvs.speed >= self.speed
            && dvs.special >= self.special
            && (!self.shiny || crate::game::gen2_shiny(dvs))
    }

    /// Candidate ranking: whether the target is met first, then shininess when the
    /// target asks for it, then the DV total and HP score.
    pub fn rank(target: Option<Self>, dvs: &Dvs) -> (bool, bool, (u32, u8)) {
        let met = target.is_some_and(|target| target.met(dvs));
        let shiny = target.is_some_and(|target| target.shiny) && crate::game::gen2_shiny(dvs);
        (met, shiny, score(dvs))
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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(bound = "")]
pub struct Report<V: Roll = Dvs> {
    pub schema_version: u32,
    pub game_id: String,
    pub policy: String,
    pub base_checkpoint: String,
    pub target: Option<V::Target>,
    pub target_met: bool,
    pub stop_reason: String,
    /// Isolated workers used; attempts are split by delay across them.
    pub workers: u32,
    pub attempts: Vec<Attempt<V>>,
    /// Attempts with exact DVs, or a Gen 3 starter's exact numbers.
    pub completed: u32,
    /// Distinct outcomes among completed attempts. Every attempt used a
    /// distinct input schedule; equal DVs do not show a repeated RNG sequence.
    pub distinct_outcomes: u32,
    pub duplicate_outcomes: u32,
    pub best: Option<Candidate<V>>,
    pub frames: u64,
    pub elapsed_ms: u128,
    /// Workers that stopped early, with the reason.
    #[serde(default)]
    pub worker_failures: Vec<String>,
    /// How the parallel worker count was chosen; None for one worker.
    #[serde(default)]
    pub admission: Option<AdmissionReport>,
    /// What this run added to the attempts earlier runs from the same start
    /// had played. None when no ledger was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger: Option<ledger::Summary<V>>,
}

/// How a parallel search chooses its worker count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Admission {
    /// Run exactly the requested count.
    Fixed,
    /// Admit more workers, up to the requested count, while they add enough
    /// measured throughput and the host has room for one more of the same
    /// size. Workers that add too little rest, and are compared with again
    /// later.
    Measured,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdmissionStep {
    pub workers: u32,
    pub attempts_per_second: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdmissionReport {
    pub mode: Admission,
    pub requested: u32,
    /// Workers kept running. For a measured search this is the supported
    /// count for this search on this host at the time, without workers that
    /// were resting when the search ended.
    pub admitted: u32,
    pub reason: String,
    /// Logical CPUs available to admission: one fewer than the host reports,
    /// so the foreground session keeps a CPU.
    pub cpu_limit: u32,
    pub steps: Vec<AdmissionStep>,
    /// Bytes the host reported available when admission last read them.
    #[serde(default)]
    pub memory_available: Option<u64>,
    /// Resident bytes of the newest worker when admission last read them.
    #[serde(default)]
    pub worker_resident: Option<u64>,
}

/// One reading of host memory, in bytes, for the admission decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemorySample {
    pub available: u64,
    pub worker_resident: u64,
}

/// One readable attempt captured for live display (such as the dot map).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttemptDot<V = Dvs> {
    pub delay: u32,
    pub dvs: V,
    pub shiny: bool,
}

/// Live state of a search, shared by its workers and whoever displays it.
#[derive(Debug)]
pub struct Progress<V: Roll = Dvs> {
    /// Attempts finished, with or without DVs.
    pub finished: AtomicU32,
    /// Attempts where observation produced valid DVs.
    pub readable: AtomicU32,
    /// Attempts where observation failed or produced no DVs.
    pub unreadable: AtomicU32,
    /// Workers running attempts now.
    pub workers: AtomicU32,
    /// Set by the caller to stop every worker after its current attempt.
    pub cancel: AtomicBool,
    /// Set when an attempt meets the target.
    pub target_met: AtomicBool,
    /// Delays a worker took and did not play, for another worker to take.
    returned: Mutex<BTreeSet<u32>>,
    /// Delays returned at any time. One that ends a second worker is a failed
    /// attempt, so it cannot end them all.
    ever_returned: Mutex<BTreeSet<u32>>,
    best: Mutex<Option<(u32, V)>>,
    distinct: Mutex<BTreeSet<V>>,
    /// Optional buffer of every readable attempt for live visualization.
    /// `None` keeps headless searches free of allocation and lock overhead.
    dots: Option<Mutex<Vec<AttemptDot<V>>>>,
    /// Where finished attempts are kept for later runs.
    pub journal: Option<Journal<V>>,
    /// Delays an earlier run played, which a search passes over.
    pub skip: Played,
    /// The new game each trainer's ids were first seen in. Two games with the
    /// same ids are the same game, and only the first is searched.
    pub trainers: Mutex<BTreeMap<u32, u32>>,
    /// New games that turned out to repeat another one.
    repeats: Mutex<BTreeSet<u32>>,
}

impl<V: Roll> Default for Progress<V> {
    fn default() -> Self {
        Self {
            finished: AtomicU32::default(),
            readable: AtomicU32::default(),
            unreadable: AtomicU32::default(),
            workers: AtomicU32::default(),
            cancel: AtomicBool::default(),
            target_met: AtomicBool::default(),
            returned: Mutex::default(),
            ever_returned: Mutex::default(),
            best: Mutex::default(),
            distinct: Mutex::default(),
            dots: None,
            journal: None,
            skip: Played::default(),
            trainers: Mutex::default(),
            repeats: Mutex::default(),
        }
    }
}

/// Which new game a delay is played in, and the first delay of that game.
fn game_of<V: Roll>(delay: u32) -> (u32, u32) {
    let game = delay / V::GAME_DELAYS;
    (game, game * V::GAME_DELAYS)
}

impl<V: Roll> Progress<V> {
    /// Whether `game` is the one that holds this trainer's ids. A game that
    /// repeats another is noted, and its delays are passed over.
    fn claim(&self, trainer: u32, game: u32) -> bool {
        let holder = *lock(&self.trainers).entry(trainer).or_insert(game);
        if holder != game {
            lock(&self.repeats).insert(game);
        }
        holder == game
    }

    /// New games passed over because their trainer's ids repeat another's.
    pub fn repeated_games(&self) -> usize {
        lock(&self.repeats).len()
    }

    fn repeats(&self, delay: u32) -> bool {
        lock(&self.repeats).contains(&game_of::<V>(delay).0)
    }

    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || self.target_met.load(Ordering::Acquire)
    }

    /// Best outcome so far and the delay that produced it.
    pub fn best(&self) -> Option<(u32, V)> {
        *self.best.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Number of distinct outcomes observed so far.
    pub fn distinct_outcomes(&self) -> usize {
        self.distinct
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Enable recording every readable attempt for live dot-map display.
    pub fn enable_dots(&mut self) {
        self.dots = Some(Mutex::new(Vec::new()));
    }

    /// Whether attempt-dot recording is enabled.
    pub fn dots_enabled(&self) -> bool {
        self.dots.is_some()
    }

    /// Move any queued attempt dots into `out`, reusing the internal buffer.
    pub fn drain_dots(&self, out: &mut Vec<AttemptDot<V>>) {
        if let Some(dots) = &self.dots {
            out.append(&mut *lock(dots));
        }
    }

    /// Record a finished attempt's outcome, keeping the best by the target's
    /// ranking and then the earliest delay.
    pub fn offer(&self, target: Option<V::Target>, delay: u32, dvs: V) {
        {
            self.distinct
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(dvs);
        }
        {
            let mut best = self.best.lock().unwrap_or_else(PoisonError::into_inner);
            let better = best.is_none_or(|(known, current)| {
                (dvs.rank(target), std::cmp::Reverse(delay))
                    > (current.rank(target), std::cmp::Reverse(known))
            });
            if better {
                *best = Some((delay, dvs));
            }
        }
        if let Some(dots) = &self.dots {
            lock(dots).push(AttemptDot {
                delay,
                dvs,
                shiny: dvs.is_shiny(),
            });
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Find the first untried delay starting from `start`, given the set of delays already tried.
pub fn next_untried_delay(mut start: u32, tried: &BTreeSet<u32>) -> u32 {
    while tried.contains(&start) {
        start += 1;
    }
    start
}

/// Compute the next delay for subsequent batches given the starting delay and the completed attempts.
pub fn next_batch_delay(first_delay: u32, attempts: &[Attempt]) -> u32 {
    let tried: BTreeSet<u32> = attempts.iter().map(|a| a.delay).collect();
    next_untried_delay(first_delay, &tried)
}

/// Refuse a game that already has a Pokemon: the starter must be generated
/// by the search.
fn require_empty_party(observation: &Observation) -> Result<()> {
    if observation
        .party
        .as_ref()
        .is_some_and(|party| !party.is_empty())
    {
        return Err(
            "This game already has a Pokemon; search from a game before the starter".into(),
        );
    }
    Ok(())
}

/// Oak's lab facing the Eevee Poke Ball, the last point of free control
/// before the starter scene, reached by map-view navigation. From the title
/// it starts a new game; in Red's house, Pallet Town, or Oak's lab without a
/// Pokemon it continues from there.
pub fn route_to_starter(driver: &mut impl Driver) -> Result<Observation> {
    route_to_ball(driver, 7)
}

/// Play a new Red or Blue game to Oak's table and stop at the YES/NO prompt
/// for `starter`, with an empty party. An attempt's A is YES, as in Crystal.
pub fn route_to_kanto_starter(
    driver: &mut impl Driver,
    starter: KantoStarter,
) -> Result<Observation> {
    route_to_ball(driver, starter.ball_x())?;
    driver.run(&press(A))?;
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

/// Play to Oak's lab and stand below the Poke Ball at `ball_x`, facing it.
fn route_to_ball(driver: &mut impl Driver, ball_x: u8) -> Result<Observation> {
    let stages = [
        (routine::REDS_HOUSE_2F, 7, 1),
        // One step past the door tile leaves the house.
        (routine::REDS_HOUSE_1F, 3, 8),
        // Oak stops the player at the north exit and walks them to the lab.
        (routine::PALLET_TOWN, 10, 0),
    ];
    // Resume only from free control on a map of the route; anything else
    // (booting, the title, menus) starts a new game.
    let here = routine::settle(driver, 2000)?;
    let known = |map: u8| map == routine::OAKS_LAB || stages.iter().any(|stage| stage.0 == map);
    let resumable = here.scene == Scene::Overworld
        && routine::position(&here).is_some_and(|(map, _, _)| known(map));
    let current = if resumable {
        here
    } else {
        routine::start_new_game(driver, 30_000)?
    };
    require_empty_party(&current)?;
    let map = routine::position(&current).map(|p| p.0);
    let first = stages.iter().position(|stage| Some(stage.0) == map);
    if let Some(first) = first {
        for &(map, x, y) in &stages[first..] {
            routine::navigate_to(driver, map, x, y, 6000)?;
        }
        routine::advance_until(driver, 20_000, |o| {
            o.scene == Scene::Overworld
                && routine::position(o).is_some_and(|p| p.0 == routine::OAKS_LAB)
        })?;
    }
    routine::navigate_to(driver, routine::OAKS_LAB, ball_x, 4, 3000)?;
    let observation = driver.run(&[
        Segment {
            keys: u16::from(UP),
            frames: 3,
        },
        Segment {
            keys: 0,
            frames: 20,
        },
    ])?;
    if routine::position(&observation) != Some((routine::OAKS_LAB, ball_x, 4))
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
    } else if crate::game::Game::from_id(&observation.game_id)
        .is_some_and(crate::game::Game::red_or_blue)
    {
        KANTO_STARTERS
            .iter()
            .any(|starter| starter.species() == species)
    } else {
        species == PIKACHU
    }
}

/// Red and Blue starter Poke Balls on Oak's table (pret pokered
/// data/maps/objects/OaksLab.asm), with internal species ids
/// (constants/pokemon_constants.asm).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KantoStarter {
    Charmander,
    Squirtle,
    Bulbasaur,
}

pub const KANTO_STARTERS: [KantoStarter; 3] = [
    KantoStarter::Charmander,
    KantoStarter::Squirtle,
    KantoStarter::Bulbasaur,
];

impl KantoStarter {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "charmander" => Ok(Self::Charmander),
            "squirtle" => Ok(Self::Squirtle),
            "bulbasaur" => Ok(Self::Bulbasaur),
            _ => Err("Starter must be charmander, squirtle, or bulbasaur".into()),
        }
    }

    pub fn species(self) -> u8 {
        match self {
            Self::Charmander => 0xb0,
            Self::Squirtle => 0xb1,
            Self::Bulbasaur => 0x99,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Charmander => "Charmander",
            Self::Squirtle => "Squirtle",
            Self::Bulbasaur => "Bulbasaur",
        }
    }

    fn ball_x(self) -> u8 {
        match self {
            Self::Charmander => 6,
            Self::Squirtle => 7,
            Self::Bulbasaur => 8,
        }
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

const ROUTE_29: u8 = 3;
const NEW_BARK_TOWN: u8 = 4;
const ELMS_LAB: u8 = 5;
const PLAYERS_HOUSE_1F: u8 = 6;
const PLAYERS_HOUSE_2F: u8 = 7;
/// pret map group for Johto. Route 29 is number 3 in that group.
const JOHTO_GROUP: u8 = 24;

fn place(observation: &Observation) -> Option<(u8, u8, u8)> {
    routine::position(observation)
}

/// One step. Crystal's first press in a direction only turns, so the caller
/// repeats the step until the map changes or the attempt limit is hit.
fn step(driver: &mut impl Driver, keys: u8) -> Result<Observation> {
    driver.run(&[
        Segment {
            keys: u16::from(keys),
            frames: 16,
        },
        Segment { keys: 0, frames: 8 },
    ])
}

/// Tap a direction and let the resulting turn or step finish.
///
/// A walk step lasts 16 frames and updates the map coordinates at the end.
/// Holding the direction for that whole step starts another step before those
/// coordinates move, so the tap is short and the rest of the wait is idle.
fn tap(driver: &mut impl Driver, keys: u8) -> Result<Observation> {
    driver.run(&[
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 32,
        },
    ])
}

/// A warp leaves the map engine for a fade and a load before the next map's
/// coordinates exist. Idle until they do, without pressing anything.
fn wait_out_transition(driver: &mut impl Driver) -> Result<Observation> {
    let mut observation = driver.run(&[Segment {
        keys: 0,
        frames: 16,
    }])?;
    for _ in 0..24 {
        if observation.scene != Scene::OutsideMap
            && observation.scene != Scene::Unknown
            && place(&observation).is_some()
        {
            return Ok(observation);
        }
        observation = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
    }
    Ok(observation)
}

/// Stand on the tile south of Elm's door, then step north onto the warp.
/// `navigate_to` can report the south tile while a step that carried the
/// player past it is still finishing, so the first wait lets that step end.
fn enter_elms_lab(driver: &mut impl Driver) -> Result<Observation> {
    routine::navigate_to(driver, NEW_BARK_TOWN, 6, 4, 20_000)?;
    let mut observation = driver.run(&[Segment {
        keys: 0,
        frames: 32,
    }])?;
    for _ in 0..8 {
        if place(&observation).is_some_and(|p| p.0 == ELMS_LAB) {
            return Ok(observation);
        }
        if observation.scene == Scene::OutsideMap
            || observation.scene == Scene::Unknown
            || place(&observation).is_none()
        {
            observation = wait_out_transition(driver)?;
            continue;
        }
        let Some((map, x, _)) = place(&observation) else {
            break;
        };
        if map != NEW_BARK_TOWN {
            break;
        }
        // x lines up with the door: north both approaches it and steps through
        // it. Otherwise correct the east-west miss left by a finished step.
        let keys = if x > 6 {
            routine::LEFT
        } else if x < 6 {
            routine::RIGHT
        } else {
            UP
        };
        observation = tap(driver, keys)?;
    }
    if place(&observation).is_some_and(|p| p.0 == ELMS_LAB) {
        return Ok(observation);
    }
    Err(format!(
        "Did not enter Elm's lab from {:?} scene {:?}",
        place(&observation),
        observation.scene
    )
    .into())
}

/// A new game wakes upstairs. Walk to the stairs, let Mom finish on the
/// ground floor, and leave by the south door. A save already in town or in
/// the lab is left where it is.
pub(crate) fn leave_players_house(
    driver: &mut impl Driver,
    current: Observation,
) -> Result<Observation> {
    let Some((map, _, _)) = place(&current) else {
        return Ok(current);
    };
    let mut observation = current;
    if map == PLAYERS_HOUSE_2F {
        observation = routine::navigate_to(driver, PLAYERS_HOUSE_2F, 7, 1, 12_000)?;
        for _ in 0..4 {
            if place(&observation).is_some_and(|p| p.0 != PLAYERS_HOUSE_2F) {
                break;
            }
            observation = step(driver, UP)?;
        }
        if place(&observation).is_some_and(|p| p.0 == PLAYERS_HOUSE_2F) {
            return Err("The stairs out of the bedroom did not open".into());
        }
    }
    if place(&observation).is_some_and(|p| p.0 == PLAYERS_HOUSE_1F) {
        let above_mom = place(&observation).is_some_and(|(_, _, y)| y < 4);
        if above_mom {
            let arrived = routine::navigate_to(driver, PLAYERS_HOUSE_1F, 9, 3, 8_000)?;
            observation = if place(&arrived).is_some_and(|(_, _, y)| y < 4) {
                step(driver, DOWN)?
            } else {
                arrived
            };
        }
        let mut saw_script = observation.scene == Scene::Scripted;
        let mut quiet = 0u32;
        observation = routine::advance_until(driver, 40_000, |o| {
            if o.scene == Scene::Scripted {
                saw_script = true;
                quiet = 0;
                return false;
            }
            let downstairs = place(o).is_some_and(|p| p.0 == PLAYERS_HOUSE_1F);
            let left = place(o).is_some_and(|p| p.0 != PLAYERS_HOUSE_1F && p.0 != PLAYERS_HOUSE_2F);
            if left {
                return true;
            }
            if o.scene == Scene::Overworld && downstairs {
                quiet += 1;
                // Mom's script has finished, or this save never started it.
                return saw_script || quiet >= 2;
            }
            false
        })?;
        if place(&observation).is_some_and(|p| p.0 == PLAYERS_HOUSE_1F) {
            observation = routine::navigate_to(driver, PLAYERS_HOUSE_1F, 7, 6, 8_000)?;
            for _ in 0..4 {
                if place(&observation).is_some_and(|p| p.0 != PLAYERS_HOUSE_1F) {
                    break;
                }
                observation = step(driver, DOWN)?;
            }
        }
        if place(&observation).is_some_and(|p| p.0 == PLAYERS_HOUSE_1F) {
            return Err("The front door did not open".into());
        }
    }
    Ok(observation)
}

/// From a Crystal new game, or a save before the starter: leave the bedroom
/// when the player is still at home, enter Elm's lab, let the introduction
/// play, step below the chosen ball, and stop at the "take this Pokemon?"
/// YES/NO prompt, before the starter's DVs exist. Also works when the player
/// is already in New Bark Town or Elm's lab.
pub fn route_to_crystal_starter(
    driver: &mut impl Driver,
    starter: CrystalStarter,
) -> Result<Observation> {
    let current = routine::continue_saved_game(driver, 8000)?;
    require_empty_party(&current)?;
    to_starter_prompt(driver, current, starter)
}

/// The lab half of `route_to_crystal_starter`, after the title has already
/// been passed. Stops at the YES/NO prompt with an empty party.
fn to_starter_prompt(
    driver: &mut impl Driver,
    current: Observation,
    starter: CrystalStarter,
) -> Result<Observation> {
    let current = leave_players_house(driver, current)?;
    if routine::position(&current).map(|p| p.0) != Some(ELMS_LAB) {
        enter_elms_lab(driver)?;
        routine::advance_until(driver, 40_000, |o| {
            o.scene == Scene::Overworld && routine::position(o).is_some_and(|p| p.0 == ELMS_LAB)
        })?;
    }
    routine::navigate_to(driver, ELMS_LAB, starter.ball_x(), 4, 6000)?;
    driver.run(&[
        Segment {
            keys: u16::from(UP),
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

fn on_route_29(observation: &Observation) -> bool {
    observation.location.as_ref().is_some_and(|location| {
        location.map_id == ROUTE_29 && location.map_group.is_none_or(|group| group == JOHTO_GROUP)
    })
}

fn fading(observation: &Observation) -> bool {
    observation.scene == Scene::OutsideMap
        || observation.scene == Scene::Unknown
        || place(observation).is_none()
}

pub(crate) fn grass_visible(view: &[String]) -> bool {
    view.iter().any(|row| row.as_bytes().contains(&b','))
}

fn view_cell(view: &[String], x: usize, y: usize) -> Option<u8> {
    view.get(y)?.as_bytes().get(x).copied()
}

/// Next step west along land. The player is at view column 4, row 4.
///
/// None means stop: grass is already in view, or the tiles left, above, and
/// below are not open land. Grass is never chosen, so the walk does not
/// enter a tile that can start a wild battle.
fn next_path_step(view: &[String]) -> Option<u8> {
    if grass_visible(view) {
        return None;
    }
    if view_cell(view, 3, 4) == Some(b'.') {
        return Some(routine::LEFT);
    }
    if view_cell(view, 4, 3) == Some(b'.') {
        return Some(UP);
    }
    if view_cell(view, 4, 5) == Some(b'.') {
        return Some(DOWN);
    }
    None
}

/// Press B through leftover text until the player can walk.
///
/// B declines a nickname and advances Elm's directions. A would accept the
/// nickname and open the naming keyboard. A warp fade is waited out with no
/// button.
fn dismiss_until_overworld(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    loop {
        if observation.scene == Scene::Overworld && place(&observation).is_some() {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(format!(
                "Dialogue did not return to the map from scene {:?}",
                observation.scene
            )
            .into());
        }
        if observation.scene == Scene::Battle {
            let (next, outcome) = routine::fight(driver, budget)?;
            if outcome == routine::BattleOutcome::Lost {
                return Err("The party fainted before Route 29 grass was visible".into());
            }
            observation = next;
            continue;
        }
        if fading(&observation) {
            observation = wait_out_transition(driver)?;
            continue;
        }
        observation = driver.run(&[
            Segment {
                keys: u16::from(B),
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 12,
            },
        ])?;
    }
}

/// Leave Elm's lab after the starter. The aide's Potion line is y=8; the
/// door warps are y=11. `navigate_to` does not press buttons during a
/// script, so the aide is stepped onto from the tile above, then the text
/// is dismissed, then the door is stepped onto from the north.
pub(crate) fn exit_elms_lab(driver: &mut impl Driver, current: Observation) -> Result<Observation> {
    if place(&current).is_none() {
        return Err("No position before leaving Elm's lab".into());
    }
    if place(&current).is_some_and(|p| p.0 != ELMS_LAB) {
        return Ok(current);
    }
    let mut observation = current;
    if place(&observation).is_some_and(|(_, _, y)| y < 8) {
        // y=6 is above the aide. One extra chained step still lands on y=7.
        observation = routine::navigate_to(driver, ELMS_LAB, 5, 6, 20_000)?;
        for _ in 0..8 {
            if place(&observation).is_some_and(|p| p.0 != ELMS_LAB) {
                break;
            }
            if observation.scene == Scene::Scripted || observation.scene == Scene::TextOrMenu {
                observation = dismiss_until_overworld(driver, 40_000)?;
                break;
            }
            if fading(&observation) {
                observation = wait_out_transition(driver)?;
                continue;
            }
            let Some((_, x, y)) = place(&observation) else {
                break;
            };
            if y >= 8 {
                break;
            }
            let keys = if x > 5 {
                routine::LEFT
            } else if x < 5 {
                routine::RIGHT
            } else {
                DOWN
            };
            observation = tap(driver, keys)?;
        }
        if observation.scene == Scene::Scripted || observation.scene == Scene::TextOrMenu {
            observation = dismiss_until_overworld(driver, 40_000)?;
        }
    }
    if place(&observation).is_some_and(|p| p.0 == ELMS_LAB) {
        if place(&observation).is_some_and(|(_, _, y)| y < 10) {
            observation = routine::navigate_to(driver, ELMS_LAB, 5, 10, 12_000)?;
        }
        for _ in 0..8 {
            if place(&observation).is_some_and(|p| p.0 != ELMS_LAB) {
                break;
            }
            if fading(&observation) {
                observation = wait_out_transition(driver)?;
                continue;
            }
            if observation.scene != Scene::Overworld {
                observation = dismiss_until_overworld(driver, 20_000)?;
                continue;
            }
            let Some((_, x, _)) = place(&observation) else {
                break;
            };
            let keys = if x > 5 {
                routine::LEFT
            } else if x < 5 {
                routine::RIGHT
            } else {
                DOWN
            };
            observation = tap(driver, keys)?;
        }
    }
    if fading(&observation) {
        observation = wait_out_transition(driver)?;
    }
    if place(&observation).is_some_and(|p| p.0 == NEW_BARK_TOWN) || on_route_29(&observation) {
        return Ok(observation);
    }
    Err(format!(
        "Did not leave Elm's lab from {:?} scene {:?}",
        place(&observation),
        observation.scene
    )
    .into())
}

/// Walk to the west side of New Bark and step onto Route 29.
/// The teacher no longer blocks that edge once Elm has given a Pokemon.
pub(crate) fn exit_new_bark_west(
    driver: &mut impl Driver,
    current: Observation,
) -> Result<Observation> {
    if on_route_29(&current) {
        return Ok(current);
    }
    let Some((map, _, _)) = place(&current) else {
        return Err("No position before leaving New Bark".into());
    };
    if map != NEW_BARK_TOWN {
        return Err(format!("Cannot reach Route 29 from map {map}").into());
    }
    // x=2 stays inside town even if one step chains past the target.
    let mut observation = routine::navigate_to(driver, NEW_BARK_TOWN, 2, 8, 20_000)?;
    let mut left_again = false;
    for _ in 0..16 {
        if on_route_29(&observation) {
            return Ok(observation);
        }
        if fading(&observation) {
            observation = wait_out_transition(driver)?;
            continue;
        }
        if observation.scene == Scene::Scripted || observation.scene == Scene::TextOrMenu {
            observation = dismiss_until_overworld(driver, 20_000)?;
            continue;
        }
        let Some((here, _, y)) = place(&observation) else {
            observation = wait_out_transition(driver)?;
            continue;
        };
        if here == ELMS_LAB {
            if left_again {
                break;
            }
            left_again = true;
            observation = exit_elms_lab(driver, observation)?;
            continue;
        }
        if here != NEW_BARK_TOWN {
            break;
        }
        let keys = if y > 8 {
            UP
        } else if y < 8 {
            DOWN
        } else {
            routine::LEFT
        };
        observation = tap(driver, keys)?;
    }
    if fading(&observation) {
        observation = wait_out_transition(driver)?;
    }
    if on_route_29(&observation) {
        return Ok(observation);
    }
    Err(format!(
        "Did not reach Route 29 from {:?} scene {:?}",
        place(&observation),
        observation.scene
    )
    .into())
}

/// On Route 29, step west on land until grass is visible, then stop.
pub(crate) fn walk_route_29_to_grass(
    driver: &mut impl Driver,
    mut observation: Observation,
) -> Result<Observation> {
    let mut stuck = 0u8;
    for _ in 0..80 {
        if observation.scene == Scene::Battle
            || observation.scene == Scene::Scripted
            || observation.scene == Scene::TextOrMenu
        {
            observation = dismiss_until_overworld(driver, 30_000)?;
            continue;
        }
        if fading(&observation) {
            observation = wait_out_transition(driver)?;
            continue;
        }
        if !on_route_29(&observation) {
            return Err(format!(
                "Expected Route 29, at {:?} scene {:?}",
                place(&observation),
                observation.scene
            )
            .into());
        }
        if observation.scene != Scene::Overworld {
            observation = dismiss_until_overworld(driver, 20_000)?;
            continue;
        }
        let Some(view) = observation.map_view.clone() else {
            observation = routine::settle(driver, 2000)?;
            if observation.map_view.is_none() {
                return Err("Route 29 map view was not read".into());
            }
            continue;
        };
        if grass_visible(&view) {
            return Ok(observation);
        }
        let Some(keys) = next_path_step(&view) else {
            return Err(format!(
                "Route 29 path is blocked at {:?} before grass is visible",
                place(&observation)
            )
            .into());
        };
        let before = place(&observation);
        observation = tap(driver, keys)?;
        if observation.scene == Scene::Overworld && place(&observation) == before {
            stuck += 1;
            if stuck >= 6 {
                return Err(format!("Route 29 walk stalled at {before:?}").into());
            }
        } else {
            stuck = 0;
        }
    }
    Err("Did not see Route 29 grass".into())
}

/// From a Crystal new game, or a save already in the house, Elm's lab, New
/// Bark, or Route 29: take Elm's starter when the party is empty, leave the
/// lab, and stop on Route 29 land once grass is in view. Does not save.
pub fn reach_route_29(driver: &mut impl Driver, starter: CrystalStarter) -> Result<Observation> {
    reach_route_29_with(driver, starter, &mut Trip::default()).map(road::arrived)
}

/// `reach_route_29` with a stop after each hop. Every hop here ends in a
/// place this road can also start from, so there is nothing to remember.
pub fn reach_route_29_with<D: Driver>(
    driver: &mut D,
    starter: CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    trip.memory.not_past(Stage::Start, "grass")?;
    let current = routine::continue_saved_game(driver, 8000)?;
    reach_route_29_from(driver, current, starter, trip)
}

/// `reach_route_29_with` once the saved game has been continued.
pub(crate) fn reach_route_29_from<D: Driver>(
    driver: &mut D,
    current: Observation,
    starter: CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    let party = current
        .party
        .as_ref()
        .ok_or("Party was not read after continue")?;
    let mut observation = if party.is_empty() {
        to_starter_prompt(driver, current, starter)?;
        obtain(driver, &mut None)?;
        let observation = dismiss_until_overworld(driver, 40_000)?;
        hopped!(trip, driver, observation);
        observation
    } else {
        current
    };
    if observation
        .party
        .as_ref()
        .is_none_or(|party| party.is_empty())
    {
        return Err("Route 29 needs a Pokemon from Elm before leaving New Bark".into());
    }
    observation = leave_players_house(driver, observation)?;
    observation = exit_elms_lab(driver, observation)?;
    hopped!(trip, driver, observation);
    observation = exit_new_bark_west(driver, observation)?;
    hopped!(trip, driver, observation);
    walk_route_29_to_grass(driver, observation).map(Went::Arrived)
}

/// One press and release: 16 frames.
fn press(keys: u8) -> [Segment; 2] {
    [
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 12,
        },
    ]
}

/// Presses per request when advancing dialogue in bulk (two segments each).
const BULK_PRESSES: u32 = 60;

/// Advance the dialogue from the current state until the starter is in the
/// party. A makes the one decision (the Poke Ball in Yellow, YES to Elm);
/// all later text advances with B, which also declines the nickname prompt
/// instead of opening the naming keyboard.
///
/// `plan` is the number of B presses after which the starter has appeared in
/// earlier attempts. Those presses run in bulk, then one press per request,
/// so an attempt stops within one press of the starter. Without a plan every
/// press is observed and the plan is learned. Observation points never
/// change the inputs, so they cannot change the outcome.
fn obtain(driver: &mut impl Driver, plan: &mut Option<u32>) -> Result<Dvs> {
    let limit = driver.frames() + ATTEMPT_BUDGET;
    let mut bulk = plan.map_or(0, |presses| presses.saturating_sub(1));
    let mut next: Vec<Segment> = press(A).to_vec();
    let mut presses = 0;
    loop {
        let count = bulk.min(BULK_PRESSES - 1);
        next.extend((0..count).flat_map(|_| press(B)));
        bulk -= count;
        presses += count;
        let observation = driver.run(&next)?;
        if let Some(dvs) = received_starter(&observation) {
            // Learn the earliest point seen so later attempts stop sooner.
            *plan = Some(plan.map_or(presses, |known| known.min(presses)));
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
        next.clear();
        if bulk == 0 {
            next.extend(press(B));
            presses += 1;
        }
    }
}

/// The checkpoint `approach_roll` keeps where the route stopped.
const PROMPT_LABEL: &str = "starter prompt";

/// Waits tried at one point of the dialogue to see whether waiting there
/// still changes the starter.
const ROLL_WAITS: u32 = 8;

/// From the prompt or Poke Ball the route stops at, play the dialogue up to
/// the last button press before the game rolls the starter, and stop there
/// with an empty party. A search from this point waits, presses, and reads,
/// instead of replaying the whole dialogue for every attempt.
///
/// The point is found by playing, not from a table: it is the latest press
/// before which different waits still give different starters. Returns the
/// button presses played.
pub fn approach_roll(driver: &mut impl SearchDriver) -> Result<u32> {
    let prompt = driver.checkpoint(PROMPT_LABEL)?;
    let mut plan = None;
    obtain(driver, &mut plan)?;
    let seen_after = plan.ok_or("The starter dialogue was not measured")?;
    // The starter is seen up to a few presses after it was rolled.
    for presses in (1..=seen_after).rev().take(8) {
        driver.restore(&prompt)?;
        play_dialogue(driver, presses)?;
        driver.mark()?;
        let mut outcomes = BTreeSet::new();
        for wait in 1..=ROLL_WAITS {
            driver.rewind()?;
            driver.idle(u64::from(wait))?;
            outcomes.insert(receive(driver, &mut None)?);
        }
        // Once the starter is rolled, every wait gives the same one.
        if outcomes.len() >= ROLL_WAITS as usize / 2 {
            driver.restore(&prompt)?;
            let observation = play_dialogue(driver, presses)?;
            require_empty_party(&observation)?;
            return Ok(presses);
        }
    }
    Err("No point in the starter dialogue was found where waiting changes the starter".into())
}

/// Play the first `presses` buttons of an attempt: A, then B.
fn play_dialogue(driver: &mut impl Driver, presses: u32) -> Result<Observation> {
    let mut left = presses;
    let mut first = true;
    loop {
        let count = left.min(BULK_PRESSES);
        let mut segments = Vec::new();
        for _ in 0..count {
            segments.extend(press(if first { A } else { B }));
            first = false;
        }
        left -= count;
        let observation = driver.run(&segments)?;
        if left == 0 {
            return Ok(observation);
        }
    }
}

/// One attempt: restore `base`, wait `delay` frames, and obtain the starter.
pub fn search_one(driver: &mut impl SearchDriver, base: &str, delay: u32) -> Result<Dvs> {
    let first = first_button(driver, base)?;
    driver.restore(base)?;
    driver.idle(u64::from(delay))?;
    match first {
        B => receive(driver, &mut None),
        _ => obtain(driver, &mut None),
    }
}

/// The keys of the text-advancing schedule `frame` to `frame + count`: B held
/// for 4 frames of every 16, the same as repeated `press(B)`.
fn text_schedule(mut frame: u32, count: u32) -> Vec<Segment> {
    let end = frame + count;
    let mut segments = Vec::new();
    while frame < end {
        let into = frame % 16;
        let (keys, left) = if into < 4 {
            (B, 4 - into)
        } else {
            (0, 16 - into)
        };
        let frames = left.min(end - frame);
        segments.push(Segment {
            keys: u16::from(keys),
            frames: u16::try_from(frames).unwrap_or(16),
        });
        frame += frames;
    }
    segments
}

/// An attempt from the point `approach_roll` found: advance the text and stop
/// as soon as the starter is in the party. `seen` is how many frames that
/// took before; a new worker looks every 2 frames to learn it. Where it looks
/// never changes the inputs, so it cannot change the outcome.
fn receive(driver: &mut impl Driver, seen: &mut Option<u32>) -> Result<Dvs> {
    receive_with(driver, seen, |driver, segments| {
        let observation = driver.run(segments)?;
        if let Some(dvs) = received_starter(&observation) {
            return Ok(Some(dvs));
        }
        let extra = observation.party.is_some_and(|party| party.len() > 1);
        if extra {
            return Err("Unexpected party contents".into());
        }
        Ok(None)
    })
}

/// `receive` for any game: `look` plays a schedule and reads the starter if
/// it is there.
fn receive_with<D: Driver, V>(
    driver: &mut D,
    seen: &mut Option<u32>,
    mut look: impl FnMut(&mut D, &[Segment]) -> Result<Option<V>>,
) -> Result<V> {
    let limit = u32::try_from(ATTEMPT_BUDGET)?;
    let mut played = 0;
    let mut next = seen.unwrap_or(2);
    while played < limit {
        let found = look(driver, &text_schedule(played, next))?;
        played += next;
        if let Some(starter) = found {
            *seen = Some(played);
            return Ok(starter);
        }
        next = 2;
    }
    Err("The starter was not obtained within the attempt budget".into())
}

/// The button an attempt from `base` starts with. `approach_roll` leaves only
/// text to advance, where A could accept the nickname offer. A base at the
/// prompt, or in front of the Poke Ball, still needs the decision, and B
/// there never gives a starter. The scene does not tell the two apart in
/// Gen 1, so B is played once to see.
fn first_button(driver: &mut impl SearchDriver, base: &str) -> Result<u8> {
    driver.restore(base)?;
    match receive(driver, &mut None) {
        Ok(_) => Ok(B),
        Err(error) if !driver.alive() => Err(error),
        Err(_) => Ok(A),
    }
}

/// What a worker learns about the Game Boy dialogue: the button an attempt
/// starts with, and when the starter appears.
pub struct DialoguePlan {
    first: u8,
    presses: Option<u32>,
    seen: Option<u32>,
}

impl DialoguePlan {
    fn learn(driver: &mut impl SearchDriver, base: &str) -> Result<Self> {
        Ok(Self {
            first: first_button(driver, base)?,
            presses: None,
            seen: None,
        })
    }

    fn play(&mut self, driver: &mut impl Driver) -> Result<Dvs> {
        match self.first {
            B => receive(driver, &mut self.seen),
            _ => obtain(driver, &mut self.presses),
        }
    }
}

/// The longest delay a search tries, which bounds a hunt that never meets
/// its target. At 1 in 65,536 odds, a combination the game can roll is
/// missed by this many independent rolls with a chance of about e^-76. The
/// waits of one start are not independent, so a target still unmet here may
/// be one that this start does not give; another save may.
pub const MAX_ATTEMPTS: u32 = 5_000_000;

/// What a search needs from a worker beyond running input. `WorkerDriver`
/// implements it; tests substitute a scripted driver.
pub trait SearchDriver: Driver {
    fn game(&self) -> crate::game::Game;
    fn restore(&mut self, checkpoint: &str) -> Result<()>;
    fn mark(&mut self) -> Result<()>;
    fn rewind(&mut self) -> Result<()>;
    fn idle(&mut self, frames: u64) -> Result<()>;
    fn checkpoint(&mut self, label: &str) -> Result<String>;
    /// Run a schedule and read memory, without decoding it. For games that
    /// have no `Observation`.
    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        self.run(segments).map(|_| ())
    }
    /// False once the worker process is gone. An attempt it was running then
    /// was not played.
    fn alive(&mut self) -> bool {
        true
    }
    /// Memory at the last frame played, or empty when it was not read there.
    fn memory(&self) -> &[u8] {
        &[]
    }
    /// How this moment was reached, from a driver that records its inputs.
    fn recorded(&self) -> Option<Taken> {
        None
    }
    /// The inputs from power-on to a checkpoint, from a driver that recorded
    /// or was told them.
    fn way_to(&self, _checkpoint: &str) -> Option<Inputs> {
        None
    }
    /// The Pokemon that is hunted was read just now. A recorder keeps this
    /// moment for a proof.
    fn note_match(&mut self) {}
}

impl SearchDriver for WorkerDriver<'_> {
    fn game(&self) -> crate::game::Game {
        self.game
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        WorkerDriver::restore(self, checkpoint)
    }

    fn mark(&mut self) -> Result<()> {
        WorkerDriver::mark(self)
    }

    fn rewind(&mut self) -> Result<()> {
        WorkerDriver::rewind(self)
    }

    fn idle(&mut self, frames: u64) -> Result<()> {
        WorkerDriver::idle(self, frames)
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        WorkerDriver::checkpoint(self, label)
    }

    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        WorkerDriver::play(self, segments)
    }

    fn alive(&mut self) -> bool {
        self.client.alive()
    }

    fn memory(&self) -> &[u8] {
        WorkerDriver::memory(self)
    }
}

impl<D: SearchDriver> SearchDriver for crate::routine::Traced<'_, D> {
    fn game(&self) -> crate::game::Game {
        self.inner.game()
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        self.inner.restore(checkpoint)
    }

    fn mark(&mut self) -> Result<()> {
        self.inner.mark()
    }

    fn rewind(&mut self) -> Result<()> {
        self.inner.rewind()
    }

    fn idle(&mut self, frames: u64) -> Result<()> {
        self.inner.idle(frames)
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        self.inner.checkpoint(label)
    }

    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        self.inner.play(segments)
    }

    fn alive(&mut self) -> bool {
        self.inner.alive()
    }

    fn memory(&self) -> &[u8] {
        self.inner.memory()
    }

    fn recorded(&self) -> Option<Taken> {
        self.inner.recorded()
    }

    fn way_to(&self, checkpoint: &str) -> Option<Inputs> {
        self.inner.way_to(checkpoint)
    }

    fn note_match(&mut self) {
        self.inner.note_match();
    }
}

/// A worker's position in delay order. The worker's in-memory mark holds the
/// base checkpoint advanced by `at` idle frames, so an attempt only runs the
/// gap from the previous delay instead of the whole delay. Delays below the
/// mark start again from the base.
struct Cursor {
    base: String,
    at: Option<u32>,
}

/// Where a worker got to on its way to a delay.
#[derive(Debug, PartialEq, Eq)]
enum Reached {
    Delay,
    /// Its new game only repeats another one, so nothing is played there.
    Repeat,
    /// The search was stopped during the wait.
    Stopped,
}

impl Cursor {
    /// Longest wait between two looks at `stopped`: under a second of play.
    const CHUNK: u32 = 3_600;

    /// Stand where the attempt at `delay` starts. When `stopped` becomes true
    /// on the way, the worker is somewhere before it, and the delay was not
    /// played.
    fn seek<V: Roll>(
        &mut self,
        driver: &mut impl SearchDriver,
        choice: V::Choice,
        delay: u32,
        progress: &Progress<V>,
        stopped: impl Fn() -> bool,
    ) -> Result<Reached> {
        let (game, first) = game_of::<V>(delay);
        let from = match self.at {
            Some(at) if (first..=delay).contains(&at) => {
                driver.rewind()?;
                at
            }
            _ => {
                self.at = None;
                let mut opening = Stoppable {
                    inner: &mut *driver,
                    stopped: &stopped,
                    refused: false,
                };
                let entered = V::enter(&mut opening, choice, &self.base, game);
                if opening.refused {
                    return Ok(Reached::Stopped);
                }
                if let Some(trainer) = entered?
                    && !progress.claim(trainer, game)
                {
                    return Ok(Reached::Repeat);
                }
                first
            }
        };
        if self.at != Some(delay) {
            let mut left = delay - from;
            while left > 0 {
                if stopped() {
                    // The game has left the mark, so it cannot be reused.
                    self.at = None;
                    return Ok(Reached::Stopped);
                }
                let frames = left.min(Self::CHUNK);
                driver.idle(u64::from(frames))?;
                left -= frames;
            }
            driver.mark()?;
            self.at = Some(delay);
        }
        Ok(Reached::Delay)
    }
}

/// A driver for the way to a new game's first delay, which takes seconds. It
/// plays nothing more once `stopped`, so that the way ends there.
struct Stoppable<'a, D, F> {
    inner: &'a mut D,
    stopped: F,
    /// Something was not played because of a stop.
    refused: bool,
}

impl<D, F: Fn() -> bool> Stoppable<'_, D, F> {
    fn check(&mut self) -> Result<()> {
        if (self.stopped)() {
            self.refused = true;
            return Err("The search was stopped".into());
        }
        Ok(())
    }
}

impl<D: Driver, F: Fn() -> bool> Driver for Stoppable<'_, D, F> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        self.check()?;
        self.inner.run(segments)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }
}

impl<D: SearchDriver, F: Fn() -> bool> SearchDriver for Stoppable<'_, D, F> {
    fn game(&self) -> crate::game::Game {
        self.inner.game()
    }

    fn restore(&mut self, checkpoint: &str) -> Result<()> {
        self.inner.restore(checkpoint)
    }

    fn mark(&mut self) -> Result<()> {
        self.inner.mark()
    }

    fn rewind(&mut self) -> Result<()> {
        self.inner.rewind()
    }

    fn idle(&mut self, frames: u64) -> Result<()> {
        self.check()?;
        self.inner.idle(frames)
    }

    fn checkpoint(&mut self, label: &str) -> Result<String> {
        self.inner.checkpoint(label)
    }

    fn play(&mut self, segments: &[Segment]) -> Result<()> {
        self.check()?;
        self.inner.play(segments)
    }

    fn alive(&mut self) -> bool {
        self.inner.alive()
    }

    fn memory(&self) -> &[u8] {
        self.inner.memory()
    }

    fn recorded(&self) -> Option<Taken> {
        self.inner.recorded()
    }

    fn note_match(&mut self) {
        self.inner.note_match();
    }
}

/// Hands out delays to a search's workers, each delay once.
///
/// Where every delay is in one game, a worker takes the next one whenever it
/// finishes an attempt. Where the search plays several new games, a worker
/// takes a whole game, so that it never waits through the delays of others.
struct Share<'a, V: Roll> {
    progress: &'a Progress<V>,
    first_delay: u32,
    /// The next delay, or the next new game.
    next: AtomicU32,
    end: u32,
    /// Attempts left, where whole games are taken.
    left: AtomicU32,
    /// What workers that ended early left of their games, for others to play.
    unfinished: Mutex<Vec<std::ops::Range<u32>>>,
    /// Games handed back at any time. A game that ends a second worker is not
    /// handed back again, so it cannot end them all.
    handed_back: Mutex<BTreeSet<u32>>,
}

impl<'a, V: Roll> Share<'a, V> {
    const WHOLE_GAMES: bool = V::GAME_DELAYS != u32::MAX;

    fn new(progress: &'a Progress<V>, first_delay: u32, attempts: u32) -> Self {
        let std::ops::Range { start, end } = if Self::WHOLE_GAMES {
            game_of::<V>(first_delay).0..MAX_ATTEMPTS.div_ceil(V::GAME_DELAYS)
        } else {
            progress.skip.span(first_delay, attempts)
        };
        Self {
            progress,
            first_delay,
            next: AtomicU32::new(start),
            end,
            left: AtomicU32::new(attempts),
            unfinished: Mutex::default(),
            handed_back: Mutex::default(),
        }
    }

    /// Nothing is left to hand out.
    fn over(&self) -> bool {
        if Self::WHOLE_GAMES {
            self.left.load(Ordering::Relaxed) == 0
        } else {
            self.next.load(Ordering::Relaxed) >= self.end
        }
    }

    /// One worker's delays.
    fn delays(&self) -> Delays<'_, 'a, V> {
        Delays {
            share: self,
            own: 0..0,
            last: None,
        }
    }
}

/// One worker's delays. What is left of its own game when the worker ends goes
/// back to the share.
struct Delays<'s, 'a, V: Roll> {
    share: &'s Share<'a, V>,
    /// What is left of the game this worker plays, where it takes whole ones.
    own: std::ops::Range<u32>,
    /// The delay it took of that game last.
    last: Option<u32>,
}

impl<V: Roll> Iterator for Delays<'_, '_, V> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        let share = self.share;
        let returned = lock(&share.progress.returned).pop_first();
        if returned.is_some() {
            return returned;
        }
        if Share::<V>::WHOLE_GAMES {
            return self.next_in_own_game();
        }
        loop {
            let delay = share.next.fetch_add(1, Ordering::Relaxed);
            if delay >= share.end {
                return None;
            }
            if !share.progress.skip.contains(delay) {
                return Some(delay);
            }
        }
    }
}

impl<V: Roll> Delays<'_, '_, V> {
    /// The delay that showed its game to be a repeat was not played, and
    /// neither is the rest of that game.
    fn pass_over_a_repeat(&mut self) {
        let progress = self.share.progress;
        if self.last.take().is_some_and(|last| progress.repeats(last)) {
            self.share.left.fetch_add(1, Ordering::Relaxed);
            self.own = 0..0;
        }
    }

    fn next_in_own_game(&mut self) -> Option<u32> {
        self.pass_over_a_repeat();
        let share = self.share;
        loop {
            let skipped =
                |delay: &u32| *delay < share.first_delay || share.progress.skip.contains(*delay);
            if let Some(delay) = self.own.find(|delay| !skipped(delay)) {
                let take = |left: u32| left.checked_sub(1);
                let order = Ordering::Relaxed;
                if share.left.try_update(order, order, take).is_err() {
                    self.own = 0..0;
                    return None;
                }
                self.last = Some(delay);
                return Some(delay);
            }
            if let Some(rest) = lock(&share.unfinished).pop() {
                self.own = rest;
                continue;
            }
            let game = share.next.fetch_add(1, Ordering::Relaxed);
            if game >= share.end {
                return None;
            }
            let first = game * V::GAME_DELAYS;
            self.own = first..first.saturating_add(V::GAME_DELAYS).min(MAX_ATTEMPTS);
        }
    }
}

impl<V: Roll> Drop for Delays<'_, '_, V> {
    fn drop(&mut self) {
        self.pass_over_a_repeat();
        let (game, _) = game_of::<V>(self.own.start);
        if !self.own.is_empty() && lock(&self.share.handed_back).insert(game) {
            lock(&self.share.unfinished).push(self.own.clone());
        }
    }
}

/// Attempts and the best candidate from one worker.
struct Tally<V: Roll> {
    game: crate::game::Game,
    attempts: Vec<Attempt<V>>,
    best: Option<Candidate<V>>,
    frames: u64,
    /// Why the worker stopped before the search ended.
    failure: Option<String>,
}

impl Slot {
    /// Between two attempts: wait here for as long as the worker is asked to
    /// rest, unless `ended`.
    pub fn take_rest(&self, workers: &AtomicU32, ended: impl Fn() -> bool) {
        if !self.rest.load(Ordering::Acquire) {
            return;
        }
        workers.fetch_sub(1, Ordering::Relaxed);
        self.resting.store(true, Ordering::Release);
        while self.rest.load(Ordering::Acquire) && !ended() {
            thread::sleep(Duration::from_millis(10));
        }
        self.resting.store(false, Ordering::Release);
        workers.fetch_add(1, Ordering::Relaxed);
    }
}

/// Consecutive failed attempts after which a worker stops, so a broken
/// worker cannot use up the search's delays as failures.
const MAX_CONSECUTIVE_FAILURES: u32 = 3;

/// Where a search's attempts start.
struct Start<'a, V: Roll> {
    base: &'a str,
    choice: V::Choice,
}

/// One worker's controls within a search.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    /// Asks the worker to stop taking delays.
    pub retire: AtomicBool,
    /// Asks the worker to take no delay for now.
    pub rest: AtomicBool,
    /// The worker is doing so.
    pub resting: AtomicBool,
    /// Attempts this worker finished.
    pub finished: AtomicU32,
    /// The worker ran and found no delay left to take.
    pub unneeded: AtomicBool,
    /// Operating-system id of the worker process, once it has been spawned.
    pub pid: AtomicU32,
}

/// Run delays from `base` until they run out, the search stops, or the slot
/// retires, preserving each new best in the worker session before the next
/// attempt. A delay is taken only when it will be attempted.
fn run_attempts<V: Roll>(
    driver: &mut impl SearchDriver,
    from: Start<'_, V>,
    mut delays: impl Iterator<Item = u32>,
    target: Option<V::Target>,
    progress: &Progress<V>,
    slot: &Slot,
    session: Option<&str>,
) -> Tally<V> {
    let Start { base, choice } = from;
    let start_frames = driver.frames();
    let mut tally = Tally {
        game: driver.game(),
        attempts: Vec::new(),
        best: None,
        frames: 0,
        failure: None,
    };
    let mut cursor = Cursor {
        base: base.to_owned(),
        at: None,
    };
    let mut plan = match V::plan(driver, base) {
        Ok(plan) => plan,
        Err(error) => {
            tally.failure = Some(format!("Could not read the starting point: {error}"));
            return tally;
        }
    };
    let mut failures = 0;
    let mut played = Batch::new(progress.journal.as_ref());
    let ended = || progress.stopped() || slot.retire.load(Ordering::Acquire);
    while !ended() {
        if slot.rest.load(Ordering::Acquire) {
            played.hand_over();
            slot.take_rest(&progress.workers, ended);
            continue;
        }
        let Some(delay) = delays.next() else {
            break;
        };
        let mut attempt = Attempt {
            index: delay,
            delay,
            dvs: None,
            failure: None,
        };
        let result = match cursor.seek(driver, choice, delay, progress, ended) {
            Ok(Reached::Delay) => V::attempt(driver, choice, &mut plan),
            Ok(Reached::Repeat) => continue,
            Ok(Reached::Stopped) => {
                lock(&progress.returned).insert(delay);
                break;
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(dvs) => {
                failures = 0;
                attempt.dvs = Some(dvs);
                let better = tally
                    .best
                    .as_ref()
                    .is_none_or(|best| dvs.rank(target) > best.dvs.rank(target));
                if better {
                    match driver.checkpoint(&format!("starter candidate {delay}")) {
                        Ok(checkpoint) => {
                            tally.best = Some(Candidate {
                                attempt: delay,
                                delay,
                                dvs,
                                checkpoint,
                                session: session.map(str::to_owned),
                                replay: driver.recorded(),
                            });
                        }
                        // A candidate that cannot be preserved ends this
                        // worker; its attempt is still reported.
                        Err(error) => {
                            tally.failure =
                                Some(format!("Could not preserve delay {delay}: {error}"));
                        }
                    }
                }
                progress.readable.fetch_add(1, Ordering::Relaxed);
                progress.offer(target, delay, dvs);
                // Success needs a preserved candidate that meets the target.
                if let Some(target) = target
                    && tally
                        .best
                        .as_ref()
                        .is_some_and(|best| best.dvs.met(&target))
                {
                    progress.target_met.store(true, Ordering::Release);
                }
            }
            Err(error)
                if !driver.alive() && progress.ever_returned.lock().unwrap().insert(delay) =>
            {
                // The delay was not played, so it is not a failed attempt.
                // Another worker takes it, or a later search does.
                progress.returned.lock().unwrap().insert(delay);
                tally.failure = Some(format!(
                    "the worker ended during delay {delay}, which was not played: {error}"
                ));
                break;
            }
            Err(error) => {
                failures += 1;
                attempt.failure = Some(error.to_string());
                if !driver.alive() {
                    tally.failure = Some(format!(
                        "delay {delay} ended a second worker and counts as failed: {error}"
                    ));
                }
                progress.unreadable.fetch_add(1, Ordering::Relaxed);
            }
        }
        // Only an attempt that reached its starter is on record as played. A
        // later search tries a failed one again instead of passing it over.
        if attempt.dvs.is_some() {
            played.note(delay, attempt.dvs);
        }
        tally.attempts.push(attempt);
        slot.finished.fetch_add(1, Ordering::Relaxed);
        progress.finished.fetch_add(1, Ordering::Relaxed);
        if failures >= MAX_CONSECUTIVE_FAILURES {
            let last = tally
                .attempts
                .last()
                .and_then(|attempt| attempt.failure.clone());
            tally.failure = Some(format!(
                "{failures} attempts in a row failed; the last: {}",
                last.unwrap_or_default()
            ));
        }
        if tally.failure.is_some() {
            break;
        }
    }
    tally.frames = driver.frames() - start_frames;
    tally
}

fn report<V: Roll>(
    base: &str,
    target: Option<V::Target>,
    progress: &Progress<V>,
    mut tallies: Vec<Tally<V>>,
    mut worker_failures: Vec<String>,
    admission: Option<AdmissionReport>,
    started: Instant,
) -> Result<Report<V>> {
    let workers = u32::try_from(tallies.len() + worker_failures.len())?;
    worker_failures.extend(tallies.iter().filter_map(|tally| tally.failure.clone()));
    let mut attempts: Vec<Attempt<V>> = tallies
        .iter_mut()
        .flat_map(|tally| tally.attempts.drain(..))
        .collect();
    attempts.sort_by_key(|attempt| attempt.index);
    let mut outcomes: BTreeMap<V, u32> = BTreeMap::new();
    for dvs in attempts.iter().filter_map(|attempt| attempt.dvs) {
        *outcomes.entry(dvs).or_default() += 1;
    }
    let completed = outcomes.values().sum::<u32>();
    // Highest score wins; ties go to the earliest attempt.
    let best = tallies
        .iter()
        .filter_map(|tally| tally.best.clone())
        .max_by(|a, b| {
            a.dvs
                .rank(target)
                .cmp(&b.dvs.rank(target))
                .then(b.attempt.cmp(&a.attempt))
        });
    let target_met =
        target.is_some_and(|target| best.as_ref().is_some_and(|best| best.dvs.met(&target)));
    let best_session = best.as_ref().and_then(|b| b.session.as_deref());
    for tally in &tallies {
        if let Some(candidate) = &tally.best
            && let Some(session_str) = &candidate.session
            && Some(session_str.as_str()) != best_session
        {
            let _ = session::remove_branch(Path::new(session_str));
        }
    }
    let distinct_outcomes = u32::try_from(outcomes.len())?;
    let Some(game) = tallies.first().map(|tally| tally.game) else {
        return Err(format!("No search worker started: {}", worker_failures.join("; ")).into());
    };
    if tallies.iter().any(|tally| tally.game != game) {
        return Err("Search workers reported different games".into());
    }
    let stop_reason = if target_met {
        "target met"
    } else if progress.cancel.load(Ordering::Acquire) {
        "stopped by request"
    } else if tallies.iter().all(|tally| tally.failure.is_some()) {
        "every worker failed"
    } else {
        "attempt budget exhausted"
    };
    Ok(Report {
        schema_version: REPORT_SCHEMA,
        game_id: game.id().into(),
        policy: "memory_assisted".into(),
        base_checkpoint: base.into(),
        target,
        target_met,
        stop_reason: stop_reason.into(),
        workers,
        attempts,
        completed,
        distinct_outcomes,
        duplicate_outcomes: completed - distinct_outcomes,
        best,
        frames: tallies.iter().map(|tally| tally.frames).sum(),
        elapsed_ms: started.elapsed().as_millis(),
        worker_failures,
        admission,
        ledger: None,
    })
}

fn check_attempts(attempts: u32) -> Result<()> {
    if attempts > MAX_ATTEMPTS {
        return Err(format!("At most {MAX_ATTEMPTS} attempts are supported").into());
    }
    Ok(())
}

/// Run up to `attempts` attempts from `base` in one worker, preserving each
/// new best. Attempt `n` waits `n` frames.
pub fn search(
    driver: &mut impl SearchDriver,
    base: &str,
    attempts: u32,
    target: Option<Target>,
) -> Result<Report> {
    check_attempts(attempts)?;
    search_delays(driver, base, &(0..attempts).collect::<Vec<_>>(), target)
}

/// Run attempts at exactly these delays in one worker. Increasing delays
/// advance from the previous one; a smaller delay starts from `base` again.
pub fn search_delays(
    driver: &mut impl SearchDriver,
    base: &str,
    delays: &[u32],
    target: Option<Target>,
) -> Result<Report> {
    if delays.iter().any(|&delay| delay >= MAX_ATTEMPTS) {
        return Err(format!("Delays must be below {MAX_ATTEMPTS} frames").into());
    }
    search_with(
        driver,
        base,
        delays.iter().copied(),
        target,
        &Progress::default(),
    )
}

/// `search_delays` with progress the caller can watch, cancel, and keep.
pub fn search_with(
    driver: &mut impl SearchDriver,
    base: &str,
    delays: impl Iterator<Item = u32>,
    target: Option<Target>,
    progress: &Progress,
) -> Result<Report> {
    search_these(driver, base, (), delays, target, progress)
}

/// Run up to `attempts` attempts in one worker, from the first unplayed
/// delay at or after `first_delay` on.
pub fn search_from<V: Roll>(
    driver: &mut impl SearchDriver,
    base: &str,
    choice: V::Choice,
    first_delay: u32,
    attempts: u32,
    target: Option<V::Target>,
    progress: &Progress<V>,
) -> Result<Report<V>> {
    let share = Share::new(progress, first_delay, attempts);
    search_these(driver, base, choice, share.delays(), target, progress)
}

/// `search_with` for any game.
pub fn search_these<V: Roll>(
    driver: &mut impl SearchDriver,
    base: &str,
    choice: V::Choice,
    delays: impl Iterator<Item = u32>,
    target: Option<V::Target>,
    progress: &Progress<V>,
) -> Result<Report<V>> {
    let started = Instant::now();
    let tally = run_attempts(
        driver,
        Start { base, choice },
        delays,
        target,
        progress,
        &Slot::default(),
        None,
    );
    report(
        base,
        target,
        progress,
        vec![tally],
        Vec::new(),
        None,
        started,
    )
}

/// A parallel search: attempts from `base` in `parent`, spread across
/// isolated headless workers.
pub struct Parallel<'a, V: Roll = Dvs> {
    pub executable: &'a Path,
    pub backend: &'a Path,
    pub parent: &'a Path,
    pub base: &'a str,
    /// Workers to run (fixed) or the most to admit (measured).
    pub workers: usize,
    pub admission: Admission,
    /// The first `attempts` delays from `first_delay` on are tried, passing
    /// over the ones in `Progress::skip`, so a later search can continue
    /// where an earlier one stopped.
    pub first_delay: u32,
    pub attempts: u32,
    pub target: Option<V::Target>,
    /// Reads available memory and one worker's resident size. `None` leaves
    /// the memory budget unused; CPU and throughput limits still apply.
    /// `--admission fixed` does not call it.
    pub memory: Option<fn(u32) -> Option<MemorySample>>,
}

pub(crate) fn read_memory(
    read: Option<fn(u32) -> Option<MemorySample>>,
    slot: &Slot,
) -> Option<MemorySample> {
    let pid = slot.pid.load(Ordering::Acquire);
    if pid == 0 {
        return None;
    }
    read?(pid).filter(|sample| sample.worker_resident > 0)
}

type Handle<'scope, V> = thread::ScopedJoinHandle<'scope, Result<Tally<V>>>;

/// The workers of a running search, for measured admission.
struct Team<'t, 'scope, V: Roll> {
    spawn: &'t dyn Fn(usize) -> Handle<'scope, V>,
    handles: Vec<Handle<'scope, V>>,
    /// Attempts each worker had finished when it was started or last woken.
    woken: Vec<u32>,
    slots: &'t [Slot],
    progress: &'t Progress<V>,
    share: &'t Share<'t, V>,
    memory: Option<fn(u32) -> Option<MemorySample>>,
    since: Instant,
}

impl<V: Roll> admission::Crew for Team<'_, '_, V> {
    fn start(&mut self, workers: usize) {
        let from = self.handles.len();
        self.handles
            .extend((from..from + workers).map(|index| (self.spawn)(index)));
        self.woken.resize(self.handles.len(), 0);
    }

    fn rest(&mut self, workers: std::ops::Range<usize>, rest: bool) {
        for index in workers {
            let slot = &self.slots[index];
            self.woken[index] = slot.finished.load(Ordering::Relaxed);
            slot.rest.store(rest, Ordering::Release);
        }
    }

    fn catches_up(&self) -> bool {
        !Share::<V>::WHOLE_GAMES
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

    fn ended(&self, worker: usize) -> bool {
        self.handles[worker].is_finished()
    }

    fn failed_to_start(&self, worker: usize) -> bool {
        let slot = &self.slots[worker];
        self.ended(worker)
            && slot.finished.load(Ordering::Relaxed) == 0
            && !slot.unneeded.load(Ordering::Acquire)
    }

    fn over(&self) -> bool {
        self.progress.stopped()
            || self.share.over()
            || self.handles.iter().all(|handle| handle.is_finished())
    }

    fn finished(&self) -> u32 {
        self.progress.finished.load(Ordering::Relaxed)
    }

    fn memory(&self, worker: usize) -> Option<MemorySample> {
        read_memory(self.memory, &self.slots[worker])
    }

    fn now(&self) -> Duration {
        self.since.elapsed()
    }

    fn wait(&mut self) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// Run attempts across isolated headless workers. Each worker owns a session
/// branched from the `base` checkpoint of `parent` and takes the next untried
/// delay whenever it finishes an attempt, so every worker moves forward in
/// delay order and a slow worker delays nothing. Candidates stay in their
/// branch sessions; separate branches are separate collections. A worker that
/// fails stops alone and is reported; the search fails only if none starts.
pub fn search_parallel(options: &Parallel, progress: &Progress) -> Result<Report> {
    search_parallel_for(options, (), progress)
}

/// `search_parallel` for any game. Where the search plays several new games,
/// each worker takes whole games instead of single delays.
pub fn search_parallel_for<V: Roll>(
    options: &Parallel<V>,
    choice: V::Choice,
    progress: &Progress<V>,
) -> Result<Report<V>> {
    let &Parallel {
        executable,
        backend,
        parent,
        base,
        workers,
        admission,
        first_delay,
        attempts,
        target,
        memory,
    } = options;
    check_attempts(attempts)?;
    first_delay
        .checked_add(attempts)
        .filter(|&end| end <= MAX_ATTEMPTS)
        .ok_or_else(|| format!("Delays must stay below {MAX_ATTEMPTS} frames"))?;
    let share = Share::new(progress, first_delay, attempts);
    if workers == 0 {
        return Err("At least one worker is required".into());
    }
    let started = Instant::now();
    let parent_canonical = std::fs::canonicalize(parent)?;
    let parent = parent_canonical.as_path();
    let root = parent
        .parent()
        .ok_or("Parent session has no containing directory")?;
    let slots: Vec<Slot> = (0..workers).map(|_| Slot::default()).collect();
    let (outcomes, admitted) = thread::scope(|scope| {
        let spawn = |index: usize| -> Handle<'_, V> {
            let (share, slot) = (&share, &slots[index]);
            scope.spawn(move || -> Result<Tally<V>> {
                let (directory, checkpoint) = session::branch(parent, base, root)?;
                let client = Client::spawn_headless(executable, &directory, backend);
                let mut client = match client {
                    Ok(client) => client,
                    Err(error) => {
                        let _ = session::remove_branch(&directory);
                        return Err(error);
                    }
                };
                slot.pid.store(client.process_id(), Ordering::Release);
                let mut driver = match WorkerDriver::start(&mut client) {
                    Ok(driver) => driver,
                    Err(error) => {
                        let _ = client.stop();
                        drop(client);
                        let _ = session::remove_branch(&directory);
                        return Err(error);
                    }
                };
                let session = directory.to_string_lossy().into_owned();
                progress.workers.fetch_add(1, Ordering::Relaxed);
                let mut tally = run_attempts(
                    &mut Recorder::new(&mut driver),
                    Start {
                        base: &checkpoint,
                        choice,
                    },
                    share.delays(),
                    target,
                    progress,
                    slot,
                    Some(&session),
                );
                progress.workers.fetch_sub(1, Ordering::Relaxed);
                if tally.failure.is_none() && tally.attempts.is_empty() {
                    slot.unneeded.store(true, Ordering::Release);
                }
                if let Err(error) = client.stop()
                    && tally.failure.is_none()
                {
                    tally.failure = Some(format!("Worker did not stop cleanly: {error}"));
                }
                drop(client);
                if tally.best.is_none() {
                    let _ = session::remove_branch(&directory);
                }
                Ok(tally)
            })
        };
        let mut team = Team {
            spawn: &spawn,
            handles: Vec::new(),
            woken: Vec::new(),
            slots: &slots,
            progress,
            share: &share,
            memory,
            since: started,
        };
        let admitted = admission::staff(&mut team, admission, workers);
        let handles = team.handles;
        let outcomes: Vec<Result<Tally<V>>> = handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("Search worker thread panicked".into()))
            })
            .collect();
        (outcomes, admitted)
    });
    let mut tallies = Vec::new();
    let mut failures = Vec::new();
    for outcome in outcomes {
        match outcome {
            Ok(tally) => tallies.push(tally),
            Err(error) => failures.push(format!("Worker did not start: {error}")),
        }
    }
    report(
        base,
        target,
        progress,
        tallies,
        failures,
        Some(admitted),
        started,
    )
}

/// Add an earlier find, played again on its own, to a search's report. The
/// better of the two is the report's best, and only its copy is kept.
pub fn join<V: Roll>(report: &mut Report<V>, again: Report<V>) {
    report.attempts.extend(again.attempts);
    report.attempts.sort_by_key(|attempt| attempt.index);
    report.completed += again.completed;
    report.frames += again.frames;
    report.elapsed_ms += again.elapsed_ms;
    let outcomes: BTreeSet<V> = report.attempts.iter().filter_map(|a| a.dvs).collect();
    report.distinct_outcomes = u32::try_from(outcomes.len()).unwrap_or(u32::MAX);
    report.duplicate_outcomes = report.completed.saturating_sub(report.distinct_outcomes);
    let rank = |best: &Candidate<V>| best.dvs.rank(report.target);
    if let Some(earlier) = again.best
        && report
            .best
            .as_ref()
            .is_none_or(|best| rank(&earlier) >= rank(best))
        && let Some(session) = report.best.replace(earlier).and_then(|best| best.session)
    {
        let _ = session::remove_branch(Path::new(&session));
    }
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
            Segment {
                keys: u16::from(B),
                frames: 4,
            },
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
            keys: u16::from(START),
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
                keys: u16::from(DOWN),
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
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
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
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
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
            Segment {
                keys: u16::from(keys),
                frames: 4,
            },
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
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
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
    use crate::{
        observation::{Moves, Pokemon, Stats},
        protocol::Command,
    };

    const BASE: Start<'static, Dvs> = Start {
        base: "base",
        choice: (),
    };

    /// A text-screen observation whose party is empty or holds Pikachu.
    fn observed(frame: u64, pikachu: Option<Dvs>) -> Observation {
        let party = pikachu.map(|dvs| Pokemon {
            species_index: PIKACHU,
            species: None,
            nickname: None,
            level: 5,
            hp: 20,
            max_hp: 20,
            status: 0,
            dvs,
            moves: Moves {
                ids: [0; 4],
                pp: [0; 4],
            },
            stats: Stats {
                attack: 0,
                defense: 0,
                speed: 0,
                special: 0,
                special_defense: None,
            },
            experience: None,
            shiny: None,
            held_item: None,
            egg: false,
        });
        Observation {
            schema_version: crate::observation::SCHEMA_VERSION,
            game_id: crate::game::Game::Yellow.id().into(),
            policy: crate::observation::Policy::MemoryAssisted,
            frame,
            scene: Scene::TextOrMenu,
            location: None,
            player: None,
            party: Some(party.into_iter().collect()),
            battle: None,
            screen_text: None,
            menu: None,
            map_view: None,
            unknown: BTreeMap::new(),
            time_of_day: None,
            repel_steps: None,
            encounter_kind: None,
            bug_contest: None,
            area: None,
            bag: None,
            travel: None,
            grass_swarm: None,
            rate_music: None,
            towns_visited: None,
            registered_item: None,
            fish_swarm: None,
            facing: None,
            story: None,
            story_facts: None,
            pockets: None,
        }
    }

    /// Records every frame's keys and reports Pikachu once `ready` frames
    /// after the A press have run.
    struct Script {
        keys: Vec<u8>,
        requests: usize,
        ready: usize,
    }

    impl Driver for Script {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            assert!(Command::schedule_frames(segments).is_ok(), "{segments:?}");
            for segment in segments {
                self.keys.extend(std::iter::repeat_n(
                    u8::try_from(segment.keys).unwrap(),
                    usize::from(segment.frames),
                ));
            }
            self.requests += 1;
            let ready = self.keys.len() >= self.ready;
            Ok(observed(
                self.keys.len() as u64,
                ready.then(|| Dvs::from_packed([0xab, 0xcd])),
            ))
        }

        fn frames(&self) -> u64 {
            self.keys.len() as u64
        }
    }

    #[test]
    fn the_text_schedule_is_the_same_however_it_is_split() {
        let keys = |segments: &[Segment]| -> Vec<u8> {
            segments
                .iter()
                .flat_map(|s| {
                    std::iter::repeat_n(u8::try_from(s.keys).unwrap(), usize::from(s.frames))
                })
                .collect()
        };
        let presses: Vec<Segment> = (0..4).flat_map(|_| press(B)).collect();
        assert_eq!(keys(&text_schedule(0, 64)), keys(&presses));
        for step in 1..20 {
            let split: Vec<u8> = (0..64)
                .step_by(step as usize)
                .flat_map(|from| keys(&text_schedule(from, step.min(64 - from))))
                .collect();
            assert_eq!(split, keys(&presses), "step {step}");
        }
    }

    #[test]
    fn press_plans_change_only_observation_points() {
        // Yellow's dialogue takes over 100 presses, more than one request holds.
        let ready = 16 * 114 + 5;
        let mut learning = Script {
            keys: Vec::new(),
            requests: 0,
            ready,
        };
        let mut plan = None;
        let dvs = obtain(&mut learning, &mut plan).unwrap();
        assert_eq!(dvs, Dvs::from_packed([0xab, 0xcd]));
        // Observed after every press: 1 A press and 114 B presses.
        assert_eq!(plan, Some(114));
        assert_eq!(learning.requests, 115);

        let mut planned = Script {
            keys: Vec::new(),
            requests: 0,
            ready,
        };
        obtain(&mut planned, &mut plan).unwrap();
        assert_eq!(planned.keys, learning.keys);
        assert!(planned.requests <= 4, "{}", planned.requests);
        assert_eq!(plan, Some(114));

        // A starter that appears earlier than planned is found at the end of
        // the first bulk request (A and 59 B presses), and the plan moves
        // earlier.
        let mut early = Script {
            keys: Vec::new(),
            requests: 0,
            ready: 16 * 40,
        };
        obtain(&mut early, &mut plan).unwrap();
        assert_eq!(early.keys[0], A);
        assert!(early.keys[16..].iter().all(|&keys| keys == B || keys == 0));
        assert_eq!(plan, Some(59));
        assert_eq!(early.requests, 1);
    }

    /// A stand-in emulator whose outcome is a function of the idle frames
    /// before the dialogue starts, with a transient mark and failures from a
    /// chosen delay on.
    #[derive(Default)]
    struct Emulator {
        idle: u32,
        dialogue: u32,
        mark: Option<(u32, u32)>,
        frames: u64,
        fail_from: Option<u32>,
        /// The stand-in process is gone after its first failure.
        dies: bool,
        dead: bool,
        restores: u32,
        checkpoints: u32,
    }

    /// Frames of dialogue before the stand-in's starter appears.
    const READY: u32 = 16 * 25;

    fn outcome(idle: u32) -> Dvs {
        Dvs::from_packed([idle.to_le_bytes()[0], idle.to_le_bytes()[1]])
    }

    impl Driver for Emulator {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            let frames = Command::schedule_frames(segments)?;
            self.frames += u64::from(frames);
            self.dialogue += frames;
            if self.fail_from.is_some_and(|from| self.idle >= from) {
                self.dead = self.dies;
                return Err("the stand-in worker stopped".into());
            }
            let ready = self.dialogue >= READY;
            Ok(observed(self.frames, ready.then(|| outcome(self.idle))))
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Emulator {
        fn game(&self) -> crate::game::Game {
            crate::game::Game::Yellow
        }

        fn restore(&mut self, checkpoint: &str) -> Result<()> {
            assert_eq!(checkpoint, "base");
            self.restores += 1;
            (self.idle, self.dialogue) = (0, 0);
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            self.mark = Some((self.idle, self.dialogue));
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            (self.idle, self.dialogue) = self.mark.ok_or("No mark to rewind to")?;
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            assert_eq!(self.dialogue, 0, "idle frames after the dialogue started");
            self.idle += u32::try_from(frames)?;
            self.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, _label: &str) -> Result<String> {
            self.checkpoints += 1;
            Ok(format!("checkpoint-{}", self.checkpoints))
        }

        fn alive(&mut self) -> bool {
            !self.dead
        }
    }

    /// A stand-in dialogue: A decides, the tenth press rolls the starter from
    /// the frame it lands on, and the party shows it 18 frames later. A after
    /// the decision and the roll opens a keyboard that never closes.
    #[derive(Default, Clone)]
    struct Talk {
        now: u32,
        presses: u32,
        rolled: Option<(u32, Dvs)>,
        stuck: bool,
    }

    #[derive(Default)]
    struct Talker {
        talk: Talk,
        frames: u64,
        mark: Talk,
        checkpoints: Vec<Talk>,
    }

    impl Driver for Talker {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for segment in segments {
                let talk = &mut self.talk;
                if segment.keys != 0 {
                    if talk.rolled.is_some() {
                        talk.stuck |= segment.keys == u16::from(A);
                    } else if talk.presses > 0 || segment.keys == u16::from(A) {
                        talk.presses += 1;
                        if talk.presses == 10 {
                            let bytes = (talk.now * 40_503).to_le_bytes();
                            talk.rolled = Some((talk.now, Dvs::from_packed([bytes[0], bytes[1]])));
                        }
                    }
                }
                talk.now += u32::from(segment.frames);
                self.frames += u64::from(segment.frames);
            }
            let shown = self
                .talk
                .rolled
                .filter(|(at, _)| self.talk.now >= at + 18 && !self.talk.stuck);
            Ok(observed(self.frames, shown.map(|(_, dvs)| dvs)))
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Talker {
        fn game(&self) -> crate::game::Game {
            crate::game::Game::Yellow
        }

        fn restore(&mut self, checkpoint: &str) -> Result<()> {
            self.talk = self.checkpoints[checkpoint.parse::<usize>()?].clone();
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            self.mark = self.talk.clone();
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            self.talk = self.mark.clone();
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.talk.now += u32::try_from(frames)?;
            self.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, _: &str) -> Result<String> {
            self.checkpoints.push(self.talk.clone());
            Ok((self.checkpoints.len() - 1).to_string())
        }
    }

    #[test]
    fn the_search_starts_at_the_last_press_before_the_roll() {
        let mut talker = Talker::default();
        let prompt = talker.checkpoint("prompt").unwrap();
        assert_eq!(approach_roll(&mut talker).unwrap(), 9);
        assert!(talker.talk.rolled.is_none());
        let base = talker.checkpoint(BASE_LABEL).unwrap();
        // Nine presses in, only text is left. At the prompt, A decides.
        assert_eq!(first_button(&mut talker, &base).unwrap(), B);
        assert_eq!(first_button(&mut talker, &prompt).unwrap(), A);

        let report = search_delays(&mut talker, &base, &[0, 1, 2, 3, 40], None).unwrap();
        assert_eq!(report.completed, 5);
        assert_eq!(report.distinct_outcomes, 5);
        // The same delay gives the same starter when it is replayed alone.
        for attempt in &report.attempts {
            let again = search_one(&mut talker, &base, attempt.delay).unwrap();
            assert_eq!(Some(again), attempt.dvs);
        }
        // An old base at the prompt still works.
        search_one(&mut talker, &prompt, 5).unwrap();
    }

    #[test]
    fn a_dialogue_waiting_cannot_change_is_refused() {
        let mut emulator = Scripted {
            table: vec![PERFECT],
            ..Scripted::default()
        };
        let error = approach_roll(&mut emulator).unwrap_err().to_string();
        assert!(error.contains("waiting changes the starter"), "{error}");
    }

    #[test]
    fn a_delay_a_dead_worker_did_not_play_is_returned() {
        let mut emulator = Emulator {
            fail_from: Some(3),
            dies: true,
            ..Emulator::default()
        };
        let progress = Progress::default();
        let slot = Slot::default();
        let tally = run_attempts(&mut emulator, BASE, 0..10, None, &progress, &slot, None);
        let played: Vec<u32> = tally.attempts.iter().map(|attempt| attempt.delay).collect();
        assert_eq!(played, vec![0, 1, 2]);
        assert!(
            tally
                .attempts
                .iter()
                .all(|attempt| attempt.failure.is_none())
        );
        assert!(tally.failure.unwrap().contains("not played"));
        assert_eq!(progress.finished.load(Ordering::Relaxed), 3);
        assert_eq!(progress.unreadable.load(Ordering::Relaxed), 0);
        assert_eq!(*progress.returned.lock().unwrap(), BTreeSet::from([3]));
        assert_eq!(next_batch_delay(0, &tally.attempts), 3);
    }

    #[test]
    fn a_delay_that_ends_every_worker_is_tried_twice_and_then_failed() {
        let progress = Progress::default();
        let next = AtomicU32::new(0);
        let mut attempts = Vec::new();
        for _ in 0..3 {
            let delays = std::iter::from_fn(|| {
                let returned = progress.returned.lock().unwrap().pop_first();
                returned.or_else(|| Some(next.fetch_add(1, Ordering::Relaxed)))
            });
            let mut emulator = Emulator {
                fail_from: Some(3),
                dies: true,
                ..Emulator::default()
            };
            let slot = Slot::default();
            attempts.extend(
                run_attempts(&mut emulator, BASE, delays, None, &progress, &slot, None).attempts,
            );
        }
        // The second worker recorded delay 3; the third went on to delay 4.
        let failed: Vec<u32> = attempts
            .iter()
            .filter(|attempt| attempt.failure.is_some())
            .map(|attempt| attempt.delay)
            .collect();
        assert_eq!(failed, vec![3]);
        assert_eq!(*progress.returned.lock().unwrap(), BTreeSet::from([4]));
        assert_eq!(next_batch_delay(0, &attempts), 4);
    }

    #[test]
    fn a_resumed_search_plays_what_an_uninterrupted_one_would_have() {
        let key = |directory: &Path| {
            let key = ledger::Key {
                schema_version: ledger::SCHEMA_VERSION,
                schedule_version: ledger::SCHEDULE_VERSION,
                rom_sha256: "rom".into(),
                engine: "stand-in".into(),
                bridge_abi: 1,
                bridge_sha256: "bridge".into(),
                start_sha256: "start".into(),
                state_sha256: None,
                method: "starter".into(),
            };
            ledger::Ledger::open(directory, &key).unwrap()
        };
        let run = |directory: &Path, attempts, fail_from| {
            let ledger = key(directory);
            let progress = Progress {
                skip: ledger.played(),
                journal: Some(Journal::new(ledger)),
                ..Progress::default()
            };
            let mut emulator = Emulator {
                fail_from,
                dies: true,
                ..Emulator::default()
            };
            let delays = progress.skip.span(0, attempts);
            search_with(&mut emulator, "base", delays, None, &progress).unwrap();
            progress.journal.unwrap().finish("done", None)
        };
        let whole = crate::testkit::Scratch::new("search");
        let parts = crate::testkit::Scratch::new("search");
        let uninterrupted = run(&whole.0, 40, None);
        // The worker dies during delay 13, which is not in the ledger.
        assert_eq!(run(&parts.0, 40, Some(13)).next_delay, 13);
        let resumed = run(&parts.0, 27, None);
        assert_eq!((resumed.new, resumed.repeated), (27, 0));
        assert_eq!(resumed.cumulative, uninterrupted.cumulative);
        assert_eq!(uninterrupted.cumulative.best.unwrap().delay, 31);
    }

    #[test]
    fn attempts_advance_from_the_mark_and_restart_only_when_going_back() {
        let mut emulator = Emulator::default();
        let delays = [0, 1, 2, 7, 3, 3];
        let report = search_delays(&mut emulator, "base", &delays, None).unwrap();
        // Finding the first button restores the base, then the first attempt
        // does, and so does going back from 7 to 3.
        assert_eq!(emulator.restores, 3);
        for attempt in &report.attempts {
            assert_eq!(attempt.dvs, Some(outcome(attempt.delay)), "{attempt:?}");
        }
        let expected: u64 =
            delays.iter().map(|&delay| u64::from(delay)).max().unwrap() + 3 + u64::from(READY) * 7;
        // Idle frames: 0 to 7 once, then 3 again after the restore; dialogue
        // stops within one press of the starter, and is played once more to
        // find the first button.
        assert!(report.frames <= expected + 16 * 7, "{}", report.frames);
        assert_eq!(report.completed, 6);
        assert_eq!(report.stop_reason, "attempt budget exhausted");
    }

    /// A stand-in game whose new games last ten delays. Game 2 has the
    /// trainer of game 0, so it is the same game over again.
    #[derive(
        Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
    )]
    struct Toy(Dvs);

    impl From<Toy> for crate::proof::Values {
        fn from(toy: Toy) -> Self {
            toy.0.into()
        }
    }

    impl Roll for Toy {
        const FIELD: &'static str = "dvs";
        const GAME_DELAYS: u32 = 10;
        type Target = Target;
        type Choice = ();
        type Plan = ();
        type Rank = (u32, u8);

        fn met(&self, target: &Target) -> bool {
            target.met(&self.0)
        }
        fn rank(&self, _: Option<Target>) -> Self::Rank {
            score(&self.0)
        }
        fn is_shiny(&self) -> bool {
            false
        }
        fn is_strongest_shiny(&self) -> bool {
            false
        }
        fn describe(&self) -> String {
            String::new()
        }
        fn write_run(outcomes: &[(u32, Option<Self>)]) -> ledger::Run {
            ledger::Run::of_dvs(outcomes.iter().map(|(_, toy)| toy.map(|toy| toy.0)))
        }
        fn read_run(run: &ledger::Run) -> Option<Vec<Option<Self>>> {
            Some(run.dvs()?.into_iter().map(|dvs| dvs.map(Toy)).collect())
        }
        fn plan(_: &mut impl SearchDriver, _: &str) -> Result<()> {
            Ok(())
        }
        fn enter(
            driver: &mut impl SearchDriver,
            (): (),
            base: &str,
            game: u32,
        ) -> Result<Option<u32>> {
            driver.restore(base)?;
            driver.idle(u64::from(game * 100))?;
            Ok(Some(if game == 2 { 0 } else { game }))
        }
        fn attempt(driver: &mut impl SearchDriver, (): (), (): &mut ()) -> Result<Self> {
            obtain(driver, &mut None).map(Toy)
        }
        fn save(&self, _: &mut impl SearchDriver) -> Result<()> {
            Ok(())
        }
        fn saved_in(&self, _: crate::game::Game, _: &[u8]) -> Result<Option<u8>> {
            Ok(None)
        }
    }

    #[test]
    fn a_search_of_several_new_games_passes_over_one_that_repeats() {
        let progress = Progress::<Toy>::default();
        let mut emulator = Emulator::default();
        let report = search_from(&mut emulator, "base", (), 5, 20, None, &progress).unwrap();
        let delays: Vec<u32> = report.attempts.iter().map(|a| a.delay).collect();
        // Game 2 costs no attempt, so all twenty are played elsewhere.
        assert_eq!(delays, (5..20).chain(30..35).collect::<Vec<_>>());
        assert_eq!(progress.repeated_games(), 1);
        for attempt in &report.attempts {
            let (game, wait) = (attempt.delay / 10, attempt.delay % 10);
            assert_eq!(attempt.dvs, Some(Toy(outcome(game * 100 + wait))));
        }
        // One restore for each of the four games entered.
        assert_eq!(emulator.restores, 4);
        // A delay replayed alone is the same attempt.
        let once = std::iter::once(33);
        let again = Progress::<Toy>::default();
        let one = search_these(&mut emulator, "base", (), once, None, &again).unwrap();
        assert_eq!(one.attempts[0], report.attempts[18]);
    }

    #[test]
    fn workers_that_take_whole_games_never_share_a_delay() {
        let progress = &Progress::<Toy> {
            trainers: Mutex::new([(1, 1)].into()),
            ..Progress::default()
        };
        let share = &Share::new(progress, 0, 300);
        let taken: Vec<Vec<u32>> = thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|_| scope.spawn(move || share.delays().collect::<Vec<u32>>()))
                .collect();
            workers.into_iter().map(|w| w.join().unwrap()).collect()
        });
        assert!(share.over());
        let games: Vec<BTreeSet<u32>> = taken
            .iter()
            .map(|delays| delays.iter().map(|delay| delay / 10).collect())
            .collect();
        for (index, own) in games.iter().enumerate() {
            assert!(
                games[index + 1..]
                    .iter()
                    .all(|other| own.is_disjoint(other))
            );
        }
        let mut all = taken.concat();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 300);
        // Another trainer's claim on a game already held is a repeat.
        assert!(progress.claim(1, 1) && !progress.claim(1, 4) && progress.claim(9, 9));
    }

    #[test]
    fn a_game_left_unfinished_is_finished_by_another_worker() {
        let progress = Progress::<Toy>::default();
        let share = Share::new(&progress, 0, 1000);
        let first: Vec<u32> = share.delays().take(3).collect();
        assert_eq!(first, [0, 1, 2]);
        let mut second = share.delays();
        assert_eq!(second.next(), Some(3));
        // One that is playing its own game goes on with it, and nobody plays
        // a delay twice.
        let mut third = share.delays();
        assert_eq!(third.next(), Some(10));
        assert_eq!(
            second.by_ref().take(6).collect::<Vec<_>>(),
            [4, 5, 6, 7, 8, 9]
        );
        assert_eq!((second.next(), third.next()), (Some(20), Some(11)));
        // A game that ends a second worker is not handed on again.
        drop(third);
        let mut fourth = share.delays();
        assert_eq!(fourth.next(), Some(12));
        drop(fourth);
        assert_eq!(share.delays().next(), Some(30));
    }

    #[test]
    fn a_whole_game_passes_over_the_delays_that_were_played() {
        let scratch = crate::testkit::Scratch::new("toy-skip");
        let key = ledger::Key {
            schema_version: ledger::SCHEMA_VERSION,
            schedule_version: ledger::SCHEDULE_VERSION,
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 1,
            bridge_sha256: "bridge".into(),
            start_sha256: "start".into(),
            state_sha256: None,
            method: "starter".into(),
        };
        let played = [0, 1, 2, 5, 9, 10, 11, 31].map(|delay| (delay, Some(Toy(outcome(delay)))));
        let mut ledger = ledger::Ledger::open(&scratch.0, &key).unwrap();
        ledger.add(played.to_vec());
        let progress = Progress::<Toy> {
            skip: ledger.played(),
            ..Progress::default()
        };
        let first = progress.skip.span(0, 1).start;
        assert_eq!(first, 3);
        let mut emulator = Emulator::default();
        let report = search_from(&mut emulator, "base", (), first, 14, None, &progress).unwrap();
        let delays: Vec<u32> = report.attempts.iter().map(|a| a.delay).collect();
        // Game 2 repeats game 0 and is passed over whole.
        assert_eq!(delays, [3, 4, 6, 7, 8, 12, 13, 14, 15, 16, 17, 18, 19, 30]);
    }

    #[test]
    fn a_stop_ends_the_way_to_a_new_game() {
        let progress = Progress::<Toy>::default();
        let mut emulator = Emulator::default();
        let mut cursor = Cursor {
            base: "base".into(),
            at: None,
        };
        let looks = std::cell::Cell::new(0);
        let stopped = || looks.replace(looks.get() + 1) == 0;
        let reached = cursor.seek(&mut emulator, (), 30, &progress, stopped);
        assert_eq!(reached.unwrap(), Reached::Stopped);
        // The game was not entered, so its trainer is not known.
        assert_eq!(emulator.restores, 1);
        assert!(lock(&progress.trainers).is_empty());
        let reached = cursor.seek(&mut emulator, (), 30, &progress, || false);
        assert_eq!(reached.unwrap(), Reached::Delay);
        assert_eq!(emulator.restores, 2);
    }

    #[test]
    fn a_resting_worker_takes_no_delay_until_it_is_woken() {
        let slot = &Slot::default();
        let progress = &Progress::<Toy>::default();
        progress.workers.store(1, Ordering::Relaxed);
        slot.rest.store(true, Ordering::Release);
        let wait_for = |condition: &dyn Fn() -> bool| {
            let from = Instant::now();
            while !condition() {
                assert!(from.elapsed() < Duration::from_secs(60));
                thread::sleep(Duration::from_millis(1));
            }
        };
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let from = Start {
                    base: "base",
                    choice: (),
                };
                let mut emulator = Emulator::default();
                run_attempts(&mut emulator, from, 0..5, None, progress, slot, None)
            });
            wait_for(&|| slot.resting.load(Ordering::Acquire));
            assert_eq!(progress.workers.load(Ordering::Relaxed), 0);
            thread::sleep(Duration::from_millis(50));
            assert_eq!(slot.finished.load(Ordering::Relaxed), 0);
            slot.rest.store(false, Ordering::Release);
            assert_eq!(worker.join().unwrap().attempts.len(), 5);
            assert_eq!(progress.workers.load(Ordering::Relaxed), 1);
            // A search that ends does not wait for the ones that rest.
            slot.rest.store(true, Ordering::Release);
            let worker = scope.spawn(move || {
                slot.take_rest(&progress.workers, || progress.stopped());
            });
            wait_for(&|| slot.resting.load(Ordering::Acquire));
            progress.cancel.store(true, Ordering::Release);
            worker.join().unwrap();
            assert_eq!(progress.workers.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn a_failing_worker_stops_without_using_up_the_search() {
        let mut emulator = Emulator {
            fail_from: Some(3),
            ..Emulator::default()
        };
        let progress = Progress::default();
        let tally = run_attempts(
            &mut emulator,
            BASE,
            0..100,
            None,
            &progress,
            &Slot::default(),
            None,
        );
        let delays: Vec<u32> = tally.attempts.iter().map(|attempt| attempt.delay).collect();
        assert_eq!(delays, vec![0, 1, 2, 3, 4, 5]);
        assert!(
            tally.attempts[3..]
                .iter()
                .all(|attempt| attempt.failure.is_some())
        );
        assert!(
            tally
                .failure
                .unwrap()
                .starts_with("3 attempts in a row failed")
        );
        assert_eq!(progress.finished.load(Ordering::Relaxed), 6);
        // Candidates were preserved as they improved, before later attempts.
        assert_eq!(emulator.checkpoints, 3);
        assert_eq!(progress.best(), Some((2, outcome(2))));

        // A retired slot takes no further delay from a shared counter.
        let next = AtomicU32::new(0);
        let slot = Slot::default();
        slot.retire.store(true, Ordering::Release);
        let delays = std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)));
        let tally = run_attempts(
            &mut Emulator::default(),
            BASE,
            delays,
            None,
            &Progress::default(),
            &slot,
            None,
        );
        assert!(tally.attempts.is_empty());
        assert_eq!(next.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn progress_keeps_the_best_candidate_by_target_then_earliest_delay() {
        let progress = Progress::default();
        let shiny = Some(Target::parse("shiny").unwrap());
        let strong = Dvs::from_packed([0xff, 0xfe]);
        let gleaming = Dvs::from_packed([0xaa, 0xaa]);
        progress.offer(shiny, 9, strong);
        progress.offer(shiny, 12, gleaming);
        progress.offer(shiny, 30, strong);
        assert_eq!(progress.best(), Some((12, gleaming)));
        progress.offer(shiny, 4, gleaming);
        assert_eq!(progress.best(), Some((4, gleaming)));
        let totals = Progress::default();
        totals.offer(None, 12, gleaming);
        totals.offer(None, 30, strong);
        assert_eq!(totals.best(), Some((30, strong)));
    }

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
        // Shiny with minimums: the strongest shiny, and an impossible one.
        let best = Target::parse("shiny:15,10,10,10").unwrap();
        let strong = |attack| Dvs {
            attack,
            defense: 10,
            speed: 10,
            special: 10,
            hp: 0,
        };
        assert!(best.met(&strong(15)));
        assert!(!best.met(&strong(14)), "14 is shiny but below the minimum");
        assert!(!best.met(&Dvs {
            attack: 15,
            defense: 12,
            speed: 10,
            special: 10,
            hp: 0
        }));
        assert!(Target::parse("shiny:15,15,15,15").is_err());
        assert_eq!(KantoStarter::parse("squirtle").unwrap().species(), 0xb1);
        assert_eq!(KantoStarter::parse("bulbasaur").unwrap().ball_x(), 8);
        assert!(KantoStarter::parse("pikachu").is_err());
        assert_eq!(
            Target::perfect(crate::game::Game::Blue),
            Target::parse("15,15,15,15").unwrap()
        );
        assert_eq!(
            Target::perfect(crate::game::Game::Crystal),
            Target::parse("shiny:15,10,10,10").unwrap()
        );
        assert_eq!(
            Target::perfect(crate::game::Game::Yellow),
            Target::parse("15,15,15,15").unwrap()
        );
        assert_eq!(CrystalStarter::parse("totodile").unwrap().species(), 158);
        assert!(CrystalStarter::parse("pikachu").is_err());
    }

    /// A house whose stairs, Mom, and front door are the only special tiles.
    struct House {
        map: u8,
        x: u8,
        y: u8,
        scene: Scene,
        mom: u8,
        frames: u64,
    }

    impl House {
        fn new() -> Self {
            Self {
                map: PLAYERS_HOUSE_2F,
                x: 3,
                y: 3,
                scene: Scene::Overworld,
                mom: 0,
                frames: 0,
            }
        }

        fn observe(&self) -> Observation {
            let mut rows = vec!["..........".to_owned(); 9];
            rows[4].replace_range(4..5, "@");
            Observation {
                schema_version: crate::observation::SCHEMA_VERSION,
                game_id: crate::game::Game::Crystal.id().into(),
                policy: crate::observation::Policy::MemoryAssisted,
                frame: self.frames,
                scene: self.scene,
                location: Some(crate::observation::Location {
                    map_group: Some(24),
                    map_id: self.map,
                    map: None,
                    x: self.x,
                    y: self.y,
                }),
                player: None,
                party: Some(Vec::new()),
                battle: None,
                screen_text: None,
                menu: None,
                map_view: Some(rows),
                unknown: BTreeMap::new(),
                time_of_day: None,
                repel_steps: None,
                encounter_kind: None,
                bug_contest: None,
                area: None,
                bag: None,
                travel: None,
                grass_swarm: None,
                rate_music: None,
                towns_visited: None,
                registered_item: None,
                fish_swarm: None,
                facing: None,
                story: None,
                story_facts: None,
                pockets: None,
            }
        }

        fn apply(&mut self, keys: u8) {
            if self.scene == Scene::Scripted {
                if keys == A {
                    self.mom = self.mom.saturating_sub(1);
                    if self.mom == 0 {
                        self.scene = Scene::Overworld;
                    }
                }
                return;
            }
            let (dx, dy) = match keys {
                UP => (0, -1),
                DOWN => (0, 1),
                routine::LEFT => (-1, 0),
                routine::RIGHT => (1, 0),
                _ => return,
            };
            if self.map == PLAYERS_HOUSE_2F && self.x == 7 && self.y == 1 && keys == UP {
                self.map = PLAYERS_HOUSE_1F;
                self.x = 9;
                self.y = 1;
                return;
            }
            if self.map == PLAYERS_HOUSE_1F && self.x == 9 && self.y == 3 && keys == DOWN {
                self.y = 4;
                self.scene = Scene::Scripted;
                self.mom = 3;
                return;
            }
            if self.map == PLAYERS_HOUSE_1F && self.x == 7 && self.y == 6 && keys == DOWN {
                self.map = NEW_BARK_TOWN;
                self.x = 13;
                self.y = 6;
                return;
            }
            if self.map == NEW_BARK_TOWN && self.x == 6 && self.y == 4 && keys == UP {
                self.map = ELMS_LAB;
                self.x = 5;
                self.y = 11;
                return;
            }
            self.x = (i32::from(self.x) + dx).clamp(0, 255) as u8;
            self.y = (i32::from(self.y) + dy).clamp(0, 255) as u8;
        }
    }

    impl Driver for House {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            assert!(Command::schedule_frames(segments).is_ok(), "{segments:?}");
            for segment in segments {
                self.frames += u64::from(segment.frames);
                if segment.keys != 0 {
                    self.apply(u8::try_from(segment.keys).unwrap());
                }
            }
            Ok(self.observe())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    #[test]
    fn a_new_game_leaves_the_bedroom_before_new_bark() {
        let mut house = House::new();
        let start = house.observe();
        let outside = leave_players_house(&mut house, start).unwrap();
        let (map, _, _) = routine::position(&outside).unwrap();
        assert_eq!(map, NEW_BARK_TOWN);
        assert_eq!(house.mom, 0);
        assert_eq!(house.scene, Scene::Overworld);
    }

    #[test]
    fn a_settled_step_north_enters_the_lab() {
        let mut house = House::new();
        house.map = NEW_BARK_TOWN;
        house.x = 13;
        house.y = 6;
        let entered = enter_elms_lab(&mut house).unwrap();
        assert_eq!(routine::position(&entered).unwrap().0, ELMS_LAB);
    }

    fn grid(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn route_29_path_stops_for_grass_and_otherwise_stays_on_land() {
        let open = grid(&[
            "##########",
            "##########",
            "##########",
            "##########",
            "###.@#####",
            "##########",
            "##########",
            "##########",
            "##########",
        ]);
        assert!(!grass_visible(&open));
        assert_eq!(next_path_step(&open), Some(routine::LEFT));

        let mut grass = open.clone();
        grass[0].replace_range(0..1, ",");
        assert!(grass_visible(&grass));
        assert_eq!(next_path_step(&grass), None);

        let grass_ahead = grid(&[
            "##########",
            "##########",
            "##########",
            "##########",
            "###,@#####",
            "##########",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(next_path_step(&grass_ahead), None);

        let up = grid(&[
            "##########",
            "##########",
            "##########",
            "####.#####",
            "####@#####",
            "####.#####",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(next_path_step(&up), Some(UP));

        let down = grid(&[
            "##########",
            "##########",
            "##########",
            "##########",
            "####@#####",
            "####.#####",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(next_path_step(&down), Some(DOWN));

        let blocked = grid(&[
            "##########",
            "##########",
            "##########",
            "##########",
            "####@#####",
            "##########",
            "##########",
            "##########",
            "##########",
        ]);
        assert_eq!(next_path_step(&blocked), None);
        assert_eq!(next_path_step(&[]), None);
        assert_eq!(next_path_step(&["..".to_owned()]), None);
    }

    /// Stand-in emulator that returns scripted packed DVs by delay and can
    /// fail checkpoints from the Nth call on.
    #[derive(Default)]
    struct Scripted {
        idle: u32,
        dialogue: u32,
        mark: Option<(u32, u32)>,
        frames: u64,
        table: Vec<[u8; 2]>,
        checkpoints: u32,
        fail_checkpoint_from: Option<u32>,
    }

    impl Driver for Scripted {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            let frames = Command::schedule_frames(segments)?;
            self.frames += u64::from(frames);
            self.dialogue += frames;
            let ready = self.dialogue >= READY;
            let packed = self.table[self.idle as usize % self.table.len()];
            Ok(observed(
                self.frames,
                ready.then(|| Dvs::from_packed(packed)),
            ))
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Scripted {
        fn game(&self) -> crate::game::Game {
            crate::game::Game::Yellow
        }

        fn restore(&mut self, _: &str) -> Result<()> {
            (self.idle, self.dialogue) = (0, 0);
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            self.mark = Some((self.idle, self.dialogue));
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            (self.idle, self.dialogue) = self.mark.ok_or("No mark")?;
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.idle += u32::try_from(frames)?;
            self.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, _: &str) -> Result<String> {
            self.checkpoints += 1;
            if self
                .fail_checkpoint_from
                .is_some_and(|call| self.checkpoints >= call)
            {
                return Err("disk full".into());
            }
            Ok(format!("checkpoint-{}", self.checkpoints))
        }
    }

    /// 14/15/15/15: total 59, Attack below 15.
    const NEAR_MISS: [u8; 2] = [0xef, 0xff];
    /// 15/10/10/10: total 45, meets `15,10,10,10`.
    const MATCH: [u8; 2] = [0xfa, 0xaa];
    /// 15/15/15/15: total 60.
    const PERFECT: [u8; 2] = [0xff, 0xff];

    fn target() -> Target {
        Target::parse("15,10,10,10").unwrap()
    }

    fn scripted(table: Vec<[u8; 2]>) -> Scripted {
        Scripted {
            table,
            ..Scripted::default()
        }
    }

    /// One worker's tally over the given delays, sharing `progress`.
    fn worker(table: &[[u8; 2]], delays: &[u32], progress: &Progress, session: &str) -> Tally<Dvs> {
        run_attempts(
            &mut scripted(table.to_vec()),
            BASE,
            delays.iter().copied(),
            Some(target()),
            progress,
            &Slot::default(),
            Some(session),
        )
    }

    #[test]
    fn a_target_match_outranks_a_higher_scoring_near_miss() {
        let mut emulator = scripted(vec![NEAR_MISS, MATCH]);
        let report = search(&mut emulator, "base", 5, Some(target())).unwrap();
        assert!(report.target_met);
        let best = report.best.as_ref().expect("a met target has a candidate");
        assert!(target().met(&best.dvs), "best is {:?}", best.dvs);
        assert_eq!(best.delay, 1);
    }

    #[test]
    fn parallel_aggregation_prefers_the_match_in_either_tally_order() {
        for swap in [false, true] {
            let progress = Progress::default();
            let a = worker(&[NEAR_MISS, MATCH], &[0], &progress, "branch-a");
            let b = worker(&[NEAR_MISS, MATCH], &[1], &progress, "branch-b");
            let tallies = if swap { vec![b, a] } else { vec![a, b] };
            let report = report(
                "base",
                Some(target()),
                &progress,
                tallies,
                Vec::new(),
                None,
                Instant::now(),
            )
            .unwrap();
            let best = report.best.as_ref().expect("a candidate");
            assert!(report.target_met);
            assert!(target().met(&best.dvs), "swap {swap}: {:?}", best.dvs);
        }
    }

    #[test]
    fn the_chosen_candidate_does_not_depend_on_which_worker_finishes_first() {
        let chosen = |match_first: bool| {
            let progress = Progress::default();
            let (a, b) = if match_first {
                let b = worker(&[NEAR_MISS, MATCH], &[1], &progress, "branch-b");
                let a = worker(&[NEAR_MISS, MATCH], &[0], &progress, "branch-a");
                (a, b)
            } else {
                let a = worker(&[NEAR_MISS, MATCH], &[0], &progress, "branch-a");
                let b = worker(&[NEAR_MISS, MATCH], &[1], &progress, "branch-b");
                (a, b)
            };
            let report = report(
                "base",
                Some(target()),
                &progress,
                vec![a, b],
                Vec::new(),
                None,
                Instant::now(),
            )
            .unwrap();
            report.best.map(|best| best.dvs)
        };
        assert_eq!(chosen(true), chosen(false));
    }

    #[test]
    fn a_match_that_could_not_be_preserved_is_not_reported_as_met() {
        let mut emulator = Scripted {
            table: vec![NEAR_MISS, PERFECT],
            fail_checkpoint_from: Some(2),
            ..Scripted::default()
        };
        let perfect = Target::parse("15,15,15,15").unwrap();
        let report = search(&mut emulator, "base", 5, Some(perfect)).unwrap();
        assert!(!report.target_met, "nothing meeting the target is keepable");
        assert_ne!(report.stop_reason, "target met");
        assert!(!report.worker_failures.is_empty(), "the failure is kept");
    }

    #[test]
    fn a_shiny_that_could_not_be_preserved_is_not_reported_as_met() {
        let mut emulator = Scripted {
            table: vec![NEAR_MISS, MATCH],
            fail_checkpoint_from: Some(2),
            ..Scripted::default()
        };
        let shiny = Target::parse("shiny").unwrap();
        let report = search(&mut emulator, "base", 5, Some(shiny)).unwrap();
        assert!(!report.target_met);
        assert!(!report.worker_failures.is_empty());
    }

    #[test]
    fn a_first_match_that_could_not_be_preserved_is_not_reported_as_met() {
        let mut emulator = Scripted {
            table: vec![MATCH],
            fail_checkpoint_from: Some(1),
            ..Scripted::default()
        };
        let report = search(&mut emulator, "base", 5, Some(target())).unwrap();
        assert!(!report.target_met);
        assert!(report.best.is_none());
        assert!(!report.worker_failures.is_empty());
    }

    #[test]
    fn equal_matches_keep_the_earliest_attempt() {
        let progress = Progress::default();
        let a = worker(&[MATCH], &[0], &Progress::default(), "branch-a");
        let b = worker(&[MATCH], &[1], &Progress::default(), "branch-b");
        let report = report(
            "base",
            Some(target()),
            &progress,
            vec![b, a],
            Vec::new(),
            None,
            Instant::now(),
        )
        .unwrap();
        assert_eq!(report.best.map(|best| best.delay), Some(0));
    }

    #[test]
    fn without_a_target_the_highest_total_wins_and_nothing_is_met() {
        let mut emulator = scripted(vec![NEAR_MISS, MATCH]);
        let report = search(&mut emulator, "base", 2, None).unwrap();
        assert!(!report.target_met);
        assert_eq!(report.best.map(|best| best.delay), Some(0));
    }

    #[test]
    fn a_target_never_met_exhausts_the_budget() {
        let mut emulator = scripted(vec![NEAR_MISS]);
        let report = search(&mut emulator, "base", 2, Some(target())).unwrap();
        assert!(!report.target_met);
        assert_eq!(report.stop_reason, "attempt budget exhausted");
    }

    #[test]
    fn next_untried_delay_handles_early_target_stop_and_gaps() {
        use std::collections::BTreeSet;
        // 1. Early target completion followed by Search more
        // Budget was 100, attempts stopped after delay 4.
        let mut tried = BTreeSet::new();
        for d in 0..=4 {
            tried.insert(d);
        }
        let next = next_untried_delay(0, &tried);
        assert_eq!(next, 5, "should advance to 5 instead of skipping to 100");

        // 2. Delays with a gap: delays 0, 1, 3 tried; delay 2 was skipped
        let mut with_gap = BTreeSet::new();
        with_gap.insert(0);
        with_gap.insert(1);
        with_gap.insert(3);
        assert_eq!(next_untried_delay(0, &with_gap), 2);
    }

    #[test]
    fn next_untried_delay_handles_multiple_batches_and_final_limit() {
        use std::collections::BTreeSet;
        // Batch 1: delays 0..5
        let mut tried = BTreeSet::new();
        for d in 0..5 {
            tried.insert(d);
        }
        let batch2_start = next_untried_delay(0, &tried);
        assert_eq!(batch2_start, 5);

        // Batch 2: delays 5..10
        for d in 5..10 {
            tried.insert(d);
        }
        let batch3_start = next_untried_delay(batch2_start, &tried);
        assert_eq!(batch3_start, 10);

        // Final timing limit: all MAX_ATTEMPTS tried
        let mut all = BTreeSet::new();
        for d in 0..MAX_ATTEMPTS {
            all.insert(d);
        }
        assert_eq!(next_untried_delay(0, &all), MAX_ATTEMPTS);
    }

    /// A stand-in worker whose starter's DVs are the frames it waited. While
    /// `broken`, it answers with an error from the fourth frame on.
    #[derive(Default)]
    struct Counter {
        frames: u64,
        at: u32,
        mark: u32,
        broken: bool,
    }

    impl Driver for Counter {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
            let packed = u16::try_from(self.at)?.to_be_bytes();
            let mon = crate::testkit::mon(PIKACHU, packed, 20);
            let mut seen = crate::testkit::overworld(vec![mon], 0);
            seen.party.as_mut().unwrap()[0].level = 5;
            Ok(seen)
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Counter {
        fn game(&self) -> crate::game::Game {
            crate::game::Game::Yellow
        }

        fn restore(&mut self, _: &str) -> Result<()> {
            self.at = 0;
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            self.mark = self.at;
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            self.at = self.mark;
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            if self.broken && self.at >= 4 {
                return Err("Native state could not be kept".into());
            }
            self.at += u32::try_from(frames)?;
            Ok(())
        }

        fn checkpoint(&mut self, _: &str) -> Result<String> {
            Ok("candidate".into())
        }
    }

    #[test]
    fn a_delay_that_was_not_played_is_tried_again_by_the_next_search() {
        let scratch = crate::testkit::Scratch::new("search-unplayed");
        let key = ledger::Key {
            schema_version: ledger::SCHEMA_VERSION,
            schedule_version: ledger::SCHEDULE_VERSION,
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 1,
            bridge_sha256: "bridge".into(),
            start_sha256: "start".into(),
            state_sha256: None,
            method: "starter".into(),
        };
        let run = |broken| {
            let ledger = ledger::Ledger::open(&scratch.0, &key).unwrap();
            let mut progress = Progress {
                skip: ledger.played(),
                ..Progress::default()
            };
            progress.journal = Some(Journal::new(ledger));
            let delays = (0..10).filter(|&delay| !progress.skip.contains(delay));
            let mut driver = Counter {
                broken,
                ..Counter::default()
            };
            let report = search_with(&mut driver, "base", delays, None, &progress).unwrap();
            let played: Vec<u32> = report
                .attempts
                .iter()
                .filter(|attempt| attempt.dvs.is_some())
                .map(|attempt| attempt.delay)
                .collect();
            let done = progress.journal.as_ref().unwrap().finish("budget", None);
            (played, done.cumulative.attempts)
        };
        let (first, attempts) = run(true);
        assert_eq!(attempts as usize, first.len());
        let (second, attempts) = run(false);
        assert_eq!(attempts, 10);
        let mut all = [first, second].concat();
        all.sort_unstable();
        assert_eq!(all, (0..10).collect::<Vec<_>>());
    }

    #[test]
    fn a_long_wait_ends_soon_after_the_search_is_stopped() {
        let mut driver = Counter::default();
        let mut cursor = Cursor {
            base: "base".into(),
            at: None,
        };
        let looks = std::cell::Cell::new(0);
        let stopped = || looks.replace(looks.get() + 1) == 2;
        let progress = Progress::<Dvs>::default();
        let reached = cursor.seek(&mut driver, (), 1_000_000, &progress, stopped);
        assert_eq!(reached.unwrap(), Reached::Stopped);
        assert_eq!(driver.at, 2 * Cursor::CHUNK);
        // The next seek starts from the base again, not from halfway.
        let reached = cursor.seek(&mut driver, (), 5, &progress, || false);
        assert_eq!(reached.unwrap(), Reached::Delay);
        assert_eq!(driver.at, 5);
    }

    #[test]
    fn short_wait_split_maps_65536_unique_points_within_510_frames() {
        assert_eq!(SHORT_WAIT_SPACE, 65_536);
        assert_eq!(SHORT_WAIT_MAX_FRAMES, 510);
        assert!((SHORT_WAIT_MAX_SECONDS - 8.53878).abs() < 0.001);
        assert_eq!(
            short_wait_point(0),
            Some(ShortWaitPoint {
                arrival_frames: 0,
                roll_wait_frames: 0,
            })
        );
        assert_eq!(
            short_wait_point(65_535),
            Some(ShortWaitPoint {
                arrival_frames: 255,
                roll_wait_frames: 255,
            })
        );
        assert_eq!(short_wait_point(65_536), None);
        let mut seen = BTreeSet::new();
        for idx in 0..SHORT_WAIT_SPACE {
            let point = short_wait_point(idx).unwrap();
            assert!(point.total_wait_frames() <= SHORT_WAIT_MAX_FRAMES);
            assert!(seen.insert((point.arrival_frames, point.roll_wait_frames)));
        }
        assert_eq!(seen.len(), SHORT_WAIT_SPACE as usize);
    }
}
