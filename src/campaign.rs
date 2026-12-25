//! Game-neutral campaign and milestone graph (#166, #167).
//!
//! Connects `story::StoryFacts`, `care::GymRequirement`, `prompt` milestones,
//! and `world` map names into a validated DAG of milestones grouped into
//! watchable episodes. Unread proof inputs always evaluate to
//! `MilestoneStatus::Unknown`, never `Pending` or `Done`.

use crate::{
    Result,
    care::{GymRequirement, ReadinessReport, check_gym_readiness},
    observation::{ItemCount, Observation},
    story::StoryFacts,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Campaign arc separating main story from post-game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneArc {
    Johto,
    PostGame,
}

/// Skill letters from `docs/roads.md` needed by a milestone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillTag {
    World,
    Facts,
    Battle,
    Prompt,
    Surf,
    Encounter,
    Cut,
    Strength,
    PartyCare,
    Ice,
    Items,
    Radio,
}

/// Memory proof condition establishing a milestone's completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofPredicate {
    /// Named event flag from `StoryFacts::flags`.
    EventFlag(&'static str),
    /// Any bitmask in `StoryFacts::johto_badges`.
    JohtoBadge(u8),
    /// Any bitmask in `StoryFacts::kanto_badges`.
    KantoBadge(u8),
    /// Any bitmask in `StoryFacts::pokegear_flags`.
    PokegearFlag(u8),
    /// `StoryFacts::indigo_fly_unlocked`.
    IndigoFlyUnlocked,
    /// Every child predicate must be satisfied.
    All(&'static [ProofPredicate]),
    /// At least one child predicate must be satisfied.
    Any(&'static [ProofPredicate]),
}

/// Completion state for one milestone proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MilestoneStatus {
    Done,
    Pending,
    Unknown,
}

/// Evaluate `proof` against two-sample-verified `facts`.
///
/// Any unread field returns `MilestoneStatus::Unknown`. Inside `All`, a known
/// `Pending` child yields `Pending`, while any `Unknown` child without a known
/// `Pending` child yields `Unknown`. Inside `Any`, a known `Done` child yields
/// `Done`, while any `Unknown` child without a known `Done` child yields
/// `Unknown`.
pub fn evaluate_proof(proof: &ProofPredicate, facts: &StoryFacts) -> MilestoneStatus {
    match *proof {
        ProofPredicate::EventFlag(name) => match facts.flags.get(name).copied() {
            Some(true) => MilestoneStatus::Done,
            Some(false) => MilestoneStatus::Pending,
            None => MilestoneStatus::Unknown,
        },
        ProofPredicate::JohtoBadge(mask) => match facts.johto_badges {
            Some(bits) if bits & mask == mask => MilestoneStatus::Done,
            Some(_) => MilestoneStatus::Pending,
            None => MilestoneStatus::Unknown,
        },
        ProofPredicate::KantoBadge(mask) => match facts.kanto_badges {
            Some(bits) if bits & mask == mask => MilestoneStatus::Done,
            Some(_) => MilestoneStatus::Pending,
            None => MilestoneStatus::Unknown,
        },
        ProofPredicate::PokegearFlag(mask) => match facts.pokegear_flags {
            Some(bits) if bits & mask == mask => MilestoneStatus::Done,
            Some(_) => MilestoneStatus::Pending,
            None => MilestoneStatus::Unknown,
        },
        ProofPredicate::IndigoFlyUnlocked => match facts.indigo_fly_unlocked {
            Some(true) => MilestoneStatus::Done,
            Some(false) => MilestoneStatus::Pending,
            None => MilestoneStatus::Unknown,
        },
        ProofPredicate::All(children) => {
            let mut saw_unknown = false;
            for child in children {
                match evaluate_proof(child, facts) {
                    MilestoneStatus::Done => {}
                    MilestoneStatus::Pending => return MilestoneStatus::Pending,
                    MilestoneStatus::Unknown => saw_unknown = true,
                }
            }
            if saw_unknown {
                MilestoneStatus::Unknown
            } else {
                MilestoneStatus::Done
            }
        }
        ProofPredicate::Any(children) => {
            let mut saw_unknown = false;
            for child in children {
                match evaluate_proof(child, facts) {
                    MilestoneStatus::Done => return MilestoneStatus::Done,
                    MilestoneStatus::Pending => {}
                    MilestoneStatus::Unknown => saw_unknown = true,
                }
            }
            if saw_unknown {
                MilestoneStatus::Unknown
            } else {
                MilestoneStatus::Pending
            }
        }
    }
}

/// One milestone in a campaign DAG.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MilestoneSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub arc: MilestoneArc,
    /// Episode grouping so milestones can be watched and forked on their own.
    pub episode: u8,
    pub proof: ProofPredicate,
    /// Strict prerequisite milestone IDs that must already be `Done`.
    pub requires: &'static [&'static str],
    /// Optional total badge count gate (for order-flexible events such as
    /// Radio Tower at 7 badges, Victory Road gate at 8, Mt. Silver at 16).
    pub min_badges: Option<u8>,
    /// Target lead level estimate from `docs/roads.md` (not a hard measurement).
    pub target_level: Option<u8>,
    /// Key maps visited (validated against the game's map table).
    pub key_maps: &'static [&'static str],
    pub skills: &'static [SkillTag],
    /// Matching milestone label inside the game's prompt rule table, if any.
    pub prompt_milestone: Option<&'static str>,
    /// True for helpful milestones that are not required to reach the credits.
    pub optional: bool,
    /// Optional checkpoint fan-out count (e.g. 100 copies at Indigo Plateau).
    pub fanout_copies: Option<u32>,
}

