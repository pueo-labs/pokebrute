//! Game-neutral decision table and offline chooser evaluation harness (#168, #171).
//!
//! Stores real decisions captured from play with pre-played fixed-wait outcomes
//! for every legal `skill::Skill` option, keeping evaluation waits strictly
//! outside any playable recording. Evaluates the scripted chooser, a
//! deterministic random baseline, and any local-model or external choice table
//! offline with zero network calls, zero save writes, and zero raw buttons.

use crate::{
    Result,
    game::{read_json, write_no_follow},
    skill::{Skill, SkillMenu},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

/// Current JSON schema version for `DecisionTable`.
pub const DECISION_TABLE_SCHEMA: u32 = 1;
/// Maximum JSON file size read for a decision table (16 MiB).
pub const MAX_DECISION_TABLE_BYTES: usize = 16 * 1024 * 1024;
/// Required average-regret improvement in points (0..=100 scale) on the sealed
/// split before a candidate chooser may replace the scripted chooser (#171).
pub const PROMOTION_MARGIN_POINTS: f64 = 3.0;
/// Live reply latency limit in milliseconds (#171).
pub const MAX_REPLY_LATENCY_MS: u64 = 2_000;

/// Open vs sealed split. Promotion decisions read only the `Sealed` split.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Split {
    Open,
    Sealed,
}

/// Common-horizon scoring metadata proving an option was judged against a
/// shared downstream milestone and total frame budget rather than raw
/// per-skill completion (#168).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HorizonScore {
    /// Shared downstream milestone label (for example `"hive_badge"`).
    pub target_milestone: String,
    /// Shared total frame budget covering `(option + continuation)`.
    pub horizon_frames: u64,
    /// Playouts where the option itself finished cleanly without a blackout.
    pub option_clean_wins: u32,
    /// Playouts reaching `target_milestone` cleanly within `horizon_frames`.
    pub milestone_clean_wins: u32,
    /// Exact clean milestone win rate in basis points (`0..=10_000`).
    pub milestone_clean_bps: i64,
    /// Efficiency-weighted score in basis points (`0..=10_000`): clean wins
    /// earn `8_000 + 2_000 * remaining / horizon` while failures earn `0`,
    /// rewarding faster clean paths without letting speed outrank a loss.
    pub efficiency_score_bps: i64,
}

/// One fixed-wait playout of `(option + scripted continuation)` toward a
/// shared downstream milestone (#168).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HorizonTrial {
    pub option_clean: bool,
    pub reached_milestone_clean: bool,
    pub blackouts: u32,
    pub total_frames: u64,
}

/// Pre-played outcome summary for one legal `Skill` option at a decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptionOutcome {
    pub option_index: usize,
    pub skill: Skill,
    /// Number of fixed-wait playouts completed for this option.
    pub trials: u32,
    /// Playouts that reached the goal cleanly (no blackout).
    pub wins: u32,
    /// Total faints or blackouts observed across those playouts.
    pub losses: u32,
    /// Mean frames elapsed across those playouts.
    pub mean_frames: u64,
    /// Exact integer score in basis points (`0..=10_000`, i.e., `0.00..=100.00`
    /// points), keeping offline scoring deterministic across platforms.
    pub score_bps: i64,
    /// Optional common-horizon metadata when scored against a shared
    /// downstream milestone instead of per-skill `SkillOutcome::Done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<HorizonScore>,
}

impl OptionOutcome {
    /// Construct an outcome scored by clean win rate in basis points
    /// (`wins * 10_000 / trials`, rounded half-up).
    pub fn from_clean_win_rate(
        option_index: usize,
        skill: Skill,
        trials: u32,
        wins: u32,
        losses: u32,
        mean_frames: u64,
    ) -> Result<Self> {
        if trials == 0 {
            return Err("OptionOutcome requires at least one trial".into());
        }
        if wins > trials {
            return Err("OptionOutcome wins cannot exceed trials".into());
        }
        let score_bps = ((u64::from(wins) * 10_000 + u64::from(trials) / 2) / u64::from(trials))
            .min(10_000) as i64;
        Ok(Self {
            option_index,
            skill,
            trials,
            wins,
            losses,
            mean_frames,
            score_bps,
            horizon: None,
        })
    }

