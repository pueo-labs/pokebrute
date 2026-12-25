//! Measures real Crystal 1.1 runs from a blank cartridge to Headbutt across
//! all three starters (5 runs each = 15 runs total) with fixed waits chosen in
//! advance. Reports exact frames, blackouts, lost battles, faints, and every
//! blackout event per run.
//!
//! Needs the private Crystal 1.1 ROM (at `.local/fixtures/crystal/crystal.gbc`
//! or `POKEBRUTE_CRYSTAL_ROM`) and the built native bridge (`POKEBRUTE_BACKEND`
//! or `build/native`).

use pokebrute::{
    client::Client,
    game::Game,
    road::{LossKind, Run, Trip, Went},
    routine::{Driver, WorkerDriver},
    search::{CrystalStarter, SearchDriver},
    session, tree,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

const STARTERS: [CrystalStarter; 3] = [
    CrystalStarter::Chikorita,
    CrystalStarter::Cyndaquil,
    CrystalStarter::Totodile,
];
const RUNS_PER_STARTER: usize = 5;
const WAIT_STRIDE: u64 = 17;

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-blackouts-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn crystal_rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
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

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

#[derive(Debug)]
struct RunRow {
    starter: CrystalStarter,
    index: usize,
    wait: u64,
    ok: bool,
    shiny_stop: bool,
    err: Option<String>,
    frames: u64,
    faints: u32,
    lost_battles: u32,
    blackouts: u32,
    blackout_maps: Vec<String>,
}

fn run_one(root: &Path, starter: CrystalStarter, index: usize) -> RunRow {
    let wait = (index as u64 + 1) * WAIT_STRIDE;
    let work = root.join(format!("{starter:?}-{index}"));
    fs::create_dir(&work).unwrap();
    let session = session::prepare(&crystal_rom(), None, &work).unwrap();
    let mut client = worker(&session);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    assert_eq!(driver.game, Game::Crystal);
    let mut run = Run::new(&mut driver);
    run.idle(wait).unwrap();
    let mut trip = Trip::default();
    let result = tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip);
    let frames = run.frames();
    let losses = run.losses().cloned().unwrap_or_default();
    let blackout_maps: Vec<String> = losses
        .log
        .iter()
        .filter(|loss| loss.what == LossKind::Blackout)
        .map(|loss| loss.map.clone().unwrap_or_else(|| "?".into()))
        .collect();
    let (ok, shiny_stop, err) = match result {
        Ok(Went::Arrived(_)) => (true, false, None),
        Ok(Went::Stopped(_)) => (false, false, Some("stopped unexpectedly".into())),
        Err(error) => {
            let message = error.to_string();
            let shiny = message.starts_with("A shiny wild Pokemon appeared");
            (false, shiny, Some(message))
        }
    };
    let _ = fs::remove_dir_all(&work);
    RunRow {
        starter,
        index,
        wait,
        ok,
        shiny_stop,
        err,
        frames,
        faints: losses.faints,
        lost_battles: losses.lost_battles,
        blackouts: losses.blackouts,
        blackout_maps,
    }
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge"]
fn headbutt_blackouts_and_frames_across_all_starters() {
    let scratch = Scratch::new("15runs");
    let jobs: Vec<(CrystalStarter, usize)> = STARTERS
        .iter()
        .flat_map(|&starter| (0..RUNS_PER_STARTER).map(move |index| (starter, index)))
        .collect();
    let next = AtomicUsize::new(0);
    let mut rows: Vec<RunRow> = thread::scope(|scope| {
        let handles: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let idx = next.fetch_add(1, Ordering::Relaxed);
                        if idx >= jobs.len() {
                            return mine;
                        }
                        let (starter, index) = jobs[idx];
                        let row = run_one(&scratch.0, starter, index);
                        println!(
                            "starter={:?} idx={} wait={} ok={} frames={} faints={} lost={} blackouts={} maps={:?} err={:?}",
                            row.starter,
                            row.index,
                            row.wait,
                            row.ok,
                            row.frames,
                            row.faints,
                            row.lost_battles,
                            row.blackouts,
                            row.blackout_maps,
                            row.err
                        );
                        mine.push(row);
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    rows.sort_by_key(|row| (row.starter as u8, row.index));
    let total_runs = rows.len();
    let arrived = rows.iter().filter(|row| row.ok).count();
    let shiny_stops = rows.iter().filter(|row| row.shiny_stop).count();
    let total_blackouts: u32 = rows.iter().map(|row| row.blackouts).sum();
    let total_lost: u32 = rows.iter().map(|row| row.lost_battles).sum();
    let total_faints: u32 = rows.iter().map(|row| row.faints).sum();
    let total_frames: u64 = rows.iter().map(|row| row.frames).sum();
    let done_blackouts: u32 = rows
        .iter()
        .filter(|row| row.ok)
        .map(|row| row.blackouts)
        .sum();
    let done_frames: u64 = rows.iter().filter(|row| row.ok).map(|row| row.frames).sum();
    println!(
        "SUMMARY (all {total_runs}): arrived={arrived}/{total_runs} shiny_stops={shiny_stops} blackouts={total_blackouts} ({:.2}/run) lost={total_lost} ({:.2}/run) faints={total_faints} ({:.2}/run) avg_frames={}",
        f64::from(total_blackouts) / total_runs as f64,
        f64::from(total_lost) / total_runs as f64,
        f64::from(total_faints) / total_runs as f64,
        total_frames / total_runs as u64
    );
    if arrived > 0 {
        println!(
            "SUMMARY (completed {arrived}): blackouts={done_blackouts} ({:.2}/run) avg_frames={}",
            f64::from(done_blackouts) / arrived as f64,
            done_frames / arrived as u64
        );
    }
    for starter in STARTERS {
        let sub: Vec<_> = rows.iter().filter(|row| row.starter == starter).collect();
        let ok = sub.iter().filter(|row| row.ok).count();
        let shiny = sub.iter().filter(|row| row.shiny_stop).count();
        let bo: u32 = sub.iter().map(|row| row.blackouts).sum();
        let lost: u32 = sub.iter().map(|row| row.lost_battles).sum();
        let frames: u64 = sub.iter().map(|row| row.frames).sum();
        println!(
            "  {starter:?}: arrived={ok}/{} shiny_stops={shiny} blackouts={bo} ({:.2}/run) lost={lost} avg_frames={}",
            sub.len(),
            f64::from(bo) / sub.len() as f64,
            frames / sub.len() as u64
        );
    }
    assert_eq!(
        arrived + shiny_stops,
        total_runs,
        "some runs stopped for an unexpected reason"
    );
}
