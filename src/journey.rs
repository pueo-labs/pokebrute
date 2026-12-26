//! Yellow co-player travel between Route 1 and Viridian City.
//!
//! The scripted co-player already grinds on Route 1 and heals with Mom. This
//! adds one segment north: Route 1 into Viridian City, the Pokemon Center
//! there, and the way back to Route 1 grass. Walking uses the whole-map
//! planner in `walk`, which is what gets the player around Route 1's ledges.
//! Each hop is chosen from the map the player is on, so a walk can start on
//! any of the three maps. Nothing here enters the gym or the forest.

use crate::{
    Result,
    observation::{BattleKind, Observation, Scene},
    protocol::Segment,
    routine::{self, A, B, BattleOutcome, DOWN, Driver, RIGHT, UP},
    walk::{self, Goal, MapKey},
};
use serde::{Deserialize, Serialize};

pub const VIRIDIAN_CITY: u8 = 0x01;
pub const ROUTE_1: u8 = 0x0c;
pub const VIRIDIAN_POKECENTER: u8 = 0x29;
/// Poke Ball item id in Yellow.
pub const POKE_BALL: u8 = 0x04;

/// The step below the Pokemon Center door in Viridian City. The door is
/// entered by walking up from here.
const CENTER_DOORSTEP: (u8, u8) = (23, 26);
/// Where the player stands to talk to the nurse across the counter.
const NURSE_SPOT: (u8, u8) = (3, 3);
/// The left exit mat of the Pokemon Center. The exit is taken by walking
/// down from here.
const CENTER_MAT: (u8, u8) = (3, 7);

const LEG_BUDGET: u64 = 60_000;
const BATTLE_BUDGET: u64 = 60_000;
const HOP_LIMIT: u32 = 16;
const FLEE_TRIES: u8 = 6;

/// What the co-player does with a wild Pokemon. The task names one before
/// it starts, and that one is used for the whole task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wild {
    /// Fight with the local move policy. This is how the lead gains levels.
    #[default]
    Fight,
    /// Choose RUN. When RUN keeps failing, a walk fights the battle so it
    /// can go on, and a grind stops.
    Flee,
    /// Throw a Poke Ball from the bag, and no other ball. Without one, or
    /// with a full party, the controller goes back before any button.
    Catch,
}

impl Wild {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "fight" => Ok(Wild::Fight),
            "flee" => Ok(Wild::Flee),
            "catch" => Ok(Wild::Catch),
            _ => Err("--wild must be fight, flee, or catch".into()),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Wild::Fight => "fight",
            Wild::Flee => "flee",
            Wild::Catch => "catch",
        }
    }
}

/// Why the co-player gave the controller back in the middle of a walk. The
/// battle or the prompt is left as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handback {
    LeadFainted,
    NewMove,
    NoPokeBalls,
    PartyFull,
    BagUnread,
    BattleUnread,
}

impl Handback {
    pub fn reason(self) -> &'static str {
        match self {
            Handback::LeadFainted => "the lead fainted",
            Handback::NewMove => "a new move is offered",
            Handback::NoPokeBalls => "no Poke Balls for the catch policy",
            Handback::PartyFull => "the party is full for the catch policy",
            Handback::BagUnread => "the bag was not read for the catch policy",
            Handback::BattleUnread => "the battle was not read",
        }
    }
}

/// How a walk ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Walked {
    Arrived(Observation),
    HandedBack(Handback, Observation),
}

fn key(map: u8) -> MapKey {
    (None, map)
}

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

fn describe(observation: &Observation) -> String {
    format!(
        "{:?} at {:?}",
        observation.scene,
        routine::position(observation)
    )
}

/// One button toward RUN on Yellow's battle menu: FIGHT and the party entry
/// above ITEM and RUN. Anything without a cursor is text, advanced with B.
pub fn flee_key(cursor_line: Option<&str>) -> u8 {
    let Some(marked) = cursor_line.and_then(|line| line.split('▶').nth(1)) else {
        return B;
    };
    if marked.starts_with("RUN") {
        A
    } else if marked.starts_with("ITEM") {
        RIGHT
    } else {
        // FIGHT, or the party entry on the top row.
        DOWN
    }
}

/// How many Poke Balls the bag holds, when the bag was read.
pub fn poke_balls(observation: &Observation) -> Option<u8> {
    observation.bag.as_ref().map(|bag| bag.balls_of(POKE_BALL))
}

