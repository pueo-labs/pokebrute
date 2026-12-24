//! Ctrl-C during a long search: the first one asks it to stop and report, a
//! second one ends the program at once. One that follows within a second is
//! taken for the same request: `timeout` signals a program and then its whole
//! group.
//!
//! The library forbids unsafe code, so the signal handler lives in the
//! binary. On Windows Ctrl-C still ends the program at once; the hunt ledger
//! then holds all but about the last second.

#[cfg(unix)]
mod signals {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    static SEEN: AtomicU32 = AtomicU32::new(0);
    /// When the first one came, in milliseconds of the monotonic clock.
    static FIRST: AtomicU64 = AtomicU64::new(0);
    const SAME_REQUEST_MS: u64 = 1_000;
    const SIGNALS: [libc::c_int; 2] = [libc::SIGINT, libc::SIGTERM];

    fn now_ms() -> u64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime is async-signal-safe and `now` is valid for
        // the write.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
        // Never 0 on a running system by the time a search can start.
        u64::try_from(now.tv_sec).unwrap_or(0) * 1_000
            + u64::try_from(now.tv_nsec).unwrap_or(0) / 1_000_000
    }

    extern "C" fn note(_: libc::c_int) {
        let now = now_ms();
        if SEEN.fetch_add(1, Ordering::SeqCst) == 0 {
            FIRST.store(now, Ordering::SeqCst);
        } else if now.saturating_sub(FIRST.load(Ordering::SeqCst)) > SAME_REQUEST_MS {
            // SAFETY: _exit is async-signal-safe and does not return.
            unsafe { libc::_exit(130) }
        }
    }

    /// Restores the previous handling when dropped.
    pub struct Watch([Option<libc::sigaction>; 2]);

    pub fn watch() -> Watch {
        SEEN.store(0, Ordering::SeqCst);
        FIRST.store(u64::MAX, Ordering::SeqCst);
        Watch(SIGNALS.map(|signal| {
            let mut old = std::mem::MaybeUninit::<libc::sigaction>::uninit();
            // SAFETY: a zeroed sigaction is valid; its handler only touches
            // an atomic and may call _exit, both async-signal-safe, and the
            // pointers live for the calls. SA_RESTART keeps reads from the
            // workers going. sigaction fills `old` when it returns 0.
            unsafe {
                let mut new: libc::sigaction = std::mem::zeroed();
                new.sa_sigaction = note as extern "C" fn(libc::c_int) as libc::sighandler_t;
                new.sa_flags = libc::SA_RESTART;
                libc::sigemptyset(&mut new.sa_mask);
                (libc::sigaction(signal, &new, old.as_mut_ptr()) == 0).then(|| old.assume_init())
            }
        }))
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            for (signal, old) in SIGNALS.into_iter().zip(&self.0) {
                if let Some(old) = old {
                    // SAFETY: `old` was filled by the call that replaced it.
                    unsafe { libc::sigaction(signal, old, std::ptr::null_mut()) };
                }
            }
        }
    }

    pub fn requested() -> bool {
        SEEN.load(Ordering::SeqCst) > 0
    }

    pub fn leave_to_supervisor() {
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            for signal in SIGNALS {
                // SAFETY: SIG_IGN is a valid disposition for both signals.
                unsafe { libc::signal(signal, libc::SIG_IGN) };
            }
        }
    }
}

#[cfg(not(unix))]
mod signals {
    pub struct Watch;

    /// Nothing was taken over. This keeps one meaning for ending a watch.
    impl Drop for Watch {
        fn drop(&mut self) {}
    }

    pub fn watch() -> Watch {
        Watch
    }

    pub fn requested() -> bool {
        false
    }

    pub fn leave_to_supervisor() {}
}

/// Take Ctrl-C and SIGTERM over until the returned guard is dropped.
pub use signals::watch;

/// Whether either has arrived since `watch`.
pub use signals::requested;

/// In a worker: a terminal sends Ctrl-C to the supervisor and its workers
/// alike, and `timeout` does the same with SIGTERM. The supervisor decides, and a worker ends when its input closes,
/// after keeping the game's save.
pub use signals::leave_to_supervisor;
