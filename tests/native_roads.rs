//! The Crystal roads in pieces: stopped after a hop, gone on with in another
//! worker process, and one recording from power-on at the end.
//!
//! Needs only `.local/fixtures/crystal/crystal.gbc` and the built native
//! bridge. Every run starts from a blank cartridge.

use pokebrute::{
    client::Client,
    egg,
    proof::Inputs,
    protocol::{MAX_RUN_FRAMES, MAX_SEGMENTS, Segment},
    road::{Kept, Losses, Memory, Next, Run, Settings, Trip, Went},
    routine::{Driver, WorkerDriver},
    search::{CrystalStarter, SearchDriver},
    session, tree,
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    thread,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-roads-{name}-{}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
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

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

fn blank_cartridge(root: &Path) -> PathBuf {
    let rom = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc");
    session::prepare(&rom, None, root).unwrap()
}

/// The engine state and the SRAM of a checkpoint, byte for byte.
fn state(session: &Path, checkpoint: &str) -> (Vec<u8>, Vec<u8>) {
    let directory = session.join("checkpoints").join(checkpoint);
    let read = |name| fs::read(directory.join(name)).unwrap();
    (read("state.bin"), read("save.sav"))
}

/// The buttons from `from` frames on, as schedules a worker takes.
fn schedules(inputs: &Inputs, mut from: u64) -> Vec<Vec<Segment>> {
    let mut all = vec![Vec::new()];
    let mut room = MAX_RUN_FRAMES;
    for pair in inputs.encode().split(' ') {
        let (keys, frames) = pair.split_once(':').unwrap();
        let mut left: u64 = frames.parse().unwrap();
        let passed = left.min(from);
        (left, from) = (left - passed, from - passed);
        while left > 0 {
            if room == 0 || all.last().unwrap().len() == MAX_SEGMENTS {
                all.push(Vec::new());
                room = MAX_RUN_FRAMES;
            }
            let step = left.min(room.into());
            all.last_mut().unwrap().push(Segment {
                keys: keys.parse().unwrap(),
                frames: step.try_into().unwrap(),
            });
            left -= step;
            room -= u32::try_from(step).unwrap();
        }
    }
    all.retain(|schedule| !schedule.is_empty());
    all
}

const STARTERS: [CrystalStarter; 3] = [
    CrystalStarter::Cyndaquil,
    CrystalStarter::Totodile,
    CrystalStarter::Chikorita,
];
const PIECES: usize = 3;

/// Play one run in three pieces, each in its own branch of the session and
/// its own worker process, then replay the last piece's recording from
/// power-on and compare every joint. Returns the frames of the run.
fn joined(root: &Path, number: u32) -> u64 {
    let starter = STARTERS[number as usize % STARTERS.len()];
    let blank = blank_cartridge(root);
    let start = fs::read(blank.join("working.sav")).unwrap();
    let mut session = blank;
    let mut kept: Option<Kept> = None;
    let mut joints = Vec::new();
    let mut processes = BTreeSet::new();
    for piece in 0..PIECES {
        if let Some(earlier) = kept.as_mut() {
            // The next worker knows only what is on disk in its own branch.
            let id = earlier.notes.checkpoint.clone();
            let (branch, copy) = session::branch(&session, &id, root).unwrap();
            earlier.notes.checkpoint.clone_from(&copy);
            earlier.save(&branch).unwrap();
            let read = Kept::load(&branch, &copy).unwrap();
            assert_eq!(&read, earlier);
            session = branch;
        }
        let mut client = worker(&session);
        processes.insert(client.process_id());
        let mut worker = WorkerDriver::start(&mut client).unwrap();
        let mut run = Run::new(&mut worker);
        if let Some(earlier) = &kept {
            // What is tried and thrown away must not reach the recording.
            run.go_to(earlier).unwrap();
            run.run(&[Segment {
                keys: 128,
                frames: 90,
            }])
            .unwrap();
            run.idle(777).unwrap();
            run.go_to(earlier).unwrap();
        }
        run.idle(u64::from(number) * 7 + piece as u64 * 3 + 1)
            .unwrap();
        // The last piece is long enough to take most runs past the errand.
        let mut hops = [3 + number % 5, 4 + number % 7, 14][piece];
        let mut trip = kept.as_ref().map_or_else(Trip::default, Kept::trip).on_hop(
            |_: &mut Run<'_, WorkerDriver<'_>>, _| {
                hops -= 1;
                Ok(if hops == 0 { Next::Stop } else { Next::GoOn })
            },
        );
        let went = tree::reach_ilex_forest_with_headbutt_with(&mut run, starter, &mut trip);
        assert!(
            matches!(went, Ok(Went::Stopped(_))),
            "run {number} piece {piece}: {went:?}"
        );
        let (settings, memory) = (trip.settings, trip.memory.clone());
        drop(trip);
        let next = run.keep("joint", &start, settings, &memory).unwrap();
        joints.push((next.notes.frames, state(&session, &next.notes.checkpoint)));
        kept = Some(next);
    }
    assert_eq!(processes.len(), PIECES);
    let whole = kept.unwrap();

    // A fresh blank cartridge, and nothing but the recording.
    let fresh = blank_cartridge(root);
    assert_eq!(fs::read(fresh.join("working.sav")).unwrap(), start);
    let mut client = worker(&fresh);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let mut played = 0;
    for (index, (frames, wanted)) in joints.iter().enumerate() {
        let mut left = frames - played;
        'joint: for schedule in schedules(&whole.way.inputs, played) {
            let mut part = Vec::new();
            for mut segment in schedule {
                segment.frames = segment.frames.min(u16::try_from(left).unwrap_or(u16::MAX));
                left -= u64::from(segment.frames);
                part.push(segment);
                if left == 0 {
                    driver.run(&part).unwrap();
                    break 'joint;
                }
            }
            driver.run(&part).unwrap();
        }
        played = *frames;
        let id = driver.checkpoint("replayed").unwrap();
        assert!(
            state(&fresh, &id) == *wanted,
            "run {number}: joint {index} at frame {frames} differs"
        );
    }
    whole.notes.frames
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_run_joined_from_pieces_replays_from_power_on() {
    const RUNS: u32 = 20;
    let scratch = Scratch::new("joined");
    let next = AtomicU32::new(0);
    // Each run has one worker at a time, so three at once in all.
    let mut frames: Vec<u64> = thread::scope(|scope| {
        let hands: Vec<_> = (0..3)
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let number = next.fetch_add(1, Ordering::Relaxed);
                        if number >= RUNS {
                            return mine;
                        }
                        let root = scratch.0.join(format!("run-{number}"));
                        fs::create_dir(&root).unwrap();
                        mine.push(joined(&root, number));
                    }
                })
            })
            .collect();
        hands
            .into_iter()
            .flat_map(|hand| hand.join().unwrap())
            .collect()
    });
    frames.sort_unstable();
    assert_eq!(frames.len(), RUNS as usize);
    println!(
        "{RUNS} runs of {PIECES} pieces, {} joints equal byte for byte, {}..{} frames",
        RUNS as usize * PIECES,
        frames[0],
        frames[frames.len() - 1]
    );
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn every_hop_to_the_day_care_can_be_gone_on_from() {
    let scratch = Scratch::new("hops");
    let session = blank_cartridge(&scratch.0);
    let start = fs::read(session.join("working.sav")).unwrap();
    let starter = CrystalStarter::Totodile;
    let settings = Settings::default();

    // One run to the end, with a checkpoint after every hop.
    let kept = RefCell::new(Vec::new());
    {
        let mut client = worker(&session);
        let mut worker = WorkerDriver::start(&mut client).unwrap();
        let mut run = Run::new(&mut worker);
        let mut trip = Trip::new(settings).on_hop(|run: &mut Run<'_, WorkerDriver<'_>>, hop| {
            let one = run.keep("hop", &start, settings, hop.memory)?;
            kept.borrow_mut().push(one);
            Ok(Next::GoOn)
        });
        let went = egg::reach_day_care_with(&mut run, starter, &mut trip).unwrap();
        assert!(matches!(went, Went::Arrived(_)));
    }
    let kept = kept.into_inner();
    assert!(kept.len() > 40, "only {} hops", kept.len());
    let stages: BTreeSet<_> = kept.iter().map(|one| one.notes.memory.stage()).collect();
    assert_eq!(stages.len(), 8, "{stages:?}");

    // Another worker goes on from each of them for a few hops.
    let mut client = worker(&session);
    let mut worker = WorkerDriver::start(&mut client).unwrap();
    let mut run = Run::new(&mut worker);
    let mut failed = Vec::new();
    for (index, one) in kept.iter().enumerate() {
        run.go_to(one).unwrap();
        assert_eq!(run.losses(), Some(&one.notes.losses));
        let mut hops = 0;
        let mut trip = one.trip().on_hop(|_: &mut Run<'_, WorkerDriver<'_>>, _| {
            hops += 1;
            Ok(if hops == 3 { Next::Stop } else { Next::GoOn })
        });
        if let Err(error) = egg::reach_day_care_with(&mut run, starter, &mut trip) {
            failed.push(format!("{index} {:?}: {error}", one.notes.memory.stage()));
        }
    }
    println!("gone on from {} hops, {} failed", kept.len(), failed.len());
    assert!(failed.is_empty(), "{failed:#?}");

    // From the middle of the errand all the way, on one recording. The first
    // part of the losses is the kept one's own.
    let middle = kept
        .iter()
        .find(|one| one.notes.memory.stage() == pokebrute::road::Stage::Errand)
        .unwrap();
    run.go_to(middle).unwrap();
    let mut trip = middle.trip();
    let went = egg::reach_day_care_with(&mut run, starter, &mut trip).unwrap();
    assert!(matches!(went, Went::Arrived(_)));
    let memory: Memory = trip.memory;
    let end = run.keep("end", &start, settings, &memory).unwrap();
    let before: &Losses = &middle.notes.losses;
    assert!(end.notes.losses.log.starts_with(&before.log));
    assert!(end.notes.frames > middle.notes.frames);
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn worn_chikorita_in_ilex_forest_reaches_headbutt() {
    let scratch = Scratch::new("ilex-worn-211");
    let session = blank_cartridge(&scratch.0);
    let mut client = worker(&session);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let mut run = Run::new(&mut driver);
    run.idle(211).unwrap();

    let mut trip = Trip::default();
    let went =
        tree::reach_ilex_forest_with_headbutt_with(&mut run, CrystalStarter::Chikorita, &mut trip)
            .unwrap();
    let Went::Arrived(observation) = went else {
        panic!("expected arrival, got {went:?}");
    };
    assert_eq!(tree::knows(&observation, tree::HEADBUTT), Some(true));
    assert_eq!(
        observation
            .location
            .as_ref()
            .and_then(|location| location.map.as_deref()),
        Some("ILEX_FOREST")
    );
}
