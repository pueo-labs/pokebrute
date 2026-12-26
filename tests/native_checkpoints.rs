use pokebrute::{
    client::Client,
    control::Owner,
    game,
    observation::Scene,
    protocol::{Command, Reply, Segment},
    routine::{self, WorkerDriver},
    session,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests in one process can start within the same clock tick.
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-checkpoints-{}-{}-{serial}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        Self(fs::canonicalize(root).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let resolved = fs::canonicalize(&self.0).unwrap();
        assert_eq!(
            resolved.parent(),
            Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}

fn native_backend(project: &Path) -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            project.join(directory).join(format!(
                "{}pokebrute_runtime{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
}

fn run(client: &mut Client, epoch: u64, segments: &[(u8, u16)], observe: bool) -> Reply {
    let reply = client
        .request(Command::Run {
            segments: segments
                .iter()
                .map(|&(keys, frames)| Segment {
                    keys: u16::from(keys),
                    frames,
                })
                .collect(),
            epoch,
            owner: Owner::Agent,
            video: true,
            observe,
        })
        .unwrap();
    assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
    reply
}

/// Walk and press buttons so a replay has meaningful state to diverge on.
const WANDER: &[(u8, u16)] = &[
    (64, 32),
    (0, 20),
    (32, 48),
    (1, 8),
    (0, 90),
    (2, 8),
    (16, 40),
    (0, 60),
];

#[test]
#[ignore = "Requires the private Yellow fixture and built native bridge; see docs/development.md"]
fn checkpoints_replay_deterministically_and_memory_matches_the_save() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/yellow");
    let rom_path = fixture.join("yellow.gb");
    let save_path = fixture.join("progress.sav");
    let original_save = fs::read(&save_path).unwrap();
    let expected = game::inspect_yellow_save(&original_save).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom_path, Some(&save_path), &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn(executable, &directory, &backend).unwrap();
    // Continue until the player controls the map; the save summary screen
    // already holds the loaded party but is not free control.
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let loaded = routine::continue_saved_game(&mut driver, 6000).unwrap();
    let epoch = driver.epoch;
    assert_eq!(loaded.scene, Scene::Overworld, "{loaded:?}");
    let party = loaded.party.as_ref().expect("party is observed");
    assert_eq!(party.len(), expected.party.len());
    for (observed, saved) in party.iter().zip(&expected.party) {
        assert_eq!(observed.species_index, saved.species_index);
        assert_eq!(observed.level, saved.level);
        assert_eq!(observed.dvs, saved.dvs);
    }
    assert!(loaded.location.as_ref().unwrap().map.is_some());
    assert!(loaded.player.is_some());

    let checkpoint = client
        .request(Command::Checkpoint {
            label: "after continue".into(),
            epoch,
            owner: Owner::Agent,
        })
        .unwrap();
    let id = checkpoint.header.checkpoint.expect("checkpoint id");
    let first = run(&mut client, epoch, WANDER, true);

    // Restoring advances the epoch, so actions planned before it are refused.
    let restored = client
        .request(Command::Restore {
            checkpoint: id.clone(),
            epoch,
            owner: Owner::Agent,
            instead_of: None,
        })
        .unwrap();
    assert!(
        restored.header.error.is_none(),
        "{:?}",
        restored.header.error
    );
    assert_eq!(restored.header.frame, loaded.frame);
    assert!(restored.header.epoch > epoch);
    let stale = client
        .request(Command::Run {
            segments: vec![Segment { keys: 1, frames: 1 }],
            epoch,
            owner: Owner::Agent,
            video: false,
            observe: false,
        })
        .unwrap();
    assert!(stale.header.error.is_some());
    assert_eq!(stale.header.frame, restored.header.frame);

    let epoch = restored.header.epoch;
    let replay = run(&mut client, epoch, WANDER, true);
    assert_eq!(replay.header.frame, first.header.frame);
    assert_eq!(
        replay.memory, first.memory,
        "replay diverged from checkpoint"
    );
    assert_eq!(replay.pixels, first.pixels);

    for bad in ["checkpoint-0", "../revisions", "checkpoint-1/x"] {
        let reply = client
            .request(Command::Restore {
                checkpoint: bad.into(),
                epoch,
                owner: Owner::Agent,
                instead_of: None,
            })
            .unwrap();
        assert!(reply.header.error.is_some(), "{bad} was accepted");
        assert_eq!(reply.header.epoch, epoch);
    }

    // A transient mark rewinds like a checkpoint without publishing one.
    let published = fs::read_dir(directory.join("checkpoints")).unwrap().count();
    let agent = Owner::Agent;
    let unmarked = client
        .request(Command::Rewind {
            epoch,
            owner: agent,
        })
        .unwrap();
    assert!(unmarked.header.error.is_some(), "rewound without a mark");
    let marked = client
        .request(Command::Mark {
            epoch,
            owner: agent,
        })
        .unwrap();
    assert!(marked.header.error.is_none(), "{:?}", marked.header.error);
    let ahead = run(&mut client, epoch, WANDER, true);
    let rewound = client
        .request(Command::Rewind {
            epoch,
            owner: agent,
        })
        .unwrap();
    assert!(rewound.header.error.is_none(), "{:?}", rewound.header.error);
    assert_eq!(rewound.header.frame, replay.header.frame);
    assert!(rewound.header.epoch > epoch);
    for stale in [
        Command::Mark {
            epoch,
            owner: agent,
        },
        Command::Rewind {
            epoch,
            owner: agent,
        },
    ] {
        assert!(client.request(stale).unwrap().header.error.is_some());
    }
    let epoch = rewound.header.epoch;
    let again = run(&mut client, epoch, WANDER, true);
    assert_eq!(again.memory, ahead.memory, "rewind diverged from the mark");
    assert_eq!(again.pixels, ahead.pixels);
    assert_eq!(
        fs::read_dir(directory.join("checkpoints")).unwrap().count(),
        published
    );
    client.stop().unwrap();
    drop(client);

    // A new headless worker restores the video worker's checkpoint and replays
    // identically: the dummy renderer does not change emulated state.
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let paused = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap();
    let restored = client
        .request(Command::Restore {
            checkpoint: id,
            epoch: paused.header.epoch,
            owner: Owner::Agent,
            instead_of: None,
        })
        .unwrap();
    assert!(
        restored.header.error.is_none(),
        "{:?}",
        restored.header.error
    );
    let pixels = client
        .request(Command::Step {
            frames: 1,
            keys: 0,
            epoch: restored.header.epoch,
            owner: Owner::Agent,
        })
        .unwrap();
    assert!(
        pixels.header.error.is_some(),
        "headless worker returned video"
    );
    let again = client
        .request(Command::Run {
            segments: WANDER
                .iter()
                .map(|&(keys, frames)| Segment {
                    keys: u16::from(keys),
                    frames,
                })
                .collect(),
            epoch: restored.header.epoch,
            owner: Owner::Agent,
            video: false,
            observe: true,
        })
        .unwrap();
    assert!(again.pixels.is_empty());
    assert_eq!(
        again.memory, first.memory,
        "restore in a new headless process diverged"
    );
    client.stop().unwrap();
    assert_eq!(fs::read(save_path).unwrap(), original_save);
}

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn new_game_sessions_boot_from_blank_sram_without_publishing_revisions() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom_path = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom_path, None, &scratch.0).unwrap();
    assert!(!directory.join("source.sav").exists());
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client = Client::spawn(executable, &directory, &native_backend(&project)).unwrap();
    let epoch = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .epoch;
    let reply = run(&mut client, epoch, &[(0, 600)], true);
    assert_eq!(reply.header.title_byte, b'P');
    assert!(reply.header.save_error.is_none());
    let exported = client.request(Command::Export).unwrap();
    assert!(exported.header.export.is_none(), "blank SRAM is not a save");
    assert!(exported.header.save_error.is_some());
    client.stop().unwrap();
    drop(client);
    let reopened = session::Session::open(&directory).unwrap();
    assert_eq!(reopened.revision(), 0);
    assert_eq!(reopened.save, game::blank_save());
}

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn audio_capture_tracks_emulated_time_and_can_be_disabled() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom_path = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom_path, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client = Client::spawn(executable, &directory, &native_backend(&project)).unwrap();
    let epoch = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .epoch;
    assert!(
        client
            .request(Command::Audio { rate: 7 })
            .unwrap()
            .header
            .error
            .is_some()
    );
    let configured = client.request(Command::Audio { rate: 48_000 }).unwrap();
    assert!(configured.header.error.is_none());
    // Let the title music start, then measure one emulated second in pieces.
    run(&mut client, epoch, &[(0, 600)], false);
    let mut samples = Vec::new();
    for _ in 0..10 {
        let reply = run(&mut client, epoch, &[(0, 60)], false);
        assert_eq!(reply.audio.len(), reply.header.audio_frames * 2);
        samples.extend(reply.audio);
    }
    // 600 frames at 59.7275 Hz is 10.0456 s of audio at 48 kHz. Individual
    // emulated frames can run long (for example with the LCD off), so allow
    // 1%; the earlier undrained implementation lost over 80% of samples.
    let frames = samples.len() / 2;
    let expected = 48_000.0 * 600.0 / 59.7275;
    assert!(
        (frames as f64 - expected).abs() < expected * 0.01,
        "{frames} frames for {expected}"
    );
    assert!(
        samples.iter().any(|&sample| sample != 0),
        "title music is silent"
    );
    client.request(Command::Audio { rate: 0 }).unwrap();
    assert!(run(&mut client, epoch, &[(0, 60)], false).audio.is_empty());
    client.stop().unwrap();
}

