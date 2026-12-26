//! The Odd Egg of English Crystal 1.1, played.
//!
//! The Day-Care Man on Route 34 hands the Odd Egg over once, to a party
//! with room, and asks nothing first (pret `DayCareManScript_Inside`). Which
//! of the fourteen eggs it is comes from one random word drawn at that
//! moment (pret `_GiveOddEgg`), so the hunt is the starter search's shape:
//! restore one checkpoint in front of him, wait a distinct number of frames,
//! talk, and read the egg that joins the party. Nothing writes game memory,
//! and an egg that is not kept is discarded with the checkpoint, never
//! released in the game.
//!
//! The road here goes on from the road to Headbutt: north out of Ilex
//! Forest, through the gate, up Route 34, and into the Day Care.

use crate::{
    Result,
    errand::{clear, describe, leg, press},
    game::{Dvs, Game, gen2_shiny, methods},
    hunt::{self, Method, Outcome, Played, Reading, Target, Trial, Verdict, WorkerLog},
    observation::{Observation, Scene},
    protocol::Segment,
    road::{self, Stage, Trip, Went, arrive, hopped},
    rod::{at, key},
    routine::Driver,
    search::SearchDriver,
    walk::{self, Goal, MapKey},
};

const A: u8 = 1;
const B: u8 = 2;
const RIGHT: u8 = 16;
const LEFT: u8 = 32;
const UP: u8 = 64;

/// Frames allowed for a scene on the road to settle.
const SCENE_BUDGET: u64 = 6000;
/// Frames of talk allowed for one attempt after its delay.
const ATTEMPT_BUDGET: u64 = 4000;
/// Attempts in a row that read no egg before the hunt stops.
const FAILURES: u32 = 3;
/// Attempts in one hunt, whatever the frame budget. Each has its own delay.
pub const MAX_ATTEMPTS: u32 = 2000;
pub const BASE_LABEL: &str = "before odd egg";
/// The Day-Care Man stands at (2, 3) (pret `maps/DayCare.asm`).
const MAN: (i32, i32) = (2, 3);
const PARTY_LENGTH: usize = 6;

struct Maps {
    forest: MapKey,
    gate: MapKey,
    route_34: MapKey,
    day_care: MapKey,
}

impl Maps {
    fn new() -> Result<Self> {
        Ok(Self {
            forest: key("ILEX_FOREST")?,
            gate: key("ROUTE_34_ILEX_FOREST_GATE")?,
            route_34: key("ROUTE_34")?,
            day_care: key("DAY_CARE")?,
        })
    }

    fn knows(&self, map: Option<MapKey>) -> bool {
        map.is_some_and(|map| [self.forest, self.gate, self.route_34, self.day_care].contains(&map))
    }
}

/// The tile in front of the player.
fn ahead(observation: &Observation) -> Option<(i32, i32)> {
    let (x, y) = at(observation)?;
    let (dx, dy) = observation.facing?.step();
    Some((x + dx, y + dy))
}

/// Whether the player stands in the Day Care facing the Day-Care Man.
pub fn faces_the_man(observation: &Observation) -> bool {
    observation
        .location
        .as_ref()
        .is_some_and(|location| location.map.as_deref() == Some("DAY_CARE"))
        && ahead(observation) == Some(MAN)
}

/// One hop of the road, chosen from the map the player is on.
fn hop(driver: &mut impl Driver, maps: &Maps, here: MapKey) -> Result<Observation> {
    if here == maps.forest {
        // The gate to Route 34 is the door at (1, 5), entered from below.
        return crate::tree::exit(driver, here, (1, 6), UP);
    }
    if here == maps.gate {
        // The north mats at (4, 0) and (5, 0) lead out to Route 34.
        return crate::tree::exit(driver, here, (4, 0), UP);
    }
    if here == maps.route_34 {
        // The Day Care is entered from the west, at (11, 14). Its other
        // door, at (13, 15), opens onto the fenced yard.
        return crate::tree::exit(driver, here, (10, 14), RIGHT);
    }
    Err("The road to the Day Care does not know this map".into())
}

