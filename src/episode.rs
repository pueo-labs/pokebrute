//! Episode 1 run recorder tying together typed skills, multi-milestone proofs
//! (#147), road shiny holding (#148), and progress-based stuck detection (#150).

use crate::{
    Result,
    fanout::{
        CandidateStatus, LayerAction, LayerPlan, RunCandidate, SafeFact, build_layer_plan,
        read_layer_plan, write_layer_plan,
    },
    game::{self, Game, methods},
    observation::{Observation, Scene},
    proof::{CLOCK_EPOCH_MS, Inputs, Saved},
    protocol::Segment,
    road::Losses,
    routine::{A, B, Driver, UP},
    run_proof::{
        BadgeSideSave, ProvenFind, RUN_DOES_NOT_SHOW, RUN_SCHEMA_VERSION, RUN_SHOWS, RunMilestone,
        RunProof, RunStats,
    },
    search::SearchDriver,
    shiny_hold::{HeldShiny, ShinyHoldStore, hold_wild_shiny, is_wild_shiny},
    stuck::{StuckDetector, StuckStatus},
    walk,
    world::{Capabilities, MapKey, WorldGraph},
};
use std::{collections::BTreeSet, path::Path};

/// Coordinates multi-milestone proof capture, shiny holding, stuck detection,
/// and non-replayable stats across one Crystal Episode 1 run.
#[derive(Debug, Default)]
pub struct EpisodeRecorder {
    milestones: Vec<RunMilestone>,
    shiny_holds: ShinyHoldStore,
    stuck: StuckDetector,
    stats: RunStats,
}

impl EpisodeRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn milestones(&self) -> &[RunMilestone] {
        &self.milestones
    }

    pub fn shiny_holds(&self) -> &ShinyHoldStore {
        &self.shiny_holds
    }

    pub fn stuck(&self) -> &StuckDetector {
        &self.stuck
    }

    pub fn stats(&self) -> &RunStats {
        &self.stats
    }

    pub fn stats_mut(&mut self) -> &mut RunStats {
        &mut self.stats
    }

    /// Record one decision against the progress-based stuck detector (#150).
    pub fn observe_decision(
        &mut self,
        observation: &Observation,
        choice_label: Option<&str>,
        choice_failed: bool,
    ) -> StuckStatus {
        self.stuck
            .observe_decision(observation, choice_label, choice_failed)
    }

    /// Hold a wild shiny safely before pressing any button (#148). Returns
    /// `Ok(None)` when `observation` does not prove a wild shiny.
    pub fn check_wild_shiny<D: SearchDriver>(
        &mut self,
        driver: &mut D,
        segment: &str,
        observation: &Observation,
        max_catch_attempts: u32,
        catch_budget: u64,
    ) -> Result<Option<HeldShiny>> {
        if is_wild_shiny(observation) != Some(true) {
            return Ok(None);
        }
        let held = hold_wild_shiny(
            driver,
            segment,
            observation,
            &mut self.shiny_holds,
            max_catch_attempts,
            catch_budget,
        )?;
        Ok(Some(held))
    }

    /// Record one verified milestone snapshot with exact memory and SRAM hashes
    /// plus optional badge side-branch save metadata (#147).
    pub fn record_milestone(
        &mut self,
        name: &str,
        frame: u64,
        memory: &[u8],
        sram: &[u8],
        badge_side_save: Option<BadgeSideSave>,
    ) -> Result<()> {
        if name.trim().is_empty() {
            return Err("Milestone name cannot be empty".into());
        }
        if memory.is_empty() {
            return Err(format!("Milestone '{name}' has empty memory snapshot").into());
        }
        if sram.is_empty() {
            return Err(format!("Milestone '{name}' has empty SRAM snapshot").into());
        }
        if self.milestones.iter().any(|m| m.name == name) {
            return Err(format!("Duplicate milestone name: {name}").into());
        }
        if let Some(prev) = self.milestones.last()
            && frame <= prev.frame
        {
            return Err(format!(
                "Milestone '{name}' frame {frame} is not strictly after previous frame {}",
                prev.frame
            )
            .into());
        }
        self.milestones.push(RunMilestone {
            name: name.to_owned(),
            frame,
            memory_sha256: game::sha256(memory),
            sram_sha256: Some(game::sha256(sram)),
            badge_side_save,
        });
        Ok(())
    }

    /// Build and validate a schema-3 `RunProof` from the recorded milestones,
    /// keeping non-replayable counters strictly inside `unverified_stats`.
    #[allow(clippy::too_many_arguments)]
    pub fn build_run_proof(
        &self,
        game: Game,
        engine: &str,
        bridge_abi: u32,
        bridge_sha256: &str,
        model: u8,
        start_save: &[u8],
        inputs: &Inputs,
        finds: Vec<ProvenFind>,
        saved: Option<Saved>,
    ) -> Result<RunProof> {
        let proof = RunProof {
            schema_version: RUN_SCHEMA_VERSION,
            game_id: game.id().into(),
            rom_sha256: game.rom_sha256().into(),
            engine: engine.to_owned(),
            bridge_abi,
            bridge_sha256: bridge_sha256.to_owned(),
            model,
            clock_epoch_ms: CLOCK_EPOCH_MS,
            start_sha256: game::sha256(start_save),
            inputs: inputs.encode(),
            frames: inputs.frames(),
            milestones: self.milestones.clone(),
            finds,
            saved,
            unverified_stats: self.stats.clone(),
            shows: RUN_SHOWS.into(),
            does_not_show: RUN_DOES_NOT_SHOW.into(),
        };
        proof.validate()?;
        Ok(proof)
    }
}

