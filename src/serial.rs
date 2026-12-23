//! Serial transport for the GB Operator reader.
//!
//! The library forbids unsafe code and the standard library cannot set a
//! terminal to raw mode, so this POSIX transport lives in the binary. The
//! protocol itself is safe code in `pokebrute::cart`.

use pokebrute::{Result, cart::Transport};
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub struct Serial {
    file: File,
}

impl Serial {
    /// Open the port raw at 115200 8N1 without flow control, as Playback
    /// does. The baud rate is nominal on a USB CDC-ACM device.
    pub fn open(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY | libc::O_NONBLOCK)
            .open(path)
            .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
                if error.raw_os_error() == Some(libc::EBUSY) {
                    format!(
                        "The reader at {} is in use by another program (another pokebrute, or Playback); close it and try again",
                        path.display()
                    )
                    .into()
                } else if error.kind() == std::io::ErrorKind::PermissionDenied {
                    format!(
                        "No permission to open {}. Allow your user to use the reader (docs/development.md, GB Operator).",
                        path.display()
                    )
                    .into()
                } else {
                    format!("Could not open {}: {error}", path.display()).into()
                }
            })?;
        let fd = file.as_raw_fd();
        let mut settings = std::mem::MaybeUninit::<libc::termios>::uninit();
        // SAFETY: fd is an open descriptor owned by `file`, and tcgetattr
        // fully initializes `settings` when it returns 0.
        if unsafe { libc::tcgetattr(fd, settings.as_mut_ptr()) } != 0 {
            return Err(format!("{} is not a serial port", path.display()).into());
        }
        // SAFETY: tcgetattr returned 0 above, so `settings` is initialized.
        let mut settings = unsafe { settings.assume_init() };
        // SAFETY: `settings` is a valid termios value; these functions only
        // modify the struct they are given.
        unsafe {
            libc::cfmakeraw(&mut settings);
            libc::cfsetispeed(&mut settings, libc::B115200);
            libc::cfsetospeed(&mut settings, libc::B115200);
        }
        settings.c_cflag |= libc::CLOCAL | libc::CREAD;
        settings.c_cflag &= !(libc::CSTOPB | libc::PARENB | libc::CRTSCTS);
        settings.c_cc[libc::VMIN] = 0;
        settings.c_cc[libc::VTIME] = 0;
        // SAFETY: fd is open and `settings` is a valid termios value.
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &settings) } != 0 {
            return Err(format!("Could not configure {}", path.display()).into());
        }
        // One process at a time: a second pokebrute, Playback, or a modem
        // prober could otherwise interleave bytes into a save write.
        // TIOCEXCL refuses later opens; one already open is found below.
        // SAFETY: fd is open; TIOCEXCL takes no argument.
        if unsafe { libc::ioctl(fd, libc::TIOCEXCL as _) } != 0 {
            return Err(format!("Could not take {} for this process alone", path.display()).into());
        }
        if let Some(holder) = other_holder(path) {
            return Err(format!(
                "The reader at {} is already open in another program ({holder}); close it and try again",
                path.display()
            )
            .into());
        }
        // Start from a quiet line: drop anything left from an earlier run.
        // SAFETY: fd is an open terminal.
        unsafe { libc::tcflush(fd, libc::TCIOFLUSH) };
        Ok(Self { file })
    }

    fn wait(&self, events: libc::c_short, deadline: Instant) -> Result<bool> {
        let left = deadline.saturating_duration_since(Instant::now());
        let mut poll = libc::pollfd {
            fd: self.file.as_raw_fd(),
            events,
            revents: 0,
        };
        let millis = libc::c_int::try_from(left.as_millis()).unwrap_or(libc::c_int::MAX);
        // SAFETY: `poll` points to one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut poll, 1, millis) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::Interrupted {
                return Ok(false);
            }
            return Err(error.into());
        }
        if poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            return Err("The reader was disconnected".into());
        }
        Ok(ready > 0)
    }
}