/// How a flee ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fled {
    /// The battle is over.
    Away,
    /// RUN was confirmed `FLEE_TRIES` times, or the frames ran out, and the
    /// battle is still open on its menu.
    StillInBattle,
    /// The lead has no HP left. Nothing was pressed after that was read.
    LeadFainted,
}

/// Run from a wild battle. The lead's HP is read before every button, and
/// the result of every RUN is seen before another is chosen.
pub fn flee(driver: &mut impl Driver, budget: u64) -> Result<(Observation, Fled)> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut confirmed = 0u8;
    let mut quiet = 0u8;
    loop {
        if observation.scene == Scene::Battle || observation.scene == Scene::Unknown {
            quiet = 0;
        } else {
            // The battle byte clears before its closing text finishes.
            quiet += 1;
            if quiet >= 3 {
                return Ok((routine::settle(driver, 4000)?, Fled::Away));
            }
        }
        if observation.scene == Scene::Battle
            && observation
                .battle
                .as_ref()
                .is_some_and(|battle| battle.player.hp == 0)
        {
            return Ok((observation, Fled::LeadFainted));
        }
        if driver.frames() >= limit {
            return Ok((observation, Fled::StillInBattle));
        }
        let keys = if observation.scene == Scene::Battle {
            flee_key(
                observation
                    .menu
                    .as_ref()
                    .map(|menu| menu.cursor_line.as_str()),
            )
        } else {
            B
        };
        if observation.scene == Scene::Battle && keys == A {
            // Back on RUN: every earlier try has been seen to fail.
            if confirmed >= FLEE_TRIES {
                return Ok((observation, Fled::StillInBattle));
            }
            confirmed += 1;
        }
        observation = driver.run(&press(keys))?;
    }
}

/// Deal with the battle the walk ran into, under the task's wild policy.
/// Returns None when the walk can go on.
fn battle(driver: &mut impl Driver, wild: Wild) -> Result<Option<(Handback, Observation)>> {
    // The battle scene comes up before its record does. B advances the
    // opening text and chooses nothing.
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut waits = 0u32;
    while waits < 80
        && (observation.scene == Scene::Unknown
            || (observation.scene == Scene::Battle && observation.battle.is_none()))
    {
        observation = if observation.scene == Scene::Unknown {
            driver.run(&[Segment { keys: 0, frames: 8 }])?
        } else {
            driver.run(&press(B))?
        };
        waits += 1;
    }
    if observation.scene != Scene::Battle && observation.scene != Scene::Unknown {
        return Ok(None);
    }
    let Some(kind) = observation.battle.as_ref().map(|battle| battle.kind) else {
        // A battle that was not read is not fought on a guess.
        return Ok(Some((Handback::BattleUnread, observation)));
    };
    let is_wild = kind == BattleKind::Wild;
    if is_wild && wild == Wild::Flee {
        match flee(driver, BATTLE_BUDGET)? {
            (_, Fled::Away) => return Ok(None),
            (after, Fled::LeadFainted) => return Ok(Some((Handback::LeadFainted, after))),
            (_, Fled::StillInBattle) => {}
        }
    }
    if is_wild && wild == Wild::Catch {
        let (after, end) = crate::catch::throw(driver, BATTLE_BUDGET)?;
        return Ok(match end {
            crate::catch::End::Caught | crate::catch::End::Gone => None,
            crate::catch::End::NoBalls => Some((Handback::NoPokeBalls, after)),
            crate::catch::End::PartyFull => Some((Handback::PartyFull, after)),
            crate::catch::End::Unreadable => Some((Handback::BagUnread, after)),
            crate::catch::End::Fainted => Some((Handback::LeadFainted, after)),
        });
    }
    let (after, outcome) = routine::fight_with(driver, BATTLE_BUDGET, routine::Returns::TO_PLAYER)?;
    Ok(match outcome {
        BattleOutcome::Won | BattleOutcome::Ended => None,
        BattleOutcome::Lost | BattleOutcome::LeadFainted => Some((Handback::LeadFainted, after)),
        BattleOutcome::NewMove => Some((Handback::NewMove, after)),
    })
}

