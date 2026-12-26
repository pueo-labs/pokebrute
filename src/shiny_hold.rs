//! Hold a wild shiny encountered on the road instead of ending the run (#148).
//!
//! When a wild shiny appears during a road segment:
//! - Capture a dedicated checkpoint at the open encounter before pressing any
//!   button.
//! - If the bag is unread or holds no balls, preserve the checkpoint and report
//!   `HeldWithNoBalls` without pressing a single button.
//! - Otherwise fan out bounded catch attempts from that kept checkpoint,
//!   recording the outcome while keeping the encounter checkpoint safe.
//! - Never flee, KO, or overwrite a previously held shiny.

use crate::{
    Result,
    catch::{self, End as YellowCatchEnd},
    game::{Dvs, Game},
    hunt::{self, CatchEnd as CrystalCatchEnd},
    observation::{BattleKind, Observation},
    search::SearchDriver,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Status of a shiny encounter held during a road segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShinyHoldStatus {
    /// Held at the open battle with zero buttons pressed because balls are
    /// absent or unread.
    HeldWithNoBalls,
    /// Caught during fanned-out catch attempts from the kept checkpoint.
    Caught,
    /// All catch attempts ran out or the Pokemon fled/fainted; encounter
    /// checkpoint remains safely stored and restored.
    HeldAfterFailedCatch,
    /// Game has no supported shiny-catch routine; encounter checkpoint remains
    /// safely stored with zero buttons pressed.
    HeldUnsupportedGame,
}

/// Durable metadata describing one held shiny encounter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeldShiny {
    pub segment: String,
    pub frame: u64,
    pub map: Option<String>,
    pub species_index: u8,
    pub species: Option<String>,
    pub dvs: Dvs,
    pub checkpoint_id: String,
    pub status: ShinyHoldStatus,
    pub balls_available: Option<u32>,
    pub catch_attempts: u32,
    pub note: String,
}

/// Append-only collection of shinies held across the layers of a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShinyHoldStore {
    holds: Vec<HeldShiny>,
    seen_keys: BTreeSet<(String, u8, Dvs)>,
}

impl ShinyHoldStore {
    pub fn holds(&self) -> &[HeldShiny] {
        &self.holds
    }

    pub fn is_empty(&self) -> bool {
        self.holds.is_empty()
    }

    pub fn len(&self) -> usize {
        self.holds.len()
    }

    fn record(&mut self, held: HeldShiny) {
        let key = (held.segment.clone(), held.species_index, held.dvs);
        if self.seen_keys.insert(key) {
            self.holds.push(held);
        }
    }
}

/// Whether `observation` proves a wild shiny is currently open.
/// Returns `None` when the battle, opponent, or shiny field is unread.
pub fn is_wild_shiny(observation: &Observation) -> Option<bool> {
    let battle = observation.battle.as_ref()?;
    if battle.kind != BattleKind::Wild {
        return Some(false);
    }
    battle.opponent.shiny
}

fn available_balls(observation: &Observation) -> Option<u32> {
    match Game::from_id(&observation.game_id) {
        Some(Game::Yellow | Game::Red | Game::Blue) => {
            crate::journey::poke_balls(observation).map(u32::from)
        }
        Some(Game::Crystal) => observation.bag.as_ref().map(|bag| {
            bag.balls.iter().fold(0u32, |total, stack| {
                total.saturating_add(u32::from(stack.count))
            })
        }),
        Some(Game::LeafGreen | Game::Emerald) | None => None,
    }
}

