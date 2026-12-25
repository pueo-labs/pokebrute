//! A search result goes back to the cartridge its save came from, and to no
//! other. The reader and the cartridge are synthetic: a pseudo terminal that
//! speaks the streaming protocol of `src/cart.rs`. No real device is opened.
#![cfg(unix)]
use pokebrute::{cart::crc32_mpeg2, client::Client, game, routine, search, session};
use std::{
    ffi::CStr,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// The device end of a new pseudo terminal, and the path of its other end.
fn terminal() -> (File, PathBuf) {
    // SAFETY: posix_openpt takes no pointers, and the descriptor it returns
    // is checked and then owned by `file` alone.
    let file = unsafe {
        let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(fd >= 0, "no pseudo terminal");
        File::from_raw_fd(fd)
    };
    let fd = file.as_raw_fd();
    // SAFETY: fd is an open pseudo terminal. ptsname returns a static string
    // that is copied before anything else calls it: this is the only test in
    // this program.
    let path = unsafe {
        assert_eq!(libc::grantpt(fd), 0);
        assert_eq!(libc::unlockpt(fd), 0);
        let flags = libc::fcntl(fd, libc::F_GETFL);
        assert_eq!(libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK), 0);
        let name = libc::ptsname(fd);
        assert!(!name.is_null());
        CStr::from_ptr(name).to_str().unwrap().to_owned()
    };
    (file, path.into())
}

struct Reader {
    line: File,
    done: Arc<AtomicBool>,
}

impl Reader {
    /// The next `len` bytes, or None once the command that talks has ended.
    fn take(&mut self, len: usize) -> Option<Vec<u8>> {
        let mut bytes = vec![0; len];
        let mut have = 0;
        while have < len {
            match self.line.read(&mut bytes[have..]) {
                Ok(read) => have += read,
                // Nothing yet, or nobody has the other end open.
                Err(error) if error.kind() != ErrorKind::Interrupted => {
                    if self.done.load(Ordering::Acquire) {
                        return None;
                    }
                    std::thread::sleep(Duration::from_micros(200));
                }
                Err(_) => {}
            }
        }
        Some(bytes)
    }

    fn send(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && !self.done.load(Ordering::Acquire) {
            match self.line.write(bytes) {
                Ok(sent) => bytes = &bytes[sent..],
                Err(_) => std::thread::sleep(Duration::from_micros(200)),
            }
        }
    }

    fn status(&mut self, kind: u8, opcode: u8) {
        let mut packet = [0; 512];
        packet[..5].copy_from_slice(&[0xc0, 0xde, kind, opcode, !opcode]);
        self.send(&packet);
    }

    fn serve(mut self, rom: &[u8], save: &Mutex<Vec<u8>>) {
        while let Some(command) = self.take(64) {
            assert_eq!(command[60..], crc32_mpeg2(&command[..60]).to_le_bytes());
            let opcode = command[0];
            self.status(0, opcode);
            match opcode {
                0x04 => {
                    let mut packet = [0; 512];
                    packet[2] = 0x20;
                    packet[3] = 1;
                    packet[5] = rom.len().ilog2() as u8;
                    packet[6] = 15;
                    packet[0x0d..0x14].copy_from_slice(b"FAKEKEY");
                    packet[0x1a..0x1d].copy_from_slice(&[9, 6, 2]);
                    self.send(&packet);
                }
                0x00 => self.send(rom),
                0x02 => {
                    let held = save.lock().unwrap().clone();
                    self.send(&held);
                }
                0x03 => match self.take(game::SAVE_SIZE) {
                    Some(new) => *save.lock().unwrap() = new,
                    None => return,
                },
                other => panic!("the command sent opcode {other:#04x}"),
            }
            self.status(1, opcode);
        }
    }
}

/// Run `cart-write` against a synthetic cartridge.
fn cart_write(
    rom: &Arc<Vec<u8>>,
    cartridge: &Arc<Mutex<Vec<u8>>>,
    file: &Path,
    backup: &Path,
    confirm: Option<&str>,
) -> Result<serde_json::Value, String> {
    let (line, port) = terminal();
    let done = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        line,
        done: Arc::clone(&done),
    };
    let (rom, held) = (Arc::clone(rom), Arc::clone(cartridge));
    let device = std::thread::spawn(move || reader.serve(&rom, &held));
    let mut command = Command::new(env!("CARGO_BIN_EXE_pokebrute"));
    command.arg("cart-write").arg("--save").arg(file);
    command.arg("--backup").arg(backup).arg("--port").arg(port);
    if let Some(code) = confirm {
        command.args(["--confirm", code]);
    }
    let output = command.output().unwrap();
    done.store(true, Ordering::Release);
    device.join().unwrap();
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).unwrap())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

fn receipt(export: &Path) -> serde_json::Value {
    serde_json::from_slice(&fs::read(export.with_file_name("receipt.json")).unwrap()).unwrap()
}

