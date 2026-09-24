use pokebrute::{
    client::Client,
    game,
    routine::{self, WorkerDriver},
    search, session,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-starter-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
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

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn yellow_starter_search_preserves_saves_and_survives_a_fresh_boot() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/yellow/yellow.gb");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    let facing = search::route_to_starter(&mut driver).unwrap();
    assert_eq!(facing.party, Some(vec![]));
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let attempts = std::env::var("POKEBRUTE_STARTER_ATTEMPTS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(32);
    let report = search::search(&mut driver, &base, attempts, None).unwrap();
    println!(
        "attempts {} completed {} distinct {} duplicates {} frames {} elapsed {} ms best {:?}",
        report.attempts.len(),
        report.completed,
        report.distinct_outcomes,
        report.duplicate_outcomes,
        report.frames,
        report.elapsed_ms,
        report.best
    );
    assert_eq!(report.completed, attempts, "{:?}", report.attempts);
    assert!(
        report.distinct_outcomes > 1,
        "input timing did not vary DVs"
    );
    let best = report.best.clone().unwrap();
    for attempt in &report.attempts {
        assert!(search::score(attempt.dvs.as_ref().unwrap()) <= search::score(&best.dvs));
    }

    // The same delay from the same checkpoint reproduces the same DVs.
    driver.restore(&base).unwrap();
    let replay = search::search_one(&mut driver, &base, best.delay).unwrap();
    assert_eq!(replay, best.dvs);

    // Continue from the preserved candidate, save in game, and export.
    driver.restore(&best.checkpoint).unwrap();
    search::save_in_game(&mut driver).unwrap();
    let export = driver.export().unwrap();
    let saved = game::inspect_yellow_save(&fs::read(&export).unwrap()).unwrap();
    assert_eq!(saved.party.len(), 1);
    assert_eq!(saved.party[0].species_index, 0x54);
    assert_eq!(saved.party[0].dvs, best.dvs);
    client.stop().unwrap();
    drop(client);

    // A fresh worker boots the saved revision and continues the game.
    let mut client = Client::spawn(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let resumed = routine::continue_saved_game(&mut driver, 6000).unwrap();
    let party = resumed.party.as_ref().unwrap();
    assert_eq!(party[0].dvs, best.dvs);
    assert_eq!(
        routine::position(&resumed).map(|p| p.0),
        Some(routine::OAKS_LAB)
    );
    client.stop().unwrap();
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
    println!("{}", serde_json::to_string(&report.best).unwrap());
}