/// Flip exactly one frame's button mask inside `[after_frame, before_frame)`
/// while preserving the exact total frame count. Prefers flipping a directional
/// or button press near the midpoint of the window; otherwise presses Right on
/// the midpoint frame.
pub fn flip_one_input_between(
    inputs: &Inputs,
    after_frame: u64,
    before_frame: u64,
) -> Result<(Inputs, u64)> {
    let total = inputs.frames();
    if after_frame >= before_frame || before_frame > total {
        return Err(format!(
            "Invalid flip window [{after_frame}, {before_frame}) for input length {total}"
        )
        .into());
    }
    let midpoint = after_frame + (before_frame - after_frame) / 2;
    let mut cursor = 0u64;
    let mut best_pressed: Option<(u64, u64)> = None;
    let mut fallback_target = midpoint;

    for &(keys, count) in inputs.runs() {
        let start = cursor;
        let end = cursor + u64::from(count);
        cursor = end;
        if end <= after_frame || start >= before_frame {
            continue;
        }
        let lo = start.max(after_frame);
        let hi = end.min(before_frame);
        if keys != 0 {
            let pick = midpoint.clamp(lo, hi - 1);
            let dist = pick.abs_diff(midpoint);
            if best_pressed.is_none_or(|(_, best_dist)| dist < best_dist) {
                best_pressed = Some((pick, dist));
            }
        } else if start <= midpoint && midpoint < end {
            fallback_target = midpoint;
        }
    }

    let flip_at = best_pressed.map_or(fallback_target, |(f, _)| f);
    let mut out = Inputs::default();
    let mut cursor = 0u64;
    let mut flipped = false;
    for &(keys, count) in inputs.runs() {
        let start = cursor;
        let end = cursor + u64::from(count);
        cursor = end;
        if !flipped && start <= flip_at && flip_at < end {
            let before = (flip_at - start) as u32;
            let after = (end - flip_at - 1) as u32;
            out.push(keys, before);
            let new_key = if keys == 0 { 0x10 } else { keys ^ 0x10 };
            let new_key = if new_key == 0 { 0x08 } else { new_key };
            out.push(new_key, 1);
            out.push(keys, after);
            flipped = true;
        } else {
            out.push(keys, count);
        }
    }
    if !flipped {
        return Err("Failed to locate target frame inside inputs".into());
    }
    debug_assert_eq!(out.frames(), total);
    Ok((out, flip_at))
}

