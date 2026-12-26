//! LeafGreen's starter, played from the moment a new game is switched on.
//!
//! The base of a search is the screen where the player is named. Leaving that
//! screen a frame later gives the new trainer other ids, so each new game of
//! a search waits its own number of frames there. From the name the game is
//! played to Oak's table and up to the last text box before the starter is
//! made. There each attempt waits one frame longer than the one before,
//! closes the box, and reads the party. The game rolls every starter: nothing
//! here predicts one, and nothing writes to the game.

use super::{KantoStarter, Roll, SearchDriver, receive_with};
use crate::{
    Result,
    game::{
        Dvs, Game,
        gen3::{self, NATURES, Starter},
        leafgreen::{BEDROOM, HOUSE, MENU_SAVE, OAKS_LAB, PALLET_TOWN, Place, Ram, SaveStep},
    },
    ledger::Run,
    protocol::Segment,
    routine::{A, B, DOWN, LEFT, RIGHT, START, UP},
};
use serde::{Deserialize, Serialize};

pub const BASE_LABEL: &str = "naming the player";

/// Frames the naming screen is left alone before it becomes the base, so
/// that every new game's button lands on a screen that takes it.
const NAMING_SETTLED: u64 = 60;

/// The most the six IVs add up to.
const PERFECT_TOTAL: u32 = 186;

/// What a LeafGreen starter has to be. Every condition has to hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Wish {
    pub shiny: bool,
    pub nature: Option<Nature>,
    /// The least the six IVs add up to.
    pub iv_total: u32,
}

/// A nature by its place in `NATURES`, written by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Nature(usize);

impl From<Nature> for String {
    fn from(nature: Nature) -> Self {
        NATURES[nature.0].into()
    }
}

impl TryFrom<String> for Nature {
    type Error = String;

    fn try_from(name: String) -> std::result::Result<Self, String> {
        NATURES
            .iter()
            .position(|known| known.eq_ignore_ascii_case(&name))
            .map(Self)
            .ok_or_else(|| format!("'{name}' is not a nature"))
    }
}

impl Wish {
    /// `shiny`, a nature, `total:N`, or several of them with commas.
    pub fn parse(text: &str) -> Result<Self> {
        let mut wish = Self {
            shiny: false,
            nature: None,
            iv_total: 0,
        };
        let mut totals = 0;
        for part in text.split(',').map(str::trim) {
            let repeated = match part.strip_prefix("total:") {
                Some(total) => {
                    wish.iv_total = total.parse()?;
                    totals += 1;
                    totals > 1
                }
                None if part == "shiny" => std::mem::replace(&mut wish.shiny, true),
                None => match Nature::try_from(part.to_owned()) {
                    Ok(nature) => wish.nature.replace(nature).is_some(),
                    Err(_) => {
                        return Err(format!(
                            "'{part}' is not a LeafGreen target. Use shiny, a nature such as timid, total:N for the least the six IVs add up to, or several with commas: shiny,timid"
                        )
                        .into());
                    }
                },
            };
            if repeated {
                return Err(format!("'{text}' asks for the same thing twice").into());
            }
        }
        wish.possible()?;
        Ok(wish)
    }

    /// Refuse what the game cannot give. The game rolls the personality and
    /// the IVs in one go, so not every pair of them exists: all six at 31
    /// come with four natures only (counted over every state of its random
    /// numbers by `six_perfect_ivs_have_four_natures`). That holds for the
    /// usual order of the rolls, with nothing drawn in between, which all
    /// 46,943 starters checked on 2026-12-25 had.
    fn possible(&self) -> Result<()> {
        if self.iv_total > PERFECT_TOTAL {
            return Err("Six IVs add up to 186 at most".into());
        }
        let nature = self.nature.map(|nature| NATURES[nature.0]);
        if self.iv_total == PERFECT_TOTAL
            && let Some(nature) = nature
            && !["Modest", "Timid", "Calm", "Docile"].contains(&nature)
        {
            return Err(format!(
                "LeafGreen never gives a starter with six IVs of 31 and the nature {nature}. It makes the nature and the IVs together, and six of 31 only come with Modest, Timid, Calm, or Docile."
            )
            .into());
        }
        Ok(())
    }
}

impl Starter {
    /// For a line of text: `shiny Timid, IVs HP 31, Atk 20, Def 5, Spe 31,
    /// SpA 30, SpD 12`.
    pub fn describe(&self) -> String {
        let ivs = self.ivs;
        let shiny = if self.shiny() { "shiny " } else { "" };
        format!(
            "{shiny}{}, IVs HP {}, Atk {}, Def {}, Spe {}, SpA {}, SpD {}",
            NATURES[self.nature()],
            ivs.hp,
            ivs.attack,
            ivs.defense,
            ivs.speed,
            ivs.special_attack,
            ivs.special_defense
        )
    }
}

