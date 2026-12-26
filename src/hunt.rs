//! Shared decision and grass step machine for one played hunt.
//!
//! `judge` says whether a reading is a keep, a flee, or an unreadable
//! failure. `play` walks toward visible grass on one named Crystal map,
//! reads each wild encounter once, and flees when the reading is not a keep.
//! A counted trial names the map, the coordinates, the time of day, the Repel
//! counter, the battle type, whether the contest timer was running, how the
//! player was moving, whether a swarm replaced the grass table, and what the
//! music did to the encounter rate. A species on pret's flee list is named on
//! that trial. A caller does not supply those.
//! Each trial also says how it ended: matched, fled by us after RUN was
//! confirmed, fled by the Pokemon, fainted, or unreadable. Each
//! worker keeps its own log. Nothing here multiplies one worker's odds by
//! the number of workers. This does not save and does not write DVs.

use std::collections::BTreeSet;

use crate::game::methods::{self, FishSwarm, Rod};
use crate::game::{Dvs, Game, gen2_shiny};
use crate::grind::grass_direction;
use crate::observation::{
    AREA_HEADBUTT_TREE, AREA_WATER, BattleKind, EncounterKind, Observation, Pokemon, RateMusic,
    Scene, TimeOfDay, Travel,
};
use crate::protocol::Segment;
use crate::routine::{A, B, DOWN, Driver, LEFT, RIGHT, SELECT};

/// A hunt method the platform can name, each with its own odds. All are
/// English Crystal 1.1. Turning one on does not start another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Wild grass on one named map.
    WildGrass { map: &'static str },
    /// The rod registered on SELECT, cast at the water the player faces.
    /// The rod is read from the game and is not a claim of the caller.
    Fishing { map: &'static str },
    /// Headbutt on the tree the player faces.
    Headbutt { map: &'static str },
    /// The Day Care's Odd Egg. Its odds and spreads are named, and it is
    /// played by `egg::hunt_odd_egg` / `hunt::play_odd_egg` at `DAY_CARE`.
    OddEgg,
}

impl Method {
    pub fn map(self) -> Option<&'static str> {
        match self {
            Self::WildGrass { map } | Self::Fishing { map } | Self::Headbutt { map } => Some(map),
            Self::OddEgg => None,
        }
    }

    /// The name a log and a keep record use.
    pub fn name(self) -> &'static str {
        match self {
            Self::WildGrass { .. } => "wild_grass",
            Self::Fishing { .. } => "fishing",
            Self::Headbutt { .. } => "headbutt",
            Self::OddEgg => "odd_egg",
        }
    }

    /// The battle type the game sets for this method's own table.
    fn encounter(self) -> Option<EncounterKind> {
        match self {
            Self::WildGrass { .. } => Some(EncounterKind::Normal),
            Self::Fishing { .. } => Some(EncounterKind::Fish),
            Self::Headbutt { .. } => Some(EncounterKind::Tree),
            Self::OddEgg => None,
        }
    }
}

/// What this hunt is willing to keep. The choices are separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Shiny,
    /// The best shiny there is: Attack 15 with Defense, Speed, and Special
    /// 10, one in 65,536. This is the default wild target.
    PerfectShiny,
    Species(u8),
    HeldItem(u8),
    /// 15 Attack, Defense, Speed, and Special. This is not the shiny rule.
    PerfectDvs,
}

/// One encounter, with missing fields left empty. An empty field is unknown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reading {
    pub species_index: Option<u8>,
    pub dvs: Option<Dvs>,
    pub held_item: Option<u8>,
}

/// What the player should do with a reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The target matched and the four DVs were read, so a proof can be sealed.
    Keep,
    /// The target did not match. This is a completed trial, not a failure.
    Flee,
    /// A field the decision needs was missing. Never count this as not shiny.
    Unreadable,
}

/// One judged wild battle. Absence means that field was not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    pub map: Option<String>,
    pub x: Option<u8>,
    pub y: Option<u8>,
    pub time_of_day: Option<TimeOfDay>,
    pub repel_steps: Option<u8>,
    pub encounter_kind: Option<EncounterKind>,
    pub bug_contest: Option<bool>,
    /// How the player was moving. Surfing is the water table, not grass.
    pub travel: Option<Travel>,
    /// True when a swarm table replaced this map's grass table.
    pub grass_swarm: Option<bool>,
    /// What the music did to the encounter rate. It does not change slots.
    pub rate_music: Option<RateMusic>,
    /// The rod on SELECT during a fishing trial. Absence means it was not
    /// read, or the trial was not fishing.
    pub rod: Option<Rod>,
    /// Today's fishing swarm. Absence is unread.
    pub fish_swarm: Option<FishSwarm>,
    /// What the shaken tree is to this trainer. Absence means the place,
    /// the facing, or the trainer ID was not read, or no tree was shaken.
    pub tree_score: Option<methods::TreeScore>,
    /// Set when the species is on pret's flee list. Absence means it is not.
    pub flee_risk: Option<FleeRisk>,
    pub verdict: Verdict,
    pub outcome: Outcome,
    /// What was met, filled in as the trial is logged. Absence is unread.
    pub species_index: Option<u8>,
    pub dvs: Option<Dvs>,
}

/// Play the Crystal 1.1 Odd Egg hunt at `DAY_CARE` facing the Day-Care Man,
/// reading actual species and all four DVs from party memory without writing
/// game memory or multiplying odds by worker count (#83).
pub fn play_odd_egg(
    driver: &mut impl crate::search::SearchDriver,
    target: Target,
    budget: u64,
) -> crate::Result<crate::egg::EggHunt> {
    crate::egg::hunt_odd_egg(driver, target, budget)
}

/// How a judged wild battle ended for the hunt. A match is handed back with
/// the battle open, so what happens to it next is not in the trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The target matched and the controller went back with the battle open.
    Matched,
    /// It is shiny but not the target. The controller went back with the
    /// battle open; a shiny is never fled from unless asked.
    OtherShiny,
    /// RUN was confirmed and the battle ended.
    FledByUs,
    /// The game's text said the wild Pokemon fled, or that Teleport, Roar,
    /// or Whirlwind ended the battle.
    FledByPokemon,
    /// The wild Pokemon fainted. The hunt never attacks, so this stops it.
    Fainted,
    /// A gift that did not match was discarded by restoring the checkpoint
    /// from before it was given. Nothing was released in the game.
    Reset,
    /// A field the decision needs was not read.
    Unreadable,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Matched => "matched",
            Outcome::OtherShiny => "other_shiny",
            Outcome::FledByUs => "fled_by_us",
            Outcome::FledByPokemon => "fled_by_pokemon",
            Outcome::Fainted => "fainted",
            Outcome::Reset => "reset",
            Outcome::Unreadable => "unreadable",
        }
    }
}

/// How readily this species leaves on its own. From pret `data/wild/flee_mons.asm`
/// at the tables pin. Indices are `const_def 1` values in `pokemon_constants.asm`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FleeRisk {
    Sometimes,
    Often,
    Always,
}

/// Species that sometimes flee. Magnemite through Heracross.
const SOMETIMES_FLEE: &[u8] = &[
    0x51, 0x58, 0x72, 0x7a, 0x85, 0x89, 0x93, 0x94, 0xb0, 0xc5, 0xc9, 0xd1, 0xd6,
];
/// Species that often flee. Cubone through Teddiursa.
const OFTEN_FLEE: &[u8] = &[0x68, 0x90, 0x91, 0x92, 0xc3, 0xe1, 0xe7, 0xd8];
/// Raikou and Entei. Suicune is not on this list.
const ALWAYS_FLEE: &[u8] = &[0xf3, 0xf4];

pub fn flee_risk(species_index: u8) -> Option<FleeRisk> {
    if ALWAYS_FLEE.contains(&species_index) {
        Some(FleeRisk::Always)
    } else if OFTEN_FLEE.contains(&species_index) {
        Some(FleeRisk::Often)
    } else if SOMETIMES_FLEE.contains(&species_index) {
        Some(FleeRisk::Sometimes)
    } else {
        None
    }
}

impl Trial {
    /// Morning, day, night, or the words used when the read was missing.
    pub fn time_label(&self) -> &'static str {
        match self.time_of_day {
            Some(TimeOfDay::Morning) => "morning",
            Some(TimeOfDay::Day) => "day",
            Some(TimeOfDay::Night) => "night",
            None => "time was unknown",
        }
    }
}

/// One worker's trials. Repeats are the same DV spread seen again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLog {
    readable: u32,
    failures: u32,
    repeats: u32,
    spreads: BTreeSet<Dvs>,
    trials: Vec<Trial>,
}

/// A kept encounter. The two revision numbers are the SRAM published before
/// the encounter and the SRAM published after the in-game save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub before_revision: u64,
    pub after_revision: u64,
    pub species_index: u8,
    pub dvs: Dvs,
    pub held_item: Option<u8>,
    pub method: Method,
    pub target: Target,
}

/// Crystal 1.1 may run a method on a named map that has its table. Yellow
/// has no such hunt.
pub fn admit(game: Game, method: Method) -> crate::Result<()> {
    if game != Game::Crystal {
        return Err(format!(
            "{} has no wild or egg hunt yet. Every hunt method is English Crystal 1.1 only.",
            game.name()
        )
        .into());
    }
    match method {
        Method::WildGrass { map } if !map.is_empty() => Ok(()),
        Method::WildGrass { .. } => Err("a wild grass hunt needs the map name".into()),
        Method::Fishing { map } => match methods::fish_group(map, FishSwarm::None) {
            Some(_) => Ok(()),
            None => Err(format!("{map} has no fishing table in English Crystal 1.1").into()),
        },
        Method::Headbutt { map } => match methods::trees(map) {
            Some(_) => Ok(()),
            None => Err(
                format!("{map} has no headbutt trees with Pokemon in English Crystal 1.1").into(),
            ),
        },
        Method::OddEgg => Ok(()),
    }
}

/// Refuse a stop the method cannot produce. An Odd Egg is one of fourteen
/// fixed eggs: none has 15 in every DV, and none holds an item.
pub fn admit_target(method: Method, target: Target) -> crate::Result<()> {
    match (method, target) {
        (Method::OddEgg, Target::PerfectDvs) => Err(
            "The Odd Egg has no 15/15/15/15 outcome. Its eggs are 0 in every DV or the shiny 2/10/10/10."
                .into(),
        ),
        (Method::OddEgg, Target::HeldItem(_)) => Err("An Odd Egg holds no item.".into()),
        (Method::OddEgg, Target::PerfectShiny) => Err(
            "The Odd Egg has no Attack 15 shiny. Its best egg is the shiny 2/10/10/10: use --target shiny."
                .into(),
        ),
        _ => Ok(()),
    }
}

/// The denominator for this method.
///
/// `repel_steps` is the counter read from the game. `Some(0)` is off.
/// `None` means that counter was not read, which is not recorded as off.
pub fn odds(method: Method, repel_steps: Option<u8>) -> &'static str {
    match method {
        Method::WildGrass { .. } => {}
        Method::Fishing { .. } => {
            return "One in 8192 for each bite when every DV spread is equally likely. Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15. A cast gets a bite half the time. Fishing does not check Repel.";
        }
        Method::Headbutt { .. } => {
            return "One in 8192 for each tree battle when every DV spread is equally likely. Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15. A tree gives a battle 1, 5, or 8 times in 10, set by its position and the trainer ID. The headbutt script does not check Repel.";
        }
        Method::OddEgg => {
            return "14 in 100. The international Odd Egg is one of fourteen fixed eggs. The shiny ones have Attack 2 and Defense, Speed, and Special 10, and the others have 0 in every DV. This is not one in 8192, and there is no perfect Odd Egg.";
        }
    }
    match repel_steps {
        Some(0) => {
            "One in 8192 when every DV spread is equally likely. Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15. Repel is off."
        }
        Some(_) => {
            "Repel is on, so wild Pokemon below the level of the first conscious party Pokemon do not appear in grass. One in 8192 assumes every DV spread is equally likely."
        }
        None => {
            "Repel was not read, so this line does not say whether the grass table was filtered. One in 8192 assumes every DV spread is equally likely."
        }
    }
}

/// Decide one reading. A perfect spread is kept only when that is the target.
pub fn judge(target: Target, reading: Reading) -> Verdict {
    match target {
        Target::Shiny => match reading.dvs {
            Some(dvs) if gen2_shiny(&dvs) => Verdict::Keep,
            Some(_) => Verdict::Flee,
            None => Verdict::Unreadable,
        },
        Target::PerfectShiny => match reading.dvs {
            Some(dvs) if gen2_shiny(&dvs) && dvs.attack == 15 => Verdict::Keep,
            Some(_) => Verdict::Flee,
            None => Verdict::Unreadable,
        },
        Target::PerfectDvs => match reading.dvs {
            Some(dvs) if perfect(&dvs) => Verdict::Keep,
            Some(_) => Verdict::Flee,
            None => Verdict::Unreadable,
        },
        Target::Species(want) => match reading.species_index {
            Some(got) if got != want => Verdict::Flee,
            Some(_) if reading.dvs.is_some() => Verdict::Keep,
            _ => Verdict::Unreadable,
        },
        Target::HeldItem(want) => match reading.held_item {
            Some(got) if got != want => Verdict::Flee,
            Some(_) if reading.dvs.is_some() => Verdict::Keep,
            _ => Verdict::Unreadable,
        },
    }
}

impl WorkerLog {
    pub fn new() -> Self {
        Self {
            readable: 0,
            failures: 0,
            repeats: 0,
            spreads: BTreeSet::new(),
            trials: Vec::new(),
        }
    }

    /// Record one judged wild battle, including an unreadable one.
    pub fn note(&mut self, mut trial: Trial, dvs: Option<Dvs>) {
        let verdict = trial.verdict;
        trial.dvs = dvs;
        self.trials.push(trial);
        self.record(verdict, dvs);
    }

    pub fn trials(&self) -> &[Trial] {
        &self.trials
    }

    /// Record one verdict. An unreadable reading increments failures only.
    pub fn record(&mut self, verdict: Verdict, dvs: Option<Dvs>) {
        match verdict {
            Verdict::Unreadable => self.failures += 1,
            Verdict::Keep | Verdict::Flee => {
                self.readable += 1;
                if let Some(dvs) = dvs
                    && !self.spreads.insert(dvs)
                {
                    self.repeats += 1;
                }
            }
        }
    }

    pub fn readable(&self) -> u32 {
        self.readable
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn distinct_spreads(&self) -> u32 {
        u32::try_from(self.spreads.len()).unwrap_or(u32::MAX)
    }

    pub fn repeats(&self) -> u32 {
        self.repeats
    }
}

impl Default for WorkerLog {
    fn default() -> Self {
        Self::new()
    }
}

/// Seal a keep. The later revision must be a new published save, and the
/// reading has to be a keep with its DVs and species present.
pub fn seal(
    method: Method,
    target: Target,
    reading: Reading,
    before_revision: u64,
    after_revision: u64,
) -> crate::Result<Kept> {
    if judge(target, reading) != Verdict::Keep {
        return Err("only a keep with its DVs read can be sealed".into());
    }
    if after_revision <= before_revision {
        return Err("the in-game save did not publish a newer revision".into());
    }
    let (Some(dvs), Some(species_index)) = (reading.dvs, reading.species_index) else {
        return Err("a sealed keep needs the species and the four DVs".into());
    };
    Ok(Kept {
        before_revision,
        after_revision,
        species_index,
        dvs,
        held_item: reading.held_item,
        method,
        target,
    })
}

/// What a sealed keep is. It is the pair of revisions and the DVs, not a
/// claim that the Pokemon is legitimate or allowed in a tournament.
pub fn preservation_note() -> &'static str {
    "This record is what was preserved: the save revision before the encounter, the revision after the in-game save, and the four DVs."
}

