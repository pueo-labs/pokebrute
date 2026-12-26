//! The Crystal errand that ends with Poke Balls in the bag.
//!
//! English Crystal 1.1 sells and gives no Poke Ball until the Mystery Egg has
//! been carried from Mr. Pokemon's house on Route 30 back to Elm. This plays
//! that errand with buttons: west along Route 29, north through Cherrygrove
//! City, up Route 30, the scene in the house, the rival in Cherrygrove on the
//! way back, the officer and Elm in the lab, and the aide's five Poke Balls at
//! the door. It writes nothing to memory. Map coordinates are pret's at the
//! tables pin (`maps/*.asm`).

use crate::{
    Result,
    game::Game,
    observation::{BattleKind, Observation, Scene},
    protocol::Segment,
    road::{self, Stage, Trip, Went, arrive, hopped},
    routine::{self, A, B, DOWN, Driver, LEFT, RIGHT, START, UP},
    walk::{self, Goal, MapKey},
};

/// pret `POKE_BALL` in `constants/item_constants.asm`.
pub const POKE_BALL: u8 = 0x05;

const JOHTO: Option<u8> = Some(24);
const CHERRYGROVE: Option<u8> = Some(26);
const ROUTE_29: MapKey = (JOHTO, 3);
const NEW_BARK_TOWN: MapKey = (JOHTO, 4);
const ELMS_LAB: MapKey = (JOHTO, 5);
const ROUTE_30: MapKey = (CHERRYGROVE, 1);
const CHERRYGROVE_CITY: MapKey = (CHERRYGROVE, 3);
const MR_POKEMONS_HOUSE: MapKey = (CHERRYGROVE, 10);

const PLAYERS_HOUSE_1F: MapKey = (JOHTO, 6);
const PLAYERS_HOUSE_2F: MapKey = (JOHTO, 7);

/// pret `MYSTERY_EGG` in `constants/item_constants.asm`.
const MYSTERY_EGG: u8 = 0x45;
/// Hops before the errand gives up. The straight errand is eleven.
const HOP_LIMIT: u32 = 48;
/// Below this share of its HP, the lead runs from a wild battle, unless the
/// road's settings ask for less.
pub(crate) const FLEE_BELOW_PERCENT: u8 = 40;
/// RUN attempts in one battle before the lead fights instead.
const FLEE_TRIES: u8 = 3;

/// Bug Catcher Don stands at (1, 7) on Route 30 and looks three steps south.
const ROUTE_30_AVOID: &[(u8, u8)] = &[(1, 8), (1, 9), (1, 10)];

/// One leg may cross a whole route with battles on the way.
const LEG_BUDGET: u64 = 120_000;
/// The scene in Mr. Pokemon's house, with Oak, is the longest text.
pub(crate) const SCENE_BUDGET: u64 = 80_000;

pub(crate) fn press(keys: u8) -> [Segment; 2] {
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

pub(crate) fn shows(observation: &Observation, needle: &str) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains(needle)))
}

pub(crate) fn describe(observation: &Observation) -> String {
    format!(
        "{:?} at {:?} text {:?}",
        observation.scene,
        observation.location.as_ref().map(|location| (
            location.map.clone(),
            location.x,
            location.y
        )),
        observation.screen_text.as_ref().map(|lines| lines
            .iter()
            .map(|line| line.trim())
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" / "))
    )
}

/// How many Poke Balls the bag holds, when the bag was read.
pub fn poke_balls(observation: &Observation) -> Option<u8> {
    observation.bag.as_ref().map(|bag| bag.balls_of(POKE_BALL))
}

fn holds_egg(observation: &Observation) -> Option<bool> {
    observation
        .bag
        .as_ref()
        .map(|bag| bag.has_key_item(MYSTERY_EGG))
}

fn lead_is_low(observation: &Observation, percent: u8) -> bool {
    observation.battle.as_ref().is_some_and(|battle| {
        battle.kind == BattleKind::Wild
            && u32::from(battle.player.hp) * 100
                < u32::from(battle.player.max_hp) * u32::from(percent)
    })
}

