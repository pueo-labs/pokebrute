//! LeafGreen and Emerald on the real ROMs and private saves: imported, booted,
//! checkpointed, saved inside the game, and opened again.

use pokebrute::{
    client::Client,
    control::Owner,
    game::{Game, SaveSummary, gen3},
    protocol::{Command, Reply, Segment},
    session::{self, Session},
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const A: u8 = 1;
const B: u8 = 2;
const START: u8 = 8;
const DOWN: u8 = 128;

fn native_backend(project: &Path) -> PathBuf {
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

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!(
                "pokebrute-gba-{name}-{}-{}",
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
    fn start(directory: &Path, headless: bool) -> Self {
        let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let program = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
        let backend = native_backend(&project);
        let mut client = if headless {
            Client::spawn_headless(program, directory, &backend)
        } else {
            Client::spawn(program, directory, &backend)
        }
        .unwrap();
        let owner = Owner::Agent;
        let reply = client.request(Command::Control { owner }).unwrap();
        assert_eq!(reply.header.title_byte, b'P');
        Self {
            client,
            epoch: reply.header.epoch,
        }
    }

    fn run(&mut self, keys: u8, frames: u16, video: bool, observe: bool) -> Reply {
        let mut segments = vec![Segment {
            keys: u16::from(keys),
            frames: 4,
        }];
        segments.push(Segment {
            keys: 0,
            frames: frames - 4,
        });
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

    /// One press, then nothing, a second at a time as the window does.
    fn press(&mut self, keys: u8, seconds: u16) -> Reply {
        let mut reply = self.run(keys, 60, false, false);
        for _ in 1..seconds {
            reply = self.run(0, 60, false, false);
        }
        reply
    }

    /// Through the title screen and Continue, and past LeafGreen's
    /// "Previously on your quest", to standing in the world.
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

    /// Save from the Start menu, whose SAVE is `menu` presses down.
    /// Returns the session's revision a while after.
    fn save_in_game(&mut self, menu: usize) -> u64 {
        assert_eq!(self.press(START, 1).header.revision, 0);
        for _ in 0..menu {
            self.press(DOWN, 1);
        }
        for _ in 0..3 {
            self.press(A, 4);
        }
        for _ in 0..14 {
            self.press(0, 1);
        }
        self.press(0, 1).header.revision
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
}

fn party(summary: &SaveSummary) -> &[gen3::Gen3Member] {
    summary.gen3_party.as_deref().unwrap()
}

/// `menu` is how many times DOWN is pressed from the top of the Start menu
/// to SAVE.
fn a_real_game(game: Game, name: &str, menu: usize) {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixtures = project.join(".local/fixtures").join(name);
    let rom_path = fixtures.join(format!("{name}.gba"));
    let save_path = fixtures.join("progress.sav");
    let original = fs::read(&save_path).unwrap();
    assert_eq!(Game::identify(&fs::read(&rom_path).unwrap()).unwrap(), game);
    let before = game.inspect_save(&original).unwrap();
    assert!(!party(&before).is_empty());
    for other in Game::ALL.into_iter().filter(|other| *other != game) {
        assert!(other.inspect_save(&original).is_err(), "{other:?}");
    }

    let scratch = Scratch::new(name);
    let directory = session::prepare(&rom_path, Some(&save_path), &scratch.0).unwrap();
    let mut play = Play::start(&directory, false);
    play.continue_the_save();
    let shown = play.run(0, 60, true, false);
    let (width, height) = game.platform().screen();
    assert_eq!(shown.pixels.len(), width * height * 4);
    let first = &shown.pixels[..4];
    assert!(
        shown
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel != first)
    );

    // A checkpoint replays the same work memory, also in a new process that
    // draws nothing.
    let reply = play
        .client
        .request(Command::Checkpoint {
            label: "walking".into(),
            epoch: play.epoch,
            owner: Owner::Agent,
        })
        .unwrap();
    let checkpoint = reply.header.checkpoint.expect("a checkpoint");
    let once = play.run(DOWN, 200, false, true);
    assert_eq!(once.memory.len(), 2 * game.platform().snapshot_bytes());
    play.restore(&checkpoint);
    let twice = play.run(DOWN, 200, false, true);
    assert!(once.memory == twice.memory, "a restore changed the replay");
    play.client.stop().unwrap();
    drop(play);
    let mut play = Play::start(&directory, true);
    play.restore(&checkpoint);
    let elsewhere = play.run(DOWN, 200, false, true);
    assert!(once.memory == elsewhere.memory, "a new process diverged");
    play.restore(&checkpoint);

    // Save inside the game. The game writes the other slot.
    assert_eq!(
        play.save_in_game(menu),
        1,
        "one in-game save is one revision"
    );
    let exported = play.client.request(Command::Export).unwrap();
    let export = exported.header.export.expect("an export");
    play.client.stop().unwrap();
    drop(play);

    let saved = fs::read(&export).unwrap();
    assert_eq!(saved.len(), 131_072);
    assert_ne!(saved, original);
    let after = game.inspect_save(&saved).unwrap();
    assert_eq!(party(&after), party(&before));
    // The save made before this one is still there, untouched.
    let slot = 14 * 0x1000;
    let kept = [0, slot]
        .into_iter()
        .filter(|&at| saved[at..at + slot] == original[at..at + slot])
        .count();
    assert_eq!(kept, 1);

    let reopened = Session::open(&directory).unwrap();
    assert_eq!((reopened.revision(), &reopened.save), (1, &saved));
    assert!(reopened.recovery().is_none());
    drop(reopened);
    let view = session::library::session(&directory);
    assert_eq!(view.problem, None);
    assert_eq!(view.revisions[0].gen3_party.as_deref(), Some(party(&after)));
    assert!(view.dex.is_none());

    // The game itself accepts the exported save on a fresh boot: it can be
    // continued and saved again.
    let again = Scratch::new(&format!("{name}-again"));
    let fresh = session::prepare(&rom_path, Some(Path::new(&export)), &again.0).unwrap();
    let mut play = Play::start(&fresh, true);
    play.continue_the_save();
    assert_eq!(play.save_in_game(menu), 1);
    play.client.stop().unwrap();
    drop(play);
    let last = Session::open(&fresh).unwrap().save;
    assert_ne!(last, saved);
    assert_eq!(party(&game.inspect_save(&last).unwrap()), party(&before));
    // Nothing the owner supplied was changed.
    assert_eq!(fs::read(&save_path).unwrap(), original);
}

#[test]
#[ignore = "Requires the private LeafGreen fixtures and built native bridge; see docs/development.md"]
fn leafgreen_plays_checkpoints_and_saves() {
    a_real_game(Game::LeafGreen, "leafgreen", 4);
}

#[test]
#[ignore = "Requires the private Emerald fixtures and built native bridge; see docs/development.md"]
fn emerald_plays_checkpoints_and_saves() {
    a_real_game(Game::Emerald, "emerald", 5);
}

#[test]
#[ignore = "Requires the private LeafGreen and Emerald ROMs and built native bridge; see docs/development.md"]
fn a_new_gba_game_starts_from_blank_flash_and_publishes_nothing() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for name in ["leafgreen", "emerald"] {
        let rom = project.join(format!(".local/fixtures/{name}/{name}.gba"));
        let scratch = Scratch::new(&format!("{name}-new"));
        let directory = session::prepare(&rom, None, &scratch.0).unwrap();
        let mut play = Play::start(&directory, true);
        for _ in 0..20 {
            play.press(START, 1);
        }
        let exported = play.client.request(Command::Export).unwrap();
        assert!(
            exported.header.export.is_none(),
            "blank flash is not a save"
        );
        assert!(exported.header.save_error.is_some());
        play.client.stop().unwrap();
        drop(play);
        let session = Session::open(&directory).unwrap();
        assert_eq!(session.revision(), 0);
        assert_eq!(session.save, session.game.blank_save());
    }
}

/// Export every few frames while the game saves. Each export is refused or
/// is a whole save, and only the finished save becomes a revision.
#[test]
#[ignore = "Requires the private LeafGreen and Emerald fixtures and built native bridge; see docs/development.md"]
fn an_export_during_a_save_never_holds_half_of_it() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for (game, name, menu) in [
        (Game::LeafGreen, "leafgreen", 4),
        (Game::Emerald, "emerald", 5),
    ] {
        let fixtures = project.join(".local/fixtures").join(name);
        let scratch = Scratch::new(&format!("{name}-half"));
        let rom = fixtures.join(format!("{name}.gba"));
        let save = fixtures.join("progress.sav");
        let directory = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
        let mut play = Play::start(&directory, true);
        play.continue_the_save();
        play.press(START, 1);
        for _ in 0..menu {
            play.press(DOWN, 1);
        }
        let (mut refused, mut whole) = (0, 0);
        for _ in 0..3 {
            play.run(A, 8, false, false);
            for _ in 0..60 {
                let header = play.run(0, 8, false, false).header;
                assert!(header.revision <= 1);
                let header = play.client.request(Command::Export).unwrap().header;
                match header.export {
                    Some(path) => {
                        whole += 1;
                        let bytes = fs::read(path).unwrap();
                        assert!(!gen3::damaged_slot(game, &bytes));
                    }
                    None => {
                        refused += 1;
                        assert!(header.save_error.unwrap().contains("still saving"));
                        // A refusal pauses the game; take it back.
                        let owner = Owner::Agent;
                        let back = play.client.request(Command::Control { owner }).unwrap();
                        play.epoch = back.header.epoch;
                    }
                }
            }
        }
        println!("{name}: {refused} exports refused, {whole} whole");
        assert!(refused > 5 && whole > 5);
        play.client.stop().unwrap();
        drop(play);
        let session = Session::open(&directory).unwrap();
        assert_eq!(session.revision(), 1);
        assert_ne!(session.save, fs::read(&save).unwrap()[..session.save.len()]);
    }
}

/// These games change their sound output rate while they start, after the
/// window has asked for audio.
#[test]
#[ignore = "Requires the private LeafGreen and Emerald ROMs and built native bridge; see docs/development.md"]
fn sound_keeps_the_pace_of_the_game() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for name in ["leafgreen", "emerald"] {
        let rom = project.join(format!(".local/fixtures/{name}/{name}.gba"));
        let scratch = Scratch::new(&format!("{name}-sound"));
        let directory = session::prepare(&rom, None, &scratch.0).unwrap();
        let mut play = Play::start(&directory, false);
        let audio = Command::Audio { rate: 48_000 };
        let configured = play.client.request(audio).unwrap();
        assert_eq!(configured.header.error, None);
        for _ in 0..10 {
            play.run(0, 60, false, false);
        }
        let frames: usize = (0..10)
            .map(|_| play.run(0, 60, false, false).header.audio_frames)
            .sum();
        let expected = 48_000.0 * 600.0 / 59.7275;
        println!("{name}: {frames} samples for {expected:.0}");
        assert!((frames as f64 - expected).abs() < expected * 0.01);
        play.client.stop().unwrap();
    }
}
