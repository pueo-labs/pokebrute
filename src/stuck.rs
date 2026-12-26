//! Progress-based stuck detection and bounded escalating recovery (#150).
//!
//! Real progress is fingerprinted from badges, story flags, team composition
//! (species, level, moves, egg flag), bag contents, and the growing set of
//! visited maps. HP, current tile coordinates, clock/frame counters, and time
//! of day are intentionally excluded so pacing, healing, or waiting never look
//! like progress.
//!
//! Six decisions without a fingerprint change mark the run stuck. Failed
//! choices at that stalled fingerprint are never offered twice, and recovery
//! escalates in fixed order, failing closed at `HandOverToPlayer`.

use crate::observation::{Observation, Story};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Number of decisions without real progress before a run is considered stuck.
pub const STUCK_DECISION_THRESHOLD: u32 = 6;

/// `(species_index, level, sorted_move_ids, egg)` used in `ProgressFingerprint`.
pub type TeamMemberSignature = (u8, u8, [u8; 4], bool);

/// Canonical snapshot of real run progress. Excludes HP, `(x, y)` position,
/// clock/frame counts, and `time_of_day`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressFingerprint {
    pub badges: Option<u16>,
    pub story: Option<Story>,
    pub story_flags: Option<BTreeMap<String, bool>>,
    /// Sorted member progress signatures.
    pub team: Option<Vec<TeamMemberSignature>>,
    /// Item id -> total count across readable bag pockets.
    pub bag: Option<BTreeMap<u8, u8>>,
    /// Monotonically growing set of maps ever visited.
    pub visited_maps: BTreeSet<String>,
}

/// Compute the progress fingerprint for `observation`, merging its current map
/// into `prior_visited` when known. Unread fields stay `None`.
pub fn progress_fingerprint(
    observation: &Observation,
    prior_visited: &BTreeSet<String>,
) -> ProgressFingerprint {
    let badges = match observation.story_facts.as_ref() {
        Some(facts) => match (facts.johto_badges, facts.kanto_badges) {
            (Some(j), Some(k)) => Some(u16::from(j) | (u16::from(k) << 8)),
            // Partial badge read stays unread so a torn Kanto/Johto byte never
            // truncates or looks like progress.
            (Some(_), None) | (None, Some(_)) => None,
            (None, None) => observation.player.as_ref().map(|p| u16::from(p.badges)),
        },
        None => observation.player.as_ref().map(|p| u16::from(p.badges)),
    };

    let story_flags = observation.story_facts.as_ref().map(|facts| {
        facts
            .flags
            .iter()
            .map(|(k, &v)| (k.clone(), v))
            .collect::<BTreeMap<_, _>>()
    });

    let team = observation.party.as_ref().map(|party| {
        let mut members: Vec<TeamMemberSignature> = party
            .iter()
            .map(|mon| {
                let mut moves = mon.moves.ids;
                moves.sort_unstable();
                (mon.species_index, mon.level, moves, mon.egg)
            })
            .collect();
        members.sort_unstable();
        members
    });

    let bag = if let Some(pockets) = observation.pockets.as_ref() {
        // Require all represented pockets to be read; a torn `None` pocket must
        // stay unread rather than looking like an empty pocket.
        match (
            pockets.items.as_ref(),
            pockets.balls.as_ref(),
            pockets.key_items.as_ref(),
        ) {
            (Some(items), Some(balls), Some(key_items)) => {
                let mut counts = BTreeMap::new();
                for stack in items {
                    *counts.entry(stack.item).or_insert(0u8) = counts
                        .get(&stack.item)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(stack.count);
                }
                for stack in balls {
                    *counts.entry(stack.item).or_insert(0u8) = counts
                        .get(&stack.item)
                        .copied()
                        .unwrap_or(0)
                        .saturating_add(stack.count);
                }
                for &item in key_items {
                    counts.entry(item).or_insert(1);
                }
                Some(counts)
            }
            _ => None,
        }
    } else {
        observation.bag.as_ref().map(|bag| {
            let mut counts = BTreeMap::new();
            for stack in &bag.balls {
                *counts.entry(stack.item).or_insert(0u8) = counts
                    .get(&stack.item)
                    .copied()
                    .unwrap_or(0)
                    .saturating_add(stack.count);
            }
            for &item in &bag.key_items {
                counts.entry(item).or_insert(1);
            }
            counts
        })
    };

    let mut visited_maps = prior_visited.clone();
    if let Some(map) = observation
        .location
        .as_ref()
        .and_then(|loc| loc.map.as_deref())
    {
        visited_maps.insert(map.to_owned());
    }

    ProgressFingerprint {
        badges,
        story: observation.story,
        story_flags,
        team,
        bag,
        visited_maps,
    }
}