/// Hold the open wild shiny encounter safely before pressing any button, then
/// either leave it untouched (no balls, unread bag, or unsupported game) or fan
/// out up to `max_catch_attempts` catch attempts from that kept checkpoint.
pub fn hold_wild_shiny<D: SearchDriver>(
    driver: &mut D,
    segment: &str,
    observation: &Observation,
    store: &mut ShinyHoldStore,
    max_catch_attempts: u32,
    catch_budget: u64,
) -> Result<HeldShiny> {
    if is_wild_shiny(observation) != Some(true) {
        return Err("Cannot hold encounter: observation does not prove a wild shiny".into());
    }
    let battle = observation
        .battle
        .as_ref()
        .ok_or("Missing battle in shiny observation")?;
    let opponent = &battle.opponent;
    let map = observation.location.as_ref().and_then(|l| l.map.clone());
    let label = format!("shiny {segment} {}", opponent.species_index);
    // Always preserve the encounter and its frame before any button press.
    let checkpoint_id = driver.checkpoint(&label)?;
    let encounter_frame = driver.frames();
    let balls_available = available_balls(observation);
    let game = Game::from_id(&observation.game_id);

    let (status, attempts_made, note) = match (game, balls_available) {
        (Some(Game::LeafGreen | Game::Emerald) | None, _) => (
            ShinyHoldStatus::HeldUnsupportedGame,
            0,
            "Game has no supported shiny-catch routine; shiny checkpoint kept untouched with zero buttons pressed.".to_owned(),
        ),
        (_, None) => (
            ShinyHoldStatus::HeldWithNoBalls,
            0,
            "Bag unread; shiny checkpoint kept untouched with zero buttons pressed.".to_owned(),
        ),
        (_, Some(0)) => (
            ShinyHoldStatus::HeldWithNoBalls,
            0,
            "No Poke Balls available; shiny checkpoint kept untouched with zero buttons pressed."
                .to_owned(),
        ),
        (_, Some(_)) if max_catch_attempts == 0 => (
            ShinyHoldStatus::HeldWithNoBalls,
            0,
            "Catch fan-out disabled; shiny checkpoint kept untouched.".to_owned(),
        ),
        (Some(gen_game @ (Game::Yellow | Game::Red | Game::Blue | Game::Crystal)), Some(_)) => {
            let mut caught = false;
            let mut attempts = 0u32;
            let reading = hunt::reading_of(opponent);
            for wait in 0..max_catch_attempts {
                attempts += 1;
                driver.restore(&checkpoint_id)?;
                if wait > 0 {
                    driver.idle(u64::from(wait))?;
                }
                let attempt_caught = match gen_game {
                    Game::Yellow | Game::Red | Game::Blue => matches!(
                        catch::throw(driver, catch_budget),
                        Ok((_, YellowCatchEnd::Caught))
                    ),
                    Game::Crystal => matches!(
                        hunt::catch(driver, reading, catch_budget),
                        Ok((_, result)) if result.end == CrystalCatchEnd::Caught
                    ),
                    Game::LeafGreen | Game::Emerald => unreachable!("handled above"),
                };
                if attempt_caught {
                    caught = true;
                    break;
                }
            }
            if caught {
                (
                    ShinyHoldStatus::Caught,
                    attempts,
                    format!("Caught on fan-out attempt {attempts}; encounter checkpoint retained."),
                )
            } else {
                driver.restore(&checkpoint_id)?;
                (
                    ShinyHoldStatus::HeldAfterFailedCatch,
                    attempts,
                    format!(
                        "All {attempts} catch attempt(s) failed; restored and kept shiny checkpoint."
                    ),
                )
            }
        }
    };

    let held = HeldShiny {
        segment: segment.to_owned(),
        frame: encounter_frame,
        map,
        species_index: opponent.species_index,
        species: opponent.species.clone(),
        dvs: opponent.dvs,
        checkpoint_id,
        status,
        balls_available,
        catch_attempts: attempts_made,
        note,
    };
    store.record(held.clone());
    Ok(held)
}

/// Outcome returned after executing one segment with shiny holding enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentStep {
    /// Segment completed normally.
    Finished,
    /// A wild shiny was met, held safely in `ShinyHoldStore`, and the caller
    /// may continue finishing the layer from its clean post-hold state.
    HeldShiny(HeldShiny),
}

