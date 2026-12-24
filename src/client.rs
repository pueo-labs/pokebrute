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
/// How long a request that publishes files may take.
const PUBLISH_LIMIT: Duration = Duration::from_secs(60);
/// How long a checkpoint may take: native state capture, then one publish.
const CHECKPOINT_LIMIT: Duration = Duration::from_secs(20);
/// How long a dropped client waits for the worker to save and exit: as long
/// as a publish may take, so slow storage is not cut off partway.
const EXIT_LIMIT: Duration = PUBLISH_LIMIT;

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
            watchdog: Some(watchdog),
        })
    }

    /// The session directory this worker owns.
    pub fn session(&self) -> &Path {
        &self.session
    }

    pub fn request(&mut self, command: Command) -> Result<Reply> {
        // Commands that publish files fsync several times; on slow storage
        // they get longer before the watchdog ends the worker mid-publish.
        let limit = match command {
            Command::Stop | Command::Export | Command::Flush => PUBLISH_LIMIT,
            // Mostly native work, then one publish.
            Command::Checkpoint { .. } => CHECKPOINT_LIMIT,
            _ => REQUEST_LIMIT,
        };
        *self.pending.lock().unwrap() = Some((Instant::now(), limit));
        let result = (|| {
            let input = self.input.as_mut().ok_or("Worker input is closed")?;
            serde_json::to_writer(&mut *input, &command)?;
            input.write_all(b"\n")?;
            input.flush()?;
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
        result
    }

    /// Whether the worker process is still running.
    pub fn alive(&mut self) -> bool {
        matches!(self.child.lock().unwrap().try_wait(), Ok(None))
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
