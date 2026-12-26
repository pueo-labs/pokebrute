//! Crash-safe fan-out layer planning, mixed-slot keeping, and paired contest
//! judging (#146, #145).
//!
//! Candidates are compared only after healing and standing still at a game
//! fact (badge, event flag, or key item), ordered strictly:
//! `no losses > rare finds > strong stats > time`.
//!
//! Keeping is a separate rule with eight mixed slots:
//! - 3 by final order
//! - 2 best prepared for the next gym
//! - 1 fastest without a loss
//! - 1 best from another starting run
//! - 1 deterministic draw from a fixed seed
//!
//! Rare-find and player-marked runs are held outside the eight and are never
//! evicted or dropped. Fewer than four passing candidates signal
//! `LayerAction::TrainMoreOrStepBack`. Dropped runs keep their checkpoints and
//! only stop receiving new copies.

use crate::{Result, session::durable};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering as AtomicOrdering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const LAYER_PLAN_SCHEMA_VERSION: u32 = 1;
pub const MAX_LAYER_PLAN_BYTES: usize = 16 * 1024 * 1024;
pub const KEPT_SLOT_LIMIT: usize = 8;
pub const MIN_PASSING_FOR_NEXT_LAYER: usize = 4;
pub const CONTEST_COUNT: usize = 8;
pub const TREE_WINS_TO_PASS: usize = 7;

const FINAL_ORDER_SLOTS: usize = 3;
const NEXT_GYM_SLOTS: usize = 2;

/// A recorded game fact at which candidates may be compared after healing and
/// standing still.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "value")]
pub enum SafeFact {
    Badge { count: u8, name: String },
    EventFlag { name: String },
    KeyItem { id: u8, name: String },
}

/// Lifecycle state of a candidate inside a `LayerPlan`. Dropped runs retain
/// their metadata and checkpoint identifier so nothing is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateStatus {
    Active,
    Kept,
    Held,
    DroppedNoMoreCopies,
}

/// One candidate run recorded at a layer boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunCandidate {
    pub id: String,
    pub origin_run_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub checkpoint_id: String,
    pub layer: u32,
    pub fact: SafeFact,
    pub healed: bool,
    pub standing_still: bool,
    pub passed: bool,
    pub losses: u32,
    pub rare_finds: u32,
    pub player_marked: bool,
    pub stat_score: i64,
    pub next_gym_score: i64,
    pub frames: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub held_shiny_ids: Vec<String>,
    pub status: CandidateStatus,
}

impl RunCandidate {
    /// Whether this candidate must be held outside the 8 kept slots.
    pub fn is_held(&self) -> bool {
        self.rare_finds > 0 || self.player_marked
    }

    /// Whether this candidate may be compared at `fact`.
    pub fn is_comparable_at(&self, fact: &SafeFact) -> bool {
        self.passed && self.healed && self.standing_still && self.fact == *fact
    }
}

/// Role assigned to each of the eight mixed keeping slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeepSlotKind {
    FinalOrder,
    NextGymPrepared,
    FastestNoLoss,
    OtherStartingRun,
    DeterministicDraw,
}

/// One assigned keeping slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptSlot {
    pub kind: KeepSlotKind,
    pub candidate_id: String,
    pub origin_run_id: String,
}

/// Action recommended after counting passing candidates in a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerAction {
    Advance,
    TrainMoreOrStepBack,
}

/// Output of applying the mixed-slot keeping rule to one layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptSelection {
    pub slots: Vec<KeptSlot>,
    pub kept_ids: Vec<String>,
    pub held_ids: Vec<String>,
    pub dropped_ids: Vec<String>,
    pub passed_count: usize,
    pub action: LayerAction,
}

/// Crash-safe plan persisted to disk before any button is pressed in a layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerPlan {
    pub schema_version: u32,
    pub run_id: String,
    pub layer: u32,
    pub target_fact: SafeFact,
    pub seed: u64,
    pub revision: u64,
    pub candidates: Vec<RunCandidate>,
    pub kept_ids: Vec<String>,
    pub held_ids: Vec<String>,
    pub dropped_ids: Vec<String>,
    pub slots: Vec<KeptSlot>,
    pub action: LayerAction,
    pub completed: bool,
}

impl LayerPlan {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != LAYER_PLAN_SCHEMA_VERSION {
            return Err(format!(
                "Unsupported layer plan schema {} (expected {LAYER_PLAN_SCHEMA_VERSION})",
                self.schema_version
            )
            .into());
        }
        if self.run_id.trim().is_empty() {
            return Err("Layer plan run_id cannot be empty".into());
        }
        if self.slots.len() > KEPT_SLOT_LIMIT {
            return Err(format!(
                "Layer plan has {} kept slots, exceeding limit {KEPT_SLOT_LIMIT}",
                self.slots.len()
            )
            .into());
        }