/// JSON for one played run. `sealed` is false: a match hands the controller
/// back and this report is not the two-revision keep.
///
/// `save_revision` is the published SRAM head when the hunt started. On a
/// match that number is the revision from before the encounter. `None` omits
/// the field. The report never names a revision from after an in-game save.
pub fn report(played: &Played, save_revision: Option<u64>) -> serde_json::Value {
    let method = played.method;
    let mut value = serde_json::json!({
        "method": method.name(),
        "stop": played.stop,
        "odds": played.odds,
        "readable": played.log.readable(),
        "failures": played.log.failures(),
        "distinct_spreads": played.log.distinct_spreads(),
        "repeats": played.log.repeats(),
        "trials": played
            .log
            .trials()
            .iter()
            .map(|trial| trial_value(trial, method))
            .collect::<Vec<_>>(),
        "reading": played.reading.map(reading_value),
        "sealed": false,
        "note": "A match hands the controller back. It is not a sealed keep.",
        "preservation": preservation_note(),
    });
    if let Some(revision) = save_revision {
        value["save_revision"] = serde_json::json!(revision);
    }
    if !matches!(method, Method::WildGrass { .. }) {
        // A cast or a headbutt that met nothing is not a trial.
        value["tries"] = serde_json::json!(played.tries);
        value["misses"] = serde_json::json!(played.misses);
    }
    value
}

/// What this trial's table could produce, when every field that picks the
/// table was read. Null otherwise: an unread rod is not a guessed rod.
fn can_roll(trial: &Trial, method: Method) -> serde_json::Value {
    let Some(map) = trial.map.as_deref() else {
        return serde_json::Value::Null;
    };
    match method {
        Method::Fishing { .. } => {
            let (Some(rod), Some(time), Some(swarm)) =
                (trial.rod, trial.time_of_day, trial.fish_swarm)
            else {
                return serde_json::Value::Null;
            };
            methods::fish_group(map, swarm)
                .and_then(|group| methods::fish_rolls(group, rod, time == TimeOfDay::Night))
                .map_or(serde_json::Value::Null, |rolls| {
                    serde_json::json!({ "rod": rod.name(), "bite": rolls.describe() })
                })
        }
        Method::Headbutt { .. } => methods::trees(map).map_or(serde_json::Value::Null, |trees| {
            let mut rolled = serde_json::json!({
                "tree_set": trees.set,
                "common": trees.common.describe(),
                "rare": trees.rare.describe(),
            });
            match trial.tree_score {
                Some(score) => {
                    rolled["tree_score"] = serde_json::json!(score.name());
                    rolled["battles_in_ten"] = serde_json::json!(score.battles_in_ten());
                    rolled["table"] =
                        serde_json::json!(if score.rare_table() { "rare" } else { "common" });
                    rolled["note"] = serde_json::json!(
                        "This tree's score comes from its position and the trainer ID. It does not change."
                    );
                }
                None => {
                    rolled["note"] = serde_json::json!(
                        "Which table a tree uses is set by its position and the trainer ID. That was not read."
                    );
                }
            }
            rolled
        }),
        Method::WildGrass { .. } | Method::OddEgg => serde_json::Value::Null,
    }
}

fn trial_value(trial: &Trial, method: Method) -> serde_json::Value {
    serde_json::json!({
        "rod": trial.rod,
        "fish_swarm": trial.fish_swarm,
        "can_roll": can_roll(trial, method),
        "map": trial.map,
        "x": trial.x,
        "y": trial.y,
        "time_of_day": trial.time_of_day,
        "repel_steps": trial.repel_steps,
        "encounter_kind": trial.encounter_kind,
        "bug_contest": trial.bug_contest,
        "travel": trial.travel,
        "grass_swarm": trial.grass_swarm,
        "rate_music": trial.rate_music,
        "outcome": trial.outcome.label(),
        "species": trial.species_index.map(methods::species_name),
        "species_index": trial.species_index,
        "dvs": trial.dvs,
        "shiny": trial.dvs.as_ref().map(gen2_shiny),
        "flee_risk": trial.flee_risk.map(|risk| match risk {
            FleeRisk::Sometimes => "sometimes",
            FleeRisk::Often => "often",
            FleeRisk::Always => "always",
        }),
        "verdict": match trial.verdict {
            Verdict::Keep => "keep",
            Verdict::Flee => "flee",
            Verdict::Unreadable => "unreadable",
        },
    })
}

fn reading_value(reading: Reading) -> serde_json::Value {
    serde_json::json!({
        "species_index": reading.species_index,
        "dvs": reading.dvs.map(|dvs| serde_json::json!({
            "attack": dvs.attack,
            "defense": dvs.defense,
            "speed": dvs.speed,
            "special": dvs.special,
            "hp": dvs.hp,
        })),
        "held_item": reading.held_item,
    })
}

/// One button toward RUN, or the text advance used before the menu is up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuMove {
    Down,
    Right,
    Confirm,
    Advance,
}

/// Where a played attempt stopped. A keep, an unreadable reading, a trainer,
/// a faint, and a failed flee do not press the battle menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Played {
    pub method: Method,
    pub log: WorkerLog,
    pub odds: &'static str,
    pub stop: &'static str,
    /// Set when `stop` is `match`, `OTHER_SHINY`, or `UNPLAYED_SHINY`. None
    /// of them is a sealed keep.
    pub reading: Option<Reading>,
    /// Casts or headbutts made. Zero for grass.
    pub tries: u32,
    /// Casts with no bite and trees with nothing, as the game's text said.
    pub misses: u32,
}

/// The opponent fields a keep or a flee can use. A missing species name means
/// the index was not established.
pub fn reading_of(pokemon: &Pokemon) -> Reading {
    Reading {
        species_index: pokemon.species.as_ref().map(|_| pokemon.species_index),
        dvs: Some(pokemon.dvs),
        held_item: pokemon.held_item,
    }
}

/// Cursor motion on the Crystal battle menu. FIGHT is up-left, PKMN up-right,
/// PACK down-left, and RUN down-right. The cursor character marks the current
/// item. Anything else is text: Confirm is A on RUN, and Advance is B.
pub fn flee_menu(cursor_line: Option<&str>) -> MenuMove {
    let Some(marked) = cursor_line.and_then(|line| line.split('▶').nth(1)) else {
        return MenuMove::Advance;
    };
    if marked.starts_with("RUN") {
        MenuMove::Confirm
    } else if marked.starts_with("PKMN") {
        MenuMove::Down
    } else if marked.starts_with("PACK") {
        MenuMove::Right
    } else if marked.starts_with("FIGHT") {
        MenuMove::Down
    } else {
        MenuMove::Advance
    }
}

/// How many blank overworld views to wait out. A battle or warp can redraw
/// the map, and `grind` uses this same bound before it reports no grass.
const BLIND_GRASS_LIMIT: u8 = 8;
/// Scripted observations to wait through. Crystal reports movement and text
/// as the same scene, so a wild-battle intro has to be able to finish, and a
/// story that never returns control has to stop.
const SCRIPT_WAIT_LIMIT: u32 = 80;
/// Overworld samples with no location. A step can commit its tile between
/// the two frames, so one disagreement is not another map.
const UNREAD_PLACE_LIMIT: u8 = 8;
/// Battle scenes whose monster record is not ready. Crystal can report the
/// battle mode before the species, level, and HP checks pass.
const BATTLE_OPEN_LIMIT: u32 = 40;
/// Fade frames after a battle. The map engine drops out, then the named map
/// should return. A fade that does not return is not another map.
const OUTSIDE_MAP_LIMIT: u8 = 20;
/// Samples whose two frames disagreed on the scene. One transition is not a
/// failed read.
const UNREAD_SCENE_LIMIT: u8 = 8;

/// Walk grass on the named map until the target matches, a reading fails, or
/// the frame budget ends. A match stops the hunt. It is not a sealed keep.
///
/// The first schedule is one frame with no button, so a different game id
/// stops before any input. A non-match is recorded once, when its battle is
/// read as over: after our RUN was confirmed, or after the game's text said
/// the wild Pokemon fled. A wild Pokemon that faints is recorded and stops
/// the hunt. Any other ending stops the hunt without a record. The odds line uses the Repel counter on the
/// last wild battle. A missing read is not treated as off. This does not
/// save and does not write DVs.
pub fn play(
    driver: &mut impl Driver,
    method: Method,
    target: Target,
    budget: u64,
) -> crate::Result<Played> {
    play_passing(driver, method, target, budget, false)
}

/// The stop word for a shiny that is not the target.
pub const OTHER_SHINY: &str = "other shiny";

/// The stop word for a shiny in a battle this hunt does not play, such as a
/// roaming Pokemon. The hunt cannot catch it. The player can.
pub const UNPLAYED_SHINY: &str = "shiny in another kind of battle";

/// `play`, and with `pass_shinies` the hunt also runs from a shiny that is
/// not the target. Without it that shiny stops the hunt.
pub fn play_passing(
    driver: &mut impl Driver,
    method: Method,
    target: Target,
    budget: u64,
    pass_shinies: bool,
) -> crate::Result<Played> {
    play_logged(
        driver,
        method,
        target,
        budget,
        pass_shinies,
        &mut |_: u64, _: &Trial| {},
    )
}

/// Follows a hunt as it is played.
pub trait Watch {
    /// A trial was logged, so a caller can keep it before the hunt ends. The
    /// number is the driver's frame count when the encounter was judged. The
    /// same start meets the same encounters at the same frames, whatever the
    /// target and the budget are.
    fn logged(&mut self, at: u64, trial: &Trial);

    /// The player stands in the overworld with no battle open, `fresh` when
    /// that is the first time since the last trial. `memory` is what was read
    /// there. A stop word ends the hunt here, where no encounter is half read.
    fn standing(&mut self, _fresh: bool, _memory: &[u8]) -> Option<&'static str> {
        None
    }

    /// A wild Pokemon was read, before anything is decided about it. True
    /// when it is a find that was already kept and decided, so that the hunt
    /// may run from it whatever it is.
    fn met(&mut self, _at: u64, _reading: Reading, _level: u8) -> bool {
        false
    }
}

impl<F: FnMut(u64, &Trial)> Watch for F {
    fn logged(&mut self, at: u64, trial: &Trial) {
        self(at, trial);
    }
}