/// Stand below the Day-Care Man and face him. Nothing is said to him.
fn face_the_man(driver: &mut impl Driver, map: MapKey) -> Result<Observation> {
    let mut failure = None;
    // Below him facing up, or beside him facing left.
    for (tile, toward) in [((2u8, 4u8), UP), ((3, 3), LEFT)] {
        let standing = match leg(driver, map, Goal::Tile(tile.0, tile.1), &[]) {
            Ok(standing) => standing,
            Err(error) => {
                failure = Some(error);
                continue;
            }
        };
        if at(&standing) != Some((i32::from(tile.0), i32::from(tile.1))) {
            continue;
        }
        let mut observation = walk::tap(driver, toward)?;
        for _ in 0..4 {
            if faces_the_man(&observation) {
                return Ok(observation);
            }
            observation = walk::tap(driver, toward)?;
        }
    }
    Err(failure.unwrap_or_else(|| "No tile beside the Day-Care Man was reached".into()))
}

/// Play to the Day Care on Route 34 and stop facing the Day-Care Man, which
/// is where an Odd Egg hunt starts. The road to Headbutt is played first
/// unless the save is already in Ilex Forest, the gate, Route 34, or the
/// Day Care. That is decided by the map alone: a save in the forest that
/// cannot pass the Cut tree stops with an error. Does not talk to him and
/// does not save.
pub fn reach_day_care(
    driver: &mut impl Driver,
    starter: crate::search::CrystalStarter,
) -> Result<Observation> {
    reach_day_care_with(driver, starter, &mut Trip::default()).map(road::arrived)
}

/// `reach_day_care` with settings, a memory, and a stop after each hop. A
/// trip that has a memory goes on with the part it was on, so one that was
/// stopped in Ilex Forest before Headbutt still learns it.
pub fn reach_day_care_with<D: Driver>(
    driver: &mut D,
    starter: crate::search::CrystalStarter,
    trip: &mut Trip<'_, D>,
) -> Result<Went> {
    let maps = Maps::new()?;
    let first = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if first.game_id != Game::Crystal.id() {
        return Err("The road to the Day Care is English Crystal 1.1 only".into());
    }
    let mut observation = first;
    if trip.memory.stage == Stage::Start {
        observation = crate::routine::continue_saved_game(driver, 8000)?;
        if maps.knows(walk::map_key(&observation)) {
            trip.memory.stage = Stage::DayCare;
        }
    }
    if trip.memory.stage < Stage::DayCare {
        observation = arrive!(crate::tree::reach_ilex_forest_with_headbutt_with(
            driver, starter, trip
        )?);
        hopped!(trip, driver, observation);
    }
    for _ in 0..40 {
        if observation.scene != Scene::Overworld || observation.location.is_none() {
            observation = clear(driver, SCENE_BUDGET)?;
        }
        let Some(here) = walk::map_key(&observation) else {
            return Err(format!("No place on the road: {}", describe(&observation)).into());
        };
        if here == maps.day_care {
            return face_the_man(driver, here).map(Went::Arrived);
        }
        if !maps.knows(Some(here)) {
            return Err(format!(
                "The road to the Day Care left its maps: {}",
                describe(&observation)
            )
            .into());
        }
        observation = hop(driver, &maps, here)?;
        hopped!(trip, driver, observation);
    }
    Err(format!("The road did not finish: {}", describe(&observation)).into())
}

/// One egg the Day-Care Man handed over on one attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    /// Idle frames after the checkpoint before the first press.
    pub delay: u32,
    pub species_index: u8,
    pub dvs: Dvs,
    pub shiny: bool,
}

/// What an Odd Egg hunt did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EggHunt {
    pub played: Played,
    /// Every egg that was read, in attempt order.
    pub seen: Vec<Seen>,
    /// Attempts made, read or not.
    pub attempts: u32,
    /// The checkpoint every attempt started from.
    pub base: String,
}