        let mut by_id = BTreeMap::new();
        for c in &self.candidates {
            if c.id.trim().is_empty() {
                return Err("Candidate id cannot be empty".into());
            }
            if c.checkpoint_id.trim().is_empty() {
                return Err(format!("Candidate '{}' is missing checkpoint_id", c.id).into());
            }
            if by_id.insert(c.id.as_str(), c).is_some() {
                return Err(format!("Duplicate candidate id '{}' in layer plan", c.id).into());
            }
        }

        let kept_set: BTreeSet<&str> = self.kept_ids.iter().map(String::as_str).collect();
        let held_set: BTreeSet<&str> = self.held_ids.iter().map(String::as_str).collect();
        let dropped_set: BTreeSet<&str> = self.dropped_ids.iter().map(String::as_str).collect();

        if kept_set.len() != self.kept_ids.len() || held_set.len() != self.held_ids.len() {
            return Err("Layer plan kept_ids or held_ids contains duplicates".into());
        }
        if dropped_set.len() != self.dropped_ids.len() {
            return Err("Layer plan dropped_ids contains duplicates".into());
        }
        if kept_set.len() > KEPT_SLOT_LIMIT {
            return Err(format!(
                "Layer plan kept_ids has {} entries, exceeding limit {KEPT_SLOT_LIMIT}",
                kept_set.len()
            )
            .into());
        }
        if self.slots.len() != kept_set.len() {
            return Err("Layer plan slots and kept_ids must match in length".into());
        }

        let mut slot_ids = BTreeSet::new();
        for slot in &self.slots {
            if !slot_ids.insert(slot.candidate_id.as_str()) {
                return Err(
                    format!("Duplicate candidate '{}' in kept slots", slot.candidate_id).into(),
                );
            }
            if !kept_set.contains(slot.candidate_id.as_str()) {
                return Err(format!(
                    "Kept slot candidate '{}' missing from kept_ids",
                    slot.candidate_id
                )
                .into());
            }
            if held_set.contains(slot.candidate_id.as_str()) {
                return Err(format!(
                    "Held candidate '{}' must stay outside kept slots",
                    slot.candidate_id
                )
                .into());
            }
            if !by_id.contains_key(slot.candidate_id.as_str()) {
                return Err(format!(
                    "Kept slot candidate '{}' missing from candidates",
                    slot.candidate_id
                )
                .into());
            }
        }

        for id in kept_set.iter().chain(held_set.iter()) {
            if dropped_set.contains(id) {
                return Err(
                    format!("Candidate '{id}' cannot be both dropped and kept/held").into(),
                );
            }
            if !by_id.contains_key(id) {
                return Err(format!("Candidate '{id}' missing from candidates list").into());
            }
        }
        for c in &self.candidates {
            if c.is_held() && !held_set.contains(c.id.as_str()) {
                return Err(format!(
                    "Held candidate '{}' (rare find or player-marked) is missing from held_ids",
                    c.id
                )
                .into());
            }
        }
        Ok(())
    }
}

/// Strict final ranking: `no losses > rare finds > strong stats > time`, with
/// candidate ID as a deterministic total-order tiebreaker.
pub fn compare_final_order(a: &RunCandidate, b: &RunCandidate) -> Ordering {
    (a.losses > 0)
        .cmp(&(b.losses > 0))
        .then_with(|| a.losses.cmp(&b.losses))
        .then_with(|| b.rare_finds.cmp(&a.rare_finds))
        .then_with(|| b.stat_score.cmp(&a.stat_score))
        .then_with(|| a.frames.cmp(&b.frames))
        .then_with(|| a.id.cmp(&b.id))
}

fn compare_next_gym(a: &RunCandidate, b: &RunCandidate) -> Ordering {
    b.next_gym_score
        .cmp(&a.next_gym_score)
        .then_with(|| (a.losses > 0).cmp(&(b.losses > 0)))
        .then_with(|| a.losses.cmp(&b.losses))
        .then_with(|| b.stat_score.cmp(&a.stat_score))
        .then_with(|| a.frames.cmp(&b.frames))
        .then_with(|| a.id.cmp(&b.id))
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn push_slot<'a>(
    slots: &mut Vec<KeptSlot>,
    chosen: &mut BTreeSet<&'a str>,
    represented_origins: &mut BTreeSet<&'a str>,
    kind: KeepSlotKind,
    c: &'a RunCandidate,
) {
    if slots.len() < KEPT_SLOT_LIMIT && chosen.insert(c.id.as_str()) {
        represented_origins.insert(c.origin_run_id.as_str());
        slots.push(KeptSlot {
            kind,
            candidate_id: c.id.clone(),
            origin_run_id: c.origin_run_id.clone(),
        });
    }
}