/// Merge `next` into `prev` so an unread (`None`) field or omitted story flag
/// never overwrites a previously known value or counts as progress.
fn merge_fingerprint(
    prev: &ProgressFingerprint,
    next: &ProgressFingerprint,
) -> ProgressFingerprint {
    let badges = next.badges.or(prev.badges);
    let story = next.story.or(prev.story);
    let story_flags = match (&prev.story_flags, &next.story_flags) {
        (Some(old), Some(new)) => {
            let mut merged = old.clone();
            for (k, &v) in new {
                merged.insert(k.clone(), v);
            }
            Some(merged)
        }
        (Some(old), None) => Some(old.clone()),
        (None, Some(new)) => Some(new.clone()),
        (None, None) => None,
    };
    let team = next.team.clone().or_else(|| prev.team.clone());
    let bag = next.bag.clone().or_else(|| prev.bag.clone());
    let mut visited_maps = prev.visited_maps.clone();
    visited_maps.extend(next.visited_maps.iter().cloned());
    ProgressFingerprint {
        badges,
        story,
        story_flags,
        team,
        bag,
        visited_maps,
    }
}

/// Fixed escalating recovery order specified by #150.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryTier {
    SettleScreen,
    ReplanWalk,
    Heal,
    TrainOrChangePlan,
    TakeAnotherOption,
    RestoreLastCheckpointSideCopy,
    ContinueFromAnotherRun,
    HandOverToPlayer,
}

impl RecoveryTier {
    pub const ORDER: [RecoveryTier; 8] = [
        Self::SettleScreen,
        Self::ReplanWalk,
        Self::Heal,
        Self::TrainOrChangePlan,
        Self::TakeAnotherOption,
        Self::RestoreLastCheckpointSideCopy,
        Self::ContinueFromAnotherRun,
        Self::HandOverToPlayer,
    ];
}

/// Result of one decision observation passed to `StuckDetector`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StuckStatus {
    Progressing,
    Waiting {
        stalled_decisions: u32,
    },
    Stuck {
        stalled_decisions: u32,
        next_tier: RecoveryTier,
        tried: Vec<RecoveryTier>,
        excluded_choices: Vec<String>,
    },
}

/// Tracks real progress across decisions, suppresses repeated failed choices,
/// and escalates recovery tiers in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StuckDetector {
    threshold: u32,
    last_fingerprint: Option<ProgressFingerprint>,
    visited_maps: BTreeSet<String>,
    stalled_decisions: u32,
    failed_choices: BTreeSet<String>,
    tried_tiers: Vec<RecoveryTier>,
    next_tier_idx: usize,
}

impl Default for StuckDetector {
    fn default() -> Self {
        Self::new(STUCK_DECISION_THRESHOLD)
    }
}

impl StuckDetector {
    pub fn new(threshold: u32) -> Self {
        Self {
            threshold: threshold.max(1),
            last_fingerprint: None,
            visited_maps: BTreeSet::new(),
            stalled_decisions: 0,
            failed_choices: BTreeSet::new(),
            tried_tiers: Vec::new(),
            next_tier_idx: 0,
        }
    }

    pub fn stalled_decisions(&self) -> u32 {
        self.stalled_decisions
    }

    pub fn is_stuck(&self) -> bool {
        self.stalled_decisions >= self.threshold
    }

    pub fn failed_choices(&self) -> &BTreeSet<String> {
        &self.failed_choices
    }