/// Run a multi-segment layer where encountering a wild shiny in any segment
/// holds the find safely in `store` instead of aborting the layer.
pub fn run_layer_holding_shinies<D: SearchDriver, F>(
    driver: &mut D,
    segments: &[&str],
    store: &mut ShinyHoldStore,
    max_catch_attempts: u32,
    catch_budget: u64,
    mut run_segment: F,
) -> Result<Vec<SegmentStep>>
where
    F: FnMut(&mut D, &str) -> Result<Option<Observation>>,
{
    let mut outcomes = Vec::with_capacity(segments.len());
    for &segment in segments {
        match run_segment(driver, segment)? {
            Some(shiny_obs) if is_wild_shiny(&shiny_obs) == Some(true) => {
                let held = hold_wild_shiny(
                    driver,
                    segment,
                    &shiny_obs,
                    store,
                    max_catch_attempts,
                    catch_budget,
                )?;
                outcomes.push(SegmentStep::HeldShiny(held));
            }
            Some(_) => {
                return Err(format!("Segment '{segment}' returned a non-shiny encounter").into());
            }
            None => outcomes.push(SegmentStep::Finished),
        }
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        observation::{Bag, ItemCount, Location, Scene},
        protocol::Segment,
        routine::Driver,
        testkit::{battle, mon, overworld},
    };

    struct ShinyDriver {
        frames: u64,
        presses: u32,
        checkpoints: Vec<String>,
        restores: u32,
        idles: Vec<u64>,
        /// Attempt index on which catch succeeds (`None` means never).
        catch_on_attempt: Option<u32>,
        attempt_seen: u32,
        in_catch: bool,
        base_obs: Observation,
        wild: crate::observation::Pokemon,
    }

    impl ShinyDriver {
        fn new(
            base_obs: Observation,
            wild: crate::observation::Pokemon,
            catch_on_attempt: Option<u32>,
        ) -> Self {
            Self {
                frames: 100,
                presses: 0,
                checkpoints: Vec::new(),
                restores: 0,
                idles: Vec::new(),
                catch_on_attempt,
                attempt_seen: 0,
                in_catch: false,
                base_obs,
                wild,
            }
        }
    }

    impl Driver for ShinyDriver {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for seg in segments {
                self.frames += u64::from(seg.frames);
                if seg.keys != 0 {
                    self.presses += 1;
                }
            }
            if !self.in_catch {
                self.in_catch = true;
                self.attempt_seen += 1;
            }
            if self.catch_on_attempt == Some(self.attempt_seen) && self.presses >= 1 {
                let mut caught = self.base_obs.clone();
                caught.scene = Scene::Overworld;
                caught.battle = None;
                caught.party.as_mut().unwrap().push(self.wild.clone());
                return Ok(caught);
            }
            if self.presses >= 1 && self.catch_on_attempt.is_some() {
                let mut gone = self.base_obs.clone();
                gone.scene = Scene::Overworld;
                gone.battle = None;
                return Ok(gone);
            }
            Ok(self.base_obs.clone())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for ShinyDriver {
        fn game(&self) -> Game {
            Game::Crystal
        }
        fn restore(&mut self, _checkpoint: &str) -> Result<()> {
            self.restores += 1;
            self.presses = 0;
            self.in_catch = false;
            Ok(())
        }
        fn mark(&mut self) -> Result<()> {
            Ok(())
        }
        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }
        fn idle(&mut self, frames: u64) -> Result<()> {
            self.idles.push(frames);
            self.frames += frames;
            Ok(())
        }
        fn checkpoint(&mut self, label: &str) -> Result<String> {
            let id = format!("cp-{}-{label}", self.checkpoints.len());
            self.checkpoints.push(id.clone());
            Ok(id)
        }
    }

    fn shiny_battle_obs(
        balls: Option<u8>,
        species: u8,
        packed: [u8; 2],
    ) -> (Observation, crate::observation::Pokemon) {
        let mut base = overworld(vec![mon(155, [0x12, 0x34], 20)], 0);
        base.game_id = Game::Crystal.id().into();
        base.location = Some(Location {
            map_group: Some(24),
            map_id: 3,
            map: Some("ROUTE_29".into()),
            x: 10,
            y: 10,
        });
        base.bag = balls.map(|count| Bag {
            balls: if count == 0 {
                Vec::new()
            } else {
                vec![ItemCount {
                    item: crate::errand::POKE_BALL,
                    count,
                }]
            },
            key_items: Vec::new(),
        });
        let mut wild = mon(species, packed, 12);
        wild.species = Some("Pidgey".into());
        wild.shiny = Some(true);
        let obs = battle(&base, wild.clone(), &["▶FIGHT  PKMN", " PACK   RUN"]);
        (obs, wild)
    }

    #[test]
    fn shiny_in_every_segment_is_held_and_layer_finishes() {
        let (no_balls_obs, wild_a) = shiny_battle_obs(Some(0), 16, [0xaa, 0xaa]);
        let (with_balls_obs, wild_b) = shiny_battle_obs(Some(5), 19, [0x2a, 0xaa]);
        let (unread_bag_obs, wild_c) = shiny_battle_obs(None, 21, [0x6a, 0xaa]);

        let mut driver = ShinyDriver::new(no_balls_obs.clone(), wild_a.clone(), Some(2));
        let mut store = ShinyHoldStore::default();
        let segments = ["errand", "route_31", "union_cave"];

        let outcomes =
            run_layer_holding_shinies(&mut driver, &segments, &mut store, 3, 2_000, |drv, seg| {
                match seg {
                    "errand" => {
                        drv.base_obs = no_balls_obs.clone();
                        drv.wild = wild_a.clone();
                        Ok(Some(no_balls_obs.clone()))
                    }
                    "route_31" => {
                        drv.base_obs = with_balls_obs.clone();
                        drv.wild = wild_b.clone();
                        drv.presses = 0;
                        drv.in_catch = false;
                        drv.attempt_seen = 0;
                        Ok(Some(with_balls_obs.clone()))
                    }
                    "union_cave" => {
                        drv.base_obs = unread_bag_obs.clone();
                        drv.wild = wild_c.clone();
                        drv.presses = 0;
                        Ok(Some(unread_bag_obs.clone()))
                    }
                    _ => Ok(None),
                }
            })
            .unwrap();

        assert_eq!(outcomes.len(), 3);
        assert_eq!(store.len(), 3);
        assert_eq!(driver.checkpoints.len(), 3);
        assert_eq!(driver.presses, 0);

        // Segment 0: 0 balls -> HeldWithNoBalls, 0 buttons pressed, 0 catch attempts.
        assert_eq!(store.holds()[0].status, ShinyHoldStatus::HeldWithNoBalls);
        assert_eq!(store.holds()[0].catch_attempts, 0);
        // Segment 1: attempt 1 misses, attempt 2 catches from the kept checkpoint.
        assert_eq!(store.holds()[1].status, ShinyHoldStatus::Caught);
        assert_eq!(store.holds()[1].catch_attempts, 2);
        // Segment 2: unread bag -> HeldWithNoBalls, never presses blind.
        assert_eq!(store.holds()[2].status, ShinyHoldStatus::HeldWithNoBalls);
        assert_eq!(store.holds()[2].catch_attempts, 0);
    }

    #[test]
    fn failed_catches_restore_and_preserve_encounter_checkpoint() {
        let (obs, wild) = shiny_battle_obs(Some(5), 16, [0xaa, 0xaa]);
        let mut driver = ShinyDriver::new(obs.clone(), wild, None);
        let mut store = ShinyHoldStore::default();
        let held = hold_wild_shiny(&mut driver, "route_30", &obs, &mut store, 3, 2_000).unwrap();
        assert_eq!(held.status, ShinyHoldStatus::HeldAfterFailedCatch);
        assert_eq!(held.catch_attempts, 3);
        // Records the encounter checkpoint frame, not the post-fanout frame.
        assert_eq!(held.frame, 100);
        assert!(driver.frames() > held.frame);
        // 3 restores for attempts + 1 final restore back to the open shiny encounter.
        assert_eq!(driver.restores, 4);
        assert_eq!(driver.checkpoints.len(), 1);
    }

    #[test]
    fn unsupported_game_holds_checkpoint_with_zero_presses() {
        for game_id in [Game::LeafGreen.id(), "unknown-game"] {
            let (mut obs, wild) = shiny_battle_obs(Some(5), 16, [0xaa, 0xaa]);
            obs.game_id = game_id.into();
            let mut driver = ShinyDriver::new(obs.clone(), wild, Some(1));
            let mut store = ShinyHoldStore::default();
            let held = hold_wild_shiny(&mut driver, "route_1", &obs, &mut store, 3, 2_000).unwrap();
            assert_eq!(held.status, ShinyHoldStatus::HeldUnsupportedGame);
            assert_eq!(held.catch_attempts, 0);
            assert_eq!(held.balls_available, None);
            assert_eq!(held.frame, 100);
            assert_eq!(driver.presses, 0);
            assert_eq!(driver.restores, 0);
            assert!(driver.idles.is_empty());
            assert_eq!(driver.checkpoints.len(), 1);
            assert_eq!(driver.frames(), 100);
        }
    }
}