/// Evaluated campaign snapshot across a milestone table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CampaignEvaluation {
    pub statuses: BTreeMap<String, MilestoneStatus>,
    pub done_count: usize,
    pub pending_count: usize,
    pub unknown_count: usize,
    pub total_badges: Option<u8>,
    /// Pending milestones whose prerequisites and badge gate are currently met.
    pub unlocked_next: Vec<String>,
    /// Milestones that cannot be proven yet because required facts are unread.
    pub blocked_by_unknown: Vec<String>,
}

/// Evaluate every milestone in `table` against `facts`.
pub fn evaluate_campaign(table: &[MilestoneSpec], facts: &StoryFacts) -> CampaignEvaluation {
    let mut statuses = BTreeMap::new();
    let mut done_count = 0usize;
    let mut pending_count = 0usize;
    let mut unknown_count = 0usize;
    let mut blocked_by_unknown = Vec::new();
    let total_badges = facts.total_badges().map(|count| count as u8);

    for spec in table {
        let status = evaluate_proof(&spec.proof, facts);
        match status {
            MilestoneStatus::Done => done_count += 1,
            MilestoneStatus::Pending => pending_count += 1,
            MilestoneStatus::Unknown => {
                unknown_count += 1;
                blocked_by_unknown.push(spec.id.to_owned());
            }
        }
        statuses.insert(spec.id.to_owned(), status);
    }

    let mut unlocked_next = Vec::new();
    for spec in table {
        if statuses.get(spec.id) != Some(&MilestoneStatus::Pending) {
            continue;
        }
        let prereqs_done = spec
            .requires
            .iter()
            .all(|req| statuses.get(*req) == Some(&MilestoneStatus::Done));
        let badges_ok = spec
            .min_badges
            .is_none_or(|want| total_badges.is_some_and(|have| have >= want));
        if prereqs_done && badges_ok {
            unlocked_next.push(spec.id.to_owned());
        }
    }

    CampaignEvaluation {
        statuses,
        done_count,
        pending_count,
        unknown_count,
        total_badges,
        unlocked_next,
        blocked_by_unknown,
    }
}

/// Return milestones assigned to `episode` in table order.
pub fn episode_milestones(table: &[MilestoneSpec], episode: u8) -> Vec<&MilestoneSpec> {
    table
        .iter()
        .filter(|spec| spec.episode == episode)
        .collect()
}

/// Return missing (non-`Done`) prerequisite IDs for `milestone_id`.
pub fn missing_prerequisites(
    table: &[MilestoneSpec],
    milestone_id: &str,
    evaluation: &CampaignEvaluation,
) -> Option<Vec<&'static str>> {
    let spec = table.iter().find(|spec| spec.id == milestone_id)?;
    Some(
        spec.requires
            .iter()
            .copied()
            .filter(|req| evaluation.statuses.get(*req) != Some(&MilestoneStatus::Done))
            .collect(),
    )
}

