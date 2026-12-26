//! The Crystal road from Route 29 to an Old Rod in the bag.
//!
//! English Crystal 1.1 gives its first rod in the Pokemon Center on Route 32,
//! and the way there is closed until Falkner's badge and the egg from Elm's
//! aide. This plays that road with buttons: Route 30, Route 31, Violet City,
//! the gym, the aide's egg, Route 32, and the Fishing Guru. Each hop is chosen
//! from the map the player is on, the badge, and the bag, so a blackout, which
//! sends the player back to the last Pokemon Center, is walked out of. It then
//! registers the rod on SELECT and stands facing water. It writes nothing to
//! memory. Map coordinates are pret's at the tables pin (`maps/*.asm`).

use crate::{
    Result,
    errand::{SCENE_BUDGET, clear, clear_answering, describe, leg, press, through},
    game::{Game, methods},
    observation::{AREA_BORDER, AREA_WATER, Observation, Scene},
    protocol::Segment,
    road::{self, Careful, Settings, Stage, Trip, Went, arrive, hopped},
    routine::{A, B, DOWN, Driver, LEFT, RIGHT, START, UP},
    walk::{self, Goal, MapKey},
};
use serde::{Deserialize, Serialize};

/// pret `OLD_ROD` in `constants/item_constants.asm`. A key item.
pub const OLD_ROD: u8 = 0x3a;
/// pret `ZEPHYRBADGE` is bit 0 of `wJohtoBadges`.
const ZEPHYR_BADGE: u8 = 1;
/// Blackouts in the gym before the road stops. Each one costs half the
/// player's money.
const GYM_TRIES: u8 = 5;
/// Hops before the road gives up. The straight road is about twenty, and
/// every training trip adds four.
const HOP_LIMIT: u32 = 400;
/// Frames of training with no experience gained before the road gives up.
/// One won battle takes a few thousand.
const IDLE_TRAINING: u64 = 120_000;

pub(crate) fn key(name: &str) -> Result<MapKey> {
    methods::map_key(name)
        .map(|(group, number)| (Some(group), number))
        .ok_or_else(|| format!("{name} is not a map of English Crystal 1.1").into())
}

struct Maps {
    players_house_1f: MapKey,
    players_house_2f: MapKey,
    elms_lab: MapKey,
    new_bark: MapKey,
    route_29: MapKey,
    cherrygrove: MapKey,
    route_30: MapKey,
    route_31: MapKey,
    gate: MapKey,
    violet: MapKey,
    gym: MapKey,
    violet_center: MapKey,
    route_32: MapKey,
    route_32_center: MapKey,
}

impl Maps {
    fn new() -> Result<Self> {
        Ok(Self {
            players_house_1f: key("PLAYERS_HOUSE_1F")?,
            players_house_2f: key("PLAYERS_HOUSE_2F")?,
            elms_lab: key("ELMS_LAB")?,
            new_bark: key("NEW_BARK_TOWN")?,
            route_29: key("ROUTE_29")?,
            cherrygrove: key("CHERRYGROVE_CITY")?,
            route_30: key("ROUTE_30")?,
            route_31: key("ROUTE_31")?,
            gate: key("ROUTE_31_VIOLET_GATE")?,
            violet: key("VIOLET_CITY")?,
            gym: key("VIOLET_GYM")?,
            violet_center: key("VIOLET_POKECENTER_1F")?,
            route_32: key("ROUTE_32")?,
            route_32_center: key("ROUTE_32_POKECENTER_1F")?,
        })
    }
}

/// Whether the bag holds the Old Rod, when the bag was read.
pub fn has_rod(observation: &Observation) -> Option<bool> {
    observation
        .bag
        .as_ref()
        .map(|bag| bag.has_key_item(OLD_ROD))
}

fn has_badge(observation: &Observation) -> Option<bool> {
    observation
        .player
        .as_ref()
        .map(|player| player.badges & ZEPHYR_BADGE != 0)
}

pub(crate) fn lead(observation: &Observation) -> Option<&crate::observation::Pokemon> {
    observation
        .party
        .as_ref()
        .and_then(|party| party.iter().find(|member| !member.egg))
}

pub(crate) fn lead_level(observation: &Observation) -> Option<u8> {
    lead(observation).map(|lead| lead.level)
}

/// The lead has lost HP. A full heal also restores PP.
pub(crate) fn hurt(observation: &Observation) -> bool {
    lead(observation).is_none_or(|lead| lead.hp < lead.max_hp)
}

/// The lead is below the share of its HP at which it goes back to heal.
pub(crate) fn worn(observation: &Observation, settings: &Settings) -> bool {
    lead(observation).is_none_or(|lead| {
        u32::from(lead.hp) * 100 < u32::from(lead.max_hp) * u32::from(settings.heal_below_percent)
    })
}

pub(crate) fn at(observation: &Observation) -> Option<(i32, i32)> {
    observation
        .location
        .as_ref()
        .map(|location| (i32::from(location.x), i32::from(location.y)))
}

pub(crate) fn mark(area: &[String], x: i32, y: i32) -> u8 {
    let (column, row) = (x + AREA_BORDER, y + AREA_BORDER);
    if column < 0 || row < 0 {
        return b'#';
    }
    area.get(row as usize)
        .and_then(|line| line.as_bytes().get(column as usize))
        .copied()
        .unwrap_or(b'#')
}

/// The one question each person on the road asks that gets YES, by its own
/// words (pret `maps/*.asm` and the standard nurse script).
/// The accented letter is left out: the screen decoder shows it as a space.
const NURSE_ASKS: &[&str] = &["Shall we heal your"];
const AIDE_ASKS: &[&str] = &["Would you take the", "take the EGG?"];
const GURU_ASKS: &[&str] = &["Would you like one of my RODS?"];

