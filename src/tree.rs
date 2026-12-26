//! The Crystal road from Route 32 to a Pokemon that knows Headbutt.
//!
//! English Crystal 1.1 gives TM02 in Ilex Forest, behind a tree that only
//! Cut removes. This plays that road with buttons: Union Cave, Azalea Town,
//! Kurt and the Slowpoke Well, Bugsy, the rival at the west exit, the
//! Farfetch'd in the forest, HM01, the tree, and the man with the TM. Each
//! hop is chosen from the map the player is on, the badges, the lead's
//! moves, and the game's own story flags, so a blackout is walked out of. It
//! ends in Ilex Forest facing a tree that Headbutt can shake. It writes
//! nothing to memory. Map coordinates are pret's at the tables pin.

use crate::{
    Result,
    errand::{SCENE_BUDGET, clear, clear_answering, describe, leg, press, through},
    game::{Game, move_data},
    observation::{AREA_CUT_TREE, AREA_HEADBUTT_TREE, Observation, Scene, Story},
    protocol::Segment,
    road::{self, Careful, Settings, Stage, Trip, Went, arrive, hopped},
    rod::{
        at, beside, face_mark, heal, hurt, key, lead, lead_level, leave_center, marked_row, talk,
        train, worn,
    },
    routine::{A, B, DOWN, Driver, LEFT, RIGHT, START, UP},
    walk::{self, Goal, MapKey},
};
use serde::{Deserialize, Serialize};

/// pret `CUT` and `HEADBUTT` in `constants/move_constants.asm`.
pub const CUT: u8 = 0x0f;
pub const HEADBUTT: u8 = 0x1d;
/// Presses up a pocket before it is read downward. The TM pocket holds at
/// most 57 machines.
const RISE: u8 = 60;
/// The moves the game does not let a Pokemon forget: Cut, Fly, Surf,
/// Strength, Flash, Whirlpool, and Waterfall (pret `HMMoves`).
const HM_MOVES: [u8; 7] = [0x0f, 0x13, 0x39, 0x46, 0x94, 0xfa, 0x7f];
/// pret `HIVEBADGE` is bit 1 of `wJohtoBadges`. Cut needs it outside battle.
const HIVE_BADGE: u8 = 2;
/// Blackouts before the road stops. Each one costs half the player's money.
const BLACKOUTS: u8 = 8;
/// Hops before the road gives up.
const HOP_LIMIT: u32 = 600;
/// The one question on this road that gets YES outside the pack.
const CUT_ASKS: &[&str] = &["Want to use CUT?"];

struct Maps {
    route_32: MapKey,
    route_32_center: MapKey,
    union_cave: MapKey,
    route_33: MapKey,
    azalea: MapKey,
    azalea_center: MapKey,
    kurts_house: MapKey,
    well: MapKey,
    gym: MapKey,
    gate: MapKey,
    forest: MapKey,
}

impl Maps {
    fn new() -> Result<Self> {
        Ok(Self {
            route_32: key("ROUTE_32")?,
            route_32_center: key("ROUTE_32_POKECENTER_1F")?,
            union_cave: key("UNION_CAVE_1F")?,
            route_33: key("ROUTE_33")?,
            azalea: key("AZALEA_TOWN")?,
            azalea_center: key("AZALEA_POKECENTER_1F")?,
            kurts_house: key("KURTS_HOUSE")?,
            well: key("SLOWPOKE_WELL_B1F")?,
            gym: key("AZALEA_GYM")?,
            gate: key("ILEX_FOREST_AZALEA_GATE")?,
            forest: key("ILEX_FOREST")?,
        })
    }
}

/// Whether the lead knows `move_id`, when the party was read.
pub fn knows(observation: &Observation, move_id: u8) -> Option<bool> {
    observation.party.as_ref()?;
    Some(lead(observation).is_some_and(|lead| lead.moves.ids.contains(&move_id)))
}

fn hive_badge(observation: &Observation) -> Option<bool> {
    observation
        .player
        .as_ref()
        .map(|player| player.badges & HIVE_BADGE != 0)
}

/// What this run has done that the game does not show on every map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Road {
    /// Hops on this road so far.
    hops: u32,
    /// The Azalea nurse was visited, so a blackout returns to Azalea.
    healed: bool,
    /// Blackouts on this run.
    blackouts: u8,
    /// The lead trains to this level before it goes on: two above the
    /// level it last blacked out at.
    train_to: u8,
    /// A nurse on this road was visited, so a blackout returns to a map
    /// the road knows and not to Violet City.
    checked_in: bool,
}

impl Road {
    fn wants_training(&self, observation: &Observation, settings: &Settings) -> bool {
        lead_level(observation).is_some_and(|level| level < self.train_to)
            && !worn(observation, settings)
    }

    fn blacked_out(&mut self, after: &Observation) -> Result<()> {
        self.blackouts += 1;
        self.train_to = self
            .train_to
            .max(lead_level(after).unwrap_or(0).saturating_add(2));
        if self.blackouts > BLACKOUTS {
            return Err(format!(
                "The party blacked out {} times. The road stops here: {}",
                self.blackouts,
                describe(after)
            )
            .into());
        }
        Ok(())
    }
}

/// Whether the hop that started on `here` with `money` ended in a blackout.
///
/// The game puts a party that whited out on the tile outside the last
/// Pokemon Center it used, healed, with half its money (pret
/// `data/maps/spawn_points.asm`: Route 32 at (11, 74) and Azalea Town at
/// (15, 10)). The road buys nothing, so money that fell over a hop is a
/// blackout wherever the hop ended: a walk that loses on its own map is
/// put back on that map and walks on. A party with no money to lose is
/// read from the place instead: no walk on this road ends on those tiles
/// except the way out of that Center.
///
/// Limits: two blackouts in one hop count as one, a hop that won more
/// prize money than the blackout took is not read as one, and a party with
/// no money that loses on the spawn map itself is not either.
fn whited_out(maps: &Maps, here: MapKey, money: Option<u32>, after: &Observation) -> bool {
    let poorer = match (money, after.player.as_ref()) {
        (Some(before), Some(player)) => player.money < before,
        _ => false,
    };
    if poorer {
        return true;
    }
    let now = walk::map_key(after);
    let (spawn, center) = if now == Some(maps.azalea) {
        ((15, 10), maps.azalea_center)
    } else if now == Some(maps.route_32) {
        ((11, 74), maps.route_32_center)
    } else {
        return false;
    };
    if at(after) != Some(spawn) {
        return false;
    }
    now != Some(here) && here != center && !hurt(after)
}

/// Where to go next in Azalea Town.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Azalea {
    Center,
    Route33,
    Kurt,
    Well,
    Gym,
    Forest,
}

/// The nurse comes first, so a loss returns here. Kurt has to be spoken to
/// before the well's guard leaves, the well has to be cleared before the
/// gym's guard leaves, and Cut needs Bugsy's badge.
fn azalea_plan(road: &Road, story: &Story, hive: bool, hurt: bool, training: bool) -> Azalea {
    if !road.healed || hurt {
        Azalea::Center
    } else if training {
        Azalea::Route33
    } else if !story.cleared_slowpoke_well {
        if story.kurt_left_for_well {
            Azalea::Well
        } else {
            Azalea::Kurt
        }
    } else if !hive {
        Azalea::Gym
    } else {
        Azalea::Forest
    }
}

/// What to do next in Ilex Forest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Forest {
    /// Talk to the Farfetch'd at this position, 1 to 9.
    Bird(u8),
    Master,
    TeachCut,
    HeadbuttGuy,
    TeachHeadbutt,
    Done,
}

