//! Local scripted co-play baseline: raise the lead Pokemon to a target level
//! by walking in visible grass, meeting encounters under the task's wild
//! policy, and healing below an HP threshold. The controller goes back to
//! the player when the lead faints, when a move that does not fit is
//! offered, when the battle budget is hit, and when a catch cannot be made.
//! No model or network is used.

use crate::{
    Result, catch,
    journey::{self, Walked, Wild},
    observation::{BattleKind, Observation, Scene},
    protocol::Segment,
    routine::{self, A, BattleOutcome, DOWN, Driver, LEFT, RIGHT, Returns, UP},
};
use serde::{Deserialize, Serialize};
use std::time::Instant;

/// Schema 2 adds the wild policy, catches, and the handback stops.
pub const REPORT_SCHEMA: u32 = 2;
pub const ROUTE_1: u8 = 0x0c;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    pub target_level: u8,
    /// Heal when the lead's HP falls below this percentage of its maximum.
    pub heal_below_percent: u8,
    pub max_battles: u32,
    /// What to do with a wild Pokemon. Stated in the report before the
    /// first step.
    #[serde(default)]
    pub wild: Wild,
}

/// Where the task heals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HealAt {
    /// The Viridian Pokemon Center once the save has visited Viridian City,
    /// and Mom until then.
    #[default]
    Auto,
    Home,
    Center,
}

impl HealAt {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "auto" => Ok(HealAt::Auto),
            "home" => Ok(HealAt::Home),
            "center" => Ok(HealAt::Center),
            _ => Err("--heal-at must be auto, home, or center".into()),
        }
    }
}

/// Viridian City's bit in `Observation::towns_visited`.
const VIRIDIAN_VISITED: u16 = 1 << 1;

/// Whether this heal goes to the Viridian Pokemon Center. Under `Auto` it
/// does once the save has been to Viridian City, or when the player is
/// standing in the city or the Center already. A town flag that was not
/// read is not a visit, so Mom stays the heal.
pub fn heals_at_center(at: HealAt, observation: &Observation) -> bool {
    match at {
        HealAt::Home => false,
        HealAt::Center => true,
        HealAt::Auto => {
            routine::position(observation).is_some_and(|place| {
                place.0 == journey::VIRIDIAN_CITY || place.0 == journey::VIRIDIAN_POKECENTER
            }) || observation
                .towns_visited
                .is_some_and(|towns| towns & VIRIDIAN_VISITED != 0)
        }
    }
}

/// Heal where `at` says and return to Route 1 grass. `Some` is the reason
/// the controller went back on the way, with the game left as it was.
pub fn heal(driver: &mut impl Driver, at: HealAt, wild: Wild) -> Result<Option<String>> {
    let observation = routine::settle(driver, 2000)?;
    let center = heals_at_center(at, &observation);
    if !center {
        return Ok(match heal_at_home(driver)? {
            Walked::Arrived(_) => None,
            Walked::HandedBack(why, _) => Some(why.reason().into()),
        });
    }
    if let Walked::HandedBack(why, _) = journey::heal_at_center(driver, wild)? {
        return Ok(Some(why.reason().into()));
    }
    if let Walked::HandedBack(why, _) = journey::to_route_1_grass(driver, wild)? {
        return Ok(Some(why.reason().into()));
    }
    Ok(None)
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
    /// Battles met while grinding. Battles on a heal trip are not counted
    /// here or in the outcome counts below.
    pub battles: u32,
    pub won: u32,
    pub lost: u32,
    pub ended: u32,
    /// Wild battles left with RUN under the flee policy.
    #[serde(default)]
    pub fled: u32,
    /// Wild Pokemon caught under the catch policy.
    #[serde(default)]
    pub caught: u32,
    /// The wild policy the task stated before it started.
    #[serde(default)]
    pub wild_policy: String,
    pub heals: u32,
    /// Stops that need the user: a blackout, a stall, or missing state.
    pub interventions_needed: u32,
    pub stop_reason: String,
    pub frames: u64,
    pub elapsed_ms: u128,
    pub events: Vec<Event>,
}