/// Stand on `tile`, face `toward`, and talk, answering YES only to
/// `questions`. The first press of a direction can only turn the player,
/// which is what faces a person across a counter.
pub(crate) fn talk(
    driver: &mut impl Driver,
    map: MapKey,
    tile: (u8, u8),
    toward: u8,
    questions: &[&str],
) -> Result<Observation> {
    let standing = leg(driver, map, Goal::Tile(tile.0, tile.1), &[])?;
    if walk::map_key(&standing) != Some(map) {
        return Ok(standing);
    }
    if at(&standing) != Some((i32::from(tile.0), i32::from(tile.1))) {
        return Err(format!("Did not reach {tile:?}: {}", describe(&standing)).into());
    }
    walk::tap(driver, toward)?;
    driver.run(&press(A))?;
    clear_answering(driver, SCENE_BUDGET, questions)
}

/// Heal at a Pokemon Center counter. The nurse stands at (3, 1) behind the
/// counter in every Center of the pinned build, and asks one question.
pub(crate) fn heal(driver: &mut impl Driver, center: MapKey) -> Result<Observation> {
    let after = talk(driver, center, (3, 3), UP, NURSE_ASKS)?;
    if walk::map_key(&after) == Some(center) && hurt(&after) {
        return Err(format!("The nurse did not heal the party: {}", describe(&after)).into());
    }
    Ok(after)
}

/// Leave a Pokemon Center by its mat at (3, 7).
pub(crate) fn leave_center(driver: &mut impl Driver, center: MapKey) -> Result<Observation> {
    let mat = leg(driver, center, Goal::Tile(3, 7), &[])?;
    if walk::map_key(&mat) != Some(center) {
        return Ok(mat);
    }
    through(driver, center, DOWN)
}

/// Two tiles in map coordinates.
type Pair = ((i32, i32), (i32, i32));

/// The nearest grass tile of the current map, and a grass tile beside it to
/// pace onto.
pub(crate) fn training_pair(observation: &Observation) -> Option<((u8, u8), (u8, u8))> {
    let area = observation.area.as_ref()?;
    let here = at(observation)?;
    let width = area.first()?.len() as i32 - 2 * AREA_BORDER;
    let height = area.len() as i32 - 2 * AREA_BORDER;
    let mut best: Option<(i32, Pair)> = None;
    for y in 0..height {
        for x in 0..width {
            if mark(area, x, y) != b',' {
                continue;
            }
            let beside = [(x + 1, y), (x, y + 1)]
                .into_iter()
                .find(|&(nx, ny)| nx < width && ny < height && mark(area, nx, ny) == b',');
            let Some(beside) = beside else { continue };
            let distance = (x - here.0).abs() + (y - here.1).abs();
            if best.is_none_or(|(least, _)| distance < least) {
                best = Some((distance, ((x, y), beside)));
            }
        }
    }
    best.map(|(_, (first, second))| {
        (
            (first.0 as u8, first.1 as u8),
            (second.0 as u8, second.1 as u8),
        )
    })
}

/// Pace between two grass tiles of the map while `wanted` holds: on Route
/// 31, until the lead is at the gym level or needs the nurse. `leg` fights what it meets, and runs when the
/// lead is low. Route 32 has no grass north of the man who closes it.
pub(crate) fn train(
    driver: &mut impl Driver,
    map: MapKey,
    current: Observation,
    wanted: impl Fn(&Observation) -> bool,
) -> Result<Observation> {
    let Some((first, second)) = training_pair(&current) else {
        return Err(format!("No grass to train in: {}", describe(&current)).into());
    };
    let mut observation = current;
    let mut blocked = 0u8;
    let experience = |observation: &Observation| lead(observation).and_then(|lead| lead.experience);
    let mut most = experience(&observation);
    let mut gained_at = driver.frames();
    for step in 0..2000u32 {
        if walk::map_key(&observation) != Some(map) || !wanted(&observation) {
            return Ok(observation);
        }
        let tile = if step % 2 == 0 { first } else { second };
        observation = match leg(driver, map, Goal::Tile(tile.0, tile.1), &[]) {
            Ok(next) => {
                blocked = 0;
                next
            }
            // Someone wandered onto the tile. The other one is next, and
            // a second failure in a row is the error it looks like.
            Err(error) => {
                blocked += 1;
                if blocked >= 2 {
                    return Err(error);
                }
                clear(driver, SCENE_BUDGET)?
            }
        };
        if observation.scene != Scene::Overworld || observation.party.is_none() {
            observation = clear(driver, SCENE_BUDGET)?;
        }
        let now = experience(&observation);
        if now > most {
            most = now;
            gained_at = driver.frames();
        } else if driver.frames() - gained_at > IDLE_TRAINING {
            return Err(format!(
                "The lead trained for {IDLE_TRAINING} frames and gained no experience. The road stops here: {}",
                describe(&observation)
            )
            .into());
        }
    }
    Ok(observation)
}

/// Before the badge, a lead below `level` trains while it is fit.
fn wants_training(observation: &Observation, level: u8, settings: &Settings) -> bool {
    has_badge(observation) == Some(false)
        && lead_level(observation).is_some_and(|lead| lead < level)
        && !worn(observation, settings)
}

/// What this run has already done that the game does not show on every map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Road {
    /// Hops on this road so far.
    hops: u32,
    /// The Violet nurse was visited, so a blackout returns to Violet.
    healed: bool,
    /// The Violet Center was entered with the badge, where the aide's egg
    /// is taken if he still holds it.
    aide_asked: bool,
    /// Blackouts in the gym on this run, to Falkner or to his trainers.
    losses: u8,
    /// The lead's level at the last of them.
    lost_at: u8,
}

impl Road {
    /// The level the lead trains to before the next try at the gym: two
    /// above the level it last lost at.
    fn gym_level(&self, settings: &Settings) -> u8 {
        if self.losses == 0 {
            settings.gym_level
        } else {
            settings.gym_level.max(self.lost_at.saturating_add(2))
        }
    }

    pub(crate) fn lost(&mut self, after: &Observation) -> Result<()> {
        self.losses += 1;
        self.lost_at = self.lost_at.max(lead_level(after).unwrap_or(0));
        if self.losses > GYM_TRIES {
            return Err(format!(
                "The gym was lost {} times. The road stops here: {}",
                self.losses,
                describe(after)
            )
            .into());
        }
        Ok(())
    }
}

