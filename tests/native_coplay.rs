//! What the co-play commands leave behind on the real Yellow ROM.
use pokebrute::session;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("pokebrute-coplay-{label}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn grind(session: &Path, arguments: &[&str]) -> (Option<i32>, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(["grind", "--save", "--session"])
        .arg(session)
        .args(arguments)
        .output()
        .unwrap();
    let report = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("no report: {}", String::from_utf8_lossy(&output.stderr)));
    (output.status.code(), report)
}

#[test]
#[ignore = "Requires the private Yellow fixtures and POKEBRUTE_BACKEND; see docs/development.md"]
fn a_grind_that_hands_back_reports_and_saves_nothing() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow");
    let scratch = Scratch::new("handback");
    let prepare = || {
        session::prepare(
            &fixture.join("yellow.gb"),
            Some(&fixture.join("progress.sav")),
            &scratch.0,
        )
        .unwrap()
    };
    let saved = |directory: &Path| fs::read_dir(directory.join("revisions")).unwrap().count();

    // Never healing ends in a faint, and saving after one used to play on
    // through the blackout and keep it.
    let session = prepare();
    let limits = ["--target-level", "100", "--heal-below", "0"];
    let (code, report) = grind(&session, &limits);
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(report["handback"], "the lead fainted", "{report}");
    assert_eq!(report["saved"], false);
    assert!(report["not_saved"].as_str().unwrap().contains("fainted"));
    assert!(report["export"].is_null() && report["report"]["battles"].as_u64() > Some(0));
    assert_eq!(saved(&session), 0);

    // The fixture's bag has no Poke Balls. The report used to be lost.
    let session = prepare();
    let (code, report) = grind(&session, &["--target-level", "100", "--wild", "catch"]);
    assert_eq!(code, Some(0), "{report}");
    assert_eq!(report["handback"], "no Poke Balls for the catch policy");
    assert_eq!((&report["saved"], saved(&session)), (&false.into(), 0));

    // A run that ends by itself is still saved and exported.
    let session = prepare();
    let limits = ["--target-level", "100", "--max-battles", "1"];
    let (code, report) = grind(&session, &limits);
    assert_eq!(code, Some(0), "{report}");
    assert!(report["handback"].is_null() && report["not_saved"].is_null());
    assert_eq!((&report["saved"], saved(&session)), (&true.into(), 1));
    assert!(Path::new(report["export"].as_str().unwrap()).is_file());
}

/// A walk that hands the controller back with a wild battle open leaves the
/// game as it was saved before.
#[test]
#[ignore = "Requires the private Yellow fixtures and POKEBRUTE_BACKEND; see docs/development.md"]
fn a_walk_that_hands_back_saves_nothing() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow");
    let scratch = Scratch::new("walk");
    let session = session::prepare(
        &fixture.join("yellow.gb"),
        Some(&fixture.join("progress.sav")),
        &scratch.0,
    )
    .unwrap();
    // The bag has no Poke Balls, so the first wild battle ends a walk. A
    // walk that met none arrives and is saved, and is then walked back.
    let (_, report) = grind(&session, &["--target-level", "100", "--max-battles", "0"]);
    assert_eq!(report["saved"], true, "{report}");
    let mut saves = 1;
    for to in ["viridian-city", "route-1"].into_iter().cycle().take(20) {
        let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
            .args(["travel", "--save", "--wild", "catch", "--to", to])
            .arg("--session")
            .arg(&session)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect(&error);
        assert_eq!(output.status.code(), Some(0), "{error}");
        let arrived = report["arrived"] == true;
        saves += usize::from(arrived);
        assert_eq!(report["saved"], arrived, "{report}");
        let revisions = fs::read_dir(session.join("revisions")).unwrap().count();
        assert_eq!(revisions, saves);
        if !arrived {
            assert_eq!(report["handback"], "no Poke Balls for the catch policy");
            assert!(report["not_saved"].as_str().unwrap().contains("Balls"));
            return;
        }
    }
    panic!("no wild battle in twenty walks");
}

/// The file size limit stands in for a full disk: the ROM cannot be copied.
#[test]
#[cfg(unix)]
#[ignore = "Requires the private Yellow fixtures; see docs/development.md"]
fn a_prepare_that_cannot_write_leaves_no_folder() {
    let rom = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new("full");
    let sessions = scratch.0.join("sessions");
    let output = Command::new("sh")
        .args(["-c", "trap '' XFSZ; ulimit -f 256; exec \"$@\"", "sh"])
        .arg(env!("CARGO_BIN_EXE_pokebrute"))
        .arg("prepare")
        .arg("--rom")
        .arg(&rom)
        .arg("--sessions")
        .arg(&sessions)
        .output()
        .unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{error}");
    assert!(error.contains("game.gb"), "the file is not named: {error}");
    assert_eq!(fs::read_dir(&sessions).unwrap().count(), 0);
}

/// Every run used to leave a copy of the session behind. The delay in the
/// report replays the best from this session, so the copy is not needed.
#[test]
#[ignore = "Requires the private Yellow ROM and POKEBRUTE_BACKEND; see docs/development.md"]
fn an_unmet_search_leaves_no_copy_and_its_best_can_still_be_kept() {
    let rom = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new("unmet");
    let session = session::prepare(&rom, None, &scratch.0).unwrap();
    let run = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
            .args(["starter-search", "--session"])
            .arg(&session)
            .args(arguments)
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect(&error);
        (output.status.code(), report, error)
    };
    // A delay past the last one is refused before anything is played.
    let far = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(["starter-search", "--checkpoint", "x", "--delay", "5000000"])
        .arg("--session")
        .arg(&session)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&far.stderr).contains("--delay must be below 5000000"));
    let (code, printed, error) = run(&["--workers", "2", "--attempts", "4"]);
    assert_eq!(code, Some(1), "{error}");
    let report = &printed["report"];
    assert_eq!(
        (&report["target_met"], &report["completed"]),
        (&false.into(), &4.into())
    );
    assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 1);

    let best = &report["best"];
    assert!(best["session"].is_null());
    let base = report["base_checkpoint"].as_str().unwrap();
    assert_eq!(best["checkpoint"], base);
    let delay = best["delay"].to_string();
    let again = ["--checkpoint", base, "--delay", &delay, "--target", "best"];
    let (code, printed, error) = run(&again);
    assert_eq!(code, Some(0), "{error}");
    assert_eq!(printed["report"]["best"]["dvs"], best["dvs"]);
}
