//! Local scripted co-play baseline: raise the lead Pokemon to a target level
//! by walking in visible grass, fighting encounters with the local battle
//! policy, and healing below an HP threshold. No model or network is used.

use crate::{
    Result,
    observation::{Observation, Scene},
    protocol::Segment,
    routine::{self, A, BattleOutcome, DOWN, Driver, LEFT, RIGHT, UP},
};
use serde::{Deserialize, Serialize};
use std::time::Instant;

pub const REPORT_SCHEMA: u32 = 1;
pub const ROUTE_1: u8 = 0x0c;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub target_level: u8,
    /// Heal when the lead's HP falls below this percentage of its maximum.
    pub heal_below_percent: u8,
    pub max_battles: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub frame: u64,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub schema_version: u32,
    pub policy: String,
    pub goal: Goal,
    pub start_level: u8,
    pub end_level: u8,
    pub battles: u32,
    pub won: u32,
    pub lost: u32,
    pub ended: u32,
    pub heals: u32,
    /// Stops that need the user: a blackout, a stall, or missing state.
    pub interventions_needed: u32,
    pub stop_reason: String,
    pub frames: u64,
    pub elapsed_ms: u128,
    pub events: Vec<Event>,
}

/// Direction toward grass in the map view: an adjacent grass step if there is
/// one (pacing), otherwise the first step toward the nearest visible grass.
pub fn grass_direction(view: &[String]) -> Option<u8> {
    let rows: Vec<&[u8]> = view.iter().map(|row| row.as_bytes()).collect();
    let cell = |x: i32, y: i32| {
        rows.get(y as usize)
            .and_then(|row| row.get(x as usize))
            .copied()
            .filter(|_| x >= 0 && y >= 0)
    };
    for (dx, dy, key) in [(0, -1, UP), (0, 1, DOWN), (-1, 0, LEFT), (1, 0, RIGHT)] {
        if cell(4 + dx, 4 + dy) == Some(b',') {
            return Some(key);
        }
    }
    let nearest = rows
        .iter()
        .enumerate()
        .flat_map(|(y, row)| {
            row.iter()
                .enumerate()
                .filter(|(_, tile)| **tile == b',')
                .map(move |(x, _)| (x as i32, y as i32))
        })
        .min_by_key(|(x, y)| (x - 4).abs() + (y - 4).abs())?;
    routine::plan_step(view, nearest)
}

fn lead(observation: &Observation) -> Option<(u8, u16, u16)> {
    let lead = observation.party.as_ref()?.first()?;
    Some((lead.level, lead.hp, lead.max_hp))
}

/// Navigate like `routine::navigate_to`, fighting any battle that starts on
/// the way. Bounded by `budget` frames.
pub fn travel(driver: &mut impl Driver, map: u8, x: u8, y: u8, budget: u64) -> Result<Observation> {
    let limit = driver.frames() + budget;
    loop {
        let remaining = limit.saturating_sub(driver.frames());
        if remaining == 0 {
            return Err(format!("Travel to ({x}, {y}) on map {map} ran out of budget").into());
        }
        let observation = routine::navigate_to(driver, map, x, y, remaining)?;
        if observation.scene != Scene::Battle {
            return Ok(observation);
        }
        let battled_on = routine::position(&observation).map(|p| p.0);
        let (_, outcome) = routine::fight(driver, 60_000)?;
        if outcome == BattleOutcome::Lost {
            blacked_out(driver, battled_on)?;
        }
    }
}

/// After a lost battle, fail if the game warped the player to heal (a
/// blackout). Some scripted battles, such as Yellow's first rival battle,
/// continue on the same map after a loss.
fn blacked_out(driver: &mut impl Driver, battled_on: Option<u8>) -> Result<Observation> {
    let after = routine::settle(driver, 4000)?;
    if routine::position(&after).map(|p| p.0) != battled_on {
        return Err("The party blacked out while traveling".into());
    }
    Ok(after)
}

/// Step in `direction` until the player leaves `map` (an edge or a door),
/// fighting any battle on the way. Fails after `max_steps` steps.
pub fn leave_map(
    driver: &mut impl Driver,
    map: u8,
    direction: u8,
    max_steps: u32,
) -> Result<Observation> {
    let mut observation = routine::settle(driver, 2000)?;
    for _ in 0..max_steps {
        if routine::position(&observation).is_some_and(|p| p.0 != map) {
            return routine::settle(driver, 2000);
        }
        if observation.scene == Scene::Battle {
            let battled_on = routine::position(&observation).map(|p| p.0);
            let (_, outcome) = routine::fight(driver, 60_000)?;
            if outcome == BattleOutcome::Lost {
                observation = blacked_out(driver, battled_on)?;
                continue;
            }
            observation = routine::settle(driver, 2000)?;
            continue;
        }
        observation = driver.run(&[
            Segment {
                keys: direction,
                frames: 16,
            },
            Segment { keys: 0, frames: 2 },
        ])?;
    }
    Err(format!("Could not leave map {map} within {max_steps} steps").into())
}

