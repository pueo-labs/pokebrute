//! GBA L and R shoulder buttons on the real LeafGreen 1.0 and Emerald 1.0
//! ROMs against this worktree's ABI-7 native bridge and protocol-8 worker.

use pokebrute::{
    client::Client,
    control::Owner,
    game::{Game, leafgreen_live},
    protocol::{Command, KEY_L, KEY_R, Reply, Segment, VERSION},
    session,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const A: u16 = 1;
const B: u16 = 2;
const START: u16 = 8;

fn native_backend(project: &Path) -> PathBuf {
    if let Some(path) = std::env::var_os("POKEBRUTE_BACKEND") {
        return PathBuf::from(path);
    }
    let name = if cfg!(windows) {
        "pokebrute_runtime.dll"
    } else if cfg!(target_os = "macos") {
        "libpokebrute_runtime.dylib"
    } else {
        "libpokebrute_runtime.so"
    };
    for directory in ["build/native/Release", "build/native"] {
        let candidate = project.join(directory).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("Build the native bridge first; see docs/development.md");
}

fn fixture_path(env_var: &str, default_rel: &str) -> PathBuf {
    std::env::var_os(env_var)
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(default_rel))
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "pokebrute-gba-lr-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Play {
    client: Client,
    epoch: u64,
}

impl Play {
    fn start(directory: &Path) -> Self {
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let program = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
        let backend = native_backend(&project);
        let mut client = Client::spawn(program, directory, &backend).unwrap();
        let owner = Owner::Agent;
        let reply = client.request(Command::Control { owner }).unwrap();
        assert_eq!(reply.header.protocol, VERSION);
        assert_eq!(reply.header.title_byte, b'P');
        Self {
            client,
            epoch: reply.header.epoch,
        }
    }

    fn run(&mut self, keys: u16, hold: u16, wait: u16, video: bool, observe: bool) -> Reply {
        let mut segments = vec![Segment { keys, frames: hold }];
        if wait > 0 {
            segments.push(Segment {
                keys: 0,
                frames: wait,
            });
        }
        let reply = self
            .client
            .request(Command::Run {
                segments,
                epoch: self.epoch,
                owner: Owner::Agent,
                video,
                observe,
            })
            .unwrap();
        assert_eq!(reply.header.error, None);
        assert_eq!(reply.header.save_error, None);
        reply
    }

    fn press(&mut self, keys: u16, seconds: u16) -> Reply {
        let mut reply = self.run(keys, 4, 56, false, false);
        for _ in 1..seconds {
            reply = self.run(0, 60, 0, false, false);
        }
        reply
    }

    fn checkpoint(&mut self, label: &str) -> String {
        let reply = self
            .client
            .request(Command::Checkpoint {
                label: label.into(),
                epoch: self.epoch,
                owner: Owner::Agent,
            })
            .unwrap();
        assert_eq!(reply.header.error, None);
        self.epoch = reply.header.epoch;
        reply.header.checkpoint.expect("checkpoint id")
    }

    fn restore(&mut self, checkpoint: &str) {
        let reply = self
            .client
            .request(Command::Restore {
                checkpoint: checkpoint.into(),
                epoch: self.epoch,
                owner: Owner::Agent,
                instead_of: None,
            })
            .unwrap();
        assert_eq!(reply.header.error, None);
        self.epoch = reply.header.epoch;
    }

    fn continue_the_save(&mut self) {
        for _ in 0..15 {
            self.press(0, 1);
        }
        self.press(START, 5);
        self.press(START, 5);
        for _ in 0..3 {
            self.press(A, 4);
        }
        for _ in 0..8 {
            self.press(B, 1);
        }
    }
}

fn pixel_diff_count(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0.iter())
        .filter(|(x, y)| x != y)
        .count()
}

fn assert_rejects_invalid_button_bit(play: &mut Play) {
    let before = play.run(0, 2, 0, false, false).header.frame;
    let bad_run = play
        .client
        .request(Command::Run {
            segments: vec![Segment {
                keys: 1 << 10,
                frames: 1,
            }],
            epoch: play.epoch,
            owner: Owner::Agent,
            video: false,
            observe: false,
        })
        .unwrap();
    assert!(bad_run.header.error.is_some());
    assert_eq!(bad_run.header.frame, before);

    let bad_step = play
        .client
        .request(Command::Step {
            frames: 1,
            keys: 1 << 10,
            epoch: play.epoch,
            owner: Owner::Agent,
        })
        .unwrap();
    assert!(bad_step.header.error.is_some());
    assert_eq!(bad_step.header.frame, before);
}

