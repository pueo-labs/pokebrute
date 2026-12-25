//! Typed skills, precondition checks, fresh-observation verification, legal
//! option enumeration, and a deterministic scripted chooser.
//!
//! Every ability wraps an existing gameplay routine with typed inputs, a
//! precondition check that runs before any button is pressed, a fresh
//! post-execution observation check that forbids self-declared completion, and
//! a typed outcome (keeping worker crashes separate from skill failures).
//!
//! `inspect_skills` and `available_skills` build their menu using the exact
//! same `evaluate_preconditions` function that skill execution runs first.
//! Unknown observation fields never authorize an action and never render as
//! zero on the chooser state page.

use crate::{
    Result,
    catch::{self, End as CatchEnd},
    egg,
    errand::{self, SCENE_BUDGET, clear, leg},
    game::{self, Game, gen2_shiny, methods},
    hunt::{self, CatchEnd as CrystalCatchEnd, Method, Reading},
    observation::{AREA_HEADBUTT_TREE, AREA_WATER, BattleKind, Observation, Pokemon, Scene},
    protocol::Segment,
    reach,
    road::{Careful, Losses, Memory, Next, Run, Settings, Stage, Trip, Went},
    rod,
    routine::{A, B, DOWN, Driver, LEFT, RIGHT, UP},
    search::{self, CrystalStarter, Progress, SearchDriver},
    tree,
    walk::{self, Goal},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
};

/// pret `ZEPHYR_BADGE` (bit 0) and `HIVE_BADGE` (bit 1) in `wJohtoBadges`.
const ZEPHYR_BADGE: u8 = 0x01;
const HIVE_BADGE: u8 = 0x02;
/// pret `HM` moves that cannot be forgotten when answering a move prompt.
const HM_MOVES: [u8; 7] = [0x0f, 0x13, 0x39, 0x46, 0x94, 0xfa, 0x7f];
/// Maximum options returned in the chooser menu.
const MAX_OFFERED: usize = 8;
/// Default frame budget for a single gym challenge.
const GYM_BUDGET: u64 = 240_000;
/// Default frame budget for a single heal or travel step.
const STEP_BUDGET: u64 = 120_000;
/// Default frame budget for answering one move prompt.
const MOVE_PROMPT_BUDGET: u64 = 20_000;
/// Maximum number of recent results kept on the state page.
const MAX_LAST_RESULTS: usize = 8;

/// Crystal Episode 1 milestones and existing road stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Milestone {
    Starter,
    Route29Grass,
    MysteryEgg,
    PokeBalls,
    ZephyrBadge,
    TogepiEgg,
    OldRod,
    OldRodReady,
    ClearedSlowpokeWell,
    HiveBadge,
    HerdedFarfetchd,
    HmCut,
    KnowsCut,
    TmHeadbutt,
    HeadbuttReady,
    DayCare,
}

impl Milestone {
    /// The existing `reach` stop name when this milestone maps to one.
    pub fn stop_name(self) -> Option<&'static str> {
        match self {
            Self::Route29Grass => Some("grass"),
            Self::PokeBalls => Some("poke-balls"),
            Self::OldRodReady => Some("old-rod"),
            Self::HeadbuttReady => Some("headbutt"),
            Self::DayCare => Some("day-care"),
            _ => None,
        }
    }

    /// The road `Stage` beyond which a run has already passed this milestone.
    pub fn stage_limit(self) -> Stage {
        match self {
            Self::Starter | Self::Route29Grass => Stage::Start,
            Self::MysteryEgg => Stage::Errand,
            Self::PokeBalls => Stage::BackToRoute29,
            Self::ZephyrBadge | Self::TogepiEgg | Self::OldRod => Stage::Rod,
            Self::OldRodReady => Stage::Water,
            Self::ClearedSlowpokeWell
            | Self::HiveBadge
            | Self::HerdedFarfetchd
            | Self::HmCut
            | Self::KnowsCut
            | Self::TmHeadbutt
            | Self::HeadbuttReady => Stage::Headbutt,
            Self::DayCare => Stage::DayCare,
        }
    }

    /// Whether the observation proves this milestone is already reached.
    /// Returns `None` when the required observation field is absent.
    pub fn reached(self, observation: &Observation) -> Option<bool> {
        match self {
            Self::Starter => observation.party.as_ref().map(|party| !party.is_empty()),
            Self::Route29Grass => {
                if observation.location.is_none() || observation.map_view.is_none() {
                    return None;
                }
                Some(reach::arrived("grass", observation).is_ok())
            }
            Self::MysteryEgg => observation.story.map(|story| story.gave_mystery_egg),
            Self::PokeBalls => {
                let balls = errand::poke_balls(observation)?;
                let gave = observation.story.map(|story| story.gave_mystery_egg);
                match gave {
                    Some(true) => Some(balls > 0),
                    Some(false) => Some(false),
                    None => (balls > 0).then_some(true),
                }
            }
            Self::ZephyrBadge => observation
                .player
                .as_ref()
                .map(|player| player.badges & ZEPHYR_BADGE != 0),
            Self::TogepiEgg => observation.story.map(|story| story.got_togepi_egg),
            Self::OldRod => rod::has_rod(observation),
            Self::OldRodReady => {
                if observation.location.is_none()
                    || observation.facing.is_none()
                    || observation.area.is_none()
                    || observation.registered_item.is_none()
                {
                    return None;
                }
                Some(reach::arrived("old-rod", observation).is_ok())
            }
            Self::ClearedSlowpokeWell => observation.story.map(|story| story.cleared_slowpoke_well),
            Self::HiveBadge => observation
                .player
                .as_ref()
                .map(|player| player.badges & HIVE_BADGE != 0),
            Self::HerdedFarfetchd => observation.story.map(|story| story.herded_farfetchd),
            Self::HmCut => observation.story.map(|story| story.got_hm_cut),
            Self::KnowsCut => tree::knows(observation, tree::CUT),
            Self::TmHeadbutt => observation.story.map(|story| story.got_tm_headbutt),
            Self::HeadbuttReady => {
                if observation.location.is_none()
                    || observation.facing.is_none()
                    || observation.area.is_none()
                    || observation.party.is_none()
                {
                    return None;
                }
                Some(reach::arrived("headbutt", observation).is_ok())
            }
            Self::DayCare => {
                if observation.location.is_none() || observation.facing.is_none() {
                    return None;
                }
                Some(reach::arrived("day-care", observation).is_ok())
            }
        }
    }
}

impl fmt::Display for Milestone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::Starter => "starter",
            Self::Route29Grass => "route 29 grass",
            Self::MysteryEgg => "mystery egg",
            Self::PokeBalls => "poke balls",
            Self::ZephyrBadge => "zephyr badge",
            Self::TogepiEgg => "togepi egg",
            Self::OldRod => "old rod",
            Self::OldRodReady => "old rod ready",
            Self::ClearedSlowpokeWell => "cleared slowpoke well",
            Self::HiveBadge => "hive badge",
            Self::HerdedFarfetchd => "herded farfetchd",
            Self::HmCut => "hm cut",
            Self::KnowsCut => "knows cut",
            Self::TmHeadbutt => "tm headbutt",
            Self::HeadbuttReady => "headbutt ready",
            Self::DayCare => "day care",
        };
        f.write_str(name)
    }
}

/// Crystal Episode 1 gyms supported directly by the skill layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gym {
    Violet,
    Azalea,
}

impl Gym {
    pub fn badge_bit(self) -> u8 {
        match self {
            Self::Violet => ZEPHYR_BADGE,
            Self::Azalea => HIVE_BADGE,
        }
    }

    pub fn town_map(self) -> &'static str {
        match self {
            Self::Violet => "VIOLET_CITY",
            Self::Azalea => "AZALEA_TOWN",
        }
    }

    pub fn gym_map(self) -> &'static str {
        match self {
            Self::Violet => "VIOLET_GYM",
            Self::Azalea => "AZALEA_GYM",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Violet => "Violet Gym (Falkner)",
            Self::Azalea => "Azalea Gym (Bugsy)",
        }
    }

    pub fn has_badge(self, observation: &Observation) -> Option<bool> {
        observation
            .player
            .as_ref()
            .map(|player| player.badges & self.badge_bit() != 0)
    }
}

/// Serializable counterpart to `hunt::Method`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HuntMethod {
    WildGrass { map: String },
    Fishing { map: String },
    Headbutt { map: String },
    OddEgg,
}

impl HuntMethod {
    fn to_hunt_method(&self) -> std::result::Result<Method, Reason> {
        match self {
            Self::WildGrass { map } => {
                let name = static_crystal_map(map).ok_or(Reason::WrongMap)?;
                Ok(Method::WildGrass { map: name })
            }
            Self::Fishing { map } => {
                let name = static_crystal_map(map).ok_or(Reason::WrongMap)?;
                Ok(Method::Fishing { map: name })
            }
            Self::Headbutt { map } => {
                let name = static_crystal_map(map).ok_or(Reason::WrongMap)?;
                Ok(Method::Headbutt { map: name })
            }
            Self::OddEgg => Ok(Method::OddEgg),
        }
    }

    fn requires_search_driver(&self) -> bool {
        matches!(self, Self::OddEgg)
    }
}

/// Observation or host fields checked by preconditions and verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    GameId,
    Scene,
    Location,
    MapKey,
    Party,
    Lead,
    Bag,
    Player,
    Badges,
    Story,
    Battle,
    Opponent,
    Area,
    MapView,
    Facing,
    RegisteredItem,
    Menu,
    ScreenText,
    HeldItem,
    Shiny,
    SaveRevision,
    Losses,
    BaseCheckpoint,
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::GameId => "game_id",
            Self::Scene => "scene",
            Self::Location => "location",
            Self::MapKey => "map_key",
            Self::Party => "party",
            Self::Lead => "lead",
            Self::Bag => "bag",
            Self::Player => "player",
            Self::Badges => "badges",
            Self::Story => "story",
            Self::Battle => "battle",
            Self::Opponent => "opponent",
            Self::Area => "area",
            Self::MapView => "map_view",
            Self::Facing => "facing",
            Self::RegisteredItem => "registered_item",
            Self::Menu => "menu",
            Self::ScreenText => "screen_text",
            Self::HeldItem => "held_item",
            Self::Shiny => "shiny",
            Self::SaveRevision => "save_revision",
            Self::Losses => "losses",
            Self::BaseCheckpoint => "base_checkpoint",
        };
        f.write_str(name)
    }
}

/// Typed reason for a precondition refusal, handback, or verification failure.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    UnsupportedGame,
    WrongScene,
    UnknownState(Field),
    MissingParty,
    PartyFull,
    NoBalls,
    MissingItem { item: u8 },
    MissingMove { move_id: u8 },
    MissingBadge { badge: u8 },
    AlreadyAtGoal,
    WrongMap,
    OutOfRange,
    PrerequisiteMissing(Milestone),
    NoGrassToTrain,
    NoPathToGoal,
    ShinyEncountered,
    NoBattleOpen,
    NotWildBattle,
    NoMovePrompt,
    AlreadyPastStop,
    PartyWorn,
    PartyHurt,
    TargetNotMet,
    MissingHuntTarget,
    IncompatibleTarget,
    RequiresSearchDriver,
    LossesObserved,
    MaxRetriesReached,
    Stalled,
    SaveNotPublished,
    FrameNotAdvanced,
    FrameBudgetExceeded,
    PlayerTakeover,
    UnreadableOutcome,
    ExecutionError,
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedGame => f.write_str("unsupported game"),
            Self::WrongScene => f.write_str("wrong scene"),
            Self::UnknownState(field) => write!(f, "unknown state: {field}"),
            Self::MissingParty => f.write_str("missing party"),
            Self::PartyFull => f.write_str("party full"),
            Self::NoBalls => f.write_str("no balls"),
            Self::MissingItem { item } => write!(f, "missing item {item}"),
            Self::MissingMove { move_id } => write!(f, "missing move {move_id}"),
            Self::MissingBadge { badge } => write!(f, "missing badge {badge:#x}"),
            Self::AlreadyAtGoal => f.write_str("already at goal"),
            Self::WrongMap => f.write_str("wrong map"),
            Self::OutOfRange => f.write_str("value out of range"),
            Self::PrerequisiteMissing(milestone) => write!(f, "prerequisite missing: {milestone}"),
            Self::NoGrassToTrain => f.write_str("no grass to train"),
            Self::NoPathToGoal => f.write_str("no path to goal"),
            Self::ShinyEncountered => f.write_str("shiny encountered"),
            Self::NoBattleOpen => f.write_str("no battle open"),
            Self::NotWildBattle => f.write_str("not a wild battle"),
            Self::NoMovePrompt => f.write_str("no move prompt"),
            Self::AlreadyPastStop => f.write_str("already past stop"),
            Self::PartyWorn => f.write_str("party worn"),
            Self::PartyHurt => f.write_str("party hurt"),
            Self::TargetNotMet => f.write_str("target not met"),
            Self::MissingHuntTarget => f.write_str("missing hunt target"),
            Self::IncompatibleTarget => f.write_str("incompatible target"),
            Self::RequiresSearchDriver => f.write_str("requires search driver"),
            Self::LossesObserved => f.write_str("losses observed"),
            Self::MaxRetriesReached => f.write_str("max retries reached"),
            Self::Stalled => f.write_str("stalled"),
            Self::SaveNotPublished => f.write_str("save not published"),
            Self::FrameNotAdvanced => f.write_str("frame did not advance"),
            Self::FrameBudgetExceeded => f.write_str("frame budget exceeded"),
            Self::PlayerTakeover => f.write_str("player takeover"),
            Self::UnreadableOutcome => f.write_str("unreadable outcome"),
            Self::ExecutionError => f.write_str("execution error"),
        }
    }
}

/// Typed targets attached to ordinary skills rather than special machinery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Perfect,
    Shiny,
    NoFaints,
    Level(u8),
    Milestone(Milestone),
    Species(u8),
    HeldItem(u8),
    Dvs {
        attack: u8,
        defense: u8,
        speed: u8,
        special: u8,
        shiny: bool,
    },
}

impl Target {
    fn to_search_target(self, game: Game) -> Option<search::Target> {
        match self {
            Self::Perfect => Some(search::Target::perfect(game)),
            Self::Shiny => Some(search::Target {
                attack: 0,
                defense: 0,
                speed: 0,
                special: 0,
                shiny: true,
            }),
            Self::Dvs {
                attack,
                defense,
                speed,
                special,
                shiny,
            } => Some(search::Target {
                attack,
                defense,
                speed,
                special,
                shiny,
            }),
            Self::NoFaints
            | Self::Level(_)
            | Self::Milestone(_)
            | Self::Species(_)
            | Self::HeldItem(_) => None,
        }
    }

    fn to_hunt_target(self) -> Option<hunt::Target> {
        match self {
            Self::Perfect => Some(hunt::Target::PerfectShiny),
            Self::Shiny => Some(hunt::Target::Shiny),
            Self::Species(species) => Some(hunt::Target::Species(species)),
            Self::HeldItem(item) => Some(hunt::Target::HeldItem(item)),
            Self::Dvs {
                attack: 15,
                defense: 15,
                speed: 15,
                special: 15,
                shiny: false,
            } => Some(hunt::Target::PerfectDvs),
            Self::Dvs {
                attack: 15,
                defense: 10,
                speed: 10,
                special: 10,
                shiny: true,
            } => Some(hunt::Target::PerfectShiny),
            Self::NoFaints | Self::Level(_) | Self::Milestone(_) | Self::Dvs { .. } => None,
        }
    }
}

/// Typed skill over the existing routines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Skill {
    FindStarter {
        starter: CrystalStarter,
    },
    StoryTo {
        milestone: Milestone,
        starter: CrystalStarter,
    },
    Travel {
        destination: String,
    },
    Heal,
    Train {
        target_level: u8,
    },
    BeatGym {
        gym: Gym,
    },
    Hunt {
        method: HuntMethod,
    },
    Catch,
    AnswerMove {
        move_id: u8,
    },
    Save,
    HandBack {
        reason: Reason,
    },
}

impl Skill {
    /// Short snake_case name matching the issue vocabulary.
    pub fn name(&self) -> &'static str {
        match self {
            Self::FindStarter { .. } => "find_starter",
            Self::StoryTo { .. } => "story_to",
            Self::Travel { .. } => "travel",
            Self::Heal => "heal",
            Self::Train { .. } => "train",
            Self::BeatGym { .. } => "beat_gym",
            Self::Hunt { .. } => "hunt",
            Self::Catch => "catch",
            Self::AnswerMove { .. } => "answer_move",
            Self::Save => "save",
            Self::HandBack { .. } => "hand_back",
        }
    }

    pub fn requires_search_driver(&self) -> bool {
        match self {
            Self::FindStarter { .. } => true,
            Self::Hunt { method } => method.requires_search_driver(),
            _ => false,
        }
    }
}

/// Typed result of running one skill. `WorkerCrashed` is kept separate and
/// never counts as a skill failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillOutcome {
    Done,
    AlreadyDone,
    NotDone,
    Blocked(Reason),
    BudgetSpent,
    HandedBack(Reason),
    WorkerCrashed(String),
}

impl SkillOutcome {
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Done | Self::AlreadyDone)
    }

    pub fn is_crash(&self) -> bool {
        matches!(self, Self::WorkerCrashed(_))
    }

    /// True only when the outcome counts against the skill itself. Worker
    /// crashes and player handbacks never count as skill failures.
    pub fn is_skill_failure(&self) -> bool {
        matches!(self, Self::NotDone | Self::BudgetSpent | Self::Blocked(_))
    }
}

/// Named precondition checks evaluated before a skill runs and when building
/// the chooser menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    GameSupported,
    SceneValid,
    StateReadable,
    PartyPresent,
    PartyRoom,
    BallsAvailable,
    StageOrder,
    MapKnown,
    MapReachable,
    GrassPresent,
    LeadFit,
    PrerequisiteMet,
    GoalOpen,
    TargetValid,
    SearchDriverAvailable,
    BattleOpen,
    MovePromptOpen,
    RodReady,
    HeadbuttReady,
    FacingDayCareMan,
    NotShinyHold,
}

/// One precondition check result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreconditionCheck {
    pub kind: CheckKind,
    pub passed: bool,
    pub reason: Option<Reason>,
}

impl PreconditionCheck {
    fn pass(kind: CheckKind) -> Self {
        Self {
            kind,
            passed: true,
            reason: None,
        }
    }

    fn fail(kind: CheckKind, reason: Reason) -> Self {
        Self {
            kind,
            passed: false,
            reason: Some(reason),
        }
    }
}

/// Result of checking one attached target on a fresh observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetCheck {
    pub target: Target,
    /// `None` means the required field was unknown; never coerced to false.
    pub met: Option<bool>,
    pub reason: Option<Reason>,
}

/// Fresh-observation verification recorded after a skill finishes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    pub verified: bool,
    pub frame: u64,
    pub fresh_after_execution: bool,
    pub target_checks: Vec<TargetCheck>,
    pub reason: Option<Reason>,
}

/// Losses observed during one skill execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LossDelta {
    pub faints: u32,
    pub lost_battles: u32,
    pub blackouts: u32,
}

impl LossDelta {
    pub fn diff(before: Option<&Losses>, after: Option<&Losses>) -> Option<Self> {
        let (before, after) = (before?, after?);
        Some(Self {
            faints: after.faints.saturating_sub(before.faints),
            lost_battles: after.lost_battles.saturating_sub(before.lost_battles),
            blackouts: after.blackouts.saturating_sub(before.blackouts),
        })
    }

    pub fn is_clean(&self) -> bool {
        self.faints == 0 && self.lost_battles == 0 && self.blackouts == 0
    }

    pub fn total(&self) -> u32 {
        self.faints
            .saturating_add(self.lost_battles)
            .saturating_add(self.blackouts)
    }
}

/// Full typed report returned by every skill execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillReport {
    pub skill: Skill,
    pub targets: Vec<Target>,
    pub outcome: SkillOutcome,
    pub preconditions: Vec<PreconditionCheck>,
    pub verification: Option<Verification>,
    pub frames_spent: u64,
    /// `None` when loss tracking was not whole across the execution.
    pub losses_observed: Option<LossDelta>,
    pub detail: Option<String>,
}

