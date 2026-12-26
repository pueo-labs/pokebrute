//! Fan-out, choice, family tree, versus card, and delayed-effect presenter (#157).
//!
//! Pure safe Rust enforcing every #157 rule:
//! - Named runs from the same save, explicit selection rule on screen, and a
//!   visual cut line separating advancing runs from fall-outs.
//! - One-sentence reason for every branch's outcome.
//! - Complete parent -> child family tree with one unbroken line from first
//!   press to end, plus openable set-aside runs and held shiny branches.
//! - Always states exact try count ("best of 24", never "first try").
//! - Every effect and commentary line traces to a recorded event ID.
//! - Every effect waits `EFFECT_DELAY_MS` (1,400 ms) after memory changes so
//!   hits and KOs never spoil the visual moment on screen.
//! - Zero strobing; calm/reduced-motion toggle and mute toggle are first-class.

use super::{show::ShowPalette, story_view::Canvas};
use pokebrute::{
    Result,
    fanout::{CandidateStatus, KeepSlotKind, LayerAction, LayerPlan},
    replay::cut_caption,
};
use std::collections::{BTreeMap, BTreeSet};

/// Delay between memory change and visible effect (owner's #157 rule: ~1.4 s).
pub const EFFECT_DELAY_MS: u64 = 1_400;
/// Steady display duration once a delayed effect becomes visible.
pub const EFFECT_HOLD_MS: u64 = 2_400;

/// Format a branch try label guaranteeing exact counts ("best of N", never
/// "first try").
pub fn format_tries_label(rank: Option<usize>, total_tries: u64) -> String {
    let total = total_tries.max(1);
    match (rank, total) {
        (Some(1), 1) => "1 try".into(),
        (Some(1), n) => format!("best of {n}"),
        (Some(r), n) => format!("#{r} of {n} tries"),
        (None, 1) => "1 try".into(),
        (None, n) => format!("{n} tries"),
    }
}

/// Terminal or live outcome of one branch in a fan-out or family tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Advanced {
        reason: String,
    },
    FellOut {
        reason: String,
    },
    HeldShiny {
        checkpoint_id: String,
        reason: String,
    },
    SetAside {
        reason: String,
        session_path: Option<String>,
    },
    #[allow(dead_code)]
    InProgress,
}

impl RunOutcome {
    pub fn short_tag(&self) -> &'static str {
        match self {
            Self::Advanced { .. } => "GOES ON",
            Self::FellOut { .. } => "OUT",
            Self::HeldShiny { .. } => "SHINY HELD",
            Self::SetAside { .. } => "SET ASIDE",
            Self::InProgress => "RUNNING",
        }
    }

    #[allow(dead_code)]
    pub fn reason(&self) -> &str {
        match self {
            Self::Advanced { reason }
            | Self::FellOut { reason }
            | Self::HeldShiny { reason, .. }
            | Self::SetAside { reason, .. } => reason,
            Self::InProgress => "Still running.",
        }
    }
}

/// One named branch run inside a fan-out stage and the full family tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSummary {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub outcome: RunOutcome,
    pub rank: Option<usize>,
    pub tries_in_group: u64,
    pub score_line: String,
    pub one_line_reason: String,
    pub frames_played: u64,
    pub skipped_frames: u64,
    /// Optional mixed-slot keep tags (e.g. `["Slot 1: Quilava", "Slot 2: Mareep"]`).
    pub kept_slots: Vec<String>,
}

impl BranchSummary {
    pub fn tries_caption(&self) -> String {
        format_tries_label(self.rank, self.tries_in_group)
    }

    pub fn is_openable(&self) -> bool {
        matches!(
            self.outcome,
            RunOutcome::SetAside {
                session_path: Some(_),
                ..
            } | RunOutcome::HeldShiny { .. }
        )
    }
}

/// One 1 -> N fan-out stage from a single shared save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanoutStage {
    pub name: String,
    pub save_origin: String,
    pub rule: String,
    /// Branches at indices `< cut_line` lie above the cut line.
    pub cut_line: usize,
    pub stake_line: String,
    pub total_tries: u64,
    pub skipped_frames: u64,
    pub branches: Vec<BranchSummary>,
    pub pick_your_winner: Option<String>,
}

impl FanoutStage {
    pub fn advancing_count(&self) -> usize {
        self.branches
            .iter()
            .filter(|b| matches!(b.outcome, RunOutcome::Advanced { .. }))
            .count()
    }

    pub fn fell_out_count(&self) -> usize {
        self.branches
            .iter()
            .filter(|b| matches!(b.outcome, RunOutcome::FellOut { .. }))
            .count()
    }

    pub fn held_shiny_count(&self) -> usize {
        self.branches
            .iter()
            .filter(|b| matches!(b.outcome, RunOutcome::HeldShiny { .. }))
            .count()
    }

    pub fn skipped_caption(&self) -> Option<String> {
        (self.skipped_frames > 0).then(|| cut_caption(self.skipped_frames))
    }
}

/// Validated parent -> child family tree of every run from first press to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyTree {
    nodes: Vec<BranchSummary>,
    index_by_id: BTreeMap<String, usize>,
}

