//! Private commercial-ROM run of the Yellow co-player's Viridian segment.
//!
//! Needs only `.local/fixtures/yellow/yellow.gb` and the built native
//! bridge. It starts from a blank cartridge, so no save fixture is involved.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use pokebrute::{
    Result,
    client::Client,
    grind,
    journey::{self, Walked, Wild},
    observation::{Observation, Scene},
    protocol::Segment,
    routine::{self, Driver, WorkerDriver},
    search, session,
};

fn native_backend(project: &Path) -> PathBuf {
    let name = if cfg!(windows) {
        "pokebrute_runtime.dll"
    } else if cfg!(target_os = "macos") {
        "libpokebrute_runtime.dylib"
    } else {
        "libpokebrute_runtime.so"
    };
    for directory in ["build/native/Release", "build/native"] {
        let candidate = project.join(directory).join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("Build the native bridge first; see docs/development.md");
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pokebrute-journey-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Records every map the player was read on.
struct Mapped<'a, D: Driver> {
    inner: &'a mut D,
    maps: BTreeSet<u8>,
}

impl<D: Driver> Driver for Mapped<'_, D> {
    fn run(&mut self, segments: &[Segment]) -> Result<Observation> {
        let observation = self.inner.run(segments)?;
        if let Some((map, _, _)) = routine::position(&observation) {
            self.maps.insert(map);
        }
        Ok(observation)
    }

    fn frames(&self) -> u64 {
        self.inner.frames()
    }
}

fn arrived(walked: Walked) -> Observation {
    match walked {
        Walked::Arrived(observation) => observation,
        Walked::HandedBack(why, _) => panic!("handed back: {}", why.reason()),
    }
}

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn the_yellow_co_player_walks_to_viridian_heals_at_the_center_and_hands_back() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut worker = WorkerDriver::start(&mut client).unwrap();
    search::route_to_starter(&mut worker).unwrap();
    let base = worker.checkpoint(search::BASE_LABEL).unwrap();
    search::search_one(&mut worker, &base, 1).unwrap();
    routine::advance_until(&mut worker, 6000, |o| o.scene == Scene::Overworld).unwrap();
    let start = grind::to_route_1(&mut worker).unwrap();
    assert_eq!(
        routine::position(&start).map(|p| p.0),
        Some(journey::ROUTE_1)
    );
    // This save has not been to Viridian City, so Mom is still the heal.
    assert_eq!(start.towns_visited.map(|towns| towns & 2), Some(0));
    assert!(!grind::heals_at_center(grind::HealAt::Auto, &start));
    assert!(start.area.is_some(), "the whole Route 1 map is read");
    assert_eq!(journey::poke_balls(&start), Some(0));

    let mut driver = Mapped {
        inner: &mut worker,
        maps: BTreeSet::new(),
    };

    // North along Route 1 into the city, running from wild Pokemon.
    let city = arrived(journey::to_viridian(&mut driver, Wild::Flee).unwrap());
    assert_eq!(
        city.location
            .as_ref()
            .and_then(|place| place.map.as_deref()),
        Some("VIRIDIAN_CITY")
    );
    assert_eq!(city.towns_visited.map(|towns| towns & 2), Some(2));
    assert!(grind::heals_at_center(grind::HealAt::Auto, &city));

    // Back to Route 1 grass, then a task that heals after any damage. The
    // heal is now the Pokemon Center, and the task returns to Route 1.
    let grass = arrived(journey::to_route_1_grass(&mut driver, Wild::Flee).unwrap());
    assert_eq!(
        routine::position(&grass).map(|p| p.0),
        Some(journey::ROUTE_1)
    );
    let level = grass.party.as_ref().unwrap()[0].level;
    driver.maps.clear();
    let eager = grind::Goal {
        target_level: level + 3,
        heal_below_percent: 100,
        max_battles: 80,
        wild: Wild::Fight,
    };
    let report = grind::grind(
        &mut driver,
        eager,
        |driver| grind::heal(driver, grind::HealAt::Auto, Wild::Fight),
        900_000,
        |_| {},
    )
    .unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!(report.stop_reason, "target level reached", "{report:?}");
    assert_eq!(report.wild_policy, "fight");
    assert!(report.heals >= 1, "{report:?}");
    assert_eq!(report.interventions_needed, 0);
    assert!(driver.maps.contains(&journey::VIRIDIAN_POKECENTER));
    assert!(!driver.maps.contains(&routine::REDS_HOUSE_1F));
    let after = routine::settle(&mut driver, 2000).unwrap();
    assert_eq!(
        routine::position(&after).map(|p| p.0),
        Some(journey::ROUTE_1)
    );

    // The flee policy runs from wild Pokemon and wins nothing.
    let fleeing = grind::Goal {
        target_level: 100,
        heal_below_percent: 0,
        max_battles: 3,
        wild: Wild::Flee,
    };
    let fled = grind::grind(&mut driver, fleeing, |_| Ok(None), 300_000, |_| {}).unwrap();
    assert_eq!(fled.stop_reason, "battle budget exhausted", "{fled:?}");
    assert_eq!((fled.fled, fled.won, fled.lost), (3, 0, 0), "{fled:?}");

    // The catch policy with no Poke Ball gives the controller back on the
    // first wild battle, with that battle still open and nothing chosen.
    let catching = grind::Goal {
        target_level: 100,
        heal_below_percent: 0,
        max_battles: 3,
        wild: Wild::Catch,
    };
    let handed = grind::grind(&mut driver, catching, |_| Ok(None), 300_000, |_| {}).unwrap();
    assert_eq!(handed.stop_reason, "no Poke Balls for the catch policy");
    assert_eq!(handed.interventions_needed, 1);
    assert_eq!(handed.caught, 0);
    let open = driver.run(&[Segment { keys: 0, frames: 2 }]).unwrap();
    assert_eq!(open.scene, Scene::Battle);
    let battle = open.battle.expect("the wild battle is still open");
    assert!(battle.opponent.hp > 0);
    assert!(battle.player.hp > 0);
    client.stop().unwrap();
}