/// Keep up to eight mixed slots while holding every rare-find and
/// player-marked run outside the eight. Never removes candidates.
pub fn select_mixed_slots(
    candidates: &[RunCandidate],
    target_fact: &SafeFact,
    layer: u32,
    seed: u64,
) -> KeptSelection {
    let mut held_ids = Vec::new();
    let mut held_set = BTreeSet::new();
    let mut passed_count = 0usize;
    let mut eligible: Vec<&RunCandidate> = Vec::new();

    for c in candidates {
        if c.is_held() {
            held_set.insert(c.id.as_str());
            held_ids.push(c.id.clone());
        }
        if c.is_comparable_at(target_fact) {
            passed_count += 1;
            if !c.is_held() {
                eligible.push(c);
            }
        }
    }
    held_ids.sort();

    let mut chosen: BTreeSet<&str> = BTreeSet::new();
    let mut represented_origins: BTreeSet<&str> = BTreeSet::new();
    let mut slots: Vec<KeptSlot> = Vec::with_capacity(KEPT_SLOT_LIMIT);

    // 1. Three by strict final order.
    let mut by_final = eligible.clone();
    by_final.sort_by(|a, b| compare_final_order(a, b));
    let final_picks: Vec<&RunCandidate> = by_final
        .iter()
        .copied()
        .filter(|c| !chosen.contains(c.id.as_str()))
        .take(FINAL_ORDER_SLOTS)
        .collect();
    for c in final_picks {
        push_slot(
            &mut slots,
            &mut chosen,
            &mut represented_origins,
            KeepSlotKind::FinalOrder,
            c,
        );
    }

    // 2. Two best prepared for the next gym.
    let mut by_gym = eligible.clone();
    by_gym.sort_by(|a, b| compare_next_gym(a, b));
    let gym_picks: Vec<&RunCandidate> = by_gym
        .iter()
        .copied()
        .filter(|c| !chosen.contains(c.id.as_str()))
        .take(NEXT_GYM_SLOTS)
        .collect();
    for c in gym_picks {
        push_slot(
            &mut slots,
            &mut chosen,
            &mut represented_origins,
            KeepSlotKind::NextGymPrepared,
            c,
        );
    }

    // 3. One fastest without a loss.
    if let Some(fastest) = eligible
        .iter()
        .copied()
        .filter(|c| !chosen.contains(c.id.as_str()) && c.losses == 0)
        .min_by(|a, b| {
            a.frames
                .cmp(&b.frames)
                .then_with(|| compare_final_order(a, b))
        })
    {
        push_slot(
            &mut slots,
            &mut chosen,
            &mut represented_origins,
            KeepSlotKind::FastestNoLoss,
            fastest,
        );
    }

    // 4. One best from another starting run not yet represented.
    if let Some(other) = by_final.iter().copied().find(|c| {
        !chosen.contains(c.id.as_str()) && !represented_origins.contains(c.origin_run_id.as_str())
    }) {
        push_slot(
            &mut slots,
            &mut chosen,
            &mut represented_origins,
            KeepSlotKind::OtherStartingRun,
            other,
        );
    }

    // 5. One fixed-seed deterministic draw from remaining eligible candidates.
    let mut remaining: Vec<&RunCandidate> = eligible
        .iter()
        .copied()
        .filter(|c| !chosen.contains(c.id.as_str()))
        .collect();
    remaining.sort_by(|a, b| a.id.cmp(&b.id));
    if !remaining.is_empty() {
        let mix = seed ^ (u64::from(layer).wrapping_mul(0x517c_c1b7_2722_0a95));
        let draw_idx = (splitmix64(mix) as usize) % remaining.len();
        push_slot(
            &mut slots,
            &mut chosen,
            &mut represented_origins,
            KeepSlotKind::DeterministicDraw,
            remaining[draw_idx],
        );
    }

    let kept_ids: Vec<String> = slots.iter().map(|s| s.candidate_id.clone()).collect();
    let mut dropped_ids: Vec<String> = candidates
        .iter()
        .filter(|c| !chosen.contains(c.id.as_str()) && !held_set.contains(c.id.as_str()))
        .map(|c| c.id.clone())
        .collect();
    dropped_ids.sort();

    let action = if passed_count < MIN_PASSING_FOR_NEXT_LAYER {
        LayerAction::TrainMoreOrStepBack
    } else {
        LayerAction::Advance
    };

    KeptSelection {
        slots,
        kept_ids,
        held_ids,
        dropped_ids,
        passed_count,
        action,
    }
}

/// Top-eight-only baseline using `compare_final_order` (used for the #146
/// comparison against mixed slots).
pub fn select_top_eight_only(candidates: &[RunCandidate], target_fact: &SafeFact) -> Vec<String> {
    let mut eligible: Vec<&RunCandidate> = candidates
        .iter()
        .filter(|c| c.is_comparable_at(target_fact))
        .collect();
    eligible.sort_by(|a, b| compare_final_order(a, b));
    eligible
        .into_iter()
        .take(KEPT_SLOT_LIMIT)
        .map(|c| c.id.clone())
        .collect()
}