impl FamilyTree {
    pub fn new(nodes: Vec<BranchSummary>) -> Result<Self> {
        let mut index_by_id = BTreeMap::new();
        for (idx, node) in nodes.iter().enumerate() {
            if index_by_id.insert(node.id.clone(), idx).is_some() {
                return Err(format!("Duplicate branch id in family tree: {}", node.id).into());
            }
        }
        for node in &nodes {
            if let Some(parent) = &node.parent_id
                && !index_by_id.contains_key(parent)
            {
                return Err(
                    format!("Branch {} references missing parent {parent}", node.id).into(),
                );
            }
            // Reject cycles by walking ancestor pointers.
            let mut seen = BTreeSet::new();
            let mut cursor = Some(node.id.as_str());
            while let Some(id) = cursor {
                if !seen.insert(id) {
                    return Err(format!("Cycle detected in family tree at {id}").into());
                }
                let next_idx = index_by_id[id];
                cursor = nodes[next_idx].parent_id.as_deref();
            }
        }
        Ok(Self { nodes, index_by_id })
    }

    #[allow(dead_code)]
    pub fn nodes(&self) -> &[BranchSummary] {
        &self.nodes
    }

    pub fn get(&self, id: &str) -> Option<&BranchSummary> {
        self.index_by_id.get(id).map(|&idx| &self.nodes[idx])
    }

    /// Return the single unbroken ancestor chain from the root first press to
    /// `target_id` (or the deepest advancing branch when omitted).
    pub fn spine_ids(&self, target_id: Option<&str>) -> Vec<&str> {
        let leaf = target_id
            .and_then(|id| self.index_by_id.get(id).copied())
            .or_else(|| {
                self.nodes
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, n)| matches!(n.outcome, RunOutcome::Advanced { .. }))
                    .map(|(idx, _)| idx)
                    .or_else(|| (!self.nodes.is_empty()).then_some(0))
            });
        let Some(mut idx) = leaf else {
            return Vec::new();
        };
        let mut chain = Vec::new();
        loop {
            let node = &self.nodes[idx];
            chain.push(node.id.as_str());
            match node.parent_id.as_deref() {
                Some(parent) => idx = self.index_by_id[parent],
                None => break,
            }
        }
        chain.reverse();
        chain
    }

    pub fn set_aside_runs(&self) -> Vec<&BranchSummary> {
        self.nodes
            .iter()
            .filter(|n| matches!(n.outcome, RunOutcome::SetAside { .. }))
            .collect()
    }

    pub fn held_shiny_runs(&self) -> Vec<&BranchSummary> {
        self.nodes
            .iter()
            .filter(|n| matches!(n.outcome, RunOutcome::HeldShiny { .. }))
            .collect()
    }
}

/// Versus card rendered during a gym fight or key match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersusCard {
    pub left_name: String,
    pub left_level: u8,
    pub left_hp: u32,
    pub left_max_hp: u32,
    pub right_name: String,
    pub right_level: u8,
    pub right_hp: u32,
    pub right_max_hp: u32,
    pub stake_line: String,
    pub commentary: String,
}

/// Event kinds allowed for delayed visual commentary.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum RecordedEffectKind {
    Damage { amount: u32, target: String },
    Ko { target: String },
    LevelUp { name: String, level: u8 },
    BadgeReveal { name: String },
    Catch { name: String },
    Loss { detail: String },
    ShinyHold { name: String },
}

/// One visual effect tied to a recorded event and its memory-change timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedEffect {
    pub id: u64,
    pub source_event_id: String,
    pub detected_at_ms: u64,
    pub kind: RecordedEffectKind,
    pub caption: String,
}

/// Visible effect emitted only after `EFFECT_DELAY_MS`. Never strobes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleEffect<'a> {
    pub effect: &'a RecordedEffect,
    pub play_sound: bool,
    pub strobe: bool,
    pub calm: bool,
}

/// Queue enforcing the 1.4-second post-memory-change delay and event provenance.
#[derive(Debug, Default, Clone)]
pub struct EffectQueue {
    items: Vec<RecordedEffect>,
}

impl EffectQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, effect: RecordedEffect) -> Result<()> {
        if effect.source_event_id.trim().is_empty() {
            return Err("Effect must reference a recorded event id".into());
        }
        self.items.push(effect);
        Ok(())
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Return effects eligible to be displayed at `now_ms`. Any effect whose
    /// memory change occurred less than `EFFECT_DELAY_MS` (1,400 ms) ago is
    /// strictly withheld to avoid spoiling hits or KOs.
    pub fn visible_at(&self, now_ms: u64, calm: bool, muted: bool) -> Vec<VisibleEffect<'_>> {
        self.items
            .iter()
            .filter(|item| {
                let show_at = item.detected_at_ms.saturating_add(EFFECT_DELAY_MS);
                let hide_at = show_at.saturating_add(EFFECT_HOLD_MS);
                now_ms >= show_at && now_ms < hide_at
            })
            .map(|effect| VisibleEffect {
                effect,
                play_sound: !muted,
                strobe: false,
                calm,
            })
            .collect()
    }
}

