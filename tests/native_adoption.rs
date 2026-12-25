//! Real-ROM verification for branch checkpoint adoption (#142).
//!
//! Plays 20 runs in three pieces across three separate worker processes.
//! Each piece runs in a fresh child branch of the ONE parent run session,
//! keeps its checkpoint inside that branch, closes its worker, and the parent
//! session adopts that checkpoint with full ROM, engine, hash, lineage, and
//! save-rollback checks intact. Finally a fresh blank-cartridge worker replays
//! the joined inputs from power-on and asserts `state.bin` and `save.sav` match
//! byte for byte at all 60 joints.

use pokebrute::{
    client::Client,
    proof::Inputs,
    protocol::{MAX_RUN_FRAMES, MAX_SEGMENTS, Segment},
    road::{Kept, Next, Run, Trip, Went},
    routine::{Driver, WorkerDriver},
    search::{CrystalStarter, SearchDriver},
    session::{self, Session},
    tree,
};
use std::{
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
            "pokebrute-native-adoption-{name}-{}",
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

fn blank_cartridge(root: &Path) -> PathBuf {
    session::prepare(&crystal_rom(), None, root).unwrap()
}

fn worker(session: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session, &native_backend()).unwrap()
}

fn state(session: &Path, checkpoint: &str) -> (Vec<u8>, Vec<u8>) {
    let directory = session.join("checkpoints").join(checkpoint);
    let read = |name| fs::read(directory.join(name)).unwrap();
    (read("state.bin"), read("save.sav"))
}

fn checkpoint_engine(session: &Path, checkpoint: &str) -> String {
    let path = session
        .join("checkpoints")
        .join(checkpoint)
        .join("receipt.json");
    let receipt: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    receipt["engine"].as_str().unwrap().to_owned()
}

const REPLAY_CHUNK_FRAMES: u32 = 600;

fn schedules(inputs: &Inputs, mut from: u64) -> Vec<Vec<Segment>> {
    let mut all = vec![Vec::new()];
    let mut room = MAX_RUN_FRAMES.min(REPLAY_CHUNK_FRAMES);
    for pair in inputs.encode().split(' ') {
        let (keys, frames) = pair.split_once(':').unwrap();
        let mut left: u64 = frames.parse().unwrap();
        let passed = left.min(from);
        (left, from) = (left - passed, from - passed);
        while left > 0 {
            if room == 0 || all.last().unwrap().len() == MAX_SEGMENTS {
                all.push(Vec::new());
                room = MAX_RUN_FRAMES.min(REPLAY_CHUNK_FRAMES);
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

/// Run one 3-piece chain where every piece executes in a fresh branch of the
/// single parent run session and the parent adopts each winning checkpoint.
fn adopted_chain(root: &Path, number: u32) -> u64 {
    let starter = STARTERS[number as usize % STARTERS.len()];
    let parent_session = blank_cartridge(root);
    let start = fs::read(parent_session.join("working.sav")).unwrap();
    let mut kept: Option<Kept> = None;
    let mut joints = Vec::new();
    let mut processes = BTreeSet::new();
    let mut seed_cp: Option<String> = None;

    for piece in 0..PIECES {
        // Piece 0 creates the root checkpoint in the parent session directly;
        // later pieces spawn a branch from the parent session's latest adopted
        // checkpoint and adopt their finished checkpoint back into the parent.
        let (work_session, is_branch) = if let Some(earlier) = kept.as_mut() {
            let parent_cp = seed_cp.clone().unwrap();
            let (branch_dir, copy_id) = session::branch(&parent_session, &parent_cp, root).unwrap();
            earlier.notes.checkpoint.clone_from(&copy_id);
            earlier.save(&branch_dir).unwrap();
            let read = Kept::load(&branch_dir, &copy_id).unwrap();
            assert_eq!(&read, earlier);
            (branch_dir, true)
        } else {
            (parent_session.clone(), false)
        };

        let piece_kept = {
            let mut client = worker(&work_session);
            processes.insert(client.process_id());
            let mut driver = WorkerDriver::start(&mut client).unwrap();
            let mut run = Run::new(&mut driver);
            if let Some(earlier) = &kept {
                // Play discarded junk before restoring so adoption proves only
                // real committed inputs enter the joined recording.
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
            run.keep("joint", &start, settings, &memory).unwrap()
        };

        let mut next = piece_kept;
        if is_branch {
            let branch_cp = next.notes.checkpoint.clone();
            let engine = checkpoint_engine(&work_session, &branch_cp);
            let adopted_id = {
                let parent = Session::open(&parent_session).unwrap();
                parent
                    .adopt_checkpoint(&work_session, &branch_cp, &engine)
                    .unwrap()
            };
            let parent_bytes = state(&parent_session, &adopted_id);
            assert_eq!(parent_bytes, state(&work_session, &branch_cp));
            next.notes.checkpoint = adopted_id.clone();
            next.save(&parent_session).unwrap();
            let reloaded = Kept::load(&parent_session, &adopted_id).unwrap();
            assert_eq!(reloaded, next);
            seed_cp = Some(adopted_id);
            joints.push((next.notes.frames, parent_bytes));
        } else {
            next.save(&parent_session).unwrap();
            let id = next.notes.checkpoint.clone();
            seed_cp = Some(id.clone());
            joints.push((next.notes.frames, state(&parent_session, &id)));
        }
        kept = Some(next);
    }

    assert_eq!(processes.len(), PIECES);
    let whole = kept.unwrap();

    // Replay the adopted parent session's final recording from power-on.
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
            "run {number}: adopted joint {index} at frame {frames} differs"
        );
    }
    println!(
        "adopted run {number} ({starter:?}): {} frames, 3/3 joints equal byte for byte",
        whole.notes.frames
    );
    whole.notes.frames
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn adopted_branch_checkpoints_replay_from_power_on_20_of_20() {
    const RUNS: u32 = 20;
    let scratch = Scratch::new("20");
    let next = AtomicU32::new(0);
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
                        mine.push(adopted_chain(&root, number));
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
        "adopted {RUNS} runs of {PIECES} pieces, {} joints equal byte for byte, {}..{} frames",
        RUNS as usize * PIECES,
        frames[0],
        frames[frames.len() - 1]
    );
}