    /// Construct an outcome from fixed-wait playouts that all continued to
    /// `target_milestone` under the same `horizon_frames` budget (#168).
    pub fn from_horizon(
        option_index: usize,
        skill: Skill,
        target_milestone: String,
        horizon_frames: u64,
        playouts: &[HorizonTrial],
    ) -> Result<Self> {
        if target_milestone.trim().is_empty() {
            return Err("HorizonScore target_milestone must not be empty".into());
        }
        if horizon_frames == 0 {
            return Err("HorizonScore horizon_frames must be > 0".into());
        }
        if playouts.is_empty() {
            return Err("OptionOutcome::from_horizon requires at least one playout".into());
        }
        let count = playouts.len() as u64;
        let mut option_clean_wins = 0u32;
        let mut milestone_clean_wins = 0u32;
        let mut losses = 0u32;
        let mut total_frames_sum = 0u128;
        let mut score_sum = 0u128;
        for trial in playouts {
            if trial.option_clean {
                option_clean_wins += 1;
            }
            losses = losses.saturating_add(trial.blackouts);
            total_frames_sum += u128::from(trial.total_frames);
            if trial.reached_milestone_clean {
                if trial.blackouts > 0 || trial.total_frames > horizon_frames {
                    return Err(
                        "HorizonTrial cannot mark reached_milestone_clean with blackouts or over horizon"
                            .into(),
                    );
                }
                milestone_clean_wins += 1;
                let remaining = horizon_frames.saturating_sub(trial.total_frames);
                let speed_bonus = (u128::from(remaining) * 2_000) / u128::from(horizon_frames);
                score_sum += 8_000 + speed_bonus;
            }
        }
        let mean_frames = (total_frames_sum / u128::from(count)) as u64;
        let milestone_clean_bps =
            ((u64::from(milestone_clean_wins) * 10_000 + count / 2) / count).min(10_000) as i64;
        let efficiency_score_bps =
            ((score_sum + u128::from(count) / 2) / u128::from(count)).min(10_000) as i64;
        Ok(Self {
            option_index,
            skill,
            trials: playouts.len() as u32,
            wins: milestone_clean_wins,
            losses,
            mean_frames,
            score_bps: efficiency_score_bps,
            horizon: Some(HorizonScore {
                target_milestone,
                horizon_frames,
                option_clean_wins,
                milestone_clean_wins,
                milestone_clean_bps,
                efficiency_score_bps,
            }),
        })
    }
}

/// One real decision moment with all legal skill options and played outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionRecord {
    pub id: String,
    pub run_id: String,
    pub starter: String,
    pub frame: u64,
    /// Player-facing state summary only (no hidden wild values or secrets).
    pub state_summary: String,
    pub split: Split,
    /// Index into `options` chosen by the deterministic scripted chooser.
    pub script_option: usize,
    pub options: Vec<OptionOutcome>,
}

impl DecisionRecord {
    /// Build a record directly from a `skill::SkillMenu`, asserting that the
    /// supplied outcomes match every offered legal skill in order.
    #[allow(clippy::too_many_arguments)]
    pub fn from_menu(
        id: String,
        run_id: String,
        starter: String,
        frame: u64,
        state_summary: String,
        split: Split,
        menu: &SkillMenu,
        script_option: usize,
        options: Vec<OptionOutcome>,
    ) -> Result<Self> {
        if menu.offered.len() != options.len() {
            return Err("Option outcomes length does not match offered skill count".into());
        }
        for (idx, (offered, outcome)) in menu.offered.iter().zip(&options).enumerate() {
            if outcome.option_index != idx || outcome.skill != offered.skill {
                return Err(format!(
                    "Outcome {idx} does not match legal offered skill {}",
                    offered.skill.name()
                )
                .into());
            }
        }
        let record = Self {
            id,
            run_id,
            starter,
            frame,
            state_summary,
            split,
            script_option,
            options,
        };
        record.validate()?;
        Ok(record)
    }