/// Build a validated `LayerPlan`, carrying forward every prior candidate and
/// held run so dropped or held runs are never deleted across layers.
pub fn build_layer_plan(
    run_id: &str,
    layer: u32,
    target_fact: SafeFact,
    seed: u64,
    new_candidates: Vec<RunCandidate>,
    prior: Option<&LayerPlan>,
) -> Result<LayerPlan> {
    let mut merged: BTreeMap<String, RunCandidate> = BTreeMap::new();
    let mut carried_held: BTreeSet<String> = BTreeSet::new();

    if let Some(prev) = prior {
        for id in &prev.held_ids {
            carried_held.insert(id.clone());
        }
        for c in &prev.candidates {
            merged.insert(c.id.clone(), c.clone());
        }
    }
    for mut c in new_candidates {
        if let Some(existing) = merged.get(&c.id)
            && existing.is_held()
        {
            c.rare_finds = c.rare_finds.max(existing.rare_finds);
            c.player_marked = c.player_marked || existing.player_marked;
        }
        if c.is_held() {
            carried_held.insert(c.id.clone());
        }
        merged.insert(c.id.clone(), c);
    }

    let current_layer_candidates: Vec<RunCandidate> = merged
        .values()
        .filter(|c| c.layer == layer)
        .cloned()
        .collect();
    let selection = select_mixed_slots(&current_layer_candidates, &target_fact, layer, seed);

    let kept_set: BTreeSet<&str> = selection.kept_ids.iter().map(String::as_str).collect();
    let mut held_set: BTreeSet<String> = carried_held;
    for id in &selection.held_ids {
        held_set.insert(id.clone());
    }

    let mut candidates: Vec<RunCandidate> = merged.into_values().collect();
    let mut dropped_ids = Vec::new();
    for c in &mut candidates {
        if held_set.contains(&c.id) {
            c.status = CandidateStatus::Held;
        } else if kept_set.contains(c.id.as_str()) {
            c.status = CandidateStatus::Kept;
        } else {
            c.status = CandidateStatus::DroppedNoMoreCopies;
            dropped_ids.push(c.id.clone());
        }
    }
    dropped_ids.sort();
    let held_ids: Vec<String> = held_set.into_iter().collect();

    let revision = prior.map_or(1, |p| p.revision.saturating_add(1));
    let plan = LayerPlan {
        schema_version: LAYER_PLAN_SCHEMA_VERSION,
        run_id: run_id.to_owned(),
        layer,
        target_fact,
        seed,
        revision,
        candidates,
        kept_ids: selection.kept_ids,
        held_ids,
        dropped_ids,
        slots: selection.slots,
        action: selection.action,
        completed: false,
    };
    plan.validate()?;
    Ok(plan)
}

fn ensure_not_symlink(path: &Path, expect_dir: bool) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!("Refusing symlink path: {}", path.display()).into());
            }
            if expect_dir && !meta.file_type().is_dir() {
                return Err(format!("Expected directory path: {}", path.display()).into());
            }
            if !expect_dir && !meta.file_type().is_file() {
                return Err(format!("Expected regular file path: {}", path.display()).into());
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn unique_temp_name(file_name: &str) -> Result<String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let seq = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    Ok(format!(
        ".pending-{file_name}-{nanos}-{}-{seq}.tmp",
        std::process::id()
    ))
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteFailPoint {
    BeforeTempCreate,
    AfterPartialTempWrite,
    BeforeRename,
    AfterRenameBeforeDirSync,
}

fn write_layer_plan_inner(
    path: &Path,
    plan: &LayerPlan,
    #[cfg(test)] fail_at: Option<WriteFailPoint>,
) -> Result<()> {
    plan.validate()?;
    let bytes = serde_json::to_vec_pretty(plan)?;
    if bytes.len() > MAX_LAYER_PLAN_BYTES {
        return Err("Serialized layer plan exceeds maximum allowed size".into());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_not_symlink(parent, true)?;
    durable::create_dir_all(parent)?;
    ensure_not_symlink(parent, true)?;
    ensure_not_symlink(path, false)?;

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Layer plan path needs a UTF-8 file name")?;
    let temp = parent.join(unique_temp_name(file_name)?);

    #[cfg(test)]
    if fail_at == Some(WriteFailPoint::BeforeTempCreate) {
        return Err("simulated crash before temp create".into());
    }

    #[cfg(test)]
    if fail_at == Some(WriteFailPoint::AfterPartialTempWrite) {
        let half = bytes.len() / 2;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, &bytes[..half]))?;
        return Err("simulated crash after partial temp write".into());
    }

    durable::write_new(&temp, &bytes)?;

    #[cfg(test)]
    if fail_at == Some(WriteFailPoint::BeforeRename) {
        return Err("simulated crash before rename".into());
    }

    #[cfg(test)]
    if fail_at == Some(WriteFailPoint::AfterRenameBeforeDirSync) {
        fs::rename(&temp, path)?;
        return Err("simulated crash after rename before directory sync".into());
    }

    durable::rename(&temp, path)?;
    Ok(())
}

