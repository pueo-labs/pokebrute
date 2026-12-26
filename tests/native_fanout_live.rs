//! Real-ROM live fan-out layer runner with crash resume and matched-budget
//! paired comparison (#145, #146).
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    client::Client,
    episode::{FanoutLayerConfig, candidate_from_live_obs, run_fanout_layer},
    fanout::{LayerAction, RunCandidate, SafeFact, compare_final_order, read_layer_plan},
    game::methods,
    observation::{Observation, Scene},
    protocol::Segment,
    road::{Memory, Next, Run, Settings, Trip, Went},
    routine::{A, B, Driver, UP, WorkerDriver},
    search::{CrystalStarter, SearchDriver},
    session, tree, walk,
    world::{Capabilities, MapKey, WorldGraph},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Instant,
};

const HIVE_BADGE: u8 = 0x02;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-fanout-live-{name}-{}",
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

fn worker(session_dir: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session_dir, &native_backend()).unwrap()
}

fn has_hive(obs: &Observation) -> bool {
    obs.player
        .as_ref()
        .is_some_and(|p| p.badges & HIVE_BADGE != 0)
}

fn is_full_hp(obs: &Observation) -> bool {
    obs.party
        .as_ref()
        .is_some_and(|p| p.iter().any(|m| !m.egg) && p.iter().all(|m| m.egg || m.hp == m.max_hp))
}