fn forest_plan(story: &Story, cut: bool, headbutt: bool) -> Forest {
    if headbutt {
        Forest::Done
    } else if story.got_tm_headbutt {
        Forest::TeachHeadbutt
    } else if cut {
        Forest::HeadbuttGuy
    } else if story.got_hm_cut {
        Forest::TeachCut
    } else if story.herded_farfetchd {
        Forest::Master
    } else {
        // The game treats any other value as the first position.
        Forest::Bird(match story.farfetchd_position {
            position @ 2..=9 => position,
            _ => 1,
        })
    }
}

/// Where the Farfetch'd stands at each position, and the ways the player
/// may face when talking to it so that it runs on toward the apprentice
/// (pret `IlexForestFarfetchdScript`). Any other facing sends it back.
fn bird(position: u8) -> ((u8, u8), &'static [u8]) {
    match position {
        2 => ((15, 25), &[UP, LEFT, RIGHT]),
        3 => ((20, 24), &[UP, DOWN, RIGHT]),
        4 => ((29, 22), &[DOWN, LEFT, RIGHT]),
        5 => ((28, 31), &[DOWN]),
        6 => ((24, 35), &[UP, DOWN, LEFT]),
        7 => ((22, 31), &[UP, RIGHT]),
        8 => ((15, 29), &[DOWN]),
        9 => ((10, 35), &[UP, LEFT]),
        _ => ((14, 31), &[UP, DOWN, LEFT, RIGHT]),
    }
}

/// The tile to stand on to face `target` while looking `toward`.
fn stand(target: (u8, u8), toward: u8) -> Option<(u8, u8)> {
    let (x, y) = (i32::from(target.0), i32::from(target.1));
    let (x, y) = match toward {
        UP => (x, y + 1),
        DOWN => (x, y - 1),
        LEFT => (x + 1, y),
        _ => (x - 1, y),
    };
    Some((u8::try_from(x).ok()?, u8::try_from(y).ok()?))
}

/// Talk to whoever stands on `target`, facing one of `facings`. The first
/// side that can be reached is used.
fn talk_facing(
    driver: &mut impl Driver,
    map: MapKey,
    target: (u8, u8),
    facings: &[u8],
    questions: &[&str],
) -> Result<Observation> {
    let mut failure = None;
    for &toward in facings {
        let Some(tile) = stand(target, toward) else {
            continue;
        };
        match talk(driver, map, tile, toward, questions) {
            Ok(observation) => return Ok(observation),
            Err(error) => {
                failure = Some(error);
                let observation = clear(driver, SCENE_BUDGET)?;
                if walk::map_key(&observation) != Some(map) {
                    return Ok(observation);
                }
            }
        }
    }
    Err(failure.unwrap_or_else(|| format!("No side of {target:?} to stand on").into()))
}

/// Watches every observation inside one hop so multiple same-map blackouts
/// (such as repeated losses to the Azalea rival) are all counted instead of
/// collapsed into one.
struct CountBlackouts<'a, D> {
    inner: &'a mut D,
    losses: road::Losses,
    blackouts: u32,
}

impl<'a, D: Driver> CountBlackouts<'a, D> {
    fn new(inner: &'a mut D, start: &Observation) -> Self {
        let mut losses = road::Losses::default();
        losses.see(start);
        Self {
            inner,
            losses,
            blackouts: 0,
        }
    }
}

impl<D: Driver> Driver for CountBlackouts<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let observation = self.inner.run(segments)?;
        let before = self.losses.blackouts;
        self.losses.see(&observation);
        self.blackouts += self.losses.blackouts - before;
        Ok(observation)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }

    fn sampled(&self) -> &[u8] {
        self.inner.sampled()
    }

    fn flee_below_percent(&self) -> u8 {
        self.inner.flee_below_percent()
    }
}

/// Walk to `tile`, then step through the warp beside it. In a cave that
/// last step can start a wild battle, which is cleared before the next try.
pub(crate) fn exit(
    driver: &mut impl Driver,
    map: MapKey,
    tile: (u8, u8),
    keys: u8,
) -> Result<Observation> {
    let mut failure = None;
    for _ in 0..4 {
        let beside = leg(driver, map, Goal::Tile(tile.0, tile.1), &[])?;
        if walk::map_key(&beside) != Some(map)
            || at(&beside) != Some((i32::from(tile.0), i32::from(tile.1)))
        {
            return Ok(beside);
        }
        match through(driver, map, keys) {
            Ok(observation) => return Ok(observation),
            Err(error) => {
                failure = Some(error);
                let before_money = beside.player.as_ref().map(|player| player.money);
                let observation = clear(driver, SCENE_BUDGET)?;
                let poorer = matches!(
                    (before_money, observation.player.as_ref()),
                    (Some(before), Some(player)) if player.money < before
                );
                if walk::map_key(&observation) != Some(map) || poorer {
                    return Ok(observation);
                }
            }
        }
    }
    Err(failure.unwrap_or_else(|| "The warp was not reached".into()))
}

/// What one sample of the start menu, the pack, or the teaching screens
/// asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Teach {
    Open,
    Press(u8),
    Done,
}

fn rows_contain(observation: &Observation, needle: &str) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| row.contains(needle)))
}

/// The TM pocket: a row starts with a machine number, `31` or `H1`, then
/// a space or the cursor.
fn machine_rows(rows: &[String]) -> bool {
    // The party list has rows that start the same way: `23 ABLE`.
    if rows.iter().any(|row| row.contains("ABLE")) {
        return false;
    }
    rows.iter().any(|row| {
        let mut characters = row.chars();
        let first = characters.next();
        let second = characters.next();
        let third = characters.next();
        first.is_some_and(|c| c.is_ascii_digit() || c == 'H')
            && second.is_some_and(|c| c.is_ascii_digit())
            && matches!(third, Some(' ' | '▶' | '▷'))
    })
}

/// The move the lead gives up for a new one: its first move with no power,
/// or when every move does damage, the weakest of them. An HM move is
/// never chosen: the game does not let one be forgotten. None when a move
/// is not in the table.
fn forgotten(observation: &Observation) -> Option<usize> {
    let lead = lead(observation)?;
    let mut powers = Vec::new();
    for (slot, &id) in lead.moves.ids.iter().enumerate() {
        if id != 0 && !HM_MOVES.contains(&id) {
            powers.push((move_data(Game::Crystal, id)?.power, slot));
        }
    }
    // The lowest power, and the earliest slot among equals.
    powers.into_iter().min().map(|(_, slot)| slot)
}

