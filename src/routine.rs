//! Deterministic gameplay routines driven by observations. Each routine has a
//! frame budget and returns an error instead of looping when it stalls.

use crate::{
    Result,
    client::Client,
    control::Owner,
    game::observe::{SNAPSHOT_BYTES, Snapshot, observe},
    observation::{Observation, Scene},
    protocol::{Command, Reply, Segment},
};

pub const A: u8 = 1;
pub const B: u8 = 2;
pub const START: u8 = 8;
pub const RIGHT: u8 = 16;
pub const LEFT: u8 = 32;
pub const UP: u8 = 64;
pub const DOWN: u8 = 128;

/// Executes schedules and returns the observation after them.
pub trait Driver {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation>;
    /// Total frames executed through this driver.
    fn frames(&self) -> u64;
}

/// Drives an owned worker as the agent under the current control epoch.
pub struct WorkerDriver<'a> {
    pub client: &'a mut Client,
    pub epoch: u64,
    pub frames: u64,
}

impl<'a> WorkerDriver<'a> {
    /// Take agent control of an owned worker.
    pub fn start(client: &'a mut Client) -> Result<Self> {
        let reply = client.request(Command::Control {
            owner: Owner::Agent,
        })?;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        Ok(Self {
            epoch: reply.header.epoch,
            client,
            frames: 0,
        })
    }

    pub fn checkpoint(&mut self, label: &str) -> Result<String> {
        let reply = self.client.request(Command::Checkpoint {
            label: label.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        match (
            reply.header.checkpoint,
            reply.header.error,
            reply.header.save_error,
        ) {
            (Some(id), None, None) => Ok(id),
            (_, error, save_error) => Err(error
                .or(save_error)
                .unwrap_or_else(|| "Checkpoint was not created".into())
                .into()),
        }
    }

    /// Restore a checkpoint and adopt the epoch the worker advanced to.
    pub fn restore(&mut self, checkpoint: &str) -> Result<()> {
        let reply = self.client.request(Command::Restore {
            checkpoint: checkpoint.into(),
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        if let Some(error) = reply.header.error {
            return Err(error.into());
        }
        self.epoch = reply.header.epoch;
        Ok(())
    }

    /// Persist current SRAM and publish a checked export.
    pub fn export(&mut self) -> Result<String> {
        let reply = self.client.request(Command::Export)?;
        reply.header.export.ok_or_else(|| {
            reply
                .header
                .error
                .or(reply.header.save_error)
                .unwrap_or_else(|| "No export returned".into())
                .into()
        })
    }

    pub fn observation(reply: &Reply) -> Result<Observation> {
        if reply.memory.len() != 2 * SNAPSHOT_BYTES {
            return Err("Worker returned no memory samples".into());
        }
        let previous = Snapshot::new(reply.memory[..SNAPSHOT_BYTES].to_vec())?;
        let current = Snapshot::new(reply.memory[SNAPSHOT_BYTES..].to_vec())?;
        Ok(observe(&previous, &current, reply.header.frame))
    }
}

impl Driver for WorkerDriver<'_> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let reply = self.client.request(Command::Run {
            segments: segments.to_vec(),
            epoch: self.epoch,
            owner: Owner::Agent,
            video: false,
            observe: true,
        })?;
        if let Some(error) = reply
            .header
            .error
            .as_ref()
            .or(reply.header.save_error.as_ref())
        {
            let error = error.clone();
            return Err(error.into());
        }
        self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
        Self::observation(&reply)
    }

    fn frames(&self) -> u64 {
        self.frames
    }
}

fn press(keys: u8, hold: u16, wait: u16) -> Vec<Segment> {
    vec![
        Segment { keys, frames: hold },
        Segment {
            keys: 0,
            frames: wait,
        },
    ]
}

/// Press A through text until `done` holds, or fail after `budget` frames.
pub fn advance_until(
    driver: &mut impl Driver,
    budget: u64,
    mut done: impl FnMut(&Observation) -> bool,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    while !done(&observation) {
        if driver.frames() >= limit {
            return Err(format!(
                "Routine exceeded its {budget}-frame budget in scene {:?}",
                observation.scene
            )
            .into());
        }
        observation = driver.run(&press(A, 4, 12))?;
    }
    Ok(observation)
}

/// Wait without input until `done` holds, or fail after `budget` frames.
pub fn wait_until(
    driver: &mut impl Driver,
    budget: u64,
    mut done: impl FnMut(&Observation) -> bool,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    loop {
        let observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
        if done(&observation) {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(format!("Wait exceeded its {budget}-frame budget").into());
        }
    }
}

fn shows(observation: &Observation, needle: &str) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains(needle)))
}

/// From a freshly booted new game, pass the title, intro, and naming screens
/// until the player controls the bedroom. Preset names are chosen instead of
/// NEW NAME so no keyboard entry is needed.
pub fn start_new_game(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut presses = 0u64;
    loop {
        let in_bedroom = observation.scene == Scene::Overworld
            && position(&observation).is_some_and(|(map, _, _)| map == REDS_HOUSE_2F);
        if in_bedroom {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(
                format!("New game did not reach the bedroom within {budget} frames").into(),
            );
        }
        observation = if shows(&observation, "NEW NAME") {
            driver.run(&[press(DOWN, 4, 12), press(A, 4, 30)].concat())?
        } else {
            presses += 1;
            // Start leaves the title screen; A advances text and selects NEW GAME.
            let keys = if observation.scene == Scene::OutsideMap && presses.is_multiple_of(4) {
                START
            } else {
                A
            };
            driver.run(&press(keys, 4, 12))?
        };
    }
}