/// The egg that joined a party of `before` members, when the table knows
/// it. The Odd Egg is one of fourteen fixed eggs, so a species or a spread
/// outside the table is not an Odd Egg and is not judged.
fn received(observation: &Observation, before: usize) -> Option<std::result::Result<Seen, String>> {
    let party = observation.party.as_ref()?;
    if party.len() <= before {
        return None;
    }
    if party.len() != before + 1 {
        return Some(Err("The party grew by more than one".into()));
    }
    let egg = party.last()?;
    let listed = methods::odd_eggs()
        .iter()
        .any(|listed| listed.species == egg.species_index && listed.dvs == egg.dvs);
    if !egg.egg || !listed {
        return Some(Err(format!(
            "The new party member is not an egg from the Odd Egg table: species {}",
            egg.species_index
        )));
    }
    Some(Ok(Seen {
        delay: 0,
        species_index: egg.species_index,
        dvs: egg.dvs,
        shiny: gen2_shiny(&egg.dvs),
    }))
}

/// Talk to the Day-Care Man until the egg is in the party. A starts the
/// talk, and every later press is B: he asks nothing before the egg, and B
/// declines whatever he asks a player who already has it.
fn obtain(driver: &mut impl Driver, before: usize) -> Result<Seen> {
    let limit = driver.frames() + ATTEMPT_BUDGET;
    let mut observation = driver.run(&press(A))?;
    loop {
        if let Some(read) = received(&observation, before) {
            return read.map_err(Into::into);
        }
        if driver.frames() >= limit {
            return Err(
                "The Day-Care Man gave no egg. He gives the Odd Egg once, only to a party with room, and he is not at his place while an egg from the Day Care waits outside."
                    .into(),
            );
        }
        observation = driver.run(&press(B))?;
    }
}

fn trial(standing: &Observation, verdict: Verdict, outcome: Outcome) -> Trial {
    let location = standing.location.as_ref();
    Trial {
        map: location.and_then(|location| location.map.clone()),
        x: location.map(|location| location.x),
        y: location.map(|location| location.y),
        time_of_day: None,
        repel_steps: None,
        encounter_kind: None,
        bug_contest: None,
        travel: None,
        grass_swarm: None,
        rate_music: None,
        rod: None,
        fish_swarm: None,
        tree_score: None,
        flee_risk: None,
        verdict,
        outcome,
        species_index: None,
        dvs: None,
    }
}

/// Hunt the Odd Egg from a save that faces the Day-Care Man.
///
/// Each attempt restores the same checkpoint, waits its own number of
/// frames, and talks. An egg that does not match is discarded by the next
/// restore. A match stops with the egg in the party and the talk still
/// open, and nothing is saved here. The caller either finishes the talk
/// and saves, or restores `base`. The first sample presses nothing, so
/// another game, another place, or a full party stops before any button.
/// `budget` is in frames, as for the other hunts: no attempt starts after
/// it is used up.
pub fn hunt_odd_egg(
    driver: &mut impl SearchDriver,
    target: Target,
    budget: u64,
) -> Result<EggHunt> {
    hunt_odd_egg_over(
        driver,
        target,
        budget,
        None,
        0..MAX_ATTEMPTS,
        &mut |_, _| {},
    )
}

