//! Worker, frame, and checkpoint coverage that does not need a commercial ROM.

use pokebrute::{
    client::Client,
    control::Owner,
    game::{self, observe::SNAPSHOT_BYTES},
    probe,
    protocol::{Command, Segment},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command as Process,
};

fn native_backend() -> PathBuf {
    if let Some(path) = std::env::var_os("POKEBRUTE_BACKEND") {
        return PathBuf::from(path);
    }
    let directory = if cfg!(windows) {
        "build/native/Release"
    } else {
        "build/native"
    };
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(directory)
        .join(format!(
            "{}pokebrute_runtime{}",
            std::env::consts::DLL_PREFIX,
            std::env::consts::DLL_SUFFIX
        ))
}

fn executable() -> &'static str {
    env!("CARGO_BIN_EXE_pokebrute")
}

fn run(client: &mut Client, epoch: u64, frames: u16) -> pokebrute::protocol::Reply {
    client
        .request(Command::Run {
            segments: vec![Segment { keys: 0, frames }],
            epoch,
            owner: Owner::Agent,
            video: true,
            observe: true,
        })
        .unwrap()
}

#[test]
fn generated_rom_boots_frames_and_restores_a_checkpoint() {
    let backend = native_backend();
    if !backend.is_file() {
        eprintln!(
            "skipping test because native bridge is not built: {}",
            backend.display()
        );
        return;
    }
    let mut client = Client::spawn_probe(Path::new(executable()), &backend, true).unwrap();
    let started = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap();
    assert!(started.header.error.is_none(), "{:?}", started.header.error);
    let epoch = started.header.epoch;
    let first = run(&mut client, epoch, probe::DOCTOR_FRAMES);
    assert!(first.header.error.is_none(), "{:?}", first.header.error);
    assert_eq!(first.header.frame, u64::from(probe::DOCTOR_FRAMES));
    assert_eq!(first.pixels.len(), pokebrute::protocol::FRAME_BYTES);
    assert_eq!(
        game::sha256(&first.pixels),
        probe::FRAME_SHA256,
        "frame hash"
    );
    assert_eq!(first.memory.len(), pokebrute::protocol::MEMORY_BYTES);
    assert_eq!(first.memory[0], probe::WRAM_SIGNATURE);
    assert_eq!(first.memory[SNAPSHOT_BYTES], probe::WRAM_SIGNATURE);
    assert_eq!(
        first.memory[1].wrapping_add(1),
        first.memory[SNAPSHOT_BYTES + 1]
    );

    let saved = client
        .request(Command::Checkpoint {
            label: "probe".into(),
            epoch,
            owner: Owner::Agent,
        })
        .unwrap();
    let id = saved
        .header
        .checkpoint
        .unwrap_or_else(|| panic!("{:?}", saved.header.error));
    let moved = run(&mut client, epoch, 30);
    assert!(moved.header.error.is_none(), "{:?}", moved.header.error);
    assert_ne!(moved.memory[1], first.memory[1]);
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
    assert_eq!(restored.header.frame, u64::from(probe::DOCTOR_FRAMES));
    let replay = run(&mut client, restored.header.epoch, 30);
    assert_eq!(replay.pixels, moved.pixels);
    assert_eq!(replay.memory, moved.memory);
    client.stop().unwrap();
}

#[test]
fn doctor_accepts_a_machine_without_a_commercial_rom() {
    let backend = native_backend();
    if !backend.is_file() {
        eprintln!(
            "skipping doctor test because native bridge is not built: {}",
            backend.display()
        );
        return;
    }
    let sessions = std::env::temp_dir().join(format!(
        "pokebrute-doctor-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&sessions).unwrap();
    let output = Process::new(executable())
        .args(["doctor", "--json"])
        .env("POKEBRUTE_SESSIONS", &sessions)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["ok"], true, "{stdout}");
    for name in ["bridge", "worker", "sessions"] {
        let check = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["name"] == name)
            .unwrap_or_else(|| panic!("missing {name} in {stdout}"));
        assert_eq!(check["status"], "ok", "{name}: {stdout}");
    }
    assert!(
        report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|check| check["name"] == "worker"
                && check["detail"]
                    .as_str()
                    .unwrap()
                    .contains(probe::FRAME_SHA256)),
        "{stdout}"
    );
    for check in report["checks"].as_array().unwrap() {
        if check["name"] == "audio" || check["name"] == "gamepad" {
            assert_ne!(check["status"], "fail", "{stdout}");
        }
    }
    assert!(!sessions.join("writer.lock").exists());
    fs::remove_dir_all(sessions).unwrap();
}