/// Short summary of a recent skill result shown on the state page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultSummary {
    pub skill_name: String,
    pub outcome: SkillOutcome,
    pub frames_spent: u64,
}

/// Context kept alongside a run across skill calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillContext {
    pub settings: Settings,
    pub memory: Memory,
    pub starter: CrystalStarter,
    pub save_revision: Option<u64>,
    pub losses: Option<Losses>,
    pub last_results: Vec<ResultSummary>,
    pub decision_log: Vec<DecisionLogEntry>,
    pub base_checkpoint: Option<String>,
    pub search_attempts: Option<u32>,
    pub takeover_requested: bool,
    pub search_driver_available: bool,
}

impl Default for SkillContext {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            memory: Memory::default(),
            starter: CrystalStarter::Cyndaquil,
            save_revision: None,
            losses: None,
            last_results: Vec::new(),
            decision_log: Vec::new(),
            base_checkpoint: None,
            search_attempts: None,
            takeover_requested: false,
            search_driver_available: false,
        }
    }
}

impl SkillContext {
    pub fn from_memory(memory: Memory, observation: &Observation) -> Self {
        Self {
            starter: infer_starter(observation).unwrap_or(CrystalStarter::Cyndaquil),
            memory,
            ..Self::default()
        }
    }

    pub fn with_settings(settings: Settings, starter: CrystalStarter) -> Self {
        Self {
            settings,
            starter,
            ..Self::default()
        }
    }

    fn note_result(&mut self, report: &SkillReport) {
        self.last_results.push(ResultSummary {
            skill_name: report.skill.name().to_owned(),
            outcome: report.outcome.clone(),
            frames_spent: report.frames_spent,
        });
        if self.last_results.len() > MAX_LAST_RESULTS {
            let extra = self.last_results.len() - MAX_LAST_RESULTS;
            self.last_results.drain(..extra);
        }
    }
}

/// Risk rating for one offered skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Low,
    Medium,
    High,
    Unknown,
}

impl fmt::Display for Risk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Low => f.write_str("low"),
            Self::Medium => f.write_str("medium"),
            Self::High => f.write_str("high"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

/// Cost estimate attached to an offered option. Unknown estimates stay `None`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostEstimate {
    pub frames_estimate: Option<u64>,
    pub label: String,
}

/// A legal skill offered to a chooser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedSkill {
    pub skill: Skill,
    pub targets: Vec<Target>,
    pub why_now: String,
    pub cost: CostEstimate,
    pub risk: Risk,
    pub is_default: bool,
}

/// A candidate skill that failed preconditions, kept with the concrete reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnavailableSkill {
    pub skill: Skill,
    pub targets: Vec<Target>,
    pub reason: Reason,
    pub failed_checks: Vec<PreconditionCheck>,
}

/// Full menu returned by `inspect_skills`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMenu {
    pub offered: Vec<OfferedSkill>,
    pub unavailable: Vec<UnavailableSkill>,
}

/// Who made a decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chooser {
    Script,
    Player,
    Model,
    DefaultFallback,
}

/// One chosen option from the offered menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillChoice {
    pub skill: Skill,
    pub targets: Vec<Target>,
    pub chooser: Chooser,
    pub rationale: String,
}

/// Recorded decision log entry (options, choice, and outcome).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionLogEntry {
    pub frame: u64,
    pub goal: Milestone,
    pub state_summary: String,
    pub offered: Vec<OfferedSkill>,
    pub unavailable: Vec<UnavailableSkill>,
    pub choice: Option<SkillChoice>,
    pub outcome: Option<SkillOutcome>,
    pub frames_spent: u64,
}

/// Public player-facing view of a party Pokemon for the chooser state page.
/// Hidden values for wild foes stay completely outside this type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisibleMember {
    pub species: String,
    pub level: String,
    pub hp: String,
    pub status: String,
    pub moves: Vec<String>,
    pub egg: bool,
}

/// Short state page for the chooser and UI. Every missing field renders as
/// `"UNKNOWN"`, never zero or false. Wild Pokemon DVs and foe unseen moves are
/// excluded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatePage {
    pub goal: Milestone,
    pub scene: String,
    pub place: String,
    pub badges: String,
    pub money: String,
    pub team: Vec<VisibleMember>,
    pub team_state: String,
    pub bag_poke_balls: String,
    pub bag_old_rod: String,
    pub opponent: Option<String>,
    pub losses: String,
    pub last_results: Vec<String>,
    pub options: Vec<String>,
}

impl StatePage {
    /// Render as a short plain-text page for logging, debugging, or display.
    pub fn render(&self) -> String {
        let mut lines = vec![
            format!("GOAL: {}", self.goal),
            format!("SCENE: {}", self.scene),
            format!("PLACE: {}", self.place),
            format!("BADGES: {} | MONEY: {}", self.badges, self.money),
            format!("TEAM: {}", self.team_state),
        ];
        for member in &self.team {
            if member.egg {
                lines.push("  - Egg".to_owned());
            } else {
                lines.push(format!(
                    "  - {} Lv{} HP {} Status {} Moves [{}]",
                    member.species,
                    member.level,
                    member.hp,
                    member.status,
                    member.moves.join(", ")
                ));
            }
        }
        lines.push(format!(
            "BAG: poke_balls={} old_rod={}",
            self.bag_poke_balls, self.bag_old_rod
        ));
        if let Some(opponent) = &self.opponent {
            lines.push(format!("BATTLE: opponent={opponent}"));
        }
        lines.push(format!("LOSSES: {}", self.losses));
        if self.last_results.is_empty() {
            lines.push("LAST: none".to_owned());
        } else {
            lines.push(format!("LAST: {}", self.last_results.join("; ")));
        }
        lines.push("OPTIONS:".to_owned());
        for option in &self.options {
            lines.push(format!("  - {option}"));
        }
        lines.join("\n")
    }
}

/// Build the short chooser state page. Wild Pokemon DVs and foe unseen moves
/// are intentionally omitted.
pub fn build_state_page(
    goal: Milestone,
    observation: &Observation,
    context: &SkillContext,
    menu: &SkillMenu,
) -> StatePage {
    let scene = match observation.scene {
        Scene::Unknown => "UNKNOWN".to_owned(),
        other => format!("{other:?}"),
    };
    let place = match observation.location.as_ref() {
        Some(loc) => {
            let map = loc.map.as_deref().unwrap_or("UNKNOWN");
            format!("{map} ({}, {})", loc.x, loc.y)
        }
        None => "UNKNOWN".to_owned(),
    };
    let (badges, money) = match observation.player.as_ref() {
        Some(player) => (
            format!("{:#04x}", player.badges),
            format!("{}", player.money),
        ),
        None => ("UNKNOWN".to_owned(), "UNKNOWN".to_owned()),
    };
    let (team_state, team) = match observation.party.as_ref() {
        Some(party) if party.is_empty() => ("EMPTY".to_owned(), Vec::new()),
        Some(party) => {
            let members = party
                .iter()
                .map(|member| {
                    let moves = member
                        .moves
                        .ids
                        .iter()
                        .filter(|&&id| id != 0)
                        .map(|&id| {
                            game::move_data(Game::Crystal, id)
                                .map(|m| m.name.to_owned())
                                .unwrap_or_else(|| format!("move#{id}"))
                        })
                        .collect();
                    VisibleMember {
                        species: member
                            .species
                            .clone()
                            .unwrap_or_else(|| format!("species#{}", member.species_index)),
                        level: member.level.to_string(),
                        hp: format!("{}/{}", member.hp, member.max_hp),
                        status: member.status.to_string(),
                        moves,
                        egg: member.egg,
                    }
                })
                .collect();
            (format!("{} member(s)", party.len()), members)
        }
        None => ("UNKNOWN".to_owned(), Vec::new()),
    };
    let bag_poke_balls = errand::poke_balls(observation)
        .map(|n| n.to_string())
        .unwrap_or_else(|| "UNKNOWN".to_owned());
    let bag_old_rod = match rod::has_rod(observation) {
        Some(true) => "yes".to_owned(),
        Some(false) => "no".to_owned(),
        None => "UNKNOWN".to_owned(),
    };
    // Keep wild DVs and foe unseen moves out of the chooser page.
    let opponent = observation.battle.as_ref().map(|battle| {
        let species = battle
            .opponent
            .species
            .as_deref()
            .unwrap_or("UNKNOWN_SPECIES");
        let kind = match battle.kind {
            BattleKind::Wild => "wild",
            BattleKind::Trainer => "trainer",
        };
        let shiny_label = match battle.opponent.shiny {
            Some(true) => " shiny",
            Some(false) => "",
            None => " shiny=UNKNOWN",
        };
        format!(
            "{kind} {species} Lv{} HP {}/{}{shiny_label}",
            battle.opponent.level, battle.opponent.hp, battle.opponent.max_hp
        )
    });
    let losses = match context.losses.as_ref() {
        Some(l) => format!(
            "faints={} lost_battles={} blackouts={}",
            l.faints, l.lost_battles, l.blackouts
        ),
        None => "UNKNOWN".to_owned(),
    };
    let last_results = context
        .last_results
        .iter()
        .map(|entry| {
            format!(
                "{} -> {:?} ({}f)",
                entry.skill_name, entry.outcome, entry.frames_spent
            )
        })
        .collect();
    let options = menu
        .offered
        .iter()
        .map(|opt| {
            let tag = if opt.is_default { " [default]" } else { "" };
            format!(
                "{}{tag}: {} (cost: {}, risk: {})",
                opt.skill.name(),
                opt.why_now,
                opt.cost.label,
                opt.risk
            )
        })
        .collect();
    StatePage {
        goal,
        scene,
        place,
        badges,
        money,
        team,
        team_state,
        bag_poke_balls,
        bag_old_rod,
        opponent,
        losses,
        last_results,
        options,
    }
}

/// Static Episode 1 and common huntable Crystal map names so `hunt::Method`
/// gets `&'static str` without leaking memory.
fn static_crystal_map(name: &str) -> Option<&'static str> {
    const MAPS: &[&str] = &[
        "ROUTE_29",
        "ROUTE_30",
        "ROUTE_31",
        "ROUTE_32",
        "ROUTE_33",
        "ROUTE_34",
        "ROUTE_35",
        "ROUTE_36",
        "ROUTE_37",
        "CHERRYGROVE_CITY",
        "VIOLET_CITY",
        "AZALEA_TOWN",
        "GOLDENROD_CITY",
        "ECRUTEAK_CITY",
        "UNION_CAVE_1F",
        "SLOWPOKE_WELL_B1F",
        "ILEX_FOREST",
        "RUINS_OF_ALPH_OUTSIDE",
        "DARK_CAVE_VIOLET_ENTRANCE",
        "SPROUT_TOWER_2F",
        "SPROUT_TOWER_3F",
        "NATIONAL_PARK",
    ];
    MAPS.iter().copied().find(|&known| known == name)
}

fn infer_starter(observation: &Observation) -> Option<CrystalStarter> {
    let lead = rod::lead(observation)?;
    match lead.species_index {
        152..=154 => Some(CrystalStarter::Chikorita),
        155..=157 => Some(CrystalStarter::Cyndaquil),
        158..=160 => Some(CrystalStarter::Totodile),
        _ => None,
    }
}

fn all_full_hp(observation: &Observation) -> Option<bool> {
    let party = observation.party.as_ref()?;
    if party.iter().all(|m| m.egg) {
        return None;
    }
    Some(party.iter().filter(|m| !m.egg).all(|m| m.hp >= m.max_hp))
}

fn is_center_map(map: &str) -> bool {
    matches!(
        map,
        "VIOLET_POKECENTER_1F" | "ROUTE_32_POKECENTER_1F" | "AZALEA_POKECENTER_1F"
    )
}

fn heal_town_or_center(observation: &Observation) -> Option<&'static str> {
    let map = observation.location.as_ref()?.map.as_deref()?;
    match map {
        "VIOLET_POKECENTER_1F" => Some("VIOLET_POKECENTER_1F"),
        "ROUTE_32_POKECENTER_1F" => Some("ROUTE_32_POKECENTER_1F"),
        "AZALEA_POKECENTER_1F" => Some("AZALEA_POKECENTER_1F"),
        "VIOLET_CITY" => Some("VIOLET_CITY"),
        "ROUTE_32" => Some("ROUTE_32"),
        "AZALEA_TOWN" => Some("AZALEA_TOWN"),
        _ => None,
    }
}

fn center_checked_in(map: &str, memory: &Memory) -> bool {
    match map {
        "VIOLET_POKECENTER_1F" | "VIOLET_CITY" => memory.rod_healed(),
        "ROUTE_32_POKECENTER_1F" | "ROUTE_32" => memory.tree_checked_in(),
        "AZALEA_POKECENTER_1F" | "AZALEA_TOWN" => memory.tree_healed(),
        _ => false,
    }
}

fn effective_falkner_level(memory: &Memory, settings: &Settings) -> u8 {
    // Matches `rod::Road::gym_level` without changing default road inputs.
    if memory.rod_losses() == 0 {
        settings.gym_level
    } else {
        settings
            .gym_level
            .max(memory.rod_lost_at().saturating_add(2))
    }
}

fn is_wild_shiny(observation: &Observation) -> bool {
    observation.battle.as_ref().is_some_and(|battle| {
        battle.kind == BattleKind::Wild && battle.opponent.shiny == Some(true)
    })
}

fn shows_text(observation: &Observation, needle: &str) -> bool {
    let Some(rows) = observation.screen_text.as_ref() else {
        return false;
    };
    let lower = needle.to_ascii_lowercase();
    rows.iter()
        .any(|row| row.to_ascii_lowercase().contains(&lower))
}

fn is_move_prompt(observation: &Observation) -> bool {
    if !matches!(observation.scene, Scene::TextOrMenu | Scene::Battle) {
        return false;
    }
    [
        "wants to learn",
        "stop learning",
        "which move",
        "already knows",
        "delete a move",
    ]
    .iter()
    .any(|phrase| shows_text(observation, phrase))
}

fn grass_visible(observation: &Observation) -> bool {
    observation
        .map_view
        .as_ref()
        .is_some_and(|rows| rows.iter().any(|row| row.contains(',')))
}

fn ball_total(observation: &Observation) -> Option<u32> {
    observation.bag.as_ref().map(|bag| {
        bag.balls.iter().fold(0u32, |total, stack| {
            total.saturating_add(u32::from(stack.count))
        })
    })
}

/// Episode 1 map transitions matching the door/edge coordinates proven in
/// `src/rod.rs` and `src/tree.rs`.
#[derive(Debug, Clone, Copy)]
enum HopAction {
    Edge(u8),
    Door { tile: (u8, u8), keys: u8 },
}

#[derive(Debug, Clone, Copy)]
struct MapEdge {
    from: &'static str,
    to: &'static str,
    action: HopAction,
    gate: EdgeGate,
}

#[derive(Debug, Clone, Copy)]
enum EdgeGate {
    None,
    ZephyrAndEgg,
    ClearedWell,
    HiveBadge,
}

