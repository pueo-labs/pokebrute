//! Real-ROM Crystal 1.1 Odd Egg hunt proof (#83).
//!
//! Plays from a blank cartridge through Route 34 `DAY_CARE`, verifies illegal
//! targets refuse before any input, verifies `Method::OddEgg` keeps its own
//! `14 in 100` shiny rate (never `1 in 8,192`, never multiplied by workers),
//! reads real species and all 4 DVs straight from party memory, and completes
//! the Day-Care Man talk cleanly.
//!
//! Requires `.local/fixtures/crystal/crystal.gbc` (or `POKEBRUTE_CRYSTAL_ROM`)
//! and the built native bridge (`POKEBRUTE_BACKEND` or `build/native`).

use pokebrute::{
    client::Client,
    egg,
    game::{Dvs, methods},
    hunt::{self, Method, Target},
    routine::{Driver, WorkerDriver},
    search::CrystalStarter,
    session,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-odd-egg-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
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

fn crystal_rom() -> PathBuf {
    std::env::var_os("POKEBRUTE_CRYSTAL_ROM")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc")
        })
}

fn worker(session_dir: &Path) -> Client {
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    Client::spawn_headless(executable, session_dir, &native_backend()).unwrap()
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge"]
fn crystal_live_odd_egg_hunt_reads_species_and_dvs_and_keeps_own_odds() {
    let started = Instant::now();
    let scratch = Scratch::new("crystal");
    let session_dir = session::prepare(&crystal_rom(), None, &scratch.0).unwrap();
    let mut client = worker(&session_dir);
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    let day_care = egg::reach_day_care(&mut driver, CrystalStarter::Cyndaquil).unwrap();
    assert_eq!(
        day_care.location.as_ref().and_then(|l| l.map.as_deref()),
        Some("DAY_CARE")
    );
    let arrived_frame = driver.frames();

    // Refuse invalid Odd Egg targets before pressing a single button.
    for bad in [
        Target::PerfectDvs,
        Target::PerfectShiny,
        Target::HeldItem(1),
    ] {
        let err = hunt::play_odd_egg(&mut driver, bad, 10_000).unwrap_err();
        assert!(
            !err.to_string().is_empty(),
            "expected clear error for invalid Odd Egg target {bad:?}"
        );
        assert_eq!(
            driver.frames(),
            arrived_frame,
            "refused Odd Egg target {bad:?} must not advance frames"
        );
    }

    // Play live Odd Egg hunt targeting Shiny (expected ~7 tries at 14%).
    let hunted = hunt::play_odd_egg(&mut driver, Target::Shiny, 250_000).unwrap();
    assert_eq!(hunted.played.method, Method::OddEgg);
    assert!(hunted.played.odds.starts_with("14 in 100."));
    assert!(hunted.played.odds.contains("not one in 8192"));
    assert_eq!(
        hunted.played.stop, "match",
        "expected shiny Odd Egg match within budget; saw {} tries",
        hunted.attempts
    );

    let table = methods::odd_eggs();
    for seen in &hunted.seen {
        assert!(
            table
                .iter()
                .any(|entry| entry.species == seen.species_index && entry.dvs == seen.dvs),
            "seen egg {seen:?} is not in pret Odd Egg table"
        );
        println!(
            "ODD_EGG_TRIAL delay={} species={} dvs={}/{}/{}/{} shiny={}",
            seen.delay,
            seen.species_index,
            seen.dvs.attack,
            seen.dvs.defense,
            seen.dvs.speed,
            seen.dvs.special,
            seen.shiny
        );
    }

    let reading = hunted.played.reading.expect("matched egg reading");
    let expected_shiny = Dvs::from_packed([0x2a, 0xaa]);
    assert_eq!(reading.dvs, Some(expected_shiny));

    let after = egg::finish_talk(&mut driver, reading).unwrap();
    assert_eq!(
        after.location.as_ref().and_then(|l| l.map.as_deref()),
        Some("DAY_CARE")
    );
    let last = after.party.as_ref().unwrap().last().unwrap();
    assert!(last.egg);
    assert_eq!(Some(last.species_index), reading.species_index);
    assert_eq!(Some(last.dvs), reading.dvs);

    println!(
        "ODD_EGG_OK arrived_frame={arrived_frame} attempts={} distinct={} shiny_species={} shiny_dvs=2/10/10/10 odds={:?} elapsed={:.1}s",
        hunted.attempts,
        hunted.played.log.distinct_spreads(),
        last.species_index,
        hunted.played.odds,
        started.elapsed().as_secs_f64()
    );
}