/// The next button toward the lead knowing `move_id` from the machine the
/// pack lists under the move's name, `item` ("CUT" or "HEADBUTT"). Every screen is read, never
/// assumed: YES is pressed only on the two questions of teaching.
fn teach_move(observation: &Observation, item: &str, move_id: u8, rising: bool) -> Teach {
    if knows(observation, move_id) == Some(true) {
        return Teach::Done;
    }
    let Some(menu) = observation.menu.as_ref() else {
        return if observation.scene == Scene::Overworld {
            Teach::Open
        } else {
            // Plain text. B advances it and confirms nothing.
            Teach::Press(B)
        };
    };
    let marked = menu.cursor_line.split('▶').nth(1).unwrap_or("").trim();
    let start_menu = ["OPTION", "EXIT"].iter().all(|entry| {
        observation
            .screen_text
            .as_ref()
            .is_some_and(|rows| rows.iter().any(|row| row.trim_end().ends_with(entry)))
    });
    if start_menu {
        return Teach::Press(if marked.starts_with("PACK") { A } else { DOWN });
    }
    let rows = observation.screen_text.as_deref().unwrap_or_default();
    let cursor = rows.iter().position(|row| row.contains('▶'));
    if rows_contain(observation, "Teach which") {
        // The party list. The lead is its first row, and the row under a
        // name says whether that Pokemon is ABLE.
        if menu.current_item > 1 {
            return Teach::Press(UP);
        }
        let able = cursor
            .and_then(|cursor| rows.get(cursor + 1))
            .is_some_and(|row| row.contains("ABLE") && !row.contains("NOT ABLE"));
        // A lead that cannot learn the move is not confirmed. The caller
        // runs out of tries and says so.
        return Teach::Press(if able { A } else { B });
    }
    if marked == "YES" {
        // "Teach CUT to a POKeMON?" and "...make room for CUT?": the
        // question has to be about this machine's move.
        let text = rows
            .iter()
            .flat_map(|row| row.split_whitespace())
            .collect::<Vec<_>>()
            .join(" ");
        let teaching = text.contains(&format!("Teach {item}"))
            || text.contains(&format!("make room for {item}?"));
        return Teach::Press(if teaching { A } else { B });
    }
    if marked == "NO" {
        return Teach::Press(B);
    }
    if rows_contain(observation, "Which move") {
        let Some(slot) = forgotten(observation) else {
            return Teach::Press(B);
        };
        let current = usize::from(menu.current_item).saturating_sub(1);
        return Teach::Press(match current.cmp(&slot) {
            std::cmp::Ordering::Less => DOWN,
            std::cmp::Ordering::Greater => UP,
            std::cmp::Ordering::Equal => A,
        });
    }
    // The TM pocket lists a machine as its number and its move, with the
    // cursor between the two: `H1 CUT`, `49▶FURY CUTTER`.
    if marked == item || marked.starts_with("USE") {
        return Teach::Press(A);
    }
    // The pocket opens where the cursor was left, which can be below.
    let listed = rows
        .iter()
        .position(|row| row.trim_end().ends_with(&format!(" {item}")));
    match (listed, cursor) {
        (Some(listed), Some(cursor)) if listed < cursor => Teach::Press(UP),
        (Some(_), _) => Teach::Press(DOWN),
        // The TM pocket shows five rows. A machine out of view is
        // scrolled to: up to the top first, because the pocket opens
        // where the cursor was left, then down until CANCEL, where the
        // pocket is given up.
        (None, _) if machine_rows(rows) && rising => Teach::Press(UP),
        (None, _) if machine_rows(rows) && marked != "CANCEL" => Teach::Press(DOWN),
        (None, _) => Teach::Press(RIGHT),
    }
}

/// Teach the lead `move_id` from the machine listed under `item` through
/// the pack. Ends on the overworld with the move known.
fn teach(driver: &mut impl Driver, item: &str, move_id: u8) -> Result<Observation> {
    let mut observation = clear(driver, SCENE_BUDGET)?;
    // The party list is answered on its first row, so the lead has to be
    // there. An Egg in front of it cannot learn anything.
    if observation
        .party
        .as_ref()
        .and_then(|party| party.first())
        .is_none_or(|first| first.egg)
    {
        return Err(format!(
            "The first party member has to be the Pokemon that learns {item}: {}",
            describe(&observation)
        )
        .into());
    }
    if lead(&observation).is_some_and(|lead| lead.moves.ids.iter().all(|&id| id != 0))
        && forgotten(&observation).is_none()
    {
        return Err(format!(
            "The lead has no move the road can give up for {item}: {}",
            describe(&observation)
        )
        .into());
    }
    let mut pockets = 0u8;
    // Presses toward the top of a pocket that does not show the machine.
    let mut risen = 0u8;
    for _ in 0..400 {
        let step = teach_move(&observation, item, move_id, risen < RISE);
        if step == Teach::Press(UP) && risen < RISE {
            risen += 1;
        }
        observation = match step {
            Teach::Done => {
                for _ in 0..40 {
                    if observation.scene == Scene::Overworld && observation.menu.is_none() {
                        return Ok(observation);
                    }
                    observation = driver.run(&press(B))?;
                }
                return Err(format!("The pack did not close: {}", describe(&observation)).into());
            }
            Teach::Open => driver.run(&[
                Segment {
                    keys: u16::from(START),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 30,
                },
            ])?,
            Teach::Press(keys) => {
                if keys == RIGHT {
                    risen = 0;
                    pockets += 1;
                    if pockets > 8 {
                        return Err(format!(
                            "No machine for {item} in the pack: {}",
                            describe(&observation)
                        )
                        .into());
                    }
                }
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
                next
            }
        };
    }
    Err(format!("{item} was not taught: {}", describe(&observation)).into())
}

/// Cut the nearest small tree that can be reached. Ends on the overworld.
fn cut_tree(driver: &mut impl Driver, map: MapKey) -> Result<Observation> {
    let mut observation = clear(driver, SCENE_BUDGET)?;
    for (tile, toward) in beside(&observation, AREA_CUT_TREE).into_iter().take(8) {
        let Ok(standing) = leg(driver, map, Goal::Tile(tile.0, tile.1), &[]) else {
            observation = clear(driver, SCENE_BUDGET)?;
            continue;
        };
        if walk::map_key(&standing) != Some(map) {
            return Ok(standing);
        }
        observation = walk::tap(driver, toward)?;
        if observation.scene != Scene::Overworld {
            observation = clear(driver, SCENE_BUDGET)?;
        }
        if at(&observation) != Some((i32::from(tile.0), i32::from(tile.1)))
            || observation.ahead() != Some(AREA_CUT_TREE)
        {
            continue;
        }
        driver.run(&press(A))?;
        observation = clear_answering(driver, SCENE_BUDGET, CUT_ASKS)?;
        if observation.ahead() != Some(AREA_CUT_TREE) {
            return Ok(observation);
        }
    }
    Err(format!("No tree was cut: {}", describe(&observation)).into())
}

/// One step of the forest, from the story flags and the lead's moves.
fn forest(
    driver: &mut impl Driver,
    here: MapKey,
    current: &Observation,
    story: &Story,
    hive: bool,
) -> Result<Observation> {
    let cut = knows(current, CUT) == Some(true);
    let headbutt = knows(current, HEADBUTT) == Some(true);
    match forest_plan(story, cut, headbutt) {
        Forest::Bird(position) => {
            let (tile, facings) = bird(position);
            talk_facing(driver, here, tile, facings, &[])
        }
        // The master stands at (5, 28) once the bird is back, with the bird
        // on his right.
        Forest::Master => talk_facing(driver, here, (5, 28), &[UP, DOWN, RIGHT, LEFT], &[]),
        Forest::TeachCut => teach(driver, "CUT", CUT),
        Forest::HeadbuttGuy => {
            if !hive {
                return Err(format!(
                    "Cut needs the Hive Badge outside battle: {}",
                    describe(current)
                )
                .into());
            }
            // He stands at (15, 14), behind the small tree.
            let all = [LEFT, UP, DOWN, RIGHT];
            match talk_facing(driver, here, (15, 14), &all, &[]) {
                Ok(observation) => Ok(observation),
                Err(_) => {
                    let after = cut_tree(driver, here)?;
                    if walk::map_key(&after) != Some(here) {
                        return Ok(after);
                    }
                    talk_facing(driver, here, (15, 14), &all, &[])
                }
            }
        }
        Forest::TeachHeadbutt => teach(driver, "HEADBUTT", HEADBUTT),
        Forest::Done => clear(driver, SCENE_BUDGET),
    }
}