/// Presenter tying together the fan-out stage, family tree, versus card,
/// delayed effects, calm mode (reusing #159 reduced motion), and mute toggle.
#[derive(Debug, Clone)]
pub struct FanoutPresenter {
    pub is_demo: bool,
    pub stage: FanoutStage,
    pub tree: FamilyTree,
    pub versus: Option<VersusCard>,
    pub effects: EffectQueue,
    pub calm: bool,
    pub muted: bool,
    pub opened_set_aside: Option<String>,
}

impl FanoutPresenter {
    /// Build a live presenter from a real persisted `fanout::LayerPlan`
    /// (`is_demo == false`), preserving held shinies outside the 8 mixed
    /// slots, exact cut line, try counts, and parent -> child tree.
    #[allow(dead_code)]
    pub fn from_layer_plan(plan: &LayerPlan, stake_line: String) -> Result<Self> {
        plan.validate()?;
        let total_tries = plan.candidates.len() as u64;
        let mut slot_labels: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for slot in &plan.slots {
            let label = match slot.kind {
                KeepSlotKind::FinalOrder => "Final order",
                KeepSlotKind::NextGymPrepared => "Next gym",
                KeepSlotKind::FastestNoLoss => "Fastest no-loss",
                KeepSlotKind::OtherStartingRun => "Other start",
                KeepSlotKind::DeterministicDraw => "Fixed draw",
            };
            slot_labels
                .entry(slot.candidate_id.as_str())
                .or_default()
                .push(label.to_owned());
        }

        let mut branches = Vec::with_capacity(plan.candidates.len());
        let mut sorted = plan.candidates.clone();
        sorted.sort_by_key(|c| match c.status {
            CandidateStatus::Kept => 0u8,
            CandidateStatus::Held => 1,
            CandidateStatus::Active => 2,
            CandidateStatus::DroppedNoMoreCopies => 3,
        });

        let mut cut_line = 0usize;
        for (idx, cand) in sorted.iter().enumerate() {
            if cand.status == CandidateStatus::Kept {
                cut_line = idx + 1;
            }
            let outcome = match cand.status {
                CandidateStatus::Kept => RunOutcome::Advanced {
                    reason: format!(
                        "{} losses, {} rare, stat {}, {} frames.",
                        cand.losses, cand.rare_finds, cand.stat_score, cand.frames
                    ),
                },
                CandidateStatus::Held => RunOutcome::HeldShiny {
                    checkpoint_id: cand.checkpoint_id.clone(),
                    reason: if !cand.held_shiny_ids.is_empty() {
                        format!(
                            "Held outside the 8 slots ({} shiny encounter(s)).",
                            cand.held_shiny_ids.len()
                        )
                    } else {
                        "Held outside the 8 slots (rare find or player mark).".into()
                    },
                },
                CandidateStatus::DroppedNoMoreCopies => RunOutcome::FellOut {
                    reason: "No more copies; checkpoint preserved.".into(),
                },
                CandidateStatus::Active => RunOutcome::InProgress,
            };
            let one_line_reason = outcome.reason().to_owned();
            let kept_slots = slot_labels
                .get(cand.id.as_str())
                .cloned()
                .unwrap_or_default();
            branches.push(BranchSummary {
                id: cand.id.clone(),
                name: cand.id.clone(),
                parent_id: cand.parent_id.clone(),
                outcome,
                rank: Some(idx + 1),
                tries_in_group: total_tries.max(1),
                score_line: format!(
                    "L:{} R:{} S:{} | {} f",
                    cand.losses, cand.rare_finds, cand.stat_score, cand.frames
                ),
                one_line_reason,
                frames_played: cand.frames,
                skipped_frames: 0,
                kept_slots,
            });
        }

        // Only link parent IDs present in this plan's node list so single-layer
        // plans render cleanly without missing-parent errors.
        let present: BTreeSet<String> = branches.iter().map(|b| b.id.clone()).collect();
        let tree_nodes: Vec<BranchSummary> = branches
            .iter()
            .cloned()
            .map(|mut b| {
                if b.parent_id.as_ref().is_some_and(|p| !present.contains(p)) {
                    b.parent_id = None;
                }
                b
            })
            .collect();
        let tree = FamilyTree::new(tree_nodes)?;
        let rule = match plan.action {
            LayerAction::Advance => {
                "RULE: 8 mixed slots (3 final, 2 gym, 1 fast, 1 other, 1 draw); shinies held"
            }
            LayerAction::TrainMoreOrStepBack => {
                "RULE: Under 4 passed - train more or step back (shinies still held)"
            }
        };

        Ok(Self {
            is_demo: false,
            stage: FanoutStage {
                name: format!("{} - Layer {}", plan.run_id, plan.layer),
                save_origin: format!("Run {} layer {}", plan.run_id, plan.layer),
                rule: rule.into(),
                cut_line,
                stake_line,
                total_tries: total_tries.max(1),
                skipped_frames: 0,
                branches,
                pick_your_winner: None,
            },
            tree,
            versus: None,
            effects: EffectQueue::new(),
            calm: false,
            muted: false,
            opened_set_aside: None,
        })
    }

    pub fn pick_winner(&mut self, branch_index: usize) -> Option<&str> {
        let branch = self.stage.branches.get(branch_index)?;
        self.stage.pick_your_winner = Some(branch.name.clone());
        self.stage.pick_your_winner.as_deref()
    }

