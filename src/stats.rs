//! Statistics over a starter-search report: speed, luck, and whether the
//! DVs the game rolled look like fair dice.
//!
//! Everything here is computed from the report alone, so any saved report,
//! old or new, can be analyzed again later.

use serde::Serialize;

use crate::game::{Dvs, gen2_shiny};
use crate::search::Report;

/// Frames per second of the Game Boy's display.
pub const FRAMES_PER_SECOND: f64 = 4_194_304.0 / 70_224.0;
/// Gen 2 shiny odds: 1 in 8,192 DV combinations. Crystal's dice are not quite
/// even and give about 1 in 7,530 (see docs/mathematics.md); this is the usual
/// figure, for even dice.
pub const SHINY_ODDS: f64 = 1.0 / 8192.0;
/// Odds of the strongest shiny, Attack 15: 1 in 65,536.
pub const STRONGEST_SHINY_ODDS: f64 = 1.0 / 65_536.0;
/// Distinct four-DV combinations.
const COMBINATIONS: f64 = 65_536.0;
/// Chi-square critical values for 15 degrees of freedom (16 DV values).
const CHI_SQUARE_5_PERCENT: f64 = 24.996;
const CHI_SQUARE_1_PERCENT: f64 = 30.578;

#[derive(Debug, Clone, Serialize)]
pub struct Stats {
    pub game_id: String,
    pub workers: u32,
    pub attempts: usize,
    pub completed: usize,
    pub failed: usize,
    pub elapsed_seconds: f64,
    pub attempts_per_second: f64,
    /// Engine frames per attempt. Workers resume from their previous delay,
    /// so this is below what one console would play for the same attempt.
    pub frames_per_attempt: f64,
    pub shinies: Vec<Found>,
    pub luck: Luck,
    pub fairness: Fairness,
}

#[derive(Debug, Clone, Serialize)]
pub struct Found {
    /// Which attempt it was, counting from 1.
    pub attempt: u32,
    /// The frames it waited, counting from 0.
    pub delay: u32,
    pub dvs: Dvs,
}