/// `play_passing`, followed by `watch`.
pub fn play_logged(
    driver: &mut impl Driver,
    method: Method,
    target: Target,
    budget: u64,
    pass_shinies: bool,
    watch: &mut dyn Watch,
) -> crate::Result<Played> {
    admit(Game::Crystal, method)?;
    let Some(map) = method.map() else {
        return Err(
            "The Odd Egg is not a walk. It is hunted from a checkpoint in front of the Day-Care Man, with its own odds."
                .into(),
        );
    };
    let grass = matches!(method, Method::WildGrass { .. });
    let mut tries = 0u32;
    let mut misses = 0u32;
    let mut idle_tries = 0u8;
    let mut miss_counted = false;
    // A press is a try only once the game answers it with this method's own
    // text or a battle.
    let mut awaiting = false;
    // True from the end of this hunt's own battle until the next try.
    let mut left_battle = false;
    let mut log = WorkerLog::new();
    let started = driver.frames();
    let mut observation = driver.run(&[Segment { keys: 0, frames: 1 }])?;
    let limit = started.saturating_add(budget);
    let mut pending: Option<(Reading, Seen)> = None;
    let mut confirmed_run = false;
    let mut wild_fled = false;
    let mut matched = None;
    let mut blind = 0u8;
    let mut script_waits = 0u32;
    let mut unread_place = 0u8;
    let mut battle_waits = 0u32;
    let mut outside = 0u8;
    let mut unread_scene = 0u8;
    let mut odds_repel = None;
    let mut told = 0;
    let mut met_at = 0;
    let mut fresh = true;
    let mut decided = false;
    let stop = loop {
        for trial in &log.trials()[told..] {
            watch.logged(met_at, trial);
            told += 1;
            fresh = true;
        }
        if observation.game_id != Game::Crystal.id() {
            break "wrong game";
        }
        if observation.scene != Scene::Unknown {
            unread_scene = 0;
        }
        if observation.scene != Scene::Battle
            && observation.scene != Scene::Unknown
            && observation.unknown.contains_key("battle")
        {
            log.record(Verdict::Unreadable, None);
            break "unreadable";
        }
        if pending.is_some() && fled_text(&observation) {
            wild_fled = true;
        }
        if let Some(battle) = observation.battle.clone() {
            blind = 0;
            script_waits = 0;
            battle_waits = 0;
            if battle.kind != BattleKind::Wild {
                break "trainer battle";
            }
            let here = observation
                .location
                .as_ref()
                .and_then(|location| location.map.as_deref());
            // Every way out of a battle below asks this first, so that no
            // refusal can drop a shiny.
            let reading = reading_of(&battle.opponent);
            if pending.is_none() {
                met_at = driver.frames();
                decided = watch.met(met_at, reading, battle.opponent.level);
            }
            let stray = !pass_shinies && !decided && reading.dvs.as_ref().is_some_and(gen2_shiny);
            let refused = if here.is_some() && here != Some(map) {
                Some("wrong map")
            } else {
                method_refusal(method, &observation)
            };
            if let Some(stop) = refused {
                if stray {
                    let seen = Seen::from_observation(&observation, method);
                    log.note(
                        seen.fled(Outcome::OtherShiny, reading.species_index),
                        reading.dvs,
                    );
                    matched = Some(reading);
                    break UNPLAYED_SHINY;
                }
                break stop;
            }
            idle_tries = 0;
            if awaiting {
                tries += 1;
                awaiting = false;
            }
            if pending.is_none() {
                odds_repel = observation.repel_steps;
                let seen = Seen::from_observation(&observation, method);
                // An unread battle type or contest timer is not a grass
                // trial. A DV match is handed back. Anything else stops
                // without a button, and it is not counted as a non-match.
                // Fishing and headbutt have their own battle type.
                let own_table = observation.encounter_kind == method.encounter()
                    && observation.bug_contest == Some(false)
                    && (!grass || observation.travel.is_some());
                if !own_table {
                    if !decided
                        && !matches!(target, Target::Species(_))
                        && judge(target, reading) == Verdict::Keep
                    {
                        log.note(seen.matched(reading.species_index), reading.dvs);
                        matched = Some(reading);
                        break "match";
                    }
                    if stray {
                        log.note(
                            seen.fled(Outcome::OtherShiny, reading.species_index),
                            reading.dvs,
                        );
                        matched = Some(reading);
                        break OTHER_SHINY;
                    }
                    log.note(seen.unreadable(reading.species_index), reading.dvs);
                    break "unreadable";
                }
                // The species table is the map, the time column, and whether
                // a swarm replaced it. A shiny target still uses the DV rule
                // when the time or the swarm was not read.
                if matches!(target, Target::Species(_))
                    && !species_table_known(method, &observation, here)
                {
                    if stray {
                        log.note(
                            seen.fled(Outcome::OtherShiny, reading.species_index),
                            reading.dvs,
                        );
                        matched = Some(reading);
                        break OTHER_SHINY;
                    }
                    log.note(seen.unreadable(reading.species_index), reading.dvs);
                    break "unreadable";
                }
                match judge(target, reading) {
                    Verdict::Keep if decided => pending = Some((reading, seen)),
                    Verdict::Keep => {
                        log.note(seen.matched(reading.species_index), reading.dvs);
                        matched = Some(reading);
                        break "match";
                    }
                    Verdict::Unreadable => {
                        log.note(seen.unreadable(reading.species_index), reading.dvs);
                        break "unreadable";
                    }
                    Verdict::Flee if stray => {
                        log.note(
                            seen.fled(Outcome::OtherShiny, reading.species_index),
                            reading.dvs,
                        );
                        matched = Some(reading);
                        break OTHER_SHINY;
                    }
                    Verdict::Flee => pending = Some((reading, seen)),
                }
            }
            // A match already returned. The lead fainting or a failed flee
            // is not a completed trial, and neither one is allowed to press
            // on.
            if battle.player.hp == 0 {
                break "fainted";
            }
            if cannot_escape(&observation) {
                break "cannot escape";
            }
            if battle.opponent.hp == 0 {
                // The hunt never attacks, so this is recoil or a move of
                // the wild Pokemon's own. The reading still counts once.
                if let Some((reading, seen)) = pending.take() {
                    log.note(
                        seen.fled(Outcome::Fainted, reading.species_index),
                        reading.dvs,
                    );
                }
                break "battle ended";
            }
            let motion = flee_menu(
                observation
                    .menu
                    .as_ref()
                    .map(|menu| menu.cursor_line.as_str()),
            );
            if driver.frames() >= limit {
                break "frame budget";
            }
            if motion == MenuMove::Confirm {
                confirmed_run = true;
            } else if motion != MenuMove::Advance {
                // The menu is up again after a RUN that did not end the
                // battle, so that RUN is not what ends it later. Text after
                // a RUN, such as the game's own "Got away safely!", is not
                // the menu and leaves the RUN standing.
                confirmed_run = false;
            }
            observation = driver.run(&press(menu_key(motion)))?;
            continue;
        }
        if cannot_escape(&observation) {
            break "cannot escape";
        }
        // A pending trial finishes only on an ending that was read: the
        // battle scene is gone and the battle record is not merely unread.
        // Two frames that disagree while the battle is still up are waited
        // out below, and the same Pokemon is not judged twice.
        let battle_over = observation.scene != Scene::Battle && observation.scene != Scene::Unknown;
        if battle_over && let Some((reading, seen)) = pending.take() {
            // The game's own text is the evidence that the wild Pokemon
            // ended it. Without that text and without our RUN, the ending
            // is not known, and the hunt stops as it always has.
            let fled = if wild_fled {
                Outcome::FledByPokemon
            } else if confirmed_run {
                Outcome::FledByUs
            } else {
                break "battle ended";
            };
            log.note(seen.fled(fled, reading.species_index), reading.dvs);
            confirmed_run = false;
            wild_fled = false;
            left_battle = true;
        }
        if let Some(stop) = method_refusal(method, &observation) {
            break stop;
        }
        if observation.scene == Scene::Overworld {
            for trial in &log.trials()[told..] {
                watch.logged(met_at, trial);
                told += 1;
                fresh = true;
            }
            if let Some(stop) = watch.standing(std::mem::take(&mut fresh), driver.sampled()) {
                break stop;
            }
        }
        match observation.scene {
            Scene::Overworld if !grass => {
                script_waits = 0;
                let Some(here) = observation.location.as_ref() else {
                    unread_place += 1;
                    if unread_place >= UNREAD_PLACE_LIMIT {
                        log.record(Verdict::Unreadable, None);
                        break "unreadable";
                    }
                    if driver.frames() >= limit {
                        break "frame budget";
                    }
                    observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                    continue;
                };
                unread_place = 0;
                outside = 0;
                if here.map.as_deref() != Some(map) {
                    break "wrong map";
                }
                // The rod or the move is read now, before the button, and
                // an unread one does not authorize the press.
                if let Some(stop) = try_refusal(method, &observation) {
                    break stop;
                }
                // A press that brought neither text nor a battle means the
                // player is not facing water or a tree.
                if idle_tries >= IDLE_TRY_LIMIT {
                    break "nothing happened";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                idle_tries += 1;
                awaiting = true;
                left_battle = false;
                miss_counted = false;
                let key = if matches!(method, Method::Fishing { .. }) {
                    SELECT
                } else {
                    A
                };
                observation = driver.run(&[
                    Segment {
                        keys: u16::from(key),
                        frames: 4,
                    },
                    Segment {
                        keys: 0,
                        frames: 20,
                    },
                ])?;
            }
            Scene::TextOrMenu | Scene::Scripted if !grass => {
                idle_tries = 0;
                let said = method_text(method, &observation, left_battle);
                if awaiting && said != Said::Other {
                    tries += 1;
                    awaiting = false;
                }
                // The game writes the fishing battle type before it says
                // there is a bite (pret `FishFunction.TryFish`).
                if said == Said::Bite {
                    match observation.encounter_kind {
                        Some(EncounterKind::Fish) => {}
                        None => {
                            log.record(Verdict::Unreadable, None);
                            break "unreadable";
                        }
                        Some(_) => break "not a fishing bite",
                    }
                }
                if choice_prompt(&observation) {
                    // The only question this method answers is the game's
                    // own "Want to HEADBUTT it?". YES is under the cursor.
                    if said != Said::Asks {
                        break "prompt";
                    }
                    if driver.frames() >= limit {
                        break "frame budget";
                    }
                    script_waits = 0;
                    observation = driver.run(&press(A))?;
                    continue;
                }
                script_waits += 1;
                if script_waits >= SCRIPT_WAIT_LIMIT {
                    break "scripted";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                // "Nope. Nothing..." waits for a button without an arrow.
                observation = if said == Said::Miss {
                    if !miss_counted {
                        misses += 1;
                        miss_counted = true;
                    }
                    driver.run(&press(B))?
                } else if waiting_for_button(&observation) {
                    // Any text that is not this method's stays on screen
                    // and is not dismissed.
                    if said == Said::Other {
                        break "unexpected text";
                    }
                    driver.run(&press(B))?
                } else {
                    driver.run(&[Segment { keys: 0, frames: 8 }])?
                };
            }
            Scene::Overworld => {
                script_waits = 0;
                let (Some(here), Some(_)) = (observation.location.as_ref(), observation.travel)
                else {
                    // The two samples disagreed, or how the player is moving
                    // was not read. Wait. Do not step, and do not call an
                    // unread tile a different map or an unread player grass.
                    unread_place += 1;
                    if unread_place >= UNREAD_PLACE_LIMIT {
                        log.record(Verdict::Unreadable, None);
                        break "unreadable";
                    }
                    if driver.frames() >= limit {
                        break "frame budget";
                    }
                    observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
                    continue;
                };
                unread_place = 0;
                outside = 0;
                if here.map.as_deref() != Some(map) {
                    break "wrong map";
                }
                if let Some(direction) = observation.map_view.as_deref().and_then(grass_direction) {
                    blind = 0;
                    if driver.frames() >= limit {
                        break "frame budget";
                    }
                    observation = driver.run(&[
                        Segment {
                            keys: u16::from(direction),
                            frames: 16,
                        },
                        Segment { keys: 0, frames: 2 },
                    ])?;
                } else {
                    blind += 1;
                    if blind >= BLIND_GRASS_LIMIT {
                        break "no grass in view";
                    }
                    if driver.frames() >= limit {
                        break "frame budget";
                    }
                    observation = driver.run(&[Segment {
                        keys: 0,
                        frames: 30,
                    }])?;
                }
            }
            Scene::TextOrMenu | Scene::Scripted => {
                if choice_prompt(&observation) {
                    break "prompt";
                }
                script_waits += 1;
                if script_waits >= SCRIPT_WAIT_LIMIT {
                    break "scripted";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                // B dismisses a waiting text box and declines a nickname.
                // A movement script ignores it, so the intro can finish.
                observation = if waiting_for_button(&observation) {
                    driver.run(&press(B))?
                } else {
                    driver.run(&[Segment { keys: 0, frames: 8 }])?
                };
            }
            Scene::Battle => {
                // The mode bit flips before the player is sent out. The wild
                // text waits on a button, and the record is not valid yet.
                battle_waits += 1;
                if battle_waits >= BATTLE_OPEN_LIMIT {
                    log.record(Verdict::Unreadable, None);
                    break "unreadable";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                observation = if waiting_for_button(&observation) {
                    driver.run(&press(B))?
                } else {
                    driver.run(&[Segment { keys: 0, frames: 8 }])?
                };
            }
            Scene::OutsideMap => {
                outside += 1;
                if outside >= OUTSIDE_MAP_LIMIT {
                    break "outside map";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            }
            Scene::Unknown => {
                unread_scene += 1;
                if unread_scene >= UNREAD_SCENE_LIMIT {
                    log.record(Verdict::Unreadable, None);
                    break "unreadable";
                }
                if driver.frames() >= limit {
                    break "frame budget";
                }
                observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            }
        }
    };
    for trial in &log.trials()[told..] {
        watch.logged(met_at, trial);
    }
    Ok(Played {
        method,
        log,
        odds: odds(method, odds_repel),
        stop,
        reading: matched,
        tries,
        misses,
    })
}

/// Presses in a row that may bring neither text nor a battle.
const IDLE_TRY_LIMIT: u8 = 3;
/// Headbutt's move id (pret constants/move_constants.asm).
const HEADBUTT: u8 = 0x1d;

/// What the text on screen is to a fishing or headbutt hunt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// The method's own line: a bite, or the Pokemon using Headbutt.
    Own,
    /// "Oh! A bite!"
    Bite,
    /// The game said there was nothing: no nibble, or an empty tree.
    Miss,
    /// The game asks whether to headbutt the tree.
    Asks,
    Other,
}

/// Classify the screen by the game's own words (pret data/text/common_2.asm:
/// "Oh! A bite!", "Not even a nibble!", "A POKeMON could be in this tree.
/// Want to HEADBUTT it?", "did a HEADBUTT!", "Nope. Nothing...").
fn method_text(method: Method, observation: &Observation, left_battle: bool) -> Said {
    // The screen is eighteen rows with the box border as spaces, and one
    // sentence can span two rows with a blank row between them.
    let text = observation
        .screen_text
        .as_ref()
        .map(|lines| {
            lines
                .iter()
                .flat_map(|line| line.split_whitespace())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    // The words that end this hunt's own battle may still be up after the
    // battle scene is gone: our RUN, or the wild Pokemon's flee. They are
    // this hunt's text only until the next try.
    if left_battle && (text.contains("Got away safely!") || text.contains("fled")) {
        return Said::Own;
    }
    match method {
        Method::Fishing { .. } if text.contains("Not even a nibble!") => Said::Miss,
        Method::Fishing { .. } if text.contains("Oh! A bite!") => Said::Bite,
        Method::Headbutt { .. } if text.contains("Nope. Nothing") => Said::Miss,
        Method::Headbutt { .. } if text.contains("Want to HEADBUTT it?") => Said::Asks,
        Method::Headbutt { .. }
            if text.contains("could be in this tree.") || text.contains("did a HEADBUTT!") =>
        {
            Said::Own
        }
        _ => Said::Other,
    }
}

/// Why a cast or a headbutt must not be pressed. The rod is whatever is on
/// SELECT, and the move must be in the party, as the game itself checks.
fn try_refusal(method: Method, observation: &Observation) -> Option<&'static str> {
    match method {
        // The game refuses a rod while surfing (pret `FishFunction.TryFish`).
        Method::Fishing { .. } if observation.travel == Some(Travel::Surf) => Some("surfing"),
        Method::Fishing { .. } => match observation.registered_item {
            None => Some("rod not read"),
            Some(item) if Rod::from_item(item).is_none() => Some("no rod on select"),
            Some(_) => facing_refusal(observation, AREA_WATER, "not facing water"),
        },
        Method::Headbutt { .. } => match observation.party.as_ref() {
            None => Some("party not read"),
            Some(party)
                if !party
                    .iter()
                    .any(|member| !member.egg && member.moves.ids.contains(&HEADBUTT)) =>
            {
                Some("no headbutt")
            }
            Some(_) => facing_refusal(observation, AREA_HEADBUTT_TREE, "not facing a tree"),
        },
        Method::WildGrass { .. } | Method::OddEgg => None,
    }
}

/// The game acts on the tile in front of the player (pret `FishFunction`,
/// `HeadbuttFunction`). That tile is read from the map before the button: an
/// unread place, facing, or map does not authorize it, and neither does a
/// person or an item standing there.
fn facing_refusal(
    observation: &Observation,
    wanted: u8,
    otherwise: &'static str,
) -> Option<&'static str> {
    match observation.ahead() {
        None => Some("facing not read"),
        Some(mark) if mark == wanted => None,
        Some(_) => Some(otherwise),
    }
}

/// A battle on another table is not this method's trial.
fn method_refusal(method: Method, observation: &Observation) -> Option<&'static str> {
    if matches!(method, Method::WildGrass { .. }) {
        return grass_refusal(observation);
    }
    if observation.bug_contest == Some(true) {
        return Some("bug contest");
    }
    // The game clears the battle type after every battle and writes this
    // method's value during its script (pret `CleanUpBattleRAM`,
    // `FishFunction.TryFish`, `TreeMonEncounter`). Outside a battle the
    // text decides, and a bite is checked against the type where it is read.
    if observation.battle.is_none() && observation.scene != Scene::Battle {
        return None;
    }
    match observation.encounter_kind {
        kind if kind == method.encounter() => None,
        Some(EncounterKind::Normal) => Some("grass or water"),
        Some(EncounterKind::Fish) => Some("fishing"),
        Some(EncounterKind::Tree) => Some("headbutt"),
        Some(EncounterKind::Contest) => Some("bug contest"),
        Some(EncounterKind::Roaming) => Some("roaming"),
        Some(EncounterKind::Other) => Some("another battle type"),
        None => None,
    }
}

/// How an explicit catch ended. Only `Caught` can be sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchEnd {
    /// The matched Pokemon is in the party, with the same species and DVs.
    Caught,
    /// The Balls pocket is empty. Nothing was pressed after that was read.
    NoBalls,
    /// The party has six. A catch would go to a box, which is not read yet.
    PartyFull,
    /// The battle ended and the matched Pokemon is not in the party.
    Gone,
    /// The lead has no HP left.
    Fainted,
    /// A field the catch needs was not read, or the pack was not understood.
    Unreadable,
    FrameBudget,
}

impl CatchEnd {
    pub fn label(self) -> &'static str {
        match self {
            CatchEnd::Caught => "caught",
            CatchEnd::NoBalls => "no balls",
            CatchEnd::PartyFull => "party full",
            CatchEnd::Gone => "gone",
            CatchEnd::Fainted => "fainted",
            CatchEnd::Unreadable => "unreadable",
            CatchEnd::FrameBudget => "frame budget",
        }
    }
}

/// What the catch did. `thrown` counts balls that left the bag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Catch {
    pub end: CatchEnd,
    pub thrown: u8,
}

/// One button in the catch, decided from what is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatchMove {
    /// A direction on the battle menu toward PACK.
    Toward(u8),
    /// A on PACK, on a ball in the list, or on USE.
    Confirm,
    /// RIGHT in the pack: the next pocket.
    NextPocket,
    /// B: advance text, and answer NO to the nickname question.
    Advance,
}

/// Ball names the Balls pocket can list. A name must match one of these in
/// full, so SMOKE BALL, LIGHT BALL, and GS BALL in other pockets are never
/// used. The accented letter in the plainest ball is not read, so that name
/// is matched by its first three letters.
const BALL_NAMES: [&str; 11] = [
    "MASTER", "ULTRA", "GREAT", "POK", "HEAVY", "LEVEL", "LURE", "FAST", "FRIEND", "MOON", "LOVE",
];

fn is_ball(row: &str) -> bool {
    let name = row.split('×').next().unwrap_or(row).trim();
    let Some(kind) = name.strip_suffix("BALL") else {
        return false;
    };
    let kind = kind.trim_end();
    BALL_NAMES.iter().any(|ball| {
        if *ball == "POK" {
            kind.starts_with("POK") && kind.chars().count() <= 4
        } else {
            kind == *ball
        }
    })
}

fn marked(cursor_line: Option<&str>) -> Option<&str> {
    cursor_line.and_then(|line| line.split('▶').nth(1))
}

