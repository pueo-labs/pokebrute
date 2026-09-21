use pokebrute::{
    client::Client,
    control::Owner,
    game,
    protocol::{Command, Reply},
    session,
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-recovery-{}-{}",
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
        assert_eq!(resolved, self.0);
        assert_eq!(
            resolved.parent(),
            Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}

fn play_title_sequence(client: &mut Client, epoch: u64) -> Reply {
    let mut last = None;
    for attempt in 0..16 {
        let keys = match attempt {
            7 => 8,
            10 => 1,
            _ => 0,
        };
        let reply = client
            .request(Command::Step {
                frames: if keys == 0 { 120 } else { 8 },
                keys,
                epoch,
                owner: Owner::Manual,
            })
            .unwrap();
        assert!(reply.header.error.is_none(), "{:?}", reply.header.error);
        if reply.header.save_error.is_some() {
            return reply;
        }
        last = Some(reply);
    }
    last.unwrap()
}

#[test]
#[ignore = "Requires the private Yellow fixture and built native bridge; see docs/development.md"]
fn failed_writes_crashes_and_corrupt_revisions_preserve_recoverable_progress() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/yellow");
    let rom_path = fixture.join("yellow.gb");
    let save_path = fixture.join("progress.sav");
    let original_rom = fs::read(&rom_path).unwrap();
    let original_save = fs::read(&save_path).unwrap();
    let backend = std::env::var_os("POKEBRUTE_BACKEND")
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
        });
    let scratch = Scratch::new();
    let directory = session::prepare(&rom_path, &save_path, &scratch.0).unwrap();
    let spawn = || {
        Client::spawn(
            std::path::Path::new(env!("CARGO_BIN_EXE_pokebrute")),
            &directory,
            &backend,
        )
        .unwrap()
    };
    let mut client = spawn();
    let control = client
        .request(Command::Control {
            owner: Owner::Manual,
        })
        .unwrap();
    let blocked = directory.join("revisions/revision-00000000000000000001");
    // A colliding file forces the same publication error on all three hosts.
    session::write_new(&blocked, b"fault injection").unwrap();
    let failure = play_title_sequence(&mut client, control.header.epoch);
    assert!(failure.header.save_error.is_some());
    assert_eq!(failure.header.owner, Owner::Paused);
    assert!(client.stop().is_err());
    let stale = client
        .request(Command::Step {
            frames: 1,
            keys: 1,
            epoch: control.header.epoch,
            owner: Owner::Manual,
        })
        .unwrap();
    assert!(stale.header.error.is_some());
    assert_eq!(stale.header.frame, failure.header.frame);
    assert_eq!(fs::read(&blocked).unwrap(), b"fault injection");
    fs::remove_file(&blocked).unwrap();
    client.stop().unwrap();
    drop(client);
    let revision = blocked.join("save.sav");
    let preserved = fs::read(&revision).unwrap();
    assert_ne!(preserved, original_save);
    game::inspect_yellow_save(&preserved).unwrap();

    let mut client = spawn();
    let control = client
        .request(Command::Control {
            owner: Owner::Manual,
        })
        .unwrap();
    assert!(
        play_title_sequence(&mut client, control.header.epoch)
            .header
            .save_error
            .is_none()
    );
    // Client drop terminates without a Stop request, exercising abrupt process loss.
    drop(client);
    let mut client = spawn();
    let resumed = client
        .request(Command::Control {
            owner: Owner::Paused,
        })
        .unwrap();
    assert_eq!(resumed.header.revision, 1);
    assert!(resumed.header.recovery.is_none());
    client.stop().unwrap();
    drop(client);
    assert_eq!(fs::read(&revision).unwrap(), preserved);

    let mut corrupted = preserved;
    corrupted[0] ^= 1; // Outside the main checksum; the full-file hash must reject it.
    fs::write(&revision, &corrupted).unwrap();
    let mut client = spawn();
    let recovered = client
        .request(Command::Control {
            owner: Owner::Agent,
        })
        .unwrap();
    assert!(recovered.header.recovery.is_some());
    assert!(recovered.header.error.is_some());
    assert_eq!(recovered.header.owner, Owner::Paused);
    assert_eq!(recovered.header.revision, 0);
    client.request(Command::AcknowledgeRecovery).unwrap();
    let control = client
        .request(Command::Control {
            owner: Owner::Manual,
        })
        .unwrap();
    assert!(
        play_title_sequence(&mut client, control.header.epoch)
            .header
            .save_error
            .is_none()
    );
    client.stop().unwrap();
    drop(client);
    assert!(
        directory
            .join("revisions/revision-00000000000000000002/save.sav")
            .is_file()
    );
    assert_eq!(fs::read(&revision).unwrap(), corrupted);
    assert_eq!(
        fs::read(directory.join("source.sav")).unwrap(),
        original_save
    );
    assert_eq!(fs::read(rom_path).unwrap(), original_rom);
    assert_eq!(fs::read(save_path).unwrap(), original_save);
}
