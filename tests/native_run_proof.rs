//! Real-ROM Episode 1 multi-milestone proof, middle-input tamper test, and
//! real-observation skill refusal sweep (#147, #148, #150, #140, #141).
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    episode::{EpisodeRecorder, flip_one_input_run_between},
    game::{Game, Platform},
    proof::{Machine, Saved},
    protocol::{Command, Segment},
    road::{Run, Settings},
    routine::{Driver, WorkerDriver},
    run_proof::{BadgeSideSave, replay_run, verify_run},
    search::CrystalStarter,
    session::{self, checkpoint},
    skill::{
        Gym, Milestone, Skill, SkillContext, SkillOutcome, evaluate_preconditions, inspect_skills,
        run_skill_in_run,
    },
    stuck::StuckStatus,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

const REPLAY_CHUNK_FRAMES: usize = 600;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-run-proof-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn native_backend() -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(directory)
                .join(format!(
                    "{}pokebrute_runtime{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ))
        })
}

fn crystal_rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
}

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

fn read_checkpoint_artifacts(session_dir: &Path, cp_id: &str) -> Result<(Vec<u8>, u8)> {
    let cp_dir = session_dir.join("checkpoints").join(cp_id);
    let sram = fs::read(cp_dir.join("save.sav"))?;
    let state = fs::read(cp_dir.join("state.bin"))?;
    let (_, model) = checkpoint::state_header(Platform::GameBoy, &state)?;
    Ok((sram, model))
}

fn segments_from_keys(keys: &[u8]) -> Vec<Segment> {
    let mut segments = Vec::new();
    for &key in keys {
        match segments.last_mut() {
            Some(Segment {
                keys: prev,
                frames: count,
            }) if *prev == u16::from(key) && *count < u16::MAX => {
                *count += 1;
            }
            _ => segments.push(Segment {
                keys: u16::from(key),
                frames: 1,
            }),
        }
    }
    segments
}

/// Replays exact frame inputs through an isolated headless worker in bounded
/// chunks so the per-request watchdog never fires under shared host load.
struct WorkerMachine {
    client: Client,
    session_dir: PathBuf,
    epoch: u64,
    last_memory: Vec<u8>,
    checkpoints: usize,
}

impl WorkerMachine {
    fn open(session_dir: PathBuf) -> Result<Self> {
        let mut client = worker(&session_dir);
        let reply = client.request(Command::Control {
            owner: Owner::Agent,
        })?;
        if let Some(err) = reply.header.error {
            return Err(err.into());
        }
        Ok(Self {
            client,
            session_dir,
            epoch: reply.header.epoch,
            last_memory: Vec::new(),
            checkpoints: 0,
        })
    }

    fn take_checkpoint(&mut self) -> Result<(Vec<u8>, u8)> {
        self.checkpoints += 1;
        let label = format!("replay-cp-{}", self.checkpoints);
        let reply = self.client.request(Command::Checkpoint {
            label,
            epoch: self.epoch,
            owner: Owner::Agent,
        })?;
        if let Some(err) = reply.header.error.or(reply.header.save_error) {
            return Err(err.into());
        }
        let cp_id = reply
            .header
            .checkpoint
            .ok_or("Replay checkpoint reply lacked an identifier")?;
        read_checkpoint_artifacts(&self.session_dir, &cp_id)
    }
}

impl Machine for WorkerMachine {
    fn run(&mut self, keys: &[u8]) -> Result<()> {
        let mut offset = 0usize;
        while offset < keys.len() {
            let remaining = keys.len() - offset;
            // Ensure the final observed chunk has at least 2 frames when
            // possible so Worker::run always returns both consecutive samples.
            let chunk_len =
                if remaining > REPLAY_CHUNK_FRAMES && remaining - REPLAY_CHUNK_FRAMES == 1 {
                    REPLAY_CHUNK_FRAMES - 1
                } else {
                    remaining.min(REPLAY_CHUNK_FRAMES)
                };
            let is_last = offset + chunk_len == keys.len();
            let slice = &keys[offset..offset + chunk_len];
            let segments = segments_from_keys(slice);
            let reply = self.client.request(Command::Run {
                segments,
                epoch: self.epoch,
                owner: Owner::Agent,
                video: false,
                observe: is_last,
            })?;
            if let Some(err) = reply.header.error {
                return Err(err.into());
            }
            if is_last && !reply.memory.is_empty() {
                let half = reply.memory.len() / 2;
                self.last_memory = reply.memory[half..].to_vec();
            }
            offset += chunk_len;
        }
        Ok(())
    }

    fn memory(&mut self) -> Result<Vec<u8>> {
        if self.last_memory.is_empty() {
            return Err("WorkerMachine has no captured memory snapshot".into());
        }
        Ok(self.last_memory.clone())
    }

    fn sram(&mut self) -> Result<Vec<u8>> {
        Ok(self.take_checkpoint()?.0)
    }

