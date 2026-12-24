use pokebrute::{
    client::Client,
    game,
    observation::Scene,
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
        // Tests in one process can start within the same clock tick.
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-starter-{}-{}-{serial}",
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
    let saved_view = search::save_in_game(&mut driver).unwrap();
    let member = &saved_view.party.as_ref().unwrap()[0];
    assert_eq!(member.nickname.as_deref(), Some("PIKACHU"));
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

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn parallel_search_branches_sessions_and_matches_serial_outcomes() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let parent = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn_headless(executable, &parent, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    search::route_to_starter(&mut driver).unwrap();
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let serial = search::search(&mut driver, &base, 12, None).unwrap();
    client.stop().unwrap();
    drop(client);
    let parent_manifest = fs::read(parent.join("session.json")).unwrap();

    let workers = 4;
    let options = |workers, admission, attempts, target| search::Parallel {
        executable,
        backend: &backend,
        parent: &parent,
        base: &base,
        workers,
        admission,
        first_delay: 0,
        attempts,
        target,
        memory: None,
    };
    let fixed = search::Admission::Fixed;
    let progress = search::Progress::default();
    let parallel = search::search_parallel(&options(workers, fixed, 48, None), &progress).unwrap();
    println!(
        "serial 12 attempts {} ms; parallel 48 attempts on {workers} workers {} ms; best {:?}",
        serial.elapsed_ms, parallel.elapsed_ms, parallel.best
    );
    assert_eq!(parallel.workers, 4);
    assert_eq!(parallel.completed, 48, "{:?}", parallel.attempts);
    assert_eq!(
        progress.finished.load(std::sync::atomic::Ordering::Relaxed),
        48
    );
    assert!(
        parallel.worker_failures.is_empty(),
        "{:?}",
        parallel.worker_failures
    );
    // Branch sessions replay the same checkpoint: equal delays give equal DVs.
    for (a, b) in serial.attempts.iter().zip(&parallel.attempts) {
        assert_eq!((a.delay, a.dvs), (b.delay, b.dvs));
    }
    let best = parallel.best.clone().unwrap();
    let branch = PathBuf::from(best.session.clone().unwrap());
    let manifest: session::Manifest =
        serde_json::from_slice(&fs::read(branch.join("session.json")).unwrap()).unwrap();
    let lineage = manifest.parent.unwrap();
    assert_eq!(lineage.checkpoint, base);
    assert_eq!(
        fs::read(parent.join("session.json")).unwrap(),
        parent_manifest
    );
    let branches = fs::read_dir(&scratch.0)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("yellow-branch-")
        })
        .count();
    // Only the branch holding the best candidate is preserved; the other workers are cleaned up.
    assert_eq!(branches, 1);

    // A branch whose starting SRAM no longer matches its lineage is refused.
    let reopened = session::Session::open(&branch).unwrap();
    drop(reopened);
    let working = branch.join("working.sav");
    let mut bytes = fs::read(&working).unwrap();
    bytes[0] ^= 1;
    fs::write(&working, &bytes).unwrap();
    assert!(session::Session::open(&branch).is_err());

    // A reachable target stops every worker early.
    let target = search::Target {
        attack: 0,
        defense: 0,
        speed: 0,
        special: 0,
        shiny: false,
    };
    let stopped = search::search_parallel(
        &options(2, fixed, 200, Some(target)),
        &search::Progress::default(),
    )
    .unwrap();
    assert!(stopped.target_met);
    assert_eq!(stopped.stop_reason, "target met");
    assert!(stopped.attempts.len() < 10, "{}", stopped.attempts.len());

    // A cancelled search stops after the current attempts and says so.
    let cancelled = search::Progress::default();
    cancelled
        .cancel
        .store(true, std::sync::atomic::Ordering::Release);
    let early = search::search_parallel(&options(2, fixed, 200, None), &cancelled).unwrap();
    assert_eq!(early.stop_reason, "stopped by request");
    assert!(early.attempts.is_empty(), "{:?}", early.attempts);

    // Measured admission starts with one worker and records each step; every
    // delay is still attempted exactly once.
    let measured = search::search_parallel(
        &options(3, search::Admission::Measured, 240, None),
        &search::Progress::default(),
    )
    .unwrap();
    let admission = measured.admission.clone().unwrap();
    println!("{}", serde_json::to_string(&admission).unwrap());
    assert!((1..=3).contains(&admission.admitted), "{admission:?}");
    assert!(!admission.steps.is_empty(), "{admission:?}");
    assert_eq!(admission.steps[0].workers, 1);
    let delays: Vec<u32> = measured.attempts.iter().map(|a| a.delay).collect();
    assert_eq!(delays, (0..240).collect::<Vec<_>>());
    for (a, b) in serial.attempts.iter().zip(&measured.attempts) {
        assert_eq!((a.delay, a.dvs), (b.delay, b.dvs));
    }
}

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn rival_battle_observation_matches_the_party_and_the_battle_ends() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    search::route_to_starter(&mut driver).unwrap();
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let dvs = search::search_one(&mut driver, &base, 1).unwrap();
    let free = routine::advance_until(&mut driver, 6000, |o| o.scene == Scene::Overworld).unwrap();
    let party = free.party.clone().unwrap();
    assert_eq!(party[0].dvs, dvs);
    // Leaving the lab makes the rival challenge the player.
    let challenged = routine::navigate_to(&mut driver, routine::OAKS_LAB, 5, 11, 6000).unwrap();
    let in_battle = routine::advance_until(&mut driver, 6000, |o| o.battle.is_some()).unwrap();
    println!(
        "challenged at {:?}; battle {:?}",
        routine::position(&challenged),
        in_battle.battle
    );
    let battle = in_battle.battle.clone().unwrap();
    assert_eq!(battle.kind, pokebrute::observation::BattleKind::Trainer);
    assert_eq!(battle.player.species.as_deref(), Some("Pikachu"));
    assert_eq!(battle.player.dvs, dvs);
    assert_eq!(battle.player.stats, party[0].stats);
    assert_eq!(battle.opponent.species.as_deref(), Some("Eevee"));
    assert_eq!(battle.opponent.level, 5);
    let (after, outcome) = routine::fight(&mut driver, 30_000).unwrap();
    println!(
        "outcome {outcome:?}; party {:?}; scene {:?}",
        after.party, after.scene
    );
    assert!(after.battle.is_none());
    assert_ne!(outcome, routine::BattleOutcome::Ended);
    if outcome == routine::BattleOutcome::Won {
        assert!(after.party.as_ref().unwrap()[0].experience > party[0].experience);
    }
    assert_eq!(after.party.unwrap()[0].dvs, dvs);
    client.stop().unwrap();
}

