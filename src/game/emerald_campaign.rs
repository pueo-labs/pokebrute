//! Factual English Emerald 1.0 campaign milestone DAG (19 milestones, #174)
//! matching `docs/roads.md`.
//!
//! Only factual flag IDs, badge bits, and milestone dependencies are stored here;
//! no upstream code or text is copied. Live execution remains unrun follow-up work.

use crate::campaign::{MilestoneArc, MilestoneSpec, ProofPredicate, SkillTag};

// Emerald 1.0 Hoenn badge bits (flags 0x867..=0x86e packed into 1 byte).
pub const EM_BADGE_STONE: u8 = 1 << 0;
pub const EM_BADGE_KNUCKLE: u8 = 1 << 1;
pub const EM_BADGE_DYNAMO: u8 = 1 << 2;
pub const EM_BADGE_HEAT: u8 = 1 << 3;
pub const EM_BADGE_BALANCE: u8 = 1 << 4;
pub const EM_BADGE_FEATHER: u8 = 1 << 5;
pub const EM_BADGE_MIND: u8 = 1 << 6;
pub const EM_BADGE_RAIN: u8 = 1 << 7;

const EM1_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("em_0x052"),
    ProofPredicate::EventFlag("em_0x082"),
];
const EM2_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(EM_BADGE_STONE),
    ProofPredicate::EventFlag("em_0x08f"),
];
const EM3_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(EM_BADGE_KNUCKLE),
    ProofPredicate::EventFlag("em_0x0bd"),
];
const EM7_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(EM_BADGE_HEAT),
    ProofPredicate::EventFlag("em_0x0dd"),
];
const EM8_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(EM_BADGE_BALANCE),
    ProofPredicate::EventFlag("em_0x07a"),
];
const EM10_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("em_0x11d"),
    ProofPredicate::KantoBadge(EM_BADGE_FEATHER),
];
const EM17_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(EM_BADGE_RAIN),
    ProofPredicate::EventFlag("em_0x138"),
];

/// Flag names paired with their Emerald 1.0 event flag IDs (`docs/roads.md`).
pub const EMERALD_FLAG_IDS: &[(&str, u16)] = &[
    ("em_0x052", 0x052), // Birch saved
    ("em_0x082", 0x082), // Rival battle
    ("em_0x08f", 0x08f), // Devon Goods
    ("em_0x0bd", 0x0bd), // Letter
    ("em_0x095", 0x095), // Goods to Slateport
    ("em_0x08b", 0x08b), // Mt. Chimney
    ("em_0x0dd", 0x0dd), // Go-Goggles
    ("em_0x07a", 0x07a), // HM03 Surf
    ("em_0x06e", 0x06e), // Weather Institute / Fly
    ("em_0x11d", 0x11d), // Devon Scope
    ("em_0x06f", 0x06f), // Magma Hideout
    ("em_0x070", 0x070), // Aqua Hideout
    ("em_0x075", 0x075), // Space Center
    ("em_0x081", 0x081), // Seafloor Cavern
    ("em_0x137", 0x137), // Sky Pillar / Sootopolis
    ("em_0x138", 0x138), // HM07 Waterfall
    ("em_0x07e", 0x07e), // Victory Road
    ("game_cleared", 0x864),
];

