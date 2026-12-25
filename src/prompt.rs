//! Game-neutral milestone-scoped prompt and choice contracts (#162).
//!
//! Adapters supply factual `PromptRule` tables bound to `(milestone, map,
//! optional step, optional story flag gates, match token)`. Decision logic is
//! strictly fail-closed: unreadable screens, missing story flags, unknown
//! milestones, unmapped prompts, and ambiguous matches always return
//! `PromptDecision::HandOver` so nothing blindly presses A on an unknown menu
//! or question.

use crate::story::StoryFacts;
use serde::{Deserialize, Serialize};

/// Category of scripted prompt or interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptKind {
    SecondTalk,
    YesNo,
    ChoiceIndex,
    Password,
    SwitchOrder,
    QuizAnswer,
}

/// Typed action authorized by a matched rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptAnswer {
    ContinueTalk,
    Yes,
    No,
    /// 1-indexed menu row (matching `docs/roads.md`, e.g. Dragon Shrine 1,1,2,1,2).
    ChoiceRow(u8),
    LeaveAlone,
}

impl PromptAnswer {
    /// Convert a 1-indexed `ChoiceRow` to a 0-indexed menu cursor offset.
    pub const fn zero_based_row(self) -> Option<u8> {
        match self {
            Self::ChoiceRow(row) if row >= 1 => Some(row - 1),
            _ => None,
        }
    }
}

/// One allowed milestone-scoped prompt rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptRule {
    pub id: &'static str,
    pub milestone: &'static str,
    pub map: &'static str,
    /// Optional 1-indexed step for ordered sequences (quizzes, switch order).
    pub step: Option<u8>,
    pub kind: PromptKind,
    /// Minimal case-insensitive normalized substring identifying the prompt.
    pub match_token: &'static str,
    /// Story flags that must all be known `true` for this rule to apply.
    pub requires_flags: &'static [&'static str],
    /// Story flags that must all be known `false` for this rule to apply.
    pub forbids_flags: &'static [&'static str],
    pub answer: PromptAnswer,
}

/// Context evaluated against a `PromptRule` table.
#[derive(Debug, Clone, Copy)]
pub struct PromptContext<'a> {
    pub milestone: &'a str,
    pub map: Option<&'a str>,
    pub step: Option<u8>,
    pub screen_text: &'a [String],
    pub story: Option<&'a StoryFacts>,
}

/// Why `decide_prompt` stopped and handed control back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandOverReason {
    MissingMilestone,
    UnknownMap,
    UnreadableScreen,
    MissingStoryState,
    UnmappedPrompt,
    AmbiguousPrompt { matches: Vec<String> },
}

/// Outcome of matching a screen against milestone-scoped rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptDecision {
    Answer {
        rule_id: String,
        kind: PromptKind,
        answer: PromptAnswer,
    },
    HandOver {
        reason: HandOverReason,
    },
}

