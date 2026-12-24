//! Hunts that stop and go on, on the real ROM. The ledger's own rules are
//! covered without a ROM in `src/ledger.rs`.
#![cfg(unix)]

use pokebrute::{game::Dvs, session};
use std::{
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-ledger-{}-{:?}",
            std::process::id(),
            thread::current().id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn native_backend() -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "build/native/{}pokebrute_runtime{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
}

fn command(name: &str, session: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pokebrute"));
    command
        .args([name, "--session"])
        .arg(session)
        .arg("--backend")
        .arg(native_backend())
        .args(arguments);
    command
}

/// Run to the end and read the printed report, whatever the exit status.
fn run(name: &str, session: &Path, arguments: &[&str]) -> serde_json::Value {
    let output = command(name, session, arguments).output().unwrap();
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)))
}

/// Bytes in the session's one ledger; 0 before it exists.
fn ledger_size(session: &Path) -> u64 {
    fs::read_dir(session.join("ledger"))
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .sum()
}

/// Start a search in its own process group and send that whole group a
/// signal once `bytes` of outcomes are in the ledger, as a terminal does for
/// Ctrl-C.
fn interrupted(session: &Path, arguments: &[&str], bytes: u64, signal: &str) -> Vec<u8> {
    let child = command("starter-search", session, arguments)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let from = ledger_size(session);
    while ledger_size(session) < from + bytes {
        assert!(started.elapsed() < Duration::from_secs(120));
        thread::sleep(Duration::from_millis(50));
    }
    let sent = Command::new("kill")
        .args([signal, "--", &format!("-{}", child.id())])
        .status()
        .unwrap();
    assert!(sent.success());
    child.wait_with_output().unwrap().stdout
}