/// Flip one run-length encoded input entry `(keys, count)` inside
/// `[after_frame, before_frame)` (preferring a non-zero pressed run near the
/// midpoint and inverting its action/direction) while keeping total frame count
/// identical.
pub fn flip_one_input_run_between(
    inputs: &Inputs,
    after_frame: u64,
    before_frame: u64,
) -> Result<(Inputs, u64, u8, u8)> {
    let total = inputs.frames();
    if after_frame >= before_frame || before_frame > total {
        return Err(format!(
            "Invalid flip window [{after_frame}, {before_frame}) for input length {total}"
        )
        .into());
    }
    let midpoint = after_frame + (before_frame - after_frame) / 2;
    let mut cursor = 0u64;
    let mut best: Option<(usize, u64, u8, u32)> = None;
    let mut fallback: Option<(usize, u64, u8, u32)> = None;

    for (idx, &(keys, count)) in inputs.runs().iter().enumerate() {
        let start = cursor;
        let end = cursor + u64::from(count);
        cursor = end;
        if start < after_frame || end > before_frame {
            continue;
        }
        let dist = start.abs_diff(midpoint);
        if keys != 0 {
            if best.is_none_or(|(_, best_start, _, _)| dist < best_start.abs_diff(midpoint)) {
                best = Some((idx, start, keys, count));
            }
        } else if fallback.is_none_or(|(_, f_start, _, _)| dist < f_start.abs_diff(midpoint)) {
            fallback = Some((idx, start, keys, count));
        }
    }

    let (target_idx, target_start, old_keys, _) = best
        .or(fallback)
        .ok_or("No encoded input run lies completely inside the requested window")?;
    let new_keys = match old_keys {
        0 => 0x10,
        k if k & 0x01 != 0 => (k & !0x01) | 0x02,
        k if k & 0x02 != 0 => (k & !0x02) | 0x01,
        k if k & 0x10 != 0 => (k & !0x10) | 0x20,
        k if k & 0x20 != 0 => (k & !0x20) | 0x10,
        k if k & 0x40 != 0 => (k & !0x40) | 0x80,
        k if k & 0x80 != 0 => (k & !0x80) | 0x40,
        k => k ^ 0x08,
    };

    let mut out = Inputs::default();
    for (idx, &(keys, count)) in inputs.runs().iter().enumerate() {
        out.push(if idx == target_idx { new_keys } else { keys }, count);
    }
    debug_assert_eq!(out.frames(), total);
    Ok((out, target_start, old_keys, new_keys))
}

/// Configuration for one multi-copy fan-out layer driven by `fanout::LayerPlan`
/// (#145, #146).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FanoutLayerConfig {
    pub copies: u32,
    pub workers: usize,
    pub seed: u64,
    pub wait_stride: u32,
    pub copy_budget: u64,
}

/// Summary returned after running (or resuming) a crash-safe fan-out layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanoutLayerOutcome {
    pub plan: LayerPlan,
    pub resumed: bool,
    pub copies_played_now: usize,
    pub passed_count: usize,
    pub kept_count: usize,
    pub held_count: usize,
    pub action: LayerAction,
}

/// Whether every non-Egg party member is at full HP. Crystal Eggs carry
/// `hp == 0` with non-zero `max_hp`, so they never block a healed check.
pub fn is_party_healed(obs: &Observation) -> bool {
    obs.party.as_ref().is_some_and(|party| {
        party.iter().any(|mon| !mon.egg) && party.iter().all(|mon| mon.egg || mon.hp == mon.max_hp)
    })
}