/// Another process that has `port` open, by its command name. Linux only:
/// elsewhere TIOCEXCL alone guards later opens.
fn other_holder(port: &Path) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let target = std::fs::canonicalize(port).ok()?;
        let me = std::process::id().to_string();
        for process in std::fs::read_dir("/proc").ok()?.flatten() {
            let pid = process.file_name().to_string_lossy().into_owned();
            if pid == me || !pid.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            let Ok(fds) = std::fs::read_dir(process.path().join("fd")) else {
                continue;
            };
            if fds
                .flatten()
                .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|link| link == target))
            {
                let name = std::fs::read_to_string(process.path().join("comm")).unwrap_or_default();
                return Some(format!("{} pid {pid}", name.trim()));
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = port;
        None
    }
}

/// Run `f` with Ctrl-C, Ctrl-\\, Ctrl-Z, SIGTERM, and SIGHUP held until it returns, so a save
/// write is not cut off halfway by a keypress. Held signals arrive after.
pub fn signals_held<T>(f: impl FnOnce() -> T) -> T {
    let mut set = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    let mut old = std::mem::MaybeUninit::<libc::sigset_t>::uninit();
    // SAFETY: sigemptyset initializes `set`; sigaddset and sigprocmask take
    // valid pointers to sigset_t values that live for these calls.
    let held = unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        for signal in [
            libc::SIGINT,
            libc::SIGTERM,
            libc::SIGHUP,
            libc::SIGQUIT,
            libc::SIGTSTP,
        ] {
            libc::sigaddset(set.as_mut_ptr(), signal);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, set.as_ptr(), old.as_mut_ptr()) == 0
    };
    let result = f();
    if held {
        // SAFETY: `old` was filled by the successful pthread_sigmask above.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, old.as_ptr(), std::ptr::null_mut()) };
    }
    result
}

impl Transport for Serial {
    fn discard_output(&mut self) {
        // SAFETY: the descriptor is open for the life of `self`.
        unsafe { libc::tcflush(self.file.as_raw_fd(), libc::TCOFLUSH) };
    }

    fn write(&mut self, bytes: &[u8], timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        let mut sent = 0;
        while sent < bytes.len() {
            if Instant::now() >= deadline {
                return Err("Timed out writing to the reader".into());
            }
            if !self.wait(libc::POLLOUT, deadline)? {
                continue;
            }
            match self.file.write(&bytes[sent..]) {
                Ok(count) => sent += count,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn read(&mut self, len: usize, timeout: Duration) -> Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut data = vec![0u8; len];
        let mut filled = 0;
        while filled < len && Instant::now() < deadline {
            if !self.wait(libc::POLLIN, deadline)? {
                continue;
            }
            match self.file.read(&mut data[filled..]) {
                Ok(0) => return Err("The reader was disconnected".into()),
                Ok(count) => filled += count,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
        }
        data.truncate(filled);
        Ok(data)
    }
}

/// The reader's serial device: on Linux the tty whose USB parent has the
/// GB Operator's vendor and product id.
pub fn find() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let id = |path: &Path, name: &str| {
            std::fs::read_to_string(path.join(name))
                .ok()
                .and_then(|text| u16::from_str_radix(text.trim(), 16).ok())
        };
        let mut found = Vec::new();
        for entry in std::fs::read_dir("/sys/class/tty")?.flatten() {
            // ttyACMn/device is the USB interface; its parent is the device.
            let Ok(interface) = std::fs::canonicalize(entry.path().join("device")) else {
                continue;
            };
            let Some(device) = interface.parent() else {
                continue;
            };
            if id(device, "idVendor") == Some(pokebrute::cart::VENDOR_ID)
                && id(device, "idProduct") == Some(pokebrute::cart::PRODUCT_ID)
            {
                found.push(Path::new("/dev").join(entry.file_name()));
            }
        }
        match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err("No GB Operator found. Plug it in, or name its port with --port.".into()),
            _ => Err("More than one GB Operator found; name one with --port.".into()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("Finding the reader is implemented on Linux; name its port with --port (on macOS, /dev/cu.usbmodem...).".into())
    }
}