/// Where to go next in Violet City.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Violet {
    Center,
    Route32,
    Gym,
    Route31,
}

/// The nurse comes first, so a loss returns here. With the badge the Center
/// is entered once more for the aide's egg, then the road goes south.
/// Without it, a lead at the gym level goes to the gym and any other goes
/// back to the grass.
fn violet_plan(road: &Road, badge: bool, ready: bool, hurt: bool) -> Violet {
    if !road.healed || hurt || (badge && !road.aide_asked) {
        Violet::Center
    } else if badge {
        Violet::Route32
    } else if ready {
        Violet::Gym
    } else {
        Violet::Route31
    }
}

/// One hop toward the rod, from whichever map the player is on.
fn hop(
    driver: &mut impl Driver,
    maps: &Maps,
    here: MapKey,
    current: Observation,
    road: &mut Road,
    settings: &Settings,
) -> Result<Observation> {
    let badge = has_badge(&current).ok_or("The badges were not read on the road")?;
    let ready = lead_level(&current).is_some_and(|level| level >= road.gym_level(settings));
    if here == maps.players_house_1f || here == maps.players_house_2f {
        crate::search::leave_players_house(driver, current)?;
        return clear(driver, SCENE_BUDGET);
    }
    if here == maps.elms_lab {
        return crate::search::exit_elms_lab(driver, current);
    }
    if here == maps.new_bark {
        return leg(driver, here, Goal::Edge(LEFT), &[]);
    }
    if here == maps.route_29 {
        return leg(driver, here, Goal::Edge(LEFT), &[]);
    }
    if here == maps.cherrygrove || here == maps.route_30 {
        return leg(driver, here, Goal::Edge(UP), &[]);
    }
    if here == maps.route_31 {
        let level = road.gym_level(settings);
        if wants_training(&current, level, settings) {
            return train(driver, here, current, |observation| {
                wants_training(observation, level, settings)
            });
        }
        // The gate's doors are at (4, 6) and (4, 7), entered from the east.
        let beside = leg(driver, here, Goal::Tile(5, 6), &[])?;
        if walk::map_key(&beside) != Some(here) {
            return Ok(beside);
        }
        return through(driver, here, LEFT);
    }
    if here == maps.gate {
        if wants_training(&current, road.gym_level(settings), settings) && road.healed {
            // East mats at (9, 4) and (9, 5) lead back to Route 31.
            let mat = leg(driver, here, Goal::Tile(9, 4), &[])?;
            if walk::map_key(&mat) != Some(here) {
                return Ok(mat);
            }
            return through(driver, here, RIGHT);
        }
        // West mats at (0, 4) and (0, 5) lead into Violet City.
        let mat = leg(driver, here, Goal::Tile(0, 4), &[])?;
        if walk::map_key(&mat) != Some(here) {
            return Ok(mat);
        }
        return through(driver, here, LEFT);
    }
    if here == maps.violet {
        // The first visit to the nurse makes Violet the place a blackout
        // returns to. Without it a loss walks all the way from New Bark.
        let (tile, keys) = match violet_plan(road, badge, ready, hurt(&current)) {
            Violet::Center => ((31, 26), UP),
            Violet::Route32 => return leg(driver, here, Goal::Edge(DOWN), &[]),
            Violet::Gym => ((18, 18), UP),
            // Back through the east gate at (39, 24) to the grass.
            Violet::Route31 => ((38, 24), RIGHT),
        };
        let beside = leg(driver, here, Goal::Tile(tile.0, tile.1), &[])?;
        if walk::map_key(&beside) != Some(here) {
            return Ok(beside);
        }
        return through(driver, here, keys);
    }
    if here == maps.violet_center {
        let mut observation = current;
        if badge && walk::map_key(&observation) == Some(here) && aide_stands(&observation) {
            // Elm's aide waits at (4, 3) with the egg. Route 32 stays
            // closed until it is taken.
            observation = talk(driver, here, (4, 4), UP, AIDE_ASKS)?;
            if walk::map_key(&observation) != Some(here) {
                return Ok(observation);
            }
            if aide_stands(&observation) {
                return Err(format!(
                    "The aide still holds the egg, and Route 32 stays closed without it: {}",
                    describe(&observation)
                )
                .into());
            }
        }
        // Known only in here, and only with the badge: he arrives after
        // Falkner and is gone once the egg is taken.
        if badge {
            road.aide_asked = true;
        }
        if !road.healed || hurt(&observation) {
            observation = heal(driver, here)?;
            road.healed = true;
            if walk::map_key(&observation) != Some(here) {
                return Ok(observation);
            }
        }
        return leave_center(driver, here);
    }
    if here == maps.gym {
        if badge {
            let mat = leg(driver, here, Goal::Tile(4, 15), &[])?;
            if walk::map_key(&mat) != Some(here) {
                return Ok(mat);
            }
            return through(driver, here, DOWN);
        }
        // Falkner stands at (5, 1). `leg` fights the two trainers on the way.
        // He asks nothing, so nothing is answered YES. A loss to him or to
        // a trainer on the way leaves the gym by blackout, and the next
        // try trains to two levels above that one.
        let after = talk(driver, here, (5, 2), UP, &[])?;
        if walk::map_key(&after) != Some(here) && has_badge(&after) == Some(false) {
            road.lost(&after)?;
        }
        return Ok(after);
    }
    if here == maps.route_32 {
        if !badge {
            return leg(driver, here, Goal::Edge(UP), &[]);
        }
        // The Center's door is at (11, 73).
        let below = leg(driver, here, Goal::Tile(11, 74), &[])?;
        if walk::map_key(&below) != Some(here) {
            return Ok(below);
        }
        return through(driver, here, UP);
    }
    if here == maps.route_32_center {
        // The Fishing Guru stands at (1, 4) and asks one question.
        let mut observation = talk(driver, here, (1, 5), UP, GURU_ASKS)?;
        if walk::map_key(&observation) == Some(here) && hurt(&observation) {
            observation = heal(driver, here)?;
        }
        return Ok(observation);
    }
    Err(format!("The road does not know this map: {}", describe(&current)).into())
}