/// Walk from inside `AZALEA_GYM` (after earning Hive Badge) to
/// `AZALEA_POKECENTER_1F` via `WorldGraph` and heal to full HP so candidates
/// are compared healed and standing still in the overworld (#146).
pub fn heal_in_azalea(
    driver: &mut impl Driver,
    graph: &WorldGraph,
    obs: Observation,
) -> Result<Observation> {
    if obs.scene == Scene::Overworld && is_party_healed(&obs) {
        return Ok(obs);
    }
    let center = MapKey::from(
        methods::map_key("AZALEA_POKECENTER_1F").ok_or("Missing AZALEA_POKECENTER_1F map key")?,
    );
    let mut cur = obs;
    if cur.scene != Scene::Overworld {
        for _ in 0..80 {
            cur = driver.run(&[
                Segment {
                    keys: u16::from(B),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 12,
                },
            ])?;
            if cur.scene == Scene::Overworld {
                break;
            }
        }
    }
    if cur.scene == Scene::Overworld && is_party_healed(&cur) {
        return Ok(cur);
    }
    let at_center = graph.follow_route(driver, center, &Capabilities::none(), &[], 8)?;
    if at_center.location.as_ref().and_then(|l| l.map.as_deref()) != Some("AZALEA_POKECENTER_1F") {
        return Err("Failed to reach AZALEA_POKECENTER_1F for post-badge healing".into());
    }
    let _ = walk::walk(
        driver,
        center.to_walk_key(),
        walk::Goal::Tile(3, 3),
        &[],
        60_000,
    )?;
    walk::tap(driver, UP)?;
    let mut cur = driver.run(&[
        Segment {
            keys: u16::from(A),
            frames: 4,
        },
        Segment {
            keys: 0,
            frames: 16,
        },
    ])?;
    for _ in 0..120 {
        if cur.scene == Scene::Overworld && is_party_healed(&cur) {
            return Ok(cur);
        }
        let key = if cur
            .menu
            .as_ref()
            .is_some_and(|menu| menu.cursor_line.contains("YES"))
        {
            A
        } else {
            B
        };
        cur = driver.run(&[
            Segment {
                keys: u16::from(key),
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 20,
            },
        ])?;
    }
    Ok(cur)
}

/// Construct a `RunCandidate` from a live game observation and road loss
/// counter. Uses `faints.max(lost_battles).max(blackouts)` so a single blackout
/// is never triple-counted while still distinguishing any faint or loss from a
/// clean run.
#[allow(clippy::too_many_arguments)]
pub fn candidate_from_live_obs(
    id: String,
    origin_run_id: String,
    parent_id: Option<String>,
    checkpoint_id: String,
    layer: u32,
    fact: SafeFact,
    obs: &Observation,
    losses: Option<&Losses>,
    frames: u64,
    passed: bool,
) -> RunCandidate {
    let healed = is_party_healed(obs);
    let standing_still = obs.scene == Scene::Overworld;
    let loss_count = losses.map_or(0, |l| l.faints.max(l.lost_battles).max(l.blackouts));
    let rare_finds = u32::from(
        obs.party
            .as_ref()
            .is_some_and(|party| party.iter().any(|mon| mon.shiny == Some(true))),
    );
    let (stat_score, next_gym_score) =
        obs.party
            .as_ref()
            .and_then(|party| party.first())
            .map_or((0, 0), |lead| {
                let dv_sum = i64::from(lead.dvs.attack)
                    + i64::from(lead.dvs.defense)
                    + i64::from(lead.dvs.speed)
                    + i64::from(lead.dvs.special);
                let stat = i64::from(lead.level) * 100 + i64::from(lead.max_hp) + dv_sum;
                let hp_pct = if lead.max_hp > 0 {
                    i64::from(lead.hp) * 100 / i64::from(lead.max_hp)
                } else {
                    0
                };
                let gym = i64::from(lead.level) * 100 + hp_pct * 2;
                (stat, gym)
            });
    RunCandidate {
        id,
        origin_run_id,
        parent_id,
        checkpoint_id,
        layer,
        fact,
        healed,
        standing_still,
        passed,
        losses: loss_count,
        rare_finds,
        player_marked: false,
        stat_score,
        next_gym_score,
        frames,
        held_shiny_ids: Vec::new(),
        status: CandidateStatus::Active,
    }
}