    pub fn open_set_aside(&mut self, id: &str) -> Result<&BranchSummary> {
        let node = self
            .tree
            .get(id)
            .ok_or_else(|| format!("Unknown branch id: {id}"))?;
        if !node.is_openable() {
            return Err(format!("Branch {id} cannot be opened").into());
        }
        self.opened_set_aside = Some(node.id.clone());
        Ok(node)
    }

    pub fn summary_line(&self) -> String {
        let tries = format_tries_label(Some(1), self.stage.total_tries);
        let pick = self.stage.pick_your_winner.as_deref().unwrap_or("none yet");
        format!(
            "{} ({}) | {} advance, {} out, {} shiny held | Pick: {} | Calm: {} | Mute: {}",
            self.stage.name,
            tries,
            self.stage.advancing_count(),
            self.stage.fell_out_count(),
            self.stage.held_shiny_count(),
            pick,
            if self.calm { "On" } else { "Off" },
            if self.muted { "On" } else { "Off" },
        )
    }

    /// Clearly labelled synthetic 8-run Azalea Gym fan-out and 24-try family
    /// tree preview (zero copyrighted frames or live run data).
    pub fn demo_presenter() -> Self {
        let branches = vec![
            BranchSummary {
                id: "az-01".into(),
                name: "Run 3 - Ridge".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::Advanced {
                    reason: "Won with 41/55 HP left after two Embers.".into(),
                },
                rank: Some(1),
                tries_in_group: 24,
                score_line: "41/55 HP | 2,140 f".into(),
                one_line_reason: "Highest HP left and fewest frames.".into(),
                frames_played: 2_140,
                skipped_frames: 0,
                kept_slots: vec!["Slot 1: Quilava".into(), "Slot 2: Geodude".into()],
            },
            BranchSummary {
                id: "az-02".into(),
                name: "Run 6 - Cedar".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::Advanced {
                    reason: "Won with 34/55 HP left using Smokescreen first.".into(),
                },
                rank: Some(2),
                tries_in_group: 24,
                score_line: "34/55 HP | 2,310 f".into(),
                one_line_reason: "Safe dodge line beat Scyther cleanly.".into(),
                frames_played: 2_310,
                skipped_frames: 0,
                kept_slots: vec!["Slot 1: Quilava".into()],
            },
            BranchSummary {
                id: "az-03".into(),
                name: "Run 1 - Harbor".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::FellOut {
                    reason: "Won with 12/55 HP left; below cut line.".into(),
                },
                rank: Some(3),
                tries_in_group: 24,
                score_line: "12/55 HP | 2,890 f".into(),
                one_line_reason: "Too slow and low HP for cut line.".into(),
                frames_played: 2_890,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
            BranchSummary {
                id: "az-04".into(),
                name: "Run 5 - Moss".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::FellOut {
                    reason: "Lost to Scyther Fury Cutter ramp.".into(),
                },
                rank: Some(4),
                tries_in_group: 24,
                score_line: "0/55 HP | 1,620 f".into(),
                one_line_reason: "Blackout after missed Smokescreen.".into(),
                frames_played: 1_620,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
            BranchSummary {
                id: "az-05".into(),
                name: "Run 2 - Flint".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::HeldShiny {
                    checkpoint_id: "ckpt-shiny-019".into(),
                    reason: "Wild shiny Metapod held at checkpoint before fight.".into(),
                },
                rank: Some(5),
                tries_in_group: 24,
                score_line: "HOLD | ckpt-019".into(),
                one_line_reason: "Shiny preserved; zero balls spent.".into(),
                frames_played: 980,
                skipped_frames: 0,
                kept_slots: vec!["Shiny hold: Metapod".into()],
            },
            BranchSummary {
                id: "az-06".into(),
                name: "Run 4 - Pine".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::FellOut {
                    reason: "Won with 9/55 HP left; below cut line.".into(),
                },
                rank: Some(6),
                tries_in_group: 24,
                score_line: "9/55 HP | 3,020 f".into(),
                one_line_reason: "Took extra critical hit from Scyther.".into(),
                frames_played: 3_020,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
            BranchSummary {
                id: "az-07".into(),
                name: "Run 7 - Birch".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::SetAside {
                    reason: "Kept aside: caught Mareep for alternate team.".into(),
                    session_path: Some("sessions/az-07-birch".into()),
                },
                rank: Some(7),
                tries_in_group: 24,
                score_line: "22/55 HP | saved".into(),
                one_line_reason: "Set aside; open anytime to replay.".into(),
                frames_played: 2_610,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
            BranchSummary {
                id: "az-08".into(),
                name: "Run 8 - Slate".into(),
                parent_id: Some("root-azalea".into()),
                outcome: RunOutcome::FellOut {
                    reason: "Stuck loop handed back cleanly.".into(),
                },
                rank: Some(8),
                tries_in_group: 24,
                score_line: "0/55 HP | stopped".into(),
                one_line_reason: "Fell out after 6 stalled turns.".into(),
                frames_played: 1_900,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
        ];

        let mut tree_nodes = vec![
            BranchSummary {
                id: "root-boot".into(),
                name: "First press".into(),
                parent_id: None,
                outcome: RunOutcome::Advanced {
                    reason: "Power-on proof verified.".into(),
                },
                rank: Some(1),
                tries_in_group: 1,
                score_line: "Frame 0".into(),
                one_line_reason: "Verified power-on seed.".into(),
                frames_played: 12_400,
                skipped_frames: 0,
                kept_slots: Vec::new(),
            },
            BranchSummary {
                id: "root-azalea".into(),
                name: "Azalea Save".into(),
                parent_id: Some("root-boot".into()),
                outcome: RunOutcome::Advanced {
                    reason: "Shared checkpoint before Bugsy.".into(),
                },
                rank: Some(1),
                tries_in_group: 12,
                score_line: "Zephyr cleared".into(),
                one_line_reason: "Shared save for 8-way race.".into(),
                frames_played: 78_340,
                skipped_frames: 14_220,
                kept_slots: Vec::new(),
            },
        ];
        tree_nodes.extend(branches.clone());
        let tree = FamilyTree::new(tree_nodes).expect("demo tree is valid");

        let mut effects = EffectQueue::new();
        effects
            .push(RecordedEffect {
                id: 1,
                source_event_id: "evt-az-01-ember-2".into(),
                detected_at_ms: 0,
                kind: RecordedEffectKind::Damage {
                    amount: 24,
                    target: "Scyther".into(),
                },
                caption: "Recorded hit: 24 damage to Scyther (1.4s delayed).".into(),
            })
            .unwrap();
        effects
            .push(RecordedEffect {
                id: 2,
                source_event_id: "evt-az-01-badge".into(),
                detected_at_ms: 100,
                kind: RecordedEffectKind::BadgeReveal {
                    name: "Hive Badge".into(),
                },
                caption: "Badge reveal: Hive Badge earned (best of 24).".into(),
            })
            .unwrap();

        Self {
            is_demo: true,
            stage: FanoutStage {
                name: "Azalea Gym 8-Run Race".into(),
                save_origin: "Azalea Save (ckpt-azalea)".into(),
                rule: "RULE: Top 2 advance by HP left, then fewest frames".into(),
                cut_line: 2,
                stake_line: "AT STAKE: Hive Badge (best of 24)".into(),
                total_tries: 24,
                skipped_frames: 14_220,
                branches,
                pick_your_winner: None,
            },
            tree,
            versus: Some(VersusCard {
                left_name: "QUILAVA".into(),
                left_level: 19,
                left_hp: 41,
                left_max_hp: 55,
                right_name: "SCYTHER".into(),
                right_level: 16,
                right_hp: 12,
                right_max_hp: 48,
                stake_line: "AZALEA GYM | HIVE BADGE".into(),
                commentary: "Ember landed after Smokescreen dropped accuracy.".into(),
            }),
            effects,
            calm: false,
            muted: false,
            opened_set_aside: None,
        }
    }
}

/// Render a high-contrast 1280x720 fan-out, cut-line, versus-card, delayed
/// effect, and parent -> child family tree board (zero strobing, zero sprites).
pub fn render_fanout_board(
    presenter: &FanoutPresenter,
    now_ms: u64,
    width: u32,
    height: u32,
    palette: &ShowPalette,
) -> Vec<u8> {
    let bg = palette.background;
    let card = [19, 29, 32, 255];
    let card_hi = [26, 44, 58, 255];
    let line = [46, 62, 66, 255];
    let text = [244, 240, 223, 255];
    let dim = [148, 168, 170, 255];
    let accent = palette.best;
    let good = palette.hit;
    let info = palette.near_miss;
    let warn = [232, 166, 92, 255];
    let loss = [217, 83, 79, 255];

    let mut c = Canvas::new(width, height, bg);
    let pad = 22u32;

    // Header banner
    let title = if presenter.is_demo {
        format!("{} (DEMO DATA)", presenter.stage.name)
    } else {
        presenter.stage.name.clone()
    };
    c.fill_card(pad, pad, width - pad * 2, 74, card, line);
    c.fill_rect(pad + 14, pad + 14, 6, 46, good);
    c.draw_text(pad + 30, pad + 12, 3, text, &title, 44);
    c.draw_text(pad + 30, pad + 48, 1, accent, &presenter.stage.rule, 120);

    // Stake + calm/mute badges
    let badge_x = width - pad - 418;
    c.draw_text(badge_x, pad + 16, 2, warn, &presenter.stage.stake_line, 34);
    let flags = format!(
        "CALM: {} | MUTE: {} | {}",
        if presenter.calm { "ON" } else { "OFF" },
        if presenter.muted { "ON" } else { "OFF" },
        format_tries_label(Some(1), presenter.stage.total_tries)
    );
    c.draw_text(badge_x, pad + 44, 1, dim, &flags, 56);

    // Left column: 1 -> N branches with cut line
    let top_y = pad + 88;
    let left_w = (width - pad * 3) * 56 / 100;
    let right_x = pad * 2 + left_w;
    let right_w = width - pad - right_x;
    let main_h = height - top_y - pad - 154;

    c.fill_card(pad, top_y, left_w, main_h, card, line);
    c.draw_text(
        pad + 16,
        top_y + 12,
        2,
        dim,
        &format!("FROM: {}", presenter.stage.save_origin),
        48,
    );
    if let Some(skipped) = presenter.stage.skipped_caption() {
        c.draw_text(pad + 16, top_y + 34, 1, warn, &skipped, 60);
    }

    let mut ry = top_y + 48;
    let row_h = 37u32;
    let row_gap = 4u32;
    for (idx, branch) in presenter.stage.branches.iter().take(8).enumerate() {
        if idx == presenter.stage.cut_line {
            c.draw_dashed_hline(pad + 16, pad + left_w - 16, ry + 1, (10, 6), 2, accent);
            c.draw_text(
                pad + 20,
                ry + 6,
                1,
                accent,
                "CUT LINE (BELOW = NOT IN 8 SLOTS; SHINIES HELD)",
                52,
            );
            ry += 17;
        }
        if ry + row_h > top_y + main_h - 6 {
            break;
        }
        let border = match branch.outcome {
            RunOutcome::Advanced { .. } => good,
            RunOutcome::HeldShiny { .. } => accent,
            RunOutcome::SetAside { .. } => info,
            RunOutcome::FellOut { .. } => loss,
            RunOutcome::InProgress => dim,
        };
        let is_pick = presenter.stage.pick_your_winner.as_deref() == Some(branch.name.as_str());
        c.fill_card(
            pad + 14,
            ry,
            left_w - 28,
            row_h,
            if is_pick { card_hi } else { bg },
            border,
        );
        let head = format!(
            "{}  [{}]  {}  {}",
            branch.name,
            branch.outcome.short_tag(),
            branch.tries_caption(),
            if is_pick { "PICK" } else { "" }
        );
        c.draw_text(pad + 24, ry + 5, 2, border, &head, 52);
        let slot_tags = if branch.kept_slots.is_empty() {
            String::new()
        } else {
            format!("[{}] ", branch.kept_slots.join(", "))
        };
        let sub = format!(
            "{}{} | {}",
            slot_tags, branch.score_line, branch.one_line_reason
        );
        c.draw_text(pad + 24, ry + 24, 1, dim, &sub, 100);
        ry += row_h + row_gap;
    }

    // Right column: versus card + big HP bars (or live LayerPlan summary) + delayed effect banner
    c.fill_card(right_x, top_y, right_w, main_h, card, line);
    if let Some(vs) = &presenter.versus {
        c.draw_text(right_x + 16, top_y + 12, 2, dim, "VERSUS CARD (1X)", 28);
        c.draw_text(right_x + 16, top_y + 36, 1, accent, &vs.stake_line, 64);

        // Left HP block
        let vy = top_y + 62;
        c.fill_card(right_x + 14, vy, right_w - 28, 72, bg, good);
        c.draw_text(
            right_x + 26,
            vy + 10,
            2,
            text,
            &format!("{} LV {}", vs.left_name, vs.left_level),
            30,
        );
        c.draw_text(
            right_x + right_w - 150,
            vy + 10,
            2,
            good,
            &format!("{} / {}", vs.left_hp, vs.left_max_hp),
            16,
        );
        c.draw_bar(
            (right_x + 26, vy + 40, right_w - 52, 18),
            vs.left_hp as f32 / vs.left_max_hp.max(1) as f32,
            [38, 50, 54, 255],
            good,
        );

        // Right HP block
        let oy = vy + 86;
        c.fill_card(right_x + 14, oy, right_w - 28, 72, bg, loss);
        c.draw_text(
            right_x + 26,
            oy + 10,
            2,
            text,
            &format!("{} LV {}", vs.right_name, vs.right_level),
            30,
        );
        c.draw_text(
            right_x + right_w - 150,
            oy + 10,
            2,
            loss,
            &format!("{} / {}", vs.right_hp, vs.right_max_hp),
            16,
        );
        c.draw_bar(
            (right_x + 26, oy + 40, right_w - 52, 18),
            vs.right_hp as f32 / vs.right_max_hp.max(1) as f32,
            [38, 50, 54, 255],
            loss,
        );

        c.draw_text(right_x + 16, oy + 90, 1, dim, "COMMENTARY (RECORDED):", 40);
        c.draw_text(right_x + 16, oy + 108, 1, text, &vs.commentary, 76);
    } else {
        c.draw_text(right_x + 16, top_y + 12, 2, dim, "LIVE LAYER SUMMARY", 28);
        c.draw_text(
            right_x + 16,
            top_y + 42,
            2,
            good,
            &format!("ADVANCING (KEPT): {}", presenter.stage.advancing_count()),
            34,
        );
        c.draw_text(
            right_x + 16,
            top_y + 70,
            2,
            accent,
            &format!("HELD SHINIES: {}", presenter.stage.held_shiny_count()),
            34,
        );
        c.draw_text(
            right_x + 16,
            top_y + 98,
            2,
            loss,
            &format!("OUT (NO COPIES): {}", presenter.stage.fell_out_count()),
            34,
        );
        c.draw_text(
            right_x + 16,
            top_y + 132,
            1,
            dim,
            "MIXED SLOTS: 3 FINAL, 2 GYM, 1 FAST, 1 OTHER, 1 DRAW",
            68,
        );
        c.draw_text(
            right_x + 16,
            top_y + 152,
            1,
            accent,
            "RARE FINDS AND PLAYER MARKS STAY HELD OUTSIDE THE 8.",
            68,
        );
        c.draw_text(
            right_x + 16,
            top_y + 178,
            1,
            dim,
            &format!(
                "TOTAL TRIES: {} | DROPPED CHECKPOINTS KEPT INTACT.",
                format_tries_label(Some(1), presenter.stage.total_tries)
            ),
            68,
        );
    }

    // Delayed effects box (zero strobing; strictly after 1.4s delay)
    let eff_y = top_y + main_h - 144;
    let visible = presenter
        .effects
        .visible_at(now_ms, presenter.calm, presenter.muted);
    c.fill_card(
        right_x + 14,
        eff_y,
        right_w - 28,
        128,
        if visible.is_empty() { bg } else { card_hi },
        if visible.is_empty() { line } else { accent },
    );
    c.draw_text(
        right_x + 26,
        eff_y + 12,
        2,
        accent,
        "EFFECTS (1.4S DELAY, NO STROBE)",
        34,
    );
    if visible.is_empty() {
        c.draw_text(
            right_x + 26,
            eff_y + 48,
            1,
            dim,
            "Waiting for picture to catch up with memory change.",
            66,
        );
    } else {
        for (i, item) in visible.iter().take(2).enumerate() {
            let ey = eff_y + 42 + (i as u32) * 38;
            c.draw_text(right_x + 26, ey, 1, text, &item.effect.caption, 66);
            c.draw_text(
                right_x + 26,
                ey + 16,
                1,
                dim,
                &format!(
                    "SRC: {} | SOUND: {}",
                    item.effect.source_event_id,
                    if item.play_sound { "ON" } else { "MUTED" }
                ),
                66,
            );
        }
    }

    // Bottom family tree strip: unbroken spine + held shiny + set aside
    let tree_y = top_y + main_h + 14;
    let tree_h = height.saturating_sub(tree_y + pad);
    c.fill_card(pad, tree_y, width - pad * 2, tree_h, card, line);
    c.draw_text(
        pad + 16,
        tree_y + 12,
        2,
        dim,
        "FAMILY TREE (ROOT -> BEST RUN)",
        36,
    );

    let spine = presenter.tree.spine_ids(None);
    let sx0 = pad + 26;
    let sy = tree_y + 58;
    let step = 280u32;
    for (i, id) in spine.iter().take(4).enumerate() {
        let nx = sx0 + (i as u32) * step;
        if i > 0 {
            c.draw_line(
                (nx - 72) as i32,
                (sy + 20) as i32,
                nx as i32,
                (sy + 20) as i32,
                2,
                good,
            );
        }
        let label = presenter
            .tree
            .get(id)
            .map(|n| n.name.as_str())
            .unwrap_or(id);
        c.fill_card(nx, sy, 208, 42, card_hi, good);
        c.draw_text(nx + 10, sy + 14, 2, text, label, 18);
    }

    let side_y = tree_y + 110;
    let mut notes = Vec::new();
    for s in presenter.tree.held_shiny_runs() {
        notes.push(format!("HELD SHINY: {}", s.name));
    }
    for s in presenter.tree.set_aside_runs() {
        notes.push(format!("SET ASIDE (OPENABLE): {}", s.name));
    }
    if !notes.is_empty() {
        c.draw_text(pad + 26, side_y, 1, accent, &notes.join("   |   "), 120);
    }

    c.into_rgba()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::theme::ThemeKind;

    #[test]
    fn tries_label_always_states_count_and_never_first_try() {
        assert_eq!(format_tries_label(Some(1), 1), "1 try");
        assert_eq!(format_tries_label(Some(1), 24), "best of 24");
        assert_eq!(format_tries_label(Some(3), 8), "#3 of 8 tries");
        assert_eq!(format_tries_label(None, 24), "24 tries");
        for n in [1u64, 2, 8, 24, 100] {
            let s = format_tries_label(Some(1), n).to_ascii_lowercase();
            assert!(!s.contains("first try"), "forbidden phrase in {s}");
        }
    }

    #[test]
    fn effects_wait_1400ms_never_strobe_and_require_recorded_source_event() {
        let mut queue = EffectQueue::new();
        assert!(
            queue
                .push(RecordedEffect {
                    id: 99,
                    source_event_id: "   ".into(),
                    detected_at_ms: 0,
                    kind: RecordedEffectKind::Ko {
                        target: "Scyther".into()
                    },
                    caption: "bad".into(),
                })
                .is_err()
        );

        queue
            .push(RecordedEffect {
                id: 1,
                source_event_id: "evt-ko-1".into(),
                detected_at_ms: 1_000,
                kind: RecordedEffectKind::Ko {
                    target: "Scyther".into(),
                },
                caption: "KO: Scyther".into(),
            })
            .unwrap();

        // Strictly withheld before 1,000 + 1,400 = 2,400 ms.
        assert!(queue.visible_at(1_000, false, false).is_empty());
        assert!(queue.visible_at(2_399, false, false).is_empty());

        let vis = queue.visible_at(2_400, true, true);
        assert_eq!(vis.len(), 1);
        assert_eq!(vis[0].effect.source_event_id, "evt-ko-1");
        assert!(!vis[0].strobe);
        assert!(vis[0].calm);
        assert!(!vis[0].play_sound);

        let loud = queue.visible_at(2_500, false, false);
        assert!(loud[0].play_sound);
        assert!(!loud[0].strobe);

        // Expires cleanly after EFFECT_HOLD_MS.
        assert!(
            queue
                .visible_at(2_400 + EFFECT_HOLD_MS, false, false)
                .is_empty()
        );
    }

    #[test]
    fn family_tree_tracks_spine_held_shinies_and_openable_set_aside_runs() {
        let mut presenter = FanoutPresenter::demo_presenter();
        let spine = presenter.tree.spine_ids(Some("az-01"));
        assert_eq!(spine, vec!["root-boot", "root-azalea", "az-01"]);
        assert_eq!(presenter.tree.held_shiny_runs().len(), 1);
        assert_eq!(presenter.tree.set_aside_runs().len(), 1);
        assert_eq!(presenter.stage.advancing_count(), 2);
        assert_eq!(presenter.stage.fell_out_count(), 4);
        assert!(presenter.stage.skipped_caption().is_some());

        // Pick your winner records player pick cleanly.
        assert_eq!(presenter.pick_winner(1), Some("Run 6 - Cedar"));

        // Open set-aside run works; opening a non-openable fell-out run fails.
        assert!(presenter.open_set_aside("az-07").is_ok());
        assert!(presenter.open_set_aside("az-04").is_err());

        // Reject cycles and missing parents.
        let bad = vec![BranchSummary {
            id: "a".into(),
            name: "A".into(),
            parent_id: Some("missing".into()),
            outcome: RunOutcome::InProgress,
            rank: None,
            tries_in_group: 1,
            score_line: String::new(),
            one_line_reason: String::new(),
            frames_played: 0,
            skipped_frames: 0,
            kept_slots: Vec::new(),
        }];
        assert!(FamilyTree::new(bad).is_err());

        let rgba = render_fanout_board(
            &presenter,
            1_800,
            1280,
            720,
            &ShowPalette::for_theme(ThemeKind::Night),
        );
        assert_eq!(rgba.len(), 1280 * 720 * 4);
    }

    #[test]
    #[ignore = "Writes a synthetic preview PPM to POKEBRUTE_FANOUT_PREVIEW"]
    fn render_fanout_preview_offscreen() {
        let out = std::env::var("POKEBRUTE_FANOUT_PREVIEW")
            .unwrap_or_else(|_| "fanout-view-preview.ppm".into());
        let mut presenter = FanoutPresenter::demo_presenter();
        presenter.pick_winner(0);
        // 1,800 ms is >= 1,400 ms after both recorded demo effects so they appear.
        let rgba = render_fanout_board(
            &presenter,
            1_800,
            1280,
            720,
            &ShowPalette::for_theme(ThemeKind::Night),
        );
        let mut ppm = "P6\n1280 720\n255\n".to_string().into_bytes();
        ppm.reserve(1280 * 720 * 3);
        for px in rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(out, ppm).unwrap();
    }

    #[test]
    #[ignore = "Writes a synthetic live LayerPlan preview PPM to POKEBRUTE_FANOUT_LIVE_PREVIEW"]
    fn render_fanout_live_plan_offscreen() {
        use pokebrute::fanout::{
            CandidateStatus, LayerPlan, RunCandidate, SafeFact, build_layer_plan,
        };
        let out = std::env::var("POKEBRUTE_FANOUT_LIVE_PREVIEW")
            .unwrap_or_else(|_| "wave6-fanout-live-plan.ppm".into());
        let fact = SafeFact::Badge {
            count: 2,
            name: "Hive Badge".into(),
        };
        let candidates: Vec<RunCandidate> = (0..8)
            .map(|i| RunCandidate {
                id: format!("ep1-r{:02}", i + 1),
                origin_run_id: format!("seed-{}", i % 3),
                parent_id: (i > 0).then(|| "ep1-r01".to_owned()),
                checkpoint_id: format!("ckpt-{:02}", i + 1),
                layer: 2,
                fact: fact.clone(),
                healed: true,
                standing_still: true,
                passed: i != 6,
                losses: u32::from(i == 5 || i == 6),
                rare_finds: u32::from(i == 7),
                player_marked: false,
                stat_score: 120 - (i as i64) * 6,
                next_gym_score: 90 + (i as i64) * 2,
                frames: 2_100 + (i as u64) * 140,
                held_shiny_ids: if i == 7 {
                    vec!["shiny-metapod".into()]
                } else {
                    Vec::new()
                },
                status: CandidateStatus::Active,
            })
            .collect();
        let plan: LayerPlan = build_layer_plan("ep1-live", 2, fact, 7, candidates, None).unwrap();
        let presenter =
            FanoutPresenter::from_layer_plan(&plan, "AT STAKE: Hive Badge (best of 8)".into())
                .unwrap();
        assert!(!presenter.is_demo);
        let rgba = render_fanout_board(
            &presenter,
            0,
            1280,
            720,
            &ShowPalette::for_theme(ThemeKind::Night),
        );
        let mut ppm = "P6\n1280 720\n255\n".to_string().into_bytes();
        ppm.reserve(1280 * 720 * 3);
        for px in rgba.as_chunks::<4>().0 {
            ppm.extend_from_slice(&px[..3]);
        }
        std::fs::write(out, ppm).unwrap();
    }
}
