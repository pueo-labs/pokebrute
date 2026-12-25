//! First-run CLI messages. These do not boot a ROM or the native bridge.

use std::{fs, path::PathBuf, process::Command};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pokebrute"))
}

fn scratch() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "pokebrute-cli-{}-{}-{id}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn missing_rom_names_the_path() {
    let directory = scratch();
    let rom = directory.join("missing.gb");
    let save = directory.join("zero.sav");
    let output = bin()
        .args([
            "inspect",
            "--rom",
            rom.to_str().unwrap(),
            "--save",
            save.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let err = text(&output.stderr);
    assert!(!output.status.success());
    assert!(
        err.contains(&format!("Cannot read ROM {}:", rom.display())),
        "{err}"
    );
    assert!(!err.contains("os error"), "{err}");
    #[cfg(unix)]
    assert!(err.contains("No such file or directory"), "{err}");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn library_lists_an_unidentified_session_without_writing_anything() {
    let root = scratch();
    // A manifest that names Crystal beside a file that is not that ROM.
    let session = root.join("one");
    fs::create_dir_all(&session).unwrap();
    fs::write(
        session.join("session.json"),
        r#"{"schema_version":3,"session_id":"one","game_id":"crystal-en-1.1","rom_sha256":"fdcc3c8c43813cf8731fc037d2a6d191bac75439c34b24ba1c27526e6acdc8a2","source_save":null}"#,
    )
    .unwrap();
    fs::write(session.join("game.gb"), [0u8; 512]).unwrap();
    fs::create_dir_all(root.join("not-a-session")).unwrap();
    let output = bin()
        .args(["library", "--sessions", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let listed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(listed["schema_version"], 1);
    let sessions = listed["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 1);
    assert!(sessions[0]["problem"].is_string());
    assert!(sessions[0]["dex"].is_null());
    assert_eq!(sessions[0]["revisions"].as_array().unwrap().len(), 0);
    assert_eq!(sessions[0]["capabilities"].as_array().unwrap().len(), 0);
    let mut names: Vec<_> = fs::read_dir(&session)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["game.gb", "session.json"]);

    // A folder that does not exist is refused by name, and stays absent.
    let missing = root.join("missing");
    let output = bin()
        .args(["library", "--sessions", missing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("No sessions folder at"));
    assert!(!missing.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn smoke_on_an_ordinary_directory_does_not_write_a_lock() {
    let directory = scratch();
    let output = bin()
        .args(["smoke", "--session", directory.to_str().unwrap()])
        .output()
        .unwrap();
    let err = text(&output.stderr);
    assert!(!output.status.success());
    assert!(err.contains("not a PokeBrute session directory"), "{err}");
    assert!(err.contains("pokebrute prepare"), "{err}");
    assert!(err.contains(&directory.display().to_string()), "{err}");
    assert!(!err.contains("failed to fill whole buffer"), "{err}");
    assert_eq!(
        err.lines()
            .filter(|line| line.starts_with("PokéBrute:"))
            .count(),
        1,
        "{err}"
    );
    assert!(!directory.join("writer.lock").exists());
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn grind_save_is_a_flag_and_a_missing_option_is_named() {
    let directory = scratch();
    let output = bin()
        .args([
            "grind",
            "--session",
            directory.to_str().unwrap(),
            "--target-level",
            "5",
            "--save",
        ])
        .output()
        .unwrap();
    let err = text(&output.stderr);
    assert!(err.contains("not a PokeBrute session directory"), "{err}");
    assert!(!err.contains("requires a value"), "{err}");
    assert!(!directory.join("writer.lock").exists());

    let valued = bin()
        .args([
            "grind",
            "--session",
            directory.to_str().unwrap(),
            "--target-level",
            "5",
            "--save",
            "true",
        ])
        .output()
        .unwrap();
    let err = text(&valued.stderr);
    assert!(err.contains("not a PokeBrute session directory"), "{err}");

    let missing = bin().args(["inspect", "--rom"]).output().unwrap();
    let err = text(&missing.stderr);
    assert!(err.contains("--rom requires a value"), "{err}");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn version_and_help_describe_the_build() {
    let version = bin().arg("--version").output().unwrap();
    assert!(version.status.success(), "{}", text(&version.stderr));
    let stdout = text(&version.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")), "{stdout}");
    assert!(stdout.contains("commit "), "{stdout}");

    let help = bin().arg("--help").output().unwrap();
    assert!(help.status.success(), "{}", text(&help.stderr));
    let stdout = text(&help.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_VERSION")), "{stdout}");
    assert!(stdout.contains("doctor"), "{stdout}");
    assert!(stdout.contains("starter-search"), "{stdout}");
    for line in stdout.lines() {
        assert!(line.len() <= 80, "line exceeds 80 columns: {line}");
    }

    let cmd_help = bin().args(["starter-search", "--help"]).output().unwrap();
    assert!(cmd_help.status.success(), "{}", text(&cmd_help.stderr));
    let cmd_stdout = text(&cmd_help.stdout);
    assert!(
        cmd_stdout.contains("Usage: pokebrute starter-search"),
        "{cmd_stdout}"
    );
}

#[test]
fn unknown_options_exit_1_and_a_known_option_still_parses() {
    let cases = [
        ("doctor", "--jsno"),
        ("doctor", "--bogus"),
        ("inspect", "--bogus"),
        ("starter-search", "--targt"),
    ];
    for (command, option) in cases {
        for args in [vec![command, option], vec![command, option, "1"]] {
            let output = bin().args(&args).output().unwrap();
            assert_eq!(output.status.code(), Some(1), "{args:?}");
            let err = text(&output.stderr);
            assert_eq!(
                err.trim(),
                format!(
                    "PokéBrute: Unknown option {option} for '{command}'. Run pokebrute {command} --help."
                ),
                "{err}"
            );
            assert!(!err.contains("requires a value"), "{err}");
            assert!(text(&output.stdout).is_empty(), "{args:?}");
        }
    }

    let missing = bin().args(["inspect", "--rom"]).output().unwrap();
    let err = text(&missing.stderr);
    assert!(err.contains("--rom requires a value"), "{err}");
    assert!(!err.contains("Unknown option"), "{err}");

    let attempts = bin()
        .args(["starter-search", "--attempts", "1"])
        .output()
        .unwrap();
    let err = text(&attempts.stderr);
    assert!(err.contains("Missing --session"), "{err}");
    assert!(!err.contains("Unknown option"), "{err}");

    let directory = scratch();
    let json = bin()
        .env("POKEBRUTE_SESSIONS", &directory)
        .args(["doctor", "--json"])
        .output()
        .unwrap();
    let stdout = text(&json.stdout);
    assert!(
        stdout.contains("\"checks\""),
        "{stdout} {}",
        text(&json.stderr)
    );
    assert!(!text(&json.stderr).contains("Unknown option"), "{stdout}");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn play_matches_the_desktop_feature() {
    let help = text(&bin().arg("--help").output().unwrap().stdout);
    #[cfg(feature = "desktop")]
    {
        assert!(
            help.contains("Live desktop window with game view and controller handoff"),
            "{help}"
        );
        let usage = bin().args(["play", "--help"]).output().unwrap();
        assert!(usage.status.success(), "{}", text(&usage.stderr));
        assert!(text(&usage.stdout).contains("Usage: pokebrute play"));
        // Both are refused before a window opens.
        let missing = bin()
            .args(["play", "--sessions", "missing-folder"])
            .output()
            .unwrap();
        assert_eq!(missing.status.code(), Some(1));
        assert!(text(&missing.stderr).contains("No sessions folder at missing-folder"));
        let both = bin()
            .args(["play", "--session", "a", "--sessions", "b"])
            .output()
            .unwrap();
        assert_eq!(both.status.code(), Some(1));
        assert!(text(&both.stderr).contains("not both"));
    }
    #[cfg(not(feature = "desktop"))]
    {
        assert!(
            help.contains("Desktop window; rebuild with --features desktop"),
            "{help}"
        );
        assert!(!help.contains("Live desktop window"), "{help}");
        let play = bin()
            .args(["play", "--session", "missing"])
            .output()
            .unwrap();
        let err = text(&play.stderr);
        assert_eq!(play.status.code(), Some(2), "{err}");
        assert_eq!(
            err.trim(),
            "This build has no desktop window. Rebuild with `cargo build --features desktop`."
        );
        let help_flag = bin().args(["play", "--help"]).output().unwrap();
        assert_eq!(help_flag.status.code(), Some(2));
        assert_eq!(text(&help_flag.stderr).trim(), err.trim());
    }
}

#[test]
fn short_help_matches_long_help_and_names_defaults() {
    for command in [
        "doctor",
        "prepare",
        "play",
        "starter-search",
        "hunt",
        "grind",
        "library",
        "export",
        "recover",
        "mcp",
        "inspect",
        "smoke",
        "worker",
    ] {
        let long = bin().args([command, "--help"]).output().unwrap();
        let short = bin().args([command, "-h"]).output().unwrap();
        assert_eq!(long.status.code(), short.status.code(), "{command}");
        assert_eq!(text(&long.stdout), text(&short.stdout), "{command}");
        assert_eq!(text(&long.stderr), text(&short.stderr), "{command}");
    }

    let search = bin().args(["starter-search", "-h"]).output().unwrap();
    assert!(search.status.success(), "{}", text(&search.stderr));
    let search_text = text(&search.stdout);
    for phrase in [
        "Default: perfect",
        "through\n                5000000 delays",
        "--from-delay N",
        "64 with --target best",
        "0-15",
        "shiny",
        "cyndaquil",
        "Default: measured",
        "Only best",
        "Default: 1",
        "Default: none",
    ] {
        assert!(
            search_text.contains(phrase),
            "missing {phrase}\n{search_text}"
        );
    }
    for line in search_text.lines() {
        assert!(line.len() <= 80, "line exceeds 80 columns: {line}");
    }

    let grind = bin().args(["grind", "-h"]).output().unwrap();
    assert!(grind.status.success(), "{}", text(&grind.stderr));
    let grind_text = text(&grind.stdout);
    for phrase in [
        "Required.",
        "Default: 40",
        "Default: 100",
        "Default: off",
        "true",
    ] {
        assert!(
            grind_text.contains(phrase),
            "missing {phrase}\n{grind_text}"
        );
    }
    for line in grind_text.lines() {
        assert!(line.len() <= 80, "line exceeds 80 columns: {line}");
    }
}

#[test]
fn recover_reports_by_default_and_refuses_an_ordinary_directory() {
    let help = bin().args(["recover", "-h"]).output().unwrap();
    assert!(help.status.success(), "{}", text(&help.stderr));
    let help = text(&help.stdout);
    for phrase in ["--acknowledge", "Default: off", "Nothing is deleted"] {
        assert!(help.contains(phrase), "missing {phrase}\n{help}");
    }
    for line in help.lines() {
        assert!(line.len() <= 80, "line exceeds 80 columns: {line}");
    }
    let directory = scratch();
    for extra in [&[][..], &["--acknowledge"]] {
        let output = bin()
            .args(["recover", "--session", directory.to_str().unwrap()])
            .args(extra)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(text(&output.stderr).contains("not a PokeBrute session directory"));
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    }
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn unknown_command_exits_2_and_points_to_help() {
    let output = bin().arg("bogus").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let err = text(&output.stderr);
    assert!(err.contains("Unknown command 'bogus'"), "{err}");
    assert!(err.contains("Run pokebrute --help"), "{err}");
}

/// A message or a report that cannot be written is an error, not a panic: on
/// a full disk the thread that says so may hold a find.
#[test]
#[cfg(target_os = "linux")]
fn output_that_cannot_be_written_is_no_panic() {
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let said = bin().arg("nonsense").stderr(full()).status().unwrap();
    assert_eq!(said.code(), Some(2));
    let help = bin()
        .args(["hunt", "--help"])
        .stdout(full())
        .output()
        .unwrap();
    assert_eq!(help.status.code(), Some(1));
    let said = text(&help.stderr);
    assert!(said.contains("could not be written"), "{said}");
}

#[test]
fn an_error_never_sends_control_characters_to_the_terminal() {
    // Sets the title, and clears the screen in one character.
    let name = "missing\u{1b}]0;title\u{7}\u{9b}2J.gb";
    let inspect = bin()
        .args(["inspect", "--rom", name, "--save", "none.sav"])
        .output()
        .unwrap();
    let unknown = bin().arg(name).output().unwrap();
    for output in [inspect, unknown] {
        let err = text(&output.stderr);
        assert!(!output.status.success());
        assert!(err.contains("missing\\u{1b}]0;title\\u{7}"), "{err}");
        assert!(!err.trim_end().chars().any(char::is_control), "{err:?}");
    }
}

/// Arguments are kept as text, so another one is refused by name. It used to
/// end the program with a panic.
#[cfg(unix)]
#[test]
fn an_argument_that_is_not_utf8_is_named() {
    use std::os::unix::ffi::OsStrExt;
    let output = bin()
        .args(["library", "--sessions"])
        .arg(std::ffi::OsStr::from_bytes(b"/nowhere/\xff"))
        .output()
        .unwrap();
    let error = text(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{error}");
    assert!(
        error.contains(r#""/nowhere/\xFF" is not valid UTF-8"#),
        "{error}"
    );
}

/// The client says what the real worker says, not that a pipe broke.
#[test]
fn a_worker_that_cannot_open_its_session_says_why() {
    let nowhere = scratch();
    let mut client = pokebrute::client::Client::spawn(
        std::path::Path::new(env!("CARGO_BIN_EXE_pokebrute")),
        &nowhere,
        std::path::Path::new("none"),
    )
    .unwrap();
    let error = client
        .request(pokebrute::protocol::Command::Flush)
        .err()
        .unwrap()
        .to_string();
    let opened = pokebrute::session::Session::open(&nowhere).err().unwrap();
    assert_eq!(error, opened.to_string());
    drop(client);
    let _ = fs::remove_dir_all(nowhere);
}