impl Report {
    /// Why the controller went back to the player, if it did. The game is
    /// then wherever it stopped, often in an open battle, so nothing may be
    /// pressed after it, not even to save.
    pub fn handback(&self) -> Option<&str> {
        (self.interventions_needed > 0).then_some(self.stop_reason.as_str())
    }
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

/// The observation a trip step arrived with, or the handback passed up.
macro_rules! arrive {
    ($walk:expr) => {
        match $walk {
            Walked::Arrived(observation) => observation,
            back => return Ok(back),
        }
    };
}

/// Fight the battle a trip ran into. `Some` is a handback, with the battle
/// or the prompt left open; it happens only when `returns` asks for it.
/// With `battled_on`, a loss that moves the player off that map is an error.
fn trip_battle(
    driver: &mut impl Driver,
    returns: Returns,
    battled_on: Option<Option<u8>>,
) -> Result<Option<(journey::Handback, Observation)>> {
    let (after, outcome) = routine::fight_with(driver, 60_000, returns)?;
    match outcome {
        BattleOutcome::LeadFainted => Ok(Some((journey::Handback::LeadFainted, after))),
        BattleOutcome::NewMove => Ok(Some((journey::Handback::NewMove, after))),
        BattleOutcome::Lost => {
            if let Some(map) = battled_on {
                blacked_out(driver, map)?;
            }
            Ok(None)
        }
        BattleOutcome::Won | BattleOutcome::Ended => Ok(None),
    }
}

/// Navigate like `routine::navigate_to`, fighting any battle that starts on
/// the way. Bounded by `budget` frames.
pub fn travel(driver: &mut impl Driver, map: u8, x: u8, y: u8, budget: u64) -> Result<Observation> {
    played_through(travel_with(driver, map, x, y, budget, Returns::NEVER)?)
}

/// A trip made with `Returns::NEVER` has no handback.
fn played_through(walked: Walked) -> Result<Observation> {
    match walked {
        Walked::Arrived(observation) => Ok(observation),
        Walked::HandedBack(why, _) => Err(format!("Unexpected stop: {}", why.reason()).into()),
    }
}

fn travel_with(
    driver: &mut impl Driver,
    map: u8,
    x: u8,
    y: u8,
    budget: u64,
    returns: Returns,
) -> Result<Walked> {
    let limit = driver.frames() + budget;
    loop {
        let remaining = limit.saturating_sub(driver.frames());
        if remaining == 0 {
            return Err(format!("Travel to ({x}, {y}) on map {map} ran out of budget").into());
        }
        let observation = routine::navigate_to(driver, map, x, y, remaining)?;
        if observation.scene != Scene::Battle {
            return Ok(Walked::Arrived(observation));
        }
        let battled_on = routine::position(&observation).map(|p| p.0);
        if let Some((why, at)) = trip_battle(driver, returns, Some(battled_on))? {
            return Ok(Walked::HandedBack(why, at));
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
    played_through(leave_map_with(
        driver,
        map,
        direction,
        max_steps,
        Returns::NEVER,
    )?)
}

fn leave_map_with(
    driver: &mut impl Driver,
    map: u8,
    direction: u8,
    max_steps: u32,
    returns: Returns,
) -> Result<Walked> {
    let mut observation = routine::settle(driver, 2000)?;
    for _ in 0..max_steps {
        if routine::position(&observation).is_some_and(|p| p.0 != map) {
            return Ok(Walked::Arrived(routine::settle(driver, 2000)?));
        }
        if observation.scene == Scene::Battle {
            let battled_on = routine::position(&observation).map(|p| p.0);
            if let Some((why, at)) = trip_battle(driver, returns, Some(battled_on))? {
                return Ok(Walked::HandedBack(why, at));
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
/// Route 1. Specific to the early Yellow maps. A fainted lead or a move
/// offer on the way hands the controller back with the game as it is.
pub fn heal_at_home(driver: &mut impl Driver) -> Result<Walked> {
    let returns = Returns::TO_PLAYER;
    let observation = routine::settle(driver, 2000)?;
    if routine::position(&observation).is_some_and(|p| p.0 == ROUTE_1) {
        arrive!(travel_with(driver, ROUTE_1, 10, 35, 20_000, returns)?);
        arrive!(leave_map_with(driver, ROUTE_1, DOWN, 8, returns)?);
    }
    arrive!(travel_with(
        driver,
        routine::PALLET_TOWN,
        5,
        5,
        20_000,
        returns
    )?);
    // Mom sits at (5, 4) facing the table on her left; talk to her from below.
    arrive!(travel_with(
        driver,
        routine::REDS_HOUSE_1F,
        5,
        5,
        8000,
        returns
    )?);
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
    to_route_1_with(driver, returns)
}

/// Walk from Red's house, Oak's lab, or Pallet Town onto Route 1, fighting
/// any battle on the way to its end (the rival challenges when leaving the
/// lab).
pub fn to_route_1(driver: &mut impl Driver) -> Result<Observation> {
    played_through(to_route_1_with(driver, Returns::NEVER)?)
}

fn to_route_1_with(driver: &mut impl Driver, returns: Returns) -> Result<Walked> {
    for _ in 0..12 {
        let observation = routine::settle(driver, 2000)?;
        if observation.scene == Scene::Battle {
            if let Some((why, at)) = trip_battle(driver, returns, None)? {
                return Ok(Walked::HandedBack(why, at));
            }
            continue;
        }
        let Some((map, _, _)) = routine::position(&observation) else {
            driver.run(&[Segment {
                keys: 0,
                frames: 16,
            }])?;
            continue;
        };
        match map {
            ROUTE_1 => return Ok(Walked::Arrived(observation)),
            routine::REDS_HOUSE_2F => {
                arrive!(travel_with(driver, map, 7, 1, 8000, returns)?);
            }
            routine::REDS_HOUSE_1F => {
                arrive!(travel_with(driver, map, 3, 8, 8000, returns)?);
            }
            routine::OAKS_LAB => {
                arrive!(travel_with(driver, map, 5, 12, 20_000, returns)?);
            }
            routine::PALLET_TOWN => {
                arrive!(travel_with(driver, map, 10, 0, 20_000, returns)?);
                arrive!(leave_map_with(driver, map, UP, 4, returns)?);
            }
            _ => {
                return Err(
                    "Route 1 is reachable only from Pallet Town, Red's house, or Oak's lab".into(),
                );
            }
        }
    }
    Err("Did not reach Route 1".into())
}

/// Grind until the goal is met or the task needs the user. `heal` restores
/// the party and returns to a place with grass in view, or says why it gave
/// the controller back. `notify` sees the report after every new event, so
/// a window can show progress as it happens. The first event states the
/// wild policy.
pub fn grind<D: Driver>(
    driver: &mut D,
    goal: Goal,
    mut heal: impl FnMut(&mut D) -> Result<Option<String>>,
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
        fled: 0,
        caught: 0,
        wild_policy: goal.wild.label().into(),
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
    event(
        &mut report,
        observation.frame,
        "policy",
        format!("Wild Pokemon: {}", goal.wild.label()),
    );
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
                let is_wild = observation
                    .battle
                    .as_ref()
                    .is_some_and(|battle| battle.kind == BattleKind::Wild);
                if observation.battle.is_none() {
                    // The scene comes up before the record. B advances the
                    // opening text and chooses nothing.
                    observation = driver.run(&[
                        Segment {
                            keys: routine::B,
                            frames: 4,
                        },
                        Segment {
                            keys: 0,
                            frames: 12,
                        },
                    ])?;
                    continue;
                }
                let named = opponent.clone().unwrap_or_else(|| " a battle".into());
                if is_wild && goal.wild == Wild::Flee {
                    let (after, fled) = journey::flee(driver, 60_000)?;
                    report.battles += 1;
                    match fled {
                        journey::Fled::Away => {}
                        journey::Fled::StillInBattle => {
                            report.interventions_needed += 1;
                            event(
                                &mut report,
                                after.frame,
                                "stop",
                                format!("Could not run{named}"),
                            );
                            break "could not run from a wild battle".into();
                        }
                        journey::Fled::LeadFainted => {
                            report.lost += 1;
                            report.interventions_needed += 1;
                            let why = journey::Handback::LeadFainted.reason();
                            event(&mut report, after.frame, "stop", format!("{why}{named}"));
                            break why.into();
                        }
                    }
                    report.fled += 1;
                    event(&mut report, after.frame, "battle", format!("Ran{named}"));
                    observation = after;
                    continue;
                }
                if is_wild && goal.wild == Wild::Catch {
                    let (after, end) = catch::throw(driver, 60_000)?;
                    report.battles += 1;
                    let stop = match end {
                        catch::End::Caught => {
                            report.caught += 1;
                            event(&mut report, after.frame, "battle", format!("Caught{named}"));
                            None
                        }
                        catch::End::Gone => {
                            report.ended += 1;
                            event(&mut report, after.frame, "battle", format!("Ended{named}"));
                            None
                        }
                        catch::End::NoBalls => Some(journey::Handback::NoPokeBalls),
                        catch::End::PartyFull => Some(journey::Handback::PartyFull),
                        catch::End::Unreadable => Some(journey::Handback::BagUnread),
                        catch::End::Fainted => Some(journey::Handback::LeadFainted),
                    };
                    if let Some(why) = stop {
                        report.interventions_needed += 1;
                        event(&mut report, after.frame, "stop", why.reason().into());
                        break why.reason().into();
                    }
                    observation = after;
                    continue;
                }
                let (after, outcome) = routine::fight_with(driver, 60_000, Returns::TO_PLAYER)?;
                report.battles += 1;
                if let Some((after_level, _, _)) = lead(&after) {
                    report.end_level = after_level;
                }
                // Both leave the game where it is: the faint text or the
                // move offer is still on screen for the player.
                if outcome == BattleOutcome::LeadFainted {
                    report.lost += 1;
                    report.interventions_needed += 1;
                    let why = journey::Handback::LeadFainted.reason();
                    event(&mut report, after.frame, "stop", format!("{why}{named}"));
                    break why.into();
                }
                if outcome == BattleOutcome::NewMove {
                    // A wild Pokemon is down by the time a move is offered.
                    // A trainer may have more, so that battle is not a win.
                    if is_wild {
                        report.won += 1;
                    }
                    report.interventions_needed += 1;
                    let why = journey::Handback::NewMove.reason();
                    event(&mut report, after.frame, "stop", format!("{why}{named}"));
                    break why.into();
                }
                match outcome {
                    BattleOutcome::Won => report.won += 1,
                    BattleOutcome::Lost => report.lost += 1,
                    _ => report.ended += 1,
                }
                event(
                    &mut report,
                    after.frame,
                    "battle",
                    format!("{outcome:?}{named}"),
                );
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
                if let Some(why) = heal(driver)? {
                    report.interventions_needed += 1;
                    event(&mut report, observation.frame, "stop", why.clone());
                    break why;
                }
                report.heals += 1;
                observation = routine::settle(driver, 2000)?;
                event(
                    &mut report,
                    observation.frame,
                    "heal",
                    lead(&observation).map_or("HP not read".into(), |(_, hp, max)| {
                        format!("HP {hp}/{max}")
                    }),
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
    use crate::testkit::{Script, battle, mon, overworld};

    fn goal(wild: Wild) -> Goal {
        Goal {
            target_level: 50,
            heal_below_percent: 40,
            max_battles: 10,
            wild,
        }
    }

    fn no_heal(_: &mut Script) -> Result<Option<String>> {
        Ok(None)
    }

    #[test]
    fn the_task_states_its_wild_policy_before_the_first_step() {
        let base = overworld(vec![mon(25, [0x11, 0x11], 20)], 0);
        let mut script = Script::new([], base);
        let mut limited = goal(Wild::Flee);
        limited.max_battles = 0;
        let report = grind(&mut script, limited, no_heal, 100_000, |_| {}).unwrap();
        assert_eq!(report.schema_version, 2);
        assert_eq!(report.wild_policy, "flee");
        assert_eq!(report.events[0].kind, "policy");
        assert_eq!(report.events[0].detail, "Wild Pokemon: flee");
        assert_eq!(report.stop_reason, "battle budget exhausted");
        assert_eq!(report.handback(), None);
        assert!(script.presses.is_empty());
    }

    #[test]
    fn a_fainted_lead_and_a_move_offer_give_the_controller_back() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let mut down = battle(&base, wild.clone(), &["PIKACHU", "fainted!"]);
        down.battle.as_mut().unwrap().player.hp = 0;
        let mut script = Script::new([], down);
        let report = grind(&mut script, goal(Wild::Fight), no_heal, 100_000, |_| {}).unwrap();
        assert_eq!(report.stop_reason, "the lead fainted");
        assert_eq!(report.handback(), Some("the lead fainted"));
        assert_eq!(report.interventions_needed, 1);
        assert_eq!(report.lost, 1);
        // Nothing was pressed: the faint text is still up for the player.
        assert!(script.presses.is_empty());

        let offer = battle(
            &base,
            wild,
            &["PIKACHU is", "trying to learn", "QUICK ATTACK!"],
        );
        let mut script = Script::new([], offer);
        let report = grind(&mut script, goal(Wild::Fight), no_heal, 100_000, |_| {}).unwrap();
        assert_eq!(report.stop_reason, "a new move is offered");
        assert_eq!(report.interventions_needed, 1);
        assert!(script.presses.is_empty());
    }

    #[test]
    fn the_catch_policy_gives_the_controller_back_without_a_ball() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let open = battle(&base, wild, &["FIGHT PKMN", "▶ITEM  RUN"]);
        let mut script = Script::new([], open);
        let report = grind(&mut script, goal(Wild::Catch), no_heal, 100_000, |_| {}).unwrap();
        assert_eq!(report.stop_reason, "no Poke Balls for the catch policy");
        assert_eq!(report.caught, 0);
        assert_eq!(report.interventions_needed, 1);
        assert!(script.presses.is_empty());
    }

    #[test]
    fn the_flee_policy_runs_and_counts_it_as_fled_not_won() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let mut base = overworld(vec![lead], 0);
        base.map_view = None;
        let mut limited = goal(Wild::Flee);
        limited.max_battles = 1;
        let mut script = Script::new(
            [
                base.clone(),
                base.clone(),
                base.clone(),
                battle(&base, wild.clone(), &["FIGHT PKMN", "ITEM ▶RUN"]),
                battle(&base, wild.clone(), &["FIGHT PKMN", "ITEM ▶RUN"]),
                battle(&base, wild, &["Got away safely!"]),
            ],
            base.clone(),
        );
        let report = grind(&mut script, limited, no_heal, 100_000, |_| {}).unwrap();
        assert_eq!(report.stop_reason, "battle budget exhausted");
        assert_eq!((report.fled, report.won, report.battles), (1, 0, 1));
        assert!(script.presses.contains(&A));
    }

    #[test]
    fn a_heal_that_hands_back_stops_the_task_with_its_reason() {
        let mut hurt = mon(25, [0x11, 0x11], 20);
        hurt.hp = 2;
        let base = overworld(vec![hurt], 0);
        let mut script = Script::new([], base);
        let report = grind(
            &mut script,
            goal(Wild::Fight),
            |_| Ok(Some("the lead fainted".into())),
            100_000,
            |_| {},
        )
        .unwrap();
        assert_eq!(report.stop_reason, "the lead fainted");
        assert_eq!(report.heals, 0);
        assert_eq!(report.interventions_needed, 1);
    }

    #[test]
    fn a_heal_reports_the_hp_from_before_and_after_it() {
        let mut hurt = mon(25, [0x11, 0x11], 20);
        hurt.hp = 2;
        let mut well = hurt.clone();
        well.hp = well.max_hp;
        let max = well.max_hp;
        let mut script = Script::new(
            // The first look waits for three that agree.
            vec![overworld(vec![hurt], 0); 3],
            overworld(vec![well], 0),
        );
        let report = grind(&mut script, goal(Wild::Fight), |_| Ok(None), 2_000, |_| {}).unwrap();
        let said = |kind| {
            let event = report.events.iter().find(|event| event.kind == kind);
            event.unwrap().detail.clone()
        };
        assert_eq!(said("healing"), format!("HP 2/{max}"));
        assert_eq!(said("heal"), format!("HP {max}/{max}"));
        assert_eq!(report.heals, 1);
    }

    #[test]
    fn auto_heals_with_mom_until_the_save_has_been_to_viridian() {
        assert!(HealAt::parse("auto").is_ok());
        assert!(HealAt::parse("gym").is_err());
        assert_eq!(HealAt::default(), HealAt::Auto);
        let mut seen = overworld(vec![mon(25, [0x11, 0x11], 20)], 0);
        // Pallet Town only.
        seen.towns_visited = Some(0b01);
        assert!(!heals_at_center(HealAt::Auto, &seen));
        assert!(heals_at_center(HealAt::Center, &seen));
        // Pallet Town and Viridian City.
        seen.towns_visited = Some(0b11);
        assert!(heals_at_center(HealAt::Auto, &seen));
        assert!(!heals_at_center(HealAt::Home, &seen));
        // An unread flag is not a visit.
        seen.towns_visited = None;
        assert!(!heals_at_center(HealAt::Auto, &seen));
        // Standing in the city is a visit even before the flag is read.
        seen.location.as_mut().unwrap().map_id = journey::VIRIDIAN_CITY;
        assert!(heals_at_center(HealAt::Auto, &seen));
    }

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