/// Atomically persist `plan` using unique temp creation, `sync_all`, rename,
/// and parent-directory sync. Refuses symlinks at parent and target paths.
pub fn write_layer_plan(path: &Path, plan: &LayerPlan) -> Result<()> {
    write_layer_plan_inner(
        path,
        plan,
        #[cfg(test)]
        None,
    )
}

/// Read and validate a `LayerPlan` from disk without following symlinks.
pub fn read_layer_plan(path: &Path) -> Result<LayerPlan> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let parent_meta = fs::symlink_metadata(parent)?;
        if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
            return Err(format!(
                "Refusing non-directory or symlink parent: {}",
                parent.display()
            )
            .into());
        }
    }
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(format!("Refusing non-file or symlink plan: {}", path.display()).into());
    }
    if meta.len() > MAX_LAYER_PLAN_BYTES as u64 {
        return Err("Layer plan file exceeds maximum allowed size".into());
    }
    let bytes = fs::read(path)?;
    if bytes.len() > MAX_LAYER_PLAN_BYTES {
        return Err("Layer plan file exceeds maximum allowed size".into());
    }
    let plan: LayerPlan = serde_json::from_slice(&bytes)?;
    plan.validate()?;
    Ok(plan)
}

/// Persist `plan` durably before invoking `run_buttons`. If plan persistence
/// fails, `run_buttons` is never called (zero buttons pressed).
pub fn execute_layer_with_plan<T, F>(
    plan_path: &Path,
    plan: &LayerPlan,
    run_buttons: F,
) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    write_layer_plan(plan_path, plan)?;
    run_buttons()
}

/// Winner of one paired equal-frame contest between whole runs and a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContestWinner {
    Tree,
    WholeRuns,
    Tie,
}

/// One paired equal-frame contest from #145 / #184 maths review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairedContest {
    pub contest_index: u32,
    pub equal_frame_budget: u64,
    pub whole_frames_used: u64,
    pub tree_frames_used: u64,
    pub whole_champion: RunCandidate,
    pub tree_champion: RunCandidate,
}

/// Summary verdict over eight paired equal-frame contests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContestSummary {
    pub total: usize,
    pub tree_wins: usize,
    pub whole_wins: usize,
    pub ties: usize,
    pub required_tree_wins: usize,
    pub tree_earned_its_place: bool,
    pub winners: Vec<ContestWinner>,
}