const EPISODE_EDGES: &[MapEdge] = &[
    MapEdge {
        from: "ROUTE_31",
        to: "ROUTE_31_VIOLET_GATE",
        action: HopAction::Door {
            tile: (5, 6),
            keys: LEFT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_31_VIOLET_GATE",
        to: "ROUTE_31",
        action: HopAction::Door {
            tile: (9, 4),
            keys: RIGHT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_31_VIOLET_GATE",
        to: "VIOLET_CITY",
        action: HopAction::Door {
            tile: (0, 4),
            keys: LEFT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_CITY",
        to: "ROUTE_31_VIOLET_GATE",
        action: HopAction::Door {
            tile: (38, 24),
            keys: RIGHT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_CITY",
        to: "VIOLET_POKECENTER_1F",
        action: HopAction::Door {
            tile: (31, 26),
            keys: UP,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_POKECENTER_1F",
        to: "VIOLET_CITY",
        action: HopAction::Door {
            tile: (3, 7),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_CITY",
        to: "VIOLET_GYM",
        action: HopAction::Door {
            tile: (18, 18),
            keys: UP,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_GYM",
        to: "VIOLET_CITY",
        action: HopAction::Door {
            tile: (4, 15),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "VIOLET_CITY",
        to: "ROUTE_32",
        action: HopAction::Edge(DOWN),
        gate: EdgeGate::ZephyrAndEgg,
    },
    MapEdge {
        from: "ROUTE_32",
        to: "VIOLET_CITY",
        action: HopAction::Edge(UP),
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_32",
        to: "ROUTE_32_POKECENTER_1F",
        action: HopAction::Door {
            tile: (11, 74),
            keys: UP,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_32_POKECENTER_1F",
        to: "ROUTE_32",
        action: HopAction::Door {
            tile: (3, 7),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_32",
        to: "UNION_CAVE_1F",
        action: HopAction::Door {
            tile: (6, 80),
            keys: UP,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "UNION_CAVE_1F",
        to: "ROUTE_33",
        action: HopAction::Door {
            tile: (17, 30),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ROUTE_33",
        to: "AZALEA_TOWN",
        action: HopAction::Edge(LEFT),
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "AZALEA_TOWN",
        to: "ROUTE_33",
        action: HopAction::Edge(RIGHT),
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "AZALEA_TOWN",
        to: "AZALEA_POKECENTER_1F",
        action: HopAction::Door {
            tile: (15, 10),
            keys: UP,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "AZALEA_POKECENTER_1F",
        to: "AZALEA_TOWN",
        action: HopAction::Door {
            tile: (3, 7),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "AZALEA_TOWN",
        to: "AZALEA_GYM",
        action: HopAction::Door {
            tile: (10, 16),
            keys: UP,
        },
        gate: EdgeGate::ClearedWell,
    },
    MapEdge {
        from: "AZALEA_GYM",
        to: "AZALEA_TOWN",
        action: HopAction::Door {
            tile: (4, 15),
            keys: DOWN,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "AZALEA_TOWN",
        to: "ILEX_FOREST_AZALEA_GATE",
        action: HopAction::Door {
            tile: (3, 10),
            keys: LEFT,
        },
        gate: EdgeGate::HiveBadge,
    },
    MapEdge {
        from: "ILEX_FOREST_AZALEA_GATE",
        to: "AZALEA_TOWN",
        action: HopAction::Door {
            tile: (9, 4),
            keys: RIGHT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ILEX_FOREST_AZALEA_GATE",
        to: "ILEX_FOREST",
        action: HopAction::Door {
            tile: (0, 4),
            keys: LEFT,
        },
        gate: EdgeGate::None,
    },
    MapEdge {
        from: "ILEX_FOREST",
        to: "ILEX_FOREST_AZALEA_GATE",
        action: HopAction::Door {
            tile: (3, 42),
            keys: RIGHT,
        },
        gate: EdgeGate::None,
    },
];

fn edge_open(gate: EdgeGate, observation: &Observation) -> std::result::Result<(), Reason> {
    match gate {
        EdgeGate::None => Ok(()),
        EdgeGate::ZephyrAndEgg => {
            let player = observation
                .player
                .as_ref()
                .ok_or(Reason::UnknownState(Field::Badges))?;
            if player.badges & ZEPHYR_BADGE == 0 {
                return Err(Reason::MissingBadge {
                    badge: ZEPHYR_BADGE,
                });
            }
            let story = observation
                .story
                .ok_or(Reason::UnknownState(Field::Story))?;
            if !story.got_togepi_egg {
                return Err(Reason::PrerequisiteMissing(Milestone::TogepiEgg));
            }
            Ok(())
        }
        EdgeGate::ClearedWell => {
            let story = observation
                .story
                .ok_or(Reason::UnknownState(Field::Story))?;
            if !story.cleared_slowpoke_well {
                return Err(Reason::PrerequisiteMissing(Milestone::ClearedSlowpokeWell));
            }
            Ok(())
        }
        EdgeGate::HiveBadge => {
            let player = observation
                .player
                .as_ref()
                .ok_or(Reason::UnknownState(Field::Badges))?;
            if player.badges & HIVE_BADGE == 0 {
                return Err(Reason::MissingBadge { badge: HIVE_BADGE });
            }
            Ok(())
        }
    }
}

fn plan_episode_travel(
    from: &str,
    to: &str,
    observation: &Observation,
) -> std::result::Result<Vec<MapEdge>, Reason> {
    if from == to {
        return Ok(Vec::new());
    }
    let mut queue = VecDeque::new();
    let mut prev: BTreeMap<&'static str, MapEdge> = BTreeMap::new();
    let mut first_blocker: Option<Reason> = None;
    let Some(start) = EPISODE_EDGES
        .iter()
        .find(|edge| edge.from == from)
        .map(|edge| edge.from)
    else {
        return Err(Reason::WrongMap);
    };
    queue.push_back(start);
    let mut visited = BTreeMap::new();
    visited.insert(start, true);
    while let Some(current) = queue.pop_front() {
        for &edge in EPISODE_EDGES.iter().filter(|edge| edge.from == current) {
            if let Err(reason) = edge_open(edge.gate, observation) {
                if first_blocker.is_none() || edge.to == to {
                    first_blocker = Some(reason);
                }
                continue;
            }
            if visited.contains_key(edge.to) {
                continue;
            }
            visited.insert(edge.to, true);
            prev.insert(edge.to, edge);
            if edge.to == to {
                let mut route = Vec::new();
                let mut cursor = edge.to;
                while let Some(&step) = prev.get(cursor) {
                    route.push(step);
                    cursor = step.from;
                }
                route.reverse();
                return Ok(route);
            }
            queue.push_back(edge.to);
        }
    }
    Err(first_blocker.unwrap_or(Reason::NoPathToGoal))
}

fn adjacent_open_maps(from: &str, observation: &Observation) -> Vec<&'static str> {
    EPISODE_EDGES
        .iter()
        .filter(|edge| edge.from == from && edge_open(edge.gate, observation).is_ok())
        .map(|edge| edge.to)
        .collect()
}

fn first_failure(checks: &[PreconditionCheck]) -> Option<Reason> {
    checks
        .iter()
        .find(|check| !check.passed)
        .and_then(|check| check.reason.clone())
}

fn is_already_done(
    skill: &Skill,
    targets: &[Target],
    observation: &Observation,
    context: &SkillContext,
) -> bool {
    if observation.scene == Scene::Unknown {
        return false;
    }
    let game = Game::from_id(&observation.game_id);
    match skill {
        Skill::FindStarter { starter } => {
            if game != Some(Game::Crystal)
                || !matches!(
                    observation.scene,
                    Scene::Overworld | Scene::TextOrMenu | Scene::OutsideMap
                )
            {
                return false;
            }
            let Some(party) = observation.party.as_ref() else {
                return false;
            };
            let Some(first) = party.first() else {
                return false;
            };
            first.species_index == starter.species()
                && targets.iter().all(|target| {
                    check_target(*target, observation, None, None, Some(first)).met == Some(true)
                })
        }
        Skill::StoryTo { milestone, .. } => {
            game == Some(Game::Crystal)
                && matches!(
                    observation.scene,
                    Scene::Overworld | Scene::TextOrMenu | Scene::OutsideMap
                )
                && milestone.reached(observation) == Some(true)
        }
        Skill::Travel { destination } => {
            game == Some(Game::Crystal)
                && observation.scene == Scene::Overworld
                && observation
                    .location
                    .as_ref()
                    .and_then(|loc| loc.map.as_deref())
                    == Some(destination.as_str())
        }
        Skill::Heal => {
            if game != Some(Game::Crystal) || observation.scene != Scene::Overworld {
                return false;
            }
            let Some(map) = observation
                .location
                .as_ref()
                .and_then(|loc| loc.map.as_deref())
            else {
                return false;
            };
            all_full_hp(observation) == Some(true)
                && heal_town_or_center(observation).is_some()
                && center_checked_in(map, &context.memory)
        }
        Skill::Train { target_level } => {
            game == Some(Game::Crystal)
                && observation.scene == Scene::Overworld
                && rod::lead_level(observation).is_some_and(|level| level >= *target_level)
        }
        Skill::BeatGym { gym } => {
            game == Some(Game::Crystal)
                && observation.scene == Scene::Overworld
                && gym.has_badge(observation) == Some(true)
        }
        Skill::Hunt { .. }
        | Skill::Catch
        | Skill::AnswerMove { .. }
        | Skill::Save
        | Skill::HandBack { .. } => false,
    }
}

/// Evaluate every precondition for `skill` with `targets` against the current
/// `observation` and `context`. Unknown required fields always fail with
/// `Reason::UnknownState(...)`.
///
/// This exact function both builds the chooser menu (`inspect_skills`) and
/// gates skill execution (`run_skill*`).
pub fn evaluate_preconditions(
    skill: &Skill,
    targets: &[Target],
    observation: &Observation,
    context: &SkillContext,
) -> Vec<PreconditionCheck> {
    let mut checks = Vec::new();
    let game = Game::from_id(&observation.game_id);

    if matches!(skill, Skill::HandBack { .. }) {
        checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
        return checks;
    }

    if skill.requires_search_driver() {
        if context.search_driver_available {
            checks.push(PreconditionCheck::pass(CheckKind::SearchDriverAvailable));
        } else {
            checks.push(PreconditionCheck::fail(
                CheckKind::SearchDriverAvailable,
                Reason::RequiresSearchDriver,
            ));
        }
    }

    if observation.scene == Scene::Unknown {
        checks.push(PreconditionCheck::fail(
            CheckKind::SceneValid,
            Reason::UnknownState(Field::Scene),
        ));
        return checks;
    }

    match skill {
        Skill::FindStarter { starter } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if !matches!(
                observation.scene,
                Scene::Overworld | Scene::TextOrMenu | Scene::OutsideMap
            ) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            }
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(party) if party.is_empty() => {
                    checks.push(PreconditionCheck::pass(CheckKind::PartyPresent));
                }
                Some(party)
                    if party
                        .first()
                        .is_some_and(|m| m.species_index == starter.species()) =>
                {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::GoalOpen,
                        Reason::AlreadyAtGoal,
                    ));
                }
                Some(_) => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::GoalOpen,
                        Reason::AlreadyAtGoal,
                    ));
                }
            }
            if context.base_checkpoint.is_none() && observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::BaseCheckpoint),
                ));
            }
            for &target in targets {
                if let Target::Dvs {
                    attack,
                    defense,
                    speed,
                    special,
                    shiny,
                } = target
                    && (attack > 15
                        || defense > 15
                        || speed > 15
                        || special > 15
                        || (shiny && (defense > 10 || speed > 10 || special > 10)))
                {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::TargetValid,
                        Reason::IncompatibleTarget,
                    ));
                }
            }
        }
        Skill::StoryTo { milestone, .. } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if context.memory.stage() > milestone.stage_limit() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StageOrder,
                    Reason::AlreadyPastStop,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::StageOrder));
            }
            if observation.scene == Scene::Battle {
                if is_wild_shiny(observation) {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::NotShinyHold,
                        Reason::ShinyEncountered,
                    ));
                } else {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::SceneValid,
                        Reason::WrongScene,
                    ));
                }
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            // On the title screen at the start of a run, the road itself
            // continues the saved game before reading party/bag/story.
            let from_title =
                observation.scene == Scene::OutsideMap && context.memory.stage() == Stage::Start;
            if !from_title {
                require_story_fields(*milestone, observation, context, &mut checks);
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::StateReadable));
            }
            if milestone.reached(observation) == Some(true) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GoalOpen,
                    Reason::AlreadyAtGoal,
                ));
            }
        }
        Skill::Travel { destination } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            if methods::map_key(destination).is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MapKnown,
                    Reason::WrongMap,
                ));
                return checks;
            }
            if observation.party.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                ));
            } else if observation.party.as_ref().is_some_and(Vec::is_empty) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::PartyPresent));
            }
            let Some(loc) = observation.location.as_ref() else {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Location),
                ));
                return checks;
            };
            let Some(current_map) = loc.map.as_deref() else {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::MapKey),
                ));
                return checks;
            };
            if current_map == destination {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GoalOpen,
                    Reason::AlreadyAtGoal,
                ));
            } else {
                match plan_episode_travel(current_map, destination, observation) {
                    Ok(_) => checks.push(PreconditionCheck::pass(CheckKind::MapReachable)),
                    Err(reason) => {
                        checks.push(PreconditionCheck::fail(CheckKind::MapReachable, reason));
                    }
                }
            }
        }
        Skill::Heal => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            match observation.location.as_ref() {
                None => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Location),
                    ));
                    return checks;
                }
                Some(loc) if loc.map.is_none() => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::MapKey),
                    ));
                    return checks;
                }
                Some(_) => {}
            }
            if heal_town_or_center(observation).is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MapKnown,
                    Reason::WrongMap,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::MapKnown));
            }
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(party) if party.is_empty() => checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                )),
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::PartyPresent)),
            }
            if is_already_done(skill, targets, observation, context) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GoalOpen,
                    Reason::AlreadyAtGoal,
                ));
            }
        }
        Skill::Train { target_level } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if !matches!(*target_level, 1..=100) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::TargetValid,
                    Reason::OutOfRange,
                ));
            }
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            if observation.location.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Location),
                ));
                return checks;
            }
            if observation.party.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                ));
                return checks;
            }
            let Some(lead) = rod::lead(observation) else {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
                return checks;
            };
            checks.push(PreconditionCheck::pass(CheckKind::PartyPresent));
            if lead.level >= *target_level {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GoalOpen,
                    Reason::AlreadyAtGoal,
                ));
            }
            if rod::worn(observation, &context.settings) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::LeadFit,
                    Reason::PartyWorn,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::LeadFit));
            }
            if observation.area.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Area),
                ));
            } else if rod::training_pair(observation).is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GrassPresent,
                    Reason::NoGrassToTrain,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::GrassPresent));
            }
        }
        Skill::BeatGym { gym } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            let Some(loc) = observation.location.as_ref() else {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Location),
                ));
                return checks;
            };
            let Some(map) = loc.map.as_deref() else {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::MapKey),
                ));
                return checks;
            };
            if map != gym.town_map() && map != gym.gym_map() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MapKnown,
                    Reason::WrongMap,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::MapKnown));
            }
            match observation.player.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Badges),
                )),
                Some(_) if gym.has_badge(observation) == Some(true) => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::GoalOpen,
                        Reason::AlreadyAtGoal,
                    ));
                }
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::GoalOpen)),
            }
            if *gym == Gym::Azalea {
                match observation.story {
                    None => checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Story),
                    )),
                    Some(story) if !story.cleared_slowpoke_well => {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::PrerequisiteMet,
                            Reason::PrerequisiteMissing(Milestone::ClearedSlowpokeWell),
                        ));
                    }
                    Some(_) => checks.push(PreconditionCheck::pass(CheckKind::PrerequisiteMet)),
                }
            }
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(_) if rod::lead(observation).is_none() => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::PartyPresent,
                        Reason::MissingParty,
                    ));
                }
                Some(_) if rod::worn(observation, &context.settings) => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::LeadFit,
                        Reason::PartyWorn,
                    ));
                }
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::LeadFit)),
            }
        }
        Skill::Hunt { method } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            let hunt_method = match method.to_hunt_method() {
                Ok(m) => m,
                Err(reason) => {
                    checks.push(PreconditionCheck::fail(CheckKind::MapKnown, reason));
                    return checks;
                }
            };
            if hunt::admit(Game::Crystal, hunt_method).is_err() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MapKnown,
                    Reason::WrongMap,
                ));
                return checks;
            }
            match resolve_hunt_target(targets) {
                Ok(target) => {
                    if hunt::admit_target(hunt_method, target).is_err() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::TargetValid,
                            Reason::IncompatibleTarget,
                        ));
                    } else {
                        checks.push(PreconditionCheck::pass(CheckKind::TargetValid));
                    }
                }
                Err(reason) => {
                    checks.push(PreconditionCheck::fail(CheckKind::TargetValid, reason));
                }
            }
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(party) if party.is_empty() => checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                )),
                Some(party) if matches!(method, HuntMethod::OddEgg) && party.len() >= 6 => {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::PartyRoom,
                        Reason::PartyFull,
                    ));
                }
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::PartyPresent)),
            }
            match method {
                HuntMethod::WildGrass { map } => {
                    check_on_map(observation, map, &mut checks);
                    if observation.map_view.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::MapView),
                        ));
                    } else if !grass_visible(observation) {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::GrassPresent,
                            Reason::NoGrassToTrain,
                        ));
                    } else {
                        checks.push(PreconditionCheck::pass(CheckKind::GrassPresent));
                    }
                }
                HuntMethod::Fishing { map } => {
                    check_on_map(observation, map, &mut checks);
                    match observation.registered_item {
                        None => checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::RegisteredItem),
                        )),
                        Some(item) if item != rod::OLD_ROD => checks.push(PreconditionCheck::fail(
                            CheckKind::RodReady,
                            Reason::MissingItem { item: rod::OLD_ROD },
                        )),
                        Some(_) => checks.push(PreconditionCheck::pass(CheckKind::RodReady)),
                    }
                    if observation.facing.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Facing),
                        ));
                    } else if observation.area.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Area),
                        ));
                    } else if observation.ahead() != Some(AREA_WATER) {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::RodReady,
                            Reason::WrongMap,
                        ));
                    }
                }
                HuntMethod::Headbutt { map } => {
                    check_on_map(observation, map, &mut checks);
                    match tree::knows(observation, tree::HEADBUTT) {
                        None => checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Party),
                        )),
                        Some(false) => checks.push(PreconditionCheck::fail(
                            CheckKind::HeadbuttReady,
                            Reason::MissingMove {
                                move_id: tree::HEADBUTT,
                            },
                        )),
                        Some(true) => {
                            checks.push(PreconditionCheck::pass(CheckKind::HeadbuttReady));
                        }
                    }
                    if observation.facing.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Facing),
                        ));
                    } else if observation.area.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Area),
                        ));
                    } else if observation.ahead() != Some(AREA_HEADBUTT_TREE) {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::HeadbuttReady,
                            Reason::WrongMap,
                        ));
                    }
                }
                HuntMethod::OddEgg => {
                    if observation.location.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Location),
                        ));
                    } else if observation.facing.is_none() {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::StateReadable,
                            Reason::UnknownState(Field::Facing),
                        ));
                    } else if !egg::faces_the_man(observation) {
                        checks.push(PreconditionCheck::fail(
                            CheckKind::FacingDayCareMan,
                            Reason::WrongMap,
                        ));
                    } else {
                        checks.push(PreconditionCheck::pass(CheckKind::FacingDayCareMan));
                    }
                }
            }
        }
        Skill::Catch => {
            if !matches!(game, Some(Game::Crystal | Game::Yellow)) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if observation.scene != Scene::Battle {
                checks.push(PreconditionCheck::fail(
                    CheckKind::BattleOpen,
                    Reason::NoBattleOpen,
                ));
                return checks;
            }
            match observation.battle.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Battle),
                )),
                Some(battle) if battle.kind != BattleKind::Wild => checks.push(
                    PreconditionCheck::fail(CheckKind::BattleOpen, Reason::NotWildBattle),
                ),
                Some(battle) if battle.player.hp == 0 => checks.push(PreconditionCheck::fail(
                    CheckKind::LeadFit,
                    Reason::PartyWorn,
                )),
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::BattleOpen)),
            }
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(party) if party.len() >= 6 => checks.push(PreconditionCheck::fail(
                    CheckKind::PartyRoom,
                    Reason::PartyFull,
                )),
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::PartyRoom)),
            }
            let balls = if game == Some(Game::Yellow) {
                crate::journey::poke_balls(observation).map(u32::from)
            } else {
                ball_total(observation)
            };
            match balls {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Bag),
                )),
                Some(0) => checks.push(PreconditionCheck::fail(
                    CheckKind::BallsAvailable,
                    Reason::NoBalls,
                )),
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::BallsAvailable)),
            }
        }
        Skill::AnswerMove { move_id } => {
            if game != Some(Game::Crystal) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if *move_id != 0 && game::move_data(Game::Crystal, *move_id).is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::TargetValid,
                    Reason::OutOfRange,
                ));
            }
            if observation.screen_text.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::ScreenText),
                ));
            } else if !is_move_prompt(observation) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MovePromptOpen,
                    Reason::NoMovePrompt,
                ));
            } else {
                checks.push(PreconditionCheck::pass(CheckKind::MovePromptOpen));
            }
            if observation.menu.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Menu),
                ));
            }
            if observation.party.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                ));
            } else if rod::lead(observation).is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
            }
        }
        Skill::Save => {
            if !matches!(game, Some(Game::Crystal | Game::Yellow)) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::GameSupported,
                    Reason::UnsupportedGame,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::GameSupported));
            if observation.scene != Scene::Overworld {
                checks.push(PreconditionCheck::fail(
                    CheckKind::SceneValid,
                    Reason::WrongScene,
                ));
                return checks;
            }
            checks.push(PreconditionCheck::pass(CheckKind::SceneValid));
            if observation.location.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Location),
                ));
            }
            match observation.party.as_ref() {
                None => checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Party),
                )),
                Some(party) if party.is_empty() => checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                )),
                Some(_) => checks.push(PreconditionCheck::pass(CheckKind::PartyPresent)),
            }
        }
        Skill::HandBack { .. } => {}
    }

    checks
}

fn check_on_map(observation: &Observation, expected: &str, checks: &mut Vec<PreconditionCheck>) {
    match observation.location.as_ref() {
        None => checks.push(PreconditionCheck::fail(
            CheckKind::StateReadable,
            Reason::UnknownState(Field::Location),
        )),
        Some(loc) => match loc.map.as_deref() {
            None => checks.push(PreconditionCheck::fail(
                CheckKind::StateReadable,
                Reason::UnknownState(Field::MapKey),
            )),
            Some(map) if map != expected => {
                checks.push(PreconditionCheck::fail(
                    CheckKind::MapKnown,
                    Reason::WrongMap,
                ));
            }
            Some(_) => checks.push(PreconditionCheck::pass(CheckKind::MapKnown)),
        },
    }
}

fn require_story_fields(
    milestone: Milestone,
    observation: &Observation,
    context: &SkillContext,
    checks: &mut Vec<PreconditionCheck>,
) {
    match observation.location.as_ref() {
        None => checks.push(PreconditionCheck::fail(
            CheckKind::StateReadable,
            Reason::UnknownState(Field::Location),
        )),
        Some(loc) if loc.map.is_none() => checks.push(PreconditionCheck::fail(
            CheckKind::StateReadable,
            Reason::UnknownState(Field::MapKey),
        )),
        Some(_) => {}
    }
    if observation.party.is_none() {
        checks.push(PreconditionCheck::fail(
            CheckKind::StateReadable,
            Reason::UnknownState(Field::Party),
        ));
    }
    match milestone {
        Milestone::Starter | Milestone::Route29Grass => {}
        Milestone::MysteryEgg | Milestone::PokeBalls => {
            if observation.party.as_ref().is_some_and(|p| !p.is_empty())
                && observation.bag.is_none()
            {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Bag),
                ));
            }
            if milestone == Milestone::MysteryEgg
                && observation.party.as_ref().is_some_and(Vec::is_empty)
            {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
            }
        }
        Milestone::OldRod => {
            if observation.party.as_ref().is_some_and(Vec::is_empty) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
            }
            if observation.bag.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Bag),
                ));
            }
            if observation.player.is_none() {
                checks.push(PreconditionCheck::fail(
                    CheckKind::StateReadable,
                    Reason::UnknownState(Field::Player),
                ));
            }
            if rod::has_rod(observation) == Some(false) && errand::unfinished(observation) {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PrerequisiteMet,
                    Reason::PrerequisiteMissing(Milestone::MysteryEgg),
                ));
            }
            if rod::has_rod(observation) == Some(false)
                && observation.story.is_some_and(|s| !s.got_togepi_egg)
                && observation.party.as_ref().is_some_and(|p| p.len() >= 6)
            {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyRoom,
                    Reason::PartyFull,
                ));
            }
        }
        Milestone::OldRodReady => {
            if observation.party.as_ref().is_some_and(|p| !p.is_empty()) {
                if observation.bag.is_none() {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Bag),
                    ));
                }
                if observation.player.is_none() {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Player),
                    ));
                }
            }
            if context.memory.stage() == Stage::Rod
                && observation.party.as_ref().is_some_and(Vec::is_empty)
            {
                checks.push(PreconditionCheck::fail(
                    CheckKind::PartyPresent,
                    Reason::MissingParty,
                ));
            }
        }
        Milestone::ZephyrBadge
        | Milestone::TogepiEgg
        | Milestone::ClearedSlowpokeWell
        | Milestone::HiveBadge
        | Milestone::HerdedFarfetchd
        | Milestone::HmCut
        | Milestone::KnowsCut
        | Milestone::TmHeadbutt
        | Milestone::HeadbuttReady
        | Milestone::DayCare => {
            if observation.party.as_ref().is_some_and(|p| !p.is_empty()) {
                if observation.player.is_none() {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Player),
                    ));
                }
                if observation.story.is_none() {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Story),
                    ));
                }
                if observation.bag.is_none() {
                    checks.push(PreconditionCheck::fail(
                        CheckKind::StateReadable,
                        Reason::UnknownState(Field::Bag),
                    ));
                }
            }
        }
    }
}