#[test]
#[ignore = "Requires the private LeafGreen fixture and built ABI-7 native bridge"]
fn leafgreen_l_and_r_open_help_and_reject_invalid_bits() {
    let rom = fixture_path(
        "POKEBRUTE_LEAFGREEN_ROM",
        ".local/fixtures/leafgreen/leafgreen.gba",
    );
    let save = fixture_path(
        "POKEBRUTE_LEAFGREEN_SAVE",
        ".local/fixtures/leafgreen/progress.sav",
    );
    assert_eq!(
        Game::identify(&fs::read(&rom).unwrap()).unwrap(),
        Game::LeafGreen
    );
    let scratch = Scratch::new("leafgreen");
    let directory = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
    let mut play = Play::start(&directory);
    play.continue_the_save();

    // Wait past Quest Log playback until LeafGreen reports live overworld control.
    let mut settled = false;
    for _ in 0..20 {
        let reply = play.run(0, 60, 0, false, true);
        let half = Game::LeafGreen.platform().snapshot_bytes();
        if let Some(snap) =
            leafgreen_live::read_leafgreen_live(&reply.memory[..half], &reply.memory[half..])
            && snap.in_overworld
            && snap.control
        {
            settled = true;
            break;
        }
    }
    assert!(
        settled,
        "LeafGreen did not reach live overworld control before L/R check"
    );

    assert_rejects_invalid_button_bit(&mut play);

    // Compare L, R, and L|R both while held (4 frames) and after settling (120
    // frames) against exact frame-matched zero-key replays from the same
    // checkpoint, eliminating ambient animation noise.
    let cp = play.checkpoint("overworld");
    let baseline_held = play.run(0, 4, 0, false, true);
    let baseline_settled = play.run(0, 120, 0, true, true);
    let half = Game::LeafGreen.platform().snapshot_bytes();

    play.restore(&cp);
    let held_l = play.run(KEY_L, 4, 0, false, true);
    let settled_l = play.run(KEY_L, 8, 116, true, true);
    let diff_l = pixel_diff_count(&baseline_settled.pixels, &settled_l.pixels);

    play.restore(&cp);
    let held_r = play.run(KEY_R, 4, 0, false, true);
    let settled_r = play.run(KEY_R, 8, 116, true, true);
    let diff_r = pixel_diff_count(&baseline_settled.pixels, &settled_r.pixels);

    play.restore(&cp);
    let held_both = play.run(KEY_L | KEY_R, 4, 0, false, true);

    // Sanity check: second zero-key replay from the same checkpoint matches identically.
    play.restore(&cp);
    let baseline_again = play.run(0, 4, 0, false, true);
    assert_eq!(baseline_held.memory, baseline_again.memory);

    let l_u16_hits =
        count_mask_u16_diffs(&baseline_held.memory[half..], &held_l.memory[half..], KEY_L);
    let r_u16_hits =
        count_mask_u16_diffs(&baseline_held.memory[half..], &held_r.memory[half..], KEY_R);
    let both_u16_hits = count_mask_u16_diffs(
        &baseline_held.memory[half..],
        &held_both.memory[half..],
        KEY_L | KEY_R,
    );
    let snap_l =
        leafgreen_live::read_leafgreen_live(&settled_l.memory[..half], &settled_l.memory[half..]);
    let snap_r =
        leafgreen_live::read_leafgreen_live(&settled_r.memory[..half], &settled_r.memory[half..]);

    println!(
        "leafgreen: held_hits(L={l_u16_hits}, R={r_u16_hits}, L|R={both_u16_hits}) settled_diff_px(L={diff_l}, R={diff_r}) in_ow=(L:{:?}, R:{:?}) L_vs_R_held_diff={}",
        snap_l.as_ref().map(|s| s.in_overworld),
        snap_r.as_ref().map(|s| s.in_overworld),
        held_l.memory != held_r.memory,
    );
    assert!(
        l_u16_hits > 0,
        "LeafGreen IWRAM did not observe KEY_L bit (0x0200) while held"
    );
    assert!(
        r_u16_hits > 0,
        "LeafGreen IWRAM did not observe KEY_R bit (0x0100) while held"
    );
    assert!(
        both_u16_hits > 0,
        "LeafGreen IWRAM did not observe KEY_L|KEY_R (0x0300) while held"
    );
    assert_ne!(
        held_l.memory, held_r.memory,
        "LeafGreen L and R must produce distinct states"
    );
    assert!(
        diff_l > 0 && diff_r > 0,
        "LeafGreen L and R must visibly alter pixels vs frame-matched baseline (L={diff_l}, R={diff_r})"
    );

    play.client.stop().unwrap();
}

