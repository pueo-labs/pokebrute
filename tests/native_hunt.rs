//! The played Crystal wild hunt, end to end, on the private ROM.
//!
//! The first test: a blank cartridge is played to Route 29 with Poke Balls in the
//! bag, a wild Pokemon is matched and caught, the game is saved, and the keep
//! is sealed against the save from before and the save after. The second
//! plays a blank cartridge to an Old Rod on Route 32, fishes, and throws
//! balls at a Magikarp, sealing it when one holds.

use pokebrute::{game, session};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        // Tests in this file start together, and two of them can read
        // the same clock value, so each directory also takes a number.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-hunt-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(fs::canonicalize(root).unwrap())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let resolved = fs::canonicalize(&self.0).unwrap();
        assert_eq!(
            resolved.parent(),
            Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
        );
        fs::remove_dir_all(resolved).unwrap();
    }
}

fn native_backend(project: &Path) -> PathBuf {
    std::env::var_os("POKEBRUTE_BACKEND")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let directory = if cfg!(windows) {
                "build/native/Release"
            } else {
                "build/native"
            };
            project.join(directory).join(format!(
                "{}pokebrute_runtime{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ))
        })
}

/// Run a `hunt --catch` whose balls may all fail. The report is printed
/// either way, and the exit code must agree with it.
fn run_catch(arguments: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(arguments)
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        output.status.success(),
        report["sealed"] == true,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if report["sealed"] != true {
        assert!(report["match_checkpoint"].is_string());
    }
    report
}