    /// Filter out any choice label that already failed at the current stalled state.
    pub fn filter_choices<'a>(&self, choices: &'a [String]) -> Vec<&'a str> {
        choices
            .iter()
            .filter(|choice| !self.failed_choices.contains(*choice))
            .map(String::as_str)
            .collect()
    }

    /// Record one decision and its observation. Real progress resets the stall
    /// counter, failed-choice set, and recovery ladder. Unread (`None`) fields
    /// preserve prior known values and never count as progress.
    pub fn observe_decision(
        &mut self,
        observation: &Observation,
        choice_label: Option<&str>,
        choice_failed: bool,
    ) -> StuckStatus {
        let fp = progress_fingerprint(observation, &self.visited_maps);
        self.visited_maps.clone_from(&fp.visited_maps);

        let (progressed, next_state) = match &self.last_fingerprint {
            None => (true, fp),
            Some(prev) => {
                let merged = merge_fingerprint(prev, &fp);
                (&merged != prev, merged)
            }
        };
        if progressed {
            self.last_fingerprint = Some(next_state);
            self.stalled_decisions = 0;
            self.failed_choices.clear();
            self.tried_tiers.clear();
            self.next_tier_idx = 0;
            return StuckStatus::Progressing;
        }
        self.last_fingerprint = Some(next_state);

        if choice_failed && let Some(label) = choice_label {
            self.failed_choices.insert(label.to_owned());
        }
        self.stalled_decisions = self.stalled_decisions.saturating_add(1);
        if self.stalled_decisions < self.threshold {
            return StuckStatus::Waiting {
                stalled_decisions: self.stalled_decisions,
            };
        }

        let next_tier = RecoveryTier::ORDER
            .get(self.next_tier_idx)
            .copied()
            .unwrap_or(RecoveryTier::HandOverToPlayer);
        StuckStatus::Stuck {
            stalled_decisions: self.stalled_decisions,
            next_tier,
            tried: self.tried_tiers.clone(),
            excluded_choices: self.failed_choices.iter().cloned().collect(),
        }
    }

    /// Advance the recovery ladder after attempting `tier`.
    pub fn record_tier_attempt(&mut self, tier: RecoveryTier, recovered: bool) {
        if !self.tried_tiers.contains(&tier) {
            self.tried_tiers.push(tier);
        }
        if recovered {
            self.stalled_decisions = 0;
            self.failed_choices.clear();
            self.tried_tiers.clear();
            self.next_tier_idx = 0;
        } else if self.next_tier_idx + 1 < RecoveryTier::ORDER.len() {
            self.next_tier_idx += 1;
        }
    }

    pub fn tried_tiers(&self) -> &[RecoveryTier] {
        &self.tried_tiers
    }
}

/// Action hook executed by `run_recovery_ladder` for each tier.
pub trait RecoveryActions {
    /// Attempt `tier`; return `true` when the run recovered, `false` to
    /// escalate to the next tier.
    fn try_tier(&mut self, tier: RecoveryTier, excluded_choices: &[String]) -> bool;
}

/// Summary returned when `run_recovery_ladder` finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    pub recovered_by: Option<RecoveryTier>,
    pub handed_over: bool,
    pub tried: Vec<RecoveryTier>,
}

