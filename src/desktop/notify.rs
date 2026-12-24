//! A local desktop notification for a finished long task. It runs the
//! system's own notifier as a child process: no network, no new dependency,
//! and nothing happens when the host has none.

use std::{
    process::{Command, Stdio},
    thread,
};

/// Program and arguments for this host. `text` is composed by the app from
/// fixed words and numbers; it is always passed as one argument.
fn command(text: &str) -> Option<(&'static str, Vec<String>)> {
    if cfg!(target_os = "linux") {
        Some((
            "notify-send",
            vec![
                "--app-name=PokéBrute".into(),
                "PokéBrute".into(),
                text.into(),
            ],
        ))
    } else if cfg!(target_os = "macos") {
        Some((
            "osascript",
            vec![
                "-e".into(),
                "on run argv".into(),
                "-e".into(),
                "display notification (item 1 of argv) with title \"PokéBrute\"".into(),
                "-e".into(),
                "end run".into(),
                text.into(),
            ],
        ))
    } else {
        None
    }
}

/// Show `text`. Returns at once; a missing notifier is not an error, because
/// the window already shows the same result.
pub fn show(text: &str) {
    if cfg!(test) {
        return;
    }
    let Some((program, arguments)) = command(text) else {
        return;
    };
    let child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Ok(mut child) = child {
        // Reap it without holding the caller.
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_is_one_argument() {
        if let Some((_, arguments)) = command("A shiny; $(true) \"x\"") {
            assert_eq!(arguments.last().unwrap(), "A shiny; $(true) \"x\"");
        }
    }
}