/// Collapse tile-map screen lines into a single uppercased space-delimited string.
pub fn normalize_screen_text(lines: &[String]) -> String {
    lines
        .iter()
        .flat_map(|line| line.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

/// Choose an answer ONLY when exactly one milestone/map/step/flag-gated rule
/// matches the normalized screen text. Everything else returns `HandOver`.
pub fn decide_prompt(rules: &[PromptRule], ctx: &PromptContext<'_>) -> PromptDecision {
    let normalized = normalize_screen_text(ctx.screen_text);
    if normalized.is_empty() {
        return PromptDecision::HandOver {
            reason: HandOverReason::UnreadableScreen,
        };
    }
    let Some(map) = ctx.map else {
        return PromptDecision::HandOver {
            reason: HandOverReason::UnknownMap,
        };
    };
    let milestone_rules: Vec<&PromptRule> = rules
        .iter()
        .filter(|rule| rule.milestone == ctx.milestone)
        .collect();
    if milestone_rules.is_empty() {
        return PromptDecision::HandOver {
            reason: HandOverReason::MissingMilestone,
        };
    }

    let mut matched = Vec::new();
    let mut missing_state = false;

    for rule in milestone_rules {
        if rule.map != map {
            continue;
        }
        if let Some(expected_step) = rule.step
            && ctx.step != Some(expected_step)
        {
            continue;
        }
        let token = rule.match_token.trim().to_uppercase();
        if token.is_empty() || !normalized.contains(&token) {
            continue;
        }
        if !rule.requires_flags.is_empty() || !rule.forbids_flags.is_empty() {
            let Some(story) = ctx.story else {
                missing_state = true;
                continue;
            };
            let mut flags_ok = true;
            for name in rule.requires_flags {
                match story.flag(name) {
                    Some(true) => {}
                    Some(false) => {
                        flags_ok = false;
                        break;
                    }
                    None => {
                        missing_state = true;
                        flags_ok = false;
                        break;
                    }
                }
            }
            if flags_ok {
                for name in rule.forbids_flags {
                    match story.flag(name) {
                        Some(false) => {}
                        Some(true) => {
                            flags_ok = false;
                            break;
                        }
                        None => {
                            missing_state = true;
                            flags_ok = false;
                            break;
                        }
                    }
                }
            }
            if !flags_ok {
                continue;
            }
        }
        matched.push(rule);
    }

    match matched.as_slice() {
        [only] => PromptDecision::Answer {
            rule_id: only.id.to_owned(),
            kind: only.kind,
            answer: only.answer,
        },
        [] if missing_state => PromptDecision::HandOver {
            reason: HandOverReason::MissingStoryState,
        },
        [] => PromptDecision::HandOver {
            reason: HandOverReason::UnmappedPrompt,
        },
        many => PromptDecision::HandOver {
            reason: HandOverReason::AmbiguousPrompt {
                matches: many.iter().map(|rule| rule.id.to_owned()).collect(),
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_RULES: [PromptRule; 3] = [
        PromptRule {
            id: "quiz_1",
            milestone: "C22",
            map: "DRAGON_SHRINE",
            step: Some(1),
            kind: PromptKind::QuizAnswer,
            match_token: "QUESTION",
            requires_flags: &[],
            forbids_flags: &[],
            answer: PromptAnswer::ChoiceRow(1),
        },
        PromptRule {
            id: "quiz_2",
            milestone: "C22",
            map: "DRAGON_SHRINE",
            step: Some(2),
            kind: PromptKind::QuizAnswer,
            match_token: "QUESTION",
            requires_flags: &[],
            forbids_flags: &[],
            answer: PromptAnswer::ChoiceRow(2),
        },
        PromptRule {
            id: "gated",
            milestone: "C14",
            map: "TEAM_ROCKET_BASE_B3F",
            step: None,
            kind: PromptKind::Password,
            match_token: "PASSWORD",
            requires_flags: &["rocket_password_1", "rocket_password_2"],
            forbids_flags: &["cleared_rocket_hideout"],
            answer: PromptAnswer::ContinueTalk,
        },
    ];

    fn screen(rows: &[&str]) -> Vec<String> {
        rows.iter().map(|row| (*row).to_owned()).collect()
    }

    #[test]
    fn ordered_quiz_and_fail_closed_cases_work() {
        let lines = screen(&["  Question   one  ", "Option A  Option B"]);
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C22",
                    map: Some("DRAGON_SHRINE"),
                    step: Some(1),
                    screen_text: &lines,
                    story: None,
                },
            ),
            PromptDecision::Answer {
                rule_id: "quiz_1".into(),
                kind: PromptKind::QuizAnswer,
                answer: PromptAnswer::ChoiceRow(1),
            }
        );
        assert_eq!(PromptAnswer::ChoiceRow(2).zero_based_row(), Some(1));
        assert_eq!(PromptAnswer::Yes.zero_based_row(), None);

        // Wrong or missing step fails closed.
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C22",
                    map: Some("DRAGON_SHRINE"),
                    step: Some(3),
                    screen_text: &lines,
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::UnmappedPrompt,
            }
        );

        // Unknown screen / milestone / map / blank screen all hand over.
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C22",
                    map: Some("DRAGON_SHRINE"),
                    step: Some(1),
                    screen_text: &screen(&["   "]),
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::UnreadableScreen,
            }
        );
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "NOPE",
                    map: Some("DRAGON_SHRINE"),
                    step: Some(1),
                    screen_text: &lines,
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::MissingMilestone,
            }
        );
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C22",
                    map: None,
                    step: Some(1),
                    screen_text: &lines,
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::UnknownMap,
            }
        );
    }

    #[test]
    fn missing_story_flags_hand_over_instead_of_answering() {
        let pw = screen(&["Enter password"]);
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C14",
                    map: Some("TEAM_ROCKET_BASE_B3F"),
                    step: None,
                    screen_text: &pw,
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::MissingStoryState,
            }
        );

        let mut story = StoryFacts::default();
        story.flags.insert("rocket_password_1".into(), true);
        story.flags.insert("rocket_password_2".into(), true);
        // `cleared_rocket_hideout` still unread -> hand over!
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C14",
                    map: Some("TEAM_ROCKET_BASE_B3F"),
                    step: None,
                    screen_text: &pw,
                    story: Some(&story),
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::MissingStoryState,
            }
        );

        story.flags.insert("cleared_rocket_hideout".into(), false);
        assert_eq!(
            decide_prompt(
                &TEST_RULES,
                &PromptContext {
                    milestone: "C14",
                    map: Some("TEAM_ROCKET_BASE_B3F"),
                    step: None,
                    screen_text: &pw,
                    story: Some(&story),
                },
            ),
            PromptDecision::Answer {
                rule_id: "gated".into(),
                kind: PromptKind::Password,
                answer: PromptAnswer::ContinueTalk,
            }
        );
    }

    #[test]
    fn ambiguous_matches_hand_over() {
        const DUP: [PromptRule; 2] = [
            PromptRule {
                id: "one",
                milestone: "C1",
                map: "GOLDENROD_GYM",
                step: None,
                kind: PromptKind::SecondTalk,
                match_token: "BADGE",
                requires_flags: &[],
                forbids_flags: &[],
                answer: PromptAnswer::ContinueTalk,
            },
            PromptRule {
                id: "two",
                milestone: "C1",
                map: "GOLDENROD_GYM",
                step: None,
                kind: PromptKind::YesNo,
                match_token: "PLAIN",
                requires_flags: &[],
                forbids_flags: &[],
                answer: PromptAnswer::Yes,
            },
        ];
        assert_eq!(
            decide_prompt(
                &DUP,
                &PromptContext {
                    milestone: "C1",
                    map: Some("GOLDENROD_GYM"),
                    step: None,
                    screen_text: &screen(&["PLAIN BADGE"]),
                    story: None,
                },
            ),
            PromptDecision::HandOver {
                reason: HandOverReason::AmbiguousPrompt {
                    matches: vec!["one".into(), "two".into()],
                },
            }
        );
    }
}