/// One hop toward Headbutt, from whichever map the player is on.
fn hop(
    driver: &mut impl Driver,
    maps: &Maps,
    here: MapKey,
    current: Observation,
    road: &mut Road,
    settings: &Settings,
) -> Result<Observation> {
    let story = current
        .story
        .ok_or("The story flags were not read on the road")?;
    let hive = hive_badge(&current).ok_or("The badges were not read on the road")?;
    let training = road.wants_training(&current, settings);
    if here == maps.route_32_center || here == maps.azalea_center {
        let mut observation = current;
        if hurt(&observation) || !road.checked_in || (here == maps.azalea_center && !road.healed) {
            observation = heal(driver, here)?;
            if walk::map_key(&observation) != Some(here) {
                return Ok(observation);
            }
        }
        road.checked_in = true;
        if here == maps.azalea_center {
            road.healed = true;
        }
        return leave_center(driver, here);
    }
    if here == maps.route_32 {
        if training {
            return train(driver, here, current, |observation| {
                road.wants_training(observation, settings)
            });
        }
        if worn(&current, settings) || !road.checked_in {
            // The Center's door is at (11, 73). The first visit makes it
            // the place a blackout in Union Cave returns to.
            return exit(driver, here, (11, 74), UP);
        }
        // The mouth of Union Cave is at (6, 79), entered from the south.
        return exit(driver, here, (6, 80), UP);
    }
    if here == maps.union_cave {
        // The way out to Route 33 is at (17, 31).
        return exit(driver, here, (17, 30), DOWN);
    }
    if here == maps.route_33 {
        if training {
            return train(driver, here, current, |observation| {
                road.wants_training(observation, settings)
            });
        }
        // The cave mouth at (11, 9) is a warp, and the ground drawn above
        // it is not a way west.
        return leg(driver, here, Goal::Edge(LEFT), &[(11, 9)]);
    }
    if here == maps.azalea {
        let (tile, keys) = match azalea_plan(road, &story, hive, hurt(&current), training) {
            Azalea::Center => ((15, 10), UP),
            Azalea::Route33 => return leg(driver, here, Goal::Edge(RIGHT), &[]),
            Azalea::Kurt => ((9, 6), UP),
            Azalea::Well => ((31, 8), UP),
            Azalea::Gym => ((10, 16), UP),
            // The gate's doors are at (2, 10) and (2, 11). The rival steps
            // out at (5, 10).
            Azalea::Forest => ((3, 10), LEFT),
        };
        return exit(driver, here, tile, keys);
    }
    if here == maps.kurts_house {
        if !story.cleared_slowpoke_well && !story.kurt_left_for_well {
            // Kurt stands at (3, 2) and runs to the well when spoken to.
            let after = talk(driver, here, (3, 3), UP, &[])?;
            if walk::map_key(&after) != Some(here) {
                return Ok(after);
            }
        }
        return leave_center(driver, here);
    }
    if here == maps.well {
        if story.cleared_slowpoke_well {
            // The ladder is at (17, 15).
            return leg(driver, here, Goal::Tile(17, 15), &[]);
        }
        // The last Rocket stands at (5, 2) looking down. Beating him ends
        // the scene, and the game carries the player to Kurt's house.
        return talk(driver, here, (5, 3), UP, &[]);
    }
    if here == maps.gym {
        if hive {
            return exit(driver, here, (4, 15), DOWN);
        }
        // Bugsy stands at (5, 7) and asks nothing.
        return talk_facing(driver, here, (5, 7), &[UP, LEFT, RIGHT, DOWN], &[]);
    }
    if here == maps.gate {
        // West mats at (0, 4) and (0, 5) lead into the forest, east mats
        // at (9, 4) and (9, 5) back to Azalea Town.
        if hive && !training && !worn(&current, settings) {
            return exit(driver, here, (0, 4), LEFT);
        }
        return exit(driver, here, (9, 4), RIGHT);
    }
    if here == maps.forest {
        if worn(&current, settings) && knows(&current, HEADBUTT) != Some(true) {
            // The gate back to Azalea Town is on the east side at (3, 42) and
            // (3, 43), left by stepping right.
            return exit(driver, here, (3, 42), RIGHT);
        }
        return forest(driver, here, &current, &story, hive);
    }
    Err(format!("The road does not know this map: {}", describe(&current)).into())
}

/// Play from anywhere between Route 32 and Ilex Forest until the lead knows
/// Headbutt. Ends in Ilex Forest.
pub fn learn_headbutt(driver: &mut impl Driver) -> Result<Observation> {
    learn_headbutt_with(driver, &mut Trip::default()).map(road::arrived)
}

/// `learn_headbutt` with settings, a memory, and a stop after each hop.
pub fn learn_headbutt_with<D: Driver>(driver: &mut D, trip: &mut Trip<'_, D>) -> Result<Went> {
    let maps = Maps::new()?;
    // The game is checked on a sample that presses nothing.
    let first = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if first.game_id != Game::Crystal.id() {
        return Err("The road to Headbutt is English Crystal 1.1 only".into());
    }
    let mut observation = clear(&mut Careful::new(driver, &trip.settings), SCENE_BUDGET)?;
    trip.memory.stage = Stage::Headbutt;
    loop {
        match knows(&observation, HEADBUTT) {
            Some(true) => return Ok(Went::Arrived(observation)),
            Some(false) => {}
            None => return Err("The party was not read on the road".into()),
        }
        let Some(here) = walk::map_key(&observation) else {
            return Err(format!("No place on the road: {}", describe(&observation)).into());
        };
        let road = &mut trip.memory.tree;
        if road.hops >= HOP_LIMIT {
            return Err(format!("The road did not finish: {}", describe(&observation)).into());
        }
        road.hops += 1;
        let money = observation.player.as_ref().map(|player| player.money);
        let mut careful = Careful::new(driver, &trip.settings);
        let mut watched = CountBlackouts::new(&mut careful, &observation);
        observation = hop(&mut watched, &maps, here, observation, road, &trip.settings)?;
        if observation.scene != Scene::Overworld
            || observation.story.is_none()
            || observation.player.is_none()
            || observation.party.is_none()
        {
            observation = clear(&mut watched, SCENE_BUDGET)?;
        }
        let blackouts =
            watched
                .blackouts
                .max(u32::from(whited_out(&maps, here, money, &observation)));
        for _ in 0..blackouts {
            road.blacked_out(&observation)?;
        }
        hopped!(trip, driver, observation);
    }
}

/// The whole road: the Old Rod road first when the rod is not in the bag,
/// then Headbutt, and the player in Ilex Forest facing a tree that Headbutt
/// can shake. Does not save.
pub fn reach_ilex_forest_with_headbutt(
    driver: &mut impl Driver,
    starter: crate::search::CrystalStarter,
) -> Result<Observation> {
    reach_ilex_forest_with_headbutt_with(driver, starter, &mut Trip::default()).map(road::arrived)
}