/// Run from a wild battle with the RUN entry. Returns once the battle is
/// over, or once RUN has been refused `FLEE_TRIES` times.
fn flee(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut confirmed = 0u8;
    while observation.scene == Scene::Battle || observation.scene == Scene::Unknown {
        if driver.frames() >= limit || confirmed >= FLEE_TRIES {
            break;
        }
        let cursor = observation
            .menu
            .as_ref()
            .map(|menu| menu.cursor_line.as_str());
        let keys = match crate::hunt::flee_menu(cursor) {
            crate::hunt::MenuMove::Down => DOWN,
            crate::hunt::MenuMove::Right => RIGHT,
            crate::hunt::MenuMove::Confirm => {
                confirmed += 1;
                A
            }
            crate::hunt::MenuMove::Advance => B,
        };
        observation = driver.run(&press(keys))?;
    }
    Ok(observation)
}

/// Clear whatever stands between the player and free movement.
///
/// A battle is fought with the local move policy, except that a lead low on
/// HP runs from a wild Pokemon first. The naming keyboard is left
/// with START and A, which keeps the game's default name. Every other text is
/// advanced with B, which also answers NO to a question. Returns on the
/// overworld.
pub(crate) fn clear(driver: &mut impl Driver, budget: u64) -> Result<Observation> {
    clear_answering(driver, budget, &[])
}