/// Boot a saved game: leave the title with Start, choose CONTINUE (the first
/// main-menu entry), and dismiss the save summary until the map is live.
pub fn continue_saved_game(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut presses = 0u64;
    loop {
        if observation.scene == Scene::Overworld {
            let settled = settle(driver, budget)?;
            if settled.scene == Scene::Overworld {
                return Ok(settled);
            }
            observation = settled;
        }
        if driver.frames() >= limit {
            return Err(format!(
                "Saved game did not reach free control (scene {:?})",
                observation.scene
            )
            .into());
        }
        presses += 1;
        let keys = if observation.scene == Scene::OutsideMap && presses.is_multiple_of(4) {
            START
        } else {
            A
        };
        observation = driver.run(&press(keys, 4, 20))?;
    }
}

pub const REDS_HOUSE_2F: u8 = 0x26;
pub const REDS_HOUSE_1F: u8 = 0x25;
pub const PALLET_TOWN: u8 = 0x00;
pub const OAKS_LAB: u8 = 0x28;

/// Wait until the scene and position agree across three consecutive readings
/// 16 frames apart. Warps update the map id before coordinates, so a single
/// stable-looking sample after a map change can still describe a transition.
pub fn settle(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut previous = driver.run(&[Segment {
        keys: 0,
        frames: 16,
    }])?;
    let mut agreeing = 0;
    loop {
        let next = driver.run(&[Segment {
            keys: 0,
            frames: 16,
        }])?;
        if next.scene == previous.scene && position(&next) == position(&previous) {
            agreeing += 1;
            if agreeing >= 2 {
                return Ok(next);
            }
        } else {
            agreeing = 0;
        }
        if driver.frames() >= limit {
            return Err("State did not settle within its budget".into());
        }
        previous = next;
    }
}

pub fn position(observation: &Observation) -> Option<(u8, u8, u8)> {
    observation
        .location
        .as_ref()
        .map(|location| (location.map_id, location.x, location.y))
}

/// How a battle ended, judged from the last observation inside it. The party
/// afterward is not evidence: some scripted battles restore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BattleOutcome {
    /// The opponent's active Pokemon had no HP left.
    Won,
    /// The player's active Pokemon had no HP left.
    Lost,
    /// Neither side was observed at 0 HP (for example, running away).
    Ended,
}

/// Fight the current battle by choosing FIGHT and then the move under the
/// cursor (the first move until another is used), advancing all text with A.
/// Returns once the battle has ended and the state settles.
pub fn fight(driver: &mut impl Driver, budget: u64) -> Result<(Observation, BattleOutcome)> {
    let limit = driver.frames() + budget;
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut last = None;
    let mut left_battle = 0;
    loop {
        if let Some(battle) = &observation.battle {
            last = Some((battle.player.hp, battle.opponent.hp));
        }
        if observation.scene == Scene::Battle || observation.scene == Scene::Unknown {
            left_battle = 0;
        } else {
            left_battle += 1;
            // The battle byte clears before its closing text finishes.
            if left_battle >= 3 {
                let outcome = match last {
                    Some((_, 0)) => BattleOutcome::Won,
                    Some((0, _)) => BattleOutcome::Lost,
                    _ => BattleOutcome::Ended,
                };
                return Ok((settle(driver, budget)?, outcome));
            }
        }
        if driver.frames() >= limit {
            return Err(format!("Battle did not end within {budget} frames").into());
        }
        observation = driver.run(&press(A, 4, 12))?;
    }
}

/// Walk one tile at a time toward (x, y) on `map`. Blocked moves try the other
/// axis, then a sidestep. Stops when the map changes or the target is reached.
pub fn walk_to(
    driver: &mut impl Driver,
    map: u8,
    x: u8,
    y: u8,
    budget: u64,
) -> Result<Observation> {
    let limit = driver.frames() + budget;
    let mut observation = settle(driver, budget)?;
    let mut sidestep = 0usize;
    loop {
        let Some((current_map, px, py)) = position(&observation) else {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        if current_map != map || (px, py) == (x, y) {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(format!("Walk to ({x}, {y}) stalled at ({px}, {py})").into());
        }
        match observation.scene {
            Scene::Overworld => {}
            // A battle interrupts the walk; the caller decides how to fight it.
            Scene::Battle => return Ok(observation),
            // Dismiss text that interrupts the walk; wait out scripted movement.
            Scene::TextOrMenu => {
                observation = driver.run(&press(A, 4, 12))?;
                continue;
            }
            _ => {
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                continue;
            }
        }
        let horizontal = match px.cmp(&x) {
            std::cmp::Ordering::Less => Some(RIGHT),
            std::cmp::Ordering::Greater => Some(LEFT),
            std::cmp::Ordering::Equal => None,
        };
        let vertical = match py.cmp(&y) {
            std::cmp::Ordering::Less => Some(DOWN),
            std::cmp::Ordering::Greater => Some(UP),
            std::cmp::Ordering::Equal => None,
        };
        let mut candidates: Vec<u8> = [vertical, horizontal].into_iter().flatten().collect();
        let sides = if horizontal.is_some() {
            [UP, DOWN]
        } else {
            [LEFT, RIGHT]
        };
        candidates.push(sides[sidestep % 2]);
        let mut moved = false;
        for direction in candidates {
            let next = driver.run(&press(direction, 16, 2))?;
            if position(&next) != Some((current_map, px, py)) || next.scene != Scene::Overworld {
                observation = next;
                moved = true;
                break;
            }
            observation = next;
        }
        if !moved {
            sidestep += 1;
        }
    }
}
