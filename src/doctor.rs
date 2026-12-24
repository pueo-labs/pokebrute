//! Install check: native bridge, generated ROM, and optional desktop devices.
//! No commercial ROM is read.

use crate::runtime::{self, ABI_VERSION};
use pokebrute::{
    Result,
    client::Client,
    control::Owner,
    game::{self, observe::SNAPSHOT_BYTES},
    probe,
    protocol::{Command, FRAME_BYTES, MEMORY_BYTES, Segment},
};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
struct Report {
    ok: bool,
    checks: Vec<Check>,
}

#[derive(Serialize)]
struct Check {
    name: &'static str,
    status: &'static str,
    detail: String,
}

impl Check {
    fn ok(name: &'static str, detail: String) -> Self {
        Self {
            name,
            status: "ok",
            detail,
        }
    }

    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    fn warn(name: &'static str, detail: String) -> Self {
        Self {
            name,
            status: "warn",
            detail,
        }
    }

    fn fail(name: &'static str, detail: String) -> Self {
        Self {
            name,
            status: "fail",
            detail,
        }
    }
}

pub fn run(options: &BTreeMap<String, String>) -> Result<i32> {
    let bridge = bridge_check(options);
    let bridge_ok = bridge.status == "ok";
    let bridge_missing = !bridge_ok && bridge.detail.contains("not found");
    let bridge_detail = bridge.detail.clone();
    let mut checks = vec![bridge];
    if bridge_ok {
        checks.push(worker_check(&crate::backend(options)?));
    } else if bridge_missing {
        checks.push(Check {
            name: "worker",
            status: "skipped",
            detail: "skipped: native bridge not built".into(),
        });
    } else {
        checks.push(Check::fail("worker", format!("not run: {bridge_detail}")));
    }
    checks.extend(peripherals());
    checks.push(sessions_check());
    let ok = checks.iter().all(|check| check.status != "fail");
    if options.contains_key("--json") {
        println!("{}", serde_json::to_string_pretty(&Report { ok, checks })?);
    } else {
        let color = color_enabled();
        if ok {
            println!("Ready\n");
        } else if bridge_missing {
            println!("Not ready: native bridge not built\n");
        } else {
            println!("Not ready: check failures detected\n");
        }
        for check in &checks {
            let status = format_status(check.status, color);
            println!("{}: {} {}", check.name, status, check.detail);
        }
        if bridge_missing {
            println!();
            println!("Next step: build the native bridge with cmake, or pass --backend LIBRARY:");
            println!("  cmake -S native -B build/native -DCMAKE_BUILD_TYPE=Release");
            println!("  cmake --build build/native --config Release --parallel");
        }
    }
    Ok(if ok { 0 } else { 1 })
}

fn color_enabled() -> bool {
    use std::io::IsTerminal;
    std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn format_status(status: &str, color: bool) -> String {
    if !color {
        return status.to_string();
    }
    match status {
        "ok" => "\x1b[32mok\x1b[0m".to_string(),
        "warn" => "\x1b[33mwarn\x1b[0m".to_string(),
        "fail" => "\x1b[31mfail\x1b[0m".to_string(),
        "skipped" => "\x1b[2mskipped\x1b[0m".to_string(),
        other => other.to_string(),
    }
}

fn bridge_check(options: &BTreeMap<String, String>) -> Check {
    let verbose = options.contains_key("--verbose");
    let path = match crate::backend(options) {
        Ok(path) => path,
        Err(error) => {
            let detail = if verbose {
                format!("bridge not found: {error}")
            } else {
                "native bridge not found".into()
            };
            return Check::fail("bridge", detail);
        }
    };
    match runtime::describe(&path) {
        Ok(info) if info.abi == ABI_VERSION => {
            Check::ok("bridge", format!("abi {} engine {}", info.abi, info.engine))
        }
        Ok(info) => Check::fail(
            "bridge",
            format!(
                "ABI mismatch: bridge reports {}, this build requires {ABI_VERSION}",
                info.abi
            ),
        ),
        Err(error) => {
            let detail = if verbose {
                format!("bridge not found: {error}")
            } else {
                "native bridge not found".into()
            };
            Check::fail("bridge", detail)
        }
    }
}

fn worker_check(backend: &Path) -> Check {
    let executable = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => return Check::fail("worker", format!("worker spawn: {error}")),
    };
    let mut client = match Client::spawn_probe(&executable, backend, true) {
        Ok(client) => client,
        Err(error) => return Check::fail("worker", format!("worker spawn: {error}")),
    };
    let started = match client.request(Command::Control {
        owner: Owner::Agent,
    }) {
        Ok(reply) => reply,
        Err(error) => return Check::fail("worker", format!("worker spawn: {error}")),
    };
    if let Some(error) = &started.header.error {
        return Check::fail("worker", format!("worker spawn: {error}"));
    }
    let reply = match client.request(Command::Run {
        segments: vec![Segment {
            keys: 0,
            frames: probe::DOCTOR_FRAMES,
        }],
        epoch: started.header.epoch,
        owner: Owner::Agent,
        video: true,
        observe: true,
    }) {
        Ok(reply) => reply,
        Err(error) => return Check::fail("worker", format!("worker spawn: {error}")),
    };
    if let Some(error) = &reply.header.error {
        return Check::fail("worker", format!("frame check: {error}"));
    }
    let hash = game::sha256(&reply.pixels);
    if reply.pixels.len() != FRAME_BYTES || hash != probe::FRAME_SHA256 {
        return Check::fail("worker", format!("frame check: sha256 {hash}"));
    }
    let memory_ok = reply.memory.len() == MEMORY_BYTES
        && reply.memory[0] == probe::WRAM_SIGNATURE
        && reply.memory[SNAPSHOT_BYTES] == probe::WRAM_SIGNATURE
        && reply.memory[1].wrapping_add(1) == reply.memory[SNAPSHOT_BYTES + 1];
    if !memory_ok {
        let signature = reply.memory.first().copied().unwrap_or(0);
        let earlier = reply.memory.get(1).copied().unwrap_or(0);
        let later = reply.memory.get(SNAPSHOT_BYTES + 1).copied().unwrap_or(0);
        return Check::fail(
            "worker",
            format!("frame check: wram {signature:02x} counter {earlier} {later}"),
        );
    }
    if let Err(error) = client.stop() {
        return Check::fail("worker", format!("worker spawn: {error}"));
    }
    Check::ok(
        "worker",
        format!(
            "frames {} wram {:02x} sha256 {hash}",
            reply.header.frame,
            probe::WRAM_SIGNATURE
        ),
    )
}

