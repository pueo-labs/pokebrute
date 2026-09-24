//! Yellow starter search. Candidates come from ordinary gameplay: each attempt
//! restores the same pre-starter checkpoint, waits a distinct number of frames,
//! then advances Oak's dialogue until Pikachu joins the party. DVs are read
//! exactly from memory (memory-assisted policy); nothing writes game memory.

use crate::{
    Result,
    game::Dvs,
    observation::{Observation, Scene},
    protocol::Segment,
    routine::{self, A, DOWN, Driver, START, UP, WorkerDriver},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Instant};

pub const REPORT_SCHEMA: u32 = 1;
pub const BASE_LABEL: &str = "before starter";
const PIKACHU: u8 = 0x54;
/// Frames of dialogue allowed for one attempt after its delay.
const ATTEMPT_BUDGET: u64 = 6000;
/// Attempt `n` waits `n` frames; one request holds the delay plus a chunk.
pub const MAX_DELAY: u32 = 6000;

/// Minimum Attack, Defense, Speed, and Special DVs (0-15 each).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub attack: u8,
    pub defense: u8,
    pub speed: u8,
    pub special: u8,
}

impl Target {
    pub fn parse(text: &str) -> Result<Self> {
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
            }),
            _ => Err("Target must be four DVs from 0 to 15: ATK,DEF,SPD,SPC".into()),
        }
    }

    pub fn met(&self, dvs: &Dvs) -> bool {
        dvs.attack >= self.attack
            && dvs.defense >= self.defense
            && dvs.speed >= self.speed
            && dvs.special >= self.special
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
    /// Frames waited after restoring before the first A press.
    pub delay: u32,
    /// None when the attempt ended without a stable, valid Pikachu record.
    pub dvs: Option<Dvs>,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub attempt: u32,
    pub delay: u32,
    pub dvs: Dvs,
    /// Checkpoint just after Pikachu joined, preserved before the next attempt.
    pub checkpoint: String,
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
/// before the starter scene. Waypoints avoid Pallet's door tiles.
pub fn route_to_starter(driver: &mut impl Driver) -> Result<Observation> {
    routine::start_new_game(driver, 30_000)?;
    for (map, x, y) in [
        (routine::REDS_HOUSE_2F, 7, 1),
        (routine::REDS_HOUSE_1F, 3, 8),
        (routine::PALLET_TOWN, 9, 6),
        (routine::PALLET_TOWN, 9, 2),
        (routine::PALLET_TOWN, 10, 2),
        // Oak stops the player here and walks them to the lab.
        (routine::PALLET_TOWN, 10, 0),
    ] {
        routine::walk_to(driver, map, x, y, 6000)?;
    }
    routine::advance_until(driver, 20_000, |o| {
        o.scene == Scene::Overworld
            && routine::position(o).is_some_and(|p| p.0 == routine::OAKS_LAB)
    })?;
    routine::walk_to(driver, routine::OAKS_LAB, 7, 4, 3000)?;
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

fn pikachu(observation: &Observation) -> Option<Dvs> {
    match observation.party.as_deref() {
        Some([member]) if member.species_index == PIKACHU && member.level == 5 => Some(member.dvs),
        _ => None,
    }
}

/// Wait `delay` frames, then advance dialogue in 16-press chunks until Pikachu
/// is in the party. The delay shares the first request so even a one-frame
/// delay is observed across two consecutive frames.
fn obtain(driver: &mut impl Driver, delay: u32) -> Result<Dvs> {
    if delay > MAX_DELAY {
        return Err(format!("Attempt delay exceeds {MAX_DELAY} frames").into());
    }
    let limit = driver.frames() + u64::from(delay) + ATTEMPT_BUDGET;
    let chunk: Vec<Segment> = (0..16)
        .flat_map(|_| {
            [
                Segment { keys: A, frames: 4 },
                Segment {
                    keys: 0,
                    frames: 12,
                },
            ]
        })
        .collect();
    let mut next = Vec::with_capacity(chunk.len() + 1);
    if delay > 0 {
        next.push(Segment {
            keys: 0,
            frames: u16::try_from(delay)?,
        });
    }
    next.extend_from_slice(&chunk);
    loop {
        let observation = driver.run(&next)?;
        if let Some(dvs) = pikachu(&observation) {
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
            return Err("Pikachu was not obtained within the attempt budget".into());
        }
        next.clone_from(&chunk);
    }
}

/// One attempt: restore `base`, wait `delay` frames, and obtain Pikachu.
pub fn search_one(driver: &mut WorkerDriver, base: &str, delay: u32) -> Result<Dvs> {
    driver.restore(base)?;
    obtain(driver, delay)
}

/// Run up to `attempts` attempts from `base`, preserving each new best.
pub fn search(
    driver: &mut WorkerDriver,
    base: &str,
    attempts: u32,
    target: Option<Target>,
) -> Result<Report> {
    let started = Instant::now();
    let start_frames = driver.frames();
    let mut report = Report {
        schema_version: REPORT_SCHEMA,
        game_id: "yellow-en-canonical".into(),
        policy: "memory_assisted".into(),
        base_checkpoint: base.into(),
        target,
        target_met: false,
        stop_reason: "attempt budget exhausted".into(),
        attempts: Vec::new(),
        completed: 0,
        distinct_outcomes: 0,
        duplicate_outcomes: 0,
        best: None,
        frames: 0,
        elapsed_ms: 0,
    };
    if attempts > MAX_DELAY + 1 {
        return Err(format!("At most {} attempts are supported", MAX_DELAY + 1).into());
    }
    let mut outcomes: BTreeMap<[u8; 4], u32> = BTreeMap::new();
    for index in 0..attempts {
        let delay = index;
        let result = search_one(driver, base, delay);
        let mut attempt = Attempt {
            index,
            delay,
            dvs: None,
            failure: None,
        };
        match result {
            Ok(dvs) => {
                attempt.dvs = Some(dvs);
                report.completed += 1;
                *outcomes
                    .entry([dvs.attack, dvs.defense, dvs.speed, dvs.special])
                    .or_default() += 1;
                let better = report
                    .best
                    .as_ref()
                    .is_none_or(|best| score(&dvs) > score(&best.dvs));
                if better {
                    let checkpoint = driver.checkpoint(&format!("starter candidate {index}"))?;
                    report.best = Some(Candidate {
                        attempt: index,
                        delay,
                        dvs,
                        checkpoint,
                    });
                }
                if target.is_some_and(|target| target.met(&dvs)) {
                    report.attempts.push(attempt);
                    report.target_met = true;
                    report.stop_reason = "target met".into();
                    break;
                }
            }
            Err(error) => attempt.failure = Some(error.to_string()),
        }
        report.attempts.push(attempt);
    }
    report.distinct_outcomes = u32::try_from(outcomes.len())?;
    report.duplicate_outcomes = report.completed - report.distinct_outcomes;
    report.frames = driver.frames() - start_frames;
    report.elapsed_ms = started.elapsed().as_millis();
    Ok(report)
}

fn cursor_line(observation: &Observation) -> Option<String> {
    observation
        .screen_text
        .as_ref()?
        .iter()
        .find(|line| line.contains('▶'))
        .cloned()
}

/// Save through the start menu, as a player would.
pub fn save_in_game(driver: &mut impl Driver) -> Result<Observation> {
    let mut observation = routine::settle(driver, 2000)?;
    // Finish any remaining dialogue so the player has free control.
    let mut guard = 0;
    while observation.scene != Scene::Overworld {
        observation = driver.run(&[
            Segment { keys: A, frames: 4 },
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
        observation = driver.run(&[Segment {
            keys: 0,
            frames: 30,
        }])?;
        waited += 30;
        if waited > 1200 {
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
