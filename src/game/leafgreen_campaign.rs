//! Factual English LeafGreen 1.0 campaign milestone DAG (17 milestones, #173)
//! matching `docs/roads.md`.
//!
//! Only factual flag IDs, badge bits, and milestone dependencies are stored here;
//! no upstream code or text is copied. Live execution remains unrun follow-up work.

use crate::campaign::{MilestoneArc, MilestoneSpec, ProofPredicate, SkillTag};

// LeafGreen 1.0 Kanto badge bits (`SaveBlock1 + 0xfe4`, flags 0x820..=0x827).
pub const LG_BADGE_BOULDER: u8 = 1 << 0;
pub const LG_BADGE_CASCADE: u8 = 1 << 1;
pub const LG_BADGE_THUNDER: u8 = 1 << 2;
pub const LG_BADGE_RAINBOW: u8 = 1 << 3;
pub const LG_BADGE_SOUL: u8 = 1 << 4;
pub const LG_BADGE_MARSH: u8 = 1 << 5;
pub const LG_BADGE_VOLCANO: u8 = 1 << 6;
pub const LG_BADGE_EARTH: u8 = 1 << 7;

const LG4_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("lg_0x234"),
    ProofPredicate::EventFlag("lg_0x237"),
];
const LG10_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("lg_0x239"),
    ProofPredicate::EventFlag("lg_0x23a"),
];
const LG13_PROOF: &[ProofPredicate] = &[
    ProofPredicate::KantoBadge(LG_BADGE_SOUL),
    ProofPredicate::KantoBadge(LG_BADGE_MARSH),
];
const LG14_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("lg_0x1a8"),
    ProofPredicate::KantoBadge(LG_BADGE_VOLCANO),
];
const LG17_PROOF: &[ProofPredicate] = &[
    ProofPredicate::EventFlag("lg_0x4b8"),
    ProofPredicate::EventFlag("lg_0x4b9"),
    ProofPredicate::EventFlag("lg_0x4ba"),
    ProofPredicate::EventFlag("lg_0x4bb"),
    ProofPredicate::EventFlag("lg_0x4bc"),
];
const LG17_OR_CLEARED: &[ProofPredicate] = &[
    ProofPredicate::All(LG17_PROOF),
    ProofPredicate::EventFlag("game_cleared"),
];

/// Flag names paired with their LeafGreen 1.0 event flag IDs (`docs/roads.md`).
pub const LEAFGREEN_FLAG_IDS: &[(&str, u16)] = &[
    ("lg_0x829", 0x829), // Parcel / Pokedex
    ("lg_0x234", 0x234), // S.S. Ticket
    ("lg_0x237", 0x237), // HM01 Cut
    ("lg_0x26d", 0x26d), // Rocket Hideout cleared
    ("lg_0x23d", 0x23d), // Poke Flute
    ("lg_0x253", 0x253), // Snorlax
    ("lg_0x239", 0x239), // HM03 Surf
    ("lg_0x23a", 0x23a), // HM04 Strength
    ("lg_0x2a6", 0x2a6), // Tea / Saffron gate
    ("lg_0x053", 0x053), // Silph Co. cleared
    ("lg_0x1a8", 0x1a8), // Secret Key
    ("lg_0x4b8", 0x4b8), // Lorelei
    ("lg_0x4b9", 0x4b9), // Bruno
    ("lg_0x4ba", 0x4ba), // Agatha
    ("lg_0x4bb", 0x4bb), // Lance
    ("lg_0x4bc", 0x4bc), // Rival Champion
    ("game_cleared", 0x82c),
];

