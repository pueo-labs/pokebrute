//! Factual milestone-scoped prompt rules for English Crystal 1.1 (#162).
//!
//! Only minimal matching tokens and typed answers are stored here (no copied
//! upstream dialogue). Any prompt not matched uniquely by an active milestone
//! rule hands control back to the caller.

use crate::prompt::{
    PromptAnswer, PromptContext, PromptDecision, PromptKind, PromptRule, decide_prompt,
};

/// Allowed Crystal 1.1 milestone prompts covering Whitney, Flower Shop,
/// Sudowoodo, Kimono Girls, Pharmacy, Jasmine, Lake of Rage, Rocket Hideout
/// passwords, Underground switch order (3, 2, 1), Dragon Shrine quiz
/// (1, 1, 2, 1, 2), S.S. Ticket, Radio Card quiz (Y, Y, N, Y, N), and Blue.
pub const CRYSTAL_PROMPTS: &[PromptRule] = &[
    // C1: Whitney gives Plain Badge on a second talk after crying stops.
    PromptRule {
        id: "c1_whitney_second_talk",
        milestone: "C1",
        map: "GOLDENROD_GYM",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "PLAINBADGE",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ContinueTalk,
    },
    // C2: Floria beside Sudowoodo, then Flower Shop for Squirtbottle.
    PromptRule {
        id: "c2_floria_route_36",
        milestone: "C2",
        map: "ROUTE_36",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "FLOWER",
        requires_flags: &[],
        forbids_flags: &["got_squirtbottle"],
        answer: PromptAnswer::ContinueTalk,
    },
    PromptRule {
        id: "c2_flower_shop_squirtbottle",
        milestone: "C2",
        map: "GOLDENROD_FLOWER_SHOP",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "SQUIRTBOTTLE",
        requires_flags: &[],
        forbids_flags: &["got_squirtbottle"],
        answer: PromptAnswer::ContinueTalk,
    },
    // C3: Use Squirtbottle on Sudowoodo.
    PromptRule {
        id: "c3_sudowoodo_water",
        milestone: "C3",
        map: "ROUTE_36",
        step: None,
        kind: PromptKind::YesNo,
        match_token: "SQUIRTBOTTLE",
        requires_flags: &[],
        forbids_flags: &["cleared_sudowoodo"],
        answer: PromptAnswer::Yes,
    },
    // C5: Dance Theater gentleman awards HM03 Surf after beating all five.
    PromptRule {
        id: "c5_dance_theater_surf",
        milestone: "C5",
        map: "DANCE_THEATER",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "SURF",
        requires_flags: &[],
        forbids_flags: &["got_hm03_surf"],
        answer: PromptAnswer::ContinueTalk,
    },
    // C9: Cianwood Pharmacy hands over SecretPotion.
    PromptRule {
        id: "c9_cianwood_pharmacy_potion",
        milestone: "C9",
        map: "CIANWOOD_PHARMACY",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "SECRETPOTION",
        requires_flags: &[],
        forbids_flags: &["got_secretpotion"],
        answer: PromptAnswer::ContinueTalk,
    },
    // C12: Hand SecretPotion to Jasmine in Lighthouse 6F.
    PromptRule {
        id: "c12_jasmine_secretpotion",
        milestone: "C12",
        map: "OLIVINE_LIGHTHOUSE_6F",
        step: None,
        kind: PromptKind::YesNo,
        match_token: "SECRETPOTION",
        requires_flags: &["got_secretpotion"],
        forbids_flags: &["gave_secretpotion_to_jasmine"],
        answer: PromptAnswer::Yes,
    },
    // C13: Agree to help Lance at Lake of Rage.
    PromptRule {
        id: "c13_lance_lake_of_rage_help",
        milestone: "C13",
        map: "LAKE_OF_RAGE",
        step: None,
        kind: PromptKind::YesNo,
        match_token: "HELP",
        requires_flags: &[],
        forbids_flags: &["lance_agreed_to_help"],
        answer: PromptAnswer::Yes,
    },
    // C14: Team Rocket Hideout passwords and second talks.
    // Tokens are strictly disjoint across B2F/B3F so flag order never causes ambiguity.
    PromptRule {
        id: "c14_rocket_grunt_password_1",
        milestone: "C14",
        map: "TEAM_ROCKET_BASE_B3F",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "SLOWPOKETAIL",
        requires_flags: &[],
        forbids_flags: &["rocket_password_1"],
        answer: PromptAnswer::ContinueTalk,
    },
    PromptRule {
        id: "c14_rocket_grunt_password_2",
        milestone: "C14",
        map: "TEAM_ROCKET_BASE_B3F",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "RATICATE",
        requires_flags: &[],
        forbids_flags: &["rocket_password_2"],
        answer: PromptAnswer::ContinueTalk,
    },
    PromptRule {
        id: "c14_rocket_murkrow_password",
        milestone: "C14",
        map: "TEAM_ROCKET_BASE_B3F",
        step: None,
        kind: PromptKind::Password,
        match_token: "HAIL GIOVANNI",
        requires_flags: &[],
        forbids_flags: &["rocket_murkrow_password"],
        answer: PromptAnswer::ContinueTalk,
    },
    PromptRule {
        id: "c14_rocket_b2f_door",
        milestone: "C14",
        map: "TEAM_ROCKET_BASE_B2F",
        step: None,
        kind: PromptKind::Password,
        match_token: "PASSWORD",
        requires_flags: &["rocket_murkrow_password"],
        forbids_flags: &["rocket_b2f_door_open"],
        answer: PromptAnswer::ContinueTalk,
    },
    PromptRule {
        id: "c14_rocket_b3f_office_door",
        milestone: "C14",
        map: "TEAM_ROCKET_BASE_B3F",
        step: None,
        kind: PromptKind::Password,
        match_token: "PASSWORD",
        requires_flags: &["rocket_password_1", "rocket_password_2"],
        forbids_flags: &["rocket_b3f_office_open"],
        answer: PromptAnswer::ContinueTalk,
    },
    // C17: Goldenrod Underground switch order: 3, 2, 1.
    PromptRule {
        id: "c17_underground_switch_3",
        milestone: "C17",
        map: "GOLDENROD_UNDERGROUND_SWITCH_ROOM_ENTRANCES",
        step: Some(1),
        kind: PromptKind::SwitchOrder,
        match_token: "SWITCH",
        requires_flags: &[],
        forbids_flags: &["got_card_key"],
        answer: PromptAnswer::Yes,
    },
    PromptRule {
        id: "c17_underground_switch_2",
        milestone: "C17",
        map: "GOLDENROD_UNDERGROUND_SWITCH_ROOM_ENTRANCES",
        step: Some(2),
        kind: PromptKind::SwitchOrder,
        match_token: "SWITCH",
        requires_flags: &[],
        forbids_flags: &["got_card_key"],
        answer: PromptAnswer::Yes,
    },
    PromptRule {
        id: "c17_underground_switch_1",
        milestone: "C17",
        map: "GOLDENROD_UNDERGROUND_SWITCH_ROOM_ENTRANCES",
        step: Some(3),
        kind: PromptKind::SwitchOrder,
        match_token: "SWITCH",
        requires_flags: &[],
        forbids_flags: &["got_card_key"],
        answer: PromptAnswer::Yes,
    },
    // C22: Dragon Shrine five-question quiz (rows 1, 1, 2, 1, 2).
    PromptRule {
        id: "c22_dragon_shrine_q1",
        milestone: "C22",
        map: "DRAGON_SHRINE",
        step: Some(1),
        kind: PromptKind::QuizAnswer,
        match_token: "PAL",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ChoiceRow(1),
    },
    PromptRule {
        id: "c22_dragon_shrine_q2",
        milestone: "C22",
        map: "DRAGON_SHRINE",
        step: Some(2),
        kind: PromptKind::QuizAnswer,
        match_token: "STRATEGY",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ChoiceRow(1),
    },
    PromptRule {
        id: "c22_dragon_shrine_q3",
        milestone: "C22",
        map: "DRAGON_SHRINE",
        step: Some(3),
        kind: PromptKind::QuizAnswer,
        match_token: "ANYBODY",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ChoiceRow(2),
    },
    PromptRule {
        id: "c22_dragon_shrine_q4",
        milestone: "C22",
        map: "DRAGON_SHRINE",
        step: Some(4),
        kind: PromptKind::QuizAnswer,
        match_token: "LOVE",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ChoiceRow(1),
    },
    PromptRule {
        id: "c22_dragon_shrine_q5",
        milestone: "C22",
        map: "DRAGON_SHRINE",
        step: Some(5),
        kind: PromptKind::QuizAnswer,
        match_token: "BOTH",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ChoiceRow(2),
    },
    // K1: Elm hands over S.S. Ticket.
    PromptRule {
        id: "k1_elms_lab_ss_ticket",
        milestone: "K1",
        map: "ELMS_LAB",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "S.S.TICKET",
        requires_flags: &[],
        forbids_flags: &["got_ss_ticket"],
        answer: PromptAnswer::ContinueTalk,
    },
    // K9: Goldenrod Radio Tower 1F Radio Card quiz (Yes, Yes, No, Yes, No).
    PromptRule {
        id: "k9_radio_quiz_1",
        milestone: "K9",
        map: "RADIO_TOWER_1F",
        step: Some(1),
        kind: PromptKind::QuizAnswer,
        match_token: "TOWN MAP",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::Yes,
    },
    PromptRule {
        id: "k9_radio_quiz_2",
        milestone: "K9",
        map: "RADIO_TOWER_1F",
        step: Some(2),
        kind: PromptKind::QuizAnswer,
        match_token: "NIDORINA",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::Yes,
    },
    PromptRule {
        id: "k9_radio_quiz_3",
        milestone: "K9",
        map: "RADIO_TOWER_1F",
        step: Some(3),
        kind: PromptKind::QuizAnswer,
        match_token: "KURT",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::No,
    },
    PromptRule {
        id: "k9_radio_quiz_4",
        milestone: "K9",
        map: "RADIO_TOWER_1F",
        step: Some(4),
        kind: PromptKind::QuizAnswer,
        match_token: "MAGIKARP",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::Yes,
    },
    PromptRule {
        id: "k9_radio_quiz_5",
        milestone: "K9",
        map: "RADIO_TOWER_1F",
        step: Some(5),
        kind: PromptKind::QuizAnswer,
        match_token: "OAK",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::No,
    },
    // K13: Talk to Blue on Cinnabar Island before Viridian Gym opens.
    PromptRule {
        id: "k13_cinnabar_blue",
        milestone: "K13",
        map: "CINNABAR_ISLAND",
        step: None,
        kind: PromptKind::SecondTalk,
        match_token: "GYM",
        requires_flags: &[],
        forbids_flags: &[],
        answer: PromptAnswer::ContinueTalk,
    },
];