#[test]
#[ignore = "Requires the private Yellow ROM and built native bridge; see docs/development.md"]
fn local_scripted_grind_raises_the_lead_on_route_1() {
    use pokebrute::grind;
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/yellow/yellow.gb");
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    search::route_to_starter(&mut driver).unwrap();
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    search::search_one(&mut driver, &base, 1).unwrap();
    routine::advance_until(&mut driver, 6000, |o| o.scene == Scene::Overworld).unwrap();
    grind::to_route_1(&mut driver).unwrap();
    let start = routine::settle(&mut driver, 2000).unwrap();
    assert_eq!(routine::position(&start).map(|p| p.0), Some(grind::ROUTE_1));
    let level = start.party.as_ref().unwrap()[0].level;
    // This save has not been to Viridian City, so Mom is the heal.
    let at_home = |driver: &mut WorkerDriver| {
        grind::heal(driver, grind::HealAt::Auto, pokebrute::journey::Wild::Fight)
    };
    let goal = grind::Goal {
        target_level: level + 2,
        heal_below_percent: 40,
        max_battles: 40,
        wild: pokebrute::journey::Wild::Fight,
    };
    let report = grind::grind(&mut driver, goal, at_home, 400_000, |_| {}).unwrap();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    assert_eq!(report.stop_reason, "target level reached", "{report:?}");
    assert!(report.end_level >= level + 2);
    assert!(report.won >= 1);
    assert_eq!(report.interventions_needed, 0);

    // Heal after any damage so the trip home to Mom and back is exercised.
    // Three levels, because a faster lead can win several battles in a row
    // without being hit.
    let eager = grind::Goal {
        target_level: report.end_level + 3,
        heal_below_percent: 100,
        max_battles: 80,
        wild: pokebrute::journey::Wild::Fight,
    };
    let healed = grind::grind(&mut driver, eager, at_home, 600_000, |_| {}).unwrap();
    println!("{}", serde_json::to_string_pretty(&healed).unwrap());
    assert_eq!(healed.stop_reason, "target level reached", "{healed:?}");
    assert!(healed.heals >= 1, "{healed:?}");
    assert_eq!(healed.interventions_needed, 0);
    client.stop().unwrap();
}