fn resolve_hunt_target(targets: &[Target]) -> std::result::Result<hunt::Target, Reason> {
    for &target in targets {
        if let Some(hunt_target) = target.to_hunt_target() {
            return Ok(hunt_target);
        }
    }
    Err(Reason::MissingHuntTarget)
}

fn check_target(
    target: Target,
    observation: &Observation,
    losses_observed: Option<LossDelta>,
    hunt_reading: Option<Reading>,
    subject_pokemon: Option<&Pokemon>,
) -> TargetCheck {
    let lead = subject_pokemon.or_else(|| rod::lead(observation));
    match target {
        Target::NoFaints => match losses_observed {
            Some(delta) if delta.is_clean() => TargetCheck {
                target,
                met: Some(true),
                reason: None,
            },
            Some(_) => TargetCheck {
                target,
                met: Some(false),
                reason: Some(Reason::LossesObserved),
            },
            None => TargetCheck {
                target,
                met: None,
                reason: Some(Reason::UnknownState(Field::Losses)),
            },
        },
        Target::Level(level) => match lead {
            Some(mon) => {
                let met = mon.level >= level;
                TargetCheck {
                    target,
                    met: Some(met),
                    reason: (!met).then_some(Reason::TargetNotMet),
                }
            }
            None => TargetCheck {
                target,
                met: None,
                reason: Some(Reason::UnknownState(Field::Lead)),
            },
        },
        Target::Milestone(milestone) => match milestone.reached(observation) {
            Some(true) => TargetCheck {
                target,
                met: Some(true),
                reason: None,
            },
            Some(false) => TargetCheck {
                target,
                met: Some(false),
                reason: Some(Reason::TargetNotMet),
            },
            None => TargetCheck {
                target,
                met: None,
                reason: Some(Reason::UnknownState(Field::Story)),
            },
        },
        Target::Shiny => {
            let shiny = hunt_reading
                .and_then(|r| r.dvs)
                .map(|dvs| gen2_shiny(&dvs))
                .or_else(|| lead.and_then(|mon| mon.shiny));
            match shiny {
                Some(true) => TargetCheck {
                    target,
                    met: Some(true),
                    reason: None,
                },
                Some(false) => TargetCheck {
                    target,
                    met: Some(false),
                    reason: Some(Reason::TargetNotMet),
                },
                None => TargetCheck {
                    target,
                    met: None,
                    reason: Some(Reason::UnknownState(Field::Shiny)),
                },
            }
        }
        Target::Perfect => {
            let game = Game::from_id(&observation.game_id).unwrap_or(Game::Crystal);
            let wanted = search::Target::perfect(game);
            let dvs = hunt_reading
                .and_then(|r| r.dvs)
                .or_else(|| lead.map(|mon| mon.dvs));
            match dvs {
                Some(dvs) => {
                    let met = wanted.met(&dvs);
                    TargetCheck {
                        target,
                        met: Some(met),
                        reason: (!met).then_some(Reason::TargetNotMet),
                    }
                }
                None => TargetCheck {
                    target,
                    met: None,
                    reason: Some(Reason::UnknownState(Field::Lead)),
                },
            }
        }
        Target::Species(species) => {
            let found = hunt_reading
                .and_then(|r| r.species_index)
                .map(|s| s == species)
                .or_else(|| {
                    observation
                        .party
                        .as_ref()
                        .map(|party| party.iter().any(|m| m.species_index == species))
                });
            match found {
                Some(true) => TargetCheck {
                    target,
                    met: Some(true),
                    reason: None,
                },
                Some(false) => TargetCheck {
                    target,
                    met: Some(false),
                    reason: Some(Reason::TargetNotMet),
                },
                None => TargetCheck {
                    target,
                    met: None,
                    reason: Some(Reason::UnknownState(Field::Party)),
                },
            }
        }
        Target::HeldItem(item) => {
            let held = hunt_reading
                .and_then(|r| r.held_item)
                .or_else(|| lead.and_then(|mon| mon.held_item));
            match held {
                Some(found) => {
                    let met = found == item;
                    TargetCheck {
                        target,
                        met: Some(met),
                        reason: (!met).then_some(Reason::TargetNotMet),
                    }
                }
                None => TargetCheck {
                    target,
                    met: None,
                    reason: Some(Reason::UnknownState(Field::HeldItem)),
                },
            }
        }
        Target::Dvs {
            attack,
            defense,
            speed,
            special,
            shiny,
        } => {
            let wanted = search::Target {
                attack,
                defense,
                speed,
                special,
                shiny,
            };
            let dvs = hunt_reading
                .and_then(|r| r.dvs)
                .or_else(|| lead.map(|mon| mon.dvs));
            match dvs {
                Some(dvs) => {
                    let met = wanted.met(&dvs);
                    TargetCheck {
                        target,
                        met: Some(met),
                        reason: (!met).then_some(Reason::TargetNotMet),
                    }
                }
                None => TargetCheck {
                    target,
                    met: None,
                    reason: Some(Reason::UnknownState(Field::Lead)),
                },
            }
        }
    }
}

/// Verify a skill's completion on a fresh observation taken after execution.
/// Delegates to `verify_fresh_observation_from` with no pre-execution snapshot.
pub fn verify_fresh_observation(
    skill: &Skill,
    targets: &[Target],
    before_frames: u64,
    after_frames: u64,
    after: &Observation,
    losses_observed: Option<LossDelta>,
    save_confirmed: Option<bool>,
) -> Verification {
    verify_fresh_observation_from(
        skill,
        targets,
        before_frames,
        after_frames,
        None,
        after,
        losses_observed,
        save_confirmed,
    )
}

/// Verify a skill's completion using both the pre-execution snapshot (when
/// available, required for `Skill::Catch` party-growth verification) and the
/// fresh post-execution observation.
#[allow(clippy::too_many_arguments)]
pub fn verify_fresh_observation_from(
    skill: &Skill,
    targets: &[Target],
    before_frames: u64,
    after_frames: u64,
    before: Option<&Observation>,
    after: &Observation,
    losses_observed: Option<LossDelta>,
    save_confirmed: Option<bool>,
) -> Verification {
    let fresh_after_execution = after_frames > before_frames;
    let mut subject_pokemon = None;
    let mut hunt_reading = None;

    let (post_ok, post_reason) = match skill {
        Skill::FindStarter { starter } => {
            let first = after.party.as_ref().and_then(|p| p.first());
            subject_pokemon = first;
            match first {
                Some(mon) if mon.species_index == starter.species() => (Some(true), None),
                Some(_) => (Some(false), Some(Reason::TargetNotMet)),
                None => (None, Some(Reason::UnknownState(Field::Party))),
            }
        }
        Skill::StoryTo { milestone, .. } => match milestone.reached(after) {
            Some(true) => (Some(true), None),
            Some(false) => (Some(false), Some(Reason::TargetNotMet)),
            None => (None, Some(Reason::UnknownState(Field::Story))),
        },
        Skill::Travel { destination } => match after.location.as_ref() {
            Some(loc) => match loc.map.as_deref() {
                Some(map) if map == destination => (Some(true), None),
                Some(_) => (Some(false), Some(Reason::WrongMap)),
                None => (None, Some(Reason::UnknownState(Field::MapKey))),
            },
            None => (None, Some(Reason::UnknownState(Field::Location))),
        },
        Skill::Heal => match all_full_hp(after) {
            Some(true) => (Some(true), None),
            Some(false) => (Some(false), Some(Reason::PartyHurt)),
            None => (None, Some(Reason::UnknownState(Field::Party))),
        },
        Skill::Train { target_level } => match rod::lead_level(after) {
            Some(level) if level >= *target_level => (Some(true), None),
            Some(_) => (Some(false), Some(Reason::TargetNotMet)),
            None => (None, Some(Reason::UnknownState(Field::Lead))),
        },
        Skill::BeatGym { gym } => match gym.has_badge(after) {
            Some(true) => (Some(true), None),
            Some(false) => {
                let reason = if losses_observed.is_some_and(|l| !l.is_clean()) {
                    Reason::LossesObserved
                } else {
                    Reason::TargetNotMet
                };
                (Some(false), Some(reason))
            }
            None => (None, Some(Reason::UnknownState(Field::Badges))),
        },
        Skill::Hunt { method } => match method {
            HuntMethod::OddEgg => {
                let egg = after.party.as_ref().and_then(|p| p.last());
                subject_pokemon = egg;
                if let Some(egg) = egg
                    && egg.egg
                {
                    hunt_reading = Some(Reading {
                        species_index: Some(egg.species_index),
                        dvs: Some(egg.dvs),
                        held_item: None,
                    });
                    (Some(true), None)
                } else {
                    (Some(false), Some(Reason::TargetNotMet))
                }
            }
            _ => match after.battle.as_ref() {
                Some(battle) if battle.kind == BattleKind::Wild => {
                    hunt_reading = Some(hunt::reading_of(&battle.opponent));
                    subject_pokemon = Some(&battle.opponent);
                    (Some(true), None)
                }
                _ => (Some(false), Some(Reason::NoBattleOpen)),
            },
        },
        Skill::Catch => {
            if after.scene != Scene::Overworld {
                (Some(false), Some(Reason::WrongScene))
            } else if let (Some(before_party), Some(after_party)) =
                (before.and_then(|o| o.party.as_ref()), after.party.as_ref())
            {
                let expected = before
                    .and_then(|o| o.battle.as_ref())
                    .map(|b| (b.opponent.species_index, b.opponent.dvs));
                let grew_by_one = after_party.len() == before_party.len() + 1;
                let matched = after_party.last().is_some_and(|last| {
                    expected.is_none_or(|(species, dvs)| {
                        last.species_index == species && last.dvs == dvs
                    })
                });
                if grew_by_one && matched {
                    subject_pokemon = after_party.last();
                    (Some(true), None)
                } else {
                    (Some(false), Some(Reason::TargetNotMet))
                }
            } else {
                (None, Some(Reason::UnknownState(Field::Party)))
            }
        }
        Skill::AnswerMove { move_id } => {
            if *move_id == 0 {
                if !is_move_prompt(after) {
                    (Some(true), None)
                } else {
                    (Some(false), Some(Reason::TargetNotMet))
                }
            } else {
                match tree::knows(after, *move_id) {
                    Some(true) => (Some(true), None),
                    Some(false) => (Some(false), Some(Reason::TargetNotMet)),
                    None => (None, Some(Reason::UnknownState(Field::Party))),
                }
            }
        }
        Skill::Save => match (after.scene == Scene::Overworld, save_confirmed) {
            (true, Some(true)) => (Some(true), None),
            (true, Some(false) | None) => (Some(false), Some(Reason::SaveNotPublished)),
            (false, _) => (Some(false), Some(Reason::WrongScene)),
        },
        Skill::HandBack { reason } => (Some(false), Some(reason.clone())),
    };

    let target_checks: Vec<TargetCheck> = targets
        .iter()
        .map(|&target| {
            check_target(
                target,
                after,
                losses_observed,
                hunt_reading,
                subject_pokemon,
            )
        })
        .collect();

    let (verified, reason) = if !fresh_after_execution {
        (false, Some(Reason::FrameNotAdvanced))
    } else if post_ok != Some(true) {
        (false, post_reason)
    } else if let Some(failed) = target_checks.iter().find(|check| check.met != Some(true)) {
        (false, failed.reason.clone().or(Some(Reason::TargetNotMet)))
    } else {
        (true, None)
    };

    Verification {
        verified,
        frame: after.frame,
        fresh_after_execution,
        target_checks,
        reason,
    }
}

/// Enumerate ONLY skills whose preconditions hold right now.
/// Unknown fields never authorize an action.
pub fn available_skills(observation: &Observation, memory: &Memory) -> Vec<OfferedSkill> {
    let context = SkillContext::from_memory(memory.clone(), observation);
    let goal = default_goal_for(observation, memory);
    available_skills_with(observation, &context, Some(goal))
}

/// Enumerate only legal offered skills using the supplied `context` and `goal`.
pub fn available_skills_with(
    observation: &Observation,
    context: &SkillContext,
    goal: Option<Milestone>,
) -> Vec<OfferedSkill> {
    inspect_skills(observation, context, goal).offered
}

fn default_goal_for(observation: &Observation, memory: &Memory) -> Milestone {
    if memory.stage() >= Stage::DayCare
        || observation
            .location
            .as_ref()
            .and_then(|l| l.map.as_deref())
            .is_some_and(|m| matches!(m, "ROUTE_34_ILEX_FOREST_GATE" | "ROUTE_34" | "DAY_CARE"))
    {
        Milestone::DayCare
    } else if memory.stage() >= Stage::Headbutt
        || rod::has_rod(observation) == Some(true)
        || observation
            .player
            .as_ref()
            .is_some_and(|p| p.badges & ZEPHYR_BADGE != 0)
    {
        Milestone::HeadbuttReady
    } else {
        Milestone::OldRodReady
    }
}

/// Build the full skill menu: legal offered options (2 to 8 when available)
/// plus unavailable candidates with concrete refusal reasons.
pub fn inspect_skills(
    observation: &Observation,
    context: &SkillContext,
    goal: Option<Milestone>,
) -> SkillMenu {
    let goal = goal.unwrap_or_else(|| default_goal_for(observation, &context.memory));
    let mut candidates: Vec<(Skill, Vec<Target>, String, CostEstimate, Risk)> = Vec::new();

    if is_wild_shiny(observation) {
        candidates.push((
            Skill::HandBack {
                reason: Reason::ShinyEncountered,
            },
            Vec::new(),
            "Wild shiny encountered; hold the battle open for the player.".to_owned(),
            CostEstimate {
                frames_estimate: Some(0),
                label: "0 frames".to_owned(),
            },
            Risk::Low,
        ));
    }

    // Story progress along the existing Crystal road.
    candidates.push((
        Skill::StoryTo {
            milestone: goal,
            starter: context.starter,
        },
        Vec::new(),
        format!("Advance Crystal Episode 1 road toward {goal}."),
        CostEstimate {
            frames_estimate: None,
            label: "unknown".to_owned(),
        },
        Risk::Medium,
    ));

    // Healing at the local Pokemon Center.
    candidates.push((
        Skill::Heal,
        Vec::new(),
        "Restore party HP and PP and update the blackout return Center.".to_owned(),
        CostEstimate {
            frames_estimate: Some(2_500),
            label: "~2,500 frames (estimate)".to_owned(),
        },
        Risk::Low,
    ));

    // Training on grass when present.
    let target_level = next_training_level(observation, context);
    candidates.push((
        Skill::Train { target_level },
        vec![Target::Level(target_level)],
        format!("Train the lead Pokemon to level {target_level} in nearby grass."),
        CostEstimate {
            frames_estimate: None,
            label: "unknown".to_owned(),
        },
        Risk::Medium,
    ));

    // Gym challenges.
    candidates.push((
        Skill::BeatGym { gym: Gym::Violet },
        vec![Target::Milestone(Milestone::ZephyrBadge)],
        "Challenge Falkner for the Zephyr Badge.".to_owned(),
        CostEstimate {
            frames_estimate: Some(15_000),
            label: "~15,000 frames (estimate)".to_owned(),
        },
        Risk::High,
    ));
    candidates.push((
        Skill::BeatGym { gym: Gym::Azalea },
        vec![Target::Milestone(Milestone::HiveBadge)],
        "Challenge Bugsy for the Hive Badge.".to_owned(),
        CostEstimate {
            frames_estimate: Some(20_000),
            label: "~20,000 frames (estimate)".to_owned(),
        },
        Risk::High,
    ));

    // Adjacent Episode 1 travel steps.
    if let Some(current_map) = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
    {
        for next in adjacent_open_maps(current_map, observation) {
            candidates.push((
                Skill::Travel {
                    destination: next.to_owned(),
                },
                Vec::new(),
                format!("Travel from {current_map} to {next}."),
                CostEstimate {
                    frames_estimate: Some(2_000),
                    label: "~2,000 frames (estimate)".to_owned(),
                },
                Risk::Low,
            ));
        }
    }

    // Wild grass / fishing / headbutt / Odd Egg hunts.
    if let Some(map) = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
        && static_crystal_map(map).is_some()
    {
        if grass_visible(observation) {
            candidates.push((
                Skill::Hunt {
                    method: HuntMethod::WildGrass {
                        map: map.to_owned(),
                    },
                },
                vec![Target::Shiny],
                format!("Hunt wild grass encounters on {map} for a shiny."),
                CostEstimate {
                    frames_estimate: None,
                    label: "unknown".to_owned(),
                },
                Risk::Unknown,
            ));
        }
        if observation.ahead() == Some(AREA_WATER)
            && observation.registered_item == Some(rod::OLD_ROD)
        {
            candidates.push((
                Skill::Hunt {
                    method: HuntMethod::Fishing {
                        map: map.to_owned(),
                    },
                },
                vec![Target::Shiny],
                format!("Fish with the Old Rod on {map} for a shiny."),
                CostEstimate {
                    frames_estimate: None,
                    label: "unknown".to_owned(),
                },
                Risk::Unknown,
            ));
        }
        if observation.ahead() == Some(AREA_HEADBUTT_TREE)
            && tree::knows(observation, tree::HEADBUTT) == Some(true)
        {
            candidates.push((
                Skill::Hunt {
                    method: HuntMethod::Headbutt {
                        map: map.to_owned(),
                    },
                },
                vec![Target::Shiny],
                format!("Headbutt trees on {map} for a shiny."),
                CostEstimate {
                    frames_estimate: None,
                    label: "unknown".to_owned(),
                },
                Risk::Unknown,
            ));
        }
    }
    if egg::faces_the_man(observation) {
        candidates.push((
            Skill::Hunt {
                method: HuntMethod::OddEgg,
            },
            vec![Target::Shiny],
            "Hunt the Odd Egg for a shiny.".to_owned(),
            CostEstimate {
                frames_estimate: None,
                label: "unknown".to_owned(),
            },
            Risk::Low,
        ));
    }

    // Starter hunt when party is known empty.
    if observation.party.as_ref().is_some_and(Vec::is_empty) {
        candidates.push((
            Skill::FindStarter {
                starter: context.starter,
            },
            vec![Target::Perfect],
            "Search for a perfect starter from Elm.".to_owned(),
            CostEstimate {
                frames_estimate: None,
                label: "unknown".to_owned(),
            },
            Risk::Low,
        ));
    }

    // Catching, move prompt response, saving, and handback.
    candidates.push((
        Skill::Catch,
        Vec::new(),
        "Throw a ball at the open wild Pokemon.".to_owned(),
        CostEstimate {
            frames_estimate: Some(1_500),
            label: "~1,500 frames (estimate)".to_owned(),
        },
        Risk::Medium,
    ));
    if is_move_prompt(observation) {
        candidates.push((
            Skill::AnswerMove { move_id: 0 },
            Vec::new(),
            "Decline learning the offered move and keep current moves.".to_owned(),
            CostEstimate {
                frames_estimate: Some(300),
                label: "~300 frames (estimate)".to_owned(),
            },
            Risk::Low,
        ));
    }
    candidates.push((
        Skill::Save,
        Vec::new(),
        "Save progress in game and confirm a new published revision.".to_owned(),
        CostEstimate {
            frames_estimate: Some(900),
            label: "~900 frames (estimate)".to_owned(),
        },
        Risk::Low,
    ));
    candidates.push((
        Skill::HandBack {
            reason: Reason::PlayerTakeover,
        },
        Vec::new(),
        "Return controller ownership to the player.".to_owned(),
        CostEstimate {
            frames_estimate: Some(0),
            label: "0 frames".to_owned(),
        },
        Risk::Low,
    ));

    let mut offered = Vec::new();
    let mut unavailable = Vec::new();
    for (skill, targets, why_now, cost, risk) in candidates {
        let checks = evaluate_preconditions(&skill, &targets, observation, context);
        if let Some(reason) = first_failure(&checks) {
            let failed_checks = checks.into_iter().filter(|c| !c.passed).collect();
            unavailable.push(UnavailableSkill {
                skill,
                targets,
                reason,
                failed_checks,
            });
        } else {
            offered.push(OfferedSkill {
                skill,
                targets,
                why_now,
                cost,
                risk,
                is_default: false,
            });
        }
    }

    // Mark the scripted default before trimming to MAX_OFFERED so the default
    // is always retained in the menu.
    if let Some(default_choice) = choose_skill_with(goal, observation, context, &offered)
        && let Some(pos) = offered.iter().position(|opt| {
            opt.skill == default_choice.skill && opt.targets == default_choice.targets
        })
    {
        offered[pos].is_default = true;
        if pos >= MAX_OFFERED {
            let default_opt = offered.remove(pos);
            offered.insert(0, default_opt);
        }
    }
    offered.truncate(MAX_OFFERED);

    SkillMenu {
        offered,
        unavailable,
    }
}

