//! Factual English Crystal 1.1 campaign graph covering the 25 Johto
//! milestones (Episode 2 to Hall of Fame, #166) and 15 Kanto milestones
//! (on to Red, #167), matching `docs/roads.md`.
//!
//! Target levels are estimates from `docs/roads.md`, not measurements.
//! Reuses `crystal_facts` flag names and badge bits, and `crystal_care`
//! medicine targets with zero duplicated constants.

use crate::{
    campaign::{MilestoneArc, MilestoneSpec, ProofPredicate, SkillTag},
    care::{GymRequirement, ShoppingTarget},
    game::{
        crystal_care::{ITEM_HYPER_POTION, ITEM_POKE_BALL, gym_shopping_target},
        crystal_facts::{
            JOHTO_BADGE_FOG, JOHTO_BADGE_GLACIER, JOHTO_BADGE_MINERAL, JOHTO_BADGE_PLAIN,
            JOHTO_BADGE_RISING, JOHTO_BADGE_STORM, KANTO_BADGE_BOULDER, KANTO_BADGE_CASCADE,
            KANTO_BADGE_EARTH, KANTO_BADGE_MARSH, KANTO_BADGE_RAINBOW, KANTO_BADGE_SOUL,
            KANTO_BADGE_THUNDER, KANTO_BADGE_VOLCANO, POKEGEAR_EXPN_CARD,
        },
    },
};

const C14_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("cleared_rocket_hideout"),
    ProofPredicate::EventFlag("got_hm06_whirlpool"),
];

const C24_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("beat_elite_4_will"),
    ProofPredicate::EventFlag("beat_elite_4_koga"),
    ProofPredicate::EventFlag("beat_elite_4_bruno"),
    ProofPredicate::EventFlag("beat_elite_4_karen"),
    ProofPredicate::EventFlag("beat_champion_lance"),
];

// Indigo Plateau Pokecenter clears events 1464..=1468 on every lobby visit,
// so `entered_hall_of_fame` preserves C24 completion post-game.
const C24_OR_HOF_PROOF: &[ProofPredicate] = &[
    ProofPredicate::All(C24_PROOF),
    ProofPredicate::EventFlag("entered_hall_of_fame"),
];

// New Game initializes `beat_red` (event 1890) to true until Hall of Fame
// clears it, so K15 requires Hall of Fame and Mt. Silver open as well.
const K15_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("entered_hall_of_fame"),
    ProofPredicate::EventFlag("mt_silver_open"),
    ProofPredicate::EventFlag("beat_red"),
];

