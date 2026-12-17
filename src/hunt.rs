//! Shared decision for a played hunt.
//!
//! This does not walk the grass, flee, or save. A caller that has already
//! read one encounter asks whether that reading is a keep, a flee, or an
//! unreadable failure. Each worker keeps its own log. Nothing here multiplies
//! one worker's odds by the number of workers.

use std::collections::BTreeSet;

use crate::game::{Dvs, Game, gen2_shiny};

/// A hunt method the platform can name. Only Crystal wild grass is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Wild grass on one named map of English Crystal 1.1.
    WildGrass { map: &'static str },
}

/// What this hunt is willing to keep. The choices are separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Shiny,
    Species(u8),
    HeldItem(u8),
    /// 15 Attack, Defense, Speed, and Special. This is not the shiny rule.
    PerfectDvs,
}

/// One encounter, with missing fields left empty. An empty field is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reading {
    pub species_index: Option<u8>,
    pub dvs: Option<Dvs>,
    pub held_item: Option<u8>,
}

/// What the player should do with a reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The target matched and the four DVs were read, so a proof can be sealed.
    Keep,
    /// The target did not match. This is a completed trial, not a failure.
    Flee,
    /// A field the decision needs was missing. Never count this as not shiny.
    Unreadable,
}

/// One worker's trials. Repeats are the same DV spread seen again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLog {
    readable: u32,
    failures: u32,
    repeats: u32,
    spreads: BTreeSet<Dvs>,
}

/// A kept encounter. The two revision numbers are the SRAM published before
/// the encounter and the SRAM published after the in-game save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub before_revision: u64,
    pub after_revision: u64,
    pub species_index: u8,
    pub dvs: Dvs,
    pub held_item: Option<u8>,
    pub method: Method,
    pub target: Target,
}

/// Crystal 1.1 may run wild grass on a named map. Yellow has no such hunt.
pub fn admit(game: Game, method: Method) -> crate::Result<()> {
    match (game, method) {
        (Game::Crystal, Method::WildGrass { map }) if !map.is_empty() => Ok(()),
        (Game::Crystal, Method::WildGrass { .. }) => {
            Err("a wild grass hunt needs the map name".into())
        }
        (Game::Yellow, Method::WildGrass { .. }) => {
            Err("Yellow has no native shiny hunt. Wild grass is English Crystal 1.1 only.".into())
        }
    }
}

/// The denominator for this method. Repel changes which species appear.
pub fn odds(method: Method, repel: bool) -> &'static str {
    match method {
        Method::WildGrass { .. } if repel => {
            "Repel limits which grass encounters appear. One in 8192 assumes every DV spread is equally likely."
        }
        Method::WildGrass { .. } => {
            "One in 8192 when every DV spread is equally likely. Defense, Speed, and Special are 10, and Attack is 2, 3, 6, 7, 10, 11, 14, or 15."
        }
    }
}

/// Decide one reading. A perfect spread is kept only when that is the target.
pub fn judge(target: Target, reading: Reading) -> Verdict {
    match target {
        Target::Shiny => match reading.dvs {
            Some(dvs) if gen2_shiny(&dvs) => Verdict::Keep,
            Some(_) => Verdict::Flee,
            None => Verdict::Unreadable,
        },
        Target::PerfectDvs => match reading.dvs {
            Some(dvs) if perfect(&dvs) => Verdict::Keep,
            Some(_) => Verdict::Flee,
            None => Verdict::Unreadable,
        },
        Target::Species(want) => match reading.species_index {
            Some(got) if got != want => Verdict::Flee,
            Some(_) if reading.dvs.is_some() => Verdict::Keep,
            _ => Verdict::Unreadable,
        },
        Target::HeldItem(want) => match reading.held_item {
            Some(got) if got != want => Verdict::Flee,
            Some(_) if reading.dvs.is_some() => Verdict::Keep,
            _ => Verdict::Unreadable,
        },
    }
}

impl WorkerLog {
    pub fn new() -> Self {
        Self {
            readable: 0,
            failures: 0,
            repeats: 0,
            spreads: BTreeSet::new(),
        }
    }

    /// Record one verdict. An unreadable reading increments failures only.
    pub fn record(&mut self, verdict: Verdict, dvs: Option<Dvs>) {
        match verdict {
            Verdict::Unreadable => self.failures += 1,
            Verdict::Keep | Verdict::Flee => {
                self.readable += 1;
                if let Some(dvs) = dvs
                    && !self.spreads.insert(dvs)
                {
                    self.repeats += 1;
                }
            }
        }
    }

