//! Paired equal-frame contest harness for #145 following the #184 maths review:
//! eight paired contests, one champion per side, and the door-forking tree
//! must strictly win at least seven of eight.
//!
//! This test is `#[ignore]` because eight equal-frame multi-copy real-ROM
//! contests require hours of emulation and, per #184, should run after move
//! choice (#149) and per-starter training levels are fixed.
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    client::Client,
    fanout::{
        CONTEST_COUNT, CandidateStatus, PairedContest, RunCandidate, SafeFact, compare_final_order,
        judge_paired_contests,
    },
    observation::Observation,
    road::{Memory, Next, Run, Settings, Trip, Went},
    routine::{Driver, WorkerDriver},
    search::{CrystalStarter, SearchDriver},
    session, tree,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const HIVE_BADGE: u8 = 0x02;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-fanout-contest-{name}-{}",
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

fn candidate_from_obs(
    id: String,
    origin: &str,
    obs: &Observation,
    losses: u32,
    frames: u64,
    passed: bool,
) -> RunCandidate {
    let stat_score = obs
        .party
        .as_ref()
        .and_then(|party| party.first())
        .map_or(0, |lead| {
            i64::from(lead.level) * 100
                + i64::from(lead.hp)
                + i64::from(lead.dvs.attack)
                + i64::from(lead.dvs.defense)
                + i64::from(lead.dvs.speed)
                + i64::from(lead.dvs.special)
        });
    let rare_finds = u32::from(
        obs.party
            .as_ref()
            .is_some_and(|party| party.iter().any(|m| m.shiny == Some(true))),
    );
    RunCandidate {
        id,
        origin_run_id: origin.to_owned(),
        parent_id: None,
        checkpoint_id: "in-memory-contest".to_owned(),
        layer: 2,
        fact: SafeFact::Badge {
            count: 2,
            name: "hive".to_owned(),
        },
        healed: true,
        standing_still: true,
        passed,
        losses,
        rare_finds,
        player_marked: false,
        stat_score,
        next_gym_score: stat_score,
        frames,
        held_shiny_ids: Vec::new(),
        status: CandidateStatus::Active,
    }
}

fn has_hive_badge(obs: &Observation) -> bool {
    obs.player
        .as_ref()
        .is_some_and(|p| p.badges & HIVE_BADGE != 0)
}

fn loss_count(run: &Run<'_, WorkerDriver<'_>>) -> u32 {
    run.losses()
        .map_or(0, |l| l.faints + l.blackouts + l.lost_battles)
}

fn run_one_whole(
    root_session: &Path,
    starter: CrystalStarter,
    wait_frames: u64,
    id: String,
) -> (RunCandidate, u64) {
    let mut client = worker(root_session);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    if wait_frames > 0 {
        driver.idle(wait_frames).unwrap();
    }
    let mut run = Run::new(&mut driver);
    let mut trip = Trip::new(Settings::default()).on_hop(|_, hop| {
        if has_hive_badge(hop.observation) {
            Ok(Next::Stop)
        } else {
            Ok(Next::GoOn)
        }
    });
    let went = tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip).unwrap();
    drop(trip);
    let frames = run.frames();
    let losses = loss_count(&run);
    let obs = match went {
        Went::Arrived(o) | Went::Stopped(o) => o,
    };
    let passed = has_hive_badge(&obs);
    (
        candidate_from_obs(id, "whole", &obs, losses, frames, passed),
        frames,
    )
}

fn reach_bugsy_door(
    root_session: &Path,
    starter: CrystalStarter,
    wait_frames: u64,
) -> (String, Memory, u32, u64) {
    let mut client = worker(root_session);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    if wait_frames > 0 {
        driver.idle(wait_frames).unwrap();
    }
    let mut run = Run::new(&mut driver);
    let mut found = None;
    let mut trip = Trip::new(Settings::default()).on_hop(|_, hop| {
        let map = hop
            .observation
            .location
            .as_ref()
            .and_then(|l| l.map.as_deref());
        if map == Some("AZALEA_GYM") && !has_hive_badge(hop.observation) {
            found = Some(hop.memory.clone());
            Ok(Next::Stop)
        } else {
            Ok(Next::GoOn)
        }
    });
    let went = tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip).unwrap();
    assert!(
        matches!(went, Went::Stopped(_)),
        "expected stop at AZALEA_GYM before Bugsy"
    );
    drop(trip);
    let memory = found.expect("stopped inside AZALEA_GYM without memory");
    let door_losses = loss_count(&run);
    let frames = run.frames();
    let cp = run.checkpoint("bugsy door").unwrap();
    (cp, memory, door_losses, frames)
}