/// Walk one leg on `map`, dealing with battles and text on the way, until
/// the map changes or the tile is reached.
fn leg(driver: &mut impl Driver, map: u8, goal: Goal, wild: Wild) -> Result<Walked> {
    let limit = driver.frames().saturating_add(LEG_BUDGET);
    loop {
        let observation = walk::walk(driver, key(map), goal, &[], LEG_BUDGET)?;
        if walk::map_key(&observation) != Some(key(map)) || observation.scene == Scene::Overworld {
            return Ok(Walked::Arrived(observation));
        }
        if driver.frames() >= limit {
            return Err(
                format!("Leg to {goal:?} did not finish: {}", describe(&observation)).into(),
            );
        }
        if observation.scene == Scene::Battle {
            if let Some((handback, after)) = battle(driver, wild)? {
                return Ok(Walked::HandedBack(handback, after));
            }
        } else {
            // A sign or a person the walk brushed against. B closes it and
            // answers NO.
            driver.run(&press(B))?;
        }
    }
}

/// Tap a direction until the map changes: through a door or off a mat.
fn through(driver: &mut impl Driver, map: u8, direction: u8) -> Result<Observation> {
    for _ in 0..6 {
        let observation = walk::tap(driver, direction)?;
        if routine::position(&observation).is_some_and(|place| place.0 != map) {
            return routine::settle(driver, 4000);
        }
    }
    let observation = routine::settle(driver, 4000)?;
    if routine::position(&observation).is_some_and(|place| place.0 != map) {
        return Ok(observation);
    }
    Err(format!(
        "The way out of map {map} did not open: {}",
        describe(&observation)
    )
    .into())
}

fn current_map(driver: &mut impl Driver) -> Result<(Observation, u8)> {
    let observation = routine::settle(driver, 4000)?;
    let map = routine::position(&observation)
        .map(|place| place.0)
        .ok_or("The map was not read")?;
    Ok((observation, map))
}

/// Walk from Route 1, or from inside the Viridian Pokemon Center, into
/// Viridian City. Already there is an arrival.
pub fn to_viridian(driver: &mut impl Driver, wild: Wild) -> Result<Walked> {
    for _ in 0..HOP_LIMIT {
        let (observation, map) = current_map(driver)?;
        match map {
            VIRIDIAN_CITY => return Ok(Walked::Arrived(observation)),
            ROUTE_1 => {
                if let Walked::HandedBack(why, at) = leg(driver, ROUTE_1, Goal::Edge(UP), wild)? {
                    return Ok(Walked::HandedBack(why, at));
                }
            }
            VIRIDIAN_POKECENTER => {
                if let Walked::HandedBack(why, at) = leave_center(driver)? {
                    return Ok(Walked::HandedBack(why, at));
                }
            }
            _ => {
                return Err(
                    "Viridian City is reachable only from Route 1 or its Pokemon Center".into(),
                );
            }
        }
    }
    Err("Did not reach Viridian City".into())
}

fn leave_center(driver: &mut impl Driver) -> Result<Walked> {
    let (x, y) = CENTER_MAT;
    if let Walked::HandedBack(why, at) =
        leg(driver, VIRIDIAN_POKECENTER, Goal::Tile(x, y), Wild::Fight)?
    {
        return Ok(Walked::HandedBack(why, at));
    }
    Ok(Walked::Arrived(through(driver, VIRIDIAN_POKECENTER, DOWN)?))
}

fn lead_is_full(observation: &Observation) -> bool {
    observation
        .party
        .as_ref()
        .and_then(|party| party.first())
        .is_some_and(|lead| lead.hp == lead.max_hp)
}