    fn model(&mut self) -> Result<u8> {
        Ok(self.take_checkpoint()?.1)
    }
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn crystal_episode1_run_proof_middle_flip_and_refusal_sweep() {
    let started = Instant::now();
    let scratch = Scratch::new("ep1");
    let rec_root = scratch.0.join("rec");
    let replay_root = scratch.0.join("replay");
    let tamper_root = scratch.0.join("tamper");
    let branches_dir = scratch.0.join("branches");
    for dir in [&rec_root, &replay_root, &tamper_root, &branches_dir] {
        fs::create_dir_all(dir).unwrap();
    }
    let rec_session = session::prepare(&crystal_rom(), None, &rec_root).unwrap();
    let start_save = fs::read(rec_session.join("working.sav")).unwrap();

    let mut recorder_client = worker(&rec_session);
    let mut base_driver = WorkerDriver::start(&mut recorder_client).unwrap();
    let mut run = Run::new(&mut base_driver);
    let mut episode = EpisodeRecorder::new();
    let mut ctx = SkillContext::with_settings(Settings::default(), CrystalStarter::Cyndaquil);
    ctx.search_driver_available = true;
    let mut model_byte = 0u8;
    let mut final_mem = Vec::new();
    let mut final_sram = Vec::new();
    let mut milestone_frames = Vec::new();
    let mut recorded_inputs = pokebrute::proof::Inputs::default();

    for (name, milestone, badge_count) in [
        ("poke_balls", Milestone::PokeBalls, None),
        ("zephyr_badge", Milestone::ZephyrBadge, Some(1u8)),
        ("old_rod_ready", Milestone::OldRodReady, None),
        ("hive_badge", Milestone::HiveBadge, Some(2u8)),
        ("tm_headbutt", Milestone::TmHeadbutt, None),
    ] {
        let skill = Skill::StoryTo {
            milestone,
            starter: CrystalStarter::Cyndaquil,
        };
        let report = run_skill_in_run(&mut run, &skill, &[], 1_800_000, &mut ctx);
        assert_eq!(
            report.outcome,
            SkillOutcome::Done,
            "milestone {name} failed: {report:#?}"
        );
        assert!(
            report.verification.as_ref().is_some_and(|v| v.verified),
            "milestone {name} was not freshly verified"
        );
        let obs = run.run(&[Segment { keys: 0, frames: 2 }]).unwrap();
        let frame = run.frames();
        let sampled = run.sampled();
        assert!(!sampled.is_empty(), "empty sample at milestone {name}");
        let mem = sampled.to_vec();
        let kept = run
            .keep(name, &start_save, ctx.settings, &ctx.memory)
            .unwrap();
        let cp_id = kept.notes.checkpoint;
        recorded_inputs = kept.way.inputs;
        let (sram, model) = read_checkpoint_artifacts(&rec_session, &cp_id).unwrap();
        model_byte = model;

        let badge_side_save = badge_count.map(|count| {
            let (branch_dir, _) = session::branch(&rec_session, &cp_id, &branches_dir).unwrap();
            let branch_session_id = branch_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("branch")
                .to_owned();
            BadgeSideSave {
                badge_count: count,
                branch_session_id,
                save_sha256: pokebrute::game::sha256(&sram),
            }
        });

        assert!(
            episode
                .check_wild_shiny(&mut run, name, &obs, 2, 2_000)
                .unwrap()
                .is_none(),
            "non-shiny real observation at {name} triggered shiny hold"
        );
        assert_eq!(
            episode.observe_decision(&obs, Some(name), false),
            StuckStatus::Progressing,
            "milestone {name} did not advance real progress fingerprint"
        );
        episode
            .record_milestone(name, frame, &mem, &sram, badge_side_save)
            .unwrap();
        episode.stats_mut().layers += 1;
        milestone_frames.push((name, frame));
        println!(
            "recorded milestone={name} frame={frame} losses={:?} elapsed={:.1}s",
            report.losses_observed,
            started.elapsed().as_secs_f64()
        );

        // Side-copy refusal sweep on real Crystal observations (#140/#141):
        // branch at this milestone checkpoint so the main proof timeline stays
        // untouched; verify every offered skill passes preconditions and every
        // illegal skill refuses cleanly after at most the 2-frame zero-key
        // fresh observation sample.
        let mut sweep_ctx = ctx.clone();
        sweep_ctx.losses = run.losses().cloned();
        let menu = inspect_skills(&obs, &sweep_ctx, Some(Milestone::TmHeadbutt));
        for offered in &menu.offered {
            let checks = evaluate_preconditions(&offered.skill, &offered.targets, &obs, &sweep_ctx);
            assert!(
                checks.iter().all(|c| c.passed),
                "offered skill {:?} failed preconditions at {name}: {checks:?}",
                offered.skill
            );
        }
        let sweep_root = branches_dir.join(format!("sweep-{name}"));
        fs::create_dir_all(&sweep_root).unwrap();
        let (sweep_session, sweep_cp) = session::branch(&rec_session, &cp_id, &sweep_root).unwrap();
        let mut sweep_client = worker(&sweep_session);
        let mut sweep_driver = WorkerDriver::start(&mut sweep_client).unwrap();
        let mut sweep_run = Run::new(&mut sweep_driver);
        let illegal_skills = [
            Skill::Catch,
            Skill::AnswerMove { move_id: 52 },
            Skill::FindStarter {
                starter: CrystalStarter::Cyndaquil,
            },
            Skill::BeatGym { gym: Gym::Azalea },
        ];
        for illegal in &illegal_skills {
            pokebrute::search::SearchDriver::restore(&mut sweep_run, &sweep_cp).unwrap();
            let before = sweep_run.frames();
            let refused = run_skill_in_run(&mut sweep_run, illegal, &[], 5_000, &mut sweep_ctx);
            let spent = sweep_run.frames().saturating_sub(before);
            assert!(
                matches!(
                    refused.outcome,
                    SkillOutcome::Blocked(_) | SkillOutcome::AlreadyDone
                ),
                "illegal skill {illegal:?} at {name} was not refused: {refused:#?}"
            );
            assert!(
                spent <= 2,
                "refused skill {illegal:?} at {name} spent {spent} frames (expected <= 2 zero-key sample)"
            );
            println!(
                "refusal check ok milestone={name} skill={:?} outcome={:?} frames_spent={spent}",
                illegal.name(),
                refused.outcome
            );
        }

        final_mem = mem;
        final_sram = sram;
    }

    drop(run);
    assert_eq!(
        recorded_inputs.frames(),
        milestone_frames.last().unwrap().1,
        "recorded input length must match final milestone frame"
    );
    episode.stats_mut().wall_ms = started.elapsed().as_millis() as u64;

    let proof = episode
        .build_run_proof(
            Game::Crystal,
            "mgba-native-bridge",
            6,
            "live-test",
            model_byte,
            &start_save,
            &recorded_inputs,
            Vec::new(),
            Some(Saved {
                memory_sha256: pokebrute::game::sha256(&final_mem),
                sram_sha256: pokebrute::game::sha256(&final_sram),
            }),
        )
        .unwrap();
    let encoded = serde_json::to_vec(&proof).unwrap();
    let parsed = pokebrute::run_proof::RunProof::read(&encoded).unwrap();
    assert_eq!(parsed, proof);
    assert_eq!(parsed.milestones.len(), 5);
    assert!(parsed.milestones[1].badge_side_save.is_some());
    assert!(parsed.milestones[3].badge_side_save.is_some());

    // Replay the unmodified run from power-on and verify every milestone passes.
    let replay_session = session::prepare(&crystal_rom(), None, &replay_root).unwrap();
    let mut replay_machine = WorkerMachine::open(replay_session).unwrap();
    let replayed = replay_run(
        &mut replay_machine,
        &parsed.schedule().unwrap(),
        &parsed.milestones,
        &parsed.finds,
    )
    .unwrap();
    let verified = verify_run(&parsed, Game::Crystal, &start_save, &replayed);
    assert!(verified.ok, "valid Crystal run proof failed: {verified:#?}");
    assert!(verified.first_failed_milestone.is_none());
    println!(
        "verified all {} real Crystal milestones ({} frames) elapsed={:.1}s",
        parsed.milestones.len(),
        parsed.frames,
        started.elapsed().as_secs_f64()
    );

    // Flip ONE input run between poke_balls and zephyr_badge and confirm
    // verify_run fails and names zephyr_badge as the exact first failing
    // milestone (#147).
    let (flipped_inputs, flipped_frame, old_keys, new_keys) = flip_one_input_run_between(
        &recorded_inputs,
        milestone_frames[0].1,
        milestone_frames[1].1,
    )
    .unwrap();
    let mut tampered = parsed.clone();
    tampered.inputs = flipped_inputs.encode();
    tampered.validate().unwrap();
    let bad_session = session::prepare(&crystal_rom(), None, &tamper_root).unwrap();
    let mut bad_machine = WorkerMachine::open(bad_session).unwrap();
    let bad_replay = replay_run(
        &mut bad_machine,
        &tampered.schedule().unwrap(),
        &tampered.milestones,
        &tampered.finds,
    )
    .unwrap();
    let failed = verify_run(&tampered, Game::Crystal, &start_save, &bad_replay);
    assert!(
        !failed.ok,
        "flipping run at frame {flipped_frame} ({old_keys}->{new_keys}) unexpectedly still passed all milestones"
    );
    let first = failed
        .first_failed_milestone
        .expect("tampered run must name the exact first failing milestone");
    assert_eq!(
        first.index, 1,
        "expected zephyr_badge (index 1), got {first:?}"
    );
    assert_eq!(first.name, "zephyr_badge");
    assert_eq!(first.frame, milestone_frames[1].1);
    println!(
        "tamper check passed: flipped frame={flipped_frame} ({old_keys}->{new_keys}), first_failed={}@{} (index {}), total_failed={} elapsed={:.1}s",
        first.name,
        first.frame,
        first.index,
        failed.failed_milestones.len(),
        started.elapsed().as_secs_f64()
    );
}