#[test]
#[ignore = "Requires the private Crystal fixture and built native bridge; see docs/development.md"]
fn crystal_starter_search_advances_from_marks_and_saves_in_game() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let fixture = project.join(".local/fixtures/crystal");
    let scratch = Scratch::new();
    let directory = session::prepare(
        &fixture.join("crystal.gbc"),
        Some(&fixture.join("progress.sav")),
        &scratch.0,
    )
    .unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let prompt =
        search::route_to_crystal_starter(&mut driver, search::CrystalStarter::Totodile).unwrap();
    assert_eq!(
        prompt.location.as_ref().unwrap().map.as_deref(),
        Some("ELMS_LAB")
    );
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let early = search::search(&mut driver, &base, 12, None).unwrap();
    assert_eq!(early.completed, 12);
    assert!(early.distinct_outcomes > 6, "{:?}", early.attempts);
    // Advancing the in-memory mark gives the same DVs as starting from the
    // base again, and as one attempt that waits the whole delay at once.
    // Reports sort by delay.
    let marked = search::search_delays(&mut driver, &base, &[1003, 2005, 1003], None).unwrap();
    let dvs = |delay| {
        marked
            .attempts
            .iter()
            .filter(|attempt| attempt.delay == delay)
            .map(|attempt| attempt.dvs.unwrap())
            .collect::<Vec<_>>()
    };
    let repeated = dvs(1003);
    assert_eq!(repeated.len(), 2);
    assert_eq!(repeated[0], repeated[1]);
    let whole = search::search_one(&mut driver, &base, 2005).unwrap();
    assert_eq!(dvs(2005), vec![whole]);
    // Keep the best Totodile, save through the start menu, and export.
    let best = early.best.clone().unwrap();
    driver.restore(&best.checkpoint).unwrap();
    let saved_view = search::save_in_game(&mut driver).unwrap();
    let member = &saved_view.party.as_ref().unwrap()[0];
    assert_eq!(member.nickname.as_deref(), Some("TOTODILE"));
    let export = driver.export().unwrap();
    let saved = game::Game::Crystal
        .inspect_save(&fs::read(&export).unwrap())
        .unwrap();
    assert_eq!(saved.party.len(), 1);
    assert_eq!(saved.party[0].species_index, 158);
    assert_eq!(saved.party[0].dvs, best.dvs);
    assert_eq!(
        saved.party[0].shiny,
        Some(pokebrute::game::gen2_shiny(&best.dvs))
    );
    client.stop().unwrap();
}

#[test]
#[ignore = "Requires the private shiny Crystal result under .local/fixtures/crystal-shiny"]
fn hunted_shiny_starter_survives_a_fresh_boot() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/crystal/crystal.gbc");
    let save = project.join(".local/fixtures/crystal-shiny/shiny-cyndaquil.sav");
    let original = fs::read(&save).unwrap();
    let summary = game::Game::Crystal.inspect_save(&original).unwrap();
    assert_eq!(summary.party[0].shiny, Some(true));
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, Some(&save), &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let booted = routine::continue_saved_game(&mut driver, 8000).unwrap();
    let party = booted.party.clone().unwrap();
    println!("{:?} {:?}", booted.location, party);
    assert_eq!(
        booted.location.as_ref().unwrap().map.as_deref(),
        Some("ELMS_LAB")
    );
    assert_eq!(party.len(), 1);
    assert_eq!(party[0].species.as_deref(), Some("Cyndaquil"));
    // B declines the nickname prompt; the hunt must not type a name.
    assert_eq!(party[0].nickname.as_deref(), Some("CYNDAQUIL"));
    assert_eq!(party[0].shiny, Some(true));
    assert_eq!(party[0].dvs, summary.party[0].dvs);
    client.stop().unwrap();
    assert_eq!(fs::read(&save).unwrap(), original);
}

