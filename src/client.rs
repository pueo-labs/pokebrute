use crate::{
    Result,
    protocol::{Command, Reply, read_reply_with},
};
use std::{
    io::{BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command as Process, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// How long an ordinary request may take before the worker is ended.
const REQUEST_LIMIT: Duration = Duration::from_secs(5);
/// How long a request that publishes files may take. A checkpoint is one: on
/// 2026-12-25 a disk busy with other work took more than 20 seconds to flush
/// one, twice, and that limit ended every worker of the search.
const PUBLISH_LIMIT: Duration = Duration::from_secs(60);
/// How long a dropped client waits for the worker to save and exit: as long
/// as a publish may take, so slow storage is not cut off partway.
const EXIT_LIMIT: Duration = PUBLISH_LIMIT;

/// Commands that publish files fsync; on slow storage they get longer before
/// the watchdog ends the worker mid-publish. So does the first request, which
/// waits for the worker to open its session: that flushes directories and
/// hashes the ROM.
fn limit(command: &Command, opened: bool) -> Duration {
    match command {
        Command::Stop | Command::Export | Command::Flush | Command::Checkpoint { .. } => {
            PUBLISH_LIMIT
        }
        _ if !opened => PUBLISH_LIMIT,
        _ => REQUEST_LIMIT,
    }
}

pub struct Client {
    session: std::path::PathBuf,
    child: Arc<Mutex<Child>>,
    /// None once closed, which asks the worker to save and exit.
    input: Option<ChildStdin>,
    /// None once dropped, so a worker blocked writing a reply is not stuck.
    output: Option<BufReader<ChildStdout>>,
    /// When the outstanding request started, and how long it may take.
    pending: Arc<Mutex<Option<(Instant, Duration)>>>,
    running: Arc<AtomicBool>,
    /// The worker has answered once, so its session is open.
    opened: bool,
    /// A request got no reply.
    broken: bool,
    /// The session's newest revision as the last reply stated it.
    revision: Option<u64>,
    watchdog: Option<thread::JoinHandle<()>>,
}

impl Client {
    pub fn spawn(executable: &Path, session: &Path, backend: &Path) -> Result<Self> {
        Self::spawn_with(executable, Some(session), backend, true)
    }

    /// A worker without video rendering for searches; it refuses pixel requests.
    pub fn spawn_headless(executable: &Path, session: &Path, backend: &Path) -> Result<Self> {
        Self::spawn_with(executable, Some(session), backend, false)
    }

    /// Boot the generated probe ROM. There is no session directory.
    pub fn spawn_probe(executable: &Path, backend: &Path, video: bool) -> Result<Self> {
        Self::spawn_with(executable, None, backend, video)
    }

    /// Operating-system id of the worker process.
    pub fn process_id(&self) -> u32 {
        self.child.lock().unwrap().id()
    }

    fn spawn_with(
        executable: &Path,
        session: Option<&Path>,
        backend: &Path,
        video: bool,
    ) -> Result<Self> {
        let mut process = Process::new(executable);
        // Native helpers do not need provider keys or the supervisor's service
        // configuration. Inherit only OS/locale/temp settings, not all variables.
        process.env_clear();
        for name in [
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
        ] {
            if let Some(value) = std::env::var_os(name) {
                process.env(name, value);
            }
        }
        process.arg("worker");
        if let Some(session) = session {
            process.arg("--session").arg(session);
        } else {
            process.arg("--probe");
        }
        process
            .arg("--backend")
            .arg(backend)
            .arg("--video")
            .arg(if video { "on" } else { "off" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            process.creation_flags(0x08000000); // CREATE_NO_WINDOW for the helper.
        }
        let mut child = process.spawn()?;
        let input = child.stdin.take().ok_or("Missing worker input pipe")?;
        let output = BufReader::new(child.stdout.take().ok_or("Missing worker output pipe")?);
        let child = Arc::new(Mutex::new(child));
        let pending = Arc::new(Mutex::new(None::<(Instant, Duration)>));
        let running = Arc::new(AtomicBool::new(true));
        let watchdog = {
            let child = Arc::clone(&child);
            let pending = Arc::clone(&pending);
            let running = Arc::clone(&running);
            thread::spawn(move || {
                while running.load(Ordering::Acquire) {
                    let expired = pending
                        .lock()
                        .unwrap()
                        .is_some_and(|(start, limit)| start.elapsed() > limit);
                    if expired {
                        // Without this line an ended worker looks the same as
                        // one that crashed or was killed from outside.
                        eprintln!("PokéBrute: a worker did not answer in time and was ended");
                        let _ = child.lock().unwrap().kill();
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            })
        };
        Ok(Self {
            session: session.unwrap_or(Path::new("")).to_owned(),
            child,
            input: Some(input),
            output: Some(output),
            pending,
            running,
            opened: false,
            broken: false,
            revision: None,
            watchdog: Some(watchdog),
        })
    }

    /// The session directory this worker owns.
    pub fn session(&self) -> &Path {
        &self.session
    }

    /// The session's newest revision when the worker last replied, or None
    /// when the last request got no reply. The worker holds the session's
    /// writer lock, so no other writer's save is counted.
    pub fn revision(&self) -> Option<u64> {
        self.revision
    }

    pub fn request(&mut self, command: Command) -> Result<Reply> {
        let limit = limit(&command, self.opened);
        *self.pending.lock().unwrap() = Some((Instant::now(), limit));
        let result = (|| {
            let input = self.input.as_mut().ok_or("Worker input is closed")?;
            let sent = serde_json::to_vec(&command)
                .map_err(std::io::Error::from)
                .and_then(|line| input.write_all(&[&line, &b"\n"[..]].concat()))
                .and_then(|()| input.flush());
            // A worker that ended closed its input, and its reason can still
            // be there to read.
            if let Err(error) = sent
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(error.into());
            }
            let pending = &self.pending;
            read_reply_with(
                self.output.as_mut().ok_or("Worker output is closed")?,
                || {
                    // The emulated frames are done and the game's save is being
                    // published. A slow disk must not end the worker partway.
                    *pending.lock().unwrap() = Some((Instant::now(), limit.max(PUBLISH_LIMIT)));
                },
            )
        })();
        *self.pending.lock().unwrap() = None;
        self.broken |= result.is_err();
        self.revision = result.as_ref().ok().map(|reply| reply.header.revision);
        let result = result.map_err(|error| self.ended(error));
        self.opened |= result.is_ok();
        result
    }

    /// What to say of a request that got no reply. A worker that could say
    /// why it ended has. Of any other, its closed pipe says nothing useful.
    fn ended(
        &self,
        error: Box<dyn std::error::Error + Send + Sync>,
    ) -> Box<dyn std::error::Error + Send + Sync> {
        if error.downcast_ref::<std::io::Error>().is_none() {
            return error;
        }
        let when = if self.opened {
            "before it answered"
        } else {
            "before its first answer"
        };
        // The process can take a moment longer than its output.
        for _ in 0..50 {
            if let Ok(Some(status)) = self.child.lock().unwrap().try_wait() {
                return format!("The game worker ended {when} ({status})").into();
            }
            thread::sleep(Duration::from_millis(10));
        }
        format!("The game worker closed its output {when}").into()
    }

    /// Whether the worker still answers. A request that got no reply settles
    /// it: the process can take a moment longer to be reaped, or can still
    /// run with its output closed.
    pub fn alive(&mut self) -> bool {
        !self.broken && matches!(self.child.lock().unwrap().try_wait(), Ok(None))
    }

    pub fn stop(&mut self) -> Result<()> {
        let reply = self.request(Command::Stop)?;
        if let Some(error) = reply.header.error.or(reply.header.save_error) {
            return Err(error.into());
        }
        // Keep the watchdog active until the process exits, including native
        // deinitialization. Drop remains the bounded crash fallback.
        *self.pending.lock().unwrap() = Some((Instant::now(), REQUEST_LIMIT));
        loop {
            let status = self.child.lock().unwrap().try_wait()?;
            if let Some(status) = status {
                *self.pending.lock().unwrap() = None;
                if !status.success() {
                    return Err("Worker failed during shutdown".into());
                }
                return Ok(());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Release);
        // Closing input asks the worker to publish a valid in-game save and
        // exit; killing it at once would lose a save made moments ago. A
        // worker that does not exit in time is killed.
        drop(self.input.take());
        // A worker blocked writing a reply nobody reads gets a broken pipe
        // instead, and still publishes on its error path.
        drop(self.output.take());
        let deadline = Instant::now() + EXIT_LIMIT;
        let mut child = self.child.lock().unwrap();
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        if let Some(watchdog) = self.watchdog.take() {
            let _ = watchdog.join();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A stand-in worker, run through `sh` by its shebang line.
    fn stand_in(name: &str, script: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::temp_dir().join(format!("pokebrute-{name}-{}", std::process::id()));
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn a_checkpoint_gets_as_long_as_any_other_publish() {
        let frames = Command::Run {
            segments: vec![],
            epoch: 1,
            owner: crate::control::Owner::Agent,
            video: false,
            observe: false,
        };
        let checkpoint = Command::Checkpoint {
            label: "x".into(),
            epoch: 1,
            owner: crate::control::Owner::Agent,
        };
        assert_eq!(limit(&checkpoint, true), PUBLISH_LIMIT);
        assert_eq!(limit(&Command::Export, true), PUBLISH_LIMIT);
        assert_eq!(limit(&frames, true), REQUEST_LIMIT);
        assert_eq!(limit(&frames, false), PUBLISH_LIMIT);
    }

    #[test]
    fn a_worker_that_stops_answering_is_not_alive_while_its_process_remains() {
        // Close stdout and stay alive until stdin closes on drop, avoiding a
        // race with a fixed sleep under parallel test load.
        let worker = stand_in("silent", "exec >&-\nexec cat >/dev/null");
        // Another test's fork can hold the file open for writing a moment.
        let mut client = (0..50)
            .find_map(|_| {
                Client::spawn_probe(&worker, Path::new("none"), false)
                    .inspect_err(|_| thread::sleep(Duration::from_millis(20)))
                    .ok()
            })
            .unwrap();
        assert!(client.alive());
        let control = Command::Control {
            owner: crate::control::Owner::Agent,
        };
        let error = client.request(control).err().unwrap().to_string();
        assert!(
            error.contains("closed its output before its first"),
            "{error}"
        );
        let running = client.child.lock().unwrap().try_wait().unwrap().is_none();
        assert!(running, "the process outlives its closed output");
        assert!(!client.alive());
        drop(client);
        std::fs::remove_file(worker).unwrap();
    }

    #[test]
    fn a_worker_that_ends_first_is_reported_in_its_own_words() {
        // The frame `protocol::write_ended` writes, and nothing at all. The
        // pause lets the process end before it is asked anything.
        let told = r"printf '\377\377\377\377\007\000\000\000no disk'; exit 1";
        for (name, script, said) in [
            ("told", told, "no disk"),
            (
                "mute",
                "exit 3",
                "The game worker ended before its first answer (exit status: 3)",
            ),
        ] {
            let worker = stand_in(name, script);
            let mut client = (0..50)
                .find_map(|_| {
                    Client::spawn_probe(&worker, Path::new("none"), false)
                        .inspect_err(|_| thread::sleep(Duration::from_millis(20)))
                        .ok()
                })
                .unwrap();
            thread::sleep(Duration::from_millis(100));
            let error = client.request(Command::Flush).err().unwrap().to_string();
            assert_eq!(error, said);
            assert!(!client.alive());
            drop(client);
            std::fs::remove_file(worker).unwrap();
        }
    }
}