/// Heal at the Viridian Pokemon Center and stop outside its door. Starts on
/// Route 1, in Viridian City, or inside the Center.
pub fn heal_at_center(driver: &mut impl Driver, wild: Wild) -> Result<Walked> {
    for _ in 0..HOP_LIMIT {
        let (_, map) = current_map(driver)?;
        match map {
            ROUTE_1 => {
                if let Walked::HandedBack(why, at) = to_viridian(driver, wild)? {
                    return Ok(Walked::HandedBack(why, at));
                }
            }
            VIRIDIAN_CITY => {
                let (x, y) = CENTER_DOORSTEP;
                if let Walked::HandedBack(why, at) =
                    leg(driver, VIRIDIAN_CITY, Goal::Tile(x, y), wild)?
                {
                    return Ok(Walked::HandedBack(why, at));
                }
                through(driver, VIRIDIAN_CITY, UP)?;
            }
            VIRIDIAN_POKECENTER => {
                let (x, y) = NURSE_SPOT;
                if let Walked::HandedBack(why, at) =
                    leg(driver, VIRIDIAN_POKECENTER, Goal::Tile(x, y), wild)?
                {
                    return Ok(Walked::HandedBack(why, at));
                }
                // Face the counter, then talk. A accepts HEAL, the first
                // choice, and advances the rest.
                walk::tap(driver, UP)?;
                driver.run(&press(A))?;
                let healed = routine::advance_until(driver, 6000, |seen| {
                    seen.scene == Scene::Overworld && lead_is_full(seen)
                })?;
                if routine::position(&healed).map(|place| place.0) != Some(VIRIDIAN_POKECENTER) {
                    return Err("Healing left the Pokemon Center unexpectedly".into());
                }
                return leave_center(driver);
            }
            _ => {
                return Err(
                    "The Viridian Pokemon Center is reachable only from Route 1 or Viridian City"
                        .into(),
                );
            }
        }
    }
    Err("Did not reach the Viridian Pokemon Center".into())
}

/// The nearest grass step on the current map, by straight-line steps.
fn nearest_grass(observation: &Observation) -> Option<(u8, u8)> {
    let (_, x, y) = routine::position(observation)?;
    let area = observation.area.as_ref()?;
    let border = crate::observation::AREA_BORDER as usize;
    let mut best: Option<(u32, (u8, u8))> = None;
    for (row, line) in area.iter().enumerate().skip(border) {
        for (column, mark) in line.bytes().enumerate().skip(border) {
            if mark != b',' {
                continue;
            }
            let (Ok(gx), Ok(gy)) = (u8::try_from(column - border), u8::try_from(row - border))
            else {
                continue;
            };
            if row >= area.len() - border || column >= line.len() - border {
                continue;
            }
            let distance = u32::from(gx.abs_diff(x)) + u32::from(gy.abs_diff(y));
            if best.is_none_or(|(least, _)| distance < least) {
                best = Some((distance, (gx, gy)));
            }
        }
    }
    best.map(|(_, place)| place)
}