fn count_mask_u16_diffs(base: &[u8], pressed: &[u8], mask: u16) -> usize {
    let mut hits = 0;
    let pairs = base.len().min(pressed.len()) / 2;
    for i in 0..pairs {
        let a = u16::from_le_bytes([base[i * 2], base[i * 2 + 1]]);
        let b = u16::from_le_bytes([pressed[i * 2], pressed[i * 2 + 1]]);
        if a != b && (a ^ b) == mask {
            hits += 1;
        }
    }
    hits
}

#[test]
#[ignore = "Requires the private Emerald fixture and built ABI-7 native bridge"]
fn emerald_accepts_l_and_r_masks_without_error() {
    let rom = fixture_path(
        "POKEBRUTE_EMERALD_ROM",
        ".local/fixtures/emerald/emerald.gba",
    );
    let save = fixture_path(
        "POKEBRUTE_EMERALD_SAVE",
        ".local/fixtures/emerald/progress.sav",
    );
    assert_eq!(
        Game::identify(&fs::read(&rom).unwrap()).unwrap(),
        Game::Emerald
    );
    let scratch = Scratch::new("emerald");
    let directory = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
    let mut play = Play::start(&directory);
    play.continue_the_save();

    assert_rejects_invalid_button_bit(&mut play);

    // Compare L, R, and L|R while held (4 frames) against an exact frame-matched
    // zero-key replay from the same checkpoint so we verify Emerald's IWRAM
    // observes bits 8 (R=0x0100), 9 (L=0x0200), and both (0x0300) distinctly.
    let half = Game::Emerald.platform().snapshot_bytes();
    let cp = play.checkpoint("overworld");
    let baseline = play.run(0, 4, 0, true, true);

    play.restore(&cp);
    let held_l = play.run(KEY_L, 4, 0, true, true);
    play.restore(&cp);
    let held_r = play.run(KEY_R, 4, 0, true, true);
    play.restore(&cp);
    let held_both = play.run(KEY_L | KEY_R, 4, 0, true, true);

    let l_u16_hits = count_mask_u16_diffs(&baseline.memory[half..], &held_l.memory[half..], KEY_L);
    let r_u16_hits = count_mask_u16_diffs(&baseline.memory[half..], &held_r.memory[half..], KEY_R);
    let both_u16_hits = count_mask_u16_diffs(
        &baseline.memory[half..],
        &held_both.memory[half..],
        KEY_L | KEY_R,
    );
    println!(
        "emerald: held_hits(L={l_u16_hits}, R={r_u16_hits}, L|R={both_u16_hits}) L_vs_R_held_diff={}",
        held_l.memory != held_r.memory,
    );
    assert!(
        l_u16_hits > 0,
        "Emerald IWRAM did not observe KEY_L bit (0x0200) while held"
    );
    assert!(
        r_u16_hits > 0,
        "Emerald IWRAM did not observe KEY_R bit (0x0100) while held"
    );
    assert!(
        both_u16_hits > 0,
        "Emerald IWRAM did not observe KEY_L|KEY_R (0x0300) while held"
    );
    assert_ne!(
        held_l.memory, held_r.memory,
        "Emerald L and R must produce distinct states"
    );
    assert_eq!(
        held_both.pixels.len(),
        Game::Emerald.platform().frame_bytes()
    );

    play.client.stop().unwrap();
}
