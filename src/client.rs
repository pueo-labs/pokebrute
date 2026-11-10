use crate::{
    Result,
    protocol::{Command, Reply, read_reply},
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

pub struct Client {
    session: std::path::PathBuf,
    child: Arc<Mutex<Child>>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pending: Arc<Mutex<Option<Instant>>>,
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
        let pending = Arc::new(Mutex::new(None::<Instant>));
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
                        .is_some_and(|start| start.elapsed() > Duration::from_secs(5));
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
            input,
            output,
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
        *self.pending.lock().unwrap() = Some(Instant::now());
        let result = (|| {
            serde_json::to_writer(&mut self.input, &command)?;
            self.input.write_all(b"\n")?;
            self.input.flush()?;
            read_reply(&mut self.output)
        })();
        *self.pending.lock().unwrap() = None;
        result
    }

    pub fn stop(&mut self) -> Result<()> {
        let reply = self.request(Command::Stop)?;
        if let Some(error) = reply.header.error.or(reply.header.save_error) {
            return Err(error.into());
        }
        // Keep the watchdog active until the process exits, including native
        // deinitialization. Drop remains the bounded crash fallback.
        *self.pending.lock().unwrap() = Some(Instant::now());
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
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        if let Some(watchdog) = self.watchdog.take() {
            let _ = watchdog.join();
        }
    }
}