/// 17-milestone LeafGreen 1.0 campaign DAG (`docs/roads.md`).
pub const LEAFGREEN_CAMPAIGN: &[MilestoneSpec] = &[
    MilestoneSpec {
        id: "LG1",
        name: "Parcel and Pokedex",
        arc: MilestoneArc::Johto,
        episode: 1,
        proof: ProofPredicate::EventFlag("lg_0x829"),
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
        id: "LG2",
        name: "Boulder Badge",
        arc: MilestoneArc::Johto,
        episode: 1,
        proof: ProofPredicate::KantoBadge(LG_BADGE_BOULDER),
        requires: &["LG1"],
        min_badges: None,
        target_level: Some(14),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG3",
        name: "Cascade Badge",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::KantoBadge(LG_BADGE_CASCADE),
        requires: &["LG2"],
        min_badges: None,
        target_level: Some(21),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG4",
        name: "S.S. Ticket and HM01 Cut",
        arc: MilestoneArc::Johto,
        episode: 2,
        proof: ProofPredicate::All(LG4_PROOF),
        requires: &["LG3"],
        min_badges: None,
        target_level: Some(20),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG5",
        name: "Thunder Badge",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::KantoBadge(LG_BADGE_THUNDER),
        requires: &["LG4"],
        min_badges: None,
        target_level: Some(24),
        key_maps: &[],
        skills: &[
            SkillTag::World,
            SkillTag::Facts,
            SkillTag::Cut,
            SkillTag::Battle,
        ],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG6",
        name: "Rock Tunnel and Rainbow Badge",
        arc: MilestoneArc::Johto,
        episode: 3,
        proof: ProofPredicate::KantoBadge(LG_BADGE_RAINBOW),
        requires: &["LG5"],
        min_badges: None,
        target_level: Some(29),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG7",
        name: "Rocket Hideout",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("lg_0x26d"),
        requires: &["LG6"],
        min_badges: None,
        target_level: Some(29),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG8",
        name: "Poke Flute",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("lg_0x23d"),
        requires: &["LG7"],
        min_badges: None,
        target_level: Some(25),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG9",
        name: "Snorlax cleared",
        arc: MilestoneArc::Johto,
        episode: 4,
        proof: ProofPredicate::EventFlag("lg_0x253"),
        requires: &["LG8"],
        min_badges: None,
        target_level: None,
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Encounter],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG10",
        name: "Surf and Strength",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::All(LG10_PROOF),
        requires: &["LG9"],
        min_badges: None,
        target_level: None,
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG11",
        name: "Tea and Saffron",
        arc: MilestoneArc::Johto,
        episode: 5,
        proof: ProofPredicate::EventFlag("lg_0x2a6"),
        requires: &["LG6"],
        min_badges: None,
        target_level: None,
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Prompt],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG12",
        name: "Silph Co. cleared",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::EventFlag("lg_0x053"),
        requires: &["LG11"],
        min_badges: None,
        target_level: Some(41),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG13",
        name: "Soul and Marsh Badges",
        arc: MilestoneArc::Johto,
        episode: 6,
        proof: ProofPredicate::All(LG13_PROOF),
        requires: &["LG10", "LG12"],
        min_badges: None,
        target_level: Some(43),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG14",
        name: "Secret Key and Volcano Badge",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::All(LG14_PROOF),
        requires: &["LG13"],
        min_badges: None,
        target_level: Some(47),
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
        id: "LG15",
        name: "Earth Badge",
        arc: MilestoneArc::Johto,
        episode: 7,
        proof: ProofPredicate::KantoBadge(LG_BADGE_EARTH),
        requires: &["LG14"],
        min_badges: None,
        target_level: Some(50),
        key_maps: &[],
        skills: &[SkillTag::World, SkillTag::Facts, SkillTag::Battle],
        prompt_milestone: None,
        optional: false,
        fanout_copies: None,
    },
    MilestoneSpec {
        id: "LG16",
        name: "Victory Road",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::KantoBadge(0xff),
        requires: &["LG15"],
        min_badges: Some(8),
        target_level: Some(53),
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
        id: "LG17",
        name: "League and credits",
        arc: MilestoneArc::Johto,
        episode: 8,
        proof: ProofPredicate::Any(LG17_OR_CLEARED),
        requires: &["LG16"],
        min_badges: None,
        target_level: Some(63),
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
        game::leafgreen_live::decode_leafgreen_snapshot,
    };
    use std::collections::BTreeSet;

    #[test]
    fn leafgreen_campaign_is_valid_dag_with_17_milestones_and_known_flags() {
        validate_campaign(LEAFGREEN_CAMPAIGN).unwrap();
        assert_eq!(LEAFGREEN_CAMPAIGN.len(), 17);
        let known: BTreeSet<&str> = LEAFGREEN_FLAG_IDS.iter().map(|&(name, _)| name).collect();
        let mut used = BTreeSet::new();
        for spec in LEAFGREEN_CAMPAIGN {
            referenced_flags(&spec.proof, &mut used);
        }
        for flag in used {
            assert!(known.contains(flag), "unknown LeafGreen flag {flag}");
        }

        // Verify LG16 unlocks from LeafGreenSnapshot::to_story_facts() with 8 Kanto badges.
        let mut snap_bytes = vec![0u8; 0x4_8000];
        let sb1 = 0x0202_5000u32;
        let sb2 = 0x0202_9000u32;
        snap_bytes[0x4_0000 + 0x5008..0x4_0000 + 0x500c].copy_from_slice(&sb1.to_le_bytes());
        snap_bytes[0x4_0000 + 0x500c..0x4_0000 + 0x5010].copy_from_slice(&sb2.to_le_bytes());
        let sb1_off = (sb1 - 0x0200_0000) as usize;
        snap_bytes[sb1_off + 0xfe4] = 0xff;
        let snap = decode_leafgreen_snapshot(&snap_bytes).unwrap();
        let mut facts = snap.to_story_facts();
        for &(name, _) in LEAFGREEN_FLAG_IDS {
            facts.flags.insert(name.to_owned(), name != "game_cleared");
        }
        let eval = evaluate_campaign(LEAFGREEN_CAMPAIGN, &facts);
        assert_eq!(eval.total_badges, Some(8));
        assert_eq!(eval.statuses["LG15"], MilestoneStatus::Done);
        // LG16 uses KantoBadge(0xff) so it is already Done with all 8 badges.
        assert_eq!(eval.statuses["LG16"], MilestoneStatus::Done);
    }
}