/// The aide's egg is still to be taken and the party has no slot for it.
fn no_room_for_egg(observation: &Observation) -> bool {
    observation.story.is_some_and(|story| !story.got_togepi_egg)
        && observation
            .party
            .as_ref()
            .is_some_and(|party| party.len() >= 6)
}

/// Elm's aide is an object at (4, 3) in the Violet Center while he holds the
/// egg. He leaves once it is taken.
fn aide_stands(observation: &Observation) -> bool {
    observation
        .area
        .as_ref()
        .is_some_and(|area| mark(area, 4, 3) == b'o')
}

/// Play from anywhere between New Bark Town and the Route 32 Pokemon Center
/// until the Old Rod is in the bag. The party needs a Pokemon. Ends in the
/// Route 32 Pokemon Center.
pub fn fetch_old_rod(driver: &mut impl Driver) -> Result<Observation> {
    fetch_old_rod_with(driver, &mut Trip::default()).map(road::arrived)
}

/// `fetch_old_rod` with settings, a memory, and a stop after each hop. A
/// game whose Mystery Egg errand is not finished is refused: Route 30 stays
/// closed until then.
pub fn fetch_old_rod_with<D: Driver>(driver: &mut D, trip: &mut Trip<'_, D>) -> Result<Went> {
    let maps = Maps::new()?;
    // The game is checked on a sample that presses nothing.
    let first = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if first.game_id != Game::Crystal.id() {
        return Err("The road to the Old Rod is English Crystal 1.1 only".into());
    }
    let mut observation = clear(&mut Careful::new(driver, &trip.settings), SCENE_BUDGET)?;
    if observation
        .party
        .as_ref()
        .is_none_or(|party| party.is_empty())
    {
        return Err("The road needs a Pokemon from Elm first".into());
    }
    if has_rod(&observation) == Some(false) && no_room_for_egg(&observation) {
        return Err(
            "The road needs a free party slot: Route 32 stays closed until the aide's egg is taken"
                .into(),
        );
    }
    if has_rod(&observation) == Some(false) && crate::errand::unfinished(&observation) {
        return Err(format!(
            "The Mystery Egg has not reached Elm, and the road past Route 30 stays closed until \
             then. Play to the poke-balls stop first: {}",
            describe(&observation)
        )
        .into());
    }
    trip.memory.stage = Stage::Rod;
    loop {
        match has_rod(&observation) {
            Some(true) => return Ok(Went::Arrived(observation)),
            Some(false) => {}
            None => return Err("The bag was not read on the road".into()),
        }
        let Some(here) = walk::map_key(&observation) else {
            return Err(format!("No place on the road: {}", describe(&observation)).into());
        };
        let road = &mut trip.memory.rod;
        if road.hops >= HOP_LIMIT {
            return Err(format!("The road did not finish: {}", describe(&observation)).into());
        }
        road.hops += 1;
        observation = hop(
            &mut Careful::new(driver, &trip.settings),
            &maps,
            here,
            observation,
            road,
            &trip.settings,
        )?;
        if observation.scene != Scene::Overworld
            || observation.bag.is_none()
            || observation.player.is_none()
            || observation.party.is_none()
        {
            observation = clear(&mut Careful::new(driver, &trip.settings), SCENE_BUDGET)?;
        }
        hopped!(trip, driver, observation);
    }
}

/// What one sample of the start menu or the pack asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Register {
    Open,
    Press(u8),
    Done,
}

/// The next button toward SEL on the Old Rod, from the cursor row and the
/// rows on screen. The pack is read, never assumed: any row that is not a
/// known one moves to the next pocket.
fn register_move(observation: &Observation) -> Register {
    if observation.registered_item == Some(OLD_ROD) {
        return Register::Done;
    }
    let Some(cursor) = observation
        .menu
        .as_ref()
        .map(|menu| menu.cursor_line.as_str())
    else {
        return if observation.scene == Scene::Overworld {
            Register::Open
        } else {
            Register::Press(B)
        };
    };
    let marked = cursor.split('▶').nth(1).unwrap_or("").trim();
    let listed = observation
        .screen_text
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| row.contains("OLD ROD")));
    // The start menu is the one screen with both of these rows. Its other
    // rows include the player's name, so only PACK is matched there.
    let start_menu = ["OPTION", "EXIT"].iter().all(|entry| {
        observation
            .screen_text
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|row| row.trim_end().ends_with(entry)))
    });
    if start_menu {
        Register::Press(if marked.starts_with("PACK") { A } else { DOWN })
    } else if marked.starts_with("SEL") || marked.starts_with("OLD ROD") {
        Register::Press(A)
    } else if marked.starts_with("USE") || marked.starts_with("QUIT") || listed {
        Register::Press(DOWN)
    } else {
        Register::Press(RIGHT)
    }
}

pub(crate) fn marked_row(observation: &Observation) -> Option<String> {
    observation
        .menu
        .as_ref()
        .map(|menu| menu.cursor_line.clone())
}