impl KantoStarter {
    /// Its number in the Gen 3 games.
    pub fn gen3_species(self) -> u16 {
        match self {
            Self::Bulbasaur => 1,
            Self::Charmander => 4,
            Self::Squirtle => 7,
        }
    }

    /// Where its Poke Ball is on Oak's table in LeafGreen.
    fn leafgreen_ball_x(self) -> i16 {
        match self {
            Self::Bulbasaur => 8,
            Self::Squirtle => 9,
            Self::Charmander => 10,
        }
    }
}

/// What a worker learns: how many frames after the last box closes the
/// starter is in the party.
#[derive(Default)]
pub struct Seen(Option<u32>);

impl Roll for Starter {
    const FIELD: &'static str = "starter";
    /// Playing to the last box takes about as long as a thousand attempts,
    /// so a new game is worth starting only after many more than that.
    const GAME_DELAYS: u32 = 32_768;
    type Target = Wish;
    type Choice = KantoStarter;
    type Plan = Seen;
    /// Met, shiny and nature where they are asked for, then the IV total.
    type Rank = (bool, bool, bool, u32);

    fn met(&self, wish: &Wish) -> bool {
        (!wish.shiny || self.shiny())
            && wish.nature.is_none_or(|nature| nature.0 == self.nature())
            && self.ivs.total() >= wish.iv_total
    }

    fn rank(&self, wish: Option<Wish>) -> Self::Rank {
        let asked = |holds: &dyn Fn(Wish) -> bool| wish.is_some_and(holds);
        (
            asked(&|wish| self.met(&wish)),
            asked(&|wish| wish.shiny && self.shiny()),
            asked(&|wish| wish.nature.is_some_and(|nature| nature.0 == self.nature())),
            self.ivs.total(),
        )
    }

    fn is_shiny(&self) -> bool {
        self.shiny()
    }

    fn is_strongest_shiny(&self) -> bool {
        self.shiny() && self.ivs.total() == PERFECT_TOTAL
    }

    fn describe(&self) -> String {
        Starter::describe(self)
    }

    fn trainer(&self) -> Option<u32> {
        Some(Starter::trainer(self))
    }

    fn from_dvs(_: Dvs) -> Option<Self> {
        None
    }

    fn same_line(a: Option<&Self>, b: Option<&Self>) -> bool {
        // Unread outcomes get lines of their own, which name no trainer.
        a.map(|a| (a.species_index, a.trainer())) == b.map(|b| (b.species_index, b.trainer()))
    }

    fn write_run(outcomes: &[(u32, Option<Self>)]) -> Run {
        let text = outcomes.iter().map(|(_, outcome)| match outcome {
            Some(starter) => format!("{:08x}{:08x}", starter.personality, starter.ivs.packed()),
            None => ".".repeat(16),
        });
        let first = outcomes.first().and_then(|(_, starter)| starter.as_ref());
        Run {
            species: first.and_then(|starter| u8::try_from(starter.species_index).ok()),
            trainer: first.map(|starter| [starter.trainer_id, starter.secret_id]),
            dvs: None,
            starters: Some(text.collect()),
        }
    }

    fn read_run(run: &Run) -> Option<Vec<Option<Self>>> {
        if run.dvs.is_some() {
            return None;
        }
        let word = |digits: &[u8]| -> Option<u32> {
            digits.iter().try_fold(0, |word, &digit| {
                Some(word << 4 | char::from(digit).to_digit(16)?)
            })
        };
        let (groups, rest) = run.starters.as_ref()?.as_bytes().as_chunks::<16>();
        let read = |text: &[u8; 16]| -> Option<Option<Self>> {
            if text == &[b'.'; 16] {
                return Some(None);
            }
            let packed = word(&text[8..]).filter(|packed| packed >> 30 == 0)?;
            let [trainer_id, secret_id] = run.trainer?;
            Some(Some(Self {
                species_index: run.species?.into(),
                trainer_id,
                secret_id,
                personality: word(&text[..8])?,
                ivs: gen3::Ivs::from_packed(packed),
            }))
        };
        rest.is_empty().then(|| groups.iter().map(read).collect())?
    }

    fn plan(_: &mut impl SearchDriver, _base: &str) -> Result<Seen> {
        Ok(Seen::default())
    }