fn next_training_level(observation: &Observation, context: &SkillContext) -> u8 {
    let lead_level = rod::lead_level(observation).unwrap_or(1);
    let has_zephyr = observation
        .player
        .as_ref()
        .is_some_and(|p| p.badges & ZEPHYR_BADGE != 0);
    if !has_zephyr {
        effective_falkner_level(&context.memory, &context.settings)
            .max(lead_level.saturating_add(1))
    } else if context.memory.tree_train_to() > lead_level {
        context.memory.tree_train_to()
    } else {
        lead_level.saturating_add(1).min(100)
    }
}

/// Deterministic scripted chooser among already-offered legal skills.
pub fn choose_skill(
    goal: Milestone,
    observation: &Observation,
    memory: &Memory,
    offered: &[OfferedSkill],
) -> Option<SkillChoice> {
    let context = SkillContext::from_memory(memory.clone(), observation);
    choose_skill_with(goal, observation, &context, offered)
}

/// Deterministic scripted chooser with explicit run context.
pub fn choose_skill_with(
    goal: Milestone,
    observation: &Observation,
    context: &SkillContext,
    offered: &[OfferedSkill],
) -> Option<SkillChoice> {
    if offered.is_empty() {
        return None;
    }
    let pick = |predicate: &dyn Fn(&OfferedSkill) -> bool, rationale: &str| {
        offered
            .iter()
            .find(|opt| predicate(opt))
            .map(|opt| SkillChoice {
                skill: opt.skill.clone(),
                targets: opt.targets.clone(),
                chooser: Chooser::Script,
                rationale: rationale.to_owned(),
            })
    };

    // 1. Hold any wild shiny encounter immediately.
    if is_wild_shiny(observation)
        && let Some(choice) = pick(
            &|opt| {
                matches!(
                    opt.skill,
                    Skill::HandBack {
                        reason: Reason::ShinyEncountered
                    }
                )
            },
            "Wild shiny encountered; hand back without acting.",
        )
    {
        return Some(choice);
    }

    // 2. If the requested goal is already met, hand back cleanly.
    if goal.reached(observation) == Some(true) {
        return pick(
            &|opt| matches!(opt.skill, Skill::HandBack { .. }),
            "Goal already reached on the current observation.",
        );
    }

    // 3. Respect an explicit move prompt rather than advancing blind.
    if is_move_prompt(observation)
        && let Some(choice) = pick(
            &|opt| matches!(opt.skill, Skill::AnswerMove { .. }),
            "Move prompt is open; answer it explicitly.",
        )
    {
        return Some(choice);
    }

    // 4. Heal when worn or hurt at a town/Center, or when not yet checked in.
    if let Some(map) = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
    {
        let needs_check_in =
            heal_town_or_center(observation).is_some() && !center_checked_in(map, &context.memory);
        let hurt_or_worn =
            all_full_hp(observation) == Some(false) || rod::worn(observation, &context.settings);
        if (needs_check_in || (hurt_or_worn && heal_town_or_center(observation).is_some()))
            && let Some(choice) = pick(
                &|opt| matches!(opt.skill, Skill::Heal),
                "Heal the party and register the local Pokemon Center.",
            )
        {
            return Some(choice);
        }

        // 5. Before Falkner: train on Route 31 or challenge Violet Gym when ready.
        let has_zephyr = observation
            .player
            .as_ref()
            .map(|p| p.badges & ZEPHYR_BADGE != 0);
        if has_zephyr == Some(false) {
            let falkner_level = effective_falkner_level(&context.memory, &context.settings);
            let lead_level = rod::lead_level(observation);
            if let Some(level) = lead_level {
                if level < falkner_level {
                    if let Some(choice) = pick(
                        &|opt| matches!(opt.skill, Skill::Train { .. }),
                        "Lead is below the Falkner target level; train in grass.",
                    ) {
                        return Some(choice);
                    }
                    if map == "VIOLET_CITY"
                        && context.memory.rod_healed()
                        && let Some(choice) = pick(
                            &|opt| matches!(&opt.skill, Skill::Travel { destination } if destination == "ROUTE_31_VIOLET_GATE"),
                            "Head back toward Route 31 grass to train for Falkner.",
                        )
                    {
                        return Some(choice);
                    }
                } else if (map == "VIOLET_CITY" || map == "VIOLET_GYM")
                    && context.memory.rod_healed()
                    && let Some(choice) = pick(
                        &|opt| matches!(opt.skill, Skill::BeatGym { gym: Gym::Violet }),
                        "Lead is at or above the Falkner target level; challenge Violet Gym.",
                    )
                {
                    return Some(choice);
                }
            }
        }

        // 6. After Slowpoke Well and before Bugsy: challenge Azalea Gym when ready.
        let has_hive = observation
            .player
            .as_ref()
            .map(|p| p.badges & HIVE_BADGE != 0);
        let cleared_well = observation.story.is_some_and(|s| s.cleared_slowpoke_well);
        if has_hive == Some(false)
            && cleared_well
            && context.memory.tree_healed()
            && !rod::worn(observation, &context.settings)
            && (map == "AZALEA_TOWN" || map == "AZALEA_GYM")
            && let Some(choice) = pick(
                &|opt| matches!(opt.skill, Skill::BeatGym { gym: Gym::Azalea }),
                "Slowpoke Well is cleared and lead is fit; challenge Azalea Gym.",
            )
        {
            return Some(choice);
        }
    }

    // 7. Otherwise advance the Episode 1 story road toward the goal.
    if let Some(choice) = pick(
        &|opt| matches!(&opt.skill, Skill::StoryTo { milestone, .. } if *milestone == goal),
        "Advance the Crystal road toward the active goal.",
    ) {
        return Some(choice);
    }

    // 8. Final safe fallback: pick the first non-handback option, else handback.
    pick(
        &|opt| !matches!(opt.skill, Skill::HandBack { .. }),
        "Select the first legal available skill.",
    )
    .or_else(|| {
        pick(
            &|opt| matches!(opt.skill, Skill::HandBack { .. }),
            "No active skill is legal; hand back control.",
        )
    })
}

/// Accept a caller/model reply only if it matches an offered legal option;
/// otherwise fall back to the deterministic scripted default.
pub fn choose_skill_or_default(
    goal: Milestone,
    observation: &Observation,
    memory: &Memory,
    offered: &[OfferedSkill],
    reply: Option<&SkillChoice>,
) -> Option<SkillChoice> {
    if let Some(proposed) = reply
        && offered
            .iter()
            .any(|opt| opt.skill == proposed.skill && opt.targets == proposed.targets)
    {
        return Some(proposed.clone());
    }
    let mut fallback = choose_skill(goal, observation, memory, offered)?;
    if reply.is_some() {
        fallback.chooser = Chooser::DefaultFallback;
    }
    Some(fallback)
}

/// Narrow helpers reading and updating private `rod::Road` / `tree::Road`
/// fields via `Memory`'s serde schema without modifying `src/road.rs`,
/// `src/rod.rs`, or `src/tree.rs`.
trait MemoryExt {
    fn rod_healed(&self) -> bool;
    fn rod_losses(&self) -> u8;
    fn rod_lost_at(&self) -> u8;
    fn tree_checked_in(&self) -> bool;
    fn tree_healed(&self) -> bool;
    fn tree_train_to(&self) -> u8;
    fn note_rod_loss(&mut self, after: &Observation) -> Result<()>;
}

impl MemoryExt for Memory {
    fn rod_healed(&self) -> bool {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("rod")?.get("healed")?.as_bool())
            .unwrap_or(false)
    }

    fn rod_losses(&self) -> u8 {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("rod")?.get("losses")?.as_u64())
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(0)
    }

    fn rod_lost_at(&self) -> u8 {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("rod")?.get("lost_at")?.as_u64())
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(0)
    }

    fn tree_checked_in(&self) -> bool {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("tree")?.get("checked_in")?.as_bool())
            .unwrap_or(false)
    }

    fn tree_healed(&self) -> bool {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("tree")?.get("healed")?.as_bool())
            .unwrap_or(false)
    }

    fn tree_train_to(&self) -> u8 {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| v.get("tree")?.get("train_to")?.as_u64())
            .and_then(|n| u8::try_from(n).ok())
            .unwrap_or(0)
    }

    fn note_rod_loss(&mut self, after: &Observation) -> Result<()> {
        const GYM_TRIES: u8 = 5;
        let mut value = serde_json::to_value(&*self)?;
        let losses = value["rod"]["losses"].as_u64().unwrap_or(0) as u8 + 1;
        let prev_lost_at = value["rod"]["lost_at"].as_u64().unwrap_or(0) as u8;
        let lost_at = prev_lost_at.max(rod::lead_level(after).unwrap_or(0));
        value["rod"]["losses"] = serde_json::Value::from(losses);
        value["rod"]["lost_at"] = serde_json::Value::from(lost_at);
        *self = serde_json::from_value(value)?;
        if losses > GYM_TRIES {
            return Err(format!("The gym was lost {losses} times. The road stops here.").into());
        }
        Ok(())
    }
}

/// Driver wrapper that enforces a frame budget without altering default inputs.
struct Budgeted<'a, D> {
    inner: &'a mut D,
    deadline: u64,
}

impl<'a, D: Driver> Budgeted<'a, D> {
    fn new(inner: &'a mut D, budget: u64) -> Self {
        let deadline = inner.frames().saturating_add(budget);
        Self { inner, deadline }
    }
}

impl<D: Driver> Driver for Budgeted<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let step_frames: u64 = segments.iter().map(|s| u64::from(s.frames)).sum();
        if step_frames > 0 && self.inner.frames().saturating_add(step_frames) > self.deadline {
            return Err("Frame budget exceeded".into());
        }
        self.inner.run(segments)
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

fn looks_like_worker_crash(message: &str) -> bool {
    message.starts_with("The game worker ended ")
        || message.starts_with("The game worker closed its output ")
        || message == "Worker input is closed"
        || message == "Worker output is closed"
}

fn classify_error(message: &str, alive: Option<bool>) -> SkillOutcome {
    if alive == Some(false) || looks_like_worker_crash(message) {
        return SkillOutcome::WorkerCrashed(message.to_owned());
    }
    let lower = message.to_ascii_lowercase();
    if lower.contains("shiny wild pokemon") {
        SkillOutcome::HandedBack(Reason::ShinyEncountered)
    } else if lower.contains("frame budget")
        || lower.contains("did not end within")
        || lower.contains("did not finish")
    {
        SkillOutcome::BudgetSpent
    } else if lower.contains("already past") {
        SkillOutcome::Blocked(Reason::AlreadyPastStop)
    } else if lower.contains("gained no experience") {
        SkillOutcome::Blocked(Reason::Stalled)
    } else if (lower.contains("lost ") || lower.contains("blacked out ")) && lower.contains("times")
    {
        SkillOutcome::Blocked(Reason::MaxRetriesReached)
    } else if lower.contains("no grass to train") {
        SkillOutcome::Blocked(Reason::NoGrassToTrain)
    } else if lower.contains("does not know this map") {
        SkillOutcome::Blocked(Reason::WrongMap)
    } else {
        SkillOutcome::NotDone
    }
}

fn fresh_sample(driver: &mut impl Driver) -> Result<Observation> {
    driver.run(&[Segment { keys: 0, frames: 2 }])
}

fn run_story_milestone<D: Driver>(
    driver: &mut D,
    milestone: Milestone,
    starter: CrystalStarter,
    context: &mut SkillContext,
) -> Result<Went> {
    let mut trip = Trip::resume(context.settings, context.memory.clone());
    let result = match milestone {
        Milestone::Starter | Milestone::Route29Grass => {
            search::reach_route_29_with(driver, starter, &mut trip)
        }
        Milestone::MysteryEgg => errand::fetch_poke_balls_with(driver, &mut trip),
        Milestone::PokeBalls => {
            errand::reach_route_29_with_poke_balls_with(driver, starter, &mut trip)
        }
        Milestone::OldRod => rod::fetch_old_rod_with(driver, &mut trip),
        Milestone::OldRodReady | Milestone::ZephyrBadge | Milestone::TogepiEgg => {
            let mut stopped = None;
            let went = match milestone {
                Milestone::ZephyrBadge | Milestone::TogepiEgg => {
                    let mut trip_watch = Trip::resume(context.settings, context.memory.clone())
                        .on_hop(move |_: &mut D, hop| {
                            if milestone.reached(hop.observation) == Some(true) {
                                Ok(Next::Stop)
                            } else {
                                Ok(Next::GoOn)
                            }
                        });
                    let res = rod::reach_route_32_with_rod_with(driver, starter, &mut trip_watch);
                    stopped = Some(trip_watch.memory.clone());
                    res
                }
                _ => rod::reach_route_32_with_rod_with(driver, starter, &mut trip),
            };
            if let Some(mem) = stopped {
                context.memory = mem;
                return went;
            }
            went
        }
        Milestone::ClearedSlowpokeWell
        | Milestone::HiveBadge
        | Milestone::HerdedFarfetchd
        | Milestone::HmCut
        | Milestone::KnowsCut
        | Milestone::TmHeadbutt => {
            let mut trip_watch = Trip::resume(context.settings, context.memory.clone()).on_hop(
                move |_: &mut D, hop| {
                    if milestone.reached(hop.observation) == Some(true) {
                        Ok(Next::Stop)
                    } else {
                        Ok(Next::GoOn)
                    }
                },
            );
            let res = tree::reach_ilex_forest_with_headbutt_with(driver, starter, &mut trip_watch);
            context.memory = trip_watch.memory.clone();
            return res;
        }
        Milestone::HeadbuttReady => {
            tree::reach_ilex_forest_with_headbutt_with(driver, starter, &mut trip)
        }
        Milestone::DayCare => egg::reach_day_care_with(driver, starter, &mut trip),
    };
    context.memory = trip.memory;
    result
}

fn run_travel(
    driver: &mut impl Driver,
    destination: &str,
    observation: &Observation,
    settings: &Settings,
) -> Result<()> {
    let from = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
        .ok_or("Location was not read before travel")?;
    let route = plan_episode_travel(from, destination, observation)
        .map_err(|reason| format!("No route from {from} to {destination}: {reason}"))?;
    let mut careful = Careful::new(driver, settings);
    for edge in route {
        let map_key = rod::key(edge.from)?;
        let after = match edge.action {
            HopAction::Edge(keys) => leg(&mut careful, map_key, Goal::Edge(keys), &[])?,
            HopAction::Door { tile, keys } => tree::exit(&mut careful, map_key, tile, keys)?,
        };
        if after.scene != Scene::Overworld {
            clear(&mut careful, SCENE_BUDGET)?;
        }
    }
    Ok(())
}

fn run_heal(
    driver: &mut impl Driver,
    observation: &Observation,
    context: &mut SkillContext,
) -> Result<()> {
    let map = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
        .ok_or("Location was not read before heal")?;
    let center_name = match map {
        "VIOLET_POKECENTER_1F" | "VIOLET_CITY" => "VIOLET_POKECENTER_1F",
        "ROUTE_32_POKECENTER_1F" | "ROUTE_32" => "ROUTE_32_POKECENTER_1F",
        "AZALEA_POKECENTER_1F" | "AZALEA_TOWN" => "AZALEA_POKECENTER_1F",
        _ => return Err(format!("No supported Pokemon Center reachable from {map}").into()),
    };
    if !is_center_map(map) {
        run_travel(driver, center_name, observation, &context.settings)?;
    }
    let center_key = rod::key(center_name)?;
    let mut careful = Careful::new(driver, &context.settings);
    rod::heal(&mut careful, center_key)?;
    mark_center_healed(center_name, &mut context.memory);
    Ok(())
}

fn mark_center_healed(center_name: &str, memory: &mut Memory) {
    let Ok(mut value) = serde_json::to_value(&*memory) else {
        return;
    };
    match center_name {
        "VIOLET_POKECENTER_1F" => {
            value["rod"]["healed"] = serde_json::Value::Bool(true);
        }
        "ROUTE_32_POKECENTER_1F" => {
            value["tree"]["checked_in"] = serde_json::Value::Bool(true);
        }
        "AZALEA_POKECENTER_1F" => {
            value["tree"]["checked_in"] = serde_json::Value::Bool(true);
            value["tree"]["healed"] = serde_json::Value::Bool(true);
        }
        _ => return,
    }
    if let Ok(updated) = serde_json::from_value(value) {
        *memory = updated;
    }
}

fn run_train(
    driver: &mut impl Driver,
    target_level: u8,
    observation: Observation,
    settings: &Settings,
) -> Result<()> {
    let map_key = walk::map_key(&observation).ok_or("Map key was not read before training")?;
    let mut careful = Careful::new(driver, settings);
    rod::train(&mut careful, map_key, observation, |now| {
        rod::lead_level(now).is_some_and(|level| level < target_level) && !rod::worn(now, settings)
    })?;
    Ok(())
}

fn run_beat_gym(
    driver: &mut impl Driver,
    gym: Gym,
    observation: &Observation,
    context: &mut SkillContext,
) -> Result<()> {
    let map = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
        .ok_or("Location was not read before gym")?;
    if map != gym.gym_map() {
        run_travel(driver, gym.gym_map(), observation, &context.settings)?;
    }
    let gym_key = rod::key(gym.gym_map())?;
    let mut careful = Careful::new(driver, &context.settings);
    let after = match gym {
        Gym::Violet => rod::talk(&mut careful, gym_key, (5, 2), UP, &[])?,
        Gym::Azalea => {
            let mut last = None;
            let mut result = None;
            for (tile, toward) in [
                ((5, 8), UP),
                ((6, 7), LEFT),
                ((4, 7), RIGHT),
                ((5, 6), DOWN),
            ] {
                match rod::talk(&mut careful, gym_key, tile, toward, &[]) {
                    Ok(obs) => {
                        result = Some(obs);
                        break;
                    }
                    Err(err) => last = Some(err),
                }
            }
            match result {
                Some(obs) => obs,
                None => return Err(last.unwrap_or_else(|| "Could not reach Bugsy".into())),
            }
        }
    };
    if walk::map_key(&after) != Some(gym_key)
        && gym.has_badge(&after) == Some(false)
        && gym == Gym::Violet
    {
        context.memory.note_rod_loss(&after)?;
    }
    Ok(())
}

