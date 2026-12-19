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
    let hunted = run(&[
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
    let hunted = run(&[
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
