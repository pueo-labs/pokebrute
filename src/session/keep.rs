//! The record of one kept encounter.
//!
//! A keep binds three things: the save revision published before the
//! encounter, the revision published after the in-game save, and the four
//! DVs. The record says what was preserved. It does not say the Pokemon is
//! legitimate, legal, or allowed in a tournament.

use crate::{
    Result,
    game::{Dvs, PartyMember, SaveSummary},
    observation::TimeOfDay,
};
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

pub const NOTE: &str = "This record is what was preserved: the save revision before the encounter, the revision after the in-game save, and the four DVs. It does not say the Pokemon is legitimate, legal, or allowed in a tournament.";

/// One save, by revision number and by its hash. Revision 0 is the save the
/// session started from; later numbers are published revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionRef {
    pub revision: u64,
    pub save_sha256: String,
}

/// What the hunt read and counted, as the caller hands it over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub method: String,
    pub target: String,
    pub map: Option<String>,
    pub x: Option<u8>,
    pub y: Option<u8>,
    pub time_of_day: Option<TimeOfDay>,
    pub repel_steps: Option<u8>,
    pub species_index: u8,
    pub dvs: Dvs,
    pub held_item: Option<u8>,
    pub before_revision: u64,
    /// This worker's own counts. They are not multiplied by a worker count.
    pub readable: u32,
    pub failures: u32,
    pub distinct_spreads: u32,
    pub repeats: u32,
    pub balls_thrown: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeepRecord {
    pub schema_version: u32,
    pub session_id: String,
    pub game_id: String,
    pub rom_sha256: String,
    pub method: String,
    pub target: String,
    pub map: Option<String>,
    pub x: Option<u8>,
    pub y: Option<u8>,
    pub time_of_day: Option<TimeOfDay>,
    pub repel_steps: Option<u8>,
    pub species_index: u8,
    /// The level stored in the later save.
    pub level: u8,
    pub dvs: Dvs,
    pub held_item: Option<u8>,
    /// The game's own rule applied to the DVs. Absent when the game has none.
    pub shiny: Option<bool>,
    pub before: RevisionRef,
    pub after: RevisionRef,
    pub readable: u32,
    pub failures: u32,
    pub distinct_spreads: u32,
    pub repeats: u32,
    pub balls_thrown: u8,
    pub note: String,
}

fn matching<'a>(summary: &'a SaveSummary, claim: &Claim) -> Vec<&'a PartyMember> {
    summary
        .party
        .iter()
        .filter(|member| member.species_index == claim.species_index && member.dvs == claim.dvs)
        .collect()
}

/// Check the claim against both saves and return the level in the later one.
///
/// The later revision must be newer. Its party must hold one more Pokemon of
/// the claimed species and DVs than the earlier party did. A Pokemon that was
/// already there before the encounter is not a keep.
pub(super) fn verify(
    claim: &Claim,
    before: &SaveSummary,
    after_revision: u64,
    after: &SaveSummary,
) -> Result<u8> {
    if after_revision <= claim.before_revision {
        return Err("the in-game save did not publish a newer revision".into());
    }
    let (earlier, later) = (matching(before, claim), matching(after, claim));
    if later.len() <= earlier.len() {
        return Err(
            "the later save does not hold a new Pokemon with the kept species and DVs".into(),
        );
    }
    Ok(later.last().map_or(0, |member| member.level))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dvs(attack: u8) -> Dvs {
        Dvs {
            attack,
            defense: 7,
            speed: 10,
            special: 7,
            hp: 13,
        }
    }

    fn summary(members: &[(u8, Dvs)]) -> SaveSummary {
        SaveSummary {
            sha256: "0".repeat(64),
            party: members
                .iter()
                .map(|&(species_index, dvs)| PartyMember {
                    species_index,
                    level: 3,
                    hp: 10,
                    max_hp: 12,
                    dvs,
                    shiny: Some(false),
                    egg: false,
                })
                .collect(),
            gen3_party: None,
            validation_scope: "test".into(),
        }
    }

    fn claim() -> Claim {
        Claim {
            method: "wild_grass".into(),
            target: "species:161".into(),
            map: Some("ROUTE_29".into()),
            x: Some(53),
            y: Some(13),
            time_of_day: Some(TimeOfDay::Morning),
            repel_steps: Some(0),
            species_index: 161,
            dvs: dvs(15),
            held_item: Some(0),
            before_revision: 1,
            readable: 1,
            failures: 0,
            distinct_spreads: 1,
            repeats: 0,
            balls_thrown: 2,
        }
    }

    #[test]
    fn a_keep_needs_a_newer_save_that_holds_the_new_pokemon() {
        let starter = (155, dvs(9));
        let before = summary(&[starter]);
        let after = summary(&[starter, (161, dvs(15))]);
        assert_eq!(verify(&claim(), &before, 2, &after).unwrap(), 3);
        // The same revision number is not a newer save.
        assert!(verify(&claim(), &before, 1, &after).is_err());
        // The later party lacks the Pokemon.
        assert!(verify(&claim(), &before, 2, &before).is_err());
        // The species is there with other DVs.
        let other = summary(&[starter, (161, dvs(14))]);
        assert!(verify(&claim(), &before, 2, &other).is_err());
    }

    #[test]
    fn a_pokemon_already_in_the_earlier_save_is_not_a_keep() {
        let both = summary(&[(155, dvs(9)), (161, dvs(15))]);
        assert!(verify(&claim(), &both, 2, &both).is_err());
    }
}