/// Put the Old Rod on SELECT through the pack: START, PACK, the Key Items
/// pocket, the rod, SEL. Ends on the overworld with the rod registered.
pub fn register_rod(driver: &mut impl Driver) -> Result<Observation> {
    let mut observation = clear(driver, SCENE_BUDGET)?;
    if has_rod(&observation) != Some(true) {
        return Err("There is no Old Rod in the bag to register".into());
    }
    for _ in 0..120 {
        observation = match register_move(&observation) {
            Register::Done => {
                for _ in 0..12 {
                    if observation.scene == Scene::Overworld && observation.menu.is_none() {
                        return Ok(observation);
                    }
                    observation = driver.run(&press(B))?;
                }
                return Err(format!("The pack did not close: {}", describe(&observation)).into());
            }
            Register::Open => driver.run(&[
                Segment {
                    keys: u16::from(START),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 30,
                },
            ])?,
            Register::Press(keys) => {
                let was = marked_row(&observation);
                let mut next = driver.run(&[
                    Segment {
                        keys: u16::from(keys),
                        frames: 4,
                    },
                    Segment {
                        keys: 0,
                        frames: 20,
                    },
                ])?;
                // A opens a menu a moment later. Until the cursor row has
                // changed, a second A could land on whatever opens under it.
                for _ in 0..8 {
                    let opening = next.menu.is_none() && next.scene != Scene::Overworld;
                    if keys != A || (marked_row(&next) != was && !opening) {
                        break;
                    }
                    next = driver.run(&[Segment {
                        keys: 0,
                        frames: 12,
                    }])?;
                }
                // A press the game dropped is read again and pressed again.
                next
            }
        };
    }
    Err(format!("The rod was not registered: {}", describe(&observation)).into())
}

/// Land tiles of the current map that touch a tile marked `wanted`, nearest
/// first, each with the direction of that tile.
pub(crate) fn beside(observation: &Observation, wanted: u8) -> Vec<((u8, u8), u8)> {
    let (Some(area), Some(here)) = (observation.area.as_ref(), at(observation)) else {
        return Vec::new();
    };
    let width = area.first().map_or(0, String::len) as i32 - 2 * AREA_BORDER;
    let height = area.len() as i32 - 2 * AREA_BORDER;
    let mut found = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if mark(area, x, y) != b'.' {
                continue;
            }
            let water = [(0, 1, DOWN), (0, -1, UP), (-1, 0, LEFT), (1, 0, RIGHT)]
                .into_iter()
                .find(|&(dx, dy, _)| mark(area, x + dx, y + dy) == wanted);
            if let Some((_, _, toward)) = water {
                let distance = (x - here.0).abs() + (y - here.1).abs();
                found.push((distance, ((x as u8, y as u8), toward)));
            }
        }
    }
    found.sort_by_key(|entry| entry.0);
    found.into_iter().map(|entry| entry.1).collect()
}

/// Walk to the nearest shore of `map` that can be reached and face its
/// water. Ends on the overworld with water in front of the player.
pub fn face_water(driver: &mut impl Driver, map: MapKey) -> Result<Observation> {
    face_mark(driver, map, AREA_WATER)
}

/// Walk to the nearest land tile of `map` beside a tile marked `wanted`
/// that can be reached, and face that tile.
pub(crate) fn face_mark(driver: &mut impl Driver, map: MapKey, wanted: u8) -> Result<Observation> {
    let mut observation = clear(driver, SCENE_BUDGET)?;
    for (tile, toward) in beside(&observation, wanted).into_iter().take(12) {
        let Ok(standing) = leg(driver, map, Goal::Tile(tile.0, tile.1), &[]) else {
            observation = clear(driver, SCENE_BUDGET)?;
            continue;
        };
        if walk::map_key(&standing) != Some(map) {
            return Err(format!("Left the map on the way: {}", describe(&standing)).into());
        }
        observation = walk::tap(driver, toward)?;
        if observation.scene != Scene::Overworld {
            observation = clear(driver, SCENE_BUDGET)?;
        }
        if at(&observation) == Some((i32::from(tile.0), i32::from(tile.1)))
            && observation.ahead() == Some(wanted)
        {
            return Ok(observation);
        }
    }
    Err(format!(
        "No tile beside a '{}' could be reached: {}",
        char::from(wanted),
        describe(&observation)
    )
    .into())
}

/// The Mystery Egg errand is still ahead: there is no Pokemon yet, or the
/// player is on one of the errand's own first maps and the game's flag for
/// the egg given to Elm is clear, or in the middle of it past Route 29. An
/// empty Balls pocket is no sign of it.
fn needs_errand(maps: &Maps, observation: &Observation) -> bool {
    if observation
        .party
        .as_ref()
        .is_some_and(|party| party.is_empty())
    {
        return true;
    }
    let early = walk::map_key(observation).is_some_and(|here| {
        [
            maps.players_house_1f,
            maps.players_house_2f,
            maps.elms_lab,
            maps.new_bark,
            maps.route_29,
        ]
        .contains(&here)
    });
    (early && crate::errand::unfinished(observation)) || crate::errand::underway(observation)
}

/// The whole road: the rod, the rod on SELECT, and the player on Route 32
/// facing water. A new game, or a save that has no Poke Ball yet, first
/// takes the starter and plays the Mystery Egg errand, since the story does
/// not go on without it. Does not save.
pub fn reach_route_32_with_rod(
    driver: &mut impl Driver,
    starter: crate::search::CrystalStarter,
) -> Result<Observation> {
    reach_route_32_with_rod_with(driver, starter, &mut Trip::default()).map(road::arrived)
}