#[derive(Debug, Clone, Serialize)]
pub struct Luck {
    /// Attempts with DVs these numbers are over: every distinct one from the
    /// same start, earlier runs included, when the report names its ledger.
    pub distinct_attempts: usize,
    /// Attempts a shiny takes on average.
    pub expected_attempts_per_shiny: f64,
    /// Attempt at which the first shiny appeared, if any, counting from 1 as
    /// the hunt's ledger does.
    pub first_shiny_attempt: Option<u32>,
    /// Chance that a fair game shows a shiny by that attempt: 0.5 is an
    /// average hunt, low is lucky, high is unlucky.
    pub chance_by_then: Option<f64>,
    pub expected_shinies: f64,
    pub strongest_shinies: usize,
    pub expected_strongest_shinies: f64,
    /// The same chance for the first strongest shiny (Attack 15).
    pub first_strongest_attempt: Option<u32>,
    pub strongest_chance_by_then: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Fairness {
    /// Chi-square of each DV's sixteen values against an even spread, with
    /// 15 degrees of freedom: below 25.0 passes at 5 percent.
    pub chi_square: DvChiSquare,
    pub chi_square_5_percent: f64,
    pub chi_square_1_percent: f64,
    pub distinct_outcomes: usize,
    pub duplicate_outcomes: usize,
    /// Duplicates fair dice would give for this many attempts, and how far
    /// the observed count is from that in standard deviations.
    pub expected_duplicates: f64,
    /// That takes the attempts as independent. Waits of one start are not, so
    /// a large value shows repeated moments and not favored combinations.
    pub duplicate_z: f64,
    /// Neighboring delays (n and n + 1) that rolled the same DVs. Fair dice
    /// give about one in 65,536 neighbors.
    pub neighbor_repeats: usize,
    /// Pairs of attempts with the same DVs at 1 to 64 delays apart, where
    /// another button rhythm can meet the same moment again.
    pub near_repeats: Pairs,
    /// The same at 4,096 delays apart and its multiples, where the hardware
    /// clock is back at the same point of a frame.
    pub clock_repeats: Pairs,
}

/// Pairs with equal DVs, and how many fair dice give.
#[derive(Debug, Clone, Serialize)]
pub struct Pairs {
    pub seen: usize,
    pub expected: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DvChiSquare {
    pub attack: f64,
    pub defense: f64,
    pub speed: f64,
    pub special: f64,
}

pub fn analyze(report: &Report) -> Stats {
    let rolled: Vec<(u32, u32, Dvs)> = report
        .attempts
        .iter()
        .filter_map(|attempt| {
            // A report numbers its attempts from 0.
            let nth = attempt.index.saturating_add(1);
            attempt.dvs.map(|dvs| (nth, attempt.delay, dvs))
        })
        .collect();
    let completed = rolled.len();
    let elapsed_seconds = report.elapsed_ms as f64 / 1000.0;
    let shinies: Vec<Found> = rolled
        .iter()
        .filter(|(_, _, dvs)| gen2_shiny(dvs))
        .map(|&(attempt, delay, dvs)| Found {
            attempt,
            delay,
            dvs,
        })
        .collect();
    let first = shinies.iter().map(|found| found.attempt).min();
    let first_strongest = shinies
        .iter()
        .filter(|found| found.dvs.attack == 15)
        .map(|found| found.attempt)
        .min();
    let chance = |odds: f64, attempt: u32| 1.0 - (1.0 - odds).powf(f64::from(attempt));
    let n = completed as f64;
    // A resumed run is part of one longer hunt, and a replay is not a second
    // chance: luck counts every distinct attempt from the same start once.
    let (lucky, strongest, first, first_strongest) = match &report.ledger {
        Some(ledger) => {
            let total = &ledger.cumulative;
            (
                f64::from(total.completed),
                total.strongest_shinies as usize,
                total.first_shiny,
                total.first_strongest,
            )
        }
        None => {
            let strongest = shinies.iter().filter(|found| found.dvs.attack == 15);
            (n, strongest.count(), first, first_strongest)
        }
    };
    let luck = Luck {
        distinct_attempts: lucky as usize,
        expected_attempts_per_shiny: 1.0 / SHINY_ODDS,
        first_shiny_attempt: first,
        chance_by_then: first.map(|attempt| chance(SHINY_ODDS, attempt)),
        expected_shinies: lucky * SHINY_ODDS,
        strongest_shinies: strongest,
        expected_strongest_shinies: lucky * STRONGEST_SHINY_ODDS,
        first_strongest_attempt: first_strongest,
        strongest_chance_by_then: first_strongest
            .map(|attempt| chance(STRONGEST_SHINY_ODDS, attempt)),
    };
    Stats {
        game_id: report.game_id.clone(),
        workers: report.workers,
        attempts: report.attempts.len(),
        completed,
        failed: report.attempts.len() - completed,
        elapsed_seconds,
        attempts_per_second: if elapsed_seconds > 0.0 {
            n / elapsed_seconds
        } else {
            0.0
        },
        frames_per_attempt: if completed > 0 {
            report.frames as f64 / n
        } else {
            0.0
        },
        shinies,
        luck,
        fairness: fairness(&rolled),
    }
}

fn fairness(rolled: &[(u32, u32, Dvs)]) -> Fairness {
    let n = rolled.len() as f64;
    let chi = |value: fn(&Dvs) -> u8| {
        let mut counts = [0f64; 16];
        for (_, _, dvs) in rolled {
            counts[usize::from(value(dvs) & 15)] += 1.0;
        }
        let expected = n / 16.0;
        if expected == 0.0 {
            return 0.0;
        }
        counts
            .iter()
            .map(|count| (count - expected).powi(2) / expected)
            .sum()
    };
    let key = |dvs: &Dvs| {
        (u32::from(dvs.attack) << 12)
            | (u32::from(dvs.defense) << 8)
            | (u32::from(dvs.speed) << 4)
            | u32::from(dvs.special)
    };
    let distinct = rolled
        .iter()
        .map(|(_, _, dvs)| key(dvs))
        .collect::<std::collections::HashSet<_>>()
        .len();
    // Occupancy: expected distinct values and their variance for n draws
    // from K equally likely combinations.
    let k = COMBINATIONS;
    let miss = (1.0 - 1.0 / k).powf(n);
    let expected_distinct = k * (1.0 - miss);
    let variance = k * (k - 1.0) * (1.0 - 2.0 / k).powf(n) + k * miss - k * k * miss * miss;
    let expected_duplicates = n - expected_distinct;
    let duplicates = rolled.len() - distinct;
    let mut by_delay: Vec<(u32, u32)> = rolled
        .iter()
        .map(|(_, delay, dvs)| (*delay, key(dvs)))
        .collect();
    by_delay.sort_unstable();
    let last = by_delay.last().map_or(0, |(delay, _)| *delay)
        - by_delay.first().map_or(0, |(delay, _)| *delay);
    let neighbor_repeats = by_delay
        .windows(2)
        .filter(|pair| pair[1].0 == pair[0].0 + 1 && pair[1].1 == pair[0].1)
        .count();
    Fairness {
        chi_square: DvChiSquare {
            attack: chi(|dvs| dvs.attack),
            defense: chi(|dvs| dvs.defense),
            speed: chi(|dvs| dvs.speed),
            special: chi(|dvs| dvs.special),
        },
        chi_square_5_percent: CHI_SQUARE_5_PERCENT,
        chi_square_1_percent: CHI_SQUARE_1_PERCENT,
        distinct_outcomes: distinct,
        duplicate_outcomes: duplicates,
        expected_duplicates,
        duplicate_z: if variance > 0.0 {
            (duplicates as f64 - expected_duplicates) / variance.sqrt()
        } else {
            0.0
        },
        neighbor_repeats,
        near_repeats: equal_pairs(&by_delay, 1..=64),
        clock_repeats: equal_pairs(
            &by_delay,
            (1..=last / CLOCK_FRAMES).map(|n| n * CLOCK_FRAMES),
        ),
    }
}

/// Frames until the divider, a 16-bit counter of clock cycles, is at the same
/// point of a frame again: a frame is 70,224 cycles, and gcd(70224, 65536) is
/// 16, so 65,536 / 16.
const CLOCK_FRAMES: u32 = 4096;

/// Pairs of attempts whose delays differ by one of `lags`.
fn equal_pairs(by_delay: &[(u32, u32)], lags: impl Iterator<Item = u32>) -> Pairs {
    let at: std::collections::HashMap<u32, u32> = by_delay.iter().copied().collect();
    let (mut seen, mut pairs) = (0, 0usize);
    for lag in lags {
        for (delay, dvs) in &at {
            if let Some(later) = delay.checked_add(lag).and_then(|later| at.get(&later)) {
                pairs += 1;
                seen += usize::from(later == dvs);
            }
        }
    }
    Pairs {
        seen,
        expected: pairs as f64 / COMBINATIONS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::Attempt;

    fn report(dvs: Vec<Dvs>) -> Report {
        Report {
            schema_version: 2,
            game_id: "crystal-en-1.1".into(),
            policy: "test".into(),
            base_checkpoint: "base".into(),
            target: None,
            target_met: false,
            stop_reason: "budget".into(),
            workers: 1,
            attempts: dvs
                .into_iter()
                .enumerate()
                .map(|(index, dvs)| Attempt {
                    index: index as u32,
                    delay: index as u32,
                    dvs: Some(dvs),
                    failure: None,
                })
                .collect(),
            completed: 0,
            distinct_outcomes: 0,
            duplicate_outcomes: 0,
            best: None,
            frames: 1000,
            elapsed_ms: 2000,
            worker_failures: vec![],
            admission: None,
            ledger: None,
        }
    }

    fn dvs(attack: u8, defense: u8, speed: u8, special: u8) -> Dvs {
        Dvs {
            attack,
            defense,
            speed,
            special,
            hp: 0,
        }
    }

    #[test]
    fn an_even_spread_is_fair_and_a_stuck_die_is_not() {
        // Every combination of two DVs once, the other two cycling: even.
        let even: Vec<Dvs> = (0..256u32)
            .map(|i| {
                dvs(
                    (i >> 4) as u8,
                    (i & 15) as u8,
                    (i & 15) as u8,
                    (i >> 4) as u8,
                )
            })
            .collect();
        let stats = analyze(&report(even));
        assert!(stats.fairness.chi_square.attack < 1e-9);
        // One stuck value fails far past the 1 percent line.
        let stuck = analyze(&report(vec![dvs(7, 1, 2, 3); 256]));
        assert!(stuck.fairness.chi_square.attack > CHI_SQUARE_1_PERCENT);
        assert_eq!(stuck.fairness.duplicate_outcomes, 255);
        assert_eq!(stuck.fairness.neighbor_repeats, 255);
        assert!(stuck.fairness.duplicate_z > 100.0);
    }

    #[test]
    fn repeats_are_found_where_the_same_moment_returns() {
        // A different outcome for every delay, except that one comes back
        // after 16 delays and one after 4,096.
        let mut rolled: Vec<Dvs> = (0..5000u32)
            .map(|i| Dvs::from_packed((i as u16).to_be_bytes()))
            .collect();
        let fresh = analyze(&report(rolled.clone())).fairness;
        assert_eq!((fresh.near_repeats.seen, fresh.clock_repeats.seen), (0, 0));
        rolled[116] = rolled[100];
        rolled[4300] = rolled[204];
        let found = analyze(&report(rolled)).fairness;
        assert_eq!((found.near_repeats.seen, found.clock_repeats.seen), (1, 1));
        assert_eq!(found.neighbor_repeats, 0);
        // 64 lags lose 1 to 64 of their 5,000 pairs; one lag of 4,096 fits.
        let near = (64 * 5000 - 64 * 65 / 2) as f64 / 65_536.0;
        assert!((found.near_repeats.expected - near).abs() < 1e-9);
        assert!((found.clock_repeats.expected - 904.0 / 65_536.0).abs() < 1e-9);
    }

    #[test]
    fn shinies_luck_and_speed_are_counted() {
        let mut rolled = vec![dvs(1, 2, 3, 4); 99];
        rolled.push(dvs(15, 10, 10, 10));
        let stats = analyze(&report(rolled));
        assert_eq!(stats.shinies.len(), 1);
        assert_eq!(stats.luck.first_shiny_attempt, Some(100));
        assert_eq!(stats.luck.strongest_shinies, 1);
        assert_eq!(stats.luck.first_strongest_attempt, Some(100));
        let any = stats.luck.chance_by_then.unwrap();
        assert!(stats.luck.strongest_chance_by_then.unwrap() < any);
        let chance = stats.luck.chance_by_then.unwrap();
        assert!((chance - (1.0 - (1.0 - SHINY_ODDS).powi(100))).abs() < 1e-12);
        assert!((stats.attempts_per_second - 50.0).abs() < 1e-9);
        assert!((stats.frames_per_attempt - 10.0).abs() < 1e-9);
    }

    #[test]
    fn luck_counts_every_distinct_attempt_a_resumed_hunt_took() {
        use crate::ledger::{Cumulative, Summary};
        // This run played 100 attempts; earlier ones played 8,000 more.
        let mut rolled = vec![dvs(1, 2, 3, 4); 99];
        rolled.push(dvs(15, 10, 10, 10));
        let mut resumed = report(rolled);
        resumed.ledger = Some(Summary {
            key: "key".into(),
            file: "file".into(),
            new: 100,
            repeated: 0,
            conflicts: 0,
            damaged_lines: 0,
            next_delay: 8100,
            cumulative: Cumulative {
                attempts: 8100,
                completed: 8100,
                shinies: 1,
                strongest_shinies: 1,
                first_shiny: Some(8100),
                first_strongest: Some(8100),
                ..Cumulative::default()
            },
            error: None,
        });
        let stats = analyze(&resumed);
        assert_eq!(stats.completed, 100);
        assert_eq!(stats.luck.distinct_attempts, 8100);
        assert_eq!(stats.luck.first_shiny_attempt, Some(8100));
        assert!((stats.luck.expected_shinies - 8100.0 * SHINY_ODDS).abs() < 1e-12);
        let chance = stats.luck.chance_by_then.unwrap();
        assert!((chance - (1.0 - (1.0 - SHINY_ODDS).powi(8100))).abs() < 1e-12);
    }
}
