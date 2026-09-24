use pokebrute::{
    client::Client,
    control::Owner,
    game::{
        self,
        observe::{SNAPSHOT_BYTES, Snapshot, observe},
    },
    observation::{Observation, Scene},
    protocol::{Command, Reply, Segment},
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
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-checkpoints-{}-{}",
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
                .map(|&(keys, frames)| Segment { keys, frames })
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

fn observation(reply: &Reply) -> Observation {
    assert_eq!(reply.memory.len(), 2 * SNAPSHOT_BYTES);
    let previous = Snapshot::new(reply.memory[..SNAPSHOT_BYTES].to_vec()).unwrap();
    let current = Snapshot::new(reply.memory[SNAPSHOT_BYTES..].to_vec()).unwrap();
    observe(&previous, &current, reply.header.frame)
}

/// Title screen, then Continue on the saved game, then let the map load.
const CONTINUE: &[(u8, u16)] = &[
    (0, 720),
    (8, 8),
    (0, 240),
    (1, 8),
    (0, 240),
    (1, 8),
    (0, 240),
];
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
    let epoch = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap()
        .header
        .epoch;

    let loaded = observation(&run(&mut client, epoch, CONTINUE, true));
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
            })
            .unwrap();
        assert!(reply.header.error.is_some(), "{bad} was accepted");
        assert_eq!(reply.header.epoch, epoch);
    }
    client.stop().unwrap();
    drop(client);

    // A new worker restores the same checkpoint and replays identically.
    let mut client = Client::spawn(executable, &directory, &backend).unwrap();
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
        })
        .unwrap();
    assert!(
        restored.header.error.is_none(),
        "{:?}",
        restored.header.error
    );
    let again = run(&mut client, restored.header.epoch, WANDER, true);
    assert_eq!(
        again.memory, first.memory,
        "restore in a new process diverged"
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