/// `hunt_odd_egg` over exactly these delays, in this order. `tried` gets each
/// delay as it is played, with the egg if one was read. `from` is the
/// checkpoint an earlier hunt started its attempts at, when the driver has
/// restored it; without one a new checkpoint is made here.
pub fn hunt_odd_egg_over(
    driver: &mut impl SearchDriver,
    target: Target,
    budget: u64,
    from: Option<&str>,
    delays: impl Iterator<Item = u32>,
    tried: &mut dyn FnMut(u32, Option<&Seen>),
) -> Result<EggHunt> {
    hunt::admit(Game::Crystal, Method::OddEgg)?;
    hunt::admit_target(Method::OddEgg, target)?;
    if budget == 0 {
        return Err("The Odd Egg hunt needs a frame budget".into());
    }
    let standing = driver.run(&[Segment { keys: 0, frames: 2 }])?;
    if standing.game_id != Game::Crystal.id() {
        return Err("The Odd Egg hunt is English Crystal 1.1 only".into());
    }
    if standing.scene != Scene::Overworld || !faces_the_man(&standing) {
        return Err(format!(
            "The Odd Egg hunt starts in the Day Care facing the Day-Care Man: {}",
            describe(&standing)
        )
        .into());
    }
    let before = standing
        .party
        .as_ref()
        .ok_or("The party was not read before the Odd Egg hunt")?
        .len();
    if before == 0 || before >= PARTY_LENGTH {
        return Err("The Odd Egg needs a party of one to five. Nothing was pressed.".into());
    }
    let limit = driver.frames() + budget;
    let base = match from {
        Some(base) => base.to_owned(),
        None => driver.checkpoint(BASE_LABEL)?,
    };
    let mut log = WorkerLog::new();
    let mut seen = Vec::new();
    let mut stop = "frame budget";
    let mut reading = None;
    let mut failures = 0;
    let mut made = 0;
    for delay in delays {
        if driver.frames() >= limit {
            break;
        }
        made += 1;
        driver.restore(&base)?;
        driver.idle(u64::from(delay))?;
        match obtain(driver, before) {
            Ok(mut egg) => {
                failures = 0;
                egg.delay = delay;
                seen.push(egg);
                tried(delay, Some(&egg));
                let read = Reading {
                    species_index: Some(egg.species_index),
                    dvs: Some(egg.dvs),
                    held_item: None,
                };
                let verdict = hunt::judge(target, read);
                let outcome = if verdict == Verdict::Keep {
                    Outcome::Matched
                } else {
                    Outcome::Reset
                };
                log.note(trial(&standing, verdict, outcome), Some(egg.dvs));
                if verdict == Verdict::Keep {
                    stop = "match";
                    reading = Some(read);
                    break;
                }
            }
            Err(error) => {
                failures += 1;
                if driver.alive() {
                    tried(delay, None);
                }
                log.note(
                    trial(&standing, Verdict::Unreadable, Outcome::Unreadable),
                    None,
                );
                if failures >= FAILURES {
                    // The checkpoint is restored so that nothing half
                    // done is left running.
                    driver.restore(&base)?;
                    return Err(format!(
                        "{failures} attempts in a row read no Odd Egg; the last: {error}"
                    )
                    .into());
                }
            }
        }
    }
    if stop != "match" {
        // No egg from a discarded attempt stays in the party.
        driver.restore(&base)?;
    }
    Ok(EggHunt {
        played: Played {
            method: Method::OddEgg,
            log,
            odds: hunt::odds(Method::OddEgg, None),
            stop,
            reading,
            tries: made,
            misses: 0,
        },
        seen,
        attempts: made,
        base,
    })
}

