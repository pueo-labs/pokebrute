//! LeafGreen's starter search on the real ROM: played from power-on, kept
//! through the game's own save, and continued on a console switched on again.

use pokebrute::{
    client::Client,
    game::{Game, gen3::Starter},
    ledger::{self, Journal, Ledger},
    routine::WorkerDriver,
    search::{self, KANTO_STARTERS, KantoStarter, Roll, leafgreen},
    session,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-leafgreen-{name}-{}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(fs::canonicalize(root).unwrap())
    }

    /// A LeafGreen session, new or from a save.
    fn session(&self, save: Option<&Path>) -> PathBuf {
        session::prepare(&rom(), save, &self.0).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rom() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/leafgreen/leafgreen.gba")
}

fn backend() -> PathBuf {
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

const PROGRAM: &str = env!("CARGO_BIN_EXE_pokebrute");

fn worker(session: &Path) -> Client {
    Client::spawn_headless(Path::new(PROGRAM), session, &backend()).unwrap()
}

/// Run a command; its exit code, its printed report, and its errors.
fn run(arguments: &[&str]) -> (i32, serde_json::Value, String) {
    let output = Command::new(PROGRAM)
        .args(arguments)
        .arg("--backend")
        .arg(backend())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        serde_json::from_slice(&output.stdout).unwrap_or_default(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn starter(value: &serde_json::Value) -> Starter {
    serde_json::from_value(value.clone()).unwrap()
}

#[test]
#[ignore = "Requires the private LeafGreen ROM and built native bridge; see docs/development.md"]
fn every_starter_is_kept_continued_and_proven() {
    for choice in KANTO_STARTERS {
        let name = choice.name().to_lowercase();
        let scratch = Scratch::new(&name);
        let session = scratch.session(None);
        let path = session.to_str().unwrap();
        // Refused before anything is played.
        for (target, reason) in [
            ("perfect", "1 in 716 million"),
            ("adamant,total:186", "never gives"),
        ] {
            let (code, _, errors) = run(&["starter-search", "--session", path, "--target", target]);
            assert_eq!(code, 1);
            assert!(errors.contains(reason), "{errors}");
        }
        let (code, output, errors) = run(&[
            "starter-search",
            "--session",
            path,
            "--starter",
            &name,
            "--target",
            "best",
            "--attempts",
            "40",
            "--save",
            "best",
        ]);
        assert_eq!(code, 0, "{errors}");
        let report = &output["report"];
        assert_eq!(report["completed"], 40);
        assert_eq!(report["distinct_outcomes"], 40);
        let best = starter(&report["best"]["starter"]);
        assert_eq!(best.species_index, choice.gen3_species());
        assert!(output["cold_boot"].is_string(), "{output}");

        // The exported flash, parsed here, holds that starter and only it.
        let export = PathBuf::from(output["export"].as_str().unwrap());
        let flash = fs::read(&export).unwrap();
        assert_eq!(flash.len(), 131_072);
        let party = pokebrute::game::gen3::saved_starters(Game::LeafGreen, &flash).unwrap();
        assert_eq!(party, [best]);

        // So does the game itself, in a session that starts from the export
        // and has never seen the search.
        let fresh = scratch.session(Some(&export));
        let mut client = worker(&fresh);
        let mut driver = WorkerDriver::start(&mut client).unwrap();
        best.continued(&mut driver).unwrap();
        client.stop().unwrap();
        drop(client);

        // A saved game is not a new one, and neither is one whose newest
        // save is damaged: the game goes on from the older one.
        let mut damaged = flash.clone();
        let slot = 14 * 4096;
        let (older, newer) = damaged[..2 * slot].split_at_mut(slot);
        let (older, newer) = match older[0xff8..0xffc] == [0xff; 4] {
            true => (newer, older),
            false => (older, newer),
        };
        newer.copy_from_slice(older);
        for sector in newer.as_chunks_mut::<4096>().0 {
            let counter = u32::from_le_bytes(sector[0xffc..].try_into().unwrap());
            sector[0xffc..].copy_from_slice(&(counter + 1).to_le_bytes());
        }
        newer[5 * 4096 + 100] ^= 1;
        let file = scratch.0.join("damaged.sav");
        fs::write(&file, damaged).unwrap();
        for session in [&fresh, &scratch.session(Some(&file))] {
            let (code, _, errors) =
                run(&["starter-search", "--session", session.to_str().unwrap()]);
            assert_eq!(code, 1);
            assert!(errors.contains("already holds a saved game"), "{errors}");
        }

        let proof = output["proof"]["directory"].as_str().unwrap();
        let rom = rom();
        let (code, checked, errors) = run(&["verify", proof, "--rom", rom.to_str().unwrap()]);
        assert_eq!(
            (code, &checked["result"]),
            (0, &"verified".into()),
            "{errors}"
        );
        assert_eq!(starter(&checked["starter"]), best);
        // A better starter than the game gave is not proven.
        let file = Path::new(proof).join("proof.json");
        let mut forged: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(forged["schema_version"], 2);
        let value = &mut forged["found"]["starter"]["ivs"]["attack"];
        *value = (31 - value.as_u64().unwrap()).into();
        fs::write(&file, forged.to_string()).unwrap();
        let (code, checked, _) = run(&["verify", proof, "--rom", rom.to_str().unwrap()]);
        assert_eq!((code, &checked["result"]), (1, &"failed".into()));
        println!(
            "{name}: {} kept at delay {}, {} frames verified",
            best.describe(),
            report["best"]["delay"],
            checked["frames"]
        );
    }
}

#[test]
#[ignore = "Requires the private LeafGreen ROM and built native bridge; see docs/development.md"]
fn workers_play_games_of_their_own_and_a_found_wait_replays() {
    let scratch = Scratch::new("workers");
    let parent = scratch.session(None);
    let choice = KantoStarter::Squirtle;
    let mut client = worker(&parent);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    leafgreen::route_to_naming(&mut driver).unwrap();
    let base = driver.checkpoint(leafgreen::BASE_LABEL).unwrap();
    client.stop().unwrap();
    drop(client);

    let key = ledger::Key {
        schema_version: ledger::SCHEMA_VERSION,
        schedule_version: ledger::SCHEDULE_VERSION,
        rom_sha256: Game::LeafGreen.rom_sha256().into(),
        engine: "test".into(),
        bridge_abi: 6,
        bridge_sha256: "test".into(),
        start_sha256: "test".into(),
        state_sha256: None,
        method: "starter/squirtle".into(),
    };
    let hunt = |target: &str, attempts| {
        let kept = Ledger::<Starter>::open(&parent, &key).unwrap();
        let mut progress = search::Progress::default();
        progress.skip = kept.played();
        progress.trainers = std::sync::Mutex::new(kept.trainers());
        progress.journal = Some(Journal::new(kept));
        let program = Path::new(PROGRAM);
        let options = search::Parallel::<Starter> {
            executable: program,
            backend: &backend(),
            parent: &parent,
            base: &base,
            workers: 4,
            admission: search::Admission::Fixed,
            first_delay: progress.skip.span(0, 1).start,
            attempts,
            target: Some(leafgreen::Wish::parse(target).unwrap()),
            memory: None,
        };
        let report = search::search_parallel_for(&options, choice, &progress).unwrap();
        assert!(report.worker_failures.is_empty(), "{report:?}");
        let summary = progress.journal.unwrap().finish("done", options.target);
        (report, summary)
    };
    // Every worker's attempts are its own trainer's, and none repeats.
    let mut seen = BTreeSet::new();
    let mut trainers: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut check = |report: &search::Report<Starter>| {
        for attempt in &report.attempts {
            let found = attempt.dvs.unwrap_or_else(|| panic!("{attempt:?}"));
            assert_eq!(found.species_index, 7);
            assert!(seen.insert(found), "{attempt:?} repeats another attempt");
            let game = attempt.delay / Starter::GAME_DELAYS;
            trainers.entry(game).or_default().insert(found.trainer());
        }
        assert_eq!(report.duplicate_outcomes, 0);
    };
    // A sum of 186 is not met, so the whole budget is played.
    let (missed, _) = hunt("total:186", 1200);
    assert_eq!((missed.completed, missed.target_met), (1200, false));
    assert_eq!(missed.stop_reason, "attempt budget exhausted");
    check(&missed);
    let (found, summary) = hunt("total:145,timid", 40_000);
    assert!(found.target_met, "{:?}", found.best);
    check(&found);
    assert_eq!((summary.repeated, summary.conflicts), (0, 0));
    assert_eq!(summary.cumulative.distinct_outcomes as usize, seen.len());
    assert_eq!(trainers.len(), 4, "one new game for each worker");
    let ids: BTreeSet<_> = trainers.values().collect();
    assert_eq!(ids.len(), 4, "{trainers:?}");
    assert!(trainers.values().all(|ids| ids.len() == 1), "{trainers:?}");

    // The found wait, played again in a new worker, gives the same Pokemon,
    // and so does the checkpoint that preserved it.
    let best = found.best.unwrap();
    let mut client = worker(&parent);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    let again = search::search_these::<Starter>(
        &mut driver,
        &base,
        choice,
        std::iter::once(best.delay),
        None,
        &search::Progress::default(),
    )
    .unwrap();
    assert_eq!(again.attempts[0].dvs, Some(best.dvs));
    client.stop().unwrap();
    drop(client);
    let branch = PathBuf::from(best.session.clone().unwrap());
    let mut client = worker(&branch);
    let mut driver = WorkerDriver::start(&mut client).unwrap();
    driver.restore(&best.checkpoint).unwrap();
    best.dvs.save(&mut driver).unwrap();
    let flash = fs::read(driver.export().unwrap()).unwrap();
    assert!(
        best.dvs
            .saved_in(Game::LeafGreen, &flash)
            .unwrap()
            .is_some()
    );
    client.stop().unwrap();
    println!(
        "{} attempts by 4 workers, all different; {} at delay {}, played again",
        seen.len(),
        best.dvs.describe(),
        best.delay
    );
}

#[cfg(unix)]
#[test]
#[ignore = "Requires the private LeafGreen ROM and built native bridge; see docs/development.md"]
fn a_starter_saved_but_not_exported_is_exported_by_the_printed_command() {
    let scratch = Scratch::new("unexported");
    let session = scratch.session(None);
    // Nothing can be written where the exports go.
    use std::os::unix::fs::PermissionsExt;
    let exports = session.join("exports");
    let allow = |mode| fs::set_permissions(&exports, fs::Permissions::from_mode(mode)).unwrap();
    fs::create_dir_all(&exports).unwrap();
    allow(0o500);
    let (code, output, errors) = run(&[
        "starter-search",
        "--session",
        session.to_str().unwrap(),
        "--target",
        "best",
        "--attempts",
        "2",
        "--save",
        "best",
    ]);
    allow(0o700);
    assert_eq!(code, 1);
    assert!(
        output["export"].is_null() && output["export_error"].is_string(),
        "{errors}"
    );
    assert!(output["report"]["best"].is_object());
    assert!(!errors.contains("was not saved"), "{errors}");
    let note = output["note"].as_str().unwrap();
    let (_, command) = note.split_once("pokebrute ").unwrap();
    assert!(command.starts_with("export "), "{note}");
    let exported = Command::new(PROGRAM)
        .args(command.split(' '))
        .output()
        .unwrap();
    assert!(exported.status.success(), "{exported:?}");
    assert_eq!(fs::read_dir(&exports).unwrap().count(), 1);
}

#[test]
#[ignore = "Requires the private LeafGreen ROM and built native bridge; see docs/development.md"]
fn another_starter_is_found_without_the_first_or_a_replay() {
    let scratch = Scratch::new("another");
    let session = scratch.session(None);
    let search = |more: &[&str]| {
        let mut arguments = vec!["starter-search", "--session", session.to_str().unwrap()];
        arguments.extend(["--target", "total:130", "--attempts", "2000"]);
        arguments.extend(more);
        let (code, output, errors) = run(&arguments);
        assert_eq!(code, 0, "{errors}");
        output
    };
    let mut found = BTreeSet::new();
    let first = search(&[]);
    assert!(found.insert(first["report"]["best"]["delay"].as_u64().unwrap()));
    // The same command gives the same starter and says how to go on.
    let again = search(&[]);
    assert_eq!(
        again["report"]["best"]["starter"],
        first["report"]["best"]["starter"]
    );
    assert!(again["note"].as_str().unwrap().contains("--another"));
    for _ in 0..3 {
        let next = search(&["--another"]);
        assert_eq!(next["report"]["ledger"]["repeated"], 0);
        assert!(found.insert(next["report"]["best"]["delay"].as_u64().unwrap()));
    }
    // Once one is saved here, this session has no new game to search.
    let saved = search(&["--save", "best"]);
    let note = saved["note"].as_str().unwrap();
    assert!(note.contains("prepare a new session"), "{note}");
    println!("found at {found:?}");
}

#[cfg(unix)]
#[test]
#[ignore = "Requires the private LeafGreen ROM and built native bridge; see docs/development.md"]
fn an_interrupted_search_keeps_its_best_and_the_printed_command_saves_it() {
    use std::process::Stdio;
    let scratch = Scratch::new("interrupted");
    let session = scratch.session(None);
    let arguments = [
        "starter-search",
        "--session",
        session.to_str().unwrap(),
        "--starter",
        "squirtle",
        "--target",
        "shiny,total:186",
        "--workers",
        "2",
        "--admission",
        "fixed",
    ];
    let child = Command::new(PROGRAM)
        .args(arguments)
        .arg("--backend")
        .arg(backend())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Until outcomes are on disk, not for a guessed time.
    let started = std::time::Instant::now();
    let lines = || -> usize {
        fs::read_dir(session.join("ledger"))
            .into_iter()
            .flatten()
            .map(|file| fs::read_to_string(file.unwrap().path()).unwrap_or_default())
            .map(|text| text.lines().count())
            .sum()
    };
    while lines() < 4 {
        assert!(started.elapsed().as_secs() < 300, "no attempt was recorded");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    // SAFETY: sends a signal to the child this test started and still owns.
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let output = child.wait_with_output().unwrap();
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let report = &printed["report"];
    assert_eq!(report["stop_reason"], "stopped by request");
    let played = report["ledger"]["new"].as_u64().unwrap();
    assert!(played > 0 && report["ledger"]["repeated"] == 0);
    let best = &report["best"];
    let kept = Path::new(best["session"].as_str().unwrap())
        .join("checkpoints")
        .join(best["checkpoint"].as_str().unwrap());
    assert!(kept.join("state.bin").is_file());

    // The command the note prints saves that best, from the first session.
    let note = printed["note"].as_str().unwrap();
    let command = note.split_once("pokebrute ").unwrap().1;
    let command = command.split_once(". ").unwrap().0;
    let command: Vec<&str> = command
        .split(' ')
        .map(|word| word.trim_matches(['\'', '"']))
        .collect();
    assert!(command.contains(&session.to_str().unwrap()), "{note}");
    let (code, again, errors) = run(&command);
    assert_eq!(code, 0, "{errors}");
    assert_eq!(again["report"]["best"]["starter"], best["starter"]);
    assert_eq!(again["report"]["ledger"]["repeated"], 1);
    assert_eq!(again["report"]["ledger"]["conflicts"], 0);
    assert!(again["cold_boot"].is_string() && again["proof"].is_object());
    println!("stopped after {played} attempts; the best was saved later");
}