#[test]
#[ignore = "Requires the private Blue ROM and built native bridge; see docs/development.md"]
fn blue_squirtle_search_saves_and_survives_a_fresh_boot() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/blue/blue.gb");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    // A new game, played to Oak's table, stops at Squirtle's YES/NO prompt.
    let prompt =
        search::route_to_kanto_starter(&mut driver, search::KantoStarter::Squirtle).unwrap();
    assert_eq!(prompt.game_id, game::Game::Blue.id());
    assert_eq!(prompt.party, Some(vec![]));
    assert_eq!(
        routine::position(&prompt).map(|p| p.0),
        Some(routine::OAKS_LAB)
    );
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let report = search::search(&mut driver, &base, 16, None).unwrap();
    assert_eq!(report.completed, 16, "{:?}", report.attempts);
    assert!(
        report.distinct_outcomes > 1,
        "input timing did not vary DVs"
    );
    let best = report.best.clone().unwrap();

    // The same delay reproduces the same DVs.
    let replay = search::search_one(&mut driver, &base, best.delay).unwrap();
    assert_eq!(replay, best.dvs);

    // Save in the game and export: one level 5 Squirtle with those DVs.
    driver.restore(&best.checkpoint).unwrap();
    let saved_view = search::save_in_game(&mut driver).unwrap();
    assert_eq!(
        saved_view.party.as_ref().unwrap()[0].nickname.as_deref(),
        Some("SQUIRTLE")
    );
    let export = driver.export().unwrap();
    let saved = game::Game::Blue
        .inspect_save(&fs::read(&export).unwrap())
        .unwrap();
    assert_eq!(saved.party.len(), 1);
    assert_eq!(saved.party[0].species_index, 0xb1);
    assert_eq!(saved.party[0].level, 5);
    assert_eq!(saved.party[0].dvs, best.dvs);
    client.stop().unwrap();
    drop(client);

    // A fresh worker continues the saved game in Oak's lab.
    let mut client = Client::spawn(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let resumed = routine::continue_saved_game(&mut driver, 6000).unwrap();
    assert_eq!(resumed.party.as_ref().unwrap()[0].dvs, best.dvs);
    assert_eq!(
        routine::position(&resumed).map(|p| p.0),
        Some(routine::OAKS_LAB)
    );
    client.stop().unwrap();
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}

#[test]
#[ignore = "Requires the private Blue fixtures under .local/fixtures/blue"]
fn a_finished_blue_save_reads_as_blue() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = fs::read(project.join(".local/fixtures/blue/blue.gb")).unwrap();
    let save = fs::read(project.join(".local/fixtures/blue/progress.sav")).unwrap();
    assert_eq!(game::Game::identify(&rom).unwrap(), game::Game::Blue);
    let summary = game::Game::Blue.inspect_save(&save).unwrap();
    assert_eq!(summary.party.len(), 6);
    let seen = game::Game::Blue.collection(&save).unwrap();
    assert_eq!(seen.species_total, 151);
    assert!(seen.player.is_some(), "player name did not decode");
    assert!(seen.location.is_some(), "map is not in the table");
    assert!(seen.held.len() >= 6);
    // Gen 1 shows no shinies: unknown, never "not shiny".
    assert!(seen.held.iter().all(|held| held.shiny.is_none()));
    assert!(!seen.owned.is_empty());
    println!(
        "player {:?} at {:?}: {} held, {} owned, boxes read {:?}, unread {:?}",
        seen.player,
        seen.location,
        seen.held.len(),
        seen.owned.len(),
        seen.boxes_read,
        seen.boxes_unread
    );
}