/// Evaluate `care::check_gym_readiness` for a milestone using `requirement`.
pub fn check_milestone_readiness(
    observation: &Observation,
    current_items: Option<&[ItemCount]>,
    requirement: &GymRequirement,
) -> ReadinessReport {
    check_gym_readiness(observation, current_items, requirement)
}

/// Validate that `table` has unique IDs, every prerequisite exists, and no
/// dependency cycles exist.
pub fn validate_campaign(table: &[MilestoneSpec]) -> Result<()> {
    let mut by_id = BTreeMap::new();
    for spec in table {
        if spec.id.is_empty() {
            return Err("Campaign milestone ID must not be empty".into());
        }
        if by_id.insert(spec.id, spec).is_some() {
            return Err(format!("Duplicate campaign milestone ID: {}", spec.id).into());
        }
    }
    for spec in table {
        for &req in spec.requires {
            if !by_id.contains_key(req) {
                return Err(format!(
                    "Milestone {} references missing prerequisite {req}",
                    spec.id
                )
                .into());
            }
        }
    }
    // Check acyclicity with DFS coloring (0 = unvisited, 1 = visiting, 2 = done).
    let mut state: BTreeMap<&'static str, u8> = BTreeMap::new();
    for spec in table {
        visit_dag(spec.id, &by_id, &mut state)?;
    }
    Ok(())
}

fn visit_dag(
    id: &'static str,
    by_id: &BTreeMap<&'static str, &MilestoneSpec>,
    state: &mut BTreeMap<&'static str, u8>,
) -> Result<()> {
    match state.get(id).copied().unwrap_or(0) {
        2 => return Ok(()),
        1 => return Err(format!("Cycle detected involving milestone {id}").into()),
        _ => {}
    }
    state.insert(id, 1);
    for &req in by_id[id].requires {
        visit_dag(req, by_id, state)?;
    }
    state.insert(id, 2);
    Ok(())
}