/// Run (or resume from disk) a crash-safe fan-out layer.
///
/// Guarantees:
/// - If `plan_path` already exists, loads and validates it first, preserving
///   every completed candidate, kept slot, and held run without replaying
///   finished copies.
/// - Persists `fanout-plan.json` durably BEFORE calling `play_copies`, so no
///   button is pressed before the plan is safely on disk.
/// - Never deletes dropped candidates or held runs.
pub fn run_fanout_layer<F>(
    plan_path: &Path,
    run_id: &str,
    layer: u32,
    target_fact: SafeFact,
    config: FanoutLayerConfig,
    candidate_id_for: impl Fn(u32) -> String,
    play_copies: F,
) -> Result<FanoutLayerOutcome>
where
    F: FnOnce(&[u32]) -> Result<Vec<RunCandidate>>,
{
    if config.copies == 0 {
        return Err("Fan-out layer requires at least 1 copy".into());
    }
    let (prior, resumed) = if plan_path.exists() {
        (Some(read_layer_plan(plan_path)?), true)
    } else {
        (None, false)
    };

    // Persist the pre-execution plan (or validated resumed state) before any
    // copy presses a single button.
    let initial_plan = match &prior {
        Some(existing) => {
            let mut snapshot = existing.clone();
            snapshot.completed = false;
            snapshot
        }
        None => build_layer_plan(
            run_id,
            layer,
            target_fact.clone(),
            config.seed,
            Vec::new(),
            None,
        )?,
    };
    write_layer_plan(plan_path, &initial_plan)?;

    let already_done: BTreeSet<String> = initial_plan
        .candidates
        .iter()
        .map(|c| c.id.clone())
        .collect();
    let pending: Vec<u32> = (0..config.copies)
        .filter(|&idx| !already_done.contains(&candidate_id_for(idx)))
        .collect();

    let new_candidates = if pending.is_empty() {
        Vec::new()
    } else {
        play_copies(&pending)?
    };
    let copies_played_now = new_candidates.len();

    let mut final_plan = build_layer_plan(
        run_id,
        layer,
        target_fact.clone(),
        config.seed,
        new_candidates,
        Some(&initial_plan),
    )?;
    final_plan.completed = true;
    write_layer_plan(plan_path, &final_plan)?;

    let passed_count = final_plan
        .candidates
        .iter()
        .filter(|c| c.layer == layer && c.is_comparable_at(&target_fact))
        .count();
    let kept_count = final_plan.kept_ids.len();
    let held_count = final_plan.held_ids.len();
    let action = final_plan.action;
    Ok(FanoutLayerOutcome {
        plan: final_plan,
        resumed,
        copies_played_now,
        passed_count,
        kept_count,
        held_count,
        action,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        observation::{Bag, ItemCount, Location, Observation, Player, Story},
        protocol::Segment,
        routine::Driver,
        shiny_hold::ShinyHoldStatus,
        testkit::{battle, mon, overworld},
    };

    struct StubSearch {
        frames: u64,
        checkpoints: Vec<String>,
        obs: Observation,
    }

    impl Driver for StubSearch {
        fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
            for seg in segments {
                self.frames += u64::from(seg.frames);
            }
            Ok(self.obs.clone())
        }

        fn frames(&self) -> u64 {
            self.frames
        }
    }

    impl SearchDriver for StubSearch {
        fn game(&self) -> Game {
            Game::Crystal
        }

        fn restore(&mut self, _checkpoint: &str) -> Result<()> {
            Ok(())
        }

        fn mark(&mut self) -> Result<()> {
            Ok(())
        }

        fn rewind(&mut self) -> Result<()> {
            Ok(())
        }

        fn idle(&mut self, frames: u64) -> Result<()> {
            self.frames += frames;
            Ok(())
        }

        fn checkpoint(&mut self, label: &str) -> Result<String> {
            let id = format!("cp-{}-{label}", self.checkpoints.len());
            self.checkpoints.push(id.clone());
            Ok(id)
        }
    }

    fn crystal_obs(map: &str, badges: u8) -> Observation {
        let mut o = overworld(vec![mon(155, [0x12, 0x34], 20)], 0);
        o.game_id = Game::Crystal.id().into();
        o.location = Some(Location {
            map_group: Some(24),
            map_id: 3,
            map: Some(map.into()),
            x: 5,
            y: 5,
        });
        o.player = Some(Player {
            name: "A".into(),
            trainer_id: 1,
            money: 1000,
            badges,
        });
        o.story = Some(Story::default());
        o.bag = Some(Bag {
            balls: Vec::new(),
            key_items: Vec::new(),
        });
        o
    }

    #[test]
    fn episode_recorder_builds_valid_proof_holds_shinies_and_flips_one_frame() {
        let mut rec = EpisodeRecorder::new();
        let o1 = crystal_obs("ROUTE_29", 0);
        assert_eq!(
            rec.observe_decision(&o1, Some("poke_balls"), false),
            StuckStatus::Progressing
        );

        let mut drv = StubSearch {
            frames: 50,
            checkpoints: Vec::new(),
            obs: o1.clone(),
        };
        // Non-shiny overworld observation holds nothing.
        assert!(
            rec.check_wild_shiny(&mut drv, "route_29", &o1, 2, 1000)
                .unwrap()
                .is_none()
        );

        // Wild shiny with zero balls holds checkpoint with zero presses.
        let mut shiny = mon(16, [0xaa, 0xaa], 10);
        shiny.shiny = Some(true);
        let shiny_obs = battle(&o1, shiny, &["FIGHT PKMN", "PACK RUN"]);
        let held = rec
            .check_wild_shiny(&mut drv, "route_29", &shiny_obs, 2, 1000)
            .unwrap()
            .expect("wild shiny must be held");
        assert_eq!(held.status, ShinyHoldStatus::HeldWithNoBalls);
        assert_eq!(held.frame, 50);
        assert_eq!(drv.frames, 50);

        // Record ordered milestones and verify RunProof validation.
        rec.record_milestone("poke_balls", 20, b"mem1", b"sram1", None)
            .unwrap();
        rec.record_milestone(
            "zephyr_badge",
            40,
            b"mem2",
            b"sram2",
            Some(BadgeSideSave {
                badge_count: 1,
                branch_session_id: "branch-1".into(),
                save_sha256: game::sha256(b"sram2"),
            }),
        )
        .unwrap();
        // Out-of-order milestone is refused.
        assert!(
            rec.record_milestone("late", 40, b"mem3", b"sram3", None)
                .is_err()
        );
        rec.stats_mut().layers = 2;

        let mut inputs = Inputs::default();
        inputs.push(0, 20);
        inputs.push(1, 10);
        inputs.push(0, 10);
        let start = game::blank_save();
        let proof = rec
            .build_run_proof(
                Game::Crystal,
                "test-engine",
                6,
                "bridge",
                0x80,
                &start,
                &inputs,
                Vec::new(),
                Some(Saved {
                    memory_sha256: game::sha256(b"mem2"),
                    sram_sha256: game::sha256(b"sram2"),
                }),
            )
            .unwrap();
        assert_eq!(proof.milestones.len(), 2);
        assert_eq!(proof.unverified_stats.layers, 2);

        // Flip exactly one frame between poke_balls (20) and zephyr_badge (40).
        let (flipped, flipped_frame) = flip_one_input_between(&inputs, 20, 40).unwrap();
        assert!((20..40).contains(&flipped_frame));
        assert_eq!(flipped.frames(), inputs.frames());
        assert_ne!(flipped.encode(), inputs.encode());

        // Flip exactly one encoded input run between poke_balls (20) and zephyr_badge (40).
        let (run_flipped, run_start, old_keys, new_keys) =
            flip_one_input_run_between(&inputs, 20, 40).unwrap();
        assert!((20..40).contains(&run_start));
        assert_eq!(old_keys, 1);
        assert_eq!(new_keys, 2);
        assert_eq!(run_flipped.frames(), inputs.frames());
        assert_ne!(run_flipped.encode(), inputs.encode());

        // Check non-empty bag observation still validates with zero regressions.
        let mut o2 = crystal_obs("VIOLET_CITY", 1);
        o2.bag = Some(Bag {
            balls: vec![ItemCount {
                item: crate::errand::POKE_BALL,
                count: 5,
            }],
            key_items: Vec::new(),
        });
        assert_eq!(
            rec.observe_decision(&o2, Some("zephyr"), false),
            StuckStatus::Progressing
        );
    }

    #[test]
    fn fanout_layer_persists_before_buttons_resumes_and_holds_shiny() {
        let dir = std::env::temp_dir().join(format!(
            "pokebrute-ep-fanout-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let plan_path = dir.join("fanout-plan.json");
        let fact = SafeFact::Badge {
            count: 2,
            name: "hive".into(),
        };
        let id_for = |idx: u32| format!("copy-{idx}");

        let make_cand = |idx: u32| {
            let mut obs = crystal_obs("AZALEA_GYM", 0x02);
            // Eggs carry hp == 0 and non-zero max_hp in Crystal; they must
            // never prevent a healed party from being comparable.
            let mut egg = mon(175, [0x01, 0x02], 0);
            egg.egg = true;
            egg.max_hp = 18;
            obs.party.as_mut().unwrap().push(egg);
            if idx == 1 {
                obs.party.as_mut().unwrap()[0].shiny = Some(true);
            }
            candidate_from_live_obs(
                id_for(idx),
                format!("orig-{}", if idx == 11 { 3 } else { idx % 3 }),
                Some("door".into()),
                format!("cp-{idx}"),
                2,
                fact.clone(),
                &obs,
                None,
                10_000 + u64::from(idx) * 100,
                true,
            )
        };

        // Phase 1: write initial plan with 4 copies completed before "crash".
        let partial_config = FanoutLayerConfig {
            copies: 4,
            workers: 2,
            seed: 7,
            wait_stride: 1,
            copy_budget: 50_000,
        };
        let first = run_fanout_layer(
            &plan_path,
            "ep1",
            2,
            fact.clone(),
            partial_config,
            id_for,
            |indices| {
                // Plan must already be durable on disk before any copy runs.
                assert!(plan_path.exists());
                let on_disk = read_layer_plan(&plan_path).unwrap();
                assert!(!on_disk.completed);
                Ok(indices.iter().copied().map(make_cand).collect())
            },
        )
        .unwrap();
        assert!(!first.resumed);
        assert_eq!(first.copies_played_now, 4);
        assert_eq!(first.held_count, 1);

        // Phase 2: resume for 12 total copies; copies 0..4 must be skipped.
        let full_config = FanoutLayerConfig {
            copies: 12,
            ..partial_config
        };
        let second = run_fanout_layer(
            &plan_path,
            "ep1",
            2,
            fact.clone(),
            full_config,
            id_for,
            |indices| {
                assert_eq!(indices, &[4, 5, 6, 7, 8, 9, 10, 11]);
                Ok(indices.iter().copied().map(make_cand).collect())
            },
        )
        .unwrap();
        assert!(second.resumed);
        assert_eq!(second.copies_played_now, 8);
        assert_eq!(second.passed_count, 12);
        assert_eq!(second.kept_count, 8);
        assert_eq!(second.held_count, 1);
        assert_eq!(second.plan.held_ids, vec!["copy-1"]);
        assert!(second.plan.kept_ids.iter().all(|id| id != "copy-1"));
        assert_eq!(second.action, LayerAction::Advance);
        assert!(second.plan.completed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