/// Walk from inside `AZALEA_GYM` (after earning Hive Badge) to
/// `AZALEA_POKECENTER_1F` via `WorldGraph` and heal to full HP so candidates
/// are compared healed and standing still in the overworld (#146).
fn heal_in_azalea(driver: &mut impl Driver, graph: &WorldGraph, obs: Observation) -> Observation {
    if obs.scene == Scene::Overworld && is_full_hp(&obs) {
        return obs;
    }
    let center = MapKey::from(methods::map_key("AZALEA_POKECENTER_1F").unwrap());
    let mut cur = obs;
    if cur.scene != Scene::Overworld {
        for _ in 0..80 {
            cur = driver
                .run(&[
                    Segment {
                        keys: u16::from(B),
                        frames: 4,
                    },
                    Segment {
                        keys: 0,
                        frames: 12,
                    },
                ])
                .unwrap();
            if cur.scene == Scene::Overworld {
                break;
            }
        }
    }
    if is_full_hp(&cur) && cur.scene == Scene::Overworld {
        return cur;
    }
    let at_center = graph
        .follow_route(driver, center, &Capabilities::none(), &[], 8)
        .unwrap();
    assert_eq!(
        at_center.location.as_ref().and_then(|l| l.map.as_deref()),
        Some("AZALEA_POKECENTER_1F")
    );
    let _ = walk::walk(
        driver,
        center.to_walk_key(),
        walk::Goal::Tile(3, 3),
        &[],
        60_000,
    )
    .unwrap();
    walk::tap(driver, UP).unwrap();
    let mut cur = driver
        .run(&[
            Segment {
                keys: u16::from(A),
                frames: 4,
            },
            Segment {
                keys: 0,
                frames: 16,
            },
        ])
        .unwrap();
    for _ in 0..120 {
        if cur.scene == Scene::Overworld && is_full_hp(&cur) {
            return cur;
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
        cur = driver
            .run(&[
                Segment {
                    keys: u16::from(key),
                    frames: 4,
                },
                Segment {
                    keys: 0,
                    frames: 20,
                },
            ])
            .unwrap();
    }
    cur
}

fn reach_azalea_door(
    root_session: &Path,
    starter: CrystalStarter,
    wait_frames: u64,
) -> (String, Memory, u64) {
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
        if map == Some("AZALEA_GYM") && !has_hive(hop.observation) {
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
    let memory = found.expect("stopped inside AZALEA_GYM without road memory");
    let frames = run.frames();
    let cp = run.checkpoint("azalea-door").unwrap();
    (cp, memory, frames)
}

struct AzaleaDoor<'a> {
    session: &'a Path,
    cp: &'a str,
    mem: &'a Memory,
    frames: u64,
    graph: &'a WorldGraph,
    fact: &'a SafeFact,
}

fn run_batch_copies(
    door: &AzaleaDoor<'_>,
    branches_root: &Path,
    pending: &[u32],
    workers: usize,
) -> Vec<RunCandidate> {
    let next_pos = AtomicUsize::new(0);
    let results: Mutex<Vec<RunCandidate>> = Mutex::new(Vec::with_capacity(pending.len()));
    let worker_count = workers.min(pending.len()).max(1);
    thread::scope(|scope| {
        for w in 0..worker_count {
            let next_pos = &next_pos;
            let results = &results;
            scope.spawn(move || {
                let wdir = branches_root.join(format!("w{w}"));
                fs::create_dir_all(&wdir).unwrap();
                let (branch_dir, copy_cp) = session::branch(door.session, door.cp, &wdir).unwrap();
                let mut client = worker(&branch_dir);
                let mut driver = WorkerDriver::start(&mut client).unwrap();
                loop {
                    let pos = next_pos.fetch_add(1, Ordering::Relaxed);
                    let Some(&copy_idx) = pending.get(pos) else {
                        break;
                    };
                    driver.restore(&copy_cp).unwrap();
                    if copy_idx > 0 {
                        driver.idle(u64::from(copy_idx)).unwrap();
                    }
                    let start_f = driver.frames();
                    let mut run = Run::new(&mut driver);
                    let mut trip =
                        Trip::resume(Settings::default(), door.mem.clone()).on_hop(|_, hop| {
                            if has_hive(hop.observation) {
                                Ok(Next::Stop)
                            } else {
                                Ok(Next::GoOn)
                            }
                        });
                    let went = tree::learn_headbutt_with(&mut run, &mut trip).unwrap();
                    drop(trip);
                    let obs = match went {
                        Went::Arrived(o) | Went::Stopped(o) => o,
                    };
                    let passed = has_hive(&obs);
                    let healed_obs = if passed {
                        heal_in_azalea(&mut run, door.graph, obs)
                    } else {
                        obs
                    };
                    let used = run.frames().saturating_sub(start_f);
                    let cp = run.checkpoint(&format!("copy-{copy_idx}")).unwrap();
                    let cand = candidate_from_live_obs(
                        format!("azalea-copy-{copy_idx}"),
                        "cyndaquil".to_owned(),
                        Some(door.cp.to_owned()),
                        cp,
                        2,
                        door.fact.clone(),
                        &healed_obs,
                        run.losses(),
                        door.frames.saturating_add(used),
                        passed,
                    );
                    println!(
                        "FANOUT_COPY idx={copy_idx} passed={passed} healed={} still={} losses={} stats={} frames={} party={:?}",
                        cand.healed,
                        cand.standing_still,
                        cand.losses,
                        cand.stat_score,
                        cand.frames,
                        healed_obs.party.as_ref().map(|p| p
                            .iter()
                            .map(|m| (m.species_index, m.egg, m.hp, m.max_hp))
                            .collect::<Vec<_>>())
                    );
                    results.lock().unwrap().push(cand);
                }
            });
        }
    });
    results.into_inner().unwrap()
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge"]
fn live_azalea_fanout_layer_mixed_slots_and_crash_resume() {
    let started = Instant::now();
    let scratch = Scratch::new("layer");
    let rom_path = crystal_rom();
    let rom = fs::read(&rom_path).unwrap();
    let graph = WorldGraph::from_crystal_rom(&rom).unwrap();
    let door_session = session::prepare(&rom_path, None, &scratch.0).unwrap();
    let (door_cp, door_mem, door_frames) =
        reach_azalea_door(&door_session, CrystalStarter::Cyndaquil, 0);
    println!(
        "FANOUT_DOOR frame={door_frames} elapsed={:.1}s",
        started.elapsed().as_secs_f64()
    );

    let plan_path = scratch.0.join("fanout-plan.json");
    let branches_1 = scratch.0.join("b1");
    let branches_2 = scratch.0.join("b2");
    fs::create_dir_all(&branches_1).unwrap();
    fs::create_dir_all(&branches_2).unwrap();
    let fact = SafeFact::Badge {
        count: 2,
        name: "hive".into(),
    };
    let door = AzaleaDoor {
        session: &door_session,
        cp: &door_cp,
        mem: &door_mem,
        frames: door_frames,
        graph: &graph,
        fact: &fact,
    };
    let id_for = |idx: u32| format!("azalea-copy-{idx}");

    // Phase 1: run 4 copies out of 12, simulating a crash/interruption after 4.
    let first = run_fanout_layer(
        &plan_path,
        "live-ep1-azalea",
        2,
        fact.clone(),
        FanoutLayerConfig {
            copies: 4,
            workers: 2,
            seed: 42,
            wait_stride: 1,
            copy_budget: 600_000,
        },
        id_for,
        |pending| {
            let on_disk = read_layer_plan(&plan_path).unwrap();
            assert!(!on_disk.completed, "plan must be persisted before buttons");
            Ok(run_batch_copies(&door, &branches_1, pending, 2))
        },
    )
    .unwrap();
    assert!(!first.resumed);
    assert_eq!(first.copies_played_now, 4);

    // Phase 2: resume from fanout-plan.json for 12 total copies; copies 0..4
    // must be skipped without losing them.
    let second = run_fanout_layer(
        &plan_path,
        "live-ep1-azalea",
        2,
        fact.clone(),
        FanoutLayerConfig {
            copies: 12,
            workers: 4,
            seed: 42,
            wait_stride: 1,
            copy_budget: 600_000,
        },
        id_for,
        |pending| {
            assert_eq!(pending, &[4, 5, 6, 7, 8, 9, 10, 11]);
            Ok(run_batch_copies(&door, &branches_2, pending, 4))
        },
    )
    .unwrap();

    assert!(second.resumed);
    assert_eq!(second.copies_played_now, 8);
    assert_eq!(second.plan.candidates.len(), 12);
    assert!(second.passed_count >= 4);
    // All 12 copies come from one starting run (cyndaquil), so the
    // OtherStartingRun slot remains honestly unfilled (7 of 8 slots).
    assert!(
        (7..=8).contains(&second.kept_count),
        "expected 7 or 8 kept slots, got {}",
        second.kept_count
    );
    assert_eq!(second.action, LayerAction::Advance);
    assert!(second.plan.completed);
    assert!(
        second
            .plan
            .kept_ids
            .iter()
            .all(|id| !second.plan.held_ids.contains(id))
    );
    assert!(second.plan.dropped_ids.iter().all(|id| {
        second
            .plan
            .candidates
            .iter()
            .any(|c| &c.id == id && !c.checkpoint_id.is_empty())
    }));
    println!(
        "FANOUT_LAYER_OK resumed={} passed={} kept={} held={} dropped={} action={:?} elapsed={:.1}s",
        second.resumed,
        second.passed_count,
        second.kept_count,
        second.held_count,
        second.plan.dropped_ids.len(),
        second.action,
        started.elapsed().as_secs_f64()
    );
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge"]
fn matched_budget_paired_comparison_whole_vs_door_tree() {
    let started = Instant::now();
    let scratch = Scratch::new("paired");
    let root_session = session::prepare(&crystal_rom(), None, &scratch.0).unwrap();
    let fact = SafeFact::Badge {
        count: 2,
        name: "hive".into(),
    };

    // Side A: 2 whole runs from blank cartridge through Hive Badge.
    let mut whole_used = 0u64;
    let mut whole_clean = 0usize;
    let mut whole_best: Option<RunCandidate> = None;
    for idx in 0..2u64 {
        let mut client = worker(&root_session);
        let mut driver = WorkerDriver::start(&mut client).unwrap();
        if idx > 0 {
            driver.idle(idx * 16).unwrap();
        }
        let mut run = Run::new(&mut driver);
        let mut trip = Trip::new(Settings::default()).on_hop(|_, hop| {
            if has_hive(hop.observation) {
                Ok(Next::Stop)
            } else {
                Ok(Next::GoOn)
            }
        });
        let went = tree::reach_ilex_forest_with_headbutt_with(
            &mut run,
            CrystalStarter::Cyndaquil,
            &mut trip,
        )
        .unwrap();
        drop(trip);
        let used = run.frames();
        let obs = match went {
            Went::Arrived(o) | Went::Stopped(o) => o,
        };
        let passed = has_hive(&obs);
        let cand = candidate_from_live_obs(
            format!("whole-{idx}"),
            "whole".into(),
            None,
            format!("whole-cp-{idx}"),
            2,
            fact.clone(),
            &obs,
            run.losses(),
            used,
            passed,
        );
        if passed && cand.losses == 0 {
            whole_clean += 1;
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
    }
    let whole_champ = whole_best.unwrap();

    // Side B: 1 run to AZALEA_GYM door, then forked copies fitting strictly
    // inside whole_used frames.
    let (door_cp, door_mem, door_frames) =
        reach_azalea_door(&root_session, CrystalStarter::Cyndaquil, 0);
    let mut tree_used = door_frames;
    let mut tree_copies = 0usize;
    let mut tree_clean = 0usize;
    let mut tree_best: Option<RunCandidate> = None;
    let branch_root = scratch.0.join("tree-branch");
    fs::create_dir_all(&branch_root).unwrap();
    let (branch_dir, copy_cp) = session::branch(&root_session, &door_cp, &branch_root).unwrap();
    let mut client = worker(&branch_dir);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    for copy_idx in 0..32u64 {
        driver.restore(&copy_cp).unwrap();
        let start_f = driver.frames();
        if copy_idx > 0 {
            driver.idle(copy_idx).unwrap();
        }
        let mut run = Run::new(&mut driver);
        let mut trip = Trip::resume(Settings::default(), door_mem.clone()).on_hop(|_, hop| {
            if has_hive(hop.observation) {
                Ok(Next::Stop)
            } else {
                Ok(Next::GoOn)
            }
        });
        let went = tree::learn_headbutt_with(&mut run, &mut trip).unwrap();
        drop(trip);
        let used = run.frames().saturating_sub(start_f);
        if tree_used.saturating_add(used) > whole_used {
            break;
        }
        tree_used = tree_used.saturating_add(used);
        tree_copies += 1;
        let obs = match went {
            Went::Arrived(o) | Went::Stopped(o) => o,
        };
        let passed = has_hive(&obs);
        let cand = candidate_from_live_obs(
            format!("tree-{copy_idx}"),
            "tree".into(),
            Some(door_cp.clone()),
            format!("tree-cp-{copy_idx}"),
            2,
            fact.clone(),
            &obs,
            run.losses(),
            door_frames.saturating_add(used),
            passed,
        );
        if passed && cand.losses == 0 {
            tree_clean += 1;
        }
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
    }
    let tree_champ = tree_best.expect("budget must allow at least 1 forked copy");
    let order = (!tree_champ.passed)
        .cmp(&(!whole_champ.passed))
        .then_with(|| compare_final_order(&tree_champ, &whole_champ));
    let winner = match order {
        std::cmp::Ordering::Less => "tree",
        std::cmp::Ordering::Greater => "whole",
        std::cmp::Ordering::Equal => "tie",
    };

    println!(
        "PAIRED_145 whole_runs=2 whole_clean={whole_clean} whole_frames={whole_used} tree_door_frames={door_frames} tree_copies={tree_copies} tree_clean={tree_clean} tree_frames={tree_used} winner={winner} elapsed={:.1}s",
        started.elapsed().as_secs_f64()
    );
    println!(
        "PAIRED_145_CHAMPS whole=(losses={} stats={} frames={}) tree=(losses={} stats={} frames={})",
        whole_champ.losses,
        whole_champ.stat_score,
        whole_champ.frames,
        tree_champ.losses,
        tree_champ.stat_score,
        tree_champ.frames
    );
}