/// Full 40-milestone English Crystal 1.1 campaign (`C1..C25` Johto, `K1..K15` Kanto).
pub const CRYSTAL_CAMPAIGN: &[MilestoneSpec] = &[
    // Episode 2: Goldenrod, Sudowoodo, and Ecruteak.
    MilestoneSpec {
        id: "C1",
        name: "Plain Badge",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_PLAIN),
        requires: &[],
        min_badges: None,
        target_level: Some(26),
        key_maps: &["ROUTE_34", "GOLDENROD_CITY", "GOLDENROD_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: Some("C1"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C2",
        name: "Squirtbottle",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::EventFlag("got_squirtbottle"),
        requires: &["C1"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_35", "ROUTE_36", "GOLDENROD_FLOWER_SHOP"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Cut,
        ],
        prompt_milestone: Some("C2"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C3",
        name: "Sudowoodo gone",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::EventFlag("cleared_sudowoodo"),
        requires: &["C2"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_36"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Encounter,
        ],
        prompt_milestone: Some("C3"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C4",
        name: "Beasts released",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::EventFlag("released_beasts"),
        requires: &["C3"],
        min_badges: None,
        target_level: Some(28),
        key_maps: &[
            "ROUTE_37",
            "ECRUTEAK_CITY",
            "BURNED_TOWER_1F",
            "BURNED_TOWER_B1F",
        ],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C5",
        name: "HM03 Surf",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::EventFlag("got_hm03_surf"),
        requires: &["C3"],
        min_badges: None,
        target_level: Some(28),
        key_maps: &["DANCE_THEATER"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: Some("C5"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C6",
        name: "Fog Badge",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_FOG),
        requires: &["C4"],
        min_badges: None,
        target_level: Some(30),
        key_maps: &["ECRUTEAK_GYM"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    // Episode 4: Olivine, Cianwood, and the sea badges.
    MilestoneSpec {
        id: "C7",
        name: "HM04 Strength",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("got_hm04_strength"),
        requires: &["C3"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_38", "ROUTE_39", "OLIVINE_CITY", "OLIVINE_CAFE"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C8",
        name: "Jasmine asks for medicine",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("jasmine_asked_for_medicine"),
        requires: &["C7"],
        min_badges: None,
        target_level: None,
        key_maps: &["OLIVINE_LIGHTHOUSE_1F", "OLIVINE_LIGHTHOUSE_6F"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C9",
        name: "SecretPotion",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("got_secretpotion"),
        requires: &["C5", "C6", "C8"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_40", "ROUTE_41", "CIANWOOD_CITY", "CIANWOOD_PHARMACY"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::PartyCare,
            SkillTag::Prompt,
        ],
        prompt_milestone: Some("C9"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C10",
        name: "Storm Badge",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_STORM),
        requires: &["C5", "C6", "C7"],
        min_badges: None,
        target_level: Some(33),
        key_maps: &["CIANWOOD_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Strength,
            SkillTag::PartyCare,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C11",
        name: "HM02 Fly",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("got_hm02_fly"),
        requires: &["C10"],
        min_badges: None,
        target_level: None,
        key_maps: &["CIANWOOD_CITY"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: true,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C12",
        name: "Mineral Badge",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_MINERAL),
        requires: &["C9"],
        min_badges: None,
        target_level: Some(35),
        key_maps: &["OLIVINE_LIGHTHOUSE_6F", "OLIVINE_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: Some("C12"),
        optional: false,
        fanout_copies: None,
    },
    // Episode 5: Lake of Rage, Rocket Hideout, and Mahogany.
    MilestoneSpec {
        id: "C13",
        name: "Lance agrees to help",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::EventFlag("lance_agreed_to_help"),
        requires: &["C5", "C6"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_42", "MAHOGANY_TOWN", "ROUTE_43", "LAKE_OF_RAGE"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Prompt,
            SkillTag::Encounter,
        ],
        prompt_milestone: Some("C13"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C14",
        name: "Rocket Hideout cleared and HM06 Whirlpool",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::All(C14_PROOF),
        requires: &["C13"],
        min_badges: None,
        target_level: None,
        key_maps: &[
            "MAHOGANY_MART_1F",
            "TEAM_ROCKET_BASE_B1F",
            "TEAM_ROCKET_BASE_B2F",
            "TEAM_ROCKET_BASE_B3F",
        ],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Encounter,
            SkillTag::Battle,
        ],
        prompt_milestone: Some("C14"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C15",
        name: "Glacier Badge",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_GLACIER),
        requires: &["C14"],
        min_badges: None,
        target_level: Some(36),
        key_maps: &["MAHOGANY_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Ice,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    // Episode 6: Goldenrod Radio Tower takeover (starts at 7 Johto badges).
    MilestoneSpec {
        id: "C16",
        name: "Basement door open",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::EventFlag("radio_tower_takeover"),
        requires: &[],
        min_badges: Some(7),
        target_level: None,
        key_maps: &["RADIO_TOWER_1F", "RADIO_TOWER_5F", "GOLDENROD_UNDERGROUND"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C17",
        name: "Card Key",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::EventFlag("got_card_key"),
        requires: &["C16"],
        min_badges: None,
        target_level: None,
        key_maps: &[
            "GOLDENROD_UNDERGROUND_SWITCH_ROOM_ENTRANCES",
            "GOLDENROD_UNDERGROUND_WAREHOUSE",
        ],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: Some("C17"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C18",
        name: "Radio Tower cleared",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::EventFlag("cleared_radio_tower"),
        requires: &["C17"],
        min_badges: None,
        target_level: Some(42),
        key_maps: &["RADIO_TOWER_3F", "RADIO_TOWER_5F"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    // Episode 7: Ice Path and Blackthorn.
    MilestoneSpec {
        id: "C19",
        name: "HM07 Waterfall",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::EventFlag("got_hm07_waterfall"),
        requires: &["C18"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_44", "ICE_PATH_1F"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Ice,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C20",
        name: "Ice Path crossed",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::EventFlag("crossed_ice_path"),
        requires: &["C19"],
        min_badges: None,
        target_level: None,
        key_maps: &["ICE_PATH_B1F", "ICE_PATH_B2F_MAHOGANY_SIDE", "ICE_PATH_B3F"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Strength,
            SkillTag::Ice,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C21",
        name: "Clair beaten",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::EventFlag("beat_clair"),
        requires: &["C20"],
        min_badges: None,
        target_level: Some(42),
        key_maps: &["BLACKTHORN_GYM_1F", "BLACKTHORN_GYM_2F"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Strength,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C22",
        name: "Rising Badge",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::JohtoBadge(JOHTO_BADGE_RISING),
        requires: &["C21"],
        min_badges: None,
        target_level: None,
        key_maps: &["DRAGONS_DEN_B1F", "DRAGON_SHRINE"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Prompt,
        ],
        prompt_milestone: Some("C22"),
        optional: false,
        fanout_copies: None,
    },
    // Episode 8: Victory Road, Elite Four, Lance, and Hall of Fame.
    MilestoneSpec {
        id: "C23",
        name: "League road open",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::IndigoFlyUnlocked,
        requires: &["C19", "C22"],
        min_badges: Some(8),
        target_level: Some(50),
        key_maps: &[
            "ROUTE_27",
            "TOHJO_FALLS",
            "ROUTE_26",
            "VICTORY_ROAD_GATE",
            "VICTORY_ROAD",
            "INDIGO_PLATEAU_POKECENTER_1F",
        ],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Battle,
            SkillTag::Items,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "C24",
        name: "Elite Four and Lance",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::Any(C24_OR_HOF_PROOF),
        requires: &["C23"],
        min_badges: None,
        target_level: Some(50),
        key_maps: &[
            "WILLS_ROOM",
            "KOGAS_ROOM",
            "BRUNOS_ROOM",
            "KARENS_ROOM",
            "LANCES_ROOM",
        ],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Items,
            SkillTag::PartyCare,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: Some(100),
    },
    MilestoneSpec {
        id: "C25",
        name: "Hall of Fame",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::EventFlag("entered_hall_of_fame"),
        requires: &["C24"],
        min_badges: None,
        target_level: Some(50),
        key_maps: &["HALL_OF_FAME"],
        skills: &[SkillTag::Facts],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    // Post-game Kanto and Red (Episodes 9 to 11, #167).
    MilestoneSpec {
        id: "K1",
        name: "S.S. Ticket",
        arc: MilestoneArc::PostGame,
        episode: 9,
        proof: ProofPredicate::EventFlag("got_ss_ticket"),
        requires: &["C25"],
        min_badges: None,
        target_level: Some(55),
        key_maps: &["ELMS_LAB"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: Some("K1"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K2",
        name: "Kanto reached",
        arc: MilestoneArc::PostGame,
        episode: 9,
        proof: ProofPredicate::EventFlag("first_trip_ss_aqua"),
        requires: &["K1"],
        min_badges: None,
        target_level: None,
        key_maps: &["OLIVINE_PORT", "FAST_SHIP_1F", "VERMILION_PORT"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K3",
        name: "Thunder Badge",
        arc: MilestoneArc::PostGame,
        episode: 9,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_THUNDER),
        requires: &["K2"],
        min_badges: None,
        target_level: None,
        key_maps: &["VERMILION_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Cut,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K4",
        name: "Marsh Badge",
        arc: MilestoneArc::PostGame,
        episode: 9,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_MARSH),
        requires: &["K2"],
        min_badges: None,
        target_level: None,
        key_maps: &["SAFFRON_GYM"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K5",
        name: "Kanto power restored",
        arc: MilestoneArc::PostGame,
        episode: 9,
        proof: ProofPredicate::EventFlag("restored_power_to_kanto"),
        requires: &["K2"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_9", "POWER_PLANT", "CERULEAN_GYM", "ROUTE_24"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Prompt,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K6",
        name: "Cascade Badge",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_CASCADE),
        requires: &["K5"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_25", "CERULEAN_GYM"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K7",
        name: "Rainbow Badge",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_RAINBOW),
        requires: &["K2"],
        min_badges: None,
        target_level: None,
        key_maps: &["CELADON_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Cut,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K8",
        name: "Soul Badge",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_SOUL),
        requires: &["K2"],
        min_badges: None,
        target_level: None,
        key_maps: &["ROUTE_15", "FUCHSIA_GYM"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K9",
        name: "EXPN card",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::PokegearFlag(POKEGEAR_EXPN_CARD),
        requires: &["K5"],
        min_badges: None,
        target_level: None,
        key_maps: &["RADIO_TOWER_1F", "LAV_RADIO_TOWER_1F"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: Some("K9"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K10",
        name: "Snorlax gone",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::EventFlag("snorlax_gone"),
        requires: &["K9"],
        min_badges: None,
        target_level: None,
        key_maps: &["VERMILION_CITY"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Radio,
            SkillTag::Encounter,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K11",
        name: "Boulder Badge",
        arc: MilestoneArc::PostGame,
        episode: 10,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_BOULDER),
        requires: &["K10"],
        min_badges: None,
        target_level: None,
        key_maps: &["DIGLETTS_CAVE", "ROUTE_2", "PEWTER_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Cut,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K12",
        name: "Volcano Badge",
        arc: MilestoneArc::PostGame,
        episode: 11,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_VOLCANO),
        requires: &["K10"],
        min_badges: None,
        target_level: None,
        key_maps: &[
            "VIRIDIAN_CITY",
            "ROUTE_21",
            "CINNABAR_ISLAND",
            "ROUTE_20",
            "SEAFOAM_GYM",
        ],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K13",
        name: "Earth Badge",
        arc: MilestoneArc::PostGame,
        episode: 11,
        proof: ProofPredicate::KantoBadge(KANTO_BADGE_EARTH),
        requires: &["K12"],
        min_badges: None,
        target_level: Some(60),
        key_maps: &["CINNABAR_ISLAND", "VIRIDIAN_GYM"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Prompt,
            SkillTag::Battle,
        ],
        prompt_milestone: Some("K13"),
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K14",
        name: "Mt. Silver open",
        arc: MilestoneArc::PostGame,
        episode: 11,
        proof: ProofPredicate::EventFlag("mt_silver_open"),
        requires: &[],
        min_badges: Some(16),
        target_level: Some(75),
        key_maps: &["OAKS_LAB"],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "K15",
        name: "Red beaten",
        arc: MilestoneArc::PostGame,
        episode: 11,
        proof: ProofPredicate::All(K15_PROOF),
        requires: &["K14"],
        min_badges: None,
        target_level: Some(75),
        key_maps: &["ROUTE_28", "SILVER_CAVE_ROOM_3"],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Items,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: Some(100),
    },
];

/// Indigo Plateau League medicine target from `docs/roads.md`.
pub fn league_shopping_target(money_floor: u32) -> ShoppingTarget {
    gym_shopping_target(0, 10, 5, 3, money_floor)
}

/// Indigo Plateau League readiness checklist (#166: Lv 50, 10 Hyper Potions).
pub fn league_readiness() -> GymRequirement {
    GymRequirement {
        gym: "Indigo Plateau",
        min_level: 50,
        potion_items: vec![ITEM_HYPER_POTION],
        min_potions: 10,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 0,
    }
}

/// Red battle shopping target (#167: 20 Hyper Potions).
pub fn red_shopping_target(money_floor: u32) -> ShoppingTarget {
    gym_shopping_target(0, 20, 5, 3, money_floor)
}

/// Red readiness checklist (#167: Lv 75, 20 Hyper Potions).
pub fn red_readiness() -> GymRequirement {
    GymRequirement {
        gym: "Red",
        min_level: 75,
        potion_items: vec![ITEM_HYPER_POTION],
        min_potions: 20,
        poke_ball_item: ITEM_POKE_BALL,
        min_poke_balls: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        campaign::{MilestoneStatus, evaluate_campaign, referenced_flags, validate_campaign},
        game::{
            crystal_facts::{CRYSTAL_FLAGS, JOHTO_BADGE_HIVE, JOHTO_BADGE_ZEPHYR},
            crystal_prompts::CRYSTAL_PROMPTS,
            methods,
        },
        story::StoryFacts,
    };
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn crystal_campaign_is_valid_dag_and_matches_facts_maps_and_prompts() {
        validate_campaign(CRYSTAL_CAMPAIGN).unwrap();

        let johto = CRYSTAL_CAMPAIGN
            .iter()
            .filter(|m| m.arc == MilestoneArc::Johto)
            .count();
        let kanto = CRYSTAL_CAMPAIGN
            .iter()
            .filter(|m| m.arc == MilestoneArc::PostGame)
            .count();
        assert_eq!(johto, 25);
        assert_eq!(kanto, 15);

        // Every referenced event flag exists in CRYSTAL_FLAGS.
        let known_flags: BTreeSet<&str> = CRYSTAL_FLAGS.iter().map(|spec| spec.name).collect();
        let mut used_flags = BTreeSet::new();
        for spec in CRYSTAL_CAMPAIGN {
            referenced_flags(&spec.proof, &mut used_flags);
        }
        for flag in used_flags {
            assert!(
                known_flags.contains(flag),
                "Campaign references unknown flag {flag}"
            );
        }

        // Every map name resolves in CRYSTAL_MAPS.
        for spec in CRYSTAL_CAMPAIGN {
            for &map in spec.key_maps {
                assert!(
                    methods::map_key(map).is_some(),
                    "Milestone {} references unknown map {map}",
                    spec.id
                );
            }
        }

        // Every prompt milestone exists in CRYSTAL_PROMPTS.
        let prompt_milestones: BTreeSet<&str> =
            CRYSTAL_PROMPTS.iter().map(|rule| rule.milestone).collect();
        for spec in CRYSTAL_CAMPAIGN {
            if let Some(pm) = spec.prompt_milestone {
                assert!(
                    prompt_milestones.contains(pm),
                    "Milestone {} references missing prompt rule {pm}",
                    spec.id
                );
            }
        }

        assert_eq!(league_readiness().min_level, 50);
        assert_eq!(league_readiness().min_potions, 10);
        assert_eq!(red_readiness().min_level, 75);
        assert_eq!(red_readiness().min_potions, 20);
        assert_eq!(league_shopping_target(0).orders[0].target_count, 10);
        assert_eq!(red_shopping_target(0).orders[0].target_count, 20);
    }

    #[test]
    fn order_flexible_gates_unlock_at_seven_eight_and_sixteen_badges() {
        let mut flags = BTreeMap::new();
        for spec in CRYSTAL_FLAGS {
            flags.insert(spec.name.to_owned(), false);
        }
        let mut facts = StoryFacts {
            flags,
            johto_badges: Some(
                JOHTO_BADGE_ZEPHYR
                    | JOHTO_BADGE_PLAIN
                    | JOHTO_BADGE_FOG
                    | JOHTO_BADGE_MINERAL
                    | JOHTO_BADGE_STORM
                    | JOHTO_BADGE_GLACIER
                    | JOHTO_BADGE_HIVE,
            ),
            kanto_badges: Some(0),
            pokegear_flags: Some(0),
            indigo_fly_unlocked: Some(false),
            weekday: None,
        };
        let eval7 = evaluate_campaign(CRYSTAL_CAMPAIGN, &facts);
        assert_eq!(eval7.total_badges, Some(7));
        assert!(eval7.unlocked_next.contains(&"C16".to_owned()));
        assert!(!eval7.unlocked_next.contains(&"K14".to_owned()));

        // All 16 badges unlock K14 (Mt. Silver open).
        facts.johto_badges = Some(0xff);
        facts.kanto_badges = Some(0xff);
        let eval16 = evaluate_campaign(CRYSTAL_CAMPAIGN, &facts);
        assert_eq!(eval16.total_badges, Some(16));
        assert!(eval16.unlocked_next.contains(&"K14".to_owned()));
        assert_eq!(eval16.statuses["K15"], MilestoneStatus::Pending);
    }

    #[test]
    fn crystal_flag_lifecycle_handles_new_game_red_and_league_lobby_reset() {
        let mut flags = BTreeMap::new();
        for spec in CRYSTAL_FLAGS {
            flags.insert(spec.name.to_owned(), false);
        }
        // New Game state: event 1890 (`beat_red`) starts set before Hall of Fame.
        flags.insert("beat_red".into(), true);
        let mut facts = StoryFacts {
            flags,
            johto_badges: Some(0),
            kanto_badges: Some(0),
            pokegear_flags: Some(0),
            indigo_fly_unlocked: Some(false),
            weekday: None,
        };
        let new_game = evaluate_campaign(CRYSTAL_CAMPAIGN, &facts);
        assert_eq!(new_game.statuses["K15"], MilestoneStatus::Pending);

        // Post-game lobby revisit: Indigo Plateau cleared E4 flags, but Hall of Fame is set.
        facts.johto_badges = Some(0xff);
        facts.kanto_badges = Some(0xff);
        facts.indigo_fly_unlocked = Some(true);
        facts.flags.insert("entered_hall_of_fame".into(), true);
        facts.flags.insert("mt_silver_open".into(), true);
        facts.flags.insert("beat_red".into(), false);
        let lobby_revisit = evaluate_campaign(CRYSTAL_CAMPAIGN, &facts);
        assert_eq!(lobby_revisit.statuses["C24"], MilestoneStatus::Done);
        assert!(!lobby_revisit.unlocked_next.contains(&"C24".to_owned()));
        assert_eq!(lobby_revisit.statuses["K15"], MilestoneStatus::Pending);

        // Red defeated after Hall of Fame and Mt. Silver open.
        facts.flags.insert("beat_red".into(), true);
        let after_red = evaluate_campaign(CRYSTAL_CAMPAIGN, &facts);
        assert_eq!(after_red.statuses["K15"], MilestoneStatus::Done);
    }
}