#[test]
#[ignore = "Requires the private Crystal fixture and built native bridge; see docs/development.md"]
fn crystal_sessions_replay_deterministically_and_export_cartridge_sram() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/crystal");
    let save_path = fixture.join("progress.sav");
    let original = fs::read(&save_path).unwrap();
    assert_eq!(
        original.len(),
        game::SAVE_SIZE + game::RTC_FOOTER_SIZE,
        "fixture carries a clock footer"
    );
    let scratch = Scratch::new();
    let directory =
        session::prepare(&fixture.join("crystal.gbc"), Some(&save_path), &scratch.0).unwrap();
    // The backup is the exact imported file; the working save is SRAM only.
    assert_eq!(fs::read(directory.join("source.sav")).unwrap(), original);
    assert_eq!(
        fs::read(directory.join("working.sav")).unwrap().len(),
        game::SAVE_SIZE
    );
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let epoch = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .epoch;
    let headless = |client: &mut Client, epoch: u64, schedule: &[(u8, u16)]| {
        let reply = client
            .request(Command::Run {
                segments: schedule
                    .iter()
                    .map(|&(keys, frames)| Segment {
                        keys: u16::from(keys),
                        frames,
                    })
                    .collect(),
                epoch,
                owner: Owner::Agent,
                video: false,
                observe: true,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        reply
    };
    let booted = headless(&mut client, epoch, &[(0, 1200)]);
    assert_eq!(booted.header.title_byte, b'P');
    let id = client
        .request(Command::Checkpoint {
            label: "crystal title".into(),
            epoch,
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .checkpoint
        .unwrap();
    let schedule = [(8u8, 8u16), (0, 300), (1, 8), (0, 300), (1, 8), (0, 600)];
    let first = headless(&mut client, epoch, &schedule);
    let exported = client.request(Command::Export).unwrap();
    let export = PathBuf::from(exported.header.export.expect("export"));
    let bytes = fs::read(&export).unwrap();
    assert_eq!(
        bytes.len(),
        game::SAVE_SIZE,
        "exports omit the clock footer"
    );
    game::Game::Crystal.inspect_save(&bytes).unwrap();
    client.stop().unwrap();
    drop(client);

    // A new process with the pinned clock replays the same memory.
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let epoch = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .epoch;
    let restored = client
        .request(Command::Restore {
            checkpoint: id,
            epoch,
            owner: Owner::Agent,
            instead_of: None,
        })
        .unwrap();
    assert!(
        restored.header.error.is_none(),
        "{:?}",
        restored.header.error
    );
    let again = headless(&mut client, restored.header.epoch, &schedule);
    assert_eq!(again.memory, first.memory, "Crystal replay diverged");

    // Continuing the pre-starter save reaches New Bark Town with no party.
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let observed = routine::continue_saved_game(&mut driver, 8000).unwrap();
    assert_eq!(observed.game_id, "crystal-en-1.1");
    let location = observed.location.as_ref().unwrap();
    assert_eq!(location.map.as_deref(), Some("NEW_BARK_TOWN"));
    assert_eq!(location.map_group, Some(24));
    assert_eq!(observed.party, Some(vec![]));
    assert!(!observed.player.as_ref().unwrap().name.is_empty());
    // The ROM-backed map view drives navigation into Elm's lab (6, 3).
    let view = observed.map_view.clone().expect("Crystal map view");
    assert_eq!(view.len(), 9);
    assert_eq!(view[4].as_bytes()[4], b'@');
    let entered = routine::navigate_to(&mut driver, 4, 6, 3, 20_000).unwrap();
    let lab = entered.location.as_ref().unwrap();
    assert_eq!(
        (lab.map_group, lab.map.as_deref()),
        (Some(24), Some("ELMS_LAB"))
    );
    client.stop().unwrap();
    assert_eq!(fs::read(&save_path).unwrap(), original);
}
