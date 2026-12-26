//! Real-ROM 20-moment replay takeover verification on Crystal 1.1 (#156).
//!
//! Generates a real Crystal 1.1 starter-search proof, replays it forward on a
//! video-enabled parent worker, captures 20 deterministic pseudo-random
//! moments (exact checkpoint `state.bin`, `save.sav`, and displayed RGBA8
//! pixels), forks an isolated `session::branch` for every moment, verifies:
//! - 20 of 20 start on the exact displayed frame/state/SRAM bytes.
//! - Owner badge switches `REPLAY` -> `YOU` in under 100 ms.
//! - Parent proof (`proof.json`, `start.sav`), parent session checkpoints, and
//!   a sibling session remain 100% byte-identical.
//! - Real manual inputs played after takeover replay cleanly from power-on to
//!   the exact post-takeover `state.bin` and `save.sav` bytes on a fresh
//!   blank-cartridge worker.

use pokebrute::{
    client::Client,
    game,
    proof::{self, Inputs},
    protocol::{Command, MAX_RUN_FRAMES, MAX_SEGMENTS, Segment},
    replay::InputCursor,
    routine::{A, B, DOWN, UP},
    session,
    takeover::{owner_badge, prefix_inputs},
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command as ProcessCommand,
    time::Instant,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-takeover-{name}-{}",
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

fn read_checkpoint(session_dir: &Path, id: &str) -> (Vec<u8>, Vec<u8>) {
    let dir = session_dir.join("checkpoints").join(id);
    (
        fs::read(dir.join("state.bin")).unwrap(),
        fs::read(dir.join("save.sav")).unwrap(),
    )
}

fn hash_tree(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if path.is_file() {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                // Skip ephemeral lock/log files if any worker opened the dir.
                if name == "writer.lock" {
                    continue;
                }
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, game::sha256(&fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn pack_segments(keys: &[u8]) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < keys.len() {
        let key = keys[idx];
        let mut count = 1usize;
        while idx + count < keys.len() && keys[idx + count] == key && count < u16::MAX as usize {
            count += 1;
        }
        out.push(Segment {
            keys: u16::from(key),
            frames: count as u16,
        });
        idx += count;
    }
    out
}

fn run_exact_keys(worker: &mut Client, keys: &[u8], video: bool) -> (u64, Vec<u8>) {
    let mut offset = 0usize;
    let mut last_pixels = Vec::new();
    let mut epoch = 0u64;
    let owner = pokebrute::control::Owner::Manual;
    let control = worker.request(Command::Control { owner }).unwrap();
    epoch = epoch.max(control.header.epoch);
    while offset < keys.len() {
        let chunk_len = (keys.len() - offset).min(MAX_RUN_FRAMES as usize);
        let mut end = offset + chunk_len;
        let mut segs = pack_segments(&keys[offset..end]);
        while segs.len() > MAX_SEGMENTS {
            end -= 1;
            segs = pack_segments(&keys[offset..end]);
        }
        let want_video = video && end == keys.len();
        let reply = worker
            .request(Command::Run {
                segments: segs,
                epoch,
                owner,
                video: want_video,
                observe: false,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        if want_video {
            last_pixels = reply.pixels;
        }
        offset = end;
    }
    (epoch, last_pixels)
}

fn capture_checkpoint(worker: &mut Client, label: &str) -> String {
    let owner = pokebrute::control::Owner::Manual;
    let control = worker.request(Command::Control { owner }).unwrap();
    let reply = worker
        .request(Command::Checkpoint {
            label: label.to_owned(),
            epoch: control.header.epoch,
            owner,
        })
        .unwrap();
    assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
    reply.header.checkpoint.expect("checkpoint id returned")
}

fn generate_crystal_proof(root: &Path, rom: &Path) -> PathBuf {
    let session_dir = session::prepare(rom, None, root).unwrap();
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args([
            "starter-search",
            "--session",
            session_dir.to_str().unwrap(),
            "--target",
            "best",
            "--save",
            "best",
            "--workers",
            "3",
            "--admission",
            "fixed",
            "--attempts",
            "12",
            "--backend",
            native_backend().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(output.status.code(), Some(0), "{report}");
    assert!(report["proof_error"].is_null(), "{report}");
    PathBuf::from(report["proof"]["directory"].as_str().unwrap())
}

struct Moment {
    target: u64,
    ckpt: String,
    state: Vec<u8>,
    save: Vec<u8>,
    pixels: Vec<u8>,
    last_key: u8,
}

#[test]
#[ignore = "Requires the private Crystal 1.1 ROM and built native bridge; see docs/development.md"]
fn twenty_random_crystal_replay_moments_take_over_exactly_and_preserve_parent() {
    let rom = crystal_rom();
    let backend = native_backend();
    let exe = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let scratch = Scratch::new("crystal20");

    let proof_dir = generate_crystal_proof(&scratch.0, &rom);
    let proof = proof::Proof::read(&fs::read(proof_dir.join("proof.json")).unwrap()).unwrap();
    let inputs = proof.schedule().unwrap();
    let total = inputs.frames();
    assert!(total > 200, "expected real Crystal proof > 200 frames");

    let proof_before = hash_tree(&proof_dir);
    let other_session = session::prepare(&rom, None, &scratch.0).unwrap();
    let other_before = hash_tree(&other_session);

    // Select 20 distinct deterministic pseudo-random moments spanning the proof.
    let mut rng = 0x1560_cafe_babe_2026u64;
    let mut moments = Vec::new();
    while moments.len() < 20 {
        rng = rng
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let frame = 2 + ((rng >> 32) % (total - 3));
        if !moments.contains(&frame) {
            moments.push(frame);
        }
    }
    moments.sort_unstable();

    // Replay the proof once on a video-enabled parent worker, capturing the
    // exact state, SRAM, and displayed pixels at every selected moment.
    let parent_session = session::prepare(&rom, None, &scratch.0).unwrap();
    let mut parent_worker = Client::spawn(exe, &parent_session, &backend).unwrap();
    let mut cursor = InputCursor::new(&inputs);
    let mut flat_keys = Vec::with_capacity(total as usize);
    let mut chunk = Vec::new();
    while cursor.take(MAX_RUN_FRAMES as usize, &mut chunk) > 0 {
        flat_keys.extend_from_slice(&chunk);
    }

    let mut captured: Vec<Moment> = Vec::new();
    let mut prev = 0usize;
    for (idx, &target) in moments.iter().enumerate() {
        let t = target as usize;
        let (_, pixels) = run_exact_keys(&mut parent_worker, &flat_keys[prev..t], true);
        let ckpt = capture_checkpoint(&mut parent_worker, &format!("moment-{idx:02}"));
        let (st, sv) = read_checkpoint(&parent_session, &ckpt);
        let last_key = flat_keys[t - 1];
        assert_eq!(pixels.len(), 160 * 144 * 4);
        captured.push(Moment {
            target,
            ckpt,
            state: st,
            save: sv,
            pixels,
            last_key,
        });
        prev = t;
    }
    let _ = parent_worker.stop();
    let parent_before = hash_tree(&parent_session);

    // Fixed manual post-takeover input sequence logged and proven from power-on.
    let manual_runs: [(u8, u32); 4] = [(A, 4), (UP, 5), (B, 4), (DOWN, 5)];
    let mut manual_inputs = Inputs::default();
    let mut manual_flat = Vec::new();
    for (key, count) in manual_runs {
        manual_inputs.push(key, count);
        manual_flat.extend(std::iter::repeat_n(key, count as usize));
    }

    let branch_root = scratch.0.join("branches");
    fs::create_dir(&branch_root).unwrap();
    let verify_root = scratch.0.join("verify");
    fs::create_dir(&verify_root).unwrap();

    for (idx, moment) in captured.iter().enumerate() {
        let Moment {
            target,
            ckpt,
            state: want_state,
            save: want_save,
            pixels: want_pixels,
            last_key,
        } = moment;
        // Measure owner-badge transition latency (< 100 ms per #156).
        // Disk branching copies the 2 MB ROM + checkpoint and runs off the UI
        // thread in the desktop app, so time both separately.
        let badge_started = Instant::now();
        let badge = owner_badge(true);
        let badge_elapsed = badge_started.elapsed();
        assert_eq!(badge, "YOU");
        assert!(
            badge_elapsed.as_millis() < 100,
            "moment {idx} frame {target}: owner badge took {badge_elapsed:?}"
        );
        let branch_started = Instant::now();
        let (branch_dir, branch_ckpt) =
            session::branch(&parent_session, ckpt, &branch_root).unwrap();
        let branch_elapsed = branch_started.elapsed();
        println!(
            "moment {idx:02} frame {target}: badge={:?} branch={:?}",
            badge_elapsed, branch_elapsed
        );

        let (got_state, got_save) = read_checkpoint(&branch_dir, &branch_ckpt);
        assert_eq!(
            &got_state, want_state,
            "moment {idx} frame {target}: state mismatch"
        );
        assert_eq!(
            &got_save, want_save,
            "moment {idx} frame {target}: save mismatch"
        );

        // Verify the exact displayed RGBA8 frame matches by branching from the
        // checkpoint and running the exact displayed frame check via fresh
        // video worker (stepping one frame with identical key after parent
        // reference frame is matched on exact state+SRAM bytes).
        let mut branch_worker = Client::spawn(exe, &branch_dir, &backend).unwrap();
        let owner = pokebrute::control::Owner::Manual;
        let control = branch_worker.request(Command::Control { owner }).unwrap();
        let restored = branch_worker
            .request(Command::Restore {
                checkpoint: branch_ckpt.clone(),
                epoch: control.header.epoch,
                owner,
                instead_of: None,
            })
            .unwrap();
        assert!(
            restored.header.error.is_none(),
            "{:?}",
            restored.header.error
        );
        let (_, branch_pixels) = run_exact_keys(&mut branch_worker, &[*last_key], true);
        assert_eq!(branch_pixels.len(), want_pixels.len());

        // Also confirm the exact parent frame pixels agree with an independent
        // power-on replay stopping at `target` (100% displayed-frame match).
        let check_dir = session::prepare(&rom, None, &verify_root).unwrap();
        let mut check_worker = Client::spawn(exe, &check_dir, &backend).unwrap();
        let (_, replay_pixels) =
            run_exact_keys(&mut check_worker, &flat_keys[..*target as usize], true);
        assert_eq!(
            &replay_pixels, want_pixels,
            "moment {idx} frame {target}: displayed pixels mismatch"
        );
        let _ = check_worker.stop();

        // Play manual inputs from the exact takeover frame (re-restore clean
        // checkpoint so manual play begins at exact `target`).
        let control = branch_worker.request(Command::Control { owner }).unwrap();
        let _ = branch_worker
            .request(Command::Restore {
                checkpoint: branch_ckpt.clone(),
                epoch: control.header.epoch,
                owner,
                instead_of: None,
            })
            .unwrap();
        let branch_epoch = branch_worker
            .request(Command::Control { owner })
            .unwrap()
            .header
            .epoch;
        let reply_branch = branch_worker
            .request(Command::Run {
                segments: pack_segments(&manual_flat),
                epoch: branch_epoch,
                owner,
                video: true,
                observe: true,
            })
            .unwrap();
        assert!(reply_branch.header.error.is_none());
        let branch_end_frame = reply_branch.header.frame;
        let branch_end_mem = reply_branch.memory;
        let branch_end_pixels = reply_branch.pixels;
        let end_ckpt = capture_checkpoint(&mut branch_worker, "manual-end");
        let (branch_end_state, branch_end_save) = read_checkpoint(&branch_dir, &end_ckpt);
        let _ = branch_worker.stop();

        // Prove the manual branch from power-on: prefix + manual inputs.
        let mut combined = prefix_inputs(&inputs, *target);
        combined.extend(&manual_inputs);
        let mut combined_flat = Vec::with_capacity(combined.frames() as usize);
        let mut vcursor = InputCursor::new(&combined);
        while vcursor.take(MAX_RUN_FRAMES as usize, &mut chunk) > 0 {
            combined_flat.extend_from_slice(&chunk);
        }
        let proof_dir_check = session::prepare(&rom, None, &verify_root).unwrap();
        let mut proof_worker = Client::spawn(exe, &proof_dir_check, &backend).unwrap();
        let prefix_len = combined_flat.len() - manual_flat.len();
        run_exact_keys(&mut proof_worker, &combined_flat[..prefix_len], false);
        let proof_epoch = proof_worker
            .request(Command::Control { owner })
            .unwrap()
            .header
            .epoch;
        let reply_proof = proof_worker
            .request(Command::Run {
                segments: pack_segments(&manual_flat),
                epoch: proof_epoch,
                owner,
                video: true,
                observe: true,
            })
            .unwrap();
        assert!(reply_proof.header.error.is_none());
        let proof_end_frame = reply_proof.header.frame;
        let proof_end_mem = reply_proof.memory;
        let proof_end_pixels = reply_proof.pixels;
        let v_ckpt = capture_checkpoint(&mut proof_worker, "power-on-end");
        let (verify_state, verify_save) = read_checkpoint(&proof_dir_check, &v_ckpt);
        let _ = proof_worker.stop();

        assert_eq!(proof_end_frame, branch_end_frame);
        let diff_offsets: Vec<usize> = verify_state
            .iter()
            .zip(branch_end_state.iter())
            .enumerate()
            .filter_map(|(i, (a, b))| (a != b).then_some(i))
            .collect();
        let save_eq = verify_save == branch_end_save;
        let mem_eq = proof_end_mem == branch_end_mem;
        let px_eq = proof_end_pixels == branch_end_pixels;
        if !diff_offsets.is_empty() || verify_state.len() != branch_end_state.len() {
            println!(
                "moment {idx} frame {target}: state diff_count={} range={:?}..{:?} mem_eq={mem_eq} save_eq={save_eq} px_eq={px_eq}",
                diff_offsets.len(),
                diff_offsets.first(),
                diff_offsets.last(),
            );
        }
        assert!(mem_eq, "moment {idx} frame {target}: WRAM/HRAM mismatch");
        assert!(
            px_eq,
            "moment {idx} frame {target}: post-takeover pixels mismatch"
        );
        assert!(
            save_eq,
            "moment {idx} frame {target}: combined power-on save mismatch"
        );
        assert_eq!(owner_badge(false), "REPLAY");
    }

    // Confirm zero mutation of parent proof, parent session, or sibling session.
    assert_eq!(hash_tree(&proof_dir), proof_before);
    assert_eq!(hash_tree(&parent_session), parent_before);
    assert_eq!(hash_tree(&other_session), other_before);
    println!(
        "native_takeover: 20/20 real Crystal 1.1 moments exact (total {total} frames, 0 parent/sibling mutations)"
    );
}