fn copy_session(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_session(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn run(arguments: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{arguments:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Play the proof a hunt printed, and return what `verify` said.
fn verify(hunted: &serde_json::Value, rom: &Path, backend: &str) -> serde_json::Value {
    assert_eq!(hunted["proof_error"], serde_json::Value::Null);
    let checked = run(&[
        "verify",
        hunted["proof"]["directory"].as_str().unwrap(),
        "--rom",
        rom.to_str().unwrap(),
        "--backend",
        backend,
    ]);
    println!("proof: {} frames, {}", checked["frames"], checked["method"]);
    assert_eq!(checked["result"], "verified");
    checked
}

/// pret `PIDGEY`, the most common Route 29 grass species.
const PIDGEY: u64 = 16;

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_wild_crystal_keep_is_caught_saved_and_sealed_from_a_blank_cartridge() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let session_path = directory.to_str().unwrap();
    let backend = native_backend(&project);
    let backend = backend.to_str().unwrap();

    // A new game has no Poke Ball. The errand is how the game hands them over.
    let reached = run(&[
        "reach",
        "--session",
        session_path,
        "--backend",
        backend,
        "--until",
        "poke-balls",
    ]);
    assert_eq!(reached["map"], "ROUTE_29");
    assert_eq!(reached["saved"], true);
    assert_eq!(reached["poke_balls"], 5);
    let before = {
        let open = session::Session::open(&directory).unwrap();
        open.revision()
    };
    assert_eq!(before, 1, "the reach save is the first published revision");

    let target = format!("species:{PIDGEY}");

    // On a copy of the session, the same match is only reported, and a later
    // command opens its checkpoint and catches it.
    let later = directory.with_file_name("later");
    copy_session(&directory, &later);
    let hunt_later = |more: &[&str]| {
        let mut arguments = vec![
            "hunt",
            "--session",
            later.to_str().unwrap(),
            "--backend",
            backend,
            "--map",
            "ROUTE_29",
            "--target",
            target.as_str(),
            "--frames",
            "120000",
        ];
        arguments.extend(more);
        run(&arguments)
    };
    let met = hunt_later(&[]);
    assert_eq!(met["stop"], "match");
    assert_eq!(met["sealed"], false);
    let id = met["match_checkpoint"].as_str().unwrap();
    assert!(met["next"].as_str().unwrap().contains(id));
    // The match alone is proven at the encounter, and its catch, played by
    // a later command from the checkpoint, is proven from power-on too.
    assert_eq!(verify(&met, &rom, backend)["saved"], false);
    let kept = hunt_later(&["--checkpoint", id, "--catch"]);
    assert_eq!(kept["reading"], met["reading"]);
    assert_eq!(kept["trials"].as_array().unwrap().len(), 1);
    assert_eq!(kept["sealed"], true);
    assert_eq!(kept["fresh_boot_holds_it"], true);
    assert_eq!(verify(&kept, &rom, backend)["saved"], true);
    let hunted = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "ROUTE_29",
        "--target",
        &target,
        "--frames",
        "120000",
        "--catch",
    ]);
    assert_eq!(hunted["stop"], "match");
    assert_eq!(hunted["failures"], 0);
    assert_eq!(hunted["save_revision"], 1);
    assert_eq!(
        hunted["catch"]["end"], "caught",
        "the matched Pokemon broke out of every ball in this build; that run is not a keep"
    );
    assert_eq!(hunted["sealed"], true);
    assert_eq!(hunted["fresh_boot_holds_it"], true);
    assert_eq!(verify(&hunted, &rom, backend)["saved"], true);
    // Every trial names the table it came from and how it ended. Route 29
    // on foot, with no swarm and the route music, is the plain grass table.
    let trials = hunted["trials"].as_array().unwrap();
    assert!(!trials.is_empty());
    for trial in trials {
        assert_eq!(trial["travel"], "on_foot");
        assert_eq!(trial["grass_swarm"], false);
        assert_eq!(trial["rate_music"], "normal");
        assert_eq!(trial["encounter_kind"], "normal");
        assert!(
            ["fled_by_us", "fled_by_pokemon", "matched"]
                .contains(&trial["outcome"].as_str().unwrap())
        );
    }
    assert_eq!(trials.last().unwrap()["outcome"], "matched");
    let keep = &hunted["keep"];
    assert_eq!(keep["before"]["revision"], 1);
    assert_eq!(keep["after"]["revision"], 2);
    assert_eq!(keep["species_index"], PIDGEY);
    assert_eq!(keep["method"], "wild_grass");
    assert_eq!(keep["map"], "ROUTE_29");
    assert_eq!(keep["dvs"], hunted["reading"]["dvs"]);
    assert!(keep["balls_thrown"].as_u64().unwrap() >= 1);
    assert!(!keep["note"].as_str().unwrap().contains("legal in"));

    // The record on disk is the record the command printed.
    let recorded: serde_json::Value = serde_json::from_slice(
        &fs::read(directory.join("keeps/keep-00000000000000000002/keep.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(&recorded, keep);

    // The later save, read without the emulator, holds the Pokemon and its DVs.
    let after =
        fs::read(directory.join("revisions/revision-00000000000000000002/save.sav")).unwrap();
    assert_eq!(after.len(), 32768);
    let summary = game::Game::Crystal.inspect_save(&after).unwrap();
    assert_eq!(
        summary.sha256,
        keep["after"]["save_sha256"].as_str().unwrap()
    );
    let dvs = &keep["dvs"];
    assert!(summary.party.iter().any(|member| {
        u64::from(member.species_index) == PIDGEY
            && u64::from(member.dvs.attack) == dvs["attack"]
            && u64::from(member.dvs.defense) == dvs["defense"]
            && u64::from(member.dvs.speed) == dvs["speed"]
            && u64::from(member.dvs.special) == dvs["special"]
    }));
    // The earlier save does not.
    let earlier =
        fs::read(directory.join("revisions/revision-00000000000000000001/save.sav")).unwrap();
    let summary = game::Game::Crystal.inspect_save(&earlier).unwrap();
    assert!(
        summary
            .party
            .iter()
            .all(|member| u64::from(member.species_index) != PIDGEY)
    );

    // The fresh boot that checked the party published nothing, and the
    // new-game working save and the ROM fixture are untouched.
    assert!(
        !directory
            .join("revisions/revision-00000000000000000003")
            .exists()
    );
    assert_eq!(
        fs::read(directory.join("working.sav")).unwrap(),
        game::blank_save()
    );
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}

/// pret `MAGIKARP`, 85 in 100 of Route 32's Old Rod bites.
const MAGIKARP: u64 = 129;

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_blank_cartridge_is_played_to_a_rod_and_fished() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let session_path = directory.to_str().unwrap();
    let backend = native_backend(&project);
    let backend = backend.to_str().unwrap();

    // The starter, the Mystery Egg errand, Falkner, the aide's egg, the
    // Fishing Guru, the rod on SELECT, and a stop facing water.
    let reached = run(&[
        "reach",
        "--session",
        session_path,
        "--backend",
        backend,
        "--until",
        "old-rod",
    ]);
    assert_eq!(reached["map"], "ROUTE_32");
    assert_eq!(reached["saved"], true);
    assert_eq!(reached["old_rod"], true);
    assert_eq!(reached["registered_item"], 0x3a);
    assert_eq!(reached["water_ahead"], true);
    assert_eq!(reached["badges"], 1);
    assert_eq!(reached["poke_balls"], 5);

    // Casts that only flee: every trial is a fishing battle from the table.
    let fished = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "ROUTE_32",
        "--method",
        "fish",
        "--frames",
        "12000",
    ]);
    assert_eq!(fished["method"], "fishing");
    assert_eq!(fished["failures"], 0);
    let trials = fished["trials"].as_array().unwrap();
    assert!(!trials.is_empty());
    // Every cast ends as a miss or a trial. The frame budget can end one
    // cast before the game answers it, and that cast is in neither count.
    assert_eq!(fished["stop"], "frame budget");
    let answered = fished["misses"].as_u64().unwrap() + trials.len() as u64;
    let tries = fished["tries"].as_u64().unwrap();
    assert!(
        tries == answered || tries == answered + 1,
        "{tries} tries, {answered} answered"
    );
    for trial in trials {
        assert_eq!(trial["encounter_kind"], "fish");
        assert_eq!(trial["rod"], "old");
        assert_eq!(trial["outcome"], "fled_by_us");
        assert_eq!(trial["can_roll"]["rod"], "Old Rod");
    }
    assert_eq!(fished["sealed"], false);

    // A species target, a ball, the in-game save, and the seal.
    let target = format!("species:{MAGIKARP}");
    let hunted = run_catch(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "ROUTE_32",
        "--method",
        "fish",
        "--target",
        &target,
        "--frames",
        "120000",
        "--catch",
    ]);
    assert_eq!(hunted["stop"], "match");
    assert_eq!(hunted["reading"]["species_index"], MAGIKARP);
    // The catch never weakens the Pokemon, so a Magikarp at full HP can
    // break out of all five balls. Both endings are checked. Neither may
    // claim the other.
    let end = hunted["catch"]["end"].as_str().unwrap();
    if end == "no balls" {
        assert_eq!(hunted["catch"]["balls_thrown"], 5);
        assert_eq!(hunted["sealed"], false);
        assert!(hunted["keep"].is_null());
        assert!(
            !directory
                .join("keeps")
                .join("keep-00000000000000000002")
                .exists()
        );
        assert_eq!(fs::read(&rom).unwrap(), original_rom);
        return;
    }
    assert_eq!(end, "caught");
    assert_eq!(hunted["sealed"], true);
    assert_eq!(hunted["fresh_boot_holds_it"], true);
    let keep = &hunted["keep"];
    assert_eq!(keep["method"], "fishing");
    assert_eq!(keep["map"], "ROUTE_32");
    assert_eq!(keep["species_index"], MAGIKARP);
    assert_eq!(keep["before"]["revision"], 1);
    assert_eq!(keep["after"]["revision"], 2);
    let after =
        fs::read(directory.join("revisions/revision-00000000000000000002/save.sav")).unwrap();
    let summary = game::Game::Crystal.inspect_save(&after).unwrap();
    let dvs = &keep["dvs"];
    assert!(summary.party.iter().any(|member| {
        u64::from(member.species_index) == MAGIKARP
            && u64::from(member.dvs.attack) == dvs["attack"]
            && u64::from(member.dvs.defense) == dvs["defense"]
            && u64::from(member.dvs.speed) == dvs["speed"]
            && u64::from(member.dvs.special) == dvs["special"]
    }));
    // The aide's Egg is in that save as an Egg.
    assert!(summary.party.iter().any(|member| member.egg));
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}