#[test]
#[ignore = "Requires the private Red ROM and built native bridge; see docs/development.md"]
fn red_bulbasaur_search_saves_and_survives_a_fresh_boot() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = project.join(".local/fixtures/red/red.gb");
    let original_rom = fs::read(&rom).unwrap();
    let scratch = Scratch::new();
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let backend = native_backend(&project);
    let mut client = Client::spawn_headless(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();

    // A new game, played to Oak's table, stops at Bulbasaur's YES/NO prompt.
    let prompt =
        search::route_to_kanto_starter(&mut driver, search::KantoStarter::Bulbasaur).unwrap();
    assert_eq!(prompt.game_id, game::Game::Red.id());
    assert_eq!(prompt.party, Some(vec![]));
    assert_eq!(
        routine::position(&prompt).map(|p| p.0),
        Some(routine::OAKS_LAB)
    );
    let base = driver.checkpoint(search::BASE_LABEL).unwrap();
    let report = search::search(&mut driver, &base, 16, None).unwrap();
    assert_eq!(report.completed, 16, "{:?}", report.attempts);
    assert!(
        report.distinct_outcomes > 1,
        "input timing did not vary DVs"
    );
    let best = report.best.clone().unwrap();

    // The same delay reproduces the same DVs.
    let replay = search::search_one(&mut driver, &base, best.delay).unwrap();
    assert_eq!(replay, best.dvs);

    // Save in the game and export: one level 5 Bulbasaur with those DVs.
    driver.restore(&best.checkpoint).unwrap();
    let saved_view = search::save_in_game(&mut driver).unwrap();
    assert_eq!(
        saved_view.party.as_ref().unwrap()[0].nickname.as_deref(),
        Some("BULBASAUR")
    );
    let export = driver.export().unwrap();
    let saved = game::Game::Red
        .inspect_save(&fs::read(&export).unwrap())
        .unwrap();
    assert_eq!(saved.party.len(), 1);
    assert_eq!(saved.party[0].species_index, 0x99);
    assert_eq!(saved.party[0].level, 5);
    assert_eq!(saved.party[0].dvs, best.dvs);
    client.stop().unwrap();
    drop(client);

    // A fresh worker continues the saved game in Oak's lab.
    let mut client = Client::spawn(executable, &directory, &backend).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let resumed = routine::continue_saved_game(&mut driver, 6000).unwrap();
    assert_eq!(resumed.party.as_ref().unwrap()[0].dvs, best.dvs);
    assert_eq!(
        routine::position(&resumed).map(|p| p.0),
        Some(routine::OAKS_LAB)
    );
    client.stop().unwrap();
    assert_eq!(fs::read(&rom).unwrap(), original_rom);
}

#[test]
#[ignore = "Requires the private Red fixtures under .local/fixtures/red"]
fn a_red_save_reads_as_red() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let rom = fs::read(project.join(".local/fixtures/red/red.gb")).unwrap();
    let save = fs::read(project.join(".local/fixtures/red/progress.sav")).unwrap();
    assert_eq!(game::Game::identify(&rom).unwrap(), game::Game::Red);
    let summary = game::Game::Red.inspect_save(&save).unwrap();
    assert!(!summary.party.is_empty());
    let seen = game::Game::Red.collection(&save).unwrap();
    assert_eq!(seen.species_total, 151);
    assert!(seen.player.is_some(), "player name did not decode");
    assert!(seen.location.is_some(), "map is not in the table");
    assert!(seen.held.len() >= summary.party.len());
    // Gen 1 shows no shinies: unknown, never "not shiny".
    assert!(seen.held.iter().all(|held| held.shiny.is_none()));
    assert!(!seen.owned.is_empty());
    println!(
        "player {:?} at {:?}: {} held, {} owned, boxes read {:?}, unread {:?}",
        seen.player,
        seen.location,
        seen.held.len(),
        seen.owned.len(),
        seen.boxes_read,
        seen.boxes_unread
    );
}

#[test]
#[ignore = "Requires the private Red ROM and built native bridge; see docs/development.md"]
fn a_red_save_from_before_the_first_pokemon_is_published() {
    let project = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let scratch = Scratch::new();
    let rom = project.join(".local/fixtures/red/red.gb");
    let directory = session::prepare(&rom, None, &scratch.0).unwrap();
    let executable = Path::new(env!("CARGO_BIN_EXE_pokebrute"));
    let mut client =
        Client::spawn_headless(executable, &directory, &native_backend(&project)).unwrap();
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    pokebrute::routine::start_new_game(&mut driver, 20_000).unwrap();
    search::save_in_game(&mut driver).unwrap();
    client.stop().unwrap();
    let open = session::Session::open(&directory).unwrap();
    assert_eq!(open.revision(), 1);
    let saved = game::Game::Red.inspect_save(&open.save).unwrap();
    assert!(saved.party.is_empty());
}
