//! Proofs of starters found on the real ROMs, played again from power-on.
//! Wild hunts and the Odd Egg check theirs in `tests/native_hunt.rs`.

use pokebrute::session;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-proof-{}-{:?}",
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
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(directory)
                .join(format!(
                    "{}pokebrute_runtime{}",
                    std::env::consts::DLL_PREFIX,
                    std::env::consts::DLL_SUFFIX
                ))
        })
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(".local/fixtures")
        .join(name)
}

/// Run a command and return its exit code and printed report.
fn run(arguments: &[&str]) -> (i32, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(arguments)
        .arg("--backend")
        .arg(native_backend())
        .output()
        .unwrap();
    let report = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
    (output.status.code().unwrap(), report)
}

fn verify(proof: &Path, rom: &Path) -> (i32, serde_json::Value) {
    run(&[
        "verify",
        proof.to_str().unwrap(),
        "--rom",
        rom.to_str().unwrap(),
    ])
}

/// Names of the checks that failed.
fn failed(report: &serde_json::Value) -> Vec<&str> {
    let checks = report["checks"].as_array().unwrap().iter();
    checks
        .filter(|check| check["ok"] == false)
        .map(|check| check["name"].as_str().unwrap())
        .collect()
}

/// Search, save the best, and return its proof after checking it.
fn prove(session: &Path, rom: &Path, more: &[&str]) -> PathBuf {
    let mut arguments = vec!["starter-search", "--session", session.to_str().unwrap()];
    arguments.extend(["--target", "best", "--save", "best"]);
    arguments.extend(more);
    let (code, report) = run(&arguments);
    assert_eq!(
        (code, &report["proof_error"]),
        (0, &serde_json::Value::Null)
    );
    let proof = PathBuf::from(report["proof"]["directory"].as_str().unwrap());
    let (code, checked) = verify(&proof, rom);
    assert_eq!(code, 0, "{checked}");
    assert_eq!(checked["result"], "verified");
    assert_eq!(checked["dvs"], report["report"]["best"]["dvs"]);
    assert_eq!(checked["saved"], true);
    println!(
        "{}: {} frames verified, {} bytes",
        checked["game"],
        checked["frames"],
        fs::metadata(proof.join("proof.json")).unwrap().len()
    );
    proof
}

#[test]
#[ignore = "Requires the private Crystal and Yellow ROMs and built native bridge; see docs/development.md"]
fn a_saved_crystal_starter_is_proven_and_a_changed_proof_is_not() {
    let rom = fixture("crystal/crystal.gbc");
    let scratch = Scratch::new();
    let session = session::prepare(&rom, None, &scratch.0).unwrap();
    let many = ["--workers", "3", "--admission", "fixed", "--attempts", "12"];
    let proof = prove(&session, &rom, &many);

    let original: serde_json::Value =
        serde_json::from_slice(&fs::read(proof.join("proof.json")).unwrap()).unwrap();
    let changed = scratch.0.join("changed");
    fs::create_dir(&changed).unwrap();
    let start = fs::read(proof.join("start.sav")).unwrap();
    let check = |change: &dyn Fn(&mut serde_json::Value)| {
        let mut tampered = original.clone();
        change(&mut tampered);
        assert_ne!(tampered, original);
        fs::write(changed.join("proof.json"), tampered.to_string()).unwrap();
        verify(&changed, &rom)
    };
    fs::write(changed.join("start.sav"), &start).unwrap();

    // The game loads its backup copy when the main one is damaged, so a
    // starting save that does not read may hold anything.
    let mut damaged = fs::read(fixture("crystal-shiny/shiny-cyndaquil.sav")).unwrap();
    damaged[0x2d0d] ^= 1;
    fs::write(changed.join("start.sav"), &damaged).unwrap();
    let (code, report) =
        check(&|proof| proof["start_sha256"] = pokebrute::game::sha256(&damaged).into());
    assert_eq!(code, 1);
    assert!(failed(&report).contains(&"starting save is blank or reads"));
    fs::write(changed.join("start.sav"), &start).unwrap();

    // The press that rolls the starter, the last A before it is read, one
    // frame early; the frames still add up. Another press may not matter: a
    // text box dismissed a frame early can end in the same memory and save,
    // and that proof is as true as this one.
    let mut inputs: Vec<(u32, u64)> = original["inputs"]
        .as_str()
        .unwrap()
        .split(' ')
        .map(|pair| {
            let (keys, frames) = pair.split_once(':').unwrap();
            (keys.parse().unwrap(), frames.parse().unwrap())
        })
        .collect();
    let find = original["found"]["frame"].as_u64().unwrap();
    let mut at = 0;
    let mut roll = 0;
    for (index, (keys, frames)) in inputs.iter().enumerate() {
        if at < find && *keys == 1 {
            roll = index;
        }
        at += frames;
    }
    assert_eq!(inputs[roll - 1].0, 0);
    inputs[roll - 1].1 -= 1;
    inputs[roll].1 += 1;
    let early = inputs
        .iter()
        .map(|(keys, frames)| format!("{keys}:{frames}"))
        .collect::<Vec<_>>()
        .join(" ");
    let (code, report) = check(&|proof| proof["inputs"] = early.as_str().into());
    println!("one input changed: {:?}", failed(&report));
    assert_eq!((code, &report["result"]), (1, &"failed".into()));
    assert!(failed(&report).contains(&"memory at the find"));

    // Better DVs than the game gave.
    let (code, report) = check(&|proof| {
        proof["found"]["dvs"] = serde_json::json!(
            {"attack": 15, "defense": 10, "speed": 10, "special": 10, "hp": 8}
        );
    });
    assert_eq!(code, 1);
    assert_eq!(
        failed(&report),
        ["species and DVs", "party in the final save"]
    );

    // Another engine cannot say anything, which is not a failed proof.
    let (code, report) = check(&|proof| proof["engine"] = "mgba-0.0.0".into());
    assert_eq!(code, 3);
    assert_eq!(report["result"], "cannot be checked with this engine");

    // Another ROM, and another starting save.
    let (code, report) = verify(&proof, &fixture("yellow/yellow.gb"));
    assert_eq!((code, failed(&report)), (1, vec!["ROM"]));
    let mut other = start.clone();
    other[0] ^= 1;
    fs::write(changed.join("start.sav"), other).unwrap();
    let (code, report) = check(&|proof| proof["method"] = "x".into());
    assert_eq!((code, failed(&report)), (1, vec!["starting save"]));

    // A later run that starts at the kept checkpoint still proves from
    // power-on, through the route the first run kept.
    let routes = fs::read_dir(session.join("routes")).unwrap();
    let base = routes.map(|entry| entry.unwrap().file_name()).next();
    let base = base.unwrap().into_string().unwrap();
    prove(&session, &rom, &["--checkpoint", &base, "--delay", "3"]);
}

#[test]
#[ignore = "Requires the private Yellow, Red, and Blue ROMs and built native bridge; see docs/development.md"]
fn kanto_starters_are_proven() {
    for name in ["yellow/yellow.gb", "red/red.gb", "blue/blue.gb"] {
        let rom = fixture(name);
        let scratch = Scratch::new();
        let session = session::prepare(&rom, None, &scratch.0).unwrap();
        prove(&session, &rom, &["--attempts", "3"]);
    }
}