    pub fn validate(&self) -> Result<()> {
        if self.id.trim().is_empty() {
            return Err("DecisionRecord id must not be empty".into());
        }
        if self.run_id.trim().is_empty() {
            return Err("DecisionRecord run_id must not be empty".into());
        }
        if self.starter.trim().is_empty() {
            return Err("DecisionRecord starter must not be empty".into());
        }
        if self.options.is_empty() {
            return Err(format!("Decision {} has no options", self.id).into());
        }
        if self.script_option >= self.options.len() {
            return Err(format!(
                "Decision {} script_option {} is out of range",
                self.id, self.script_option
            )
            .into());
        }
        for (idx, option) in self.options.iter().enumerate() {
            if option.option_index != idx {
                return Err(format!(
                    "Decision {} option_index {} does not match position {idx}",
                    self.id, option.option_index
                )
                .into());
            }
            if option.trials == 0 || option.wins > option.trials {
                return Err(format!(
                    "Decision {} option {idx} has invalid trials/wins ({}/{})",
                    self.id, option.wins, option.trials
                )
                .into());
            }
            if !(0..=10_000).contains(&option.score_bps) {
                return Err(format!(
                    "Decision {} option {idx} score_bps {} is outside 0..=10000",
                    self.id, option.score_bps
                )
                .into());
            }
            if let Some(horizon) = &option.horizon {
                if horizon.target_milestone.trim().is_empty() || horizon.horizon_frames == 0 {
                    return Err(format!(
                        "Decision {} option {idx} has empty target_milestone or zero horizon_frames",
                        self.id
                    )
                    .into());
                }
                if horizon.option_clean_wins > option.trials
                    || horizon.milestone_clean_wins != option.wins
                {
                    return Err(format!(
                        "Decision {} option {idx} horizon win counts do not match outcome",
                        self.id
                    )
                    .into());
                }
                if !(0..=10_000).contains(&horizon.milestone_clean_bps)
                    || !(0..=10_000).contains(&horizon.efficiency_score_bps)
                {
                    return Err(format!(
                        "Decision {} option {idx} horizon scores are outside 0..=10000",
                        self.id
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    /// Best `score_bps` among all legal options at this decision.
    pub fn best_score_bps(&self) -> i64 {
        self.options
            .iter()
            .map(|option| option.score_bps)
            .max()
            .unwrap_or(0)
    }

    /// Score spread (`max - min`) across options. Zero means the choice does
    /// not matter at this decision.
    pub fn spread_bps(&self) -> i64 {
        let min = self
            .options
            .iter()
            .map(|option| option.score_bps)
            .min()
            .unwrap_or(0);
        self.best_score_bps() - min
    }

    /// True when every legal option produces the exact same score.
    pub fn is_inert(&self) -> bool {
        self.spread_bps() == 0
    }
}

/// Versioned table of real decisions and pre-played fixed-wait outcomes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionTable {
    pub schema_version: u32,
    pub game_id: String,
    pub description: String,
    /// Waits fixed in advance before running playouts. Kept strictly out of
    /// any playable recording.
    pub fixed_waits: Vec<u64>,
    pub decisions: Vec<DecisionRecord>,
}

impl DecisionTable {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != DECISION_TABLE_SCHEMA {
            return Err(format!(
                "Unsupported decision table schema {} (expected {DECISION_TABLE_SCHEMA})",
                self.schema_version
            )
            .into());
        }
        if self.game_id.trim().is_empty() {
            return Err("DecisionTable game_id must not be empty".into());
        }
        if self.fixed_waits.is_empty() {
            return Err("DecisionTable fixed_waits must not be empty".into());
        }
        let mut seen_waits = BTreeSet::new();
        for &wait in &self.fixed_waits {
            if !seen_waits.insert(wait) {
                return Err(format!("DecisionTable has duplicate fixed wait {wait}").into());
            }
        }
        let mut seen_ids = BTreeSet::new();
        for record in &self.decisions {
            record.validate()?;
            if !seen_ids.insert(record.id.as_str()) {
                return Err(
                    format!("DecisionTable has duplicate decision id {}", record.id).into(),
                );
            }
        }
        Ok(())
    }

    /// Count decisions belonging to `split`.
    pub fn split_records(&self, split: Split) -> Vec<&DecisionRecord> {
        self.decisions
            .iter()
            .filter(|record| record.split == split)
            .collect()
    }

    /// Verify every option across every decision shares the exact same
    /// downstream `target_milestone` and `horizon_frames` (#168).
    pub fn require_common_horizon(&self) -> Result<(&str, u64)> {
        self.validate()?;
        let mut expected: Option<(&str, u64)> = None;
        for record in &self.decisions {
            for option in &record.options {
                let Some(horizon) = option.horizon.as_ref() else {
                    return Err(format!(
                        "Decision {} option {} is missing common-horizon metadata",
                        record.id, option.option_index
                    )
                    .into());
                };
                let key = (horizon.target_milestone.as_str(), horizon.horizon_frames);
                match expected {
                    None => expected = Some(key),
                    Some(prev) if prev != key => {
                        return Err(format!(
                            "Decision {} option {} uses horizon ({}, {}) != ({}, {})",
                            record.id, option.option_index, key.0, key.1, prev.0, prev.1
                        )
                        .into());
                    }
                    Some(_) => {}
                }
            }
        }
        expected.ok_or_else(|| "DecisionTable has no decisions to verify common horizon".into())
    }
}

/// Read and validate a `DecisionTable` JSON file without following symlinks.
pub fn read_table(path: &Path) -> Result<DecisionTable> {
    let table: DecisionTable = read_json(path, MAX_DECISION_TABLE_BYTES, "decision table")?;
    table.validate()?;
    Ok(table)
}

/// Validate and write a `DecisionTable` JSON file without following symlinks.
pub fn write_table(path: &Path, table: &DecisionTable) -> Result<()> {
    table.validate()?;
    let bytes = serde_json::to_vec_pretty(table)?;
    write_no_follow(path, &bytes)
}

/// One chooser reply tied to a specific decision moment (#171).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceReply {
    pub decision_id: String,
    pub option_index: usize,
    pub skill: Skill,
    pub rationale: String,
    pub latency_ms: u64,
}

/// Why a candidate reply fell back to the scripted choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FallbackReason {
    MissingReply,
    StaleDecision,
    LateReply,
    IllegalChoice,
    EmptyRationale,
}

/// Result of validating one candidate reply against a `DecisionRecord`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedChoice {
    pub chosen_option: usize,
    pub used_fallback: bool,
    pub fallback_reason: Option<FallbackReason>,
}

/// Validate a candidate reply against `record`, falling back to
/// `record.script_option` if the reply is missing, stale, late, illegal, or
/// omits a rationale.
pub fn resolve_reply(
    record: &DecisionRecord,
    reply: Option<&ChoiceReply>,
    max_latency_ms: u64,
) -> ResolvedChoice {
    let fallback = |reason| ResolvedChoice {
        chosen_option: record.script_option,
        used_fallback: true,
        fallback_reason: Some(reason),
    };
    let Some(reply) = reply else {
        return fallback(FallbackReason::MissingReply);
    };
    if reply.decision_id != record.id {
        return fallback(FallbackReason::StaleDecision);
    }
    if reply.latency_ms > max_latency_ms {
        return fallback(FallbackReason::LateReply);
    }
    if reply.rationale.trim().is_empty() {
        return fallback(FallbackReason::EmptyRationale);
    }
    let legal = record
        .options
        .get(reply.option_index)
        .is_some_and(|option| option.skill == reply.skill);
    if !legal {
        return fallback(FallbackReason::IllegalChoice);
    }
    ResolvedChoice {
        chosen_option: reply.option_index,
        used_fallback: false,
        fallback_reason: None,
    }
}

/// Deterministic SplitMix64 generator for reproducible random baselines.
#[derive(Debug, Clone, Copy)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn pick(&mut self, len: usize) -> usize {
        (self.next_u64() as usize) % len.max(1)
    }
}

