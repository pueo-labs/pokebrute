use pokebrute::{
    client::Client,
    control::Owner,
    game,
    protocol::{Command, Reply},
    routine::{self, WorkerDriver},
    search, session,
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests in one process can start within the same clock tick.
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-recovery-{}-{}-{serial}",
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

fn native_backend(project: &std::path::Path) -> PathBuf {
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

/// Continue the progress save and save inside the game as the agent. The
/// play time advances, so this is real progress that must be published;
/// title screens only touch Gen 1's scratch sprite buffers. Returns the
/// agent's epoch, or the error when publishing failed.
fn save_in_game(client: &mut Client) -> Result<u64, String> {
    let mut driver = WorkerDriver::start(client).map_err(|error| error.to_string())?;
    let epoch = driver.epoch;
    routine::continue_saved_game(&mut driver, 8000).map_err(|error| error.to_string())?;
    search::save_in_game(&mut driver).map_err(|error| error.to_string())?;
    Ok(epoch)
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
    let backend = native_backend(&project);
    let scratch = Scratch::new();
    let directory = session::prepare(&rom_path, Some(&save_path), &scratch.0).unwrap();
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
    // Title screens change only scratch memory, which is never published.
    assert!(
        play_title_sequence(&mut client, control.header.epoch)
            .header
            .save_error
            .is_none()
    );
    // A real in-game save must be published; the failure pauses the worker.
    let error = save_in_game(&mut client).unwrap_err();
    println!("publication failure: {error}");
    let paused = client
        .request(Command::Control {
            owner: Owner::Paused,
        })
        .unwrap();
    assert_eq!(paused.header.owner, Owner::Paused);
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
    assert_eq!(stale.header.frame, paused.header.frame);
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
    save_in_game(&mut client).unwrap();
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

#[test]
#[ignore = "Requires private Yellow fixtures and the built native bridge; runs sixteen workers"]
fn sixteen_native_workers_keep_control_saves_and_failures_isolated() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/yellow");
    let rom = fixture.join("yellow.gb");
    let save = fixture.join("progress.sav");
    let original = fs::read(&save).unwrap();
    let backend = native_backend(&project);
    let scratch = Scratch::new();
    let executable = std::path::Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut workers = Vec::new();
    for _ in 0..16 {
        let directory = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
        let mut client = Client::spawn(executable, &directory, &backend).unwrap();
        let control = client
            .request(Command::Control {
                owner: Owner::Manual,
            })
            .unwrap();
        assert_eq!(control.header.title_byte, b'P');
        assert!(session::Session::open(&directory).is_err());
        workers.push((directory, client, control.header.epoch));
    }
    std::thread::scope(|scope| {
        let handles: Vec<_> = workers
            .iter_mut()
            .enumerate()
            .map(|(index, (_, client, epoch))| {
                scope.spawn(move || {
                    let frames = 30 + u32::try_from(index).unwrap();
                    let reply = client
                        .request(Command::Step {
                            frames,
                            keys: 0,
                            epoch: *epoch,
                            owner: Owner::Manual,
                        })
                        .unwrap();
                    assert!(reply.header.error.is_none());
                    assert_eq!(reply.header.frame, u64::from(frames));
                    assert_eq!(reply.pixels.len(), pokebrute::protocol::FRAME_BYTES);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
    // All sixteen native cores have advanced before one is killed.
    let (stopped_directory, stopped_client, _) = workers.remove(0);
    drop(stopped_client);
    assert_eq!(
        session::Session::open(&stopped_directory).unwrap().save,
        original
    );
    std::thread::scope(|scope| {
        let handles: Vec<_> = workers
            .into_iter()
            .map(|(directory, mut client, epoch)| {
                scope.spawn(move || {
                    let reply = play_title_sequence(&mut client, epoch);
                    assert!(reply.header.save_error.is_none());
                    assert_eq!(reply.pixels.len(), pokebrute::protocol::FRAME_BYTES);
                    let paused = client
                        .request(Command::Control {
                            owner: Owner::Paused,
                        })
                        .unwrap();
                    let stale = client
                        .request(Command::Step {
                            frames: 1,
                            keys: 1,
                            epoch,
                            owner: Owner::Manual,
                        })
                        .unwrap();
                    assert!(stale.header.error.is_some());
                    assert_eq!(stale.header.frame, paused.header.frame);
                    let exported = client.request(Command::Export).unwrap();
                    let export_path = PathBuf::from(exported.header.export.expect("worker export"));
                    assert!(export_path.starts_with(directory.join("exports")));
                    let exported = fs::read(export_path).unwrap();
                    client.stop().unwrap();
                    drop(client);
                    let reopened = session::Session::open(&directory).unwrap();
                    // Only scratch memory changed while stepping, so the
                    // reopened save holds the exported progress.
                    assert!(game::Game::Yellow.same_progress(&reopened.save, &exported));
                    assert!(reopened.recovery().is_none());
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
    assert_eq!(fs::read(save).unwrap(), original);
}