/// `reach_route_32_with_rod` with settings, a memory, and a stop after each
/// hop. A trip that has a memory goes on with the part it was on.
pub fn reach_route_32_with_rod_with<D: Driver>(
    driver: &mut D,
    starter: crate::search::CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    trip.memory.not_past(Stage::Water, "old-rod")?;
    let maps = Maps::new()?;
    if trip.memory.stage == Stage::Start {
        let current = crate::routine::continue_saved_game(driver, 8000)?;
        if !needs_errand(&maps, &current) {
            trip.memory.stage = Stage::Rod;
        }
    }
    if trip.memory.stage < Stage::Rod {
        let observation = arrive!(crate::errand::reach_route_29_with_poke_balls_with(
            driver, starter, trip
        )?);
        hopped!(trip, driver, observation);
    }
    if trip.memory.stage == Stage::Rod {
        arrive!(fetch_old_rod_with(driver, trip)?);
        trip.memory.stage = Stage::Water;
    }
    let mut observation = register_rod(driver)?;
    hopped!(trip, driver, observation);
    if walk::map_key(&observation) == Some(maps.route_32_center) {
        if hurt(&observation) {
            heal(driver, maps.route_32_center)?;
        }
        observation = leave_center(driver, maps.route_32_center)?;
        hopped!(trip, driver, observation);
    }
    if walk::map_key(&observation) != Some(maps.route_32) {
        return Err(format!("Expected Route 32 with the rod: {}", describe(&observation)).into());
    }
    let observation = face_water(driver, maps.route_32)?;
    trip.memory.stage = Stage::Headbutt;
    Ok(Went::Arrived(observation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::{Facing, Location, Menu, Player, Story};
    use crate::testkit::{Script, battle, mon, overworld};

    /// A Crystal overworld on `map` at (x, y) with a level 10 lead.
    fn crystal(map: &str, x: u8, y: u8) -> Observation {
        let mut lead = mon(155, [0x12, 0x34], 30);
        lead.level = 10;
        let mut observation = overworld(vec![lead], 5);
        observation.game_id = Game::Crystal.id().into();
        let (group, number) = methods::map_key(map).unwrap();
        observation.location = Some(Location {
            map_group: Some(group),
            map_id: number,
            map: Some(map.into()),
            x,
            y,
        });
        observation.player = Some(Player {
            name: "A".into(),
            trainer_id: 1,
            money: 0,
            badges: 0,
        });
        observation
    }

    /// Map rows with the six-step border the adapter adds.
    fn area(rows: &[&str]) -> Vec<String> {
        let border = AREA_BORDER as usize;
        let width = rows[0].len() + 2 * border;
        let mut area = vec!["#".repeat(width); border];
        for row in rows {
            area.push(format!("{}{row}{}", "#".repeat(border), "#".repeat(border)));
        }
        area.extend(vec!["#".repeat(width); border]);
        area
    }

    fn screen(rows: &[&str]) -> Observation {
        let mut observation = crystal("ROUTE_32_POKECENTER_1F", 3, 3);
        observation.scene = Scene::TextOrMenu;
        observation.screen_text = Some(rows.iter().map(|row| (*row).to_owned()).collect());
        observation.menu = rows.iter().find(|row| row.contains('▶')).map(|row| Menu {
            cursor_line: row.trim().to_owned(),
            current_item: 1,
            max_item: 0,
        });
        observation
    }

    #[test]
    fn the_rod_is_registered_by_reading_each_menu_row() {
        // Rows as the commercial ROM showed them on 2026-12-18.
        let start = |marked: &str| {
            let rows: Vec<String> = ["POKéDEX", "POKéMON", "PACK", "GEAR", "A", "SAVE"]
                .iter()
                .map(|row| {
                    if *row == marked {
                        format!("▶{row}")
                    } else {
                        (*row).to_owned()
                    }
                })
                .chain([
                    "Contains    OPTION".to_owned(),
                    "items       EXIT".to_owned(),
                ])
                .collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            screen(&rows)
        };
        assert_eq!(register_move(&crystal("ROUTE_32", 1, 1)), Register::Open);
        assert_eq!(register_move(&start("POKéDEX")), Register::Press(DOWN));
        // The player's own name is a row of the start menu.
        assert_eq!(register_move(&start("A")), Register::Press(DOWN));
        assert_eq!(register_move(&start("PACK")), Register::Press(A));
        let pack = |rows: &[&str]| register_move(&screen(rows));
        // Another pocket: move on. The rod's pocket: down to it, then A.
        assert_eq!(pack(&["▶POTION", "CANCEL"]), Register::Press(RIGHT));
        assert_eq!(
            pack(&["▶BICYCLE", "OLD ROD", "CANCEL"]),
            Register::Press(DOWN)
        );
        assert_eq!(pack(&["▶OLD ROD", "CANCEL"]), Register::Press(A));
        assert_eq!(
            pack(&["▷OLD ROD", "CANCEL", "▶USE", "SEL", "QUIT"]),
            Register::Press(DOWN)
        );
        assert_eq!(
            pack(&["▷OLD ROD", "CANCEL", "USE", "▶SEL", "QUIT"]),
            Register::Press(A)
        );
        // USE is never confirmed.
        for rows in [
            vec!["▷OLD ROD", "▶USE", "SEL", "QUIT"],
            vec!["▷OLD ROD", "USE", "SEL", "▶QUIT"],
        ] {
            assert_ne!(pack(&rows), Register::Press(A));
        }
        // Once the game says the rod is on SELECT, nothing more is chosen.
        let mut done = screen(&["▶OLD ROD", "CANCEL"]);
        done.registered_item = Some(OLD_ROD);
        assert_eq!(register_move(&done), Register::Done);
        // A text box with no cursor is dismissed, not answered.
        let mut text = screen(&["Registered the", "OLD ROD."]);
        text.menu = None;
        assert_eq!(register_move(&text), Register::Press(B));
    }

    #[test]
    fn registering_needs_the_rod_in_the_bag() {
        let mut script = Script::new([], crystal("ROUTE_32", 1, 1));
        let error = register_rod(&mut script).unwrap_err();
        assert!(error.to_string().contains("no Old Rod"));
        assert!(script.presses.is_empty());
    }

    #[test]
    fn shores_are_land_beside_water_nearest_first() {
        let mut observation = crystal("ROUTE_32", 0, 2);
        observation.area = Some(area(&["..~~", ".,~~", "....", "o.T~"]));
        // (1, 0) is land with water to its right. (1, 1) is grass, (3, 2)
        // has water above and below, and a person or a tree is not a place to stand.
        assert_eq!(
            beside(&observation, AREA_WATER),
            vec![((2, 2), UP), ((1, 0), RIGHT), ((3, 2), DOWN)]
        );
        observation.area = None;
        assert!(beside(&observation, AREA_WATER).is_empty());
    }

    #[test]
    fn the_tile_ahead_is_read_from_the_place_the_facing_and_the_map() {
        let mut observation = crystal("ROUTE_32", 1, 0);
        observation.area = Some(area(&["..~~", ".,~~"]));
        observation.facing = Some(Facing::Right);
        assert_eq!(observation.ahead(), Some(AREA_WATER));
        observation.facing = Some(Facing::Left);
        assert_eq!(observation.ahead(), Some(b'.'));
        observation.facing = Some(Facing::Up);
        assert_eq!(observation.ahead(), Some(b'#'));
        observation.facing = None;
        assert_eq!(observation.ahead(), None);
        observation.facing = Some(Facing::Right);
        observation.area = None;
        assert_eq!(observation.ahead(), None);
    }

    #[test]
    fn training_is_wanted_only_before_the_badge_below_the_level_and_while_fit() {
        let fresh = crystal("ROUTE_31", 10, 10);
        let settings = Settings::default();
        let wants_training = |observation: &Observation| wants_training(observation, 14, &settings);
        assert!(wants_training(&fresh));
        let mut strong = fresh.clone();
        strong.party.as_mut().unwrap()[0].level = 14;
        assert!(!wants_training(&strong));
        let mut worn_out = fresh.clone();
        worn_out.party.as_mut().unwrap()[0].hp = 1;
        assert!(worn(&worn_out, &settings) && !wants_training(&worn_out));
        let mut badged = fresh.clone();
        badged.player.as_mut().unwrap().badges = ZEPHYR_BADGE;
        assert!(!wants_training(&badged));
        // Unread badges or an unread party start nothing.
        let mut unread = fresh.clone();
        unread.player = None;
        assert!(!wants_training(&unread));
        let mut unread = fresh.clone();
        unread.party = None;
        assert!(!wants_training(&unread));
        // The nearest pair of grass tiles is where the pacing happens.
        let mut grassy = fresh;
        grassy.location.as_mut().unwrap().x = 0;
        grassy.location.as_mut().unwrap().y = 0;
        grassy.area = Some(area(&["..,.", ".,,.", "...."]));
        assert_eq!(training_pair(&grassy), Some(((2, 0), (2, 1))));
        grassy.area = Some(area(&["..,.", "....", "...."]));
        assert_eq!(training_pair(&grassy), None);
    }

    #[test]
    fn violet_city_is_planned_from_the_badge_the_lead_and_what_this_run_did() {
        let mut road = Road::default();
        // First the nurse, whatever else is true.
        assert_eq!(violet_plan(&road, false, true, false), Violet::Center);
        // An earlier visit without the badge does not count as asking the
        // aide: he is not there yet.
        road.healed = true;
        assert_eq!(violet_plan(&road, false, false, false), Violet::Route31);
        assert_eq!(violet_plan(&road, false, true, false), Violet::Gym);
        assert_eq!(violet_plan(&road, false, true, true), Violet::Center);
        // With the badge and a lead at full HP, the Center still comes
        // before Route 32, which is closed until the egg is taken.
        assert_eq!(violet_plan(&road, true, true, false), Violet::Center);
        road.aide_asked = true;
        assert_eq!(violet_plan(&road, true, true, false), Violet::Route32);
        // The level that was set is where the first try is made, and the
        // least for every later one.
        let set = Settings {
            gym_level: 18,
            ..Settings::default()
        };
        assert_eq!(road.gym_level(&set), 18);
        // A loss raises the next try to two levels above the lead's level
        // at that loss, which the gym's own trainers may have raised.
        let settings = Settings::default();
        assert_eq!(road.gym_level(&settings), 14);
        let mut beaten = crystal("VIOLET_POKECENTER_1F", 3, 3);
        beaten.party.as_mut().unwrap()[0].level = 17;
        road.lost(&beaten).unwrap();
        assert_eq!(road.gym_level(&settings), 19);
        beaten.party.as_mut().unwrap()[0].level = 12;
        road.lost(&beaten).unwrap();
        assert_eq!(road.gym_level(&settings), 19);
        for _ in 0..GYM_TRIES - 2 {
            road.lost(&beaten).unwrap();
        }
        let error = road.lost(&beaten).unwrap_err();
        assert!(error.to_string().contains("lost 6 times"));
        assert_eq!(road.gym_level(&set), 19);
    }

    #[test]
    fn a_lead_between_the_healing_limit_and_the_usual_share_fights_on() {
        let wild = |hp| {
            let mut shown = battle(
                &crystal("ROUTE_31", 1, 1),
                mon(10, [0x11, 0x11], 9),
                &["▶FIGHT  PKMN", " PACK   RUN"],
            );
            let open = shown.battle.as_mut().unwrap();
            open.player.hp = hp;
            open.opponent.shiny = Some(false);
            shown
        };
        // 6 of 20 HP is 30 percent. RUN is reached with DOWN and RIGHT.
        let runs = |heal_below_percent| {
            let settings = Settings {
                heal_below_percent,
                ..Settings::default()
            };
            let mut script = Script::new(vec![wild(6); 6], crystal("ROUTE_31", 1, 1));
            clear(&mut Careful::new(&mut script, &settings), 5000).unwrap();
            script.presses.contains(&RIGHT) || script.presses.contains(&DOWN)
        };
        // The same in a hop of the road, on the way through Route 30.
        let hop_runs = |heal_below_percent| {
            let settings = Settings {
                heal_below_percent,
                ..Settings::default()
            };
            let mut shown = vec![crystal("ROUTE_30", 1, 1); 3];
            let mut met = wild(6);
            met.location.clone_from(&shown[0].location);
            shown.extend(vec![met; 6]);
            let mut script = Script::new(shown, crystal("ROUTE_31", 1, 1));
            let mut trip = Trip::new(settings).on_hop(|_: &mut Script, _| Ok(road::Next::Stop));
            let went = fetch_old_rod_with(&mut script, &mut trip).unwrap();
            assert!(matches!(went, Went::Stopped(_)));
            drop(trip);
            assert!(script.next.is_empty());
            script.presses.contains(&RIGHT) || script.presses.contains(&DOWN)
        };
        assert!(hop_runs(50));
        assert!(!hop_runs(30));
        assert!(runs(50));
        assert!(runs(31));
        assert!(!runs(30));
        assert!(!runs(0));
    }

    #[test]
    fn training_that_brings_no_experience_ends_with_an_error() {
        // Each step takes as long as one with a battle that was run from.
        struct Meadow {
            frames: u64,
            step: u8,
            gains: bool,
        }
        impl Driver for Meadow {
            fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
                for segment in segments {
                    self.frames += 60 * u64::from(segment.frames);
                    match segment.keys {
                        k if k == u16::from(RIGHT) => self.step = 1,
                        k if k == u16::from(LEFT) => self.step = 0,
                        _ => {}
                    }
                }
                let mut shown = crystal("ROUTE_31", self.step, 0);
                shown.area = Some(area(&[",,", ".."]));
                let lead = &mut shown.party.as_mut().unwrap()[0];
                let gained = if self.gains { self.frames / 50_000 } else { 0 };
                lead.experience = Some(100 + gained as u32);
                if gained >= 5 {
                    lead.level = 14;
                }
                Ok(shown)
            }

            fn frames(&self) -> u64 {
                self.frames
            }
        }
        let meadow = |gains| {
            let mut driver = Meadow {
                frames: 0,
                step: 0,
                gains,
            };
            let here = key("ROUTE_31").unwrap();
            let current = driver.run(&[]).unwrap();
            let settings = Settings::default();
            let after = train(&mut driver, here, current, |observation| {
                wants_training(observation, 14, &settings)
            });
            (after.map_err(|error| error.to_string()), driver.frames)
        };
        let (after, frames) = meadow(false);
        let error = after.unwrap_err();
        assert!(error.contains("gained no experience"), "{error}");
        assert!(
            (IDLE_TRAINING..IDLE_TRAINING + 20_000).contains(&frames),
            "{frames}"
        );
        // Slow training is still training.
        let (after, frames) = meadow(true);
        assert!(after.is_ok(), "{after:?}");
        assert!(frames > IDLE_TRAINING);
    }

    #[test]
    fn the_errand_runs_only_before_it_was_done() {
        let maps = Maps::new().unwrap();
        let mut new_game = crystal("PLAYERS_HOUSE_2F", 3, 3);
        new_game.party = Some(Vec::new());
        assert!(needs_errand(&maps, &new_game));
        // On the errand's first maps the game's own flag decides. Thrown
        // balls do not restart a finished errand.
        let story = |gave_mystery_egg| {
            Some(Story {
                gave_mystery_egg,
                ..Story::default()
            })
        };
        let mut undone = crystal("ROUTE_29", 50, 8);
        undone.story = story(false);
        assert!(needs_errand(&maps, &undone));
        let mut done = undone.clone();
        done.story = story(true);
        done.bag.as_mut().unwrap().balls.clear();
        assert!(!needs_errand(&maps, &done));
        // In the middle of it, past Route 29, it goes on.
        for map in ["CHERRYGROVE_CITY", "ROUTE_30", "MR_POKEMONS_HOUSE"] {
            let mut middle = crystal(map, 5, 5);
            assert!(!needs_errand(&maps, &middle), "{map}");
            middle.story = story(true);
            assert!(!needs_errand(&maps, &middle), "{map}");
            middle.story = story(false);
            assert!(needs_errand(&maps, &middle), "{map}");
        }
        // Past those maps, or with the flag unread, nothing starts.
        for map in ["ROUTE_32", "VIOLET_CITY", "VIOLET_GYM"] {
            let mut later = crystal(map, 5, 5);
            later.story = story(false);
            assert!(!needs_errand(&maps, &later), "{map}");
        }
        assert!(!needs_errand(&maps, &crystal("ROUTE_29", 50, 8)));
        // The lead is the first member that is not an Egg.
        let mut carrying = crystal("VIOLET_CITY", 5, 5);
        let mut egg = mon(175, [0x12, 0x34], 0);
        egg.egg = true;
        carrying.party.as_mut().unwrap().insert(0, egg);
        assert!(!hurt(&carrying));
        assert_eq!(lead_level(&carrying), Some(10));
    }

    #[test]
    fn the_road_starts_only_on_a_crystal_game_with_a_pokemon_and_a_read_bag() {
        let mut yellow = crystal("ROUTE_29", 1, 1);
        yellow.game_id = "yellow-en-canonical".into();
        let mut empty = crystal("ROUTE_29", 1, 1);
        empty.party = Some(Vec::new());
        let mut no_bag = crystal("ROUTE_29", 1, 1);
        no_bag.bag = None;
        for (shown, why) in [
            (yellow, "Crystal 1.1 only"),
            (empty, "needs a Pokemon"),
            (no_bag, "bag was not read"),
        ] {
            let mut script = Script::new([], shown);
            let error = fetch_old_rod(&mut script).unwrap_err();
            assert!(error.to_string().contains(why), "{error}");
            assert!(script.presses.is_empty(), "{why}");
        }
        // With the rod already in the bag there is nothing to play.
        let mut done = crystal("ROUTE_32_POKECENTER_1F", 1, 5);
        done.bag.as_mut().unwrap().key_items.push(OLD_ROD);
        let mut script = Script::new([], done);
        assert!(fetch_old_rod(&mut script).is_ok());
        assert!(script.presses.is_empty());
        // A full party cannot take the aide's egg. One that already took
        // it is not refused.
        let mut full = crystal("ROUTE_29", 1, 1);
        let one = full.party.as_ref().unwrap()[0].clone();
        full.party = Some(vec![one; 6]);
        full.story = Some(Story::default());
        assert!(no_room_for_egg(&full));
        let mut script = Script::new([], full.clone());
        let error = fetch_old_rod(&mut script).unwrap_err();
        assert!(error.to_string().contains("free party slot"));
        assert!(script.presses.is_empty());
        full.story = Some(Story {
            got_togepi_egg: true,
            ..Story::default()
        });
        assert!(!no_room_for_egg(&full));
        // A map off the road is an error, not a guess.
        let mut script = Script::new([], crystal("GOLDENROD_CITY", 1, 1));
        let error = fetch_old_rod(&mut script).unwrap_err();
        assert!(error.to_string().contains("does not know this map"));
    }
}