/// Offline score summary for one chooser over one split.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub chooser: String,
    pub split: Split,
    pub decisions: usize,
    pub distinct_runs: usize,
    pub starters: Vec<String>,
    pub mattering_decisions: usize,
    pub inert_decisions: usize,
    /// True when more than half of evaluated decisions have zero score spread.
    pub mostly_inert: bool,
    pub total_score_bps: i64,
    pub mean_score_points: f64,
    pub total_regret_bps: i64,
    pub mean_regret_points: f64,
    pub fallbacks: usize,
    pub missing_replies: usize,
    pub stale_replies: usize,
    pub late_replies: usize,
    pub illegal_choices: usize,
    pub empty_rationales: usize,
    pub within_latency_pct: f64,
}

fn score_resolved(
    chooser: &str,
    split: Split,
    records: &[&DecisionRecord],
    mut resolve: impl FnMut(&DecisionRecord) -> ResolvedChoice,
) -> EvaluationReport {
    let mut runs = BTreeSet::new();
    let mut starters = BTreeSet::new();
    let mut mattering = 0usize;
    let mut inert = 0usize;
    let mut total_score_bps = 0i64;
    let mut total_regret_bps = 0i64;
    let mut fallbacks = 0usize;
    let mut missing = 0usize;
    let mut stale = 0usize;
    let mut late = 0usize;
    let mut illegal = 0usize;
    let mut empty = 0usize;
    let mut within_latency = 0usize;
    for record in records {
        runs.insert(record.run_id.as_str());
        starters.insert(record.starter.clone());
        if record.is_inert() {
            inert += 1;
        } else {
            mattering += 1;
        }
        let resolved = resolve(record);
        if resolved.used_fallback {
            fallbacks += 1;
        }
        match resolved.fallback_reason {
            Some(FallbackReason::MissingReply) => missing += 1,
            Some(FallbackReason::StaleDecision) => stale += 1,
            Some(FallbackReason::LateReply) => late += 1,
            Some(FallbackReason::IllegalChoice) => illegal += 1,
            Some(FallbackReason::EmptyRationale) => empty += 1,
            None => {}
        }
        if resolved.fallback_reason != Some(FallbackReason::LateReply)
            && resolved.fallback_reason != Some(FallbackReason::MissingReply)
        {
            within_latency += 1;
        }
        let chosen_score = record.options[resolved.chosen_option].score_bps;
        let best_score = record.best_score_bps();
        total_score_bps += chosen_score;
        total_regret_bps += best_score - chosen_score;
    }
    let count = records.len();
    let denom = count.max(1) as f64;
    EvaluationReport {
        chooser: chooser.to_owned(),
        split,
        decisions: count,
        distinct_runs: runs.len(),
        starters: starters.into_iter().collect(),
        mattering_decisions: mattering,
        inert_decisions: inert,
        mostly_inert: count > 0 && inert * 2 > count,
        total_score_bps,
        mean_score_points: if count == 0 {
            0.0
        } else {
            (total_score_bps as f64 / denom) / 100.0
        },
        total_regret_bps,
        mean_regret_points: if count == 0 {
            0.0
        } else {
            (total_regret_bps as f64 / denom) / 100.0
        },
        fallbacks,
        missing_replies: missing,
        stale_replies: stale,
        late_replies: late,
        illegal_choices: illegal,
        empty_rationales: empty,
        within_latency_pct: if count == 0 {
            0.0
        } else {
            within_latency as f64 * 100.0 / denom
        },
    }
}

/// Evaluate the deterministic scripted chooser on `split`.
pub fn evaluate_scripted(table: &DecisionTable, split: Split) -> Result<EvaluationReport> {
    table.validate()?;
    let records = table.split_records(split);
    Ok(score_resolved("script", split, &records, |record| {
        ResolvedChoice {
            chosen_option: record.script_option,
            used_fallback: false,
            fallback_reason: None,
        }
    }))
}

/// Evaluate a deterministic seeded random chooser across legal options on `split`.
pub fn evaluate_random(table: &DecisionTable, split: Split, seed: u64) -> Result<EvaluationReport> {
    table.validate()?;
    let records = table.split_records(split);
    let mut rng = SplitMix64(seed);
    Ok(score_resolved("random", split, &records, |record| {
        ResolvedChoice {
            chosen_option: rng.pick(record.options.len()),
            used_fallback: false,
            fallback_reason: None,
        }
    }))
}