/// `reach_ilex_forest_with_headbutt` with settings, a memory, and a stop
/// after each hop. A trip that has a memory goes on with the part it was on.
pub fn reach_ilex_forest_with_headbutt_with<D: Driver>(
    driver: &mut D,
    starter: crate::search::CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    trip.memory.not_past(Stage::Tree, "headbutt")?;
    let maps = Maps::new()?;
    if trip.memory.stage == Stage::Start {
        let current = crate::routine::continue_saved_game(driver, 8000)?;
        if crate::rod::has_rod(&current) == Some(true) {
            trip.memory.stage = Stage::Headbutt;
        }
    }
    if trip.memory.stage < Stage::Headbutt {
        let observation = arrive!(crate::rod::reach_route_32_with_rod_with(
            driver, starter, trip
        )?);
        hopped!(trip, driver, observation);
    }
    if trip.memory.stage == Stage::Headbutt {
        let observation = arrive!(learn_headbutt_with(driver, trip)?);
        if walk::map_key(&observation) != Some(maps.forest) {
            return Err(format!(
                "Expected Ilex Forest with Headbutt: {}",
                describe(&observation)
            )
            .into());
        }
        trip.memory.stage = Stage::Tree;
        hopped!(trip, driver, observation);
    }
    let observation = face_mark(driver, maps.forest, AREA_HEADBUTT_TREE)?;
    trip.memory.stage = Stage::DayCare;
    Ok(Went::Arrived(observation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::{Location, Menu, Player};
    use crate::rod::mark;
    use crate::testkit::{Script, battle, mon, overworld};

    const TACKLE: u8 = 33;
    const LEER: u8 = 43;
    const SMOKESCREEN: u8 = 108;
    const EMBER: u8 = 52;

    /// A Crystal overworld on `map` with a level 20 lead that knows Tackle,
    /// Leer, SmokeScreen, and Ember, and with the story flags read.
    fn crystal(map: &str, x: u8, y: u8) -> Observation {
        let mut lead = mon(156, [0x12, 0x34], 60);
        lead.level = 20;
        lead.moves.ids = [TACKLE, LEER, SMOKESCREEN, EMBER];
        let mut observation = overworld(vec![lead], 5);
        observation.game_id = Game::Crystal.id().into();
        let (group, number) = crate::game::methods::map_key(map).unwrap();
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
            badges: 1,
        });
        observation.story = Some(Story::default());
        observation
    }

    fn screen(rows: &[&str], current_item: u8) -> Observation {
        let mut observation = crystal("ILEX_FOREST", 5, 29);
        observation.scene = Scene::Scripted;
        observation.screen_text = Some(rows.iter().map(|row| (*row).to_owned()).collect());
        observation.menu = rows.iter().find(|row| row.contains('▶')).map(|row| Menu {
            cursor_line: row.trim().to_owned(),
            current_item,
            max_item: 0,
        });
        observation
    }

    #[test]
    fn azalea_town_is_planned_from_the_story_the_badge_and_the_lead() {
        let mut road = Road::default();
        let mut story = Story::default();
        // The nurse first, whatever else is true.
        assert_eq!(
            azalea_plan(&road, &story, true, false, false),
            Azalea::Center
        );
        road.healed = true;
        assert_eq!(
            azalea_plan(&road, &story, false, true, false),
            Azalea::Center
        );
        // Kurt, then the well, then the gym, then the forest.
        assert_eq!(
            azalea_plan(&road, &story, false, false, false),
            Azalea::Kurt
        );
        story.kurt_left_for_well = true;
        assert_eq!(
            azalea_plan(&road, &story, false, false, false),
            Azalea::Well
        );
        story.cleared_slowpoke_well = true;
        assert_eq!(azalea_plan(&road, &story, false, false, false), Azalea::Gym);
        assert_eq!(
            azalea_plan(&road, &story, true, false, false),
            Azalea::Forest
        );
        // A lead that has to train goes back to the grass on Route 33.
        assert_eq!(
            azalea_plan(&road, &story, true, false, true),
            Azalea::Route33
        );
    }

    #[test]
    fn the_forest_is_planned_from_the_flags_and_the_moves() {
        let mut story = Story::default();
        // The game treats position 0 as the first.
        assert_eq!(forest_plan(&story, false, false), Forest::Bird(1));
        story.farfetchd_position = 7;
        assert_eq!(forest_plan(&story, false, false), Forest::Bird(7));
        story.farfetchd_position = 10;
        story.herded_farfetchd = true;
        assert_eq!(forest_plan(&story, false, false), Forest::Master);
        story.got_hm_cut = true;
        assert_eq!(forest_plan(&story, false, false), Forest::TeachCut);
        assert_eq!(forest_plan(&story, true, false), Forest::HeadbuttGuy);
        story.got_tm_headbutt = true;
        assert_eq!(forest_plan(&story, true, false), Forest::TeachHeadbutt);
        assert_eq!(forest_plan(&story, true, true), Forest::Done);
    }

    #[test]
    fn the_bird_is_only_spoken_to_from_a_side_that_sends_it_on() {
        // pret `IlexForestFarfetchdScript`: the facings that send the bird
        // back, which the table must leave out.
        let back: [(u8, &[u8]); 8] = [
            (2, &[DOWN]),
            (3, &[LEFT]),
            (4, &[UP]),
            (5, &[UP, LEFT, RIGHT]),
            (6, &[RIGHT]),
            (7, &[DOWN, LEFT]),
            (8, &[UP, LEFT, RIGHT]),
            (9, &[DOWN, RIGHT]),
        ];
        for (position, wrong) in back {
            let (_, facings) = bird(position);
            assert!(!facings.is_empty());
            assert_eq!(facings.len() + wrong.len(), 4, "position {position}");
            for facing in wrong {
                assert!(!facings.contains(facing), "position {position}");
            }
        }
        assert_eq!(bird(1), ((14, 31), &[UP, DOWN, LEFT, RIGHT][..]));
        assert_eq!(bird(5).0, (28, 31));
        // Facing DOWN means standing above, and so on.
        assert_eq!(stand((28, 31), DOWN), Some((28, 30)));
        assert_eq!(stand((28, 31), UP), Some((28, 32)));
        assert_eq!(stand((28, 31), LEFT), Some((29, 31)));
        assert_eq!(stand((28, 31), RIGHT), Some((27, 31)));
        assert_eq!(stand((0, 0), RIGHT), None);
    }

    #[test]
    fn a_machine_is_taught_by_reading_each_screen() {
        // Rows as the commercial ROM showed them.
        let pocket = [
            "31▶MUD-SLAP",
            "× 1",
            "49 FURY CUTTER",
            "× 1",
            "H1 CUT",
            "CANCEL",
        ];
        assert_eq!(
            teach_move(&screen(&pocket, 1), "CUT", CUT, false),
            Teach::Press(DOWN)
        );
        // FURY CUTTER is not CUT.
        let cutter = [
            "31 MUD-SLAP",
            "× 1",
            "49▶FURY CUTTER",
            "× 1",
            "H1 CUT",
            "CANCEL",
        ];
        assert_eq!(
            teach_move(&screen(&cutter, 2), "CUT", CUT, false),
            Teach::Press(DOWN)
        );
        let on_cut = [
            "02 HEADBUTT",
            "× 1",
            "31 MUD-SLAP",
            "× 1",
            "H1▶CUT",
            "CANCEL",
        ];
        assert_eq!(
            teach_move(&screen(&on_cut, 4), "CUT", CUT, false),
            Teach::Press(A)
        );
        // The pocket opens where the cursor was left, below the new machine.
        assert_eq!(
            teach_move(&screen(&on_cut, 4), "HEADBUTT", HEADBUTT, false),
            Teach::Press(UP)
        );
        // Another pocket: move on.
        let items = ["▶POTION", "× 1", "CANCEL"];
        assert_eq!(
            teach_move(&screen(&items, 1), "CUT", CUT, false),
            Teach::Press(RIGHT)
        );
        let submenu = ["H1▷CUT", "CANCE ▶USE", "QUIT"];
        assert_eq!(
            teach_move(&screen(&submenu, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        // YES only for the two questions of teaching.
        let teach = ["H1▷CUT", "CANCEL ▶YES", "NO", "Teach CUT", "to a POK MON?"];
        assert_eq!(
            teach_move(&screen(&teach, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        // The same question about another machine is not this one's.
        assert_eq!(
            teach_move(&screen(&teach, 1), "HEADBUTT", HEADBUTT, false),
            Teach::Press(B)
        );
        // A machine below the five rows shown is scrolled to, and the
        // pocket is left only at CANCEL.
        assert_eq!(
            teach_move(&screen(&pocket, 1), "HEADBUTT", HEADBUTT, false),
            Teach::Press(DOWN)
        );
        // First up to the top, where the cursor may have been left low.
        assert_eq!(
            teach_move(&screen(&pocket, 1), "HEADBUTT", HEADBUTT, true),
            Teach::Press(UP)
        );
        // A lead named YES is still the first row of the party list.
        let named = ["▶YES", "23 ABLE", "CANCEL", "Teach which PKMN?"];
        assert_eq!(
            teach_move(&screen(&named, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        // Party rows are not machine rows.
        let list = ["▶  QUILAVA", "23 ABLE", "CANCEL"];
        let rows: Vec<String> = list.iter().map(|row| (*row).to_owned()).collect();
        assert!(!machine_rows(&rows));
        let at_cancel = ["31 MUD-SLAP", "× 1", "H1 CUT", "▶CANCEL"];
        assert_eq!(
            teach_move(&screen(&at_cancel, 3), "HEADBUTT", HEADBUTT, false),
            Teach::Press(RIGHT)
        );
        let room = ["▷  QUILAVA", "▶YES", "NO", "move to make room", "for CUT?"];
        assert_eq!(
            teach_move(&screen(&room, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        let other = ["▶YES", "NO", "Want to buy a", "SLOWPOKETAIL?"];
        assert_eq!(
            teach_move(&screen(&other, 1), "CUT", CUT, false),
            Teach::Press(B)
        );
        let on_no = ["YES", "▶NO", "Teach CUT", "to a POK MON?"];
        assert_eq!(
            teach_move(&screen(&on_no, 2), "CUT", CUT, false),
            Teach::Press(B)
        );
        // The lead is the first row of the party list.
        let party = [
            "▶  QUILAVA",
            "23 ABLE",
            "EGG",
            "CANCEL",
            "Teach which PKMN?",
        ];
        assert_eq!(
            teach_move(&screen(&party, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        assert_eq!(
            teach_move(&screen(&party, 2), "CUT", CUT, false),
            Teach::Press(UP)
        );
        // Another member that cannot learn it does not stop the lead, and
        // a lead whose name starts with NO is still the lead.
        let two = [
            "▶  NOCTOWL",
            "23 ABLE",
            "MAGIKARP",
            "10 NOT ABLE",
            "CANCEL",
            "Teach which PKMN?",
        ];
        assert_eq!(
            teach_move(&screen(&two, 1), "CUT", CUT, false),
            Teach::Press(A)
        );
        // The first move with no power is given up: Leer, the second.
        let forget = [
            "▷  QUILAVA",
            "▶TACKLE",
            "LEER",
            "SMOKESCREEN",
            "EMBER",
            "Which move should",
            "be forgotten?",
        ];
        assert_eq!(forgotten(&screen(&forget, 1)), Some(1));
        assert_eq!(
            teach_move(&screen(&forget, 1), "CUT", CUT, false),
            Teach::Press(DOWN)
        );
        assert_eq!(
            teach_move(&screen(&forget, 2), "CUT", CUT, false),
            Teach::Press(A)
        );
        assert_eq!(
            teach_move(&screen(&forget, 3), "CUT", CUT, false),
            Teach::Press(UP)
        );
        // Plain text is advanced with B, the overworld opens the menu, and
        // a lead that knows the move is done.
        assert_eq!(
            teach_move(&screen(&["Booted up an HM."], 0), "CUT", CUT, false),
            Teach::Press(B)
        );
        let field = crystal("ILEX_FOREST", 5, 29);
        assert_eq!(teach_move(&field, "CUT", CUT, false), Teach::Open);
        let mut taught = field;
        taught.party.as_mut().unwrap()[0].moves.ids[1] = CUT;
        assert_eq!(teach_move(&taught, "CUT", CUT, false), Teach::Done);
        assert_eq!(knows(&taught, CUT), Some(true));
        assert_eq!(knows(&taught, HEADBUTT), Some(false));
        taught.party = None;
        assert_eq!(knows(&taught, CUT), None);
    }

    #[test]
    fn an_egg_in_front_or_a_lead_that_cannot_learn_is_not_confirmed() {
        let mut egg_first = crystal("ILEX_FOREST", 5, 29);
        let mut egg = mon(175, [0x12, 0x34], 0);
        egg.egg = true;
        egg_first.party.as_mut().unwrap().insert(0, egg);
        let mut script = Script::new([], egg_first);
        let error = teach(&mut script, "CUT", CUT).unwrap_err();
        assert!(error.to_string().contains("first party member"));
        assert!(script.presses.is_empty());
        let unable = [
            "▶  QUILAVA",
            "23 NOT ABLE",
            "PIDGEY",
            " 5 ABLE",
            "Teach which PKMN?",
        ];
        assert_eq!(
            teach_move(&screen(&unable, 1), "CUT", CUT, false),
            Teach::Press(B)
        );
    }

    #[test]
    fn the_weakest_move_is_given_up_when_every_move_does_damage() {
        const SCRATCH: u8 = 10;
        const RAGE: u8 = 99;
        const WATER_GUN: u8 = 55;
        // Croconaw after Cut took Leer's place: Rage is the weakest. Cut
        // is stronger than nothing here, and it is never offered anyway.
        let mut croconaw = crystal("ILEX_FOREST", 5, 29);
        croconaw.party.as_mut().unwrap()[0].moves.ids = [SCRATCH, CUT, RAGE, WATER_GUN];
        assert_eq!(forgotten(&croconaw), Some(2));
        // Flash has no power and is an HM move, so it is passed over.
        const FLASH: u8 = 148;
        croconaw.party.as_mut().unwrap()[0].moves.ids = [SCRATCH, CUT, FLASH, WATER_GUN];
        assert_eq!(forgotten(&croconaw), Some(0));
        // Equal power: the earliest slot.
        croconaw.party.as_mut().unwrap()[0].moves.ids = [SCRATCH, CUT, WATER_GUN, EMBER];
        assert_eq!(forgotten(&croconaw), Some(0));
        // A move with no power still goes first, wherever it is.
        croconaw.party.as_mut().unwrap()[0].moves.ids = [SCRATCH, CUT, WATER_GUN, LEER];
        assert_eq!(forgotten(&croconaw), Some(3));
        // An id outside the table decides nothing, and nothing is pressed.
        croconaw.party.as_mut().unwrap()[0].moves.ids = [SCRATCH, CUT, 255, LEER];
        assert_eq!(forgotten(&croconaw), None);
        let mut script = Script::new([], croconaw);
        let error = teach(&mut script, "HEADBUTT", HEADBUTT).unwrap_err();
        assert!(error.to_string().contains("no move the road can give up"));
        assert!(script.presses.is_empty());
    }

    #[test]
    fn a_blackout_is_read_from_the_spawn_tile_and_the_money() {
        let maps = Maps::new().unwrap();
        let rich = |mut observation: Observation, money| {
            observation.player.as_mut().unwrap().money = money;
            observation
        };
        // Lost in the gym: outside the Azalea Center, healed, half the money.
        let outside = rich(crystal("AZALEA_TOWN", 15, 10), 500);
        assert!(whited_out(&maps, maps.gym, Some(1000), &outside));
        // With no money to lose, the place and the full HP still say so.
        let broke = rich(crystal("AZALEA_TOWN", 15, 10), 0);
        assert!(whited_out(&maps, maps.well, Some(0), &broke));
        // Lost to the rival in Azalea Town itself: the money fell.
        assert!(whited_out(&maps, maps.azalea, Some(1000), &outside));
        // Walking out of the Center ends on the same tile and is not one.
        let left = rich(crystal("AZALEA_TOWN", 15, 10), 1000);
        assert!(!whited_out(&maps, maps.azalea_center, Some(1000), &left));
        // Nor is a stop there on a walk across town, or a win that paid.
        assert!(!whited_out(&maps, maps.azalea, Some(1000), &left));
        let paid = rich(crystal("AZALEA_TOWN", 15, 10), 1400);
        assert!(!whited_out(&maps, maps.azalea, Some(1000), &paid));
        // A walk that lost to the rival on its own map was put back and
        // walked on into the gate: the money still says so.
        let gate = rich(crystal("ILEX_FOREST_AZALEA_GATE", 9, 4), 500);
        assert!(whited_out(&maps, maps.azalea, Some(1000), &gate));
        // With the money unchanged or unread, another tile or map is not
        // a spawn point.
        let elsewhere = rich(crystal("AZALEA_TOWN", 9, 6), 1000);
        assert!(!whited_out(&maps, maps.gym, Some(1000), &elsewhere));
        assert!(!whited_out(&maps, maps.gym, None, &elsewhere));
        let cave = rich(crystal("UNION_CAVE_1F", 15, 10), 1000);
        assert!(!whited_out(&maps, maps.route_32, Some(1000), &cave));
        // Union Cave returns to Route 32 once its Center was visited.
        let route = rich(crystal("ROUTE_32", 11, 74), 500);
        assert!(whited_out(&maps, maps.union_cave, Some(1000), &route));
        assert!(!whited_out(&maps, maps.route_32_center, Some(500), &route));
    }

    #[test]
    fn a_blackout_raises_the_level_the_lead_trains_to() {
        let mut road = Road::default();
        let settings = Settings::default();
        let lead = crystal("AZALEA_POKECENTER_1F", 3, 3);
        assert!(!road.wants_training(&lead, &settings));
        road.blacked_out(&lead).unwrap();
        assert_eq!(road.train_to, 22);
        assert!(road.wants_training(&lead, &settings));
        // Not while it needs the nurse.
        let mut worn_out = lead.clone();
        worn_out.party.as_mut().unwrap()[0].hp = 1;
        assert!(!road.wants_training(&worn_out, &settings));
        // Unless the healing limit that was set lets it go on.
        let brave = Settings {
            heal_below_percent: 0,
            ..settings
        };
        assert!(road.wants_training(&worn_out, &brave));
        for _ in 1..BLACKOUTS {
            road.blacked_out(&lead).unwrap();
        }
        let error = road.blacked_out(&lead).unwrap_err();
        assert!(error.to_string().contains("blacked out 9 times"));
    }

    #[test]
    fn a_hop_runs_from_battles_only_below_the_healing_limit() {
        let runs = |heal_below_percent| {
            let settings = Settings {
                heal_below_percent,
                ..Settings::default()
            };
            let route = crystal("ROUTE_33", 5, 5);
            let mut met = battle(
                &route,
                mon(21, [0x11, 0x11], 9),
                &["▶FIGHT  PKMN", " PACK   RUN"],
            );
            let open = met.battle.as_mut().unwrap();
            // 30 percent.
            (open.player.hp, open.player.max_hp) = (6, 20);
            open.opponent.shiny = Some(false);
            let mut shown = vec![route; 3];
            shown.extend(vec![met; 6]);
            let mut script = Script::new(shown, crystal("AZALEA_TOWN", 30, 9));
            let mut trip = Trip::new(settings).on_hop(|_: &mut Script, _| Ok(road::Next::Stop));
            let went = learn_headbutt_with(&mut script, &mut trip).unwrap();
            assert!(matches!(went, Went::Stopped(_)));
            drop(trip);
            assert!(script.next.is_empty());
            script.presses.contains(&RIGHT) || script.presses.contains(&DOWN)
        };
        assert!(runs(50));
        assert!(!runs(30));
    }

    #[test]
    fn the_road_can_be_stopped_where_headbutt_is_learned() {
        let mut taught = crystal("ILEX_FOREST", 5, 29);
        taught.party.as_mut().unwrap()[0].moves.ids[1] = HEADBUTT;
        taught.bag.as_mut().unwrap().key_items = vec![crate::rod::OLD_ROD];
        let mut driver = Script::new([], taught.clone());
        let mut trip = Trip::default().on_hop(|_: &mut Script, _| Ok(road::Next::Stop));
        let starter = crate::search::CrystalStarter::Totodile;
        let went = reach_ilex_forest_with_headbutt_with(&mut driver, starter, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(taught));
        assert_eq!(trip.memory.stage(), Stage::Tree);
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn each_hop_is_counted_and_a_blackout_is_remembered_before_the_callback() {
        // From Route 33 into Azalea Town, healed and with half the money.
        let mut route = crystal("ROUTE_33", 5, 5);
        route.player.as_mut().unwrap().money = 1000;
        let mut town = crystal("AZALEA_TOWN", 15, 10);
        town.player.as_mut().unwrap().money = 500;
        let mut told = Vec::new();
        let mut trip = Trip::default().on_hop(|driver: &mut Script, hop: &road::Hop<'_>| {
            told.push((driver.frames, hop.memory.tree.clone()));
            Ok(road::Next::Stop)
        });
        let mut driver = Script::new(vec![route; 4], town.clone());
        let went = learn_headbutt_with(&mut driver, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(town));
        let memory = trip.memory.clone();
        drop(trip);
        assert_eq!(told, [(driver.frames, memory.tree.clone())]);
        assert_eq!(memory.stage(), Stage::Headbutt);
        assert_eq!(memory.tree.hops, 1);
        assert_eq!((memory.tree.blackouts, memory.tree.train_to), (1, 22));
    }

    #[test]
    fn multiple_same_map_blackouts_in_one_hop_are_all_counted() {
        let mut start = crystal("AZALEA_TOWN", 5, 10);
        start.player.as_mut().unwrap().money = 1000;
        let mut lost = battle(&start, mon(159, [0x11, 0x11], 40), &["▶FIGHT"]);
        lost.game_id = Game::Crystal.id().into();
        lost.location = start.location.clone();
        lost.player = start.player.clone();
        lost.story = start.story;
        lost.battle.as_mut().unwrap().player.hp = 0;
        lost.party.as_mut().unwrap()[0].hp = 0;
        let mut after_first = crystal("AZALEA_TOWN", 15, 10);
        after_first.player.as_mut().unwrap().money = 500;
        let mut lost_again = lost.clone();
        lost_again.player.as_mut().unwrap().money = 500;
        let mut after_second = crystal("AZALEA_TOWN", 15, 10);
        after_second.player.as_mut().unwrap().money = 250;
        let mut script = Script::new(
            vec![lost, after_first.clone(), lost_again, after_second.clone()],
            after_second,
        );
        let mut watched = CountBlackouts::new(&mut script, &start);
        for _ in 0..4 {
            watched.run(&[Segment { keys: 0, frames: 2 }]).unwrap();
        }
        assert_eq!(watched.blackouts, 2);
        let mut road = Road::default();
        for _ in 0..watched.blackouts {
            road.blacked_out(&after_first).unwrap();
        }
        assert_eq!((road.blackouts, road.train_to), (2, 22));
    }

    #[test]
    fn a_same_map_blackout_stops_a_leg_immediately() {
        let mut town = crystal("AZALEA_TOWN", 5, 10);
        town.player.as_mut().unwrap().money = 1000;
        let mut area = vec![".".repeat(30); 30];
        area[16].replace_range(9..14, ".....");
        town.area = Some(area.clone());
        let mut in_battle = battle(&town, mon(159, [0x11, 0x11], 40), &["▶FIGHT"]);
        in_battle.game_id = Game::Crystal.id().into();
        in_battle.location = town.location.clone();
        in_battle.player = town.player.clone();
        in_battle.area = Some(area.clone());
        let mut respawned = crystal("AZALEA_TOWN", 15, 10);
        respawned.player.as_mut().unwrap().money = 500;
        respawned.area = Some(area);
        let mut script = Script::new(vec![in_battle, respawned.clone()], respawned);
        let maps = Maps::new().unwrap();
        let after = leg(&mut script, maps.azalea, Goal::Tile(3, 10), &[]).unwrap();
        assert_eq!(at(&after), Some((15, 10)));
        assert_eq!(after.player.unwrap().money, 500);
    }

    #[test]
    fn the_road_starts_only_on_crystal_and_only_on_its_own_maps() {
        let mut yellow = crystal("ROUTE_32", 5, 5);
        yellow.game_id = Game::Yellow.id().into();
        // Text is up, which `clear` would answer with B.
        yellow.scene = Scene::TextOrMenu;
        yellow.screen_text = Some(vec!["Hello there!".into()]);
        let mut script = Script::new([], yellow);
        let error = learn_headbutt(&mut script).unwrap_err();
        assert!(error.to_string().contains("Crystal"));
        assert!(script.presses.is_empty());
        // A lead that already knows Headbutt is done before any button.
        let mut done = crystal("ILEX_FOREST", 16, 15);
        done.party.as_mut().unwrap()[0].moves.ids[1] = HEADBUTT;
        let mut script = Script::new([], done);
        learn_headbutt(&mut script).unwrap();
        assert!(script.presses.is_empty());
        // Unread story flags and a map off the road are errors, not guesses.
        let mut unread = crystal("AZALEA_TOWN", 5, 5);
        unread.story = None;
        let mut script = Script::new([], unread);
        let error = learn_headbutt(&mut script).unwrap_err();
        assert!(error.to_string().contains("story flags"));
        assert!(script.presses.is_empty());
        let mut script = Script::new([], crystal("NEW_BARK_TOWN", 5, 5));
        let error = learn_headbutt(&mut script).unwrap_err();
        assert!(error.to_string().contains("does not know this map"));
        assert!(script.presses.is_empty());
    }

    const ILEX_FOREST_ROWS: [&str; 54] = [
        "############TTT...........TT##",
        "############....TTTTTT......##",
        "##############.T######....####",
        "##############.T#######.######",
        "##########.....T######.......T",
        "#.########..TTTT######..TTTT..",
        "....TTTT....####TT####.T####T.",
        "............####T.####.T####T.",
        "....~~~~~~######T...TT.T####T.",
        "....~~~~~~######TT.....T####T.",
        "####~~~~~~...........T######T.",
        "####~~~~~~.....TTTTTTT######..",
        "####~~~~...TT.############T..T",
        "####~~~~..TTT.############...T",
        "##T......T##T.#.T.####......##",
        "##......TT##T.#...####..TTTT##",
        "TT..##..TT######T......T######",
        "T..###....######TTTTTTTT######",
        "....##########################",
        "...T##########################",
        ".T############################",
        ".T############################",
        ".T####T.#.####TTTTTT..#....#..",
        ".T####T...####T.......###.##..",
        "..........####T.####..........",
        "TTTTTTTTcT####T.####TTTTTTTTT.",
        "########.T####..############T.",
        "########.T####..############T.",
        "##.......T####.........T####..",
        "##.......T####.........T####..",
        "##..####.T####..######..TTTT..",
        "##..####.T####..######........",
        "TT..####.T####.T####...T####..",
        "....####.T####.T####...T####..",
        "..######.......T####..TTTTTT.T",
        "..######.......T####.........T",
        "..############################",
        "..############################",
        "..############################",
        "..############################",
        "....##########################",
        "....##########################",
        "....##########################",
        "....##########################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
        "##############################",
    ];

    fn ilex_area(bird_pos: Option<(u8, u8)>, cut_open: bool) -> Vec<String> {
        use crate::observation::AREA_BORDER;
        let border = AREA_BORDER as usize;
        let inner_w = ILEX_FOREST_ROWS[0].len();
        let width = inner_w + 2 * border;
        let height = ILEX_FOREST_ROWS.len() + 2 * border;
        let mut grid = vec![vec![b'#'; width]; height];
        for (y, row) in ILEX_FOREST_ROWS.iter().enumerate() {
            for (x, cell) in row.bytes().enumerate() {
                grid[y + border][x + border] = if cut_open && cell == b'c' { b'.' } else { cell };
            }
        }
        if let Some((bx, by)) = bird_pos {
            grid[usize::from(by) + border][usize::from(bx) + border] = b'o';
        }
        grid.into_iter()
            .map(|row| String::from_utf8(row).unwrap())
            .collect()
    }

    fn reachable_tiles(
        area: &[String],
        start: (i32, i32),
    ) -> std::collections::BTreeSet<(i32, i32)> {
        use std::collections::{BTreeSet, VecDeque};
        let mut seen = BTreeSet::new();
        let mut queue = VecDeque::new();
        if matches!(mark(area, start.0, start.1), b'.' | b',') {
            seen.insert(start);
            queue.push_back(start);
        }
        while let Some((x, y)) = queue.pop_front() {
            for (dx, dy) in [(0, -1), (0, 1), (-1, 0), (1, 0)] {
                let next = (x + dx, y + dy);
                if matches!(mark(area, next.0, next.1), b'.' | b',') && seen.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        seen
    }

    #[test]
    fn every_reachable_ilex_forest_tile_has_a_path_back_to_the_azalea_gate() {
        let base = ilex_area(None, false);
        assert_eq!(mark(&base, 4, 42), b'#');
        assert_eq!(mark(&base, 3, 42), b'.');
        assert_eq!(walk::plan(&base, (28, 30), Goal::Tile(4, 42), &[]), None);

        // Before Cut, with Farfetch'd at every position 1..=9.
        for position in 1..=9u8 {
            let (target, facings) = bird(position);
            let grid = ilex_area(Some(target), false);
            let tiles = reachable_tiles(&grid, (3, 42));
            assert!(
                facings
                    .iter()
                    .filter_map(|&toward| stand(target, toward))
                    .any(|(sx, sy)| tiles.contains(&(i32::from(sx), i32::from(sy)))),
                "no valid standing tile reachable for Farfetch'd position {position}"
            );
            if position == 6 {
                assert!(tiles.contains(&(28, 30)));
                assert!(walk::plan(&grid, (28, 30), Goal::Tile(3, 42), &[]).is_some());
            }
            for &tile in &tiles {
                if tile == (3, 42) {
                    continue;
                }
                assert!(
                    walk::plan(&grid, tile, Goal::Tile(3, 42), &[]).is_some(),
                    "no path back to (3, 42) from {tile:?} with Farfetch'd at {position}"
                );
            }
        }

        // After herding Farfetch'd (Master at (5, 28)).
        let herded = reachable_tiles(&base, (5, 29));
        assert!(herded.contains(&(3, 42)));
        for &tile in &herded {
            if tile == (3, 42) {
                continue;
            }
            assert!(
                walk::plan(&base, tile, Goal::Tile(3, 42), &[]).is_some(),
                "no path back to (3, 42) from {tile:?} after herding"
            );
        }

        // After cutting the tree at (8, 25) (Headbutt Guy at (15, 14), stand at (15, 15)).
        let cut_grid = ilex_area(None, true);
        let north = reachable_tiles(&cut_grid, (15, 15));
        assert!(north.contains(&(3, 42)));
        for &tile in &north {
            if tile == (3, 42) {
                continue;
            }
            assert!(
                walk::plan(&cut_grid, tile, Goal::Tile(3, 42), &[]).is_some(),
                "no path back to (3, 42) from {tile:?} after cutting"
            );
        }
    }

    #[test]
    fn a_worn_lead_in_ilex_forest_leaves_through_the_east_azalea_gate() {
        let mut worn_lead = crystal("ILEX_FOREST", 3, 42);
        let lead = &mut worn_lead.party.as_mut().unwrap()[0];
        lead.max_hp = 60;
        lead.hp = 10;
        worn_lead.story.as_mut().unwrap().farfetchd_position = 6;
        worn_lead.area = Some(ilex_area(Some(bird(6).0), false));
        let gate = crystal("ILEX_FOREST_AZALEA_GATE", 0, 4);
        let mut driver = Script::new(vec![worn_lead.clone(); 6], gate.clone());
        let mut trip = Trip::default().on_hop(|_: &mut Script, _| Ok(road::Next::Stop));
        let went = learn_headbutt_with(&mut driver, &mut trip).unwrap();
        assert_eq!(went, Went::Stopped(gate));
        drop(trip);
        assert!(driver.presses.contains(&RIGHT), "{:?}", driver.presses);
        assert!(!driver.presses.contains(&LEFT), "{:?}", driver.presses);
    }
}