/// Judge the #145 paired contest bar from #184: exactly eight equal-frame
/// contests, one champion per side, and the tree must strictly win at least
/// seven of eight.
pub fn judge_paired_contests(contests: &[PairedContest]) -> Result<ContestSummary> {
    if contests.len() != CONTEST_COUNT {
        return Err(format!(
            "Expected {CONTEST_COUNT} paired contests, got {}",
            contests.len()
        )
        .into());
    }
    let mut tree_wins = 0usize;
    let mut whole_wins = 0usize;
    let mut ties = 0usize;
    let mut winners = Vec::with_capacity(CONTEST_COUNT);

    for contest in contests {
        if contest.whole_frames_used > contest.equal_frame_budget
            || contest.tree_frames_used > contest.equal_frame_budget
        {
            return Err(format!(
                "Contest {} exceeded equal frame budget {}",
                contest.contest_index, contest.equal_frame_budget
            )
            .into());
        }
        // A passing champion beats a non-passing one; ignore ID tiebreaker so
        // identical stats and frames report Tie instead of ordering by string.
        let order = (!contest.tree_champion.passed)
            .cmp(&(!contest.whole_champion.passed))
            .then_with(|| {
                (contest.tree_champion.losses > 0).cmp(&(contest.whole_champion.losses > 0))
            })
            .then_with(|| {
                contest
                    .tree_champion
                    .losses
                    .cmp(&contest.whole_champion.losses)
            })
            .then_with(|| {
                contest
                    .whole_champion
                    .rare_finds
                    .cmp(&contest.tree_champion.rare_finds)
            })
            .then_with(|| {
                contest
                    .whole_champion
                    .stat_score
                    .cmp(&contest.tree_champion.stat_score)
            })
            .then_with(|| {
                contest
                    .tree_champion
                    .frames
                    .cmp(&contest.whole_champion.frames)
            });

        let winner = match order {
            Ordering::Less => {
                tree_wins += 1;
                ContestWinner::Tree
            }
            Ordering::Greater => {
                whole_wins += 1;
                ContestWinner::WholeRuns
            }
            Ordering::Equal => {
                ties += 1;
                ContestWinner::Tie
            }
        };
        winners.push(winner);
    }

    Ok(ContestSummary {
        total: contests.len(),
        tree_wins,
        whole_wins,
        ties,
        required_tree_wins: TREE_WINS_TO_PASS,
        tree_earned_its_place: tree_wins >= TREE_WINS_TO_PASS,
        winners,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "pokebrute-fanout-{name}-{}-{}",
                std::process::id(),
                unique_temp_name("dir").unwrap()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn badge_fact(count: u8, name: &str) -> SafeFact {
        SafeFact::Badge {
            count,
            name: name.to_owned(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn candidate(
        id: &str,
        origin: &str,
        layer: u32,
        fact: SafeFact,
        losses: u32,
        rare_finds: u32,
        player_marked: bool,
        stat_score: i64,
        next_gym_score: i64,
        frames: u64,
    ) -> RunCandidate {
        RunCandidate {
            id: id.to_owned(),
            origin_run_id: origin.to_owned(),
            parent_id: None,
            checkpoint_id: format!("cp-{id}"),
            layer,
            fact,
            healed: true,
            standing_still: true,
            passed: true,
            losses,
            rare_finds,
            player_marked,
            stat_score,
            next_gym_score,
            frames,
            held_shiny_ids: Vec::new(),
            status: CandidateStatus::Active,
        }
    }

    #[test]
    fn final_order_and_mixed_eight_slots_hold_rare_and_marked_outside_the_eight() {
        let fact = badge_fact(1, "zephyr");
        let mut pool = vec![
            // Rare find and player-marked runs must be held outside the 8.
            candidate(
                "shiny-slow",
                "orig-a",
                1,
                fact.clone(),
                1,
                1,
                false,
                10,
                10,
                999,
            ),
            candidate(
                "marked-weak",
                "orig-a",
                1,
                fact.clone(),
                0,
                0,
                true,
                5,
                5,
                950,
            ),
            // Strongest final-order runs from orig-a (fast, weak for Bugsy).
            candidate(
                "top-1",
                "orig-a",
                1,
                fact.clone(),
                0,
                0,
                false,
                100,
                10,
                500,
            ),
            candidate("top-2", "orig-a", 1, fact.clone(), 0, 0, false, 99, 12, 510),
            candidate("top-3", "orig-a", 1, fact.clone(), 0, 0, false, 98, 14, 520),
            // Best prepared for next gym (lower stat score so not top 3).
            candidate("gym-1", "orig-a", 1, fact.clone(), 0, 0, false, 80, 95, 650),
            candidate("gym-2", "orig-a", 1, fact.clone(), 0, 0, false, 78, 92, 660),
            // Fastest clean run.
            candidate(
                "fast-0",
                "orig-a",
                1,
                fact.clone(),
                0,
                0,
                false,
                60,
                40,
                300,
            ),
            // Best from another starting run.
            candidate(
                "other-1",
                "orig-b",
                1,
                fact.clone(),
                0,
                0,
                false,
                75,
                50,
                700,
            ),
            // Pool for deterministic draw.
            candidate(
                "draw-1",
                "orig-a",
                1,
                fact.clone(),
                0,
                0,
                false,
                50,
                30,
                800,
            ),
            candidate(
                "draw-2",
                "orig-c",
                1,
                fact.clone(),
                0,
                0,
                false,
                49,
                29,
                810,
            ),
            // Loss run loses strictly to clean runs regardless of stats/time.
            candidate(
                "loss-fast",
                "orig-d",
                1,
                fact.clone(),
                1,
                2,
                false,
                999,
                999,
                100,
            ),
        ];
        // Make loss-fast un-held just for ordering check; copy separately.
        let loss_check = candidate(
            "loss-no-rare",
            "orig-d",
            1,
            fact.clone(),
            1,
            0,
            false,
            999,
            999,
            100,
        );
        assert_eq!(
            compare_final_order(&pool[2], &loss_check),
            Ordering::Less,
            "clean run must beat any loss run"
        );
        // Remove held flag from loss-fast so it stays comparable.
        pool.pop();
        pool.push(loss_check);

        // Unhealed or moving runs are ignored when ranking for the 8 slots.
        let mut unhealed = candidate(
            "unhealed",
            "orig-z",
            1,
            fact.clone(),
            0,
            0,
            false,
            500,
            500,
            1,
        );
        unhealed.healed = false;
        pool.push(unhealed);

        let sel = select_mixed_slots(&pool, &fact, 1, 42);
        assert_eq!(sel.action, LayerAction::Advance);
        assert_eq!(sel.slots.len(), 8);
        assert_eq!(sel.held_ids, vec!["marked-weak", "shiny-slow"]);
        assert!(sel.kept_ids.iter().all(|id| !sel.held_ids.contains(id)));
        assert_eq!(sel.slots[0].kind, KeepSlotKind::FinalOrder);
        assert_eq!(sel.slots[1].kind, KeepSlotKind::FinalOrder);
        assert_eq!(sel.slots[2].kind, KeepSlotKind::FinalOrder);
        assert_eq!(sel.slots[3].kind, KeepSlotKind::NextGymPrepared);
        assert_eq!(sel.slots[4].kind, KeepSlotKind::NextGymPrepared);
        assert_eq!(sel.slots[5].kind, KeepSlotKind::FastestNoLoss);
        assert_eq!(sel.slots[5].candidate_id, "fast-0");
        assert_eq!(sel.slots[6].kind, KeepSlotKind::OtherStartingRun);
        assert_eq!(sel.slots[6].origin_run_id, "orig-b");
        assert_eq!(sel.slots[7].kind, KeepSlotKind::DeterministicDraw);

        // Fewer than four passing triggers TrainMoreOrStepBack.
        let small = vec![
            candidate("s1", "orig-a", 1, fact.clone(), 0, 0, false, 50, 50, 500),
            candidate("s2", "orig-a", 1, fact.clone(), 0, 0, false, 49, 49, 510),
            candidate("s3", "orig-a", 1, fact.clone(), 0, 0, false, 48, 48, 520),
        ];
        let small_sel = select_mixed_slots(&small, &fact, 1, 42);
        assert_eq!(small_sel.passed_count, 3);
        assert_eq!(small_sel.action, LayerAction::TrainMoreOrStepBack);
    }

    #[test]
    fn killed_at_every_write_loses_no_kept_or_held_run_and_blocks_buttons() {
        let dir = TempDir::new("crash");
        let plan_path = dir.0.join("layer-plan.json");
        let f1 = badge_fact(1, "zephyr");
        let f2 = badge_fact(2, "hive");

        let layer1_candidates = vec![
            candidate("l1-rare", "orig-a", 1, f1.clone(), 0, 1, false, 40, 40, 900),
            candidate("l1-mark", "orig-a", 1, f1.clone(), 1, 0, true, 10, 10, 950),
            candidate("l1-a", "orig-a", 1, f1.clone(), 0, 0, false, 90, 20, 400),
            candidate("l1-b", "orig-a", 1, f1.clone(), 0, 0, false, 88, 25, 410),
            candidate("l1-c", "orig-a", 1, f1.clone(), 0, 0, false, 86, 30, 420),
            candidate("l1-d", "orig-b", 1, f1.clone(), 0, 0, false, 70, 90, 500),
            candidate("l1-e", "orig-a", 1, f1.clone(), 0, 0, false, 65, 85, 510),
            candidate("l1-f", "orig-a", 1, f1.clone(), 0, 0, false, 50, 50, 350),
            candidate("l1-g", "orig-c", 1, f1.clone(), 0, 0, false, 55, 40, 600),
            candidate("l1-h", "orig-d", 1, f1.clone(), 0, 0, false, 45, 35, 650),
            candidate("l1-drop", "orig-e", 1, f1.clone(), 0, 0, false, 10, 10, 999),
        ];
        let plan1 = build_layer_plan("crystal-ep1", 1, f1, 7, layer1_candidates, None).unwrap();
        write_layer_plan(&plan_path, &plan1).unwrap();
        let initial_kept = plan1.kept_ids.clone();
        let initial_held = plan1.held_ids.clone();
        assert_eq!(initial_held, vec!["l1-mark", "l1-rare"]);
        assert_eq!(plan1.dropped_ids.len(), 1);
        let dropped_id = &plan1.dropped_ids[0];
        let dropped_cp = format!("cp-{dropped_id}");
        assert!(
            plan1
                .candidates
                .iter()
                .any(|c| c.id == *dropped_id && c.checkpoint_id == dropped_cp),
            "dropped candidate must never be deleted"
        );

        let layer2_candidates = vec![
            candidate("l2-a", "orig-d", 2, f2.clone(), 0, 0, false, 110, 80, 700),
            candidate("l2-b", "orig-b", 2, f2.clone(), 0, 0, false, 105, 78, 720),
            candidate("l2-c", "orig-a", 2, f2.clone(), 0, 0, false, 102, 70, 710),
            candidate("l2-d", "orig-c", 2, f2.clone(), 0, 0, false, 99, 85, 730),
        ];
        let plan2 =
            build_layer_plan("crystal-ep1", 2, f2, 7, layer2_candidates, Some(&plan1)).unwrap();

        // Interrupt at every write step and verify durable state on disk.
        for fail_at in [
            WriteFailPoint::BeforeTempCreate,
            WriteFailPoint::AfterPartialTempWrite,
            WriteFailPoint::BeforeRename,
            WriteFailPoint::AfterRenameBeforeDirSync,
        ] {
            let result = write_layer_plan_inner(&plan_path, &plan2, Some(fail_at));
            assert!(result.is_err(), "expected injected failure at {fail_at:?}");

            let recovered = read_layer_plan(&plan_path).unwrap();
            match fail_at {
                WriteFailPoint::BeforeTempCreate
                | WriteFailPoint::AfterPartialTempWrite
                | WriteFailPoint::BeforeRename => {
                    assert_eq!(recovered.revision, plan1.revision);
                    assert_eq!(recovered.kept_ids, initial_kept);
                    assert_eq!(recovered.held_ids, initial_held);
                }
                WriteFailPoint::AfterRenameBeforeDirSync => {
                    assert_eq!(recovered.revision, plan2.revision);
                    assert_eq!(recovered.kept_ids, plan2.kept_ids);
                    for id in &initial_held {
                        assert!(recovered.held_ids.contains(id));
                    }
                }
            }
        }

        // Write failure prevents any button press inside execute_layer_with_plan.
        #[cfg(unix)]
        {
            let link_dir = dir.0.join("linked");
            let real_dir = dir.0.join("real");
            fs::create_dir_all(&real_dir).unwrap();
            std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
            let bad_path = link_dir.join("plan.json");
            let mut buttons_pressed = false;
            let err = execute_layer_with_plan(&bad_path, &plan2, || {
                buttons_pressed = true;
                Ok(())
            });
            assert!(err.is_err());
            assert!(!buttons_pressed, "no buttons may be pressed if plan fails");
            assert!(read_layer_plan(&bad_path).is_err());
        }
    }

    #[test]
    fn five_starter_synthetic_comparison_mixed_matches_or_beats_top_eight_in_four_of_five() {
        let f1 = badge_fact(1, "zephyr");
        let mut mixed_ge_top8 = 0usize;

        for starter in 0..5u8 {
            let mut pool = Vec::new();
            let mut clean_badge2: BTreeMap<String, bool> = BTreeMap::new();

            // 8 fast fragile runs: high early stat_score, low Bugsy prep.
            // Most faint against Bugsy.
            for i in 0..8u8 {
                let id = format!("s{starter}-fragile-{i}");
                pool.push(candidate(
                    &id,
                    &format!("orig-{starter}-a"),
                    1,
                    f1.clone(),
                    0,
                    0,
                    false,
                    120 - i64::from(i),
                    15 + i64::from(i),
                    400 + u64::from(i) * 5,
                ));
                clean_badge2.insert(id, i == 0 && starter == 4);
            }

            // 6 slower, better-prepared runs: survive Bugsy cleanly.
            for i in 0..6u8 {
                let id = format!("s{starter}-prep-{i}");
                pool.push(candidate(
                    &id,
                    &format!("orig-{starter}-{}", if i % 2 == 0 { "a" } else { "b" }),
                    1,
                    f1.clone(),
                    0,
                    0,
                    false,
                    85 - i64::from(i),
                    95 - i64::from(i) * 2,
                    550 + u64::from(i) * 10,
                ));
                clean_badge2.insert(id, i < 4);
            }

            // 2 extra diverse runs so deterministic draw has candidates.
            for i in 0..2u8 {
                let id = format!("s{starter}-alt-{i}");
                pool.push(candidate(
                    &id,
                    &format!("orig-{starter}-c"),
                    1,
                    f1.clone(),
                    0,
                    0,
                    false,
                    60 - i64::from(i),
                    50,
                    650 + u64::from(i) * 10,
                ));
                clean_badge2.insert(id, i == 0);
            }

            let top8 = select_top_eight_only(&pool, &f1);
            let mixed = select_mixed_slots(&pool, &f1, 1, 100 + u64::from(starter));
            let top8_clean = top8.iter().filter(|id| clean_badge2[*id]).count();
            let mixed_clean = mixed.kept_ids.iter().filter(|id| clean_badge2[*id]).count();
            assert_eq!(top8.len(), 8);
            assert_eq!(mixed.slots.len(), 8);
            if mixed_clean >= top8_clean {
                mixed_ge_top8 += 1;
            }
        }
        assert!(
            mixed_ge_top8 >= 4,
            "mixed slots should match or beat top-8 in at least 4 of 5 starters, got {mixed_ge_top8}/5"
        );
    }

    #[test]
    fn paired_contest_bar_requires_seven_of_eight_and_equal_budget() {
        let f2 = badge_fact(2, "hive");
        let make = |idx: u32, tree_wins: bool| PairedContest {
            contest_index: idx,
            equal_frame_budget: 1_000_000,
            whole_frames_used: 980_000,
            tree_frames_used: 990_000,
            whole_champion: candidate(
                &format!("w-{idx}"),
                "whole",
                2,
                f2.clone(),
                if tree_wins { 1 } else { 0 },
                0,
                false,
                80,
                80,
                160_000,
            ),
            tree_champion: candidate(
                &format!("t-{idx}"),
                "tree",
                2,
                f2.clone(),
                if tree_wins { 0 } else { 1 },
                0,
                false,
                80,
                80,
                150_000,
            ),
        };

        let seven: Vec<_> = (0..8).map(|i| make(i, i < 7)).collect();
        let passed = judge_paired_contests(&seven).unwrap();
        assert_eq!(passed.tree_wins, 7);
        assert_eq!(passed.whole_wins, 1);
        assert!(passed.tree_earned_its_place);

        let six: Vec<_> = (0..8).map(|i| make(i, i < 6)).collect();
        let failed = judge_paired_contests(&six).unwrap();
        assert_eq!(failed.tree_wins, 6);
        assert!(!failed.tree_earned_its_place);

        let mut over_budget = seven;
        over_budget[0].tree_frames_used = 1_000_001;
        assert!(judge_paired_contests(&over_budget).is_err());
    }
}