/// Walk back to Route 1 and onto its nearest grass. Starts in Viridian
/// City, inside its Pokemon Center, or on Route 1.
pub fn to_route_1_grass(driver: &mut impl Driver, wild: Wild) -> Result<Walked> {
    for _ in 0..HOP_LIMIT {
        let (observation, map) = current_map(driver)?;
        match map {
            ROUTE_1 => {
                let Some((x, y)) = nearest_grass(&observation) else {
                    return Err("Route 1 shows no grass".into());
                };
                return leg(driver, ROUTE_1, Goal::Tile(x, y), wild);
            }
            VIRIDIAN_CITY => {
                if let Walked::HandedBack(why, at) =
                    leg(driver, VIRIDIAN_CITY, Goal::Edge(DOWN), wild)?
                {
                    return Ok(Walked::HandedBack(why, at));
                }
            }
            VIRIDIAN_POKECENTER => {
                if let Walked::HandedBack(why, at) = leave_center(driver)? {
                    return Ok(Walked::HandedBack(why, at));
                }
            }
            _ => return Err("Route 1 grass is reachable only from Viridian City".into()),
        }
    }
    Err("Did not reach Route 1".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Script, battle, mon, overworld};

    #[test]
    fn the_flee_menu_heads_for_run_and_never_confirms_another_entry() {
        assert_eq!(flee_key(Some("▶FIGHT PKMN")), DOWN);
        assert_eq!(flee_key(Some("FIGHT▶PKMN")), DOWN);
        assert_eq!(flee_key(Some("▶ITEM  RUN")), RIGHT);
        assert_eq!(flee_key(Some("ITEM ▶RUN")), A);
        assert_eq!(flee_key(Some("Got away safely!")), B);
        assert_eq!(flee_key(None), B);
        assert!(Wild::parse("flee").is_ok());
        assert!(Wild::parse("knock out").is_err());
        assert_eq!(Wild::default(), Wild::Fight);
    }

    #[test]
    fn a_flee_presses_down_right_and_a_then_waits_for_the_battle_to_end() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let mut script = Script::new(
            [
                battle(&base, wild.clone(), &["▶FIGHT PKMN", " ITEM  RUN"]),
                battle(&base, wild.clone(), &["FIGHT PKMN", "▶ITEM  RUN"]),
                battle(&base, wild.clone(), &["FIGHT PKMN", "ITEM ▶RUN"]),
                battle(&base, wild, &["Got away safely!"]),
            ],
            base.clone(),
        );
        let (after, fled) = flee(&mut script, 10_000).unwrap();
        assert_eq!(fled, Fled::Away);
        assert_eq!(after.scene, Scene::Overworld);
        let chosen: Vec<u8> = script
            .presses
            .iter()
            .copied()
            .filter(|key| *key != B)
            .collect();
        assert_eq!(chosen, vec![DOWN, RIGHT, A]);
    }

    #[test]
    fn a_run_that_keeps_failing_stops_trying() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let stuck = battle(&base, wild, &["FIGHT PKMN", "ITEM ▶RUN"]);
        let mut script = Script::new([stuck.clone()], stuck);
        let (after, fled) = flee(&mut script, 100_000).unwrap();
        assert_eq!(fled, Fled::StillInBattle);
        assert_eq!(after.scene, Scene::Battle);
        assert_eq!(script.presses, vec![A; usize::from(FLEE_TRIES)]);
    }

    #[test]
    fn the_last_run_is_seen_before_the_flee_gives_up() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let on_run = battle(&base, wild.clone(), &["FIGHT PKMN", "ITEM ▶RUN"]);
        let mut frames = vec![on_run; usize::from(FLEE_TRIES)];
        // The sixth RUN works.
        frames.push(battle(&base, wild, &["Got away safely!"]));
        let mut script = Script::new(frames, base);
        let (after, fled) = flee(&mut script, 100_000).unwrap();
        assert_eq!(fled, Fled::Away);
        assert_eq!(after.scene, Scene::Overworld);
    }

    #[test]
    fn a_flee_presses_nothing_once_the_lead_has_fainted() {
        let lead = mon(25, [0x11, 0x11], 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let base = overworld(vec![lead], 0);
        let mut down = battle(&base, wild.clone(), &["PIKACHU", "fainted!"]);
        down.battle.as_mut().unwrap().player.hp = 0;
        let mut script = Script::new(
            [
                battle(&base, wild.clone(), &["FIGHT PKMN", "ITEM ▶RUN"]),
                battle(&base, wild, &["Can't escape!"]),
                down.clone(),
            ],
            down,
        );
        let (after, fled) = flee(&mut script, 100_000).unwrap();
        assert_eq!(fled, Fled::LeadFainted);
        assert_eq!(after.scene, Scene::Battle);
        assert_eq!(script.presses, vec![A, B]);
    }

    #[test]
    fn a_battle_that_is_never_read_is_handed_back_not_fought() {
        let lead = mon(25, [0x11, 0x11], 20);
        let base = overworld(vec![lead], 3);
        let mut unread = base.clone();
        unread.scene = Scene::Battle;
        for wild in [Wild::Fight, Wild::Flee, Wild::Catch] {
            let mut script = Script::new([unread.clone()], unread.clone());
            let (why, left) = battle_handback(&mut script, wild);
            assert_eq!(why, Handback::BattleUnread);
            assert_eq!(left.scene, Scene::Battle);
            assert!(script.presses.iter().all(|key| *key == B), "{wild:?}");
        }
    }

    fn battle_handback(script: &mut Script, wild: Wild) -> (Handback, Observation) {
        super::battle(script, wild).unwrap().unwrap()
    }

    #[test]
    fn the_nearest_grass_is_inside_the_map_not_in_its_border() {
        let border = crate::observation::AREA_BORDER as usize;
        let mut rows = vec!["#".repeat(20 + 2 * border); 12 + 2 * border];
        let mut paint = |x: usize, y: usize, mark: &str| {
            rows[y + border].replace_range(x + border..x + border + 1, mark);
        };
        paint(10, 6, ".");
        paint(12, 6, ",");
        paint(3, 9, ",");
        // Grass in the border belongs to the next map.
        rows[2].replace_range(10 + border..11 + border, ",");
        let mut seen = overworld(vec![mon(25, [0x11, 0x11], 20)], 0);
        seen.area = Some(rows);
        assert_eq!(nearest_grass(&seen), Some((12, 6)));
        seen.area = None;
        assert_eq!(nearest_grass(&seen), None);
    }
}