    fn enter(
        driver: &mut impl SearchDriver,
        starter: KantoStarter,
        base: &str,
        game: u32,
    ) -> Result<Option<u32>> {
        driver.restore(base)?;
        driver.idle(u64::from(game))?;
        play_to_last_box(driver, starter).map(Some)
    }

    fn attempt(
        driver: &mut impl SearchDriver,
        starter: KantoStarter,
        plan: &mut Seen,
    ) -> Result<Self> {
        receive_with(driver, &mut plan.0, |driver, segments| {
            driver.play(segments)?;
            let ram = see(driver)?;
            if ram.party_count() > 1 {
                return Err("Unexpected party contents".into());
            }
            match ram.only_member() {
                Some((found, 5)) if found.species_index == starter.gen3_species() => {
                    Ok(Some(found))
                }
                Some((found, level)) => Err(format!(
                    "The game gave species {} at level {level}, not {}",
                    found.species_index,
                    starter.name()
                )
                .into()),
                None => Ok(None),
            }
        })
    }

    fn save(&self, driver: &mut impl SearchDriver) -> Result<()> {
        leave_the_table(driver)?;
        holds(driver, self)?;
        save_in_game(driver)?;
        holds(driver, self)
    }

    fn saved_in(&self, game: Game, save: &[u8]) -> Result<Option<u8>> {
        let party = gen3::saved_starters(game, save)?;
        match party.first().filter(|member| *member == self) {
            Some(member) => Ok(Some(u8::try_from(member.species_index)?)),
            None => Ok(None),
        }
    }

    const COLD_BOOTS: bool = true;

    fn continued(&self, driver: &mut impl SearchDriver) -> Result<()> {
        continue_saved_game(driver)?;
        holds(driver, self)
    }
}

/// Memory at the last frame played.
fn see<D: SearchDriver>(driver: &D) -> Result<Ram<'_>> {
    Ram::new(driver.memory())
}

/// Fail with what memory showed unless `holds`.
fn need(driver: &impl SearchDriver, holds: bool, what: &str) -> Result<()> {
    if holds {
        return Ok(());
    }
    Err(format!(
        "LeafGreen: {what} at frame {}: {:?}",
        driver.frames(),
        see(driver)?
    )
    .into())
}

/// The party is this starter alone.
fn holds(driver: &impl SearchDriver, starter: &Starter) -> Result<()> {
    let same = see(driver)?
        .only_member()
        .is_some_and(|(found, _)| found == *starter);
    need(driver, same, "the party is not the chosen starter")
}

/// Hold `keys`, let go, and look. Two frames at the least are played, since
/// memory is read from two.
fn press(driver: &mut impl SearchDriver, keys: u8, hold: u16, wait: u16) -> Result<()> {
    driver.play(&[
        Segment {
            keys: u16::from(keys),
            frames: hold,
        },
        Segment {
            keys: 0,
            frames: wait,
        },
    ])
}

fn tap(driver: &mut impl SearchDriver, keys: u8) -> Result<()> {
    press(driver, keys, 4, 12)
}

fn wait(driver: &mut impl SearchDriver, frames: u16) -> Result<()> {
    driver.play(&[Segment { keys: 0, frames }])
}

/// Repeat `step` until memory shows `done`, for at most `budget` frames.
fn until<D: SearchDriver>(
    driver: &mut D,
    budget: u64,
    what: &str,
    done: impl Fn(Ram) -> bool,
    mut step: impl FnMut(&mut D) -> Result<()>,
) -> Result<()> {
    let limit = driver.frames() + budget;
    while !done(see(driver)?) {
        need(driver, driver.frames() < limit, what)?;
        step(driver)?;
    }
    Ok(())
}

/// Wait until the player has stood still, free to walk, for three looks.
fn settle(driver: &mut impl SearchDriver) -> Result<()> {
    let limit = driver.frames() + 2000;
    let mut still = 0;
    while still < 3 {
        need(
            driver,
            driver.frames() < limit,
            "the player did not get control",
        )?;
        wait(driver, 2)?;
        let ram = see(driver)?;
        still = if ram.control() && !ram.moving() {
            still + 1
        } else {
            0
        };
    }
    Ok(())
}