/// Collect all event flag names referenced by `proof`.
pub fn referenced_flags(proof: &ProofPredicate, out: &mut BTreeSet<&'static str>) {
    match *proof {
        ProofPredicate::EventFlag(name) => {
            out.insert(name);
        }
        ProofPredicate::All(children) | ProofPredicate::Any(children) => {
            for child in children {
                referenced_flags(child, out);
            }
        }
        ProofPredicate::JohtoBadge(_)
        | ProofPredicate::KantoBadge(_)
        | ProofPredicate::PokegearFlag(_)
        | ProofPredicate::IndigoFlyUnlocked => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::story::Weekday;

    const SAMPLE_ALL: &[ProofPredicate] = &[
        ProofPredicate::EventFlag("flag_a"),
        ProofPredicate::JohtoBadge(1 << 2),
    ];
    const SAMPLE: &[MilestoneSpec] = &[
        MilestoneSpec {
            id: "M1",
            name: "First",
            arc: MilestoneArc::Johto,
            episode: 2,
            proof: ProofPredicate::JohtoBadge(1 << 2),
            requires: &[],
            min_badges: None,
            target_level: Some(26),
            key_maps: &[],
            skills: &[SkillTag::Battle],
            prompt_milestone: None,
            optional: false,
            fanout_copies: None,
        },
        MilestoneSpec {
            id: "M2",
            name: "Second",
            arc: MilestoneArc::Johto,
            episode: 2,
            proof: ProofPredicate::All(SAMPLE_ALL),
            requires: &["M1"],
            min_badges: None,
            target_level: Some(30),
            key_maps: &[],
            skills: &[SkillTag::World, SkillTag::Facts],
            prompt_milestone: None,
            optional: false,
            fanout_copies: None,
        },
        MilestoneSpec {
            id: "M3",
            name: "Gate",
            arc: MilestoneArc::PostGame,
            episode: 8,
            proof: ProofPredicate::EventFlag("flag_b"),
            requires: &["M2"],
            min_badges: Some(2),
            target_level: Some(50),
            key_maps: &[],
            skills: &[SkillTag::Items],
            prompt_milestone: None,
            optional: false,
            fanout_copies: Some(100),
        },
    ];

    fn empty_facts() -> StoryFacts {
        StoryFacts {
            flags: BTreeMap::new(),
            johto_badges: None,
            kanto_badges: None,
            pokegear_flags: None,
            indigo_fly_unlocked: None,
            weekday: Some(Weekday::Tuesday),
        }
    }

    #[test]
    fn unread_facts_stay_unknown_and_never_unlock() {
        validate_campaign(SAMPLE).unwrap();
        let eval = evaluate_campaign(SAMPLE, &empty_facts());
        assert_eq!(eval.done_count, 0);
        assert_eq!(eval.unknown_count, 3);
        assert!(eval.unlocked_next.is_empty());

        let mut facts = empty_facts();
        facts.johto_badges = Some(1 << 2);
        facts.kanto_badges = Some(0);
        facts.flags.insert("flag_a".into(), false);
        facts.flags.insert("flag_b".into(), false);
        let eval2 = evaluate_campaign(SAMPLE, &facts);
        assert_eq!(eval2.statuses["M1"], MilestoneStatus::Done);
        assert_eq!(eval2.statuses["M2"], MilestoneStatus::Pending);
        assert_eq!(eval2.unlocked_next, vec!["M2"]);
        assert_eq!(
            missing_prerequisites(SAMPLE, "M3", &eval2),
            Some(vec!["M2"])
        );

        facts.flags.insert("flag_a".into(), true);
        let eval3 = evaluate_campaign(SAMPLE, &facts);
        assert_eq!(eval3.statuses["M2"], MilestoneStatus::Done);
        // M3 requires 2 badges; player only has 1.
        assert!(eval3.unlocked_next.is_empty());

        facts.johto_badges = Some((1 << 2) | (1 << 3));
        let eval4 = evaluate_campaign(SAMPLE, &facts);
        assert_eq!(eval4.unlocked_next, vec!["M3"]);
        assert_eq!(episode_milestones(SAMPLE, 2).len(), 2);

        const ANY_PROOF: &[ProofPredicate] = &[
            ProofPredicate::EventFlag("left"),
            ProofPredicate::EventFlag("right"),
        ];
        let any = ProofPredicate::Any(ANY_PROOF);
        let mut f = empty_facts();
        assert_eq!(evaluate_proof(&any, &f), MilestoneStatus::Unknown);
        f.flags.insert("left".into(), false);
        assert_eq!(evaluate_proof(&any, &f), MilestoneStatus::Unknown);
        f.flags.insert("right".into(), false);
        assert_eq!(evaluate_proof(&any, &f), MilestoneStatus::Pending);
        f.flags.insert("left".into(), true);
        assert_eq!(evaluate_proof(&any, &f), MilestoneStatus::Done);
        f.flags.remove("right");
        assert_eq!(evaluate_proof(&any, &f), MilestoneStatus::Done);
    }

    #[test]
    fn validate_campaign_rejects_cycles_and_missing_prerequisites() {
        const BAD_REF: &[MilestoneSpec] = &[MilestoneSpec {
            id: "A",
            name: "A",
            arc: MilestoneArc::Johto,
            episode: 1,
            proof: ProofPredicate::IndigoFlyUnlocked,
            requires: &["MISSING"],
            min_badges: None,
            target_level: None,
            key_maps: &[],
            skills: &[],
            prompt_milestone: None,
            optional: false,
            fanout_copies: None,
        }];
        assert!(validate_campaign(BAD_REF).is_err());

        const CYCLE: &[MilestoneSpec] = &[
            MilestoneSpec {
                id: "A",
                name: "A",
                arc: MilestoneArc::Johto,
                episode: 1,
                proof: ProofPredicate::IndigoFlyUnlocked,
                requires: &["B"],
                min_badges: None,
                target_level: None,
                key_maps: &[],
                skills: &[],
                prompt_milestone: None,
                optional: false,
                fanout_copies: None,
            },
            MilestoneSpec {
                id: "B",
                name: "B",
                arc: MilestoneArc::Johto,
                episode: 1,
                proof: ProofPredicate::IndigoFlyUnlocked,
                requires: &["A"],
                min_badges: None,
                target_level: None,
                key_maps: &[],
                skills: &[],
                prompt_milestone: None,
                optional: false,
                fanout_copies: None,
            },
        ];
        assert!(validate_campaign(CYCLE).is_err());
    }
}
