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
fn unknown_command_exits_2_and_points_to_help() {
    let output = bin().arg("bogus").output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let err = text(&output.stderr);
    assert!(err.contains("Unknown command 'bogus'"), "{err}");
    assert!(err.contains("Run pokebrute --help"), "{err}");
}