/// Hold a direction until the step onto (x, y) starts, and let it end.
fn walk(driver: &mut impl SearchDriver, keys: u8, map: (u8, u8), x: i16, y: i16) -> Result<()> {
    let limit = driver.frames() + 600;
    let goal = Place { map, x, y };
    while see(driver)?.place() != Some(goal) {
        let ram = see(driver)?;
        let walking = ram.control() && ram.place().is_some_and(|place| place.map == map);
        let what = format!("could not walk to {x},{y}");
        need(driver, walking && driver.frames() < limit, &what)?;
        driver.play(&[Segment {
            keys: u16::from(keys),
            frames: 2,
        }])?;
    }
    settle(driver)
}

/// Hold a direction onto a door or stairs until the next map.
fn leave(driver: &mut impl SearchDriver, keys: u8, to: (u8, u8)) -> Result<()> {
    let arrived = |ram: Ram| ram.place().is_some_and(|place| place.map == to);
    until(driver, 600, "the way out did not open", arrived, |driver| {
        driver.play(&[Segment {
            keys: u16::from(keys),
            frames: 2,
        }])
    })?;
    settle(driver)
}

fn stands_at(driver: &impl SearchDriver, map: (u8, u8), x: i16, y: i16) -> Result<()> {
    let there = see(driver)?.place() == Some(Place { map, x, y });
    need(driver, there, &format!("the player is not at {x},{y}"))
}

/// From power-on with no save, through the title and Oak's welcome, to the
/// screen where the player is named. The search's base.
pub fn route_to_naming(driver: &mut impl SearchDriver) -> Result<()> {
    wait(driver, 2)?;
    let limit = driver.frames() + 12_000;
    while !see(driver)?.naming_screen() {
        let ram = see(driver)?;
        if ram.has_save() && (ram.main_menu() || ram.in_overworld()) {
            return Err("This session already holds a saved game, whole or damaged. A LeafGreen starter search plays a new game from the start, so prepare a session without --save".into());
        }
        need(
            driver,
            driver.frames() < limit,
            "the naming screen did not open",
        )?;
        tap(driver, A)?;
    }
    driver.idle(NAMING_SETTLED)?;
    wait(driver, 2)?;
    let named = see(driver)?.naming_screen();
    need(driver, named, "the naming screen closed by itself")
}

/// Name the player and the rival with the game's own suggestions, get out of
/// bed, and play to the text box after which the starter is made. Returns
/// the trainer's ids.
fn play_to_last_box(driver: &mut impl SearchDriver, starter: KantoStarter) -> Result<u32> {
    wait(driver, 2)?;
    until(
        driver,
        12_000,
        "the new game did not start",
        |ram| ram.control(),
        |driver| {
            let ram = see(driver)?;
            if ram.naming_screen() {
                // START goes to OK. An empty name becomes one of the game's own.
                tap(driver, START)?;
                tap(driver, A)
            } else if ram.rival_names() && ram.cursor() == 0 {
                // Off NEW NAME, onto the first suggestion.
                tap(driver, DOWN)
            } else {
                tap(driver, A)
            }
        },
    )?;
    stands_at(driver, BEDROOM, 6, 6)?;
    walk(driver, RIGHT, BEDROOM, 10, 6)?;
    walk(driver, UP, BEDROOM, 10, 2)?;
    leave(driver, LEFT, HOUSE)?;
    let x = see(driver)?.place().map_or(0, |place| place.x);
    // Around the table and Mom to the mat at the door.
    walk(driver, DOWN, HOUSE, x, 6)?;
    walk(driver, LEFT, HOUSE, 4, 6)?;
    walk(driver, DOWN, HOUSE, 4, 8)?;
    leave(driver, DOWN, PALLET_TOWN)?;
    stands_at(driver, PALLET_TOWN, 6, 8)?;
    walk(driver, RIGHT, PALLET_TOWN, 12, 8)?;
    // Oak stops the player here and takes them to his lab.
    let exit = Place {
        map: PALLET_TOWN,
        x: 12,
        y: 1,
    };
    let stopped = |ram: Ram| ram.place() == Some(exit);
    until(
        driver,
        600,
        "could not walk to the north exit",
        stopped,
        |driver| {
            driver.play(&[Segment {
                keys: u16::from(UP),
                frames: 2,
            }])
        },
    )?;
    let in_lab = |ram: Ram| ram.control() && ram.place().is_some_and(|p| p.map == OAKS_LAB);
    until(
        driver,
        12_000,
        "Oak did not finish talking",
        in_lab,
        |driver| tap(driver, A),
    )?;
    settle(driver)?;
    stands_at(driver, OAKS_LAB, 6, 4)?;
    walk(driver, DOWN, OAKS_LAB, 6, 5)?;
    walk(driver, RIGHT, OAKS_LAB, starter.leafgreen_ball_x(), 5)?;
    press(driver, UP, 2, 14)?;
    settle(driver)?;
    stands_at(driver, OAKS_LAB, starter.leafgreen_ball_x(), 5)?;
    let faces = see(driver)?.faces_up();
    need(driver, faces, "the player does not face the Poke Ball")?;
    tap(driver, A)?;
    until(
        driver,
        1500,
        "the starter was not offered",
        |ram| ram.yes_no_ready(),
        |driver| {
            // Only text is advanced here: an A too early for YES would be lost,
            // and a later B would decline the starter.
            if see(driver)?.text_waits() {
                press(driver, A, 2, 2)
            } else {
                wait(driver, 2)
            }
        },
    )?;
    let ram = see(driver)?;
    let offered =
        ram.text_has(&starter.name().to_uppercase()) && ram.cursor() == 0 && ram.party_count() == 0;
    need(
        driver,
        offered,
        "another question than the chosen starter's",
    )?;
    say_yes(driver)?;
    let last_box = |ram: Ram| ram.box_waits() && ram.text_has("energetic");
    until(
        driver,
        600,
        "the last text box did not open",
        last_box,
        |driver| wait(driver, 2),
    )?;
    wait(driver, 8)?;
    let ram = see(driver)?;
    let ready = last_box(ram) && ram.party_count() == 0;
    need(driver, ready, "the last text box did not wait")?;
    let trainer = ram.trainer().ok_or("The trainer's ids were not read")?;
    Ok(trainer)
}