fn run_answer_move(
    driver: &mut impl Driver,
    move_id: u8,
    observation: &Observation,
    budget: u64,
) -> Result<()> {
    let limit = driver.frames().saturating_add(budget);
    let mut now = observation.clone();
    for _ in 0..120 {
        if driver.frames() >= limit {
            return Err("Frame budget exceeded".into());
        }
        if !is_move_prompt(&now) {
            return Ok(());
        }
        if move_id == 0 {
            let yes_stop = now
                .menu
                .as_ref()
                .is_some_and(|m| m.cursor_line.contains("▶YES"))
                && shows_text(&now, "stop learning");
            let keys = if yes_stop { A } else { B };
            now = driver.run(&errand::press(keys))?;
        } else {
            let yes = now
                .menu
                .as_ref()
                .is_some_and(|m| m.cursor_line.contains("▶YES"));
            if shows_text(&now, "which move")
                && let Some(slot) = weakest_non_hm_slot(&now)
                && let Some(menu) = now.menu.as_ref()
            {
                let current = usize::from(menu.current_item).saturating_sub(1);
                let keys = match current.cmp(&slot) {
                    std::cmp::Ordering::Less => DOWN,
                    std::cmp::Ordering::Greater => UP,
                    std::cmp::Ordering::Equal => A,
                };
                now = driver.run(&errand::press(keys))?;
            } else if yes && shows_text(&now, "learn") {
                now = driver.run(&errand::press(A))?;
            } else {
                now = driver.run(&errand::press(B))?;
            }
        }
    }
    Err("Move prompt did not finish".into())
}

fn weakest_non_hm_slot(observation: &Observation) -> Option<usize> {
    let lead = rod::lead(observation)?;
    let mut powers = Vec::new();
    for (slot, &id) in lead.moves.ids.iter().enumerate() {
        if id != 0 && !HM_MOVES.contains(&id) {
            powers.push((game::move_data(Game::Crystal, id)?.power, slot));
        }
    }
    powers.into_iter().min().map(|(_, slot)| slot)
}

#[derive(Default)]
struct ExecHooks<'a> {
    search_driver: Option<&'a mut dyn SearchHost>,
    losses_fn: Option<&'a dyn Fn() -> Option<Losses>>,
    flush_fn: Option<&'a mut dyn FnMut() -> Result<u64>>,
    defer_finalize: bool,
}

struct PendingVerification {
    before: Observation,
    after: Observation,
    exec_start_frames: u64,
    save_confirmed: Option<bool>,
}

struct PendingExecution {
    report: SkillReport,
    verify: Option<PendingVerification>,
}

fn finalize_pending(
    mut pending: PendingExecution,
    after_frames: u64,
    alive: Option<bool>,
    losses_observed: Option<LossDelta>,
    losses_after: Option<Losses>,
    context: &mut SkillContext,
) -> SkillReport {
    if losses_after.is_some() {
        context.losses = losses_after;
    }
    if losses_observed.is_some() {
        pending.report.losses_observed = losses_observed;
    }
    if alive == Some(false) && !pending.report.outcome.is_crash() {
        let message = pending
            .report
            .detail
            .clone()
            .unwrap_or_else(|| "worker stopped responding".to_owned());
        pending.report.outcome = SkillOutcome::WorkerCrashed(message);
        pending.report.verification = None;
    } else if let Some(v) = pending.verify {
        let verification = verify_fresh_observation_from(
            &pending.report.skill,
            &pending.report.targets,
            v.exec_start_frames,
            after_frames,
            Some(&v.before),
            &v.after,
            losses_observed,
            v.save_confirmed,
        );
        let outcome = if verification.verified {
            SkillOutcome::Done
        } else if verification.reason == Some(Reason::SaveNotPublished) {
            SkillOutcome::Blocked(Reason::SaveNotPublished)
        } else if let Some(Reason::UnknownState(field)) = verification.reason.clone() {
            SkillOutcome::Blocked(Reason::UnknownState(field))
        } else {
            SkillOutcome::NotDone
        };
        pending.report.detail = verification.reason.as_ref().map(ToString::to_string);
        pending.report.verification = Some(verification);
        pending.report.outcome = outcome;
    }
    context.note_result(&pending.report);
    pending.report
}

fn execute_with_hooks(
    driver: &mut impl Driver,
    hooks: ExecHooks<'_>,
    skill: &Skill,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
) -> PendingExecution {
    let ExecHooks {
        search_driver,
        losses_fn,
        flush_fn,
        defer_finalize,
    } = hooks;
    let start_frames = driver.frames();
    let losses_before = losses_fn
        .and_then(|f| f())
        .or_else(|| context.losses.clone());
    context.search_driver_available = search_driver.is_some();

    let finish = |report: SkillReport,
                  verify: Option<PendingVerification>,
                  ctx: &mut SkillContext,
                  after_frames: u64,
                  losses_after: Option<Losses>| {
        let pending = PendingExecution { report, verify };
        if defer_finalize {
            pending
        } else {
            let delta = LossDelta::diff(losses_before.as_ref(), losses_after.as_ref());
            let finalized = finalize_pending(pending, after_frames, None, delta, losses_after, ctx);
            PendingExecution {
                report: finalized,
                verify: None,
            }
        }
    };

    if let Skill::HandBack { reason } = skill {
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome: SkillOutcome::HandedBack(reason.clone()),
            preconditions: vec![PreconditionCheck::pass(CheckKind::SceneValid)],
            verification: None,
            frames_spent: 0,
            losses_observed: Some(LossDelta::default()),
            detail: Some(reason.to_string()),
        };
        return finish(report, None, context, start_frames, losses_before.clone());
    }

    // Take a fresh pre-execution observation before checking preconditions.
    let before = match fresh_sample(driver) {
        Ok(obs) => obs,
        Err(error) => {
            let msg = error.to_string();
            let outcome = classify_error(&msg, None);
            let report = SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome,
                preconditions: Vec::new(),
                verification: None,
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: None,
                detail: Some(msg),
            };
            let frames = driver.frames();
            return finish(report, None, context, frames, None);
        }
    };

    if is_already_done(skill, targets, &before, context) {
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome: SkillOutcome::AlreadyDone,
            preconditions: Vec::new(),
            verification: Some(Verification {
                verified: true,
                frame: before.frame,
                fresh_after_execution: true,
                target_checks: targets
                    .iter()
                    .map(|&t| check_target(t, &before, Some(LossDelta::default()), None, None))
                    .collect(),
                reason: None,
            }),
            frames_spent: driver.frames().saturating_sub(start_frames),
            losses_observed: Some(LossDelta::default()),
            detail: Some("already satisfied on fresh pre-execution observation".to_owned()),
        };
        let frames = driver.frames();
        return finish(report, None, context, frames, losses_before.clone());
    }

    let preconditions = evaluate_preconditions(skill, targets, &before, context);
    if let Some(reason) = first_failure(&preconditions) {
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome: SkillOutcome::Blocked(reason.clone()),
            preconditions,
            verification: None,
            frames_spent: driver.frames().saturating_sub(start_frames),
            losses_observed: losses_before.as_ref().map(|_| LossDelta::default()),
            detail: Some(format!("precondition blocked: {reason}")),
        };
        let frames = driver.frames();
        return finish(report, None, context, frames, losses_before.clone());
    }

    let exec_start_frames = driver.frames();
    let mut save_confirmed = None;
    let mut handed_back: Option<Reason> = None;
    let mut exec_err: Option<String> = None;
    let mut explicit_outcome: Option<SkillOutcome> = None;

    match skill {
        Skill::FindStarter { starter } => {
            if let Some(host) = search_driver {
                let target = targets
                    .iter()
                    .find_map(|t| t.to_search_target(Game::Crystal));
                let attempts = context.search_attempts.unwrap_or(1);
                match host.find_starter(
                    *starter,
                    target,
                    attempts,
                    context.base_checkpoint.as_deref(),
                ) {
                    Ok(met) => {
                        if !met && target.is_some() {
                            explicit_outcome = Some(SkillOutcome::NotDone);
                        }
                    }
                    Err(err) => exec_err = Some(err.to_string()),
                }
            } else {
                explicit_outcome = Some(SkillOutcome::Blocked(Reason::RequiresSearchDriver));
            }
        }
        Skill::StoryTo { milestone, starter } => {
            let mut budgeted = Budgeted::new(driver, budget);
            match run_story_milestone(&mut budgeted, *milestone, *starter, context) {
                Ok(Went::Arrived(_)) | Ok(Went::Stopped(_)) => {}
                Err(err) => exec_err = Some(err.to_string()),
            }
        }
        Skill::Travel { destination } => {
            let mut budgeted = Budgeted::new(driver, budget);
            if let Err(err) = run_travel(&mut budgeted, destination, &before, &context.settings) {
                exec_err = Some(err.to_string());
            }
        }
        Skill::Heal => {
            let mut budgeted = Budgeted::new(driver, budget);
            if let Err(err) = run_heal(&mut budgeted, &before, context) {
                exec_err = Some(err.to_string());
            }
        }
        Skill::Train { target_level } => {
            let mut budgeted = Budgeted::new(driver, budget);
            if let Err(err) = run_train(
                &mut budgeted,
                *target_level,
                before.clone(),
                &context.settings,
            ) {
                exec_err = Some(err.to_string());
            }
        }
        Skill::BeatGym { gym } => {
            let mut budgeted = Budgeted::new(driver, budget);
            if let Err(err) = run_beat_gym(&mut budgeted, *gym, &before, context) {
                exec_err = Some(err.to_string());
            }
        }
        Skill::Hunt { method } => {
            let hunt_target = match resolve_hunt_target(targets) {
                Ok(t) => t,
                Err(reason) => {
                    explicit_outcome = Some(SkillOutcome::Blocked(reason));
                    hunt::Target::Shiny
                }
            };
            if explicit_outcome.is_none() {
                if matches!(method, HuntMethod::OddEgg) {
                    if let Some(host) = search_driver {
                        match host.hunt_odd_egg(
                            hunt_target,
                            budget,
                            context.base_checkpoint.as_deref(),
                        ) {
                            Ok(stop) => {
                                if stop == "frame budget" {
                                    explicit_outcome = Some(SkillOutcome::BudgetSpent);
                                } else if stop != "match" {
                                    explicit_outcome = Some(SkillOutcome::NotDone);
                                }
                            }
                            Err(err) => exec_err = Some(err.to_string()),
                        }
                    } else {
                        explicit_outcome =
                            Some(SkillOutcome::Blocked(Reason::RequiresSearchDriver));
                    }
                } else if let Ok(hunt_method) = method.to_hunt_method() {
                    match hunt::play(driver, hunt_method, hunt_target, budget) {
                        Ok(played) => {
                            if played.stop == hunt::OTHER_SHINY {
                                handed_back = Some(Reason::ShinyEncountered);
                            } else if played.stop == "frame budget" {
                                explicit_outcome = Some(SkillOutcome::BudgetSpent);
                            } else if played.stop != "match" {
                                explicit_outcome = Some(SkillOutcome::NotDone);
                            }
                        }
                        Err(err) => exec_err = Some(err.to_string()),
                    }
                }
            }
        }
        Skill::Catch => {
            let game = Game::from_id(&before.game_id);
            if game == Some(Game::Yellow) {
                match catch::throw(driver, budget) {
                    Ok((_, CatchEnd::Caught)) => {}
                    Ok((_, CatchEnd::NoBalls)) => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::NoBalls));
                    }
                    Ok((_, CatchEnd::PartyFull)) => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::PartyFull));
                    }
                    Ok((_, CatchEnd::Unreadable)) => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::UnreadableOutcome));
                    }
                    Ok((_, CatchEnd::Gone | CatchEnd::Fainted)) => {
                        explicit_outcome = Some(SkillOutcome::NotDone);
                    }
                    Err(err) => exec_err = Some(err.to_string()),
                }
            } else if let Some(battle) = before.battle.as_ref() {
                let reading = hunt::reading_of(&battle.opponent);
                match hunt::catch(driver, reading, budget) {
                    Ok((_, c)) if c.end == CrystalCatchEnd::Caught => {}
                    Ok((_, c)) if c.end == CrystalCatchEnd::NoBalls => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::NoBalls));
                    }
                    Ok((_, c)) if c.end == CrystalCatchEnd::PartyFull => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::PartyFull));
                    }
                    Ok((_, c)) if c.end == CrystalCatchEnd::FrameBudget => {
                        explicit_outcome = Some(SkillOutcome::BudgetSpent);
                    }
                    Ok((_, c)) if c.end == CrystalCatchEnd::Unreadable => {
                        explicit_outcome = Some(SkillOutcome::Blocked(Reason::UnreadableOutcome));
                    }
                    Ok((_, _)) => explicit_outcome = Some(SkillOutcome::NotDone),
                    Err(err) => exec_err = Some(err.to_string()),
                }
            }
        }
        Skill::AnswerMove { move_id } => {
            if let Err(err) = run_answer_move(driver, *move_id, &before, budget) {
                exec_err = Some(err.to_string());
            }
        }
        Skill::Save => {
            let mut budgeted = Budgeted::new(driver, budget);
            match search::save_in_game(&mut budgeted) {
                Ok(_) => {
                    if let Some(flush) = flush_fn {
                        match flush() {
                            Ok(after_rev) => {
                                // Never probe flush() before saving; require a prior
                                // session revision baseline to prove a new publish.
                                save_confirmed = Some(
                                    context
                                        .save_revision
                                        .is_some_and(|before_rev| after_rev > before_rev),
                                );
                                context.save_revision = Some(after_rev);
                            }
                            Err(err) => exec_err = Some(err.to_string()),
                        }
                    } else {
                        save_confirmed = Some(false);
                    }
                }
                Err(err) => exec_err = Some(err.to_string()),
            }
        }
        Skill::HandBack { .. } => {}
    }

    if let Some(reason) = handed_back {
        let losses_after = losses_fn.and_then(|f| f());
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome: SkillOutcome::HandedBack(reason.clone()),
            preconditions,
            verification: None,
            frames_spent: driver.frames().saturating_sub(start_frames),
            losses_observed: None,
            detail: Some(reason.to_string()),
        };
        let frames = driver.frames();
        return finish(report, None, context, frames, losses_after);
    }

    if let Some(msg) = exec_err {
        let outcome = classify_error(&msg, None);
        let losses_after = losses_fn.and_then(|f| f());
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome,
            preconditions,
            verification: None,
            frames_spent: driver.frames().saturating_sub(start_frames),
            losses_observed: None,
            detail: Some(msg),
        };
        let frames = driver.frames();
        return finish(report, None, context, frames, losses_after);
    }

    if let Some(outcome) = explicit_outcome {
        let losses_after = losses_fn.and_then(|f| f());
        let report = SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome,
            preconditions,
            verification: None,
            frames_spent: driver.frames().saturating_sub(start_frames),
            losses_observed: None,
            detail: None,
        };
        let frames = driver.frames();
        return finish(report, None, context, frames, losses_after);
    }

    // Fresh post-execution observation: a skill cannot self-declare done.
    let after = match fresh_sample(driver) {
        Ok(obs) => obs,
        Err(err) => {
            let msg = err.to_string();
            let outcome = classify_error(&msg, None);
            let report = SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome,
                preconditions,
                verification: None,
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: None,
                detail: Some(msg),
            };
            let frames = driver.frames();
            return finish(report, None, context, frames, None);
        }
    };
    let losses_after = losses_fn.and_then(|f| f());
    let frames = driver.frames();
    let report = SkillReport {
        skill: skill.clone(),
        targets: targets.to_vec(),
        outcome: SkillOutcome::NotDone,
        preconditions,
        verification: None,
        frames_spent: frames.saturating_sub(start_frames),
        losses_observed: None,
        detail: None,
    };
    finish(
        report,
        Some(PendingVerification {
            before,
            after,
            exec_start_frames,
            save_confirmed,
        }),
        context,
        frames,
        losses_after,
    )
}

trait SearchHost {
    fn find_starter(
        &mut self,
        starter: CrystalStarter,
        target: Option<search::Target>,
        attempts: u32,
        base: Option<&str>,
    ) -> Result<bool>;
    fn hunt_odd_egg(
        &mut self,
        target: hunt::Target,
        budget: u64,
        base: Option<&str>,
    ) -> Result<&'static str>;
}

struct SearchRunner<'a, D>(&'a mut D);

impl<D: SearchDriver> SearchHost for SearchRunner<'_, D> {
    fn find_starter(
        &mut self,
        starter: CrystalStarter,
        target: Option<search::Target>,
        attempts: u32,
        base: Option<&str>,
    ) -> Result<bool> {
        let base_id = match base {
            Some(id) => id.to_owned(),
            None => {
                search::route_to_crystal_starter(self.0, starter)?;
                search::approach_roll(self.0)?;
                self.0.checkpoint(search::BASE_LABEL)?
            }
        };
        // `search_with` drives `Roll = Dvs` (shared across GB games including Crystal)
        // from the checkpoint created at the chosen starter's YES/NO prompt.
        let report =
            search::search_with(self.0, &base_id, 0..attempts, target, &Progress::default())?;
        Ok(report.target_met)
    }

    fn hunt_odd_egg(
        &mut self,
        target: hunt::Target,
        budget: u64,
        base: Option<&str>,
    ) -> Result<&'static str> {
        let hunted = egg::hunt_odd_egg_over(
            self.0,
            target,
            budget,
            base,
            0..egg::MAX_ATTEMPTS,
            &mut |_, _| {},
        )?;
        Ok(hunted.played.stop)
    }
}

/// Run a skill against a `Driver` (no checkpoint/search operations).
pub fn run_skill(
    driver: &mut impl Driver,
    skill: &Skill,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
) -> SkillReport {
    execute_with_hooks(
        driver,
        ExecHooks::default(),
        skill,
        targets,
        budget,
        context,
    )
    .report
}

/// Run a `Save` skill with an explicit save-revision flush callback so "saved"
/// is only reported when a new revision is actually published.
///
/// Set `context.save_revision` to the session's current revision beforehand;
/// `flush` is called only once after `save_in_game` completes.
pub fn run_save_skill(
    driver: &mut impl Driver,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
    flush: &mut dyn FnMut() -> Result<u64>,
) -> SkillReport {
    execute_with_hooks(
        driver,
        ExecHooks {
            flush_fn: Some(flush),
            ..ExecHooks::default()
        },
        &Skill::Save,
        targets,
        budget,
        context,
    )
    .report
}

/// Run any skill against a `SearchDriver`, classifying dead workers as
/// `SkillOutcome::WorkerCrashed` and recording the final outcome once.
pub fn run_skill_with_search(
    driver: &mut impl SearchDriver,
    skill: &Skill,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
) -> SkillReport {
    let pending = if skill.requires_search_driver() {
        run_search_only_pending(driver, skill, targets, budget, context)
    } else {
        execute_with_hooks(
            driver,
            ExecHooks {
                defer_finalize: true,
                ..ExecHooks::default()
            },
            skill,
            targets,
            budget,
            context,
        )
    };
    let alive = driver.alive();
    let frames = driver.frames();
    finalize_pending(pending, frames, Some(alive), None, None, context)
}