    pub fn readable(&self) -> u32 {
        self.readable
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    pub fn distinct_spreads(&self) -> u32 {
        u32::try_from(self.spreads.len()).unwrap_or(u32::MAX)
    }

    pub fn repeats(&self) -> u32 {
        self.repeats
    }
}

impl Default for WorkerLog {
    fn default() -> Self {
        Self::new()
    }
}

/// Seal a keep. The later revision must be a new published save, and the
/// reading has to be a keep with its DVs and species present.
pub fn seal(
    method: Method,
    target: Target,
    reading: Reading,
    before_revision: u64,
    after_revision: u64,
) -> crate::Result<Kept> {
    if judge(target, reading) != Verdict::Keep {
        return Err("only a keep with its DVs read can be sealed".into());
    }
    if after_revision <= before_revision {
        return Err("the in-game save did not publish a newer revision".into());
    }
    let (Some(dvs), Some(species_index)) = (reading.dvs, reading.species_index) else {
        return Err("a sealed keep needs the species and the four DVs".into());
    };
    Ok(Kept {
        before_revision,
        after_revision,
        species_index,
        dvs,
        held_item: reading.held_item,
        method,
        target,
    })
}

/// What a sealed keep is. It is the pair of revisions and the DVs, not a
/// claim that the Pokemon is legitimate or allowed in a tournament.
pub fn preservation_note() -> &'static str {
    "This record is what was preserved: the save revision before the encounter, the revision after the in-game save, and the four DVs."
}

fn perfect(dvs: &Dvs) -> bool {
    dvs.attack == 15 && dvs.defense == 15 && dvs.speed == 15 && dvs.special == 15
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dvs(attack: u8, defense: u8, speed: u8, special: u8) -> Dvs {
        Dvs::from_packed([(attack << 4) | defense, (speed << 4) | special])
    }

    fn reading(dvs: Option<Dvs>) -> Reading {
        Reading {
            species_index: Some(155),
            dvs,
            held_item: Some(0),
        }
    }

    #[test]
    fn shiny_and_perfect_are_different_stops() {
        let shiny = dvs(10, 10, 10, 10);
        let perfect = dvs(15, 15, 15, 15);
        assert!(gen2_shiny(&shiny));
        assert!(!gen2_shiny(&perfect));
        assert_eq!(judge(Target::Shiny, reading(Some(shiny))), Verdict::Keep);
        assert_eq!(judge(Target::Shiny, reading(Some(perfect))), Verdict::Flee);
        assert_eq!(
            judge(Target::PerfectDvs, reading(Some(perfect))),
            Verdict::Keep
        );
        assert_eq!(
            judge(Target::PerfectDvs, reading(Some(shiny))),
            Verdict::Flee
        );
        assert_eq!(
            judge(Target::Shiny, reading(Some(dvs(8, 10, 10, 10)))),
            Verdict::Flee
        );
        assert_eq!(
            judge(Target::Shiny, reading(Some(dvs(15, 10, 10, 10)))),
            Verdict::Keep
        );
    }

    #[test]
    fn a_missing_field_is_a_failure_and_not_a_spread() {
        let mut log = WorkerLog::new();
        let verdict = judge(Target::Shiny, reading(None));
        assert_eq!(verdict, Verdict::Unreadable);
        log.record(verdict, None);
        assert_eq!(log.failures(), 1);
        assert_eq!(log.readable(), 0);
        assert_eq!(log.distinct_spreads(), 0);

        let species_only = Reading {
            species_index: Some(16),
            dvs: None,
            held_item: None,
        };
        assert_eq!(judge(Target::Species(19), species_only), Verdict::Flee);
        assert_eq!(
            judge(Target::Species(16), species_only),
            Verdict::Unreadable
        );
        assert_eq!(
            judge(
                Target::HeldItem(1),
                Reading {
                    species_index: Some(16),
                    dvs: Some(dvs(1, 2, 3, 4)),
                    held_item: None,
                }
            ),
            Verdict::Unreadable
        );
    }

    #[test]
    fn a_repeat_spread_is_not_another_distinct_trial() {
        let spread = dvs(2, 10, 10, 10);
        let mut log = WorkerLog::new();
        log.record(Verdict::Flee, Some(spread));
        log.record(Verdict::Flee, Some(spread));
        log.record(Verdict::Keep, Some(dvs(3, 10, 10, 10)));
        assert_eq!(log.readable(), 3);
        assert_eq!(log.distinct_spreads(), 2);
        assert_eq!(log.repeats(), 1);
        assert_eq!(log.failures(), 0);
    }

    #[test]
    fn repel_changes_the_stated_odds_and_yellow_is_refused() {
        let method = Method::WildGrass { map: "ROUTE_29" };
        assert!(odds(method, false).contains("One in 8192"));
        assert!(odds(method, true).contains("Repel"));
        assert!(admit(Game::Crystal, method).is_ok());
        assert!(admit(Game::Yellow, method).is_err());
        assert!(admit(Game::Crystal, Method::WildGrass { map: "" }).is_err());
    }

    #[test]
    fn a_sealed_keep_names_two_revisions_and_does_not_claim_legitimacy() {
        let method = Method::WildGrass { map: "ROUTE_29" };
        let seen = reading(Some(dvs(10, 10, 10, 10)));
        let kept = seal(method, Target::Shiny, seen, 4, 5).unwrap();
        assert_eq!(kept.before_revision, 4);
        assert_eq!(kept.after_revision, 5);
        assert_eq!(kept.dvs, seen.dvs.unwrap());
        assert!(seal(method, Target::Shiny, seen, 5, 5).is_err());
        assert!(seal(method, Target::Shiny, reading(None), 4, 5).is_err());
        let note = preservation_note();
        let lower = note.to_ascii_lowercase();
        assert!(!lower.contains("legal"));
        assert!(!lower.contains("legitimate"));
        assert!(!lower.contains("tournament"));
    }
}