#[test]
#[ignore = "Requires the private Yellow fixtures and POKEBRUTE_BACKEND; see docs/development.md"]
fn a_search_result_is_written_only_over_the_save_it_was_made_from() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow");
    let rom_path = fixture.join("yellow.gb");
    let rom = Arc::new(fs::read(&rom_path).unwrap());
    let root = std::env::temp_dir().join(format!("pokebrute-cart-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let backend = PathBuf::from(std::env::var_os("POKEBRUTE_BACKEND").unwrap());
    let program = Path::new(env!("CARGO_BIN_EXE_pokebrute"));

    // A save from before the first Pokemon, as a cartridge would hold it.
    let first = session::prepare(&rom_path, None, &root).unwrap();
    let mut client = Client::spawn_headless(program, &first, &backend).unwrap();
    let mut driver = routine::WorkerDriver::start(&mut client).unwrap();
    routine::start_new_game(&mut driver, 20_000).unwrap();
    search::save_in_game(&mut driver).unwrap();
    client.stop().unwrap();
    let original = session::Session::open(&first).unwrap().save.clone();
    let original_path = root.join("cartridge.sav");
    fs::write(&original_path, &original).unwrap();

    let parent = session::prepare(&rom_path, Some(&original_path), &root).unwrap();
    let output = Command::new(program)
        .args(["starter-search", "--attempts", "8", "--workers", "2"])
        .args(["--target", "best", "--save", "best", "--session"])
        .arg(&parent)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    let export = PathBuf::from(report["export"].as_str().unwrap());
    let branch = export.ancestors().nth(3).unwrap();
    let manifest: session::Manifest =
        serde_json::from_slice(&fs::read(branch.join("session.json")).unwrap()).unwrap();
    assert_eq!(manifest.schema_version, session::SCHEMA_VERSION);
    let lineage = manifest.parent.unwrap();
    // The case under test: the game has rewritten the checkpoint's SRAM.
    let hash = game::sha256(&original);
    assert_ne!(lineage.save_sha256, hash);
    assert_eq!(receipt(&export)["source_sram_sha256"], hash.as_str());

    // A branch of the branch leads back to the same import.
    let copy = fs::read_dir(branch.join("checkpoints"))
        .unwrap()
        .flatten()
        .find_map(|entry| entry.file_name().into_string().ok())
        .unwrap();
    let (second, _) = session::branch(branch, &copy, &root).unwrap();
    let second = session::Session::open(&second).unwrap();
    let again = second.export(&fs::read(&export).unwrap()).unwrap();
    assert_eq!(receipt(&again)["source_sram_sha256"], hash.as_str());

    // A cartridge with later progress is refused, whichever file is written.
    let mut newer = game::make_valid_yellow_save();
    newer[0] ^= 1;
    game::Game::Yellow.inspect_save(&newer).unwrap();
    let played_on = Arc::new(Mutex::new(newer.clone()));
    for file in [&export, &again] {
        let refused = cart_write(&rom, &played_on, file, &root.join("refused"), None);
        let refused = refused.unwrap_err();
        assert!(refused.contains("it has progress since"), "{refused}");
        assert!(!root.join("refused").exists());
    }
    assert_eq!(*played_on.lock().unwrap(), newer);

    // A branch from before the import was recorded asks its parent. With
    // another valid save in place of the parent's import, that is no answer,
    // and the cartridge that holds that save is not written.
    let mut older: session::Manifest =
        serde_json::from_slice(&fs::read(branch.join("session.json")).unwrap()).unwrap();
    (older.schema_version, older.source_save) = (3, None);
    fs::write(
        branch.join("session.json"),
        serde_json::to_vec(&older).unwrap(),
    )
    .unwrap();
    let old_export = || {
        let session = session::Session::open(branch).unwrap();
        session.export(&fs::read(&export).unwrap()).unwrap()
    };
    assert_eq!(receipt(&old_export())["source_sram_sha256"], hash.as_str());
    fs::write(parent.join("source.sav"), &newer).unwrap();
    let refused = cart_write(&rom, &played_on, &old_export(), &root.join("refused"), None);
    let refused = refused.unwrap_err();
    assert!(refused.contains("it has progress since"), "{refused}");

    // The cartridge the save came from takes it, after a backup.
    let cartridge = Arc::new(Mutex::new(original.clone()));
    let backup = root.join("backup");
    let plan = cart_write(&rom, &cartridge, &export, &backup, None).unwrap();
    assert_eq!(plan["written"], false);
    assert_eq!(plan["replaces_newer_progress"], false);
    assert_eq!(*cartridge.lock().unwrap(), original);
    let code = plan["confirm"].as_str().unwrap();
    let wrote = cart_write(&rom, &cartridge, &export, &backup, Some(code)).unwrap();
    assert_eq!(wrote["written"], true);
    assert_eq!(*cartridge.lock().unwrap(), fs::read(&export).unwrap());
    assert_eq!(fs::read(backup.join("cart-before.sav")).unwrap(), original);
    drop(second);
    fs::remove_dir_all(&root).unwrap();
}