/// Decide the next catch button from the cursor row and the screen.
///
/// The Crystal battle menu is FIGHT and PKMN above PACK and RUN. In the pack,
/// the Balls pocket lists ball names, and choosing one offers USE with the
/// chosen row marked by a hollow cursor. A cursor on any other row is treated
/// as a pack pocket without a ball under it, whether or not CANCEL is in
/// view, so a long pocket is paged past instead of read as text. The catch
/// never chooses FIGHT or RUN, and it confirms USE only for a ball.
pub fn catch_move(cursor_line: Option<&str>, screen: &[String]) -> CatchMove {
    let Some(marked) = marked(cursor_line) else {
        return CatchMove::Advance;
    };
    if marked.starts_with("USE") {
        let chosen = screen
            .iter()
            .filter_map(|line| line.split('▷').nth(1))
            .any(is_ball);
        return if chosen {
            CatchMove::Confirm
        } else {
            CatchMove::Advance
        };
    }
    if marked.starts_with("PACK") {
        CatchMove::Confirm
    } else if marked.starts_with("FIGHT") {
        CatchMove::Toward(DOWN)
    } else if marked.starts_with("PKMN") || marked.starts_with("RUN") {
        CatchMove::Toward(LEFT)
    } else if ["YES", "NO", "QUIT"]
        .iter()
        .any(|entry| marked.trim_end() == *entry)
    {
        CatchMove::Advance
    } else if is_ball(marked) {
        CatchMove::Confirm
    } else {
        CatchMove::NextPocket
    }
}

/// Pocket switches before the pack is called unreadable. The pack has four.
const POCKET_LIMIT: u8 = 8;
/// Samples outside the battle before the result is judged from the party.
const AFTER_BATTLE_LIMIT: u32 = 400;

fn battle_menu(cursor_line: Option<&str>) -> bool {
    marked(cursor_line).is_some_and(|marked| {
        ["FIGHT", "PKMN", "PACK", "RUN"]
            .iter()
            .any(|entry| marked.starts_with(entry))
    })
}

fn ball_total(observation: &Observation) -> Option<u32> {
    observation
        .bag
        .as_ref()
        .map(|bag| bag.balls.iter().map(|stack| u32::from(stack.count)).sum())
}

fn holds(observation: &Observation, reading: Reading) -> Option<bool> {
    let party = observation.party.as_ref()?;
    Some(party.iter().any(|member| {
        Some(member.species_index) == reading.species_index && Some(member.dvs) == reading.dvs
    }))
}

/// Throw balls at the matched wild Pokemon until it is caught, the balls run
/// out, or the battle ends.
///
/// This is the explicit action a match waits for. It is called only on a
/// reading that `play` returned as a match, with that battle still open. It
/// opens PACK, uses a ball from the Balls pocket, and repeats. It never
/// chooses FIGHT or RUN, so it cannot knock the Pokemon out or flee. It
/// declines the nickname. A catch counts only when the party then holds a
/// Pokemon with the same species and the same four DVs. This does not save.
pub fn catch(
    driver: &mut impl Driver,
    reading: Reading,
    budget: u64,
) -> crate::Result<(Observation, Catch)> {
    let limit = driver.frames().saturating_add(budget);
    let mut observation = driver.run(&[Segment { keys: 0, frames: 1 }])?;
    let already = holds(&observation, reading);
    let start_balls = ball_total(&observation);
    let mut pockets = 0u8;
    let mut after = 0u32;
    let thrown = |now: &Observation| -> u8 {
        match (start_balls, ball_total(now)) {
            (Some(before), Some(left)) => {
                u8::try_from(before.saturating_sub(left)).unwrap_or(u8::MAX)
            }
            _ => 0,
        }
    };
    let end = loop {
        if observation.game_id != Game::Crystal.id() || already != Some(false) {
            // A wrong game, an unread party, or a party that already holds
            // this exact Pokemon cannot prove a catch.
            break CatchEnd::Unreadable;
        }
        if driver.frames() >= limit {
            break CatchEnd::FrameBudget;
        }
        if observation.scene == Scene::Unknown {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        }
        if observation.scene != Scene::Battle {
            if observation.scene == Scene::Overworld {
                match holds(&observation, reading) {
                    Some(true) => break CatchEnd::Caught,
                    Some(false) => break CatchEnd::Gone,
                    None => {}
                }
            }
            after += 1;
            if after >= AFTER_BATTLE_LIMIT {
                break CatchEnd::Unreadable;
            }
            // The Pokedex page and the nickname question follow a catch.
            observation = if observation.scene == Scene::Overworld
                || observation.scene == Scene::OutsideMap
            {
                driver.run(&[Segment { keys: 0, frames: 8 }])?
            } else {
                driver.run(&press(B))?
            };
            continue;
        }
        let Some(battle) = observation.battle.as_ref() else {
            observation = driver.run(&[Segment { keys: 0, frames: 8 }])?;
            continue;
        };
        if battle.kind != BattleKind::Wild {
            break CatchEnd::Unreadable;
        }
        if battle.player.hp == 0 {
            break CatchEnd::Fainted;
        }
        let cursor = observation
            .menu
            .as_ref()
            .map(|menu| menu.cursor_line.as_str());
        let screen = observation.screen_text.as_deref().unwrap_or(&[]);
        let action = catch_move(cursor, screen);
        if battle_menu(cursor) {
            pockets = 0;
        }
        if battle_menu(cursor) || action == CatchMove::Confirm {
            // Decide before every A, and before the first direction, so a
            // ball is never spent on a bag or a party that was not read.
            match ball_total(&observation) {
                Some(0) => break CatchEnd::NoBalls,
                Some(_) => {}
                None => break CatchEnd::Unreadable,
            }
            match observation.party.as_ref().map(Vec::len) {
                Some(count) if count >= 6 => break CatchEnd::PartyFull,
                Some(_) => {}
                None => break CatchEnd::Unreadable,
            }
        }
        let keys = match action {
            CatchMove::Toward(direction) => direction,
            CatchMove::Confirm => A,
            CatchMove::NextPocket => {
                pockets += 1;
                if pockets > POCKET_LIMIT {
                    break CatchEnd::Unreadable;
                }
                RIGHT
            }
            CatchMove::Advance => B,
        };
        observation = driver.run(&press(keys))?;
    };
    let thrown = thrown(&observation);
    Ok((observation, Catch { end, thrown }))
}

/// Map, coordinates, time, and Repel as read on the battle that was judged.
struct Seen {
    map: Option<String>,
    x: Option<u8>,
    y: Option<u8>,
    time_of_day: Option<TimeOfDay>,
    repel_steps: Option<u8>,
    encounter_kind: Option<EncounterKind>,
    bug_contest: Option<bool>,
    travel: Option<Travel>,
    grass_swarm: Option<bool>,
    rate_music: Option<RateMusic>,
    rod: Option<Rod>,
    fish_swarm: Option<FishSwarm>,
    tree_score: Option<methods::TreeScore>,
}

/// The score of the tree in front of the player, from the place, the
/// facing, and the trainer ID. None when any of them was not read.
fn tree_ahead_score(observation: &Observation) -> Option<methods::TreeScore> {
    let location = observation.location.as_ref()?;
    let (dx, dy) = observation.facing?.step();
    let x = u8::try_from(i32::from(location.x) + dx).ok()?;
    let y = u8::try_from(i32::from(location.y) + dy).ok()?;
    let trainer_id = observation.player.as_ref()?.trainer_id;
    Some(methods::tree_score(x, y, trainer_id))
}

impl Seen {
    fn from_observation(observation: &Observation, method: Method) -> Self {
        let location = observation.location.as_ref();
        Self {
            map: location.and_then(|location| location.map.clone()),
            x: location.map(|location| location.x),
            y: location.map(|location| location.y),
            time_of_day: observation.time_of_day,
            repel_steps: observation.repel_steps,
            encounter_kind: observation.encounter_kind,
            bug_contest: observation.bug_contest,
            travel: observation.travel,
            grass_swarm: observation.grass_swarm,
            rate_music: observation.rate_music,
            // The rod that was cast is the one on SELECT.
            rod: matches!(method, Method::Fishing { .. })
                .then(|| observation.registered_item.and_then(Rod::from_item))
                .flatten(),
            fish_swarm: observation.fish_swarm,
            tree_score: matches!(method, Method::Headbutt { .. })
                .then(|| tree_ahead_score(observation))
                .flatten(),
        }
    }

    fn matched(self, species_index: Option<u8>) -> Trial {
        self.ended(Verdict::Keep, Outcome::Matched, species_index)
    }

    fn unreadable(self, species_index: Option<u8>) -> Trial {
        self.ended(Verdict::Unreadable, Outcome::Unreadable, species_index)
    }

    /// A non-match whose battle ended the way `outcome` says.
    fn fled(self, outcome: Outcome, species_index: Option<u8>) -> Trial {
        self.ended(Verdict::Flee, outcome, species_index)
    }

    fn ended(self, verdict: Verdict, outcome: Outcome, species_index: Option<u8>) -> Trial {
        Trial {
            map: self.map,
            x: self.x,
            y: self.y,
            time_of_day: self.time_of_day,
            repel_steps: self.repel_steps,
            encounter_kind: self.encounter_kind,
            bug_contest: self.bug_contest,
            travel: self.travel,
            grass_swarm: self.grass_swarm,
            rate_music: self.rate_music,
            rod: self.rod,
            fish_swarm: self.fish_swarm,
            tree_score: self.tree_score,
            flee_risk: species_index.and_then(flee_risk),
            verdict,
            outcome,
            species_index,
            dvs: None,
        }
    }
}

/// A grass hunt does not press when the battle is another table, or when the
/// contest timer is still running. `Normal` can still be surf; that byte is
/// not separate. An unread kind does not stop here. A leftover battle type
/// on the overworld does not stop either: pret's failed encounter check
/// writes normal on the next step.
fn grass_refusal(observation: &Observation) -> Option<&'static str> {
    if observation.bug_contest == Some(true) {
        return Some("bug contest");
    }
    // On water the game uses the water table and its own slot odds. The
    // game decides that from the tile under the player (`CheckOnWater`).
    // The player state stands in for it here: only a surfing player can
    // be on a water tile.
    if observation.travel == Some(Travel::Surf) {
        return Some("surfing");
    }
    if observation.battle.is_none() && observation.scene == Scene::Overworld {
        return None;
    }
    match observation.encounter_kind {
        Some(EncounterKind::Fish) => Some("fishing"),
        Some(EncounterKind::Tree) => Some("headbutt"),
        Some(EncounterKind::Contest) => Some("bug contest"),
        Some(EncounterKind::Roaming) => Some("roaming"),
        Some(EncounterKind::Other) => Some("not grass"),
        Some(EncounterKind::Normal) | None => None,
    }
}

fn species_table_known(method: Method, observation: &Observation, map: Option<&str>) -> bool {
    match method {
        Method::WildGrass { .. } => {}
        // The rod, the time column, and today's swarm pick the table.
        Method::Fishing { .. } => {
            return map.is_some()
                && observation.time_of_day.is_some()
                && observation.fish_swarm.is_some()
                && observation
                    .registered_item
                    .and_then(Rod::from_item)
                    .is_some()
                && observation.encounter_kind == Some(EncounterKind::Fish)
                && observation.bug_contest == Some(false);
        }
        // Both tables of a tree set are known from the map.
        Method::Headbutt { .. } => {
            return map.is_some()
                && observation.encounter_kind == Some(EncounterKind::Tree)
                && observation.bug_contest == Some(false);
        }
        Method::OddEgg => return false,
    }
    observation.time_of_day.is_some()
        && map.is_some()
        && observation.encounter_kind == Some(EncounterKind::Normal)
        && observation.bug_contest == Some(false)
        && observation.grass_swarm.is_some()
        && matches!(
            observation.travel,
            Some(Travel::OnFoot | Travel::Bike | Travel::Other)
        )
}

/// "Wild X fled!", "fled from battle!" after Teleport, and "fled in fear!"
/// after Roar or Whirlwind (pret data/text/battle.asm). "Got away safely!"
/// is our own RUN and has no such word.
fn fled_text(observation: &Observation) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains("fled")))
}

fn cannot_escape(observation: &Observation) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains("Can't escape")))
}

fn menu_key(motion: MenuMove) -> u8 {
    match motion {
        MenuMove::Down => DOWN,
        MenuMove::Right => RIGHT,
        MenuMove::Confirm => A,
        MenuMove::Advance => B,
    }
}

fn choice_prompt(observation: &Observation) -> bool {
    observation
        .menu
        .as_ref()
        .is_some_and(|menu| menu.cursor_line.contains('▶'))
}

fn waiting_for_button(observation: &Observation) -> bool {
    observation
        .screen_text
        .as_ref()
        .is_some_and(|lines| lines.iter().any(|line| line.contains('▼')))
}

fn press(keys: u8) -> Vec<Segment> {
    vec![
        Segment {
            keys: u16::from(keys),
            frames: 4,
        },
        Segment { keys: 0, frames: 8 },
    ]
}