/// Heal with Mom in Red's house from Route 1 or Pallet Town, then return to
/// Route 1. Specific to the early Yellow maps.
pub fn heal_at_home(driver: &mut impl Driver) -> Result<()> {
    let observation = routine::settle(driver, 2000)?;
    if routine::position(&observation).is_some_and(|p| p.0 == ROUTE_1) {
        travel(driver, ROUTE_1, 10, 35, 20_000)?;
        leave_map(driver, ROUTE_1, DOWN, 8)?;
    }
    travel(driver, routine::PALLET_TOWN, 5, 5, 20_000)?;
    // Mom sits at (5, 4) facing the table on her left; talk to her from below.
    travel(driver, routine::REDS_HOUSE_1F, 5, 5, 8000)?;
    driver.run(&[
        Segment {
            keys: UP,
            frames: 3,
        },
        Segment { keys: 0, frames: 8 },
    ])?;
    driver.run(&[
        Segment { keys: A, frames: 4 },
        Segment {
            keys: 0,
            frames: 16,
        },
    ])?;
    let healed = routine::advance_until(driver, 3000, |o| {
        o.scene == Scene::Overworld && lead(o).is_some_and(|(_, hp, max)| hp == max)
    })?;
    if routine::position(&healed).map(|p| p.0) != Some(routine::REDS_HOUSE_1F) {
        return Err("Healing left the house unexpectedly".into());
    }
    to_route_1(driver).map(|_| ())
}

/// Walk from Red's house, Oak's lab, or Pallet Town onto Route 1, fighting
/// any battle on the way (the rival challenges when leaving the lab).
pub fn to_route_1(driver: &mut impl Driver) -> Result<Observation> {
    for _ in 0..12 {
        let observation = routine::settle(driver, 2000)?;
        if observation.scene == Scene::Battle {
            routine::fight(driver, 60_000)?;
            continue;
        }
        let Some((map, _, _)) = routine::position(&observation) else {
            driver.run(&[Segment {
                keys: 0,
                frames: 16,
            }])?;
            continue;
        };
        let arrived = match map {
            ROUTE_1 => return Ok(observation),
            routine::REDS_HOUSE_2F => travel(driver, map, 7, 1, 8000)?,
            routine::REDS_HOUSE_1F => travel(driver, map, 3, 8, 8000)?,
            routine::OAKS_LAB => travel(driver, map, 5, 12, 20_000)?,
            routine::PALLET_TOWN => {
                travel(driver, map, 10, 0, 20_000)?;
                leave_map(driver, map, UP, 4)?
            }
            _ => {
                return Err(
                    "Route 1 is reachable only from Pallet Town, Red's house, or Oak's lab".into(),
                );
            }
        };
        if arrived.scene == Scene::Battle {
            routine::fight(driver, 60_000)?;
        }
    }
    Err("Did not reach Route 1".into())
}