fn index_replies(replies: &[ChoiceReply]) -> Result<BTreeMap<&str, &ChoiceReply>> {
    let mut by_id = BTreeMap::new();
    for reply in replies {
        if by_id.insert(reply.decision_id.as_str(), reply).is_some() {
            return Err(format!("Duplicate reply for decision {}", reply.decision_id).into());
        }
    }
    Ok(by_id)
}

/// Evaluate a candidate chooser's recorded replies on `split`, falling back to
/// the script for missing, stale, late, illegal, or empty-rationale replies.
pub fn evaluate_replies(
    table: &DecisionTable,
    split: Split,
    chooser_name: &str,
    replies: &[ChoiceReply],
    max_latency_ms: u64,
) -> Result<EvaluationReport> {
    table.validate()?;
    let by_id = index_replies(replies)?;
    let records = table.split_records(split);
    Ok(score_resolved(chooser_name, split, &records, |record| {
        resolve_reply(
            record,
            by_id.get(record.id.as_str()).copied(),
            max_latency_ms,
        )
    }))
}

/// Promotion decision for a candidate chooser against the sealed split (#171).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionVerdict {
    /// Beats both script (by at least `margin_points` regret) and random with
    /// zero illegal choices on a non-empty, non-inert sealed split.
    Promoted,
    /// Legal and at least matches the random baseline, but does not beat the
    /// script by the promotion margin (or most decisions do not matter).
    ShowOnly,
    /// Refused for play due to empty sealed split, illegal choice, or worse
    /// regret than script or random.
    Rejected { reason: String },
}

/// Side-by-side comparison of candidate, scripted, and random choosers on `Sealed`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub script: EvaluationReport,
    pub random: EvaluationReport,
    pub candidate: EvaluationReport,
    /// Positive when the candidate has lower (better) average regret than the script.
    pub regret_gain_vs_script_points: f64,
    /// Positive when the candidate has lower (better) average regret than random.
    pub regret_gain_vs_random_points: f64,
    pub candidate_better_count: usize,
    pub tied_count: usize,
    pub script_better_count: usize,
    pub verdict: PromotionVerdict,
}