/// Every delay in the ledger with its DVs, from its raw lines.
fn outcomes(session: &Path) -> Vec<(u32, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(session.join("ledger")).unwrap() {
        for line in fs::read_to_string(entry.unwrap().path()).unwrap().lines() {
            let Ok(line) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if let Some(from) = line["from"].as_u64() {
                let dvs = line["dvs"].as_str().unwrap();
                for (index, one) in dvs.as_bytes().chunks(4).enumerate() {
                    found.push((
                        from as u32 + index as u32,
                        String::from_utf8(one.to_vec()).unwrap(),
                    ));
                }
            }
        }
    }
    found.sort();
    found
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_search_stopped_twice_ends_where_an_uninterrupted_one_does() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let scratch = Scratch::new();
    let whole = session::prepare(&rom, None, &scratch.0).unwrap();
    let parts = session::prepare(&rom, None, &scratch.0).unwrap();
    let many = ["--workers", "3", "--admission", "fixed"];

    // Ctrl-C: the workers stop, and the report is printed.
    let printed = interrupted(&parts, &many, 600, "-INT");
    let stopped: serde_json::Value = serde_json::from_slice(&printed).unwrap();
    let report = &stopped["report"];
    assert_eq!(report["stop_reason"], "stopped by request");
    assert_eq!(report["worker_failures"].as_array().unwrap().len(), 0);
    let played = report["attempts"].as_array().unwrap().len() as u64;
    assert!(played > 0);
    assert_eq!(report["ledger"]["new"].as_u64().unwrap(), played);
    assert_eq!(outcomes(&parts).len() as u64, played);

    // A crash: every process dies at once, and what was synced is there.
    interrupted(&parts, &many, 200, "-KILL");
    let kept = outcomes(&parts).len() as u32;
    assert!(u64::from(kept) > played);

    // Play on, and compare with one run of the same length.
    let rest = (kept + 12).to_string();
    let resumed = run(
        "starter-search",
        &parts,
        &["--attempts", "12", "--target", "best"],
    );
    let ledger = &resumed["report"]["ledger"];
    assert_eq!(ledger["new"], 12);
    // The best so far is an earlier run's, played again, or this run's.
    assert!(ledger["repeated"].as_u64().unwrap() <= 1);
    assert_eq!(ledger["conflicts"], 0);
    let total = ledger["cumulative"]["attempts"].as_u64().unwrap();
    assert_eq!(total, u64::from(kept) + 12);
    let ones = [&many[..], &["--attempts", &rest, "--target", "best"]].concat();
    let once = run("starter-search", &whole, &ones);
    assert_eq!(once["report"]["ledger"]["repeated"], 0);
    let uninterrupted = outcomes(&whole);
    let continued = outcomes(&parts);
    println!("{played} attempts, then {kept}, then {total}");
    // A crash can leave gaps, which the next run fills first, so compare the
    // delays both played.
    let shared = continued
        .iter()
        .filter(|(delay, _)| *delay < kept + 12)
        .collect::<Vec<_>>();
    assert!(shared.len() > played as usize);
    for (delay, dvs) in shared {
        assert_eq!(uninterrupted[*delay as usize], (*delay, dvs.clone()));
    }

    // The best survived the crash: it is in the report with a checkpoint.
    let best: Dvs = serde_json::from_value(resumed["report"]["best"]["dvs"].clone()).unwrap();
    let known: Dvs = serde_json::from_value(ledger["cumulative"]["best"]["dvs"].clone()).unwrap();
    let total = |dvs: &Dvs| dvs.attack + dvs.defense + dvs.speed + dvs.special;
    assert_eq!(total(&best), total(&known));

    // --fresh and --from-delay play what is asked and count it as repeated.
    let fresh = run(
        "starter-search",
        &parts,
        &["--attempts", "4", "--target", "best", "--fresh"],
    );
    let ledger = &fresh["report"]["ledger"];
    assert_eq!(
        (&ledger["new"], &ledger["repeated"]),
        (&0.into(), &4.into())
    );
    assert_eq!(fresh["report"]["attempts"][0]["delay"], 0);
    let from = run(
        "starter-search",
        &parts,
        &["--attempts", "3", "--target", "best", "--from-delay", "5"],
    );
    let delays = from["report"]["attempts"].as_array().unwrap().iter();
    let delays: Vec<_> = delays.map(|attempt| attempt["delay"].clone()).collect();
    assert_eq!(delays, [5, 6, 7]);
    assert_eq!(from["report"]["ledger"]["repeated"], 3);

    // A target an earlier run met on the way is played again, not searched.
    let met = format!(
        "{},{},{},{}",
        known.attack, known.defense, known.speed, known.special
    );
    let again = run("starter-search", &parts, &["--target", &met]);
    assert_eq!(again["report"]["target_met"], true);
    assert_eq!(again["report"]["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(again["report"]["ledger"]["new"], 0);
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_repeated_wild_hunt_is_reported_as_repeated() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let reached = run("reach", &directory, &[]);
    assert_eq!(reached["saved"], true);
    // The same wait on purpose: without it a second hunt plays new trials.
    let hunt = |frames| {
        run(
            "hunt",
            &directory,
            &["--map", "ROUTE_29", "--frames", frames, "--wait", "0"],
        )
    };
    let first = hunt("6000");
    let met = first["ledger"]["new"].as_u64().unwrap();
    println!("{met} trials: {}", first["ledger"]);
    assert!(met > 0);
    assert_eq!(first["ledger"]["repeated"], 0);
    let second = hunt("6000");
    assert_eq!(second["trials"], first["trials"]);
    assert_eq!(second["ledger"]["new"], 0);
    assert_eq!(second["ledger"]["repeated"], met);
    assert_eq!(second["ledger"]["conflicts"], 0);
    assert!(second["replayed"].is_string());
    let longer = hunt("12000");
    assert!(longer["ledger"]["new"].as_u64().unwrap() > 0);
    assert_eq!(longer["ledger"]["repeated"], met);
    assert_eq!(longer["ledger"]["conflicts"], 0);
}