/// Grind until the goal is met or the task needs the user. `heal` restores
/// the party and returns to a place with grass in view. `notify` sees the
/// report after every new event, so a window can show progress as it happens.
pub fn grind<D: Driver>(
    driver: &mut D,
    goal: Goal,
    mut heal: impl FnMut(&mut D) -> Result<()>,
    budget: u64,
    mut notify: impl FnMut(&Report),
) -> Result<Report> {
    let started = Instant::now();
    let start_frames = driver.frames();
    let limit = start_frames + budget;
    let mut observation = routine::settle(driver, 2000)?;
    let (start_level, _, _) = lead(&observation).ok_or("The party lead is unknown")?;
    let mut report = Report {
        schema_version: REPORT_SCHEMA,
        policy: "scripted".into(),
        goal,
        start_level,
        end_level: start_level,
        battles: 0,
        won: 0,
        lost: 0,
        ended: 0,
        heals: 0,
        interventions_needed: 0,
        stop_reason: String::new(),
        frames: 0,
        elapsed_ms: 0,
        events: Vec::new(),
    };
    let mut event = |report: &mut Report, frame: u64, kind: &str, detail: String| {
        report.events.push(Event {
            frame,
            kind: kind.into(),
            detail,
        });
        notify(report);
    };
    let mut blind = 0;
    report.stop_reason = loop {
        if driver.frames() >= limit {
            report.interventions_needed += 1;
            break "frame budget exhausted".into();
        }
        let Some((level, hp, max_hp)) = lead(&observation) else {
            // Party structures change during some transitions; look again.
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        report.end_level = level;
        if level >= goal.target_level {
            break "target level reached".into();
        }
        if report.battles >= goal.max_battles {
            break "battle budget exhausted".into();
        }
        match observation.scene {
            Scene::Battle => {
                let opponent = observation.battle.as_ref().map(|battle| {
                    let kind = match battle.kind {
                        crate::observation::BattleKind::Wild => "wild ",
                        crate::observation::BattleKind::Trainer => "trainer's ",
                    };
                    format!(
                        " against a {kind}{} Lv {}",
                        battle.opponent.species.as_deref().unwrap_or("Pokemon"),
                        battle.opponent.level
                    )
                });
                let (after, outcome) = routine::fight(driver, 60_000)?;
                report.battles += 1;
                let detail = match opponent {
                    Some(opponent) => format!("{outcome:?}{opponent}"),
                    None => format!("{outcome:?} a battle"),
                };
                match outcome {
                    BattleOutcome::Won => report.won += 1,
                    BattleOutcome::Lost => report.lost += 1,
                    BattleOutcome::Ended => report.ended += 1,
                }
                event(&mut report, after.frame, "battle", detail);
                if let Some((after_level, _, _)) = lead(&after)
                    && after_level > level
                {
                    event(
                        &mut report,
                        after.frame,
                        "level",
                        format!("{level} -> {after_level}"),
                    );
                }
                if outcome == BattleOutcome::Lost {
                    report.interventions_needed += 1;
                    break "the party blacked out".into();
                }
                observation = after;
            }
            Scene::Overworld
                if u32::from(hp) * 100 < u32::from(max_hp) * u32::from(goal.heal_below_percent) =>
            {
                event(
                    &mut report,
                    observation.frame,
                    "healing",
                    format!("HP {hp}/{max_hp}"),
                );
                heal(driver)?;
                report.heals += 1;
                observation = routine::settle(driver, 2000)?;
                event(
                    &mut report,
                    observation.frame,
                    "heal",
                    format!("HP {hp}/{max_hp}"),
                );
            }
            Scene::Overworld => {
                let Some(direction) = observation.map_view.as_deref().and_then(grass_direction)
                else {
                    // The screen can still be redrawing after a battle or warp.
                    blind += 1;
                    if blind < 8 {
                        observation = driver.run(&[Segment {
                            keys: 0,
                            frames: 30,
                        }])?;
                        continue;
                    }
                    report.interventions_needed += 1;
                    let view = observation.map_view.clone().unwrap_or_default().join("/");
                    event(
                        &mut report,
                        observation.frame,
                        "stop",
                        format!("view {view}"),
                    );
                    break "no grass in view".into();
                };
                blind = 0;
                observation = driver.run(&[
                    Segment {
                        keys: direction,
                        frames: 16,
                    },
                    Segment { keys: 0, frames: 2 },
                ])?;
            }
            Scene::TextOrMenu => {
                observation = driver.run(&[
                    Segment { keys: A, frames: 4 },
                    Segment {
                        keys: 0,
                        frames: 12,
                    },
                ])?;
            }
            _ => observation = driver.run(&[Segment { keys: 0, frames: 8 }])?,
        }
    };
    report.frames = driver.frames() - start_frames;
    report.elapsed_ms = started.elapsed().as_millis();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grass_direction_paces_in_grass_and_seeks_the_nearest_patch() {
        let view = |rows: &[&str]| rows.iter().map(|row| (*row).to_owned()).collect::<Vec<_>>();
        let beside = view(&[
            "..........",
            "..........",
            "..........",
            "..........",
            "....@,....",
            "..........",
            "..........",
            "..........",
            "..........",
        ]);
        assert_eq!(grass_direction(&beside), Some(RIGHT));
        let away = view(&[
            "..........",
            ",,........",
            "..........",
            "..........",
            "....@.....",
            "..........",
            "..........",
            "..........",
            "..........",
        ]);
        assert!(matches!(grass_direction(&away), Some(UP) | Some(LEFT)));
        let none = view(&[
            "..........",
            "..........",
            "..........",
            "..........",
            "....@.....",
            "..........",
            "..........",
            "..........",
            "..........",
        ]);
        assert_eq!(grass_direction(&none), None);
    }
}