/// Compare `replies` against the scripted chooser and a seeded random baseline
/// strictly on `Split::Sealed`, applying the #171 promotion gate.
pub fn compare_on_sealed(
    table: &DecisionTable,
    chooser_name: &str,
    replies: &[ChoiceReply],
    random_seed: u64,
    margin_points: f64,
    max_latency_ms: u64,
) -> Result<ComparisonReport> {
    table.validate()?;
    if !margin_points.is_finite() || margin_points < 0.0 {
        return Err("margin_points must be finite and non-negative".into());
    }
    let script = evaluate_scripted(table, Split::Sealed)?;
    let random = evaluate_random(table, Split::Sealed, random_seed)?;
    let by_id = index_replies(replies)?;
    let candidate = score_resolved(
        chooser_name,
        Split::Sealed,
        &table.split_records(Split::Sealed),
        |record| {
            resolve_reply(
                record,
                by_id.get(record.id.as_str()).copied(),
                max_latency_ms,
            )
        },
    );
    let mut candidate_better = 0usize;
    let mut tied = 0usize;
    let mut script_better = 0usize;
    for record in table.split_records(Split::Sealed) {
        let chosen = resolve_reply(
            record,
            by_id.get(record.id.as_str()).copied(),
            max_latency_ms,
        )
        .chosen_option;
        let cand_score = record.options[chosen].score_bps;
        let script_score = record.options[record.script_option].score_bps;
        match cand_score.cmp(&script_score) {
            std::cmp::Ordering::Greater => candidate_better += 1,
            std::cmp::Ordering::Equal => tied += 1,
            std::cmp::Ordering::Less => script_better += 1,
        }
    }
    let gain_vs_script_bps = script.total_regret_bps - candidate.total_regret_bps;
    let gain_vs_random_bps = random.total_regret_bps - candidate.total_regret_bps;
    let gain_vs_script = script.mean_regret_points - candidate.mean_regret_points;
    let gain_vs_random = random.mean_regret_points - candidate.mean_regret_points;
    let verdict = if candidate.decisions == 0 {
        PromotionVerdict::Rejected {
            reason: "Sealed split is empty".into(),
        }
    } else if candidate.illegal_choices > 0 {
        PromotionVerdict::Rejected {
            reason: format!(
                "Candidate produced {} illegal choices on the sealed split",
                candidate.illegal_choices
            ),
        }
    } else if gain_vs_random_bps < 0 {
        PromotionVerdict::Rejected {
            reason: "Candidate scored worse than the random baseline on the sealed split".into(),
        }
    } else if gain_vs_script_bps < 0 {
        PromotionVerdict::Rejected {
            reason: "Candidate scored worse than the scripted chooser on the sealed split".into(),
        }
    } else if candidate.mostly_inert {
        PromotionVerdict::ShowOnly
    } else if gain_vs_script >= margin_points && gain_vs_random_bps > 0 {
        PromotionVerdict::Promoted
    } else {
        PromotionVerdict::ShowOnly
    };
    Ok(ComparisonReport {
        script,
        random,
        candidate,
        regret_gain_vs_script_points: gain_vs_script,
        regret_gain_vs_random_points: gain_vs_random,
        candidate_better_count: candidate_better,
        tied_count: tied,
        script_better_count: script_better,
        verdict,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill::{CostEstimate, Gym, OfferedSkill, Risk, UnavailableSkill};

    fn make_record(
        id: &str,
        run_id: &str,
        starter: &str,
        split: Split,
        script_option: usize,
        scores: &[(Skill, u32, u32)],
    ) -> DecisionRecord {
        let options = scores
            .iter()
            .enumerate()
            .map(|(idx, (skill, wins, trials))| {
                OptionOutcome::from_clean_win_rate(idx, skill.clone(), *trials, *wins, 0, 5_000)
                    .unwrap()
            })
            .collect();
        DecisionRecord {
            id: id.into(),
            run_id: run_id.into(),
            starter: starter.into(),
            frame: 1_000,
            state_summary: "Azalea Town before rival".into(),
            split,
            script_option,
            options,
        }
    }

    fn skewed_table() -> DecisionTable {
        let train = Skill::Train { target_level: 22 };
        let gym = Skill::BeatGym { gym: Gym::Azalea };
        let heal = Skill::Heal;
        let mut decisions = Vec::new();
        for i in 0..20 {
            let split = if i < 6 { Split::Open } else { Split::Sealed };
            let starter = ["chikorita", "cyndaquil", "totodile"][i % 3];
            // Script picks option 0 (60% win), option 1 is weak (10%), option 2 is best (90%).
            decisions.push(make_record(
                &format!("d-{i}"),
                &format!("run-{i}"),
                starter,
                split,
                0,
                &[
                    (train.clone(), 60, 100),
                    (gym.clone(), 10, 100),
                    (heal.clone(), 90, 100),
                ],
            ));
        }
        // Add 4 inert decisions where all options tie at 50%.
        for i in 20..24 {
            decisions.push(make_record(
                &format!("d-{i}"),
                &format!("run-{i}"),
                "cyndaquil",
                Split::Sealed,
                0,
                &[(train.clone(), 50, 100), (gym.clone(), 50, 100)],
            ));
        }
        DecisionTable {
            schema_version: DECISION_TABLE_SCHEMA,
            game_id: "crystal-en-1.1".into(),
            description: "Synthetic skewed decision table".into(),
            fixed_waits: vec![17, 34, 51, 68],
            decisions,
        }
    }

    #[test]
    fn scoring_is_deterministic_and_random_scores_worse_than_script() {
        let table = skewed_table();
        let first = evaluate_scripted(&table, Split::Sealed).unwrap();
        let second = evaluate_scripted(&table, Split::Sealed).unwrap();
        assert_eq!(first, second);
        let rand_a = evaluate_random(&table, Split::Sealed, 42).unwrap();
        let rand_b = evaluate_random(&table, Split::Sealed, 42).unwrap();
        assert_eq!(rand_a, rand_b);
        assert!(
            rand_a.mean_regret_points > first.mean_regret_points,
            "random {} should have higher regret than script {}",
            rand_a.mean_regret_points,
            first.mean_regret_points
        );
        assert_eq!(first.mattering_decisions, 14);
        assert_eq!(first.inert_decisions, 4);
        assert!(!first.mostly_inert);
        assert_eq!(first.distinct_runs, 18);
        assert_eq!(first.starters, vec!["chikorita", "cyndaquil", "totodile"]);
    }

    #[test]
    fn sealed_split_promotion_gate_and_fallbacks_work() {
        let table = skewed_table();
        let heal = Skill::Heal;
        let train = Skill::Train { target_level: 22 };
        // Strong model picking option 2 on Sealed (even while picking badly on Open).
        let mut replies: Vec<ChoiceReply> = table
            .decisions
            .iter()
            .map(|record| {
                let is_open = record.split == Split::Open;
                let (idx, skill) = if is_open || record.is_inert() {
                    (0, train.clone())
                } else {
                    (2, heal.clone())
                };
                ChoiceReply {
                    decision_id: record.id.clone(),
                    option_index: idx,
                    skill,
                    rationale: "heal before rival".into(),
                    latency_ms: 400,
                }
            })
            .collect();
        let report = compare_on_sealed(
            &table,
            "local-model",
            &replies,
            7,
            PROMOTION_MARGIN_POINTS,
            MAX_REPLY_LATENCY_MS,
        )
        .unwrap();
        assert_eq!(report.verdict, PromotionVerdict::Promoted);
        assert!(report.regret_gain_vs_script_points >= PROMOTION_MARGIN_POINTS);
        assert_eq!(report.candidate_better_count, 14);
        assert_eq!(report.tied_count, 4);
        assert_eq!(report.script_better_count, 0);

        // Corrupt one sealed reply as illegal -> Rejected even though fallback runs script.
        let sealed_idx = replies
            .iter()
            .position(|reply| reply.decision_id == "d-6")
            .unwrap();
        replies[sealed_idx].skill = Skill::Save;
        let rejected = compare_on_sealed(
            &table,
            "local-model",
            &replies,
            7,
            PROMOTION_MARGIN_POINTS,
            MAX_REPLY_LATENCY_MS,
        )
        .unwrap();
        assert!(matches!(
            rejected.verdict,
            PromotionVerdict::Rejected { .. }
        ));
        assert_eq!(rejected.candidate.illegal_choices, 1);
        assert_eq!(rejected.candidate.fallbacks, 1);

        // Late, stale, missing, and empty-rationale replies all fall back safely.
        let rec = &table.decisions[6];
        let late = ChoiceReply {
            decision_id: rec.id.clone(),
            option_index: 2,
            skill: heal.clone(),
            rationale: "slow".into(),
            latency_ms: MAX_REPLY_LATENCY_MS + 1,
        };
        assert_eq!(
            resolve_reply(rec, Some(&late), MAX_REPLY_LATENCY_MS).fallback_reason,
            Some(FallbackReason::LateReply)
        );
        let stale = ChoiceReply {
            decision_id: "d-other".into(),
            ..late.clone()
        };
        assert_eq!(
            resolve_reply(rec, Some(&stale), MAX_REPLY_LATENCY_MS).fallback_reason,
            Some(FallbackReason::StaleDecision)
        );
        let empty = ChoiceReply {
            decision_id: rec.id.clone(),
            rationale: "   ".into(),
            latency_ms: 100,
            ..late
        };
        assert_eq!(
            resolve_reply(rec, Some(&empty), MAX_REPLY_LATENCY_MS).fallback_reason,
            Some(FallbackReason::EmptyRationale)
        );
        assert_eq!(
            resolve_reply(rec, None, MAX_REPLY_LATENCY_MS).fallback_reason,
            Some(FallbackReason::MissingReply)
        );

        // Duplicate decision_id replies and invalid promotion margins are refused.
        let dup = vec![
            ChoiceReply {
                decision_id: rec.id.clone(),
                option_index: 2,
                skill: heal.clone(),
                rationale: "first".into(),
                latency_ms: 100,
            },
            ChoiceReply {
                decision_id: rec.id.clone(),
                option_index: 0,
                skill: train,
                rationale: "second".into(),
                latency_ms: 100,
            },
        ];
        assert!(
            evaluate_replies(&table, Split::Sealed, "dup", &dup, MAX_REPLY_LATENCY_MS).is_err()
        );
        assert!(compare_on_sealed(&table, "model", &[], 7, -1.0, MAX_REPLY_LATENCY_MS).is_err());
        assert!(
            compare_on_sealed(&table, "model", &[], 7, f64::NAN, MAX_REPLY_LATENCY_MS).is_err()
        );
    }

    #[test]
    fn mostly_inert_table_returns_show_only_and_rejects_bad_schema() {
        let a = Skill::Heal;
        let b = Skill::Save;
        let table = DecisionTable {
            schema_version: DECISION_TABLE_SCHEMA,
            game_id: "crystal-en-1.1".into(),
            description: "All inert".into(),
            fixed_waits: vec![1, 2],
            decisions: vec![
                make_record(
                    "x-0",
                    "r-0",
                    "chikorita",
                    Split::Sealed,
                    0,
                    &[(a.clone(), 50, 100), (b.clone(), 50, 100)],
                ),
                make_record(
                    "x-1",
                    "r-1",
                    "totodile",
                    Split::Sealed,
                    0,
                    &[(a.clone(), 50, 100), (b.clone(), 50, 100)],
                ),
            ],
        };
        let rep = compare_on_sealed(
            &table,
            "model",
            &[],
            1,
            PROMOTION_MARGIN_POINTS,
            MAX_REPLY_LATENCY_MS,
        )
        .unwrap();
        assert!(rep.candidate.mostly_inert);
        assert_eq!(rep.verdict, PromotionVerdict::ShowOnly);

        // `DecisionRecord::from_menu` enforces exact alignment with offered skills.
        let menu = SkillMenu {
            offered: vec![
                OfferedSkill {
                    skill: a.clone(),
                    targets: vec![],
                    why_now: "hurt".into(),
                    cost: CostEstimate {
                        frames_estimate: Some(500),
                        label: "500f".into(),
                    },
                    risk: Risk::Low,
                    is_default: true,
                },
                OfferedSkill {
                    skill: b.clone(),
                    targets: vec![],
                    why_now: "safe".into(),
                    cost: CostEstimate {
                        frames_estimate: Some(200),
                        label: "200f".into(),
                    },
                    risk: Risk::Low,
                    is_default: false,
                },
            ],
            unavailable: Vec::<UnavailableSkill>::new(),
        };
        let ok = DecisionRecord::from_menu(
            "m-0".into(),
            "r-0".into(),
            "cyndaquil".into(),
            1234,
            "Azalea".into(),
            Split::Open,
            &menu,
            0,
            vec![
                OptionOutcome::from_clean_win_rate(0, a.clone(), 10, 8, 2, 1000).unwrap(),
                OptionOutcome::from_clean_win_rate(1, b.clone(), 10, 4, 6, 800).unwrap(),
            ],
        );
        assert!(ok.is_ok());
        let bad = DecisionRecord::from_menu(
            "m-0".into(),
            "r-0".into(),
            "cyndaquil".into(),
            1234,
            "Azalea".into(),
            Split::Open,
            &menu,
            0,
            vec![
                OptionOutcome::from_clean_win_rate(0, b, 10, 8, 2, 1000).unwrap(),
                OptionOutcome::from_clean_win_rate(1, a, 10, 4, 6, 800).unwrap(),
            ],
        );
        assert!(bad.is_err());

        // Validation rejects duplicate waits, duplicate ids, bad schema, and unknown JSON fields.
        let mut dup_waits = table.clone();
        dup_waits.fixed_waits = vec![5, 5];
        assert!(dup_waits.validate().is_err());
        let mut dup_id = table.clone();
        dup_id.decisions[1].id = "x-0".into();
        assert!(dup_id.validate().is_err());
        let mut bad_schema = table;
        bad_schema.schema_version = 99;
        assert!(bad_schema.validate().is_err());
        assert!(
            serde_json::from_str::<DecisionTable>(
                r#"{"schema_version":1,"game_id":"g","description":"d","fixed_waits":[1],"decisions":[],"extra":1}"#
            )
            .is_err()
        );
    }

    #[test]
    fn table_round_trips_through_json_file() {
        let scratch = crate::testkit::Scratch::new("eval-table");
        let path = scratch.0.join("decisions.json");
        let table = skewed_table();
        write_table(&path, &table).unwrap();
        let loaded = read_table(&path).unwrap();
        assert_eq!(loaded, table);
    }

    #[test]
    fn horizon_scoring_ranks_clean_milestone_and_speed_fairly() {
        let fast_clean = OptionOutcome::from_horizon(
            0,
            Skill::BeatGym { gym: Gym::Azalea },
            "hive_badge".into(),
            60_000,
            &[
                HorizonTrial {
                    option_clean: true,
                    reached_milestone_clean: true,
                    blackouts: 0,
                    total_frames: 20_000,
                },
                HorizonTrial {
                    option_clean: true,
                    reached_milestone_clean: true,
                    blackouts: 0,
                    total_frames: 22_000,
                },
            ],
        )
        .unwrap();
        let detour_clean = OptionOutcome::from_horizon(
            1,
            Skill::Save,
            "hive_badge".into(),
            60_000,
            &[
                HorizonTrial {
                    option_clean: false,
                    reached_milestone_clean: true,
                    blackouts: 0,
                    total_frames: 24_000,
                },
                HorizonTrial {
                    option_clean: false,
                    reached_milestone_clean: true,
                    blackouts: 0,
                    total_frames: 26_000,
                },
            ],
        )
        .unwrap();
        let loss_outcome = OptionOutcome::from_horizon(
            2,
            Skill::Heal,
            "hive_badge".into(),
            60_000,
            &[
                HorizonTrial {
                    option_clean: true,
                    reached_milestone_clean: true,
                    blackouts: 0,
                    total_frames: 10_000,
                },
                HorizonTrial {
                    option_clean: false,
                    reached_milestone_clean: false,
                    blackouts: 1,
                    total_frames: 30_000,
                },
            ],
        )
        .unwrap();
        assert!(fast_clean.score_bps > detour_clean.score_bps);
        assert!(detour_clean.score_bps > loss_outcome.score_bps);
        assert_eq!(
            fast_clean.horizon.as_ref().unwrap().milestone_clean_bps,
            10_000
        );
        assert_eq!(
            loss_outcome.horizon.as_ref().unwrap().milestone_clean_bps,
            5_000
        );
        assert!(
            OptionOutcome::from_horizon(
                0,
                Skill::Heal,
                "hive_badge".into(),
                60_000,
                &[HorizonTrial {
                    option_clean: true,
                    reached_milestone_clean: true,
                    blackouts: 1,
                    total_frames: 10_000,
                }],
            )
            .is_err()
        );

        let mixed = OptionOutcome::from_horizon(
            1,
            Skill::Save,
            "tm_headbutt".into(),
            60_000,
            &[HorizonTrial {
                option_clean: true,
                reached_milestone_clean: true,
                blackouts: 0,
                total_frames: 25_000,
            }],
        )
        .unwrap();
        let valid_table = DecisionTable {
            schema_version: DECISION_TABLE_SCHEMA,
            game_id: "crystal-en-1.1".into(),
            description: "Common horizon".into(),
            fixed_waits: vec![0, 17],
            decisions: vec![DecisionRecord {
                id: "h-0".into(),
                run_id: "r-0".into(),
                starter: "cyndaquil".into(),
                frame: 100,
                state_summary: "Azalea".into(),
                split: Split::Sealed,
                script_option: 0,
                options: vec![fast_clean.clone(), detour_clean],
            }],
        };
        assert_eq!(
            valid_table.require_common_horizon().unwrap(),
            ("hive_badge", 60_000)
        );
        let mut bad_table = valid_table;
        bad_table.decisions[0].options[1] = mixed;
        assert!(bad_table.require_common_horizon().is_err());
    }
}