fn run_search_only_pending(
    driver: &mut impl SearchDriver,
    skill: &Skill,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
) -> PendingExecution {
    let start_frames = driver.frames();
    context.search_driver_available = true;
    let before = match fresh_sample(driver) {
        Ok(obs) => obs,
        Err(err) => {
            let msg = err.to_string();
            let outcome = classify_error(&msg, Some(driver.alive()));
            return PendingExecution {
                report: SkillReport {
                    skill: skill.clone(),
                    targets: targets.to_vec(),
                    outcome,
                    preconditions: Vec::new(),
                    verification: None,
                    frames_spent: driver.frames().saturating_sub(start_frames),
                    losses_observed: None,
                    detail: Some(msg),
                },
                verify: None,
            };
        }
    };
    if is_already_done(skill, targets, &before, context) {
        return PendingExecution {
            report: SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome: SkillOutcome::AlreadyDone,
                preconditions: Vec::new(),
                verification: Some(Verification {
                    verified: true,
                    frame: before.frame,
                    fresh_after_execution: true,
                    target_checks: targets
                        .iter()
                        .map(|&t| check_target(t, &before, Some(LossDelta::default()), None, None))
                        .collect(),
                    reason: None,
                }),
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: Some(LossDelta::default()),
                detail: Some("already satisfied on fresh pre-execution observation".to_owned()),
            },
            verify: None,
        };
    }
    let preconditions = evaluate_preconditions(skill, targets, &before, context);
    if let Some(reason) = first_failure(&preconditions) {
        return PendingExecution {
            report: SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome: SkillOutcome::Blocked(reason.clone()),
                preconditions,
                verification: None,
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: None,
                detail: Some(format!("precondition blocked: {reason}")),
            },
            verify: None,
        };
    }
    let exec_start_frames = driver.frames();
    let mut host = SearchRunner(driver);
    let (exec_err, explicit_outcome) = match skill {
        Skill::FindStarter { starter } => {
            let target = targets
                .iter()
                .find_map(|t| t.to_search_target(Game::Crystal));
            let attempts = context.search_attempts.unwrap_or(1);
            match host.find_starter(
                *starter,
                target,
                attempts,
                context.base_checkpoint.as_deref(),
            ) {
                Ok(true) => (None, None),
                Ok(false) if target.is_some() => (None, Some(SkillOutcome::NotDone)),
                Ok(false) => (None, None),
                Err(err) => (Some(err.to_string()), None),
            }
        }
        Skill::Hunt {
            method: HuntMethod::OddEgg,
        } => match resolve_hunt_target(targets) {
            Ok(target) => {
                match host.hunt_odd_egg(target, budget, context.base_checkpoint.as_deref()) {
                    Ok("match") => (None, None),
                    Ok("frame budget") => (None, Some(SkillOutcome::BudgetSpent)),
                    Ok(_) => (None, Some(SkillOutcome::NotDone)),
                    Err(err) => (Some(err.to_string()), None),
                }
            }
            Err(reason) => (None, Some(SkillOutcome::Blocked(reason))),
        },
        _ => (None, None),
    };
    if let Some(msg) = exec_err {
        let outcome = classify_error(&msg, Some(driver.alive()));
        return PendingExecution {
            report: SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome,
                preconditions,
                verification: None,
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: None,
                detail: Some(msg),
            },
            verify: None,
        };
    }
    if let Some(outcome) = explicit_outcome {
        return PendingExecution {
            report: SkillReport {
                skill: skill.clone(),
                targets: targets.to_vec(),
                outcome,
                preconditions,
                verification: None,
                frames_spent: driver.frames().saturating_sub(start_frames),
                losses_observed: None,
                detail: None,
            },
            verify: None,
        };
    }
    let after = match fresh_sample(driver) {
        Ok(obs) => obs,
        Err(err) => {
            let msg = err.to_string();
            let outcome = classify_error(&msg, Some(driver.alive()));
            return PendingExecution {
                report: SkillReport {
                    skill: skill.clone(),
                    targets: targets.to_vec(),
                    outcome,
                    preconditions,
                    verification: None,
                    frames_spent: driver.frames().saturating_sub(start_frames),
                    losses_observed: None,
                    detail: Some(msg),
                },
                verify: None,
            };
        }
    };
    let frames = driver.frames();
    PendingExecution {
        report: SkillReport {
            skill: skill.clone(),
            targets: targets.to_vec(),
            outcome: SkillOutcome::NotDone,
            preconditions,
            verification: None,
            frames_spent: frames.saturating_sub(start_frames),
            losses_observed: None,
            detail: None,
        },
        verify: Some(PendingVerification {
            before,
            after,
            exec_start_frames,
            save_confirmed: None,
        }),
    }
}

/// Run any skill inside a `road::Run`, computing exact loss deltas before
/// verification and recording the final outcome once (keeping worker crashes
/// separate from skill failures).
pub fn run_skill_in_run<D: SearchDriver>(
    run: &mut Run<'_, D>,
    skill: &Skill,
    targets: &[Target],
    budget: u64,
    context: &mut SkillContext,
) -> SkillReport {
    let losses_before = run.losses().cloned();
    let pending = if skill.requires_search_driver() {
        run_search_only_pending(run, skill, targets, budget, context)
    } else {
        execute_with_hooks(
            run,
            ExecHooks {
                defer_finalize: true,
                ..ExecHooks::default()
            },
            skill,
            targets,
            budget,
            context,
        )
    };
    let alive = run.alive();
    let frames = run.frames();
    let losses_after = run.losses().cloned();
    let delta = LossDelta::diff(losses_before.as_ref(), losses_after.as_ref());
    finalize_pending(pending, frames, Some(alive), delta, losses_after, context)
}

/// Play a whole Crystal road milestone through the typed skill layer with
/// default or supplied settings and exact loss accounting.
pub fn run_road_with_skills<D: SearchDriver>(
    run: &mut Run<'_, D>,
    milestone: Milestone,
    starter: CrystalStarter,
    settings: Settings,
    targets: &[Target],
    budget: u64,
) -> (SkillReport, Memory) {
    let mut context = SkillContext::with_settings(settings, starter);
    let skill = Skill::StoryTo { milestone, starter };
    let report = run_skill_in_run(run, &skill, targets, budget, &mut context);
    (report, context.memory)
}