/// `clear`, answering YES to a question whose own words are on screen. Each
/// entry of `questions` is a phrase of one question. That is how the road
/// accepts a heal, an egg, and a rod. Every other question still gets NO.
pub(crate) fn clear_answering(
    driver: &mut impl Driver,
    budget: u64,
    questions: &[&str],
) -> Result<Observation> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    let mut quiet = 0u8;
    loop {
        if observation.scene == Scene::Overworld && observation.location.is_some() {
            // A script can pause between two of its steps. Two quiet samples
            // in a row mean the player really has the controls.
            quiet += 1;
            if quiet >= 2 {
                return Ok(observation);
            }
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        quiet = 0;
        if driver.frames() >= limit {
            return Err(format!("Text did not end: {}", describe(&observation)).into());
        }
        if observation.scene == Scene::Battle {
            // The rival in Cherrygrove may win: the game heals the party
            // and the story goes on. A blackout moves the player instead,
            // and the caller's map check reports that.
            let wild = match observation.battle.as_ref() {
                Some(battle) if battle.kind == BattleKind::Wild => Some(battle.opponent.shiny),
                Some(_) => None,
                None => Some(None),
            };
            match wild {
                // This walk does not catch, so it cannot keep a shiny. It
                // must not knock one out or run from it either.
                Some(Some(true)) => {
                    return Err(format!(
                        "A shiny wild Pokemon appeared on the way. The battle is open and \
                         no button was pressed for it: {}",
                        describe(&observation)
                    )
                    .into());
                }
                // A trainer's first Pokemon is not in the battle record
                // until it is sent out, and after a fresh boot that record
                // is empty. The trainer's own line says which battle this
                // is, and a trainer's Pokemon cannot be caught.
                Some(None) if shows(&observation, "wants to battle!") => {
                    observation = driver.run(&press(A))?;
                    continue;
                }
                // Not read yet. Wait instead of pressing a button blind.
                Some(None) => {
                    observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                    continue;
                }
                Some(Some(false)) | None => {}
            }
            let left = limit.saturating_sub(driver.frames());
            if lead_is_low(&observation, driver.flee_below_percent()) {
                observation = flee(driver, left)?;
                if observation.scene != Scene::Battle {
                    continue;
                }
            }
            let left = limit.saturating_sub(driver.frames());
            observation = routine::fight(driver, left)?.0;
            continue;
        }
        if observation.scene == Scene::OutsideMap
            || observation.scene == Scene::Unknown
            || observation.location.is_none()
        {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        observation = if naming_screen(&observation) {
            driver.run(&[press(START), press(A)].concat())?
        } else if yes_marked(&observation) && asked(&observation, questions) {
            driver.run(&press(A))?
        } else {
            driver.run(&press(B))?
        };
    }
}

/// One of these questions is on screen. A phrase may span two rows, so
/// the rows are joined with their spaces collapsed.
fn asked(observation: &Observation, questions: &[&str]) -> bool {
    let text = observation
        .screen_text
        .as_ref()
        .map(|rows| {
            rows.iter()
                .flat_map(|row| row.split_whitespace())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    questions.iter().any(|question| text.contains(question))
}

/// The cursor of a YES/NO box rests on YES.
fn yes_marked(observation: &Observation) -> bool {
    observation
        .menu
        .as_ref()
        .is_some_and(|menu| menu.cursor_line.contains("▶YES"))
}

/// The naming keyboard shows its END key. Dialogue never does.
fn naming_screen(observation: &Observation) -> bool {
    shows(observation, "END") && shows(observation, "DEL")
}

/// Walk one leg, clearing battles and text on the way, until the map changes
/// or the tile is reached.
pub(crate) fn leg(
    driver: &mut impl Driver,
    map: MapKey,
    goal: Goal,
    avoid: &[(u8, u8)],
) -> Result<Observation> {
    let limit = driver.frames().saturating_add(LEG_BUDGET);
    loop {
        let observation = walk::walk(driver, map, goal, avoid, LEG_BUDGET)?;
        if walk::map_key(&observation) != Some(map) {
            return Ok(observation);
        }
        if observation.scene == Scene::Overworld {
            return Ok(observation);
        }
        if driver.frames() >= limit {
            return Err(
                format!("Leg to {goal:?} did not finish: {}", describe(&observation)).into(),
            );
        }
        let before_money = observation.player.as_ref().map(|player| player.money);
        let before_pos = observation
            .location
            .as_ref()
            .map(|location| (location.x, location.y));
        let was_battle = observation.scene == Scene::Battle || observation.battle.is_some();
        let cleared = clear(driver, SCENE_BUDGET)?;
        let poorer = matches!(
            (before_money, cleared.player.as_ref()),
            (Some(before), Some(player)) if player.money < before
        );
        let sent_back = was_battle
            && matches!(
                (before_pos, cleared.location.as_ref()),
                (Some((bx, by)), Some(after)) if bx.abs_diff(after.x) > 1 || by.abs_diff(after.y) > 1
            );
        // Stop on a same-map blackout so the caller re-evaluates its plan
        // (for example, healing or training after losing to the Azalea rival).
        if walk::map_key(&cleared) != Some(map) || poorer || sent_back {
            return Ok(cleared);
        }
    }
}

pub(crate) fn expect(observation: &Observation, map: MapKey, what: &str) -> Result<()> {
    if walk::map_key(observation) == Some(map) {
        return Ok(());
    }
    Err(format!("Expected {what}: {}", describe(observation)).into())
}

/// Step onto a warp from the tile beside it, then wait for the next map.
pub(crate) fn through(driver: &mut impl Driver, from: MapKey, keys: u8) -> Result<Observation> {
    let mut observation = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    for _ in 0..12 {
        if walk::map_key(&observation).is_some_and(|map| map != from)
            && observation.scene != Scene::OutsideMap
            && observation.scene != Scene::Unknown
        {
            return Ok(observation);
        }
        observation =
            if observation.scene == Scene::Overworld && walk::map_key(&observation) == Some(from) {
                walk::tap(driver, keys)?
            } else {
                driver.run(&[Segment {
                    keys: 0,
                    frames: 16,
                }])?
            };
    }
    Err(format!("The door did not open: {}", describe(&observation)).into())
}

/// One hop toward Mr. Pokemon's house, from whichever map the player is on.
fn outward(driver: &mut impl Driver, here: MapKey, current: Observation) -> Result<Observation> {
    match here {
        PLAYERS_HOUSE_2F | PLAYERS_HOUSE_1F => {
            crate::search::leave_players_house(driver, current)?;
            clear(driver, SCENE_BUDGET)
        }
        ELMS_LAB => crate::search::exit_elms_lab(driver, current),
        NEW_BARK_TOWN => leg(driver, NEW_BARK_TOWN, Goal::Edge(LEFT), &[]),
        ROUTE_29 => leg(driver, ROUTE_29, Goal::Edge(LEFT), &[]),
        CHERRYGROVE_CITY => leg(driver, CHERRYGROVE_CITY, Goal::Edge(UP), &[]),
        ROUTE_30 => {
            // The door is at (17, 5). Stand below it and step up.
            let below = leg(driver, ROUTE_30, Goal::Tile(17, 6), ROUTE_30_AVOID)?;
            if walk::map_key(&below) != Some(ROUTE_30) {
                return Ok(below);
            }
            through(driver, ROUTE_30, UP)
        }
        MR_POKEMONS_HOUSE => {
            // The scene starts on entry: the egg, Oak, and the Pokedex.
            let after = clear(driver, SCENE_BUDGET)?;
            if holds_egg(&after) == Some(true) {
                Ok(after)
            } else {
                Err(format!("Mr. Pokemon gave no egg: {}", describe(&after)).into())
            }
        }
        _ => Err(format!("The errand does not know this map: {}", describe(&current)).into()),
    }
}

/// One hop toward Elm with the egg, from whichever map the player is on.
fn homeward(driver: &mut impl Driver, here: MapKey, current: Observation) -> Result<Observation> {
    match here {
        MR_POKEMONS_HOUSE => {
            // The exit warps are (2, 7) and (3, 7), left by stepping down.
            let mat = leg(driver, MR_POKEMONS_HOUSE, Goal::Tile(3, 7), &[])?;
            if walk::map_key(&mat) != Some(MR_POKEMONS_HOUSE) {
                return Ok(mat);
            }
            through(driver, MR_POKEMONS_HOUSE, DOWN)?;
            // Elm phones as soon as the player is outside.
            clear(driver, SCENE_BUDGET)
        }
        ROUTE_30 => leg(driver, ROUTE_30, Goal::Edge(DOWN), ROUTE_30_AVOID),
        // The rival steps out at (33, 6) and (33, 7). `leg` fights him.
        CHERRYGROVE_CITY => leg(driver, CHERRYGROVE_CITY, Goal::Edge(RIGHT), &[]),
        ROUTE_29 => leg(driver, ROUTE_29, Goal::Edge(RIGHT), &[]),
        PLAYERS_HOUSE_2F | PLAYERS_HOUSE_1F => {
            crate::search::leave_players_house(driver, current)?;
            clear(driver, SCENE_BUDGET)
        }
        NEW_BARK_TOWN => {
            // Elm's door is at (6, 3). Stand below it and step up.
            let below = leg(driver, NEW_BARK_TOWN, Goal::Tile(6, 4), &[])?;
            if walk::map_key(&below) != Some(NEW_BARK_TOWN) {
                return Ok(below);
            }
            through(driver, NEW_BARK_TOWN, UP)
        }
        ELMS_LAB => hand_over_the_egg(driver),
        _ => Err(format!("The errand does not know this map: {}", describe(&current)).into()),
    }
}

/// In Elm's lab with the egg: answer the officer, give Elm the egg, and walk
/// to the door, where the aide hands over the Poke Balls.
fn hand_over_the_egg(driver: &mut impl Driver) -> Result<Observation> {
    // The officer stands at (5, 3) and stops the player at (4, 5) or (5, 5)
    // to ask for the rival's name. `leg` answers him, and he leaves.
    let mut observation = leg(driver, ELMS_LAB, Goal::Tile(4, 5), &[])?;
    expect(&observation, ELMS_LAB, "the officer in Elm's lab")?;
    // Elm stands at (5, 2), so the walk ends below him.
    observation = leg(driver, ELMS_LAB, Goal::Tile(5, 3), &[])?;
    expect(&observation, ELMS_LAB, "Elm's desk")?;
    if observation
        .location
        .as_ref()
        .is_none_or(|location| (location.x, location.y) != (5, 3))
    {
        return Err(format!("Did not reach Elm: {}", describe(&observation)).into());
    }
    // Face Elm, then talk. The first press can only turn the player.
    walk::tap(driver, UP)?;
    driver.run(&press(A))?;
    observation = clear(driver, SCENE_BUDGET)?;
    if holds_egg(&observation) != Some(false) {
        return Err(format!("Elm did not take the egg: {}", describe(&observation)).into());
    }
    // The aide stops the player on the row y = 8 and gives five Poke Balls.
    observation = leg(driver, ELMS_LAB, Goal::Tile(5, 10), &[])?;
    expect(&observation, ELMS_LAB, "Elm's lab by the door")?;
    match poke_balls(&observation) {
        Some(count) if count > 0 => Ok(observation),
        Some(_) => Err(format!("The aide gave no Poke Balls: {}", describe(&observation)).into()),
        None => Err("The bag was not read after the aide".into()),
    }
}

/// Play the Mystery Egg errand until the aide has handed over Poke Balls.
///
/// Starts anywhere between New Bark Town and Mr. Pokemon's house with a
/// Pokemon and no Poke Ball, before the egg has reached Elm. Each hop is
/// chosen from the map the player is on and from whether the bag holds the
/// egg, so a blackout, which sends the player home healed, is simply walked
/// out of. Ends in Elm's lab, by the door, with the balls in the bag.
pub fn fetch_poke_balls(driver: &mut impl Driver) -> Result<Observation> {
    fetch_poke_balls_with(driver, &mut Trip::default()).map(road::arrived)
}

/// `fetch_poke_balls` with a stop after each hop. A trip that was stopped on
/// the errand may already have the balls, which is then the end of it.
pub fn fetch_poke_balls_with<D: Driver>(driver: &mut D, trip: &mut Trip<'_, D>) -> Result<Went> {
    let resumed = trip.memory.stage == Stage::Errand;
    let mut observation = clear(driver, SCENE_BUDGET)?;
    if observation.game_id != Game::Crystal.id() {
        return Err("The Poke Ball errand is English Crystal 1.1 only".into());
    }
    if observation
        .party
        .as_ref()
        .is_none_or(|party| party.is_empty())
    {
        return Err("The errand needs a Pokemon from Elm first".into());
    }
    match poke_balls(&observation) {
        Some(0) => {}
        Some(_) if resumed => {}
        Some(_) => return Err("The bag already holds Poke Balls".into()),
        None => return Err("The bag was not read, so the errand did not start".into()),
    }
    trip.memory.stage = Stage::Errand;
    loop {
        if poke_balls(&observation).is_some_and(|count| count > 0) {
            return Ok(Went::Arrived(observation));
        }
        if trip.memory.errand_hops >= HOP_LIMIT {
            return Err(format!("The errand did not finish: {}", describe(&observation)).into());
        }
        trip.memory.errand_hops += 1;
        let Some(here) = walk::map_key(&observation) else {
            return Err(format!("No place on the errand: {}", describe(&observation)).into());
        };
        observation = match holds_egg(&observation) {
            Some(true) => homeward(driver, here, observation)?,
            Some(false) => outward(driver, here, observation)?,
            None => return Err("The bag was not read on the errand".into()),
        };
        if observation.scene != Scene::Overworld || observation.bag.is_none() {
            observation = clear(driver, SCENE_BUDGET)?;
        }
        hopped!(trip, driver, observation);
    }
}

/// The Mystery Egg has not reached Elm, so the story goes no further than
/// the errand. False when the flag was not read.
pub(crate) fn unfinished(observation: &Observation) -> bool {
    observation
        .story
        .is_some_and(|story| !story.gave_mystery_egg)
}

/// The player is in the middle of the errand, on a map past Route 29.
pub(crate) fn underway(observation: &Observation) -> bool {
    unfinished(observation)
        && observation
            .party
            .as_ref()
            .is_some_and(|party| !party.is_empty())
        && walk::map_key(observation)
            .is_some_and(|here| [CHERRYGROVE_CITY, ROUTE_30, MR_POKEMONS_HOUSE].contains(&here))
}

/// The catching tutorial is offered at (53, 8) and (53, 9) on Route 29 once
/// Elm has the egg. A hunt stops at any question, so the offer is met here
/// and declined before the hunt starts.
const TUTORIAL_TILE: (u8, u8) = (53, 8);

/// From a new game, or a save in the house, the lab, New Bark Town, or Route
/// 29: take Elm's starter when the party is empty, play the errand when the
/// bag has no Poke Ball, decline the catching tutorial, and stop on Route 29
/// land with grass in view. Does not save.
pub fn reach_route_29_with_poke_balls(
    driver: &mut impl Driver,
    starter: crate::search::CrystalStarter,
) -> Result<Observation> {
    reach_route_29_with_poke_balls_with(driver, starter, &mut Trip::default()).map(road::arrived)
}

/// `reach_route_29_with_poke_balls` with a stop after each hop. A game that
/// is already in the middle of the errand goes on with it from there.
pub fn reach_route_29_with_poke_balls_with<D: Driver>(
    driver: &mut D,
    starter: crate::search::CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    trip.memory.not_past(Stage::BackToRoute29, "poke-balls")?;
    let mut standing = None;
    if trip.memory.stage == Stage::Start {
        let current = routine::continue_saved_game(driver, 8000)?;
        if underway(&current) {
            trip.memory.stage = Stage::Errand;
        } else {
            let observation = arrive!(crate::search::reach_route_29_from(
                driver, current, starter, trip
            )?);
            trip.memory.stage = match poke_balls(&observation) {
                Some(0) => Stage::Errand,
                Some(_) => Stage::BackToRoute29,
                None => return Err("The bag was not read on Route 29".into()),
            };
            hopped!(trip, driver, observation);
            standing = Some(observation);
        }
    }
    if trip.memory.stage == Stage::Errand {
        standing = Some(arrive!(fetch_poke_balls_with(driver, trip)?));
        trip.memory.stage = Stage::BackToRoute29;
    }
    let mut observation = match standing {
        Some(observation) => observation,
        None => clear(driver, SCENE_BUDGET)?,
    };
    // Both leave a player who is already past them where they are.
    observation = crate::search::exit_elms_lab(driver, observation)?;
    hopped!(trip, driver, observation);
    observation = crate::search::exit_new_bark_west(driver, observation)?;
    hopped!(trip, driver, observation);
    expect(&observation, ROUTE_29, "Route 29 with Poke Balls")?;
    observation = leg(
        driver,
        ROUTE_29,
        Goal::Tile(TUTORIAL_TILE.0, TUTORIAL_TILE.1),
        &[],
    )?;
    expect(&observation, ROUTE_29, "Route 29 at the tutorial tile")?;
    hopped!(trip, driver, observation);
    observation = crate::search::walk_route_29_to_grass(driver, observation)?;
    match poke_balls(&observation) {
        Some(count) if count > 0 => {
            trip.memory.stage = Stage::Rod;
            Ok(Went::Arrived(observation))
        }
        _ => Err("Route 29 was reached without Poke Balls in the bag".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::{Bag, ItemCount, Policy, SCHEMA_VERSION};
    use std::collections::BTreeMap;

    fn observation(bag: Option<Bag>) -> Observation {
        Observation {
            schema_version: SCHEMA_VERSION,
            game_id: Game::Crystal.id().into(),
            policy: Policy::MemoryAssisted,
            frame: 0,
            scene: Scene::Overworld,
            location: None,
            player: None,
            party: None,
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
            bag,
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

    /// A driver that shows one screen forever and records every button.
    struct Still {
        shown: Observation,
        frames: u64,
        presses: Vec<u8>,
    }

    impl Driver for Still {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for segment in segments {
                self.frames += u64::from(segment.frames);
                if segment.keys != 0 {
                    self.presses.push(u8::try_from(segment.keys).unwrap());
                }
            }
            Ok(self.shown.clone())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    fn wild_battle(packed: Option<[u8; 2]>) -> Observation {
        use crate::{
            game::{Dvs, gen2_shiny},
            observation::{Battle, Moves, Pokemon, Stats},
        };
        let mon = |dvs: Dvs, shiny: Option<bool>| Pokemon {
            species_index: 16,
            species: Some("Pidgey".into()),
            nickname: None,
            level: 3,
            hp: 12,
            max_hp: 12,
            status: 0,
            dvs,
            moves: Moves {
                ids: [33, 0, 0, 0],
                pp: [35, 0, 0, 0],
            },
            stats: Stats {
                attack: 6,
                defense: 6,
                speed: 6,
                special: 6,
                special_defense: None,
            },
            experience: None,
            shiny,
            held_item: None,
            egg: false,
        };
        let plain = Dvs::from_packed([0x12, 0x34]);
        let wild = packed.map_or(plain, Dvs::from_packed);
        let mut shown = observation(None);
        shown.scene = Scene::Battle;
        shown.battle = Some(Battle {
            kind: BattleKind::Wild,
            player: mon(plain, Some(false)),
            opponent: mon(wild, packed.map(|_| gen2_shiny(&wild))),
        });
        shown
    }

    #[test]
    fn a_shiny_on_the_errand_stops_it_before_any_button() {
        // Attack 10, Defense 10, Speed 10, Special 10 is the shiny spread.
        let mut shiny = Still {
            shown: wild_battle(Some([0xaa, 0xaa])),
            frames: 0,
            presses: Vec::new(),
        };
        let error = clear(&mut shiny, 2_000).unwrap_err().to_string();
        assert!(error.contains("shiny"), "{error}");
        assert!(shiny.presses.is_empty());

        // An opponent that was not read is waited on, not fought blind.
        let mut unread = Still {
            shown: wild_battle(None),
            frames: 0,
            presses: Vec::new(),
        };
        let error = clear(&mut unread, 2_000).unwrap_err().to_string();
        assert!(error.contains("Text did not end"), "{error}");
        assert!(unread.presses.is_empty());
    }

    #[test]
    fn an_unread_bag_is_not_an_empty_bag() {
        assert_eq!(poke_balls(&observation(None)), None);
        assert_eq!(
            poke_balls(&observation(Some(Bag {
                balls: Vec::new(),
                key_items: Vec::new(),
            }))),
            Some(0)
        );
        let bag = Bag {
            balls: vec![
                ItemCount { item: 4, count: 2 },
                ItemCount {
                    item: POKE_BALL,
                    count: 5,
                },
            ],
            key_items: Vec::new(),
        };
        assert_eq!(poke_balls(&observation(Some(bag))), Some(5));
    }

    #[test]
    fn the_naming_keyboard_is_told_from_dialogue() {
        let mut keyboard = observation(None);
        keyboard.screen_text = Some(vec!["RIVAL'S NAME?".into(), "lower  DEL   END".into()]);
        assert!(naming_screen(&keyboard));
        let mut talk = observation(None);
        talk.screen_text = Some(vec!["THE END of the road".into()]);
        assert!(!naming_screen(&talk));
    }

    fn question(rows: &[&str]) -> Observation {
        let mut shown = settled();
        shown.scene = Scene::TextOrMenu;
        shown.screen_text = Some(rows.iter().map(|row| (*row).to_owned()).collect());
        shown.menu =
            rows.iter()
                .find(|row| row.contains('▶'))
                .map(|row| crate::observation::Menu {
                    cursor_line: row.trim().to_owned(),
                    current_item: 1,
                    max_item: 0,
                });
        shown
    }

    fn settled() -> Observation {
        let mut shown = observation(None);
        shown.location = Some(crate::observation::Location {
            map_group: Some(10),
            map_id: 1,
            map: None,
            x: 1,
            y: 1,
        });
        shown
    }

    #[test]
    fn a_trainers_challenge_is_answered_before_its_pokemon_is_read() {
        use crate::testkit::Script;

        // After a fresh boot the battle record is empty until the trainer
        // sends out a Pokemon, so the battle is unread at this line.
        let mut challenge = settled();
        challenge.scene = Scene::Battle;
        challenge.screen_text = Some(vec!["YOUNGSTER GORDON".into(), "wants to battle!".into()]);
        let mut script = Script::new([challenge.clone()], settled());
        clear(&mut script, 10_000).unwrap();
        assert_eq!(script.presses, vec![A]);
        // Any other unread battle is waited on, never pressed through.
        challenge.screen_text = Some(vec!["Wild".into()]);
        let mut script = Script::new([challenge], settled());
        clear(&mut script, 10_000).unwrap();
        assert!(script.presses.is_empty());
    }

    #[test]
    fn yes_is_pressed_only_for_a_question_that_was_named() {
        use crate::testkit::Script;

        let nurse = question(&["▶YES", " NO", " Shall we heal", "", " your POK MON?"]);
        let tail = question(&["▶YES", " NO", " Want to buy a", "", " SLOWPOKETAIL?"]);
        // Named: A. The phrase spans two rows of the box.
        let mut script = Script::new([nurse.clone()], settled());
        clear_answering(&mut script, 10_000, &["Shall we heal your"]).unwrap();
        assert_eq!(script.presses, vec![A]);
        // Another question under the same cursor: B, which is NO.
        let mut script = Script::new([tail], settled());
        clear_answering(&mut script, 10_000, &["Shall we heal your"]).unwrap();
        assert_eq!(script.presses, vec![B]);
        // Named, but the cursor is on NO or there is none: B.
        let on_no = question(&[" YES", "▶NO", " Shall we heal", "", " your POK MON?"]);
        let mut script = Script::new([on_no], settled());
        clear_answering(&mut script, 10_000, &["Shall we heal your"]).unwrap();
        assert_eq!(script.presses, vec![B]);
        let unmarked = question(&[" Shall we heal", "", " your POK MON?"]);
        let mut script = Script::new([unmarked], settled());
        clear_answering(&mut script, 10_000, &["Shall we heal your"]).unwrap();
        assert_eq!(script.presses, vec![B]);
        // `clear` names no question, so it never presses A.
        let mut script = Script::new([nurse], settled());
        clear(&mut script, 10_000).unwrap();
        assert_eq!(script.presses, vec![B]);
    }
}
