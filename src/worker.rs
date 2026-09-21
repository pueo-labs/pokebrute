use crate::runtime::{PIXELS, Runtime};
use pokebrute::{
    Result,
    control::{Control, Owner},
    session::Session,
};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command as Process, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Command {
    Control {
        owner: Owner,
    },
    Step {
        frames: u32,
        keys: u8,
        epoch: u64,
        owner: Owner,
    },
    Export,
    Stop,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Header {
    pub protocol: u32,
    pub frame: u64,
    pub epoch: u64,
    pub owner: Owner,
    pub title_byte: u8,
    pub pixel_bytes: usize,
    pub export: Option<String>,
    pub error: Option<String>,
}

pub struct Reply {
    pub header: Header,
    pub pixels: Vec<u8>,
}

fn send(writer: &mut impl Write, header: &Header, pixels: &[u8]) -> Result<()> {
    let json = serde_json::to_vec(header)?;
    if json.len() > 4096 {
        return Err("Worker response metadata is too large".into());
    }
    writer.write_all(&(json.len() as u32).to_le_bytes())?;
    writer.write_all(&json)?;
    writer.write_all(pixels)?;
    writer.flush()?;
    Ok(())
}

fn receive(reader: &mut impl Read) -> Result<Reply> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > 4096 {
        return Err("Invalid worker metadata length".into());
    }
    let mut json = vec![0; length];
    reader.read_exact(&mut json)?;
    let header: Header = serde_json::from_slice(&json)?;
    if header.protocol != 1 || (header.pixel_bytes != 0 && header.pixel_bytes != PIXELS) {
        return Err("Invalid worker protocol or frame dimensions".into());
    }
    let mut pixels = vec![0; header.pixel_bytes];
    reader.read_exact(&mut pixels)?;
    Ok(Reply { header, pixels })
}

pub fn run(session_path: &Path, backend: &Path) -> Result<()> {
    let session = Session::open(session_path)?;
    let mut runtime = Runtime::open(backend, &session.rom, &session.save)?;
    let mut control = Control::default();
    let mut frame = 0;
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        if (&mut input).take(4097).read_line(&mut line)? == 0 {
            break;
        }
        if line.len() > 4096 || !line.ends_with('\n') {
            return Err("Worker command is truncated or too large".into());
        }
        let command: Command = serde_json::from_str(&line)?;
        let mut pixels = Vec::new();
        let mut export = None;
        let mut error = None;
        match command {
            Command::Control { owner } => {
                control.transition(owner);
            }
            Command::Step {
                frames,
                keys,
                epoch,
                owner,
            } => {
                if frames > 120 || !control.accepts(owner, epoch) {
                    error = Some(
                        "Rejected stale authority, paused state, or excessive frame budget".into(),
                    );
                } else {
                    pixels = runtime.step(keys, frames)?;
                    frame += u64::from(frames);
                }
            }
            Command::Export => match session.export(&runtime.save()?) {
                Ok(path) => export = Some(path.to_string_lossy().into_owned()),
                Err(reason) => error = Some(reason.to_string()),
            },
            Command::Stop => break,
        }
        send(
            &mut output,
            &Header {
                protocol: 1,
                frame,
                epoch: control.epoch(),
                owner: control.owner(),
                title_byte: runtime.read8(0x134),
                pixel_bytes: pixels.len(),
                export,
                error,
            },
            &pixels,
        )?;
    }
    Ok(())
}

pub struct Client {
    child: Arc<Mutex<Child>>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pending: Arc<Mutex<Option<Instant>>>,
    running: Arc<AtomicBool>,
    watchdog: Option<thread::JoinHandle<()>>,
}

impl Client {
    pub fn spawn(session: &Path, backend: &Path) -> Result<Self> {
        let mut process = Process::new(std::env::current_exe()?);
        process
            .arg("worker")
            .arg("--session")
            .arg(session)
            .arg("--backend")
            .arg(backend)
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
                    if pending
                        .lock()
                        .unwrap()
                        .is_some_and(|start| start.elapsed() > Duration::from_secs(5))
                    {
                        let _ = child.lock().unwrap().kill();
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            })
        };
        Ok(Self {
            child,
            input,
            output,
            pending,
            running,
            watchdog: Some(watchdog),
        })
    }

    pub fn request(&mut self, command: Command) -> Result<Reply> {
        *self.pending.lock().unwrap() = Some(Instant::now());
        let result = (|| {
            serde_json::to_writer(&mut self.input, &command)?;
            self.input.write_all(b"\n")?;
            self.input.flush()?;
            receive(&mut self.output)
        })();
        *self.pending.lock().unwrap() = None;
        result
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_oversized_and_truncated_worker_packets() {
        assert!(receive(&mut &5000u32.to_le_bytes()[..]).is_err());
        assert!(receive(&mut &4u32.to_le_bytes()[..]).is_err());
    }
}