fn perfect(dvs: &Dvs) -> bool {
    dvs.attack == 15 && dvs.defense == 15 && dvs.speed == 15 && dvs.special == 15
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::observation::Menu;

    fn dvs(attack: u8, defense: u8, speed: u8, special: u8) -> Dvs {
        Dvs::from_packed([(attack << 4) | defense, (speed << 4) | special])
    }

    fn reading(dvs: Option<Dvs>) -> Reading {
        Reading {
            species_index: Some(155),
            dvs,
            held_item: Some(0),
        }
    }

    #[test]
    fn shiny_and_perfect_are_different_stops() {
        let shiny = dvs(10, 10, 10, 10);
        let perfect = dvs(15, 15, 15, 15);
        assert!(gen2_shiny(&shiny));
        assert!(!gen2_shiny(&perfect));
        assert_eq!(judge(Target::Shiny, reading(Some(shiny))), Verdict::Keep);
        // The perfect shiny keeps only Attack 15, never a weaker shiny.
        assert_eq!(
            judge(Target::PerfectShiny, reading(Some(dvs(15, 10, 10, 10)))),
            Verdict::Keep
        );
        assert_eq!(
            judge(Target::PerfectShiny, reading(Some(dvs(14, 10, 10, 10)))),
            Verdict::Flee
        );
        assert_eq!(
            judge(Target::PerfectShiny, reading(Some(dvs(15, 15, 15, 15)))),
            Verdict::Flee
        );
        assert!(admit_target(Method::OddEgg, Target::PerfectShiny).is_err());
        assert_eq!(judge(Target::Shiny, reading(Some(perfect))), Verdict::Flee);
        assert_eq!(
            judge(Target::PerfectDvs, reading(Some(perfect))),
            Verdict::Keep
        );
        assert_eq!(
            judge(Target::PerfectDvs, reading(Some(shiny))),
            Verdict::Flee
        );
        assert_eq!(
            judge(Target::Shiny, reading(Some(dvs(8, 10, 10, 10)))),
            Verdict::Flee
        );
        assert_eq!(
            judge(Target::Shiny, reading(Some(dvs(15, 10, 10, 10)))),
            Verdict::Keep
        );
    }

    #[test]
    fn a_missing_field_is_a_failure_and_not_a_spread() {
        let mut log = WorkerLog::new();
        let verdict = judge(Target::Shiny, reading(None));
        assert_eq!(verdict, Verdict::Unreadable);
        log.record(verdict, None);
        assert_eq!(log.failures(), 1);
        assert_eq!(log.readable(), 0);
        assert_eq!(log.distinct_spreads(), 0);

        let species_only = Reading {
            species_index: Some(16),
            dvs: None,
            held_item: None,
        };
        assert_eq!(judge(Target::Species(19), species_only), Verdict::Flee);
        assert_eq!(
            judge(Target::Species(16), species_only),
            Verdict::Unreadable
        );
        assert_eq!(
            judge(
                Target::HeldItem(1),
                Reading {
                    species_index: Some(16),
                    dvs: Some(dvs(1, 2, 3, 4)),
                    held_item: None,
                }
            ),
            Verdict::Unreadable
        );
    }

    #[test]
    fn a_repeat_spread_is_not_another_distinct_trial() {
        let spread = dvs(2, 10, 10, 10);
        let mut log = WorkerLog::new();
        log.record(Verdict::Flee, Some(spread));
        log.record(Verdict::Flee, Some(spread));
        log.record(Verdict::Keep, Some(dvs(3, 10, 10, 10)));
        assert_eq!(log.readable(), 3);
        assert_eq!(log.distinct_spreads(), 2);
        assert_eq!(log.repeats(), 1);
        assert_eq!(log.failures(), 0);
    }

    #[test]
    fn repel_changes_the_stated_odds_and_yellow_is_refused() {
        let method = Method::WildGrass { map: "ROUTE_29" };
        assert!(odds(method, Some(0)).contains("Repel is off"));
        assert!(odds(method, Some(40)).contains("Repel is on"));
        assert!(odds(method, None).contains("was not read"));
        assert!(!odds(method, None).contains("Repel is off"));
        assert!(admit(Game::Crystal, method).is_ok());
        assert!(admit(Game::Yellow, method).is_err());
        assert!(admit(Game::Crystal, Method::WildGrass { map: "" }).is_err());
    }

    #[test]
    fn a_sealed_keep_names_two_revisions_and_does_not_claim_legitimacy() {
        let method = Method::WildGrass { map: "ROUTE_29" };
        let seen = reading(Some(dvs(10, 10, 10, 10)));
        let kept = seal(method, Target::Shiny, seen, 4, 5).unwrap();
        assert_eq!(kept.before_revision, 4);
        assert_eq!(kept.after_revision, 5);
        assert_eq!(kept.dvs, seen.dvs.unwrap());
        assert!(seal(method, Target::Shiny, seen, 5, 5).is_err());
        assert!(seal(method, Target::Shiny, reading(None), 4, 5).is_err());
        let note = preservation_note();
        let lower = note.to_ascii_lowercase();
        assert!(!lower.contains("legal"));
        assert!(!lower.contains("legitimate"));
        assert!(!lower.contains("tournament"));
    }

    #[test]
    fn the_battle_menu_moves_toward_run_and_confirms_it() {
        assert_eq!(flee_menu(Some("▶FIGHT  PKMN")), MenuMove::Down);
        assert_eq!(flee_menu(Some(" FIGHT ▶PKMN")), MenuMove::Down);
        assert_eq!(flee_menu(Some("▶PACK   RUN")), MenuMove::Right);
        assert_eq!(flee_menu(Some(" PACK  ▶RUN")), MenuMove::Confirm);
        assert_eq!(flee_menu(Some("Wild SENTRET appeared!")), MenuMove::Advance);
        assert_eq!(flee_menu(None), MenuMove::Advance);
    }

    fn mon(spread: Dvs, item: u8) -> Pokemon {
        use crate::observation::{Moves, Pokemon, Stats};

        Pokemon {
            species_index: 155,
            species: Some("Cyndaquil".into()),
            nickname: None,
            level: 5,
            hp: 20,
            max_hp: 20,
            status: 0,
            dvs: spread,
            moves: Moves {
                ids: [0; 4],
                pp: [0; 4],
            },
            stats: Stats {
                attack: 10,
                defense: 10,
                speed: 10,
                special: 10,
                special_defense: None,
            },
            experience: None,
            shiny: Some(gen2_shiny(&spread)),
            held_item: Some(item),
            egg: false,
        }
    }

    pub(crate) fn overworld() -> Observation {
        use std::collections::BTreeMap;

        use crate::observation::{Location, Observation, Policy, SCHEMA_VERSION, Scene};

        let mut rows = vec!["..........".to_string(); 9];
        rows[4] = "....@,....".into();
        Observation {
            schema_version: SCHEMA_VERSION,
            game_id: Game::Crystal.id().into(),
            policy: Policy::MemoryAssisted,
            frame: 0,
            scene: Scene::Overworld,
            location: Some(Location {
                map_group: Some(1),
                map_id: 0,
                map: Some("ROUTE_29".into()),
                x: 4,
                y: 4,
            }),
            player: None,
            party: None,
            battle: None,
            screen_text: None,
            menu: None,
            map_view: Some(rows),
            unknown: BTreeMap::new(),
            time_of_day: Some(TimeOfDay::Morning),
            repel_steps: Some(0),
            encounter_kind: Some(EncounterKind::Normal),
            bug_contest: Some(false),
            area: None,
            bag: None,
            travel: Some(crate::observation::Travel::OnFoot),
            grass_swarm: Some(false),
            rate_music: Some(crate::observation::RateMusic::Normal),
            towns_visited: None,
            registered_item: None,
            fish_swarm: None,
            facing: None,
            story: None,
            story_facts: None,
            pockets: None,
        }
    }

    fn other_map() -> Observation {
        let mut observation = overworld();
        observation.location.as_mut().unwrap().map = Some("ROUTE_30".into());
        observation
    }

    pub(crate) fn got_away() -> Observation {
        use crate::observation::Scene;

        let mut observation = overworld();
        observation.scene = Scene::Scripted;
        observation.map_view = None;
        observation.screen_text = Some(vec!["Got away safely!▼".into()]);
        observation
    }

    /// The wild Pokemon's own flee, as the battle shows it.
    fn fled_away(spread: Dvs) -> Observation {
        let mut observation = battle(spread, "");
        observation.menu = None;
        observation.screen_text = Some(vec!["Wild PIDGEY".into(), "fled!".into()]);
        observation
    }

    /// A battle scene whose record was not read on this sample.
    fn unread_battle() -> Observation {
        use crate::observation::Scene;

        let mut observation = overworld();
        observation.scene = Scene::Battle;
        observation.map_view = None;
        observation
    }

    fn outside_map() -> Observation {
        let mut observation = overworld();
        observation.scene = Scene::OutsideMap;
        observation.location = None;
        observation.map_view = None;
        observation
            .unknown
            .insert("location".into(), "map engine is not active".into());
        observation
    }

    pub(crate) fn battle(spread: Dvs, cursor: &str) -> Observation {
        use crate::observation::{Battle, BattleKind, Menu, Scene};

        let mut observation = overworld();
        observation.scene = Scene::Battle;
        observation.map_view = None;
        observation.battle = Some(Battle {
            kind: BattleKind::Wild,
            player: mon(dvs(8, 8, 8, 8), 0),
            opponent: mon(spread, 0x20),
        });
        observation.menu = Some(Menu {
            cursor_line: cursor.into(),
            current_item: 1,
            max_item: 0,
        });
        observation
    }

    struct Script {
        frames: u64,
        next: std::collections::VecDeque<Observation>,
        presses: Vec<u8>,
    }

    fn script_of(frames: impl IntoIterator<Item = Observation>) -> Script {
        Script {
            frames: 0,
            presses: Vec::new(),
            next: frames.into_iter().collect(),
        }
    }

    impl crate::routine::Driver for Script {
        fn run(&mut self, segments: &[crate::protocol::Segment]) -> crate::Result<Observation> {
            for segment in segments {
                self.frames += u64::from(segment.frames);
                if segment.keys != 0 {
                    self.presses.push(u8::try_from(segment.keys).unwrap());
                }
            }
            Ok(self.next.pop_front().unwrap_or_else(overworld))
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    #[test]
    fn a_played_hunt_flees_once_and_holds_a_shiny_without_pressing_run() {
        let ordinary = dvs(1, 1, 1, 1);
        let shiny = dvs(10, 10, 10, 10);
        let mut script = script_of([
            overworld(),
            battle(ordinary, "▶FIGHT  PKMN"),
            battle(ordinary, "▶PACK   RUN"),
            battle(ordinary, " PACK  ▶RUN"),
            got_away(),
            outside_map(),
            overworld(),
            battle(shiny, "▶FIGHT  PKMN"),
        ]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.reading.unwrap().dvs, Some(shiny));
        assert_eq!(played.log.readable(), 2);
        assert_eq!(played.log.failures(), 0);
        assert_eq!(played.log.distinct_spreads(), 2);
        assert_eq!(played.method, Method::WildGrass { map: "ROUTE_29" });
        assert_eq!(
            script.presses,
            vec![
                crate::routine::RIGHT,
                crate::routine::DOWN,
                crate::routine::RIGHT,
                crate::routine::A,
                crate::routine::B,
                crate::routine::RIGHT,
            ]
        );
        assert_eq!(played.log.trials().len(), 2);
        assert_eq!(played.log.trials()[0].verdict, Verdict::Flee);
        assert_eq!(played.log.trials()[1].verdict, Verdict::Keep);
        assert_eq!(played.log.trials()[1].map.as_deref(), Some("ROUTE_29"));
        assert_eq!(
            (played.log.trials()[1].x, played.log.trials()[1].y),
            (Some(4), Some(4))
        );
        assert_eq!(played.log.trials()[1].time_of_day, Some(TimeOfDay::Morning));
        assert_eq!(played.log.trials()[1].repel_steps, Some(0));
        assert!(played.odds.contains("Repel is off"));

        let mut trapped = battle(ordinary, "▶FIGHT  PKMN");
        trapped.screen_text = Some(vec!["Can't escape!".into()]);
        trapped.repel_steps = Some(40);
        let trapped = play(
            &mut script_of([trapped]),
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(trapped.stop, "cannot escape");
        assert!(trapped.odds.contains("Repel is on"));
        assert!(trapped.log.trials().is_empty());
        assert_eq!(trapped.log.readable(), 0);
        assert_eq!(trapped.log.failures(), 0);
        assert!(trapped.reading.is_none());
    }

    #[test]
    fn a_shiny_that_is_not_the_target_stops_the_hunt_unless_passed() {
        let shiny = dvs(10, 10, 10, 10);
        let grass = Method::WildGrass { map: "ROUTE_29" };
        let met = || {
            script_of([
                overworld(),
                battle(shiny, "▶FIGHT  PKMN"),
                battle(shiny, "▶PACK   RUN"),
                battle(shiny, " PACK  ▶RUN"),
                got_away(),
                other_map(),
            ])
        };
        for target in [Target::PerfectShiny, Target::PerfectDvs, Target::Species(1)] {
            let mut driver = met();
            let played = play(&mut driver, grass, target, 10_000).unwrap();
            assert_eq!(played.stop, OTHER_SHINY, "{target:?}");
            assert_eq!(played.reading.unwrap().dvs, Some(shiny));
            // It walked into the battle and pressed nothing after that.
            assert_eq!(driver.presses, vec![crate::routine::RIGHT]);
            let trial = &played.log.trials()[0];
            assert_eq!(trial.verdict, Verdict::Flee);
            assert_eq!(trial.outcome, Outcome::OtherShiny);
            assert_eq!(trial.dvs, Some(shiny));
            assert_eq!(report(&played, None)["trials"][0]["shiny"], true);
        }
        let passed = play_passing(&mut met(), grass, Target::PerfectShiny, 10_000, true).unwrap();
        assert_eq!(passed.stop, "wrong map");
        assert_eq!(passed.log.trials()[0].outcome, Outcome::FledByUs);
    }

    #[test]
    fn no_refusal_drops_a_shiny() {
        let shiny = dvs(10, 10, 10, 10);
        let grass = Method::WildGrass { map: "ROUTE_29" };
        let changed = |change: fn(&mut Observation)| {
            let mut seen = battle(shiny, "▶FIGHT  PKMN");
            change(&mut seen);
            seen
        };
        let roaming = changed(|seen| seen.encounter_kind = Some(EncounterKind::Roaming));
        let contest = changed(|seen| seen.bug_contest = Some(true));
        let swarm = changed(|seen| seen.grass_swarm = None);
        let kind = changed(|seen| seen.encounter_kind = None);
        for (seen, target, stop, passed) in [
            (&roaming, Target::PerfectShiny, UNPLAYED_SHINY, "roaming"),
            (&roaming, Target::Shiny, UNPLAYED_SHINY, "roaming"),
            (&contest, Target::Shiny, UNPLAYED_SHINY, "bug contest"),
            (&swarm, Target::Species(1), OTHER_SHINY, "unreadable"),
            (&kind, Target::PerfectShiny, OTHER_SHINY, "unreadable"),
            (&kind, Target::Shiny, "match", "match"),
        ] {
            let mut driver = script_of([overworld(), seen.clone()]);
            let played = play(&mut driver, grass, target, 10_000).unwrap();
            assert_eq!(played.stop, stop, "{target:?}");
            assert_eq!(played.reading.unwrap().dvs, Some(shiny));
            assert_eq!(played.log.trials()[0].dvs, Some(shiny));
            assert_eq!(driver.presses, vec![crate::routine::RIGHT]);
            let mut driver = script_of([overworld(), seen.clone()]);
            let played = play_passing(&mut driver, grass, target, 10_000, true).unwrap();
            assert_eq!(played.stop, passed, "{target:?}");
        }
    }

    #[test]
    fn a_perfect_spread_is_fled_and_a_species_match_is_held() {
        let perfect = dvs(15, 15, 15, 15);
        assert!(!gen2_shiny(&perfect));
        let mut driver = script_of([
            overworld(),
            battle(perfect, "▶FIGHT  PKMN"),
            battle(perfect, "▶PACK   RUN"),
            battle(perfect, " PACK  ▶RUN"),
            other_map(),
        ]);
        let fled = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(fled.stop, "wrong map");
        assert_eq!(fled.log.readable(), 1);
        assert!(fled.reading.is_none());
        assert_eq!(
            driver.presses,
            vec![
                crate::routine::RIGHT,
                crate::routine::DOWN,
                crate::routine::RIGHT,
                crate::routine::A,
            ]
        );

        let mut driver = script_of([overworld(), battle(dvs(1, 2, 3, 4), "▶FIGHT  PKMN")]);
        let held = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Species(155),
            10_000,
        )
        .unwrap();
        assert_eq!(held.stop, "match");
        assert_eq!(held.reading.unwrap().species_index, Some(155));
        assert_eq!(held.log.readable(), 1);
        assert_eq!(driver.presses, vec![crate::routine::RIGHT]);
    }

    #[test]
    fn a_keep_survives_a_faint_and_a_zero_budget_and_other_games_press_nothing() {
        let shiny = dvs(10, 10, 10, 10);
        let mut opening = battle(shiny, "▶FIGHT  PKMN");
        opening.battle.as_mut().unwrap().player.hp = 0;
        let mut driver = script_of([opening]);
        let kept = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            0,
        )
        .unwrap();
        assert_eq!(kept.stop, "match");
        assert_eq!(kept.reading.unwrap().dvs, Some(shiny));
        assert!(driver.presses.is_empty());

        let mut yellow = overworld();
        yellow.game_id = Game::Yellow.id().into();
        let mut driver = script_of([yellow]);
        let refused = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(refused.stop, "wrong game");
        assert_eq!(refused.log.readable(), 0);
        assert!(driver.presses.is_empty());

        let mut unread = overworld();
        unread.scene = Scene::Unknown;
        let shiny = dvs(10, 10, 10, 10);
        let mut driver = script_of([unread, battle(shiny, "▶FIGHT  PKMN")]);
        let recovered = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(recovered.stop, "match");
        assert_eq!(recovered.log.failures(), 0);
        assert!(driver.presses.is_empty());

        let mut stuck = overworld();
        stuck.scene = Scene::Unknown;
        let mut driver = script_of(vec![stuck; usize::from(super::UNREAD_SCENE_LIMIT)]);
        let failed = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(failed.stop, "unreadable");
        assert_eq!(failed.log.failures(), 1);
        assert_eq!(failed.log.readable(), 0);
        assert!(driver.presses.is_empty());

        let mut trainer = battle(dvs(1, 1, 1, 1), "▶FIGHT  PKMN");
        trainer.battle.as_mut().unwrap().kind = BattleKind::Trainer;
        let mut driver = script_of([trainer]);
        let trainer = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(trainer.stop, "trainer battle");
        assert_eq!(trainer.log.readable(), 0);
        assert!(driver.presses.is_empty());

        let mut lead_down = battle(dvs(1, 1, 1, 1), "▶FIGHT  PKMN");
        lead_down.battle.as_mut().unwrap().player.hp = 0;
        let mut driver = script_of([lead_down]);
        let fainted = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(fainted.stop, "fainted");
        assert_eq!(fainted.log.readable(), 0);
        assert!(driver.presses.is_empty());

        let mut prompt = overworld();
        prompt.scene = Scene::Scripted;
        prompt.menu = Some(Menu {
            cursor_line: "▶YES  NO".into(),
            current_item: 1,
            max_item: 0,
        });
        let mut driver = script_of([prompt]);
        let prompt = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(prompt.stop, "prompt");
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn a_blank_map_and_a_moving_script_wait_and_a_stuck_script_stops() {
        let shiny = dvs(10, 10, 10, 10);
        let mut frames = vec![overworld(); 7];
        for frame in &mut frames {
            frame.map_view = None;
        }
        frames.push(overworld());
        frames.push(battle(shiny, "▶FIGHT  PKMN"));
        let mut driver = script_of(frames);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(driver.presses, vec![crate::routine::RIGHT]);

        let mut intro = overworld();
        intro.scene = Scene::Scripted;
        intro.map_view = None;
        let mut driver = script_of([intro, overworld(), battle(shiny, "▶FIGHT  PKMN")]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(driver.presses, vec![crate::routine::RIGHT]);

        let mut stuck = overworld();
        stuck.scene = Scene::Scripted;
        stuck.map_view = None;
        let mut driver = script_of(vec![stuck; usize::from(80u16)]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "scripted");
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn a_step_that_splits_the_two_samples_is_not_another_map() {
        let shiny = dvs(10, 10, 10, 10);
        let mut split = overworld();
        split.location = None;
        split.unknown.insert(
            "location".into(),
            "changed between consecutive frames".into(),
        );
        let mut driver = script_of([split, overworld(), battle(shiny, "▶FIGHT  PKMN")]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.log.failures(), 0);
        assert_eq!(played.log.readable(), 1);
        assert_eq!(driver.presses, vec![crate::routine::RIGHT]);

        let mut stuck = overworld();
        stuck.location = None;
        stuck.unknown.insert(
            "location".into(),
            "changed between consecutive frames".into(),
        );
        let mut driver = script_of(vec![stuck; usize::from(super::UNREAD_PLACE_LIMIT)]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "unreadable");
        assert_eq!(played.log.failures(), 1);
        assert!(played.log.trials().is_empty());
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn a_battle_record_that_is_still_loading_is_waited_out() {
        let shiny = dvs(10, 10, 10, 10);
        let mut opening = overworld();
        opening.scene = Scene::Battle;
        opening.map_view = None;
        opening.battle = None;
        opening.unknown.insert(
            "battle".into(),
            "record fails species, level, or HP checks".into(),
        );
        let mut driver = script_of([opening, battle(shiny, "▶FIGHT  PKMN")]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.log.failures(), 0);
        assert_eq!(played.log.readable(), 1);
        assert!(driver.presses.is_empty());

        let mut prompt = overworld();
        prompt.scene = Scene::Battle;
        prompt.map_view = None;
        prompt.battle = None;
        prompt.unknown.insert(
            "battle".into(),
            "record fails species, level, or HP checks".into(),
        );
        prompt.screen_text = Some(vec!["Wild SENTRET appeared!▼".into()]);
        let mut driver = script_of([prompt, battle(shiny, "▶FIGHT  PKMN")]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(driver.presses, vec![B]);

        let mut stuck = overworld();
        stuck.scene = Scene::Battle;
        stuck.map_view = None;
        stuck.battle = None;
        stuck.unknown.insert(
            "battle".into(),
            "record fails species, level, or HP checks".into(),
        );
        let mut driver = script_of(vec![
            stuck;
            usize::try_from(super::BATTLE_OPEN_LIMIT).unwrap()
        ]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "unreadable");
        assert_eq!(played.log.failures(), 1);
        assert!(played.log.trials().is_empty());
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn a_fade_after_a_flee_is_waited_out() {
        let mut driver = script_of(vec![outside_map(); usize::from(super::OUTSIDE_MAP_LIMIT)]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "outside map");
        assert_eq!(played.log.readable(), 0);
        assert!(driver.presses.is_empty());
    }

    #[test]
    fn a_species_target_needs_the_time_and_a_shiny_does_not() {
        let spread = dvs(1, 2, 3, 4);
        let mut unread = battle(spread, "▶FIGHT  PKMN");
        unread.time_of_day = None;
        let mut driver = script_of([unread]);
        let species = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Species(155),
            10_000,
        )
        .unwrap();
        assert_eq!(species.stop, "unreadable");
        assert_eq!(species.log.failures(), 1);
        assert_eq!(species.log.readable(), 0);
        assert!(driver.presses.is_empty());
        assert_eq!(species.log.trials().len(), 1);
        assert_eq!(species.log.trials()[0].time_label(), "time was unknown");
        assert!(species.log.trials()[0].time_of_day.is_none());
        assert_eq!(species.log.trials()[0].map.as_deref(), Some("ROUTE_29"));
        assert_eq!(species.log.trials()[0].verdict, Verdict::Unreadable);

        let shiny = dvs(10, 10, 10, 10);
        let mut unread = battle(shiny, "▶FIGHT  PKMN");
        unread.time_of_day = None;
        unread.repel_steps = None;
        let mut driver = script_of([unread]);
        let held = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            0,
        )
        .unwrap();
        assert_eq!(held.stop, "match");
        assert_eq!(held.reading.unwrap().dvs, Some(shiny));
        assert!(driver.presses.is_empty());
        assert_eq!(held.log.trials()[0].time_label(), "time was unknown");
        assert!(held.log.trials()[0].time_of_day.is_none());
        assert!(held.log.trials()[0].repel_steps.is_none());
        assert!(held.odds.contains("was not read"));
        assert!(!held.odds.contains("Repel is off"));
        assert!(!held.odds.contains("Repel is on"));
    }

    #[test]
    fn a_grass_hunt_stops_before_input_on_another_table() {
        let ordinary = dvs(1, 2, 3, 4);
        let mut fishing = battle(ordinary, "▶FIGHT  PKMN");
        fishing.encounter_kind = Some(EncounterKind::Fish);
        let mut driver = script_of([fishing]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "fishing");
        assert!(driver.presses.is_empty());
        assert!(played.log.trials().is_empty());
        assert_eq!(played.log.readable(), 0);

        let mut tree = battle(ordinary, "▶FIGHT  PKMN");
        tree.encounter_kind = Some(EncounterKind::Tree);
        let mut driver = script_of([tree]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Species(155),
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "headbutt");
        assert!(driver.presses.is_empty());

        let mut contest = overworld();
        contest.bug_contest = Some(true);
        contest.map_view = Some(vec!["....,....".into(); 9]);
        let mut driver = script_of([contest]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "bug contest");
        assert!(driver.presses.is_empty());

        // An unread battle type is not a license to flee.
        let mut unread = battle(ordinary, "▶FIGHT  PKMN");
        unread.encounter_kind = None;
        let mut driver = script_of([unread]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "unreadable");
        assert!(driver.presses.is_empty());
        assert_eq!(played.log.failures(), 1);
        assert_eq!(played.log.readable(), 0);
        assert_eq!(played.log.trials()[0].verdict, Verdict::Unreadable);

        let shiny = dvs(10, 10, 10, 10);
        let mut unread = battle(shiny, "▶FIGHT  PKMN");
        unread.bug_contest = None;
        let mut driver = script_of([unread]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            0,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert!(driver.presses.is_empty());
        assert!(played.log.trials()[0].bug_contest.is_none());

        // A finished fish or headbutt can leave its type in WRAM. The
        // overworld must still be allowed to take the next step.
        let mut stale = overworld();
        stale.encounter_kind = Some(EncounterKind::Fish);
        let mut driver = script_of([stale]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            1,
        )
        .unwrap();
        assert_eq!(played.stop, "frame budget");
        assert!(driver.presses.is_empty());

        let mut intro = got_away();
        intro.encounter_kind = Some(EncounterKind::Fish);
        intro.screen_text = Some(vec!["The hooked Pokemon attacked!".into()]);
        let mut driver = script_of([intro]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "fishing");
        assert!(driver.presses.is_empty());
        assert!(played.log.trials().is_empty());
    }

    #[test]
    fn surfing_and_an_unread_player_stop_a_grass_hunt_before_input() {
        use crate::observation::Travel;

        let mut surfing = overworld();
        surfing.travel = Some(Travel::Surf);
        let mut driver = script_of([surfing]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "surfing");
        assert!(driver.presses.is_empty());
        assert!(played.log.trials().is_empty());

        // A wild battle met on water is the water table, whatever its DVs:
        // never a match for grass. A shiny there is still kept.
        for (met, stop) in [
            (dvs(9, 8, 8, 8), "surfing"),
            (dvs(10, 10, 10, 10), UNPLAYED_SHINY),
        ] {
            let mut water = battle(met, "▶FIGHT  PKMN");
            water.travel = Some(Travel::Surf);
            let mut driver = script_of([water]);
            let played = play(
                &mut driver,
                Method::WildGrass { map: "ROUTE_29" },
                Target::Shiny,
                10_000,
            )
            .unwrap();
            assert_eq!(played.stop, stop);
            assert!(driver.presses.is_empty());
            assert_eq!(played.reading.is_some(), stop == UNPLAYED_SHINY);
            let kept = |trial: &Trial| trial.verdict == Verdict::Keep;
            assert!(!played.log.trials().iter().any(kept));
        }

        // An unread player is not a player on foot: wait, then fail.
        let mut unread = overworld();
        unread.travel = None;
        let mut driver = script_of(std::iter::repeat_n(unread, 20).collect::<Vec<_>>());
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "unreadable");
        assert!(driver.presses.is_empty());
        assert_eq!(played.log.failures(), 1);

        // A bike is still grass.
        let mut biking = overworld();
        biking.travel = Some(Travel::Bike);
        let mut ridden = battle(dvs(10, 10, 10, 10), "▶FIGHT  PKMN");
        ridden.travel = Some(Travel::Bike);
        let played = play(
            &mut script_of([biking, ridden]),
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.log.trials()[0].travel, Some(Travel::Bike));
    }

    #[test]
    fn a_trial_says_how_it_ended() {
        let ordinary = dvs(1, 1, 1, 1);
        let other = dvs(2, 2, 2, 2);
        let shiny = dvs(10, 10, 10, 10);
        let mut script = script_of([
            overworld(),
            // We run from the first.
            battle(ordinary, "▶FIGHT  PKMN"),
            battle(ordinary, "▶PACK   RUN"),
            battle(ordinary, " PACK  ▶RUN"),
            got_away(),
            overworld(),
            // The second leaves before RUN is reached, and the game says so.
            battle(other, "▶FIGHT  PKMN"),
            fled_away(other),
            // Two frames that disagree while the text is still up are not
            // the end of the battle.
            unread_battle(),
            overworld(),
            battle(shiny, "▶FIGHT  PKMN"),
        ]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        let outcomes: Vec<_> = played
            .log
            .trials()
            .iter()
            .map(|trial| trial.outcome)
            .collect();
        assert_eq!(
            outcomes,
            vec![Outcome::FledByUs, Outcome::FledByPokemon, Outcome::Matched]
        );
        assert_eq!(played.log.readable(), 3);
        assert_eq!(played.log.failures(), 0);
        let printed = report(&played, None);
        assert_eq!(printed["trials"][0]["outcome"], "fled_by_us");
        assert_eq!(printed["trials"][1]["outcome"], "fled_by_pokemon");
        assert_eq!(printed["trials"][2]["outcome"], "matched");
        assert_eq!(printed["trials"][2]["travel"], "on_foot");

        // A wild Pokemon that faints is one counted reading, and the hunt
        // stops because it did not cause that.
        let mut down = battle(ordinary, "▶FIGHT  PKMN");
        down.battle.as_mut().unwrap().opponent.hp = 0;
        let mut script = script_of([overworld(), battle(ordinary, "▶FIGHT  PKMN"), down]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "battle ended");
        assert_eq!(played.log.trials().len(), 1);
        assert_eq!(played.log.trials()[0].outcome, Outcome::Fainted);
        assert_eq!(played.log.readable(), 1);

        // An unread sample in the middle of a battle does not end the
        // trial, so the same Pokemon is one reading.
        let mut script = script_of([
            overworld(),
            battle(ordinary, "▶FIGHT  PKMN"),
            unread_battle(),
            battle(ordinary, "▶PACK   RUN"),
            battle(ordinary, " PACK  ▶RUN"),
            got_away(),
            overworld(),
            battle(shiny, "▶FIGHT  PKMN"),
        ]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.log.readable(), 2);
        assert_eq!(played.log.repeats(), 0);
        assert_eq!(played.log.trials()[0].outcome, Outcome::FledByUs);

        // A battle that ends with no RUN of ours and no text that the wild
        // Pokemon left is not labelled. The hunt stops and counts nothing.
        let mut script = script_of([overworld(), battle(ordinary, "▶FIGHT  PKMN"), overworld()]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "battle ended");
        assert!(played.log.trials().is_empty());
        assert_eq!(played.log.readable(), 0);

        // The game's text after our RUN is still part of that RUN.
        let mut leaving = battle(ordinary, "");
        leaving.menu = None;
        leaving.screen_text = Some(vec!["Got away safely!".into()]);
        let mut script = script_of([
            overworld(),
            battle(ordinary, " PACK  ▶RUN"),
            leaving,
            overworld(),
            battle(shiny, "▶FIGHT  PKMN"),
        ]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!(played.log.trials()[0].outcome, Outcome::FledByUs);

        // A RUN that failed is not what ended a battle the wild Pokemon
        // then left.
        let mut script = script_of([
            overworld(),
            battle(ordinary, "▶PACK   RUN"),
            battle(ordinary, " PACK  ▶RUN"),
            battle(ordinary, "▶FIGHT  PKMN"),
            fled_away(ordinary),
            overworld(),
            battle(shiny, "▶FIGHT  PKMN"),
        ]);
        let played = play(
            &mut script,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.log.trials()[0].outcome, Outcome::FledByPokemon);
        assert_eq!(played.log.readable(), 2);

        // An unreadable reading says so in both fields.
        let mut blank = battle(ordinary, "▶FIGHT  PKMN");
        blank.encounter_kind = None;
        let played = play(
            &mut script_of([blank]),
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.log.trials()[0].outcome, Outcome::Unreadable);
        assert_eq!(played.log.failures(), 1);
    }

    #[test]
    fn a_swarm_and_the_radio_are_named_and_an_unread_swarm_fails_a_species_target() {
        use crate::observation::RateMusic;

        let wild = dvs(1, 2, 3, 4);
        let mut swarm = battle(wild, "▶FIGHT  PKMN");
        swarm.grass_swarm = Some(true);
        swarm.rate_music = Some(RateMusic::Doubled);
        let played = play(
            &mut script_of([swarm]),
            Method::WildGrass { map: "ROUTE_29" },
            Target::Species(155),
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        let printed = report(&played, None);
        assert_eq!(printed["trials"][0]["grass_swarm"], true);
        assert_eq!(printed["trials"][0]["rate_music"], "doubled");

        // Whether a swarm replaced the table was not read, so the species
        // table is not known. Nothing is pressed.
        let mut unread = battle(wild, "▶FIGHT  PKMN");
        unread.grass_swarm = None;
        let mut driver = script_of([unread.clone()]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Species(155),
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "unreadable");
        assert!(driver.presses.is_empty());
        assert_eq!(played.log.failures(), 1);

        // The DV rule does not need the table, and an unread radio only
        // leaves the rate unnamed.
        let mut shiny = battle(dvs(10, 10, 10, 10), "▶FIGHT  PKMN");
        shiny.grass_swarm = None;
        shiny.rate_music = None;
        let played = play(
            &mut script_of([shiny]),
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            10_000,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        let printed = report(&played, None);
        assert!(printed["trials"][0]["grass_swarm"].is_null());
        assert!(printed["trials"][0]["rate_music"].is_null());
    }

    #[test]
    fn a_match_names_a_species_that_flees_on_its_own() {
        assert_eq!(flee_risk(0xf3), Some(FleeRisk::Always));
        assert_eq!(flee_risk(0xf4), Some(FleeRisk::Always));
        assert_eq!(flee_risk(0x68), Some(FleeRisk::Often));
        assert_eq!(flee_risk(0x51), Some(FleeRisk::Sometimes));
        assert_eq!(flee_risk(155), None);

        let shiny = dvs(10, 10, 10, 10);
        let mut raikou = battle(shiny, "▶FIGHT  PKMN");
        raikou.battle.as_mut().unwrap().opponent.species_index = 0xf3;
        raikou.battle.as_mut().unwrap().opponent.species = Some("Raikou".into());
        let mut driver = script_of([raikou]);
        let played = play(
            &mut driver,
            Method::WildGrass { map: "ROUTE_29" },
            Target::Shiny,
            0,
        )
        .unwrap();
        assert_eq!(played.stop, "match");
        assert!(driver.presses.is_empty());
        assert_eq!(played.log.trials()[0].flee_risk, Some(FleeRisk::Always));
        assert_eq!(
            played.log.trials()[0].encounter_kind,
            Some(EncounterKind::Normal)
        );
        let named = report(&played, Some(1));
        assert_eq!(named["save_revision"], 1);
        assert_eq!(named["sealed"], false);
        assert!(named.get("after_revision").is_none());
        let named_note = named["note"].as_str().unwrap();
        assert!(named_note.contains("not a sealed keep"));
        assert!(!named_note.to_lowercase().contains("legal"));
        let report = report(&played, None);
        assert_eq!(report["stop"], "match");
        assert_eq!(report["sealed"], false);
        assert!(report.get("save_revision").is_none());
        assert!(report.get("after_revision").is_none());
        assert_eq!(report["trials"][0]["flee_risk"], "always");
        assert_eq!(report["trials"][0]["verdict"], "keep");
        let note = report["note"].as_str().unwrap();
        assert!(note.contains("not a sealed keep"));
        assert!(!note.to_lowercase().contains("legal"));
    }

    fn bagged(mut observation: Observation, balls: u8, party: &[Dvs]) -> Observation {
        use crate::observation::{Bag, ItemCount};

        observation.bag = Some(Bag {
            balls: (balls > 0)
                .then_some(ItemCount {
                    item: 5,
                    count: balls,
                })
                .into_iter()
                .collect(),
            key_items: Vec::new(),
        });
        observation.party = Some(party.iter().map(|&spread| mon(spread, 0)).collect());
        observation
    }

    fn pack(cursor: &str, balls: u8, party: &[Dvs], wild: Dvs) -> Observation {
        let mut observation = bagged(battle(wild, cursor), balls, party);
        observation.screen_text = Some(vec![cursor.into()]);
        observation
    }

    /// The USE and QUIT box over the pack, with `chosen` as the hollow row.
    fn use_box(chosen: &str, balls: u8, party: &[Dvs], wild: Dvs) -> Observation {
        let mut observation = bagged(battle(wild, "▶USE"), balls, party);
        observation.screen_text = Some(vec![chosen.into(), "▶USE".into(), "QUIT".into()]);
        observation
    }

    fn battle_text(text: &str, balls: u8, party: &[Dvs], wild: Dvs) -> Observation {
        let mut observation = bagged(battle(wild, ""), balls, party);
        observation.menu = None;
        observation.screen_text = Some(vec![text.into()]);
        observation
    }

    #[test]
    fn the_catch_menu_only_ever_heads_for_the_pack() {
        let none: [String; 0] = [];
        let go = |cursor: &str| catch_move(Some(cursor), &none);
        assert_eq!(go("▶FIGHT PKMN"), CatchMove::Toward(DOWN));
        assert_eq!(go("FIGHT▶PKMN"), CatchMove::Toward(LEFT));
        assert_eq!(go("PACK ▶RUN"), CatchMove::Toward(LEFT));
        assert_eq!(go("▶PACK  RUN"), CatchMove::Confirm);
        // In the pack, a ball is used and anything else means another pocket.
        // CANCEL does not have to be in view for that.
        assert_eq!(go("▶POTION"), CatchMove::NextPocket);
        assert_eq!(go("▶CANCEL"), CatchMove::NextPocket);
        assert_eq!(go("▶POK  BALL"), CatchMove::Confirm);
        assert_eq!(go("▶GREAT BALL ×3"), CatchMove::Confirm);
        assert_eq!(go("▶FRIEND BALL"), CatchMove::Confirm);
        // Items that only end in BALL are not thrown.
        for other in ["▶SMOKE BALL", "▶LIGHT BALL", "▶GS BALL", "▶POKEDOLL BALL"] {
            assert_eq!(go(other), CatchMove::NextPocket, "{other}");
        }
        // The nickname question and a backed-out box get B.
        assert_eq!(go("▶YES"), CatchMove::Advance);
        assert_eq!(go("▶NO"), CatchMove::Advance);
        assert_eq!(go("▶QUIT"), CatchMove::Advance);
        assert_eq!(go("Gotcha!"), CatchMove::Advance);
        assert_eq!(catch_move(None, &none), CatchMove::Advance);
        // USE is confirmed only with a ball on the hollow row.
        let ball = ["▷POK  BALL".to_string(), "▶USE".to_string()];
        assert_eq!(catch_move(Some("▶USE"), &ball), CatchMove::Confirm);
        let potion = ["▷POTION".to_string(), "▶USE".to_string()];
        assert_eq!(catch_move(Some("▶USE"), &potion), CatchMove::Advance);
        assert_eq!(catch_move(Some("▶USE"), &none), CatchMove::Advance);
    }

    #[test]
    fn a_catch_throws_again_after_a_break_out_and_counts_the_party() {
        let starter = dvs(9, 3, 4, 11);
        let wild = dvs(10, 11, 11, 9);
        let before = [starter];
        let after = [starter, wild];
        let kept = Reading {
            species_index: Some(155),
            dvs: Some(wild),
            held_item: Some(0),
        };
        let mut caught = bagged(overworld(), 3, &after);
        caught.scene = crate::observation::Scene::Overworld;
        let mut script = script_of([
            bagged(battle(wild, "▶FIGHT PKMN"), 5, &before),
            bagged(battle(wild, "▶PACK  RUN"), 5, &before),
            pack("▶POTION", 5, &before, wild),
            pack("▶POK  BALL", 5, &before, wild),
            use_box("▷POK  BALL", 5, &before, wild),
            battle_text("Aww! It appeared to be caught!▼", 4, &before, wild),
            bagged(battle(wild, "▶FIGHT PKMN"), 4, &before),
            bagged(battle(wild, "▶PACK  RUN"), 4, &before),
            pack("▶POK  BALL", 4, &before, wild),
            use_box("▷POK  BALL", 4, &before, wild),
            battle_text("Gotcha! SENTRET was caught!", 3, &before, wild),
            caught,
        ]);
        let (_, result) = catch(&mut script, kept, 10_000).unwrap();
        assert_eq!(
            result,
            Catch {
                end: CatchEnd::Caught,
                thrown: 2
            }
        );
        // DOWN to PACK, A, RIGHT to the Balls pocket, A, A on USE, B on the
        // break-out text, then the second ball. No FIGHT and no RUN.
        assert_eq!(
            script.presses,
            vec![DOWN, A, RIGHT, A, A, B, DOWN, A, A, A, B]
        );
    }

    #[test]
    fn a_catch_stops_before_a_button_without_balls_or_with_a_full_party() {
        let wild = dvs(10, 11, 11, 9);
        let kept = Reading {
            species_index: Some(155),
            dvs: Some(wild),
            held_item: Some(0),
        };
        let one = [dvs(9, 3, 4, 11)];
        let mut empty = script_of([
            bagged(battle(wild, "▶FIGHT PKMN"), 0, &one),
            bagged(battle(wild, "▶FIGHT PKMN"), 0, &one),
        ]);
        let (_, result) = catch(&mut empty, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::NoBalls);
        assert!(empty.presses.is_empty());

        let six = [dvs(1, 1, 1, 1); 6];
        let mut full = script_of([
            bagged(battle(wild, "▶FIGHT PKMN"), 5, &six),
            bagged(battle(wild, "▶FIGHT PKMN"), 5, &six),
        ]);
        let (_, result) = catch(&mut full, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::PartyFull);
        assert!(full.presses.is_empty());

        // An unread bag is not an empty bag, and it is not a reason to throw.
        let mut unread = script_of([battle(wild, "▶FIGHT PKMN"), battle(wild, "▶FIGHT PKMN")]);
        let (_, result) = catch(&mut unread, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::Unreadable);
        assert!(unread.presses.is_empty());
    }

    #[test]
    fn a_ball_is_not_confirmed_when_the_bag_stops_reading_in_the_pack() {
        let wild = dvs(10, 11, 11, 9);
        let kept = Reading {
            species_index: Some(155),
            dvs: Some(wild),
            held_item: Some(0),
        };
        let one = [dvs(9, 3, 4, 11)];
        let mut unread_row = pack("▶POK  BALL", 5, &one, wild);
        unread_row.bag = None;
        let mut script = script_of([bagged(battle(wild, "▶PACK  RUN"), 5, &one), unread_row]);
        let (_, result) = catch(&mut script, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::Unreadable);
        // A on PACK only. The ball row was never confirmed.
        assert_eq!(script.presses, vec![A]);

        // A pocket whose rows never show a ball is given up on, not looped.
        let mut lost =
            script_of(std::iter::repeat_n(pack("▶TM01", 5, &one, wild), 40).collect::<Vec<_>>());
        let (_, result) = catch(&mut lost, kept, 100_000).unwrap();
        assert_eq!(result.end, CatchEnd::Unreadable);
        assert!(lost.presses.iter().all(|key| *key == RIGHT));
    }

    #[test]
    fn a_pokemon_that_leaves_is_gone_and_one_already_owned_proves_nothing() {
        let starter = dvs(9, 3, 4, 11);
        let wild = dvs(10, 11, 11, 9);
        let kept = Reading {
            species_index: Some(155),
            dvs: Some(wild),
            held_item: Some(0),
        };
        let mut fled = script_of([
            bagged(battle(wild, "▶FIGHT PKMN"), 5, &[starter]),
            bagged(battle(wild, "▶FIGHT PKMN"), 5, &[starter]),
            bagged(overworld(), 5, &[starter]),
        ]);
        let (_, result) = catch(&mut fled, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::Gone);
        assert_eq!(result.thrown, 0);

        // The party already holds this species and spread, so a later party
        // could not show that the wild one was caught.
        let mut owned = script_of([bagged(battle(wild, "▶FIGHT PKMN"), 5, &[wild])]);
        let (_, result) = catch(&mut owned, kept, 10_000).unwrap();
        assert_eq!(result.end, CatchEnd::Unreadable);
        assert!(owned.presses.is_empty());
    }

    /// The player faces water with this item on SELECT.
    /// The whole map as the adapter marks it, with `mark` on the tile to
    /// the right of the player at (4, 4), who faces it.
    fn facing_right(mut observation: Observation, mark: u8) -> Observation {
        use crate::observation::{AREA_BORDER, Facing};

        let border = AREA_BORDER as usize;
        let mut rows = vec![".".repeat(10 + 2 * border); 9 + 2 * border];
        rows[4 + border].replace_range(5 + border..=5 + border, &char::from(mark).to_string());
        observation.area = Some(rows);
        observation.facing = Some(Facing::Right);
        observation
    }

    fn by_water(item: Option<u8>) -> Observation {
        let mut observation = facing_right(overworld(), AREA_WATER);
        observation.registered_item = item;
        observation.fish_swarm = Some(FishSwarm::None);
        observation
    }

    fn says(lines: &[&str]) -> Observation {
        use crate::observation::Scene;

        let mut observation = by_water(Some(0x3a));
        observation.scene = Scene::TextOrMenu;
        observation.map_view = None;
        // Rows as the adapter reads them: the border column is a space,
        // and a blank row sits between two lines of one page.
        let mut rows = vec![String::new(); 13];
        for line in lines {
            rows.push(format!(" {line}"));
            rows.push(String::new());
        }
        observation.screen_text = Some(rows);
        observation
    }

    /// The fishing script has already written its battle type.
    fn bite() -> Observation {
        let mut observation = says(&["Oh!", "A bite!▼"]);
        observation.encounter_kind = Some(EncounterKind::Fish);
        observation
    }

    fn hooked(spread: Dvs, cursor: &str, kind: EncounterKind) -> Observation {
        let mut observation = battle(spread, cursor);
        observation.registered_item = Some(0x3a);
        observation.fish_swarm = Some(FishSwarm::None);
        observation.encounter_kind = Some(kind);
        observation
    }

    const FISHING: Method = Method::Fishing { map: "ROUTE_29" };
    const HEADBUTTING: Method = Method::Headbutt { map: "ROUTE_29" };

    #[test]
    fn each_method_is_admitted_only_where_its_table_exists() {
        assert!(admit(Game::Crystal, FISHING).is_ok());
        assert!(admit(Game::Crystal, HEADBUTTING).is_ok());
        assert!(admit(Game::Crystal, Method::OddEgg).is_ok());
        // A map the game gives no fish group is refused, as is a name that
        // is not a map. New Bark Town's trees hold nothing.
        let dry = crate::game::methods::maps_without_fish();
        assert!(!dry.is_empty());
        for map in dry {
            assert!(
                admit(Game::Crystal, Method::Fishing { map }).is_err(),
                "{map}"
            );
        }
        let empty = admit(
            Game::Crystal,
            Method::Headbutt {
                map: "NEW_BARK_TOWN",
            },
        );
        assert!(empty.unwrap_err().to_string().contains("no headbutt trees"));
        let nowhere = admit(Game::Crystal, Method::Fishing { map: "NOWHERE" });
        assert!(
            nowhere
                .unwrap_err()
                .to_string()
                .contains("no fishing table")
        );
        for method in [FISHING, HEADBUTTING, Method::OddEgg] {
            assert!(admit(Game::Yellow, method).is_err());
        }
        // The Odd Egg has no perfect spread and holds no item.
        assert!(admit_target(Method::OddEgg, Target::PerfectDvs).is_err());
        assert!(admit_target(Method::OddEgg, Target::HeldItem(1)).is_err());
        assert!(admit_target(Method::OddEgg, Target::Shiny).is_ok());
        assert!(admit_target(FISHING, Target::PerfectDvs).is_ok());
        assert_eq!(
            [FISHING.name(), HEADBUTTING.name(), Method::OddEgg.name()],
            ["fishing", "headbutt", "odd_egg"]
        );
    }

    #[test]
    fn each_method_names_its_own_odds() {
        let grass = odds(Method::WildGrass { map: "ROUTE_29" }, Some(0));
        let fishing = odds(FISHING, Some(5));
        let headbutt = odds(HEADBUTTING, None);
        let egg = odds(Method::OddEgg, None);
        assert!(fishing.contains("One in 8192 for each bite"));
        // Repel does not apply to fishing, so the grass warning is absent
        // whatever the counter says.
        assert!(fishing.contains("does not check Repel"));
        assert!(!fishing.contains("Repel is on"));
        assert_eq!(fishing, odds(FISHING, None));
        assert!(headbutt.contains("for each tree battle"));
        assert!(headbutt.contains("does not check Repel"));
        assert!(egg.starts_with("14 in 100."));
        assert!(egg.contains("not one in 8192"));
        assert!(egg.contains("no perfect Odd Egg"));
        // No method borrows breeding odds or another method's line.
        for line in [grass, fishing, headbutt, egg] {
            assert!(!line.contains("64"), "{line}");
        }
        assert!(!grass.contains("bite") && !grass.contains("tree"));
        // The shiny egg's spread is a shiny under the one DV rule.
        let shiny_egg = reading(Some(dvs(2, 10, 10, 10)));
        assert_eq!(judge(Target::Shiny, shiny_egg), Verdict::Keep);
        assert_eq!(
            judge(Target::Shiny, reading(Some(dvs(0, 0, 0, 0)))),
            Verdict::Flee
        );
    }

    #[test]
    fn the_odd_egg_is_not_played_by_the_walk() {
        let mut script = script_of([overworld()]);
        let error = play(&mut script, Method::OddEgg, Target::Shiny, 100).unwrap_err();
        assert!(error.to_string().contains("not a walk"));
        assert!(script.presses.is_empty());
        let odd_odds = odds(Method::OddEgg, None);
        assert!(odd_odds.starts_with("14 in 100."));
        assert!(odd_odds.contains("not one in 8192"));
        assert!(admit_target(Method::OddEgg, Target::PerfectDvs).is_err());
        assert!(admit_target(Method::OddEgg, Target::PerfectShiny).is_err());
        assert!(admit_target(Method::OddEgg, Target::HeldItem(1)).is_err());
        assert!(admit_target(Method::OddEgg, Target::Shiny).is_ok());
    }

    #[test]
    fn fishing_casts_the_registered_rod_and_logs_the_rod_and_its_table() {
        let plain = dvs(1, 2, 3, 4);
        let shiny = dvs(2, 10, 10, 10);
        let mut script = script_of([
            by_water(Some(0x3a)),
            // The first cast: no bite.
            says(&["Not even a nibble!▼"]),
            by_water(Some(0x3a)),
            // The second: a bite, a plain Pokemon, and RUN.
            bite(),
            hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish),
            hooked(plain, "▶PACK   RUN", EncounterKind::Fish),
            hooked(plain, " PACK  ▶RUN", EncounterKind::Fish),
            got_away(),
            by_water(Some(0x3a)),
            // The third: a shiny, handed back with no button.
            bite(),
            hooked(shiny, "▶FIGHT  PKMN", EncounterKind::Fish),
        ]);
        let played = play(&mut script, FISHING, Target::Shiny, 100_000).unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!((played.tries, played.misses), (3, 1));
        assert_eq!(played.log.readable(), 2);
        assert_eq!(played.log.failures(), 0);
        assert_eq!(played.reading.unwrap().dvs, Some(shiny));
        use crate::routine::{A, B, DOWN, RIGHT, SELECT};
        assert_eq!(
            script.presses,
            vec![SELECT, B, SELECT, B, DOWN, RIGHT, A, B, SELECT, B]
        );
        let report = report(&played, Some(3));
        assert_eq!(report["method"], "fishing");
        assert_eq!(report["tries"], 3);
        assert_eq!(report["misses"], 1);
        assert!(report["odds"].as_str().unwrap().contains("for each bite"));
        let trial = &report["trials"][1];
        assert_eq!(trial["rod"], "old");
        assert_eq!(trial["encounter_kind"], "fish");
        assert_eq!(trial["can_roll"]["rod"], "Old Rod");
        assert_eq!(
            trial["can_roll"]["bite"],
            "Magikarp Lv 10 (85%), Krabby Lv 10 (15%)"
        );
    }

    #[test]
    fn fishing_does_not_cast_without_a_rod_that_was_read() {
        for (item, stop) in [
            (None, "rod not read"),
            (Some(0), "no rod on select"),
            // The Bicycle is on SELECT.
            (Some(0x07), "no rod on select"),
        ] {
            let mut script = script_of([by_water(item)]);
            let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
            assert_eq!(played.stop, stop);
            assert!(script.presses.is_empty(), "{item:?}");
            assert_eq!(played.tries, 0);
        }
    }

    #[test]
    fn fishing_stops_on_text_that_is_not_its_own_and_when_nothing_happens() {
        // Some other text follows the press. It stays on screen.
        let mut script = script_of([
            by_water(Some(0x3b)),
            says(&["OAK: This isn't the", "time to use that!▼"]),
        ]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "unexpected text");
        assert_eq!(script.presses, vec![crate::routine::SELECT]);
        assert_eq!(played.log.readable() + played.log.failures(), 0);
        // A question that is not the headbutt question is not answered.
        let mut asked = says(&["Want to use", "WHIRLPOOL?"]);
        asked.menu = Some(Menu {
            cursor_line: "▶YES".into(),
            current_item: 1,
            max_item: 0,
        });
        let mut script = script_of([by_water(Some(0x3b)), asked]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "prompt");
        assert_eq!(script.presses, vec![crate::routine::SELECT]);
        // Three presses with neither text nor a battle: not facing water.
        // A press the game did not answer is not a cast.
        let mut script = script_of(vec![by_water(Some(0x3a)); 6]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "nothing happened");
        assert_eq!(script.presses.len(), 3);
        assert_eq!(played.tries, 0);
        // The battle's leaving words are this hunt's own only after its
        // own battle. Met cold, they stay on screen.
        for line in ["Got away safely!▼", "The cards have been shuffled.▼"] {
            let mut script = script_of([by_water(Some(0x3a)), says(&[line])]);
            let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
            assert_eq!(played.stop, "unexpected text", "{line}");
            assert_eq!(script.presses, vec![crate::routine::SELECT]);
        }
        // A bite without the fishing battle type is not dismissed.
        let mut script = script_of([by_water(Some(0x3a)), says(&["Oh!", "A bite!▼"])]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "not a fishing bite");
        let mut unread = bite();
        unread.encounter_kind = None;
        let mut script = script_of([by_water(Some(0x3a)), unread]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "unreadable");
        assert_eq!(script.presses, vec![crate::routine::SELECT]);
        // Land or a person in front is not water, and an unread map
        // authorizes nothing.
        for mark in [b'.', b'o', AREA_HEADBUTT_TREE] {
            let mut ashore = facing_right(overworld(), mark);
            ashore.registered_item = Some(0x3a);
            let mut script = script_of([ashore]);
            let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
            assert_eq!(played.stop, "not facing water");
            assert!(script.presses.is_empty());
        }
        let mut unread = by_water(Some(0x3a));
        unread.area = None;
        let mut script = script_of([unread]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "facing not read");
        assert!(script.presses.is_empty());
        // The game refuses a rod while surfing, so nothing is pressed.
        let mut surfing = by_water(Some(0x3a));
        surfing.travel = Some(Travel::Surf);
        let mut script = script_of([surfing]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "surfing");
        assert!(script.presses.is_empty());
    }

    #[test]
    fn a_fishing_hunt_stops_on_a_battle_from_another_table() {
        // A grass battle while fishing is not a fishing trial.
        let plain = dvs(1, 2, 3, 4);
        let mut script = script_of([
            by_water(Some(0x3a)),
            hooked(plain, "▶FIGHT  PKMN", EncounterKind::Normal),
        ]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "grass or water");
        assert_eq!(played.log.readable(), 0);
        assert_eq!(script.presses, vec![crate::routine::SELECT]);
        // An unread battle type with a plain Pokemon is unreadable, never
        // a non-shiny.
        let mut unread = hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish);
        unread.encounter_kind = None;
        let mut script = script_of([by_water(Some(0x3a)), unread]);
        let played = play(&mut script, FISHING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "unreadable");
        assert_eq!((played.log.readable(), played.log.failures()), (0, 1));
        // A species target needs the rod, the time, and the swarm.
        let mut no_swarm = hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish);
        no_swarm.fish_swarm = None;
        let mut script = script_of([by_water(Some(0x3a)), no_swarm]);
        let played = play(&mut script, FISHING, Target::Species(129), 10_000).unwrap();
        assert_eq!(played.stop, "unreadable");
        let mut no_time = hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish);
        no_time.time_of_day = None;
        let mut no_rod = hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish);
        no_rod.registered_item = None;
        for unread in [no_time, no_rod] {
            let mut script = script_of([by_water(Some(0x3a)), unread]);
            let played = play(&mut script, FISHING, Target::Species(129), 10_000).unwrap();
            assert_eq!(played.stop, "unreadable");
        }
        // The grass hunt still refuses a fishing battle.
        let mut script = script_of([
            overworld(),
            hooked(plain, "▶FIGHT  PKMN", EncounterKind::Fish),
        ]);
        let grass = Method::WildGrass { map: "ROUTE_29" };
        assert_eq!(
            play(&mut script, grass, Target::Shiny, 10_000)
                .unwrap()
                .stop,
            "fishing"
        );
    }

    fn knows_headbutt(mut observation: Observation) -> Observation {
        let mut member = mon(dvs(8, 8, 8, 8), 0);
        member.moves.ids = [0x21, HEADBUTT, 0, 0];
        observation.party = Some(vec![member]);
        observation
    }

    #[test]
    fn headbutt_answers_only_its_own_question_and_logs_the_tree_set() {
        let shiny = dvs(2, 10, 10, 10);
        let tree = || knows_headbutt(facing_right(overworld(), AREA_HEADBUTT_TREE));
        let mut question = says(&["Want to HEADBUTT", "it?"]);
        question.menu = Some(Menu {
            cursor_line: "▶YES".into(),
            current_item: 1,
            max_item: 0,
        });
        let mut script = script_of([
            tree(),
            says(&["A POKéMON could be", "in this tree.▼"]),
            question.clone(),
            says(&["CYNDAQUIL did a", "HEADBUTT!▼"]),
            // "Nope. Nothing..." waits for a button with no arrow.
            says(&["Nope. Nothing…"]),
            says(&["Nope. Nothing…"]),
            tree(),
            says(&["A POKéMON could be", "in this tree.▼"]),
            question,
            says(&["CYNDAQUIL did a", "HEADBUTT!▼"]),
            hooked(shiny, "▶FIGHT  PKMN", EncounterKind::Tree),
        ]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 100_000).unwrap();
        assert_eq!(played.stop, "match");
        assert_eq!((played.tries, played.misses), (2, 1));
        use crate::routine::{A, B};
        assert_eq!(script.presses, vec![A, B, A, B, B, B, A, B, A, B]);
        let report = report(&played, None);
        assert_eq!(report["method"], "headbutt");
        let rolled = &report["trials"][0]["can_roll"];
        assert_eq!(rolled["tree_set"], "route");
        assert!(rolled["common"].as_str().unwrap().contains("Lv 10"));
        assert!(rolled["note"].as_str().unwrap().contains("not read"));
        assert!(report["trials"][0]["rod"].is_null());
        // Another question at the tree is not answered.
        let mut other = says(&["Want to use", "CUT?"]);
        other.menu = Some(Menu {
            cursor_line: "▶YES".into(),
            current_item: 1,
            max_item: 0,
        });
        let mut script = script_of([tree(), other]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "prompt");
        assert_eq!(script.presses, vec![A]);
        assert_eq!(played.tries, 0);
    }

    #[test]
    fn headbutt_is_not_pressed_without_the_move_in_a_party_that_was_read() {
        let mut script = script_of([overworld()]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "party not read");
        assert!(script.presses.is_empty());
        let mut without = overworld();
        without.party = Some(vec![mon(dvs(8, 8, 8, 8), 0)]);
        let mut script = script_of([without]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "no headbutt");
        assert!(script.presses.is_empty());
        // An Egg's moves do not count: the game's own check skips it.
        let mut egg = mon(dvs(8, 8, 8, 8), 0);
        egg.moves.ids = [HEADBUTT, 0, 0, 0];
        egg.egg = true;
        let mut carrying = facing_right(overworld(), AREA_HEADBUTT_TREE);
        carrying.party = Some(vec![mon(dvs(8, 8, 8, 8), 0), egg]);
        let mut script = script_of([carrying]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "no headbutt");
        assert!(script.presses.is_empty());
        // Another map, read before any press.
        // Land, a person, or water in front is not a tree, and an unread
        // facing authorizes nothing.
        for (mark, stop) in [
            (b'.', "not facing a tree"),
            (b'o', "not facing a tree"),
            (AREA_WATER, "not facing a tree"),
        ] {
            let mut script = script_of([knows_headbutt(facing_right(overworld(), mark))]);
            let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
            assert_eq!(played.stop, stop);
            assert!(script.presses.is_empty());
        }
        let mut unread = knows_headbutt(facing_right(overworld(), AREA_HEADBUTT_TREE));
        unread.facing = None;
        let mut script = script_of([unread]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "facing not read");
        assert!(script.presses.is_empty());
        let mut script = script_of([knows_headbutt(other_map())]);
        let played = play(&mut script, HEADBUTTING, Target::Shiny, 10_000).unwrap();
        assert_eq!(played.stop, "wrong map");
        assert!(script.presses.is_empty());
    }

    /// Play each script from the same start into one ledger, and return where
    /// each run stopped and what it added.
    fn logged_runs(
        name: &str,
        runs: Vec<(Vec<Observation>, Target)>,
    ) -> Vec<(&'static str, crate::ledger::Summary)> {
        let scratch = crate::testkit::Scratch::new(name);
        let key = crate::ledger::Key {
            schema_version: crate::ledger::SCHEMA_VERSION,
            schedule_version: crate::ledger::SCHEDULE_VERSION,
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 1,
            bridge_sha256: "bridge".into(),
            start_sha256: "start".into(),
            state_sha256: None,
            method: "grass".into(),
        };
        let grass = Method::WildGrass { map: "ROUTE_29" };
        runs.into_iter()
            .map(|(frames, target)| {
                let mut ledger = crate::ledger::Ledger::open(&scratch.0, &key).unwrap();
                let mut script = script_of(frames);
                let mut note = |at, trial: &Trial| {
                    ledger.trial(at, trial.into());
                };
                let played =
                    play_logged(&mut script, grass, target, 10_000, false, &mut note).unwrap();
                (played.stop, ledger.finish(played.stop, None))
            })
            .collect()
    }

    #[test]
    fn a_shiny_the_hunt_does_not_play_is_logged_as_its_own_encounter() {
        let mut shiny = battle(dvs(10, 10, 10, 10), "\u{25b6}FIGHT  PKMN");
        shiny.encounter_kind = Some(EncounterKind::Roaming);
        let first = dvs(1, 1, 1, 1);
        let frames = vec![
            overworld(),
            battle(first, "\u{25b6}FIGHT  PKMN"),
            battle(first, "\u{25b6}PACK   RUN"),
            battle(first, " PACK  \u{25b6}RUN"),
            got_away(),
            outside_map(),
            overworld(),
            shiny,
        ];
        let runs = logged_runs("logged-shiny", vec![(frames, Target::PerfectShiny)]);
        let (_, done) = &runs[0];
        assert_eq!((done.new, done.repeated, done.conflicts), (2, 0, 0));
        assert_eq!(done.cumulative.shinies, 1);
    }

    #[test]
    fn another_target_from_the_same_start_reads_the_same_encounters() {
        // A species target needs the encounter table; a shiny one does not.
        let mut met = battle(dvs(1, 1, 1, 1), "\u{25b6}FIGHT  PKMN");
        met.grass_swarm = None;
        let short = vec![overworld(), met.clone()];
        let mut long = short.clone();
        long.extend([
            battle(dvs(1, 1, 1, 1), "\u{25b6}PACK   RUN"),
            battle(dvs(1, 1, 1, 1), " PACK  \u{25b6}RUN"),
            got_away(),
            other_map(),
        ]);
        let runs = logged_runs(
            "logged-targets",
            vec![(short, Target::Species(1)), (long, Target::PerfectShiny)],
        );
        assert_eq!(runs[0].0, "unreadable");
        let (_, done) = &runs[1];
        assert_eq!((done.new, done.repeated, done.conflicts), (0, 1, 0));
        assert_eq!(done.cumulative.completed, 1);
    }
}