#[cfg(feature = "desktop")]
fn peripherals() -> Vec<Check> {
    let audio = match crate::desktop::output_device() {
        Ok((name, rate)) => Check::ok("audio", format!("{name} {rate} Hz")),
        Err(error) => Check::warn("audio", error.to_string()),
    };
    let gamepad = match crate::desktop::gamepad_names() {
        Ok(names) if names.is_empty() => Check::warn("gamepad", "no gamepads".into()),
        Ok(names) => Check::ok("gamepad", names.join(", ")),
        Err(error) => Check::warn("gamepad", error.to_string()),
    };
    vec![audio, gamepad]
}

#[cfg(not(feature = "desktop"))]
fn peripherals() -> Vec<Check> {
    Vec::new()
}

fn sessions_check() -> Check {
    let root = session_root();
    let existed = root.exists();
    if let Err(error) = fs::create_dir_all(&root) {
        return Check::fail(
            "sessions",
            format!("not writable {}: {}", root.display(), game::io_text(&error)),
        );
    }
    // A fresh name, created new: a link planted at the name is never followed.
    let probe_file = root.join(format!(".doctor-write-{}", std::process::id()));
    let created = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_file)
        .and_then(|mut file| std::io::Write::write_all(&mut file, b"ok"));
    if let Err(error) = created {
        return Check::fail(
            "sessions",
            format!("not writable {}: {}", root.display(), game::io_text(&error)),
        );
    }
    let _ = fs::remove_file(&probe_file);
    let free = match free_bytes(&root) {
        Ok(bytes) => {
            let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            format!("free {:.1} GB", gb)
        }
        Err(error) => format!("free space unavailable: {}", game::io_text(&error)),
    };
    let prefix = if existed {
        format!("{}", root.display())
    } else {
        format!("created {}", root.display())
    };
    Check::ok("sessions", format!("{prefix} {free} writable"))
}

/// Where sessions live: `POKEBRUTE_SESSIONS`, or the application's data
/// directory.
pub(crate) fn session_root() -> PathBuf {
    if let Some(path) = std::env::var_os("POKEBRUTE_SESSIONS")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    data_sessions()
}

#[cfg(windows)]
fn data_sessions() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("pokebrute")
        .join("sessions")
}

#[cfg(not(windows))]
fn data_sessions() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .unwrap_or_else(|| PathBuf::from(".local").join("share"))
        .join("pokebrute")
        .join("sessions")
}

#[cfg(unix)]
fn free_bytes(path: &Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let mut buf = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `bytes` is a NUL-terminated directory path. On success, statvfs
    // has written a complete statvfs into `buf`.
    let rc = unsafe { libc::statvfs(bytes.as_ptr(), buf.as_mut_ptr()) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: statvfs returned success, so `buf` holds a complete value.
    let buf = unsafe { buf.assume_init() };
    Ok(buf
        .f_frsize
        .disk_count()
        .saturating_mul(buf.f_bavail.disk_count()))
}

#[cfg(unix)]
trait DiskCount {
    fn disk_count(self) -> u64;
}

#[cfg(unix)]
impl DiskCount for u64 {
    fn disk_count(self) -> u64 {
        self
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
impl DiskCount for u32 {
    fn disk_count(self) -> u64 {
        u64::from(self)
    }
}

#[cfg(windows)]
fn free_bytes(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16. `free` is the available-byte out parameter.
    let rc = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(free)
    }
}

#[cfg(windows)]
unsafe extern "system" {
    fn GetDiskFreeSpaceExW(
        directory: *const u16,
        available: *mut u64,
        total: *mut u64,
        total_free: *mut u64,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_check_handles_existing_and_missing_directories() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base =
            std::env::temp_dir().join(format!("pokebrute-doctor-test-{}-{id}", std::process::id()));

        // 1. Missing directory: doctor reports "created"
        let missing = base.join("missing_sessions");
        // SAFETY: Only executed in a test context.
        unsafe { std::env::set_var("POKEBRUTE_SESSIONS", &missing) };
        let check = sessions_check();
        assert_eq!(check.status, "ok");
        assert!(check.detail.starts_with("created "), "{:?}", check.detail);
        assert!(missing.is_dir());

        // 2. Existing directory: doctor does not say "created"
        let check_existing = sessions_check();
        assert_eq!(check_existing.status, "ok");
        assert!(
            !check_existing.detail.starts_with("created "),
            "{:?}",
            check_existing.detail
        );

        let _ = fs::remove_dir_all(&base);
        // SAFETY: Only executed in a test context.
        unsafe { std::env::remove_var("POKEBRUTE_SESSIONS") };
    }
}