/// Execute one chooser decision cycle: sample fresh state, enumerate legal
/// options with `inspect_skills`, build the player-facing `StatePage`, pick
/// deterministically with `choose_skill_with`, execute the chosen skill, and
/// append a full `DecisionLogEntry`.
pub fn step_episode<D: SearchDriver>(
    run: &mut Run<'_, D>,
    goal: Milestone,
    context: &mut SkillContext,
    budget: u64,
) -> Result<SkillReport> {
    let observation = fresh_sample(run)?;
    context.losses = run.losses().cloned();
    context.search_driver_available = true;
    let menu = inspect_skills(&observation, context, Some(goal));
    let page = build_state_page(goal, &observation, context, &menu);
    let choice = choose_skill_with(goal, &observation, context, &menu.offered);
    let report = match choice.as_ref() {
        Some(selected) => {
            let step_budget = match selected.skill {
                Skill::BeatGym { .. } => budget.min(GYM_BUDGET),
                Skill::Heal | Skill::Travel { .. } => budget.min(STEP_BUDGET),
                Skill::AnswerMove { .. } => budget.min(MOVE_PROMPT_BUDGET),
                _ => budget,
            };
            run_skill_in_run(
                run,
                &selected.skill,
                &selected.targets,
                step_budget,
                context,
            )
        }
        None => SkillReport {
            skill: Skill::HandBack {
                reason: Reason::NoPathToGoal,
            },
            targets: Vec::new(),
            outcome: SkillOutcome::Blocked(Reason::NoPathToGoal),
            preconditions: Vec::new(),
            verification: None,
            frames_spent: 0,
            losses_observed: Some(LossDelta::default()),
            detail: Some("no legal option was offered".to_owned()),
        },
    };
    context.decision_log.push(DecisionLogEntry {
        frame: observation.frame,
        goal,
        state_summary: page.render(),
        offered: menu.offered,
        unavailable: menu.unavailable,
        choice,
        outcome: Some(report.outcome.clone()),
        frames_spent: report.frames_spent,
    });
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::methods,
        observation::{AREA_BORDER, Facing, Location, Menu, Player, Story},
        road::tests::{Worker, lost_battle, standing},
        testkit::{Scratch, Script, battle, mon},
    };

    const LEAD: u8 = 155;

    fn area_with_grass(rows: &[&str]) -> Vec<String> {
        let border = AREA_BORDER as usize;
        let width = rows[0].len() + 2 * border;
        let mut area = vec!["#".repeat(width); border];
        for row in rows {
            area.push(format!("{}{row}{}", "#".repeat(border), "#".repeat(border)));
        }
        area.extend(vec!["#".repeat(width); border]);
        area
    }

    fn route_31_obs(level: u8, hp: u16, max_hp: u16) -> Observation {
        let mut lead = mon(LEAD, [0x12, 0x34], hp);
        lead.level = level;
        lead.max_hp = max_hp;
        let mut obs = standing("ROUTE_31", 1, 1, hp, 3000);
        obs.party = Some(vec![lead]);
        obs.area = Some(area_with_grass(&["..,.", ".,,.", "...."]));
        obs.map_view = Some(vec!["..,".to_owned()]);
        obs.story = Some(Story {
            gave_mystery_egg: true,
            ..Story::default()
        });
        obs.bag.as_mut().unwrap().balls = vec![crate::observation::ItemCount {
            item: errand::POKE_BALL,
            count: 5,
        }];
        obs
    }

    fn violet_obs(level: u8, hp: u16, max_hp: u16, badges: u8) -> Observation {
        let mut lead = mon(LEAD, [0x12, 0x34], hp);
        lead.level = level;
        lead.max_hp = max_hp;
        let mut obs = standing("VIOLET_CITY", 20, 20, hp, 3000);
        obs.party = Some(vec![lead]);
        obs.player.as_mut().unwrap().badges = badges;
        obs.story = Some(Story {
            gave_mystery_egg: true,
            ..Story::default()
        });
        obs
    }

    fn azalea_obs(level: u8, hp: u16, max_hp: u16, cleared_well: bool, badges: u8) -> Observation {
        let mut lead = mon(LEAD, [0x12, 0x34], hp);
        lead.level = level;
        lead.max_hp = max_hp;
        let mut obs = standing("AZALEA_TOWN", 10, 18, hp, 3000);
        obs.party = Some(vec![lead]);
        obs.player.as_mut().unwrap().badges = badges;
        obs.story = Some(Story {
            gave_mystery_egg: true,
            got_togepi_egg: true,
            cleared_slowpoke_well: cleared_well,
            ..Story::default()
        });
        obs
    }

    #[test]
    fn unknown_fields_never_authorize_skills_or_render_as_zero() {
        let mut obs = route_31_obs(10, 20, 20);
        obs.bag = None;
        obs.party = None;
        obs.player = None;
        obs.area = None;
        obs.story = None;

        let memory = Memory::default();
        let ctx = SkillContext::from_memory(memory.clone(), &obs);
        let menu = inspect_skills(&obs, &ctx, Some(Milestone::OldRodReady));

        // Only HandBack is legal when everything gameplay-relevant is unknown.
        assert_eq!(menu.offered.len(), 1);
        assert!(matches!(menu.offered[0].skill, Skill::HandBack { .. }));
        assert!(
            menu.unavailable
                .iter()
                .all(|u| matches!(u.reason, Reason::UnknownState(_))
                    || u.reason == Reason::NoBattleOpen
                    || u.reason == Reason::WrongMap),
            "{:?}",
            menu.unavailable
        );

        let page = build_state_page(Milestone::OldRodReady, &obs, &ctx, &menu).render();
        assert!(page.contains("BADGES: UNKNOWN | MONEY: UNKNOWN"));
        assert!(page.contains("TEAM: UNKNOWN"));
        assert!(page.contains("BAG: poke_balls=UNKNOWN old_rod=UNKNOWN"));
        assert!(page.contains("LOSSES: UNKNOWN"));
        assert!(!page.contains("poke_balls=0"));
    }

    #[test]
    fn every_offered_skill_passes_the_same_precondition_check() {
        let mut obs = route_31_obs(10, 20, 20);
        let memory: Memory = serde_json::from_value(serde_json::json!({
            "stage": "rod",
            "errand_hops": 11,
            "rod": {"hops": 2, "healed": true, "aide_asked": false, "losses": 0, "lost_at": 0},
            "tree": {"hops": 0, "healed": false, "blackouts": 0, "train_to": 0, "checked_in": false},
        }))
        .unwrap();
        let ctx = SkillContext::from_memory(memory.clone(), &obs);
        let offered = available_skills(&obs, &memory);
        assert!(
            offered.len() >= 2 && offered.len() <= MAX_OFFERED,
            "{offered:?}"
        );
        assert_eq!(offered.iter().filter(|o| o.is_default).count(), 1);

        for opt in &offered {
            let checks = evaluate_preconditions(&opt.skill, &opt.targets, &obs, &ctx);
            assert!(
                checks.iter().all(|c| c.passed),
                "offered {:?} failed preconditions: {checks:?}",
                opt.skill
            );
        }

        // Remove grass and make sure Train disappears with NoGrassToTrain.
        obs.area = Some(area_with_grass(&["....", "....", "...."]));
        let menu = inspect_skills(&obs, &ctx, Some(Milestone::OldRodReady));
        assert!(
            !menu
                .offered
                .iter()
                .any(|o| matches!(o.skill, Skill::Train { .. }))
        );
        let train_unavail = menu
            .unavailable
            .iter()
            .find(|u| matches!(u.skill, Skill::Train { .. }))
            .unwrap();
        assert_eq!(train_unavail.reason, Reason::NoGrassToTrain);
    }

    #[test]
    fn scripted_chooser_picks_heal_train_gym_and_shiny_handback_deterministically() {
        // Hurt in Violet City -> Heal.
        let mut ctx = SkillContext {
            memory: serde_json::from_value(serde_json::json!({
                "stage": "rod",
                "errand_hops": 11,
                "rod": {"hops": 3, "healed": true, "aide_asked": false, "losses": 0, "lost_at": 0},
                "tree": {"hops": 0, "healed": false, "blackouts": 0, "train_to": 0, "checked_in": false},
            }))
            .unwrap(),
            ..SkillContext::default()
        };
        let hurt_violet = violet_obs(14, 10, 40, 0);
        let offered = available_skills_with(&hurt_violet, &ctx, Some(Milestone::OldRodReady));
        let chosen =
            choose_skill_with(Milestone::OldRodReady, &hurt_violet, &ctx, &offered).unwrap();
        assert_eq!(chosen.skill, Skill::Heal);

        // Full HP, level 10, healed in Violet -> travel back toward Route 31.
        let underleveled = violet_obs(10, 40, 40, 0);
        let offered = available_skills_with(&underleveled, &ctx, Some(Milestone::OldRodReady));
        let chosen =
            choose_skill_with(Milestone::OldRodReady, &underleveled, &ctx, &offered).unwrap();
        assert_eq!(
            chosen.skill,
            Skill::Travel {
                destination: "ROUTE_31_VIOLET_GATE".to_owned(),
            }
        );

        // Full HP, level 14, healed in Violet -> BeatGym Violet.
        let ready = violet_obs(14, 40, 40, 0);
        let offered = available_skills_with(&ready, &ctx, Some(Milestone::OldRodReady));
        let chosen = choose_skill_with(Milestone::OldRodReady, &ready, &ctx, &offered).unwrap();
        assert_eq!(chosen.skill, Skill::BeatGym { gym: Gym::Violet });

        // Azalea with Slowpoke Well cleared and healed -> BeatGym Azalea.
        ctx.memory = serde_json::from_value(serde_json::json!({
            "stage": "headbutt",
            "errand_hops": 11,
            "rod": {"hops": 10, "healed": true, "aide_asked": true, "losses": 0, "lost_at": 0},
            "tree": {"hops": 5, "healed": true, "blackouts": 0, "train_to": 0, "checked_in": true},
        }))
        .unwrap();
        let azalea = azalea_obs(18, 50, 50, true, ZEPHYR_BADGE);
        let offered = available_skills_with(&azalea, &ctx, Some(Milestone::HeadbuttReady));
        let chosen = choose_skill_with(Milestone::HeadbuttReady, &azalea, &ctx, &offered).unwrap();
        assert_eq!(chosen.skill, Skill::BeatGym { gym: Gym::Azalea });

        // Invalid model reply falls back to scripted default.
        let invalid = SkillChoice {
            skill: Skill::Catch,
            targets: Vec::new(),
            chooser: Chooser::Model,
            rationale: "bad".to_owned(),
        };
        let fallback = choose_skill_or_default(
            Milestone::HeadbuttReady,
            &azalea,
            &ctx.memory,
            &offered,
            Some(&invalid),
        )
        .unwrap();
        assert_eq!(fallback.chooser, Chooser::DefaultFallback);
        assert_eq!(fallback.skill, Skill::BeatGym { gym: Gym::Azalea });

        // Wild shiny in battle -> HandBack(ShinyEncountered).
        let base = route_31_obs(10, 20, 20);
        let mut shiny_battle = battle(
            &base,
            mon(16, [0xaa, 0xaa], 12),
            &["▶FIGHT  PKMN", " PACK   RUN"],
        );
        shiny_battle.battle.as_mut().unwrap().opponent.shiny = Some(true);
        let offered = available_skills_with(&shiny_battle, &ctx, Some(Milestone::HeadbuttReady));
        let chosen =
            choose_skill_with(Milestone::HeadbuttReady, &shiny_battle, &ctx, &offered).unwrap();
        assert_eq!(
            chosen.skill,
            Skill::HandBack {
                reason: Reason::ShinyEncountered
            }
        );
    }

    #[test]
    fn state_page_hides_wild_dvs_and_unseen_foe_moves() {
        let base = route_31_obs(10, 20, 20);
        let mut wild = mon(16, [0xfa, 0xbc], 12);
        wild.species = Some("Pidgey".to_owned());
        wild.moves.ids = [33, 28, 0, 0];
        let shown = battle(&base, wild, &["▶FIGHT  PKMN", " PACK   RUN"]);
        let ctx = SkillContext::default();
        let menu = inspect_skills(&shown, &ctx, Some(Milestone::OldRodReady));
        let rendered = build_state_page(Milestone::OldRodReady, &shown, &ctx, &menu).render();
        assert!(rendered.contains("opponent=wild Pidgey"));
        assert!(!rendered.contains("15")); // attack DV 15 must not appear
        assert!(!rendered.contains("Sand-Attack") && !rendered.contains("SAND-ATTACK"));
        assert!(!rendered.contains("dvs"));
    }

    #[test]
    fn fresh_verification_prevents_self_declared_done_and_checks_targets() {
        let obs = violet_obs(14, 40, 40, ZEPHYR_BADGE);
        let gym_skill = Skill::BeatGym { gym: Gym::Violet };

        // Same frame counter -> fresh_after_execution is false -> never Done.
        let unverified = verify_fresh_observation(
            &gym_skill,
            &[Target::NoFaints],
            100,
            100,
            &obs,
            Some(LossDelta::default()),
            None,
        );
        assert!(!unverified.verified);
        assert_eq!(unverified.reason, Some(Reason::FrameNotAdvanced));

        // Advanced frame + clean losses -> verified.
        let ok = verify_fresh_observation(
            &gym_skill,
            &[Target::NoFaints, Target::Level(14)],
            100,
            102,
            &obs,
            Some(LossDelta::default()),
            None,
        );
        assert!(ok.verified);

        // Loss observed fails NoFaints target even when badge was earned.
        let loss = LossDelta {
            faints: 1,
            lost_battles: 0,
            blackouts: 0,
        };
        let failed = verify_fresh_observation(
            &gym_skill,
            &[Target::NoFaints],
            100,
            102,
            &obs,
            Some(loss),
            None,
        );
        assert!(!failed.verified);
        assert_eq!(failed.reason, Some(Reason::LossesObserved));

        // Unknown losses cannot verify NoFaints.
        let unknown =
            verify_fresh_observation(&gym_skill, &[Target::NoFaints], 100, 102, &obs, None, None);
        assert!(!unknown.verified);
        assert_eq!(unknown.reason, Some(Reason::UnknownState(Field::Losses)));

        // Save cannot claim Done without a confirmed revision publish.
        let save_unconfirmed =
            verify_fresh_observation(&Skill::Save, &[], 100, 102, &obs, None, Some(false));
        assert!(!save_unconfirmed.verified);
        assert_eq!(save_unconfirmed.reason, Some(Reason::SaveNotPublished));
    }

    #[test]
    fn worker_crash_is_separate_and_never_counts_as_skill_failure() {
        struct DeadDriver;
        impl Driver for DeadDriver {
            fn run(&mut self, _segments: &[Segment]) -> Result<Observation> {
                Err("The game worker ended before it answered (exit status: 1)".into())
            }
            fn frames(&self) -> u64 {
                0
            }
        }
        let mut dead = DeadDriver;
        let mut ctx = SkillContext::default();
        let report = run_skill(&mut dead, &Skill::Heal, &[], 1000, &mut ctx);
        assert!(report.outcome.is_crash());
        assert!(!report.outcome.is_skill_failure());
        assert!(!report.outcome.is_success());
    }

    #[test]
    fn no_faints_target_catches_losses_through_run_skill_in_run() {
        // 1. Clean 0-loss Travel in a Run with Target::NoFaints must return Done
        //    and record the single Done entry in last_results.
        let violet = violet_obs(14, 40, 40, 0);
        let center = standing("VIOLET_POKECENTER_1F", 3, 7, 40, 3000);
        let mut clean_seq = vec![violet.clone(); 4];
        clean_seq.extend(vec![center.clone(); 6]);
        let mut clean_worker = Worker::new(&clean_seq);
        let mut clean_run = Run::new(&mut clean_worker);
        let mut clean_ctx = SkillContext::default();
        let clean_report = run_skill_in_run(
            &mut clean_run,
            &Skill::Travel {
                destination: "VIOLET_POKECENTER_1F".to_owned(),
            },
            &[Target::NoFaints],
            10_000,
            &mut clean_ctx,
        );
        assert_eq!(clean_report.outcome, SkillOutcome::Done, "{clean_report:?}");
        assert_eq!(clean_report.losses_observed, Some(LossDelta::default()));
        assert!(
            clean_report
                .verification
                .as_ref()
                .is_some_and(|v| v.verified)
        );
        assert_eq!(clean_ctx.last_results.len(), 1);
        assert_eq!(clean_ctx.last_results[0].outcome, SkillOutcome::Done);

        // 2. Travel that finishes at the destination after a faint/blackout must
        //    fail Target::NoFaints with LossesObserved (never Done or UnknownState).
        let loss_frames = lost_battle();
        let mut faint_seq = vec![
            violet.clone(),
            violet.clone(),
            loss_frames[0].clone(),
            loss_frames[1].clone(),
        ];
        let mut settled_center = center;
        settled_center.player.as_mut().unwrap().money = 1500;
        faint_seq.extend(vec![settled_center; 16]);
        let mut loss_worker = Worker::new(&faint_seq);
        let mut loss_run = Run::new(&mut loss_worker);
        let mut loss_ctx = SkillContext::default();
        let loss_report = run_skill_in_run(
            &mut loss_run,
            &Skill::Travel {
                destination: "VIOLET_POKECENTER_1F".to_owned(),
            },
            &[Target::NoFaints],
            20_000,
            &mut loss_ctx,
        );
        assert_eq!(
            loss_report.outcome,
            SkillOutcome::NotDone,
            "{loss_report:?}"
        );
        assert_eq!(
            loss_report
                .verification
                .as_ref()
                .and_then(|v| v.reason.clone()),
            Some(Reason::LossesObserved)
        );
        assert!(loss_report.losses_observed.is_some_and(|d| !d.is_clean()));
        assert_eq!(loss_ctx.last_results.len(), 1);
        assert_eq!(loss_ctx.last_results[0].outcome, SkillOutcome::NotDone);

        // 3. A worker that stops responding must record WorkerCrashed once in
        //    last_results (never a stale NotDone).
        struct DyingWorker {
            frames: u64,
            alive: bool,
        }
        impl Driver for DyingWorker {
            fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
                self.frames += segments.iter().map(|s| u64::from(s.frames)).sum::<u64>();
                self.alive = false;
                Ok(violet_obs(14, 40, 40, 0))
            }
            fn frames(&self) -> u64 {
                self.frames
            }
        }
        impl SearchDriver for DyingWorker {
            fn game(&self) -> Game {
                Game::Crystal
            }
            fn restore(&mut self, _checkpoint: &str) -> Result<()> {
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
            fn checkpoint(&mut self, _label: &str) -> Result<String> {
                Ok("cp".to_owned())
            }
            fn alive(&mut self) -> bool {
                self.alive
            }
        }
        let mut dying = DyingWorker {
            frames: 0,
            alive: true,
        };
        let mut dying_ctx = SkillContext::default();
        let crash_report =
            run_skill_with_search(&mut dying, &Skill::Heal, &[], 1_000, &mut dying_ctx);
        assert!(crash_report.outcome.is_crash(), "{crash_report:?}");
        assert_eq!(dying_ctx.last_results.len(), 1);
        assert!(dying_ctx.last_results[0].outcome.is_crash());

        // 4. AlreadyDone on Heal verifies cleanly when party is at full HP and checked in.
        let mut healed_ctx = SkillContext {
            memory: serde_json::from_value(serde_json::json!({
                "stage": "rod",
                "errand_hops": 11,
                "rod": {"hops": 1, "healed": true, "aide_asked": false, "losses": 0, "lost_at": 0},
                "tree": {"hops": 0, "healed": false, "blackouts": 0, "train_to": 0, "checked_in": false},
            }))
            .unwrap(),
            ..SkillContext::default()
        };
        let mut script = Script::new([violet.clone()], violet);
        let report = run_skill(&mut script, &Skill::Heal, &[], 1000, &mut healed_ctx);
        assert_eq!(report.outcome, SkillOutcome::AlreadyDone);
    }

    #[test]
    fn already_done_never_fires_on_unsupported_game_or_invalid_scene() {
        let travel = Skill::Travel {
            destination: "VIOLET_CITY".to_owned(),
        };
        let mut ctx = SkillContext::default();

        let mut yellow = violet_obs(14, 40, 40, 0);
        yellow.game_id = "yellow-en-canonical".to_owned();
        let mut script = Script::new([yellow.clone()], yellow);
        let report = run_skill(&mut script, &travel, &[], 1000, &mut ctx);
        assert_eq!(
            report.outcome,
            SkillOutcome::Blocked(Reason::UnsupportedGame)
        );

        let mut unknown_scene = violet_obs(14, 40, 40, 0);
        unknown_scene.scene = Scene::Unknown;
        let mut script = Script::new([unknown_scene.clone()], unknown_scene);
        let report = run_skill(&mut script, &travel, &[], 1000, &mut ctx);
        assert_eq!(
            report.outcome,
            SkillOutcome::Blocked(Reason::UnknownState(Field::Scene))
        );

        let mut battle_scene = battle(&violet_obs(14, 40, 40, 0), mon(16, [0x11, 0x22], 12), &[]);
        battle_scene.location = violet_obs(14, 40, 40, 0).location;
        let mut script = Script::new([battle_scene.clone()], battle_scene);
        let report = run_skill(&mut script, &travel, &[], 1000, &mut ctx);
        assert_eq!(report.outcome, SkillOutcome::Blocked(Reason::WrongScene));
    }

    #[test]
    fn catch_verification_requires_party_growth_and_matching_species_dvs() {
        let base = route_31_obs(10, 20, 20);
        let wild = mon(16, [0x28, 0x54], 12);
        let before_battle = battle(&base, wild.clone(), &[]);

        // Without a pre-execution snapshot, Catch cannot claim Done.
        let no_before = verify_fresh_observation(&Skill::Catch, &[], 100, 102, &base, None, None);
        assert!(!no_before.verified);
        assert_eq!(no_before.reason, Some(Reason::UnknownState(Field::Party)));

        // If the wild Pokemon fled or fainted, party length did not grow.
        let fled = verify_fresh_observation_from(
            &Skill::Catch,
            &[],
            100,
            102,
            Some(&before_battle),
            &base,
            None,
            None,
        );
        assert!(!fled.verified);
        assert_eq!(fled.reason, Some(Reason::TargetNotMet));

        // Party grew by one with the exact wild species and DVs -> verified.
        let mut caught_obs = base.clone();
        caught_obs.party.as_mut().unwrap().push(wild);
        let caught = verify_fresh_observation_from(
            &Skill::Catch,
            &[],
            100,
            102,
            Some(&before_battle),
            &caught_obs,
            None,
            None,
        );
        assert!(caught.verified);

        // Party grew by one with a different spread -> not verified.
        let mut wrong_obs = base;
        wrong_obs
            .party
            .as_mut()
            .unwrap()
            .push(mon(16, [0x01, 0x02], 12));
        let wrong = verify_fresh_observation_from(
            &Skill::Catch,
            &[],
            100,
            102,
            Some(&before_battle),
            &wrong_obs,
            None,
            None,
        );
        assert!(!wrong.verified);
        assert_eq!(wrong.reason, Some(Reason::TargetNotMet));
    }

    #[test]
    fn save_skill_requires_published_revision_before_done() {
        let over = violet_obs(14, 40, 40, 0);
        let mut start_menu = over.clone();
        start_menu.scene = Scene::TextOrMenu;
        start_menu.menu = Some(Menu {
            cursor_line: "▶SAVE".to_owned(),
            current_item: 5,
            max_item: 7,
        });
        let mut yes_prompt = over.clone();
        yes_prompt.scene = Scene::TextOrMenu;
        yes_prompt.menu = Some(Menu {
            cursor_line: "▶YES".to_owned(),
            current_item: 0,
            max_item: 1,
        });
        let mut saved_text = over.clone();
        saved_text.scene = Scene::TextOrMenu;
        saved_text.screen_text = Some(vec!["saved the game!".to_owned()]);
        // fresh_sample + 3 settle samples + START + A (YES) + A (saved)
        let seq = vec![
            over.clone(),
            over.clone(),
            over.clone(),
            over.clone(),
            start_menu,
            yes_prompt,
            saved_text,
        ];

        // Confirmed publish with prior baseline: flush called exactly once.
        let mut script = Script::new(seq.clone(), over.clone());
        let mut ctx = SkillContext {
            save_revision: Some(1),
            ..SkillContext::default()
        };
        let mut calls = 0u64;
        let report = run_save_skill(&mut script, &[], 10_000, &mut ctx, &mut || {
            calls += 1;
            Ok(2)
        });
        assert_eq!(report.outcome, SkillOutcome::Done, "{report:?}");
        assert_eq!(calls, 1);
        assert_eq!(ctx.save_revision, Some(2));

        // Unchanged revision: blocked with SaveNotPublished, flush called once.
        let mut script2 = Script::new(seq.clone(), over.clone());
        let mut ctx2 = SkillContext {
            save_revision: Some(5),
            ..SkillContext::default()
        };
        let mut calls2 = 0u64;
        let report2 = run_save_skill(&mut script2, &[], 10_000, &mut ctx2, &mut || {
            calls2 += 1;
            Ok(5)
        });
        assert_eq!(
            report2.outcome,
            SkillOutcome::Blocked(Reason::SaveNotPublished)
        );
        assert_eq!(calls2, 1);

        // Unknown baseline: cannot claim saved from a single post-save reading.
        let mut script3 = Script::new(seq, over.clone());
        let mut ctx3 = SkillContext::default();
        let mut calls3 = 0u64;
        let report3 = run_save_skill(&mut script3, &[], 10_000, &mut ctx3, &mut || {
            calls3 += 1;
            Ok(5)
        });
        assert_eq!(
            report3.outcome,
            SkillOutcome::Blocked(Reason::SaveNotPublished)
        );
        assert_eq!(calls3, 1);
        assert_eq!(ctx3.save_revision, Some(5));

        // Tight budget stops save_in_game with BudgetSpent.
        let mut tight_script = Script::new([over.clone()], over);
        let mut tight_ctx = SkillContext {
            save_revision: Some(1),
            ..SkillContext::default()
        };
        let tight = run_save_skill(&mut tight_script, &[], 10, &mut tight_ctx, &mut || Ok(2));
        assert_eq!(tight.outcome, SkillOutcome::BudgetSpent);
    }

    #[test]
    fn catch_find_starter_answer_move_and_story_block_on_missing_or_invalid_state() {
        let mut ctx = SkillContext::default();
        let base = route_31_obs(10, 20, 20);

        // FindStarter without search driver is refused.
        let mut empty_party = base.clone();
        empty_party.party = Some(Vec::new());
        let checks = evaluate_preconditions(
            &Skill::FindStarter {
                starter: CrystalStarter::Cyndaquil,
            },
            &[Target::Perfect],
            &empty_party,
            &ctx,
        );
        assert_eq!(first_failure(&checks), Some(Reason::RequiresSearchDriver));

        // Catch requires an open wild battle, room in party, and a read bag with balls.
        let checks = evaluate_preconditions(&Skill::Catch, &[], &base, &ctx);
        assert_eq!(first_failure(&checks), Some(Reason::NoBattleOpen));

        let mut wild_battle = battle(&base, mon(16, [0x11, 0x22], 12), &[]);
        wild_battle.bag = None;
        let checks = evaluate_preconditions(&Skill::Catch, &[], &wild_battle, &ctx);
        assert_eq!(
            first_failure(&checks),
            Some(Reason::UnknownState(Field::Bag))
        );

        let mut no_balls = battle(&base, mon(16, [0x11, 0x22], 12), &[]);
        no_balls.bag.as_mut().unwrap().balls.clear();
        let checks = evaluate_preconditions(&Skill::Catch, &[], &no_balls, &ctx);
        assert_eq!(first_failure(&checks), Some(Reason::NoBalls));

        let mut full_party = battle(&base, mon(16, [0x11, 0x22], 12), &[]);
        let one = full_party.party.as_ref().unwrap()[0].clone();
        full_party.party = Some(vec![one; 6]);
        let checks = evaluate_preconditions(&Skill::Catch, &[], &full_party, &ctx);
        assert_eq!(first_failure(&checks), Some(Reason::PartyFull));

        // AnswerMove requires readable screen text, menu, and a real move prompt.
        let checks = evaluate_preconditions(&Skill::AnswerMove { move_id: 0 }, &[], &base, &ctx);
        assert_eq!(
            first_failure(&checks),
            Some(Reason::UnknownState(Field::ScreenText))
        );
        let mut with_text = base.clone();
        with_text.screen_text = Some(vec!["Hello!".to_owned()]);
        let checks =
            evaluate_preconditions(&Skill::AnswerMove { move_id: 0 }, &[], &with_text, &ctx);
        assert_eq!(first_failure(&checks), Some(Reason::NoMovePrompt));

        // StoryTo blocks already-past stops and unknown map keys.
        ctx.memory = serde_json::from_value(serde_json::json!({
            "stage": "headbutt",
            "errand_hops": 11,
            "rod": {"hops": 10, "healed": true, "aide_asked": true, "losses": 0, "lost_at": 0},
            "tree": {"hops": 2, "healed": true, "blackouts": 0, "train_to": 0, "checked_in": true},
        }))
        .unwrap();
        let checks = evaluate_preconditions(
            &Skill::StoryTo {
                milestone: Milestone::PokeBalls,
                starter: CrystalStarter::Cyndaquil,
            },
            &[],
            &base,
            &ctx,
        );
        assert_eq!(first_failure(&checks), Some(Reason::AlreadyPastStop));

        let mut no_map = base;
        no_map.location.as_mut().unwrap().map = None;
        ctx.memory = Memory::default();
        let checks = evaluate_preconditions(
            &Skill::StoryTo {
                milestone: Milestone::OldRodReady,
                starter: CrystalStarter::Cyndaquil,
            },
            &[],
            &no_map,
            &ctx,
        );
        assert_eq!(
            first_failure(&checks),
            Some(Reason::UnknownState(Field::MapKey))
        );
    }

    #[test]
    fn step_episode_logs_offered_unavailable_choice_and_outcome() {
        let obs = violet_obs(14, 40, 40, ZEPHYR_BADGE);
        let mut worker = Worker::new(&[obs.clone(), obs.clone(), obs]);
        let mut run = Run::new(&mut worker);
        let mut ctx = SkillContext::default();
        let report = step_episode(&mut run, Milestone::ZephyrBadge, &mut ctx, 1_000).unwrap();
        assert_eq!(
            report.outcome,
            SkillOutcome::HandedBack(Reason::PlayerTakeover)
        );
        assert_eq!(ctx.decision_log.len(), 1);
        let entry = &ctx.decision_log[0];
        assert_eq!(entry.goal, Milestone::ZephyrBadge);
        assert!(entry.choice.is_some());
        assert!(!entry.offered.is_empty());
        assert!(!entry.unavailable.is_empty());
        assert_eq!(
            entry.outcome,
            Some(SkillOutcome::HandedBack(Reason::PlayerTakeover))
        );
        assert!(entry.state_summary.contains("GOAL: zephyr badge"));
    }

    #[test]
    fn skill_and_outcome_round_trip_serde() {
        let skill = Skill::StoryTo {
            milestone: Milestone::HeadbuttReady,
            starter: CrystalStarter::Cyndaquil,
        };
        let encoded = serde_json::to_string(&skill).unwrap();
        let decoded: Skill = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, skill);

        let outcome = SkillOutcome::WorkerCrashed("signal 9".to_owned());
        assert!(!outcome.is_skill_failure());
        assert!(outcome.is_crash());
        let encoded = serde_json::to_string(&outcome).unwrap();
        let decoded: SkillOutcome = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, outcome);

        // Verify Scratch/location helper stays linked cleanly in tests.
        let _ = (
            methods::map_key("VIOLET_CITY"),
            Location {
                map_group: Some(10),
                map_id: 5,
                map: Some("VIOLET_CITY".to_owned()),
                x: 1,
                y: 1,
            },
            Player {
                name: "A".to_owned(),
                trainer_id: 1,
                money: 0,
                badges: 0,
            },
            Facing::Up,
            Scratch::new("skill-serde"),
        );
    }

    #[test]
    fn episode_travel_respects_progression_gates_and_unknowns() {
        // Without player/story read, Route 32 gate fails with UnknownState.
        let mut obs = violet_obs(14, 40, 40, 0);
        obs.player = None;
        obs.story = None;
        assert_eq!(
            plan_episode_travel("VIOLET_CITY", "ROUTE_32", &obs).unwrap_err(),
            Reason::UnknownState(Field::Badges)
        );
        // With badge 0, Route 32 is blocked by MissingBadge.
        let obs = violet_obs(14, 40, 40, 0);
        assert_eq!(
            plan_episode_travel("VIOLET_CITY", "ROUTE_32", &obs).unwrap_err(),
            Reason::MissingBadge {
                badge: ZEPHYR_BADGE
            }
        );
        // With Zephyr Badge but no Togepi egg, Route 32 waits for the egg.
        let obs = violet_obs(14, 40, 40, ZEPHYR_BADGE);
        assert_eq!(
            plan_episode_travel("VIOLET_CITY", "ROUTE_32", &obs).unwrap_err(),
            Reason::PrerequisiteMissing(Milestone::TogepiEgg)
        );
        // With Zephyr Badge and Togepi egg, Route 32 opens.
        let mut obs = violet_obs(14, 40, 40, ZEPHYR_BADGE);
        obs.story.as_mut().unwrap().got_togepi_egg = true;
        let path = plan_episode_travel("VIOLET_CITY", "ROUTE_32_POKECENTER_1F", &obs).unwrap();
        assert_eq!(path.len(), 2);
        assert_eq!(path[0].to, "ROUTE_32");
        assert_eq!(path[1].to, "ROUTE_32_POKECENTER_1F");

        // Azalea Gym requires Slowpoke Well cleared.
        let obs = azalea_obs(18, 50, 50, false, ZEPHYR_BADGE);
        assert_eq!(
            plan_episode_travel("AZALEA_TOWN", "AZALEA_GYM", &obs).unwrap_err(),
            Reason::PrerequisiteMissing(Milestone::ClearedSlowpokeWell)
        );
    }
}