/// Answer the question on the screen with YES, and see that it was taken.
fn say_yes(driver: &mut impl SearchDriver) -> Result<()> {
    tap(driver, A)?;
    let ram = see(driver)?;
    let accepted = !ram.yes_no() && ram.answered_yes();
    need(driver, accepted, "YES was not taken")
}

/// B through the rest of the scene until the player can walk. It declines
/// the nickname, which is offered with YES first, and never opens a menu.
fn leave_the_table(driver: &mut impl SearchDriver) -> Result<()> {
    wait(driver, 2)?;
    let what = "the starter's scene did not end";
    until(
        driver,
        6000,
        what,
        |ram| ram.control(),
        |driver| tap(driver, B),
    )?;
    settle(driver)
}

/// Save through the start menu. What the screen says is not enough: the
/// game's own record of the attempt has to say it worked, and its count of
/// saves has to have moved.
fn save_in_game(driver: &mut impl SearchDriver) -> Result<()> {
    settle(driver)?;
    press(driver, START, 2, 2)?;
    let open = |ram: Ram| ram.start_menu_entry().is_some();
    until(driver, 200, "the start menu did not open", open, |driver| {
        wait(driver, 2)
    })?;
    let on_save = |ram: Ram| ram.start_menu_entry() == Some(MENU_SAVE);
    until(driver, 100, "SAVE was not found", on_save, |driver| {
        press(driver, DOWN, 2, 6)
    })?;
    let before = see(driver)?.save_counter();
    press(driver, A, 2, 2)?;
    let saved = |ram: Ram| ram.save_step() == SaveStep::Saved;
    until(
        driver,
        3000,
        "the game did not confirm saving",
        saved,
        |driver| {
            let ram = see(driver)?;
            match ram.save_step() {
                SaveStep::Failed => need(driver, false, "the game could not save"),
                SaveStep::Ask | SaveStep::AskOverwrite if ram.cursor() == 0 => {
                    press(driver, A, 2, 2)
                }
                SaveStep::Ask | SaveStep::AskOverwrite => press(driver, UP, 2, 2),
                _ if ram.text_waits() => press(driver, A, 2, 2),
                _ => wait(driver, 2),
            }
        },
    )?;
    settle(driver)?;
    let ram = see(driver)?;
    let written = ram.save_succeeded() && ram.save_counter() == before.wrapping_add(1);
    need(
        driver,
        written,
        "the game's record of the save does not confirm it",
    )?;
    // The worker publishes a save it has seen unchanged for 60 frames.
    wait(driver, 180)
}