const HOOTHOOT: u64 = 163;

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_blank_cartridge_is_played_to_headbutt_and_a_tree_is_shaken() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let session_path = directory.to_str().unwrap();
    let backend = native_backend(&project);
    let backend = backend.to_str().unwrap();

    // Everything up to the Old Rod, then Union Cave, Kurt and the well,
    // Bugsy, the rival, the Farfetch'd, Cut, the tree, and Headbutt.
    let reached = run(&[
        "reach",
        "--session",
        session_path,
        "--backend",
        backend,
        "--until",
        "headbutt",
    ]);
    assert_eq!(reached["map"], "ILEX_FOREST");
    assert_eq!(reached["saved"], true);
    assert_eq!(reached["knows_headbutt"], true);
    assert_eq!(reached["tree_ahead"], true);
    assert_eq!(reached["badges"], 3);
    assert_eq!(reached["old_rod"], true);

    // Shakes that only flee: every trial is a tree battle from the table.
    let shaken = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "ILEX_FOREST",
        "--method",
        "headbutt",
        "--frames",
        "12000",
    ]);
    assert_eq!(shaken["method"], "headbutt");
    assert_eq!(shaken["failures"], 0);
    assert_eq!(shaken["stop"], "frame budget");
    let trials = shaken["trials"].as_array().unwrap();
    assert!(!trials.is_empty());
    let answered = shaken["misses"].as_u64().unwrap() + trials.len() as u64;
    let tries = shaken["tries"].as_u64().unwrap();
    assert!(
        tries == answered || tries == answered + 1,
        "{tries} tries, {answered} answered"
    );
    for trial in trials {
        assert_eq!(trial["encounter_kind"], "tree");
        assert_eq!(trial["outcome"], "fled_by_us");
        assert_eq!(trial["can_roll"]["tree_set"], "forest");
    }
    assert_eq!(shaken["sealed"], false);

    // A species target, a ball, the in-game save, and the seal. Hoothoot
    // is at least half of either forest table.
    let target = format!("species:{HOOTHOOT}");
    let hunted = run_catch(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "ILEX_FOREST",
        "--method",
        "headbutt",
        "--target",
        &target,
        "--frames",
        "120000",
        "--catch",
    ]);
    assert_eq!(hunted["stop"], "match");
    assert_eq!(hunted["reading"]["species_index"], HOOTHOOT);
    // The catch never weakens the Pokemon, so all five balls can fail.
    // Both endings are checked. Neither may claim the other.
    let end = hunted["catch"]["end"].as_str().unwrap();
    if end == "no balls" {
        assert_eq!(hunted["catch"]["balls_thrown"], 5);
        assert_eq!(hunted["sealed"], false);
        assert!(hunted["keep"].is_null());
        assert_eq!(fs::read(&rom).unwrap(), original_rom);
        return;
    }
    assert_eq!(end, "caught");
    assert_eq!(hunted["sealed"], true);
    assert_eq!(hunted["fresh_boot_holds_it"], true);
    let keep = &hunted["keep"];
    assert_eq!(keep["method"], "headbutt");
    assert_eq!(keep["map"], "ILEX_FOREST");
    assert_eq!(keep["species_index"], HOOTHOOT);
    assert_eq!(keep["before"]["revision"], 1);
    assert_eq!(keep["after"]["revision"], 2);
    let after =
        fs::read(directory.join("revisions/revision-00000000000000000002/save.sav")).unwrap();
    let summary = game::Game::Crystal.inspect_save(&after).unwrap();
    let dvs = &keep["dvs"];
    assert!(summary.party.iter().any(|member| {
        u64::from(member.species_index) == HOOTHOOT
            && u64::from(member.dvs.attack) == dvs["attack"]
            && u64::from(member.dvs.defense) == dvs["defense"]
            && u64::from(member.dvs.speed) == dvs["speed"]
            && u64::from(member.dvs.special) == dvs["special"]
    }));
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_blank_cartridge_is_played_to_the_day_care_and_an_odd_egg_is_kept() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let session_path = directory.to_str().unwrap();
    let backend = native_backend(&project);
    let backend = backend.to_str().unwrap();

    // Everything up to Headbutt, then the gate, Route 34, and the Day Care.
    let reached = run(&[
        "reach",
        "--session",
        session_path,
        "--backend",
        backend,
        "--until",
        "day-care",
    ]);
    assert_eq!(reached["map"], "DAY_CARE");
    assert_eq!(reached["saved"], true);
    assert_eq!(reached["faces_day_care_man"], true);
    let party_before = reached["party"].as_array().unwrap().len();

    // Every egg read is one of the fourteen: a baby species with every DV
    // at 0, or the shiny spread.
    let in_table = |egg: &serde_json::Value| {
        let dvs = [
            egg["attack"].as_u64().unwrap(),
            egg["defense"].as_u64().unwrap(),
            egg["speed"].as_u64().unwrap(),
            egg["special"].as_u64().unwrap(),
        ];
        let shiny = egg["shiny"].as_bool().unwrap();
        [172, 173, 174, 236, 238, 239, 240].contains(&egg["species_index"].as_u64().unwrap())
            && ((shiny && dvs == [2, 10, 10, 10]) || (!shiny && dvs == [0, 0, 0, 0]))
    };

    // A species no Odd Egg holds: every attempt is read and discarded, and
    // nothing is saved.
    let looked = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--method",
        "odd-egg",
        "--target",
        "species:16",
        "--frames",
        "8000",
    ]);
    assert_eq!(looked["method"], "odd_egg");
    assert_eq!(looked["stop"], "frame budget");
    assert_eq!(looked["failures"], 0);
    assert_eq!(looked["sealed"], false);
    assert_eq!(looked["saved_in_game"], false);
    let eggs = looked["eggs"].as_array().unwrap();
    assert!(eggs.len() >= 2, "{} eggs", eggs.len());
    assert_eq!(looked["tries"].as_u64().unwrap(), eggs.len() as u64);
    assert!(eggs.iter().all(in_table));
    for trial in looked["trials"].as_array().unwrap() {
        assert_eq!(trial["outcome"], "reset");
        assert_eq!(trial["map"], "DAY_CARE");
    }

    // A shiny match that is not kept: read, reported, and gone. No
    // revision is published and the saved party is the one from before.
    let passed = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--map",
        "DAY_CARE",
        "--method",
        "odd-egg",
        "--frames",
        "400000",
    ]);
    assert_eq!(passed["stop"], "match");
    assert_eq!(passed["sealed"], false);
    assert_eq!(passed["saved_in_game"], false);
    assert_eq!(passed["save_revision"], 1);
    assert_eq!(
        passed["eggs"].as_array().unwrap().last().unwrap()["shiny"],
        true
    );
    let head = session::Session::open(&directory).unwrap().revision();
    assert_eq!(head, 1);

    // It is a find all the same: its delay from the point in front of him.
    // No other egg is hunted before it is decided. On a copy it is caught.
    let id = passed["undecided"][0]["checkpoint"].as_str().unwrap();
    let later = directory.with_file_name("later");
    copy_session(&directory, &later);
    let refused = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args(["hunt", "--session", session_path, "--backend", backend])
        .args(["--method", "odd-egg", "--frames", "400000", "--catch"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let mut again = vec!["hunt", "--session", later.to_str().unwrap()];
    again.extend(["--backend", backend, "--method", "odd-egg"]);
    again.extend(["--checkpoint", id, "--catch"]);
    let caught = run(&again);
    assert_eq!(caught["sealed"], true);
    assert_eq!(caught["find"]["state"], "caught");
    assert_eq!(caught["reading"], passed["reading"]);
    assert_eq!(verify(&caught, &rom, backend)["saved"], true);
    // Here it is set aside, and the next hunt looks for another one.
    let aside = run(&["hunt", "--session", session_path, "--set-aside", id]);
    assert_eq!(aside["set_aside"]["state"], "set_aside");

    // A shiny egg, the rest of the talk, the in-game save, and the seal.
    let hunted = run(&[
        "hunt",
        "--session",
        session_path,
        "--backend",
        backend,
        "--method",
        "odd-egg",
        "--frames",
        "400000",
        "--catch",
    ]);
    assert_eq!(hunted["stop"], "match");
    assert_eq!(hunted["failures"], 0);
    let eggs = hunted["eggs"].as_array().unwrap();
    assert!(eggs.iter().all(in_table));
    let (kept, discarded) = eggs.split_last().unwrap();
    assert_eq!(kept["shiny"], true);
    assert!(discarded.iter().all(|egg| egg["shiny"] == false));
    assert_eq!(hunted["saved_in_game"], true);
    assert_eq!(hunted["sealed"], true);
    assert_eq!(hunted["fresh_boot_holds_it"], true);
    assert_eq!(verify(&hunted, &rom, backend)["saved"], true);
    let keep = &hunted["keep"];
    assert_eq!(keep["method"], "odd_egg");
    assert_eq!(keep["map"], "DAY_CARE");
    assert_eq!(keep["species_index"], kept["species_index"]);
    // The game writes a new party member's empty mail slot to save RAM
    // when the egg is handed over, outside any in-game save, so a
    // revision with only that change can be published on the way. Every
    // revision before the in-game save still holds the party from before
    // any egg.
    let before = keep["before"]["revision"].as_u64().unwrap();
    let after = keep["after"]["revision"].as_u64().unwrap();
    assert_eq!(before, 1);
    assert!(after == 2 || after == 3, "after revision {after}");
    let revision = |number: u64| {
        let path = directory.join(format!("revisions/revision-{number:020}/save.sav"));
        game::Game::Crystal
            .inspect_save(&fs::read(path).unwrap())
            .unwrap()
    };
    for earlier in before..after {
        assert_eq!(revision(earlier).party.len(), party_before, "{earlier}");
    }
    let summary = revision(after);
    // One egg joined the party, and no discarded one did.
    assert_eq!(summary.party.len(), party_before + 1);
    let last = summary.party.last().unwrap();
    assert_eq!(u64::from(last.species_index), kept["species_index"]);
    assert_eq!(
        [
            last.dvs.attack,
            last.dvs.defense,
            last.dvs.speed,
            last.dvs.special
        ],
        [2, 10, 10, 10]
    );

    // He gives the Odd Egg once. A second hunt reads no egg and fails.
    let again = Command::new(env!("CARGO_BIN_EXE_pokebrute"))
        .args([
            "hunt",
            "--session",
            session_path,
            "--backend",
            backend,
            "--method",
            "odd-egg",
            "--frames",
            "40000",
        ])
        .output()
        .unwrap();
    assert!(!again.status.success());
    let message = String::from_utf8_lossy(&again.stderr);
    assert!(message.contains("gave no egg"), "{message}");
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}