/// 19-milestone Emerald 1.0 campaign DAG (`docs/roads.md`).
pub const EMERALD_CAMPAIGN: &[MilestoneSpec] = &[
    MilestoneSpec {
        id: "EM1",
        name: "Birch saved and rival",
        arc: MilestoneArc::Johto,
        episode: 1,
        proof: ProofPredicate::All(EM1_PROOF),
        requires: &[],
        min_badges: None,
        target_level: Some(5),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM2",
        name: "Stone Badge and Devon Goods",
        arc: MilestoneArc::Johto,
        episode: 1,
        proof: ProofPredicate::All(EM2_PROOF),
        requires: &["EM1"],
        min_badges: None,
        target_level: Some(15),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM3",
        name: "Knuckle Badge and letter",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::All(EM3_PROOF),
        requires: &["EM2"],
        min_badges: None,
        target_level: Some(19),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM4",
        name: "Goods to Slateport",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::EventFlag("em_0x095"),
        requires: &["EM3"],
        min_badges: None,
        target_level: None,
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM5",
        name: "Dynamo Badge",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::KantoBadge(EM_BADGE_DYNAMO),
        requires: &["EM4"],
        min_badges: None,
        target_level: Some(24),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM6",
        name: "Mt. Chimney",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::EventFlag("em_0x08b"),
        requires: &["EM5"],
        min_badges: None,
        target_level: Some(25),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM7",
        name: "Heat Badge and Go-Goggles",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::All(EM7_PROOF),
        requires: &["EM6"],
        min_badges: None,
        target_level: Some(29),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM8",
        name: "Balance Badge and Surf",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::All(EM8_PROOF),
        requires: &["EM7"],
        min_badges: None,
        target_level: Some(31),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM9",
        name: "Weather Institute and Fly",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("em_0x06e"),
        requires: &["EM8"],
        min_badges: None,
        target_level: Some(28),
        key_maps: &[],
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
        id: "EM10",
        name: "Devon Scope and Feather Badge",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::All(EM10_PROOF),
        requires: &["EM9"],
        min_badges: None,
        target_level: Some(33),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM11",
        name: "Magma Hideout",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::EventFlag("em_0x06f"),
        requires: &["EM10"],
        min_badges: None,
        target_level: Some(39),
        key_maps: &[],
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
        id: "EM12",
        name: "Aqua Hideout",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::EventFlag("em_0x070"),
        requires: &["EM11"],
        min_badges: None,
        target_level: Some(34),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM13",
        name: "Mind Badge",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::KantoBadge(EM_BADGE_MIND),
        requires: &["EM12"],
        min_badges: None,
        target_level: Some(42),
        key_maps: &[],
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
        id: "EM14",
        name: "Space Center",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::EventFlag("em_0x075"),
        requires: &["EM13"],
        min_badges: None,
        target_level: Some(44),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM15",
        name: "Seafloor Cavern",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::EventFlag("em_0x081"),
        requires: &["EM14"],
        min_badges: None,
        target_level: Some(43),
        key_maps: &[],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: Some(20),
    },
    MilestoneSpec {
        id: "EM16",
        name: "Sky Pillar and Sootopolis",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::EventFlag("em_0x137"),
        requires: &["EM15"],
        min_badges: None,
        target_level: None,
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Surf],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM17",
        name: "Rain Badge and Waterfall",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::All(EM17_PROOF),
        requires: &["EM16"],
        min_badges: None,
        target_level: Some(46),
        key_maps: &[],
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
    MilestoneSpec {
        id: "EM18",
        name: "Victory Road",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::EventFlag("em_0x07e"),
        requires: &["EM17"],
        min_badges: Some(8),
        target_level: Some(45),
        key_maps: &[],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Surf,
            SkillTag::Strength,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "EM19",
        name: "League and credits",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::EventFlag("game_cleared"),
        requires: &["EM18"],
        min_badges: None,
        target_level: Some(58),
        key_maps: &[],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Battle,
            SkillTag::Items,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        campaign::{MilestoneStatus, evaluate_campaign, referenced_flags, validate_campaign},
        game::emerald_live::decode_emerald_snapshot,
    };
    use std::collections::BTreeSet;

    #[test]
    fn emerald_campaign_is_valid_dag_with_19_milestones_and_known_flags() {
        validate_campaign(EMERALD_CAMPAIGN).unwrap();
        assert_eq!(EMERALD_CAMPAIGN.len(), 19);
        let known: BTreeSet<&str> = EMERALD_FLAG_IDS.iter().map(|&(name, _)| name).collect();
        let mut used = BTreeSet::new();
        for spec in EMERALD_CAMPAIGN {
            referenced_flags(&spec.proof, &mut used);
        }
        for flag in used {
            assert!(known.contains(flag), "unknown Emerald flag {flag}");
        }

        // Verify EM18 unlocks from EmeraldSnapshot::to_story_facts() with 8 Hoenn badges.
        let mut snap_bytes = vec![0u8; 0x4_8000];
        let sb1 = 0x0202_5800u32;
        let sb2 = 0x0202_4400u32;
        snap_bytes[0x4_0000 + 0x5d8c..0x4_0000 + 0x5d90].copy_from_slice(&sb1.to_le_bytes());
        snap_bytes[0x4_0000 + 0x5d90..0x4_0000 + 0x5d94].copy_from_slice(&sb2.to_le_bytes());
        let sb1_off = (sb1 - 0x0200_0000) as usize;
        snap_bytes[sb1_off + 0x137c] = 0x80; // Stone (flag 0x867)
        snap_bytes[sb1_off + 0x137d] = 0x7f; // Remaining 7 Hoenn badges
        let snap = decode_emerald_snapshot(&snap_bytes).unwrap();
        let mut facts = snap.to_story_facts();
        for &(name, _) in EMERALD_FLAG_IDS {
            facts.flags.insert(
                name.to_owned(),
                !matches!(name, "em_0x07e" | "game_cleared"),
            );
        }
        let eval = evaluate_campaign(EMERALD_CAMPAIGN, &facts);
        assert_eq!(eval.total_badges, Some(8));
        assert_eq!(eval.statuses["EM17"], MilestoneStatus::Done);
        assert_eq!(eval.unlocked_next, vec!["EM18"]);
    }
}