/// Escalate through recovery tiers in fixed order until one recovers or the
/// ladder fails closed at `RecoveryTier::HandOverToPlayer`.
pub fn run_recovery_ladder(
    detector: &mut StuckDetector,
    actions: &mut impl RecoveryActions,
) -> RecoveryReport {
    let mut tried = Vec::new();
    while detector.next_tier_idx < RecoveryTier::ORDER.len() {
        let tier = RecoveryTier::ORDER[detector.next_tier_idx];
        tried.push(tier);
        if tier == RecoveryTier::HandOverToPlayer {
            detector.record_tier_attempt(tier, false);
            return RecoveryReport {
                recovered_by: None,
                handed_over: true,
                tried,
            };
        }
        let excluded: Vec<String> = detector.failed_choices.iter().cloned().collect();
        let recovered = actions.try_tier(tier, &excluded);
        detector.record_tier_attempt(tier, recovered);
        if recovered {
            return RecoveryReport {
                recovered_by: Some(tier),
                handed_over: false,
                tried,
            };
        }
    }
    RecoveryReport {
        recovered_by: None,
        handed_over: true,
        tried,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        game::Game,
        observation::{Location, Player, TimeOfDay},
        testkit::{mon, overworld},
    };

    fn obs(map: &str, x: u8, y: u8, hp: u16, level: u8, badges: u8, frame: u64) -> Observation {
        let mut lead = mon(155, [0x12, 0x34], hp);
        lead.level = level;
        let mut o = overworld(vec![lead], 5);
        o.game_id = Game::Crystal.id().into();
        o.frame = frame;
        o.location = Some(Location {
            map_group: Some(24),
            map_id: 3,
            map: Some(map.into()),
            x,
            y,
        });
        o.player = Some(Player {
            name: "A".into(),
            trainer_id: 1,
            money: 1000,
            badges,
        });
        o.story = Some(Story::default());
        o.time_of_day = Some(TimeOfDay::Morning);
        o
    }

    #[test]
    fn fingerprint_ignores_hp_position_clock_and_time_of_day() {
        let mut det = StuckDetector::default();
        let first = obs("ROUTE_29", 10, 10, 20, 5, 0, 100);
        assert_eq!(
            det.observe_decision(&first, Some("walk"), false),
            StuckStatus::Progressing
        );

        // Varying HP, position, frame clock, and time of day on the same map
        // must NOT count as progress; decision 6 triggers Stuck.
        for i in 1..STUCK_DECISION_THRESHOLD {
            let mut same = obs(
                "ROUTE_29",
                10 + i as u8,
                10,
                20 - i as u16,
                5,
                0,
                100 + i as u64 * 500,
            );
            same.time_of_day = Some(if i % 2 == 0 {
                TimeOfDay::Day
            } else {
                TimeOfDay::Night
            });
            let status = det.observe_decision(&same, Some("walk"), true);
            assert_eq!(
                status,
                StuckStatus::Waiting {
                    stalled_decisions: i
                }
            );
        }
        let sixth = obs("ROUTE_29", 20, 12, 10, 5, 0, 9999);
        match det.observe_decision(&sixth, Some("walk"), true) {
            StuckStatus::Stuck {
                stalled_decisions,
                next_tier,
                excluded_choices,
                ..
            } => {
                assert_eq!(stalled_decisions, STUCK_DECISION_THRESHOLD);
                assert_eq!(next_tier, RecoveryTier::SettleScreen);
                assert_eq!(excluded_choices, vec!["walk".to_owned()]);
            }
            other => panic!("expected Stuck, got {other:?}"),
        }

        // Failed choice "walk" is never offered twice.
        let candidates = vec!["walk".to_owned(), "heal".to_owned(), "train".to_owned()];
        assert_eq!(det.filter_choices(&candidates), vec!["heal", "train"]);
    }

    #[test]
    fn torn_none_fields_and_partial_pockets_do_not_reset_stuck_state() {
        use crate::{
            observation::ItemCount,
            story::{Pockets, StoryFacts},
        };

        let mut flags = BTreeMap::new();
        flags.insert("a".to_owned(), true);
        flags.insert("b".to_owned(), false);

        let mut full = obs("VIOLET_CITY", 10, 10, 25, 10, 1, 100);
        full.story_facts = Some(StoryFacts {
            flags,
            johto_badges: Some(1),
            kanto_badges: Some(1),
            pokegear_flags: None,
            indigo_fly_unlocked: None,
            weekday: None,
        });
        full.pockets = Some(Pockets {
            items: Some(vec![ItemCount {
                item: 0x12,
                count: 3,
            }]),
            balls: Some(vec![ItemCount {
                item: 0x04,
                count: 5,
            }]),
            key_items: Some(vec![0x3a]),
            tm_hms: None,
        });

        let mut det = StuckDetector::default();
        assert_eq!(
            det.observe_decision(&full, Some("walk"), false),
            StuckStatus::Progressing
        );
        for expected in 1..=3u32 {
            assert_eq!(
                det.observe_decision(&full, Some("walk"), true),
                StuckStatus::Waiting {
                    stalled_decisions: expected
                }
            );
        }

        // Torn observation: partial badge read, omitted story flag, unread
        // story/team/location, and a torn balls pocket while items/key_items read.
        let mut torn_flags = BTreeMap::new();
        torn_flags.insert("a".to_owned(), true);
        let mut torn = obs("VIOLET_CITY", 10, 10, 25, 10, 1, 200);
        torn.story = None;
        torn.party = None;
        torn.location = None;
        torn.bag = None;
        torn.story_facts = Some(StoryFacts {
            flags: torn_flags,
            johto_badges: Some(1),
            kanto_badges: None,
            pokegear_flags: None,
            indigo_fly_unlocked: None,
            weekday: None,
        });
        torn.pockets = Some(Pockets {
            items: Some(vec![ItemCount {
                item: 0x12,
                count: 3,
            }]),
            balls: None,
            key_items: Some(vec![0x3a]),
            tm_hms: None,
        });

        let torn_fp = progress_fingerprint(&torn, &BTreeSet::new());
        assert_eq!(torn_fp.badges, None);
        assert_eq!(torn_fp.bag, None);

        assert_eq!(
            det.observe_decision(&torn, Some("walk"), true),
            StuckStatus::Waiting {
                stalled_decisions: 4
            }
        );
        assert!(det.failed_choices().contains("walk"));

        // Returning to the full reading must not look like progress.
        assert_eq!(
            det.observe_decision(&full, Some("walk"), true),
            StuckStatus::Waiting {
                stalled_decisions: 5
            }
        );
        match det.observe_decision(&full, Some("walk"), true) {
            StuckStatus::Stuck {
                stalled_decisions,
                next_tier,
                excluded_choices,
                ..
            } => {
                assert_eq!(stalled_decisions, STUCK_DECISION_THRESHOLD);
                assert_eq!(next_tier, RecoveryTier::SettleScreen);
                assert_eq!(excluded_choices, vec!["walk".to_owned()]);
            }
            other => panic!("expected Stuck, got {other:?}"),
        }

        // A torn frame after a failed recovery tier must not wipe tried tiers.
        det.record_tier_attempt(RecoveryTier::SettleScreen, false);
        match det.observe_decision(&torn, Some("replan"), true) {
            StuckStatus::Stuck {
                stalled_decisions,
                next_tier,
                tried,
                excluded_choices,
            } => {
                assert_eq!(stalled_decisions, STUCK_DECISION_THRESHOLD + 1);
                assert_eq!(next_tier, RecoveryTier::ReplanWalk);
                assert_eq!(tried, vec![RecoveryTier::SettleScreen]);
                assert_eq!(
                    excluded_choices,
                    vec!["replan".to_owned(), "walk".to_owned()]
                );
            }
            other => panic!("expected Stuck after torn frame, got {other:?}"),
        }
    }

    #[test]
    fn ten_staged_failures_are_all_noticed_eight_recovered_and_fifteen_healthy_have_no_false_alarm()
    {
        struct ScriptedRecovery {
            succeed_on: Option<RecoveryTier>,
        }
        impl RecoveryActions for ScriptedRecovery {
            fn try_tier(&mut self, tier: RecoveryTier, _excluded_choices: &[String]) -> bool {
                self.succeed_on == Some(tier)
            }
        }

        // Ten staged failures: first eight recover automatically across tiers,
        // last two exhaust the ladder and hand over cleanly with full history.
        let scenarios: [Option<RecoveryTier>; 10] = [
            Some(RecoveryTier::SettleScreen),
            Some(RecoveryTier::SettleScreen),
            Some(RecoveryTier::ReplanWalk),
            Some(RecoveryTier::Heal),
            Some(RecoveryTier::TrainOrChangePlan),
            Some(RecoveryTier::TakeAnotherOption),
            Some(RecoveryTier::RestoreLastCheckpointSideCopy),
            Some(RecoveryTier::ContinueFromAnotherRun),
            None,
            None,
        ];
        let mut noticed = 0u32;
        let mut recovered = 0u32;
        let mut handed_over = 0u32;

        for succeed_on in scenarios {
            let mut det = StuckDetector::default();
            let base = obs("AZALEA_TOWN", 5, 5, 30, 16, 1, 100);
            assert_eq!(
                det.observe_decision(&base, Some("primary"), false),
                StuckStatus::Progressing
            );
            let mut stuck_seen = false;
            for step in 1..=STUCK_DECISION_THRESHOLD {
                let st = det.observe_decision(&base, Some("primary"), true);
                if matches!(st, StuckStatus::Stuck { .. }) {
                    assert_eq!(step, STUCK_DECISION_THRESHOLD);
                    stuck_seen = true;
                }
            }
            assert!(stuck_seen);
            noticed += 1;

            let mut actions = ScriptedRecovery { succeed_on };
            let report = run_recovery_ladder(&mut det, &mut actions);
            if report.handed_over {
                handed_over += 1;
                assert_eq!(report.tried, RecoveryTier::ORDER.to_vec());
            } else {
                recovered += 1;
                assert_eq!(report.recovered_by, succeed_on);
            }
        }
        assert_eq!(noticed, 10);
        assert_eq!(recovered, 8);
        assert_eq!(handed_over, 2);

        // Fifteen healthy runs: never exceed 5 decisions without real progress,
        // so zero false alarms occur.
        for run in 0..15u8 {
            let mut det = StuckDetector::default();
            let maps = [
                "NEW_BARK_TOWN",
                "ROUTE_29",
                "CHERRYGROVE_CITY",
                "ROUTE_30",
                "ROUTE_31",
                "VIOLET_CITY",
            ];
            let mut level = 5 + (run % 3);
            let mut badges = 0u8;
            for (idx, map) in maps.iter().enumerate() {
                for wait in 0..4u64 {
                    let o = obs(
                        map,
                        wait as u8,
                        5,
                        20,
                        level,
                        badges,
                        wait * 100 + idx as u64,
                    );
                    let status = det.observe_decision(&o, Some("advance"), false);
                    assert!(
                        !matches!(status, StuckStatus::Stuck { .. }),
                        "false alarm on healthy run {run} at {map} wait {wait}"
                    );
                }
                if idx == 2 {
                    level += 1;
                }
                if idx == 5 {
                    badges = 1;
                }
            }
        }
    }
}