#[test]
#[ignore = "Requires the private Crystal ROM, built native bridge, and multi-hour budget (#145/#184)"]
fn eight_paired_equal_frame_contests_whole_vs_door_tree() {
    let budget: u64 = std::env::var("POKEBRUTE_CONTEST_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(2_000_000);
    let starter = CrystalStarter::Cyndaquil;
    let scratch = Scratch::new("crystal");
    let root_session = session::prepare(&crystal_rom(), None, &scratch.0).unwrap();
    let mut contests = Vec::with_capacity(CONTEST_COUNT);

    for contest_idx in 0..CONTEST_COUNT as u32 {
        let base_wait = u64::from(contest_idx) * 16;

        // Side A: whole runs within the equal frame budget.
        let mut whole_used = 0u64;
        let mut whole_best: Option<RunCandidate> = None;
        let mut whole_i = 0u64;
        loop {
            let (cand, used) = run_one_whole(
                &root_session,
                starter,
                base_wait + whole_i,
                format!("c{contest_idx}-whole-{whole_i}"),
            );
            if whole_used.saturating_add(used) > budget {
                break;
            }
            whole_used = whole_used.saturating_add(used);
            whole_best = match whole_best {
                None => Some(cand),
                Some(best)
                    if (!cand.passed)
                        .cmp(&(!best.passed))
                        .then_with(|| compare_final_order(&cand, &best))
                        .is_lt() =>
                {
                    Some(cand)
                }
                Some(best) => Some(best),
            };
            whole_i += 1;
        }
        let whole_champion = whole_best.expect("contest budget must allow at least one whole run");

        // Side B: one run to AZALEA_GYM door, then forked copies within the
        // exact same frame budget.
        let (door_cp, door_mem, door_losses, door_frames) =
            reach_bugsy_door(&root_session, starter, base_wait);
        let mut tree_used = door_frames;
        assert!(
            tree_used <= budget,
            "contest budget {budget} too small to reach AZALEA_GYM door ({tree_used})"
        );
        let branch_dir = scratch.0.join(format!("tree-{contest_idx}"));
        fs::create_dir_all(&branch_dir).unwrap();
        let (branch_session, copy_cp) =
            session::branch(&root_session, &door_cp, &branch_dir).unwrap();
        let mut client = worker(&branch_session);
        let mut driver = WorkerDriver::start(&mut client).unwrap();
        let mut tree_best: Option<RunCandidate> = None;
        let mut copy_i = 0u64;
        loop {
            driver.restore(&copy_cp).unwrap();
            let start_frame = driver.frames();
            if copy_i > 0 {
                driver.idle(copy_i).unwrap();
            }
            let mut run = Run::new(&mut driver);
            let mut trip = Trip::resume(Settings::default(), door_mem.clone()).on_hop(|_, hop| {
                if has_hive_badge(hop.observation) {
                    Ok(Next::Stop)
                } else {
                    Ok(Next::GoOn)
                }
            });
            let went = tree::learn_headbutt_with(&mut run, &mut trip).unwrap();
            drop(trip);
            let used = run.frames().saturating_sub(start_frame);
            if tree_used.saturating_add(used) > budget {
                break;
            }
            tree_used = tree_used.saturating_add(used);
            let losses = door_losses.saturating_add(loss_count(&run));
            let obs = match went {
                Went::Arrived(o) | Went::Stopped(o) => o,
            };
            let cand = candidate_from_obs(
                format!("c{contest_idx}-tree-{copy_i}"),
                "tree",
                &obs,
                losses,
                door_frames.saturating_add(used),
                has_hive_badge(&obs),
            );
            tree_best = match tree_best {
                None => Some(cand),
                Some(best)
                    if (!cand.passed)
                        .cmp(&(!best.passed))
                        .then_with(|| compare_final_order(&cand, &best))
                        .is_lt() =>
                {
                    Some(cand)
                }
                Some(best) => Some(best),
            };
            copy_i += 1;
        }
        let tree_champion =
            tree_best.expect("contest budget must allow at least one forked door copy");

        contests.push(PairedContest {
            contest_index: contest_idx,
            equal_frame_budget: budget,
            whole_frames_used: whole_used,
            tree_frames_used: tree_used,
            whole_champion,
            tree_champion,
        });
    }

    let summary = judge_paired_contests(&contests).unwrap();
    println!("paired contest summary: {summary:?}");
}