/// From power-on: CONTINUE, past the replay of the last quest, to control.
fn continue_saved_game(driver: &mut impl SearchDriver) -> Result<()> {
    wait(driver, 2)?;
    let what = "the save could not be continued";
    until(
        driver,
        8000,
        what,
        |ram| ram.control(),
        |driver| {
            // A chooses CONTINUE. In the world, B skips the replay.
            let keys = if see(driver)?.in_overworld() { B } else { A };
            tap(driver, keys)
        },
    )?;
    settle(driver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::{gen3::tests::record, leafgreen::tests::Memory},
        ledger::{self, Ledger},
        observation::Observation,
        routine::Driver,
        testkit::Scratch,
    };

    const TRAINER: u32 = 0x0754_40b0;

    fn starter(personality: u32, ivs: u32) -> Starter {
        Starter::read(&record(4, personality, TRAINER, ivs))
            .unwrap()
            .0
    }

    /// A personality with this nature that is shiny for `TRAINER`, or is not.
    fn personality(nature: usize, shiny: bool) -> u32 {
        (0x1234_0000..)
            .find(|&found| found as usize % 25 == nature && gen3::shiny(found, TRAINER) == shiny)
            .unwrap()
    }

    #[test]
    fn a_target_is_read_met_and_ranked() {
        let wish = Wish::parse("shiny, Timid,total:120").unwrap();
        assert_eq!((wish.shiny, wish.iv_total), (true, 120));
        let timid = 10;
        let high = 0x3fff_ffff;
        assert!(starter(personality(timid, true), high).met(&wish));
        assert!(!starter(personality(timid, true), 0).met(&wish));
        assert!(!starter(personality(timid, false), high).met(&wish));
        assert!(!starter(personality(11, true), high).met(&wish));
        // A shiny that misses is kept before any starter that is not one.
        let rank = |starter: Starter, wish| Roll::rank(&starter, wish);
        let near = starter(personality(11, true), 0);
        let plain = starter(personality(timid, false), high);
        assert!(rank(near, Some(wish)) > rank(plain, Some(wish)));
        // With no target only the IVs count.
        assert!(rank(near, None) < rank(plain, None));

        let value = serde_json::to_value(wish).unwrap();
        assert_eq!(value["nature"], "Timid");
        assert_eq!(serde_json::from_value::<Wish>(value).unwrap(), wish);
    }

    #[test]
    fn a_target_the_game_cannot_give_is_refused_with_the_reason() {
        for (text, reason) in [
            ("total:187", "186 at most"),
            ("adamant,total:186", "and the nature Adamant"),
            ("shiny,shiny", "twice"),
            ("timid,modest", "twice"),
            ("total:1,total:2", "twice"),
            ("perfect", "not a LeafGreen target"),
            ("15,10,10,10", "not a LeafGreen target"),
            ("", "not a LeafGreen target"),
            ("total:x", "invalid digit"),
        ] {
            let error = Wish::parse(text).unwrap_err().to_string();
            assert!(error.contains(reason), "{text}: {error}");
        }
        for text in [
            "modest,total:186",
            "total:186",
            "adamant,total:185",
            "shiny",
        ] {
            Wish::parse(text).unwrap();
        }
    }

    /// The claim in `Wish::possible`, counted. The generator is written out
    /// here only: no search uses it.
    #[test]
    #[ignore = "Counts all 4,294,967,296 random number states; seconds in a release build"]
    fn six_perfect_ivs_have_four_natures() {
        let next = |state: u32| state.wrapping_mul(1_103_515_245).wrapping_add(24_691);
        let mut natures = Vec::new();
        for state in 0..=u32::MAX {
            let low = next(state);
            let high = next(low);
            let first = next(high);
            if first >> 16 & 0x7fff == 0x7fff && next(first) >> 16 & 0x7fff == 0x7fff {
                let personality = high & 0xffff_0000 | low >> 16;
                natures.push(NATURES[personality as usize % 25]);
            }
        }
        natures.sort_unstable();
        assert_eq!(
            natures,
            ["Calm", "Docile", "Modest", "Modest", "Modest", "Timid"]
        );
    }

    fn key() -> ledger::Key {
        ledger::Key {
            schema_version: ledger::SCHEMA_VERSION,
            schedule_version: ledger::SCHEDULE_VERSION,
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 6,
            bridge_sha256: "bridge".into(),
            start_sha256: "start".into(),
            state_sha256: Some("state".into()),
            method: "starter/charmander".into(),
        }
    }

    #[test]
    fn a_ledger_line_names_the_trainer_and_is_read_back_whole() {
        let scratch = Scratch::new("leafgreen-ledger");
        let mine = starter(personality(3, true), 0x1234_5678 & 0x3fff_ffff);
        // The same roll for another trainer is another starter.
        let theirs = Starter {
            trainer_id: 9,
            ..mine
        };
        let game = Starter::GAME_DELAYS;
        let mut ledger = Ledger::<Starter>::open(&scratch.0, &key()).unwrap();
        ledger.add(vec![(0, Some(mine)), (1, None), (2, Some(mine))]);
        ledger.add(vec![(game - 1, Some(mine)), (game, Some(theirs))]);
        ledger.finish("budget", None);

        let mut again = Ledger::<Starter>::open(&scratch.0, &key()).unwrap();
        assert_eq!(
            again.trainers(),
            [(mine.trainer(), 0), (theirs.trainer(), 1)].into()
        );
        // Another trainer at a delay already played is a conflict.
        again.add(vec![(0, Some(theirs)), (2, Some(mine))]);
        let wish = Wish::parse("shiny").unwrap();
        let done = again.finish("budget", Some(wish));
        assert_eq!(
            (done.damaged_lines, done.repeated, done.conflicts),
            (0, 2, 1)
        );
        let total = done.cumulative;
        assert_eq!((total.attempts, total.completed), (5, 4));
        assert_eq!(total.distinct_outcomes, 2);
        assert_eq!((total.shinies, total.first_met), (3, None));
        let value = serde_json::to_value(total).unwrap();
        assert_eq!(value["best"]["starter"]["personality"], mine.personality);
        assert!(value["best"].get("dvs").is_none());
    }

    #[test]
    fn a_damaged_ledger_line_is_not_read() {
        let good = Starter::write_run(&[(0, Some(starter(77, 5)))]);
        assert_eq!(Starter::read_run(&good).unwrap(), [Some(starter(77, 5))]);
        let changed: [fn(&mut Run); 6] = [
            |run| run.species = None,
            |run| run.trainer = None,
            |run| run.starters = None,
            |run| run.starters.as_mut().unwrap().push('0'),
            |run| run.starters = Some("0000004dffffffff".into()),
            |run| run.dvs = Some("0000".into()),
        ];
        for change in changed {
            let mut run = good.clone();
            change(&mut run);
            assert_eq!(Starter::read_run(&run), None, "{run:?}");
            assert_eq!(Dvs::read_run(&run), None, "{run:?}");
        }
    }

    /// Gives a party record some frames after B is first held.
    struct Console {
        memory: Memory,
        frames: u64,
        given: Option<([u8; 100], u64)>,
        held: Vec<u8>,
        /// What the game does when A is held.
        on_a: fn(&mut Memory),
    }

    impl Console {
        fn new(given: Option<([u8; 100], u64)>) -> Self {
            Self {
                memory: Memory::blank(),
                frames: 0,
                given,
                held: Vec::new(),
                on_a: |_| {},
            }
        }
    }

    impl Driver for Console {
        fn run(&mut self, _: &[Segment]) -> Result<Observation> {
            Err("LeafGreen has no observation".into())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for Console {
        fn game(&self) -> Game {
            Game::LeafGreen
        }

        fn restore(&mut self, _: &str) -> Result<()> {
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        fn play(&mut self, segments: &[Segment]) -> Result<()> {
            for segment in segments {
                self.held.push(u8::try_from(segment.keys).unwrap());
                self.frames += u64::from(segment.frames);
                if segment.keys == u16::from(A) {
                    (self.on_a)(&mut self.memory);
                }
            }
            if let Some((record, _)) = self.given.filter(|&(_, at)| self.frames >= at) {
                self.memory.give(&record);
            }
            Ok(())
        }

        fn memory(&self) -> &[u8] {
            &self.memory.0
        }
    }

    #[test]
    fn an_attempt_reads_the_chosen_starter_and_presses_only_b() {
        let given = record(4, 99, TRAINER, 7);
        let mut console = Console::new(Some((given, 5)));
        let mut plan = Seen::default();
        let choice = KantoStarter::Charmander;
        let found = Starter::attempt(&mut console, choice, &mut plan).unwrap();
        assert_eq!(found, starter(99, 7));
        // It looks every two frames, and next time goes straight there.
        assert_eq!(plan.0, Some(6));
        assert!(console.held.iter().all(|&keys| keys == B || keys == 0));

        let mut console = Console::new(Some((given, 0)));
        let error = Starter::attempt(&mut console, KantoStarter::Squirtle, &mut plan);
        assert!(error.unwrap_err().to_string().contains("not Squirtle"));
        // A starter that never comes ends the attempt.
        let mut console = Console::new(None);
        assert!(Starter::attempt(&mut console, choice, &mut plan).is_err());
    }

    #[test]
    fn a_step_that_does_not_happen_fails_with_what_was_seen() {
        let mut console = Console::new(None);
        let error = route_to_naming(&mut console).unwrap_err().to_string();
        assert!(error.contains("naming screen did not open"), "{error}");
        assert!(error.contains("callback"), "{error}");
        assert!((12_000..12_100).contains(&console.frames));
        assert!(save_in_game(&mut Console::new(None)).is_err());
        let kept = starter(1, 1);
        assert!(kept.save(&mut Console::new(None)).is_err());
        assert!(kept.continued(&mut Console::new(None)).is_err());
    }

    #[test]
    fn a_line_of_text_names_every_iv() {
        let mut found = starter(personality(10, true), 0);
        found.ivs = gen3::Ivs {
            hp: 1,
            attack: 2,
            defense: 3,
            speed: 4,
            special_attack: 5,
            special_defense: 6,
        };
        assert_eq!(
            found.describe(),
            "shiny Timid, IVs HP 1, Atk 2, Def 3, Spe 4, SpA 5, SpD 6"
        );
    }

    #[test]
    fn a_session_with_a_save_is_refused_at_its_menu() {
        // The game's word for a whole save, and for one whose newest slot is
        // damaged, which it goes on from after a message.
        for status in [1, 0xff] {
            let mut console = Console::new(None);
            console.memory = Memory::main_menu(status);
            let error = route_to_naming(&mut console).unwrap_err().to_string();
            assert!(error.contains("already holds a saved game"), "{error}");
            assert!(console.held.iter().all(|&keys| keys == 0));
        }
        // With no save the menu is passed.
        let mut console = Console::new(None);
        console.memory = Memory::main_menu(0);
        let error = route_to_naming(&mut console).unwrap_err().to_string();
        assert!(error.contains("naming screen did not open"), "{error}");
    }

    #[test]
    fn yes_is_checked_before_the_scene_goes_on() {
        let asked = || {
            let mut console = Console::new(None);
            console.memory = Memory::asking();
            console
        };
        // Nothing happens, and then the question closes with NO.
        assert!(say_yes(&mut asked()).is_err());
        let mut console = asked();
        console.on_a = |memory| memory.answer(false);
        let error = say_yes(&mut console).unwrap_err().to_string();
        assert!(error.contains("YES was not taken"), "{error}");
        let mut console = asked();
        console.on_a = |memory| memory.answer(true);
        say_yes(&mut console).unwrap();
    }

    #[test]
    fn a_save_counts_only_when_the_game_counted_it() {
        let menu = || {
            let mut console = Console::new(None);
            console.memory = Memory::start_menu();
            console
        };
        // The screen says saved, and the record is still true from an
        // earlier save: only the count tells the two apart.
        let mut console = menu();
        console.on_a = |memory| memory.save(true, false);
        let error = save_in_game(&mut console).unwrap_err().to_string();
        assert!(error.contains("record of the save"), "{error}");
        let mut console = menu();
        console.on_a = |memory| memory.save(false, true);
        assert!(save_in_game(&mut console).is_err());
        let mut console = menu();
        console.on_a = |memory| memory.save(true, true);
        save_in_game(&mut console).unwrap();
    }

    #[test]
    fn a_save_with_another_pokemon_first_does_not_hold_the_starter() {
        let kept = starter(77, 5);
        let mine = record(4, 77, TRAINER, 5);
        let other = record(4, 78, TRAINER, 5);
        let holds = |party: &[[u8; 100]]| {
            let mut save = Game::LeafGreen.blank_save();
            gen3::tests::write_slot(Game::LeafGreen, &mut save, 1, party);
            kept.saved_in(Game::LeafGreen, &save).unwrap()
        };
        assert_eq!(holds(&[mine]), Some(4));
        assert_eq!(holds(&[mine, other]), Some(4));
        assert_eq!(holds(&[other]), None);
        assert_eq!(holds(&[other, mine]), None);
        assert_eq!(holds(&[]), None);
        // The same rolls with another trainer are another starter.
        assert_eq!(holds(&[record(4, 77, TRAINER ^ 1, 5)]), None);
        assert!(kept.saved_in(Game::LeafGreen, &[0xff; 9]).is_err());
    }

    #[test]
    fn a_continued_game_has_to_show_the_same_starter() {
        let kept = starter(77, 5);
        let continued = |given| {
            let mut console = Console::new(None);
            console.memory = Memory::walking();
            if let Some(record) = given {
                console.memory.give(&record);
            }
            kept.continued(&mut console)
        };
        continued(Some(record(4, 77, TRAINER, 5))).unwrap();
        for other in [None, Some(record(4, 77, TRAINER, 6))] {
            let error = continued(other).unwrap_err().to_string();
            assert!(error.contains("not the chosen starter"), "{error}");
        }
    }
}