/// After a match: let the Day-Care Man finish, and return on the overworld
/// with the egg still the last party member. B advances his text and
/// answers nothing with YES.
pub fn finish_talk(driver: &mut impl Driver, egg: Reading) -> Result<Observation> {
    let observation = clear(driver, SCENE_BUDGET)?;
    let held = observation
        .party
        .as_ref()
        .and_then(|party| party.last())
        .is_some_and(|last| {
            last.egg && Some(last.species_index) == egg.species_index && Some(last.dvs) == egg.dvs
        });
    if !held {
        return Err(format!(
            "The matched egg is not the last party member after the talk: {}",
            describe(&observation)
        )
        .into());
    }
    Ok(observation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::{Facing, Location};
    use crate::testkit::{Script, mon, overworld};

    const PICHU: u8 = 172;
    const TOGEPI: u8 = 175;

    fn egg(species: u8, packed: [u8; 2]) -> crate::observation::Pokemon {
        let mut egg = mon(species, packed, 0);
        egg.egg = true;
        egg
    }

    fn day_care(party: Vec<crate::observation::Pokemon>, facing: Facing) -> Observation {
        let mut observation = overworld(party, 5);
        observation.game_id = Game::Crystal.id().into();
        let (group, number) = methods::map_key("DAY_CARE").unwrap();
        observation.location = Some(Location {
            map_group: Some(group),
            map_id: number,
            map: Some("DAY_CARE".into()),
            x: 2,
            y: 4,
        });
        observation.facing = Some(facing);
        observation
    }

    #[test]
    fn a_save_past_ilex_forest_is_remembered_as_on_the_road_to_the_day_care() {
        let at = |map: &str| {
            let mut shown = day_care(vec![mon(156, [0x12, 0x34], 20)], Facing::Down);
            let (group, number) = methods::map_key(map).unwrap();
            shown.location = Some(Location {
                map_group: Some(group),
                map_id: number,
                map: Some(map.into()),
                x: 11,
                y: 10,
            });
            shown
        };
        // Continued on Route 34, and stopped after one hop.
        let mut driver = Script::new(vec![at("ROUTE_34"); 8], at("DAY_CARE"));
        let mut trip = Trip::default().on_hop(|_: &mut Script, _| Ok(crate::road::Next::Stop));
        let starter = crate::search::CrystalStarter::Totodile;
        let went = reach_day_care_with(&mut driver, starter, &mut trip).unwrap();
        assert!(matches!(went, Went::Stopped(_)));
        assert_eq!(trip.memory.stage(), Stage::DayCare);
    }

    /// A driver that hands over the next scripted egg after two presses.
    struct Man {
        base: Observation,
        eggs: Vec<Option<crate::observation::Pokemon>>,
        next: usize,
        current: Option<crate::observation::Pokemon>,
        presses: Vec<u8>,
        pressed: u32,
        frames: u64,
        restores: u32,
        idles: Vec<u64>,
        checkpoints: u32,
    }

    impl Man {
        fn new(base: Observation, eggs: Vec<Option<crate::observation::Pokemon>>) -> Self {
            Self {
                base,
                eggs,
                next: 0,
                current: None,
                presses: Vec::new(),
                pressed: 0,
                frames: 0,
                restores: 0,
                idles: Vec::new(),
                checkpoints: 0,
            }
        }
    }

    impl Driver for Man {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for segment in segments {
                self.frames += u64::from(segment.frames);
                if segment.keys != 0 {
                    self.presses.push(u8::try_from(segment.keys).unwrap());
                    self.pressed += 1;
                }
            }
            if self.pressed == 2 && self.current.is_none() {
                self.current = self.eggs.get(self.next).cloned().flatten();
                self.next += 1;
            }
            let mut shown = self.base.clone();
            if let Some(egg) = &self.current {
                shown.scene = Scene::TextOrMenu;
                shown.party.as_mut().unwrap().push(egg.clone());
            }
            Ok(shown)
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Man {
        fn game(&self) -> Game {
            Game::Crystal
        }

        fn restore(&mut self, _checkpoint: &str) -> Result<()> {
            self.restores += 1;
            self.current = None;
            self.pressed = 0;
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.idles.push(frames);
            Ok(())
        }

        fn checkpoint(&mut self, label: &str) -> Result<String> {
            assert_eq!(label, BASE_LABEL);
            self.checkpoints += 1;
            Ok("base".into())
        }
    }

    fn lead() -> crate::observation::Pokemon {
        mon(156, [0x12, 0x34], 60)
    }

    #[test]
    fn eggs_are_reset_until_one_matches() {
        let plain = egg(PICHU, [0x00, 0x00]);
        let shiny = egg(PICHU, [0x2a, 0xaa]);
        let standing = day_care(vec![lead(), egg(TOGEPI, [0x12, 0x34])], Facing::Up);
        let mut man = Man::new(
            standing,
            vec![Some(plain.clone()), Some(plain), Some(shiny)],
        );
        let hunted = hunt_odd_egg(&mut man, Target::Shiny, 10_000).unwrap();
        assert_eq!(hunted.played.stop, "match");
        assert_eq!(hunted.attempts, 3);
        assert_eq!(hunted.played.tries, 3);
        assert_eq!(hunted.seen.len(), 3);
        assert_eq!(
            hunted.seen.iter().map(|egg| egg.delay).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(hunted.seen[2].shiny && !hunted.seen[0].shiny);
        // Each attempt starts from the one checkpoint with its own delay,
        // and the match is not restored away.
        assert_eq!(man.checkpoints, 1);
        assert_eq!(man.restores, 3);
        assert_eq!(man.idles, [0, 1, 2]);
        // A opens the talk once per attempt, and everything else is B.
        assert_eq!(man.presses.iter().filter(|&&keys| keys == A).count(), 3);
        assert!(man.presses.iter().all(|&keys| keys == A || keys == B));
        let trials = hunted.played.log.trials();
        assert_eq!(trials[0].outcome, Outcome::Reset);
        assert_eq!(trials[0].verdict, Verdict::Flee);
        assert_eq!(trials[2].outcome, Outcome::Matched);
        assert_eq!(trials[2].map.as_deref(), Some("DAY_CARE"));
        assert_eq!(hunted.played.log.readable(), 3);
        assert_eq!(hunted.played.log.distinct_spreads(), 2);
        assert_eq!(hunted.played.log.repeats(), 1);
        let reading = hunted.played.reading.unwrap();
        assert_eq!(reading.species_index, Some(PICHU));
        assert!(hunted.played.odds.starts_with("14 in 100"));
    }

    #[test]
    fn a_run_with_no_match_leaves_no_egg_behind() {
        let plain = egg(PICHU, [0x00, 0x00]);
        let standing = day_care(vec![lead()], Facing::Up);
        let mut man = Man::new(standing, vec![Some(plain.clone()), Some(plain)]);
        // Each scripted attempt is two presses of 16 frames, so a budget
        // of 60 frames starts two attempts and no third.
        let hunted = hunt_odd_egg(&mut man, Target::Shiny, 60).unwrap();
        assert_eq!(hunted.played.stop, "frame budget");
        assert_eq!(hunted.attempts, 2);
        assert!(hunted.played.reading.is_none());
        // Two attempts, and one more restore that discards the last egg.
        assert_eq!(man.restores, 3);
        assert!(man.current.is_none());
        // A species target keeps a plain egg of that species.
        let plain = egg(PICHU, [0x00, 0x00]);
        let mut man = Man::new(day_care(vec![lead()], Facing::Up), vec![Some(plain)]);
        let hunted = hunt_odd_egg(&mut man, Target::Species(PICHU), 5000).unwrap();
        assert_eq!(hunted.played.stop, "match");
        assert_eq!(hunted.attempts, 1);
    }

    #[test]
    fn nothing_is_pressed_from_the_wrong_place_game_or_party() {
        let refused = |standing: Observation, needle: &str| {
            let mut man = Man::new(standing, vec![]);
            let error = hunt_odd_egg(&mut man, Target::Shiny, 5000).unwrap_err();
            assert!(error.to_string().contains(needle), "{error}");
            assert!(man.presses.is_empty());
            assert_eq!(man.checkpoints, 0);
        };
        // Facing away from him.
        refused(day_care(vec![lead()], Facing::Down), "facing");
        // Another map with the same tile and facing.
        let mut elsewhere = day_care(vec![lead()], Facing::Up);
        elsewhere.location.as_mut().unwrap().map = Some("ROUTE_34".into());
        refused(elsewhere, "facing");
        // Text is up.
        let mut talking = day_care(vec![lead()], Facing::Up);
        talking.scene = Scene::TextOrMenu;
        refused(talking, "facing");
        // A full party has no room, and an unread party is not room.
        refused(day_care(vec![lead(); 6], Facing::Up), "one to five");
        let mut unread = day_care(vec![lead()], Facing::Up);
        unread.party = None;
        refused(unread, "not read");
        let mut yellow = day_care(vec![lead()], Facing::Up);
        yellow.game_id = Game::Yellow.id().into();
        refused(yellow, "Crystal");
        // There is no perfect Odd Egg and it holds nothing.
        let mut man = Man::new(day_care(vec![lead()], Facing::Up), vec![]);
        assert!(hunt_odd_egg(&mut man, Target::PerfectDvs, 5000).is_err());
        assert!(hunt_odd_egg(&mut man, Target::HeldItem(1), 5000).is_err());
        assert!(hunt_odd_egg(&mut man, Target::Shiny, 0).is_err());
        assert!(man.presses.is_empty());
    }

    #[test]
    fn an_egg_outside_the_table_or_no_egg_is_a_failure_not_a_plain_egg() {
        // He gives nothing: the Odd Egg was taken before.
        let mut man = Man::new(day_care(vec![lead()], Facing::Up), vec![None, None, None]);
        let error = hunt_odd_egg(&mut man, Target::Shiny, 1_000_000).unwrap_err();
        assert!(error.to_string().contains("gave no egg"), "{error}");
        // The checkpoint is restored after the last failed attempt.
        assert_eq!(man.restores, 4);
        // An egg the table does not hold is an unreadable attempt in the
        // log, never a plain egg, and three in a row stop the hunt.
        let strange = egg(TOGEPI, [0x00, 0x00]);
        let mut man = Man::new(
            day_care(vec![lead()], Facing::Up),
            vec![Some(strange.clone()), Some(strange.clone()), Some(strange)],
        );
        let error = hunt_odd_egg(&mut man, Target::Shiny, 1_000_000).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("not an egg from the Odd Egg table")
        );
        assert!(man.current.is_none());
        // Two members at once is not one egg.
        let mut two = day_care(vec![lead()], Facing::Up);
        let party = two.party.as_mut().unwrap();
        party.push(egg(PICHU, [0x00, 0x00]));
        party.push(egg(PICHU, [0x00, 0x00]));
        assert!(matches!(received(&two, 1), Some(Err(_))));
        // A species the table does not hold, a spread it does not hold,
        // and a Pokemon that is not an egg are not judged.
        let pichu_spread = egg(PICHU, [0x12, 0x34]);
        let togepi = egg(TOGEPI, [0x00, 0x00]);
        let hatched = mon(PICHU, [0x00, 0x00], 0);
        for strange in [pichu_spread, togepi, hatched] {
            let base = day_care(vec![lead()], Facing::Up);
            let mut shown = base.clone();
            shown.party.as_mut().unwrap().push(strange);
            assert!(matches!(received(&shown, 1), Some(Err(_))));
            assert!(received(&base, 1).is_none());
        }
        let good = egg(PICHU, [0x2a, 0xaa]);
        let mut shown = day_care(vec![lead()], Facing::Up);
        shown.party.as_mut().unwrap().push(good);
        let seen = received(&shown, 1).unwrap().unwrap();
        assert!(seen.shiny);
        assert_eq!(seen.species_index, PICHU);
    }

    #[test]
    fn the_man_is_faced_from_below_or_from_his_right() {
        assert!(faces_the_man(&day_care(vec![lead()], Facing::Up)));
        let mut beside = day_care(vec![lead()], Facing::Left);
        beside.location.as_mut().unwrap().x = 3;
        beside.location.as_mut().unwrap().y = 3;
        assert!(faces_the_man(&beside));
        beside.facing = Some(Facing::Right);
        assert!(!faces_the_man(&beside));
        let mut unread = day_care(vec![lead()], Facing::Up);
        unread.facing = None;
        assert!(!faces_the_man(&unread));
    }
}