/// Evaluate a Crystal 1.1 screen against `CRYSTAL_PROMPTS`, failing closed on
/// anything unknown, unread, or ambiguous.
pub fn decide_crystal_prompt(ctx: &PromptContext<'_>) -> PromptDecision {
    decide_prompt(CRYSTAL_PROMPTS, ctx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{prompt::HandOverReason, story::StoryFacts};
    use std::collections::BTreeSet;

    fn lines(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn crystal_prompt_ids_are_unique_and_cover_required_milestones() {
        let mut ids = BTreeSet::new();
        for rule in CRYSTAL_PROMPTS {
            assert!(ids.insert(rule.id), "duplicate rule id {}", rule.id);
        }
        for milestone in [
            "C1", "C2", "C3", "C5", "C9", "C12", "C13", "C14", "C17", "C22", "K1", "K9", "K13",
        ] {
            assert!(
                CRYSTAL_PROMPTS
                    .iter()
                    .any(|rule| rule.milestone == milestone),
                "missing milestone {milestone}"
            );
        }
    }

    #[test]
    fn key_crystal_prompts_answer_correctly_and_unknowns_hand_over() {
        let mut story = StoryFacts::default();
        story.flags.insert("got_squirtbottle".into(), false);
        story.flags.insert("cleared_sudowoodo".into(), false);
        story.flags.insert("got_hm03_surf".into(), false);
        story.flags.insert("got_secretpotion".into(), false);

        // Whitney second talk.
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C1",
                map: Some("GOLDENROD_GYM"),
                step: None,
                screen_text: &lines(&["Here is PLAINBADGE"]),
                story: Some(&story),
            }),
            PromptDecision::Answer {
                rule_id: "c1_whitney_second_talk".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );

        // Flower shop.
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C2",
                map: Some("GOLDENROD_FLOWER_SHOP"),
                step: None,
                screen_text: &lines(&["Take SQUIRTBOTTLE"]),
                story: Some(&story),
            }),
            PromptDecision::Answer {
                rule_id: "c2_flower_shop_squirtbottle".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );

        // Kimono Girls Surf reward.
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C5",
                map: Some("DANCE_THEATER"),
                step: None,
                screen_text: &lines(&["Take HM03 SURF"]),
                story: Some(&story),
            }),
            PromptDecision::Answer {
                rule_id: "c5_dance_theater_surf".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );

        // Cianwood Pharmacy SecretPotion.
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C9",
                map: Some("CIANWOOD_PHARMACY"),
                step: None,
                screen_text: &lines(&["SECRETPOTION"]),
                story: Some(&story),
            }),
            PromptDecision::Answer {
                rule_id: "c9_cianwood_pharmacy_potion".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );

        // Dragon Shrine quiz rows 1, 1, 2, 1, 2.
        for (step, choice, expected_row) in [
            (1, "Pal Underling", 1),
            (2, "Strategy Cheating", 1),
            (3, "Anybody Weak", 2),
            (4, "Love Violence", 1),
            (5, "Both Strong Weak", 2),
        ] {
            assert_eq!(
                decide_crystal_prompt(&PromptContext {
                    milestone: "C22",
                    map: Some("DRAGON_SHRINE"),
                    step: Some(step),
                    screen_text: &lines(&[choice]),
                    story: None,
                }),
                PromptDecision::Answer {
                    rule_id: format!("c22_dragon_shrine_q{step}"),
                    kind: PromptKind::QuizAnswer,
                    answer: PromptAnswer::ChoiceRow(expected_row),
                }
            );
        }

        // Radio Card quiz: Yes, Yes, No, Yes, No.
        for (step, token, expected) in [
            (1, "TOWN MAP", PromptAnswer::Yes),
            (2, "NIDORINA", PromptAnswer::Yes),
            (3, "KURT", PromptAnswer::No),
            (4, "MAGIKARP", PromptAnswer::Yes),
            (5, "OAK", PromptAnswer::No),
        ] {
            assert_eq!(
                decide_crystal_prompt(&PromptContext {
                    milestone: "K9",
                    map: Some("RADIO_TOWER_1F"),
                    step: Some(step),
                    screen_text: &lines(&[token]),
                    story: None,
                }),
                PromptDecision::Answer {
                    rule_id: format!("k9_radio_quiz_{step}"),
                    kind: PromptKind::QuizAnswer,
                    answer: expected,
                }
            );
        }

        // Rocket Hideout B2F/B3F rules are never ambiguous regardless of flag order.
        let mut rocket = StoryFacts::default();
        rocket.flags.insert("rocket_murkrow_password".into(), true);
        rocket.flags.insert("rocket_password_1".into(), false);
        rocket.flags.insert("rocket_password_2".into(), false);
        rocket.flags.insert("rocket_b2f_door_open".into(), false);
        rocket.flags.insert("rocket_b3f_office_open".into(), false);
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C14",
                map: Some("TEAM_ROCKET_BASE_B2F"),
                step: None,
                screen_text: &lines(&["PASSWORD"]),
                story: Some(&rocket),
            }),
            PromptDecision::Answer {
                rule_id: "c14_rocket_b2f_door".into(),
                kind: PromptKind::Password,
                answer: PromptAnswer::ContinueTalk,
            }
        );
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C14",
                map: Some("TEAM_ROCKET_BASE_B3F"),
                step: None,
                screen_text: &lines(&["SLOWPOKETAIL"]),
                story: Some(&rocket),
            }),
            PromptDecision::Answer {
                rule_id: "c14_rocket_grunt_password_1".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C14",
                map: Some("TEAM_ROCKET_BASE_B3F"),
                step: None,
                screen_text: &lines(&["RATICATE"]),
                story: Some(&rocket),
            }),
            PromptDecision::Answer {
                rule_id: "c14_rocket_grunt_password_2".into(),
                kind: PromptKind::SecondTalk,
                answer: PromptAnswer::ContinueTalk,
            }
        );

        // Unknown question never gets answered.
        assert_eq!(
            decide_crystal_prompt(&PromptContext {
                milestone: "C1",
                map: Some("GOLDENROD_GYM"),
                step: None,
                screen_text: &lines(&["Delete your save?"]),
                story: Some(&story),
            }),
            PromptDecision::HandOver {
                reason: HandOverReason::UnmappedPrompt,
            }
        );
    }
}
