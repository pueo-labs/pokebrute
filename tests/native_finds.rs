//! What a wild hunt finds is kept, on the real ROM: several finds from one
//! save, the choice between them, and hunts that are killed.
#![cfg(unix)]

use pokebrute::{
    game::{Dvs, Game},
    session::{self, Session, finds},
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

const SENTRET: u8 = 161;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-native-finds-{}-{:?}",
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

/// The tests here share one process. A child that any of them starts holds a
/// copy of every open file until it runs its own program, so a session's lock
/// that was let go can still be held for a moment. No process is started while
/// a test has a session open.
static STARTING: Mutex<()> = Mutex::new(());

fn spawn(command: &mut Command) -> Child {
    let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    command.spawn().unwrap()
}

fn ended_well(command: &mut Command) -> bool {
    spawn(command).wait().unwrap().success()
}

fn output(command: &mut Command) -> Output {
    let command = command.stdout(Stdio::piped()).stderr(Stdio::piped());
    spawn(command).wait_with_output().unwrap()
}

fn opened<T>(session: &Path, look: impl FnOnce(&Session) -> T) -> T {
    let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    look(&Session::open(session).unwrap())
}

fn newest(session: &Path) -> u64 {
    opened(session, Session::revision)
}

fn command(name: &str, session: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pokebrute"));
    command.args([name, "--session"]).arg(session);
    if name != "export" {
        command.arg("--backend").arg(native_backend());
    }
    command.args(arguments);
    command
}

/// The printed report, whether it ended well, and what it said on the way.
fn run(name: &str, session: &Path, arguments: &[&str]) -> (Value, bool, String) {
    let output = output(&mut command(name, session, arguments));
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    let report = serde_json::from_slice(&output.stdout).unwrap_or_default();
    (report, output.status.success(), said)
}

fn well(name: &str, session: &Path, arguments: &[&str]) -> Value {
    let (report, ended_well, said) = run(name, session, arguments);
    assert!(ended_well, "{name} {arguments:?}: {said}");
    report
}

/// A session on Route 29 with Poke Balls, in a folder of its own.
fn on_route_29(scratch: &Scratch) -> PathBuf {
    reached(scratch, "poke-balls")
}

fn reached(scratch: &Scratch, until: &str) -> PathBuf {
    let rom = Path::new(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/crystal/crystal.gbc");
    let directory = session::prepare(&rom, None, &scratch.0.join("sessions")).unwrap();
    let reached = well("reach", &directory, &["--until", until]);
    assert_eq!(reached["saved"], true);
    directory
}

fn copy_session(from: &Path, to: &Path) {
    let _ = fs::remove_dir_all(to);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    assert!(ended_well(Command::new("cp").arg("-r").args([from, to])));
}

/// Every folder beside the session: a hunt that ended leaves none.
fn others(session: &Path) -> Vec<PathBuf> {
    fs::read_dir(session.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path != session)
        .collect()
}

fn party(session: &Path, revision: u64) -> Vec<(u8, Dvs)> {
    let save = opened(session, |open| open.revision_save(revision).unwrap());
    party_of(&save)
}

fn party_of(save: &[u8]) -> Vec<(u8, Dvs)> {
    let summary = Game::Crystal.inspect_save(save).unwrap();
    let members = summary.party.iter();
    members
        .map(|member| (member.species_index, member.dvs))
        .collect()
}

fn listed(session: &Path) -> Vec<finds::Entry> {
    finds::list(session).unwrap()
}

/// Hunt a common Pokemon with several workers until two finds come at once.
/// Every try starts from the same save, with all its balls, and waits longer
/// than the one before. The first two differ: workers a frame apart can meet
/// the very same Pokemon, and then its save does not say which find it is.
fn two_at_once(session: &Path, more: &[&str]) -> Value {
    let folder = session.parent().unwrap();
    let before = folder.with_file_name("before-the-hunt");
    copy_session(session, &before);
    for attempt in 0..6u32 {
        if attempt > 0 {
            copy_session(&before, session);
        }
        let wait = (attempt * 8).to_string();
        let mut arguments = vec!["--map", "ROUTE_29", "--target", "species:16"];
        arguments.extend([
            "--workers",
            "8",
            "--admission",
            "fixed",
            "--frames",
            "60000",
            "--wait",
            &wait,
        ]);
        arguments.extend(more);
        let (report, ended_well, said) = run("hunt", session, &arguments);
        // Every ball may miss. Nothing else may go wrong.
        let missed = report["catch"]["catch"]["end"] == "no balls";
        assert!(ended_well || missed, "{said}");
        assert!(others(session).is_empty());
        let finds = report["finds"].as_array().unwrap();
        if ended_well && finds.len() > 1 && finds[0]["dvs"] != finds[1]["dvs"] {
            return report;
        }
    }
    panic!("no two different finds at once in six hunts");
}

fn arguments(catch: &Value) -> Vec<String> {
    // The commands are printed for a shell. These paths need no quotes.
    let words = catch.as_str().unwrap().split_whitespace();
    let words = words.skip_while(|word| *word != "--method");
    words.map(str::to_owned).collect()
}

fn played(session: &Path, catch: &Value) -> (Value, bool, String) {
    let words = arguments(catch);
    run(
        "hunt",
        session,
        &words.iter().map(String::as_str).collect::<Vec<_>>(),
    )
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn one_of_two_finds_is_chosen_and_the_choice_can_be_changed() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let report = two_at_once(&session, &[]);
    let found = report["finds"].as_array().unwrap().clone();
    assert!(found.iter().all(|find| find["state"] == "undecided"));
    let base = party(&session, 1);

    // No other hunt starts, with one worker or with several.
    let hunts = fs::read_dir(session.join("hunts")).unwrap().count();
    for workers in ["1", "4"] {
        let hunt = [
            "--map",
            "ROUTE_29",
            "--frames",
            "9000",
            "--workers",
            workers,
        ];
        let (refused, ended_well, said) = run("hunt", &session, &hunt);
        assert!(!ended_well && said.contains("Not hunting"), "{said}");
        assert_eq!(refused["finds"].as_array().unwrap(), &found);
    }
    assert_eq!(fs::read_dir(session.join("hunts")).unwrap().count(), hunts);
    assert_eq!(newest(&session), 1);

    // Catching the best one sets the others aside and names them.
    let (caught, ended_well, said) = played(&session, &found[0]["catch"]);
    assert!(ended_well, "{said}");
    assert_eq!(caught["sealed"], true);
    assert_eq!(caught["fresh_boot_holds_it"], true);
    assert_eq!(caught["find"]["caught_in_revision"], 2);
    let aside = caught["others_set_aside"].as_array().unwrap();
    assert_eq!(aside.len(), found.len() - 1);
    let entries = listed(&session);
    let entry = |id: &Value| {
        let id = id.as_str().unwrap();
        let mut entries = entries.iter();
        entries.find(|entry| entry.find.checkpoint == id).unwrap()
    };
    let a = entry(&found[0]["checkpoint"]).find.clone();
    let b = entry(&found[1]["checkpoint"]).find.clone();
    let (a, b) = ((a.species_index, a.dvs), (b.species_index, b.dvs));
    assert_ne!(a, b);

    // The next hunt starts from the save that holds it, and adds to it.
    let more = ["--map", "ROUTE_29", "--target", "species:161"];
    let more = [&more[..], &["--frames", "120000", "--catch"]].concat();
    let next = loop {
        // Few balls are left, and they may miss. The save still has them, so
        // the next Sentret can be tried once this one is set aside.
        let (next, ended_well, said) = run("hunt", &session, &more);
        if ended_well {
            break next;
        }
        assert_eq!(next["catch"]["end"], "no balls", "{said}");
        let id = next["match_checkpoint"].as_str().unwrap();
        well("hunt", &session, &["--set-aside", id]);
    };
    assert_eq!(
        (&next["save_revision"], &next["sealed"]),
        (&2.into(), &true.into())
    );
    let both = party(&session, 3);
    assert_eq!(both.len(), base.len() + 2);
    assert!(both.contains(&a) && both.iter().any(|member| member.0 == SENTRET));

    // Going back for the other one says what it costs, and does nothing
    // until it is told which save it replaces.
    let list = well("hunt", &session, &["--finds"]);
    let other = list["finds"].as_array().unwrap().iter();
    let mut other = other.filter(|find| find["checkpoint"] == found[1]["checkpoint"]);
    let other = other.next().unwrap();
    assert_eq!(other["state"], "set_aside");
    let command = arguments(&other["catch"]);
    let (instead, revision) = (&command[command.len() - 2], &command[command.len() - 1]);
    assert_eq!((instead.as_str(), revision.as_str()), ("--instead-of", "3"));
    let plain: Vec<_> = command[..command.len() - 2]
        .iter()
        .map(String::as_str)
        .collect();
    let (_, ended_well, said) = run("hunt", &session, &plain);
    assert!(
        !ended_well && said.contains("Nothing was started"),
        "{said}"
    );
    let stale = [&plain[..], &["--instead-of", "2"]].concat();
    assert!(!run("hunt", &session, &stale).1);
    assert_eq!(newest(&session), 3);

    let (chosen, ended_well, said) = played(&session, &other["catch"]);
    assert!(ended_well, "{said}");
    assert!(said.contains("goes back to revision 1"), "{said}");
    assert_eq!(chosen["sealed"], true);
    assert_eq!(chosen["current_save"]["revision"], 4);
    assert_eq!(chosen["current_save"]["instead_of"], 3);
    let parent = opened(&session, |open| open.revision_parent(4).unwrap());
    assert_eq!((newest(&session), parent), (4, Some(1)));

    // B and not A, and both older saves as they were, each in an export.
    for (revision, holds, lacks) in [
        (2, Some(a), Some(b)),
        (3, Some(a), Some(b)),
        (4, Some(b), Some(a)),
    ] {
        let number = revision.to_string();
        let export = well("export", &session, &["--revision", &number]);
        assert_eq!(export["receipt"]["revision"], revision);
        let save = fs::read(export["export"].as_str().unwrap()).unwrap();
        let party = party_of(&save);
        assert!(holds.is_none_or(|find| party.contains(&find)), "{revision}");
        assert!(
            lacks.is_none_or(|find| !party.contains(&find)),
            "{revision}"
        );
    }
    assert_eq!(party(&session, 4).len(), base.len() + 1);
    assert_eq!(party(&session, 1), base);
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_hunt_with_workers_catches_the_best_of_several() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let copy = scratch.0.join("asked/session");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    assert!(ended_well(
        Command::new("cp").arg("-r").args([&session, &copy])
    ));

    let report = two_at_once(&session, &["--catch"]);
    assert_eq!(report["catch"]["sealed"], true, "{report}");
    let found = report["finds"].as_array().unwrap();
    assert_eq!(found[0]["state"], "caught");
    assert!(found[1..].iter().all(|find| find["state"] == "set_aside"));
    let head = newest(&session);
    let held = party(&session, head);
    for entry in listed(&session) {
        let find = (entry.find.species_index, entry.find.dvs);
        let is_caught = matches!(entry.state, finds::State::Caught { .. });
        assert_eq!(held.contains(&find), is_caught);
    }

    // Asked to leave the choice, it catches none.
    let report = two_at_once(&copy, &["--catch", "--ask-if-several"]);
    assert_eq!(report["catch"], Value::Null);
    let found = report["finds"].as_array().unwrap();
    assert!(found.iter().all(|find| find["state"] == "undecided"));
}

/// Finds whose checkpoint is on disk anywhere beside the session, by their
/// label.
fn on_disk(sessions: &Path) -> BTreeSet<String> {
    let mut labels = BTreeSet::new();
    for session in fs::read_dir(sessions).unwrap() {
        let Ok(checkpoints) = fs::read_dir(session.unwrap().path().join("checkpoints")) else {
            continue;
        };
        for checkpoint in checkpoints {
            let Ok(checkpoint) = checkpoint else {
                continue;
            };
            let path = checkpoint.path();
            if path.file_name().unwrap().to_str().unwrap().starts_with('.') {
                continue;
            }
            // Gone when its branch is removed just now.
            let Ok(receipt) = fs::read(path.join("receipt.json")) else {
                continue;
            };
            let receipt: Value = serde_json::from_slice(&receipt).unwrap();
            let label = receipt["label"].as_str().unwrap();
            // The way here ended with a checkpoint of its own.
            if !label.starts_with("reach ") {
                labels.insert(label.to_owned());
            }
        }
    }
    labels
}

fn start(session: &Path, arguments: &[&str]) -> Child {
    let mut command = command("hunt", session, arguments);
    spawn(command.stdout(Stdio::piped()).stderr(Stdio::null()))
}

/// Whether a hunt of the session has its plan on disk.
fn planned(session: &Path) -> bool {
    let hunts = fs::read_dir(session.join("hunts"));
    let mut hunts = hunts.into_iter().flatten().flatten();
    hunts.any(|hunt| hunt.file_name().to_str().unwrap().starts_with("hunt-"))
}

fn start_saying(session: &Path, arguments: &[&str]) -> Child {
    let mut command = command("hunt", session, arguments);
    spawn(command.stdout(Stdio::null()).stderr(Stdio::piped()))
}

fn signal(pid: u32, name: &str) {
    assert!(ended_well(
        Command::new("kill").args([name, &pid.to_string()])
    ));
}

/// Trials in the ledgers of a session. A hunt writes them about every second.
fn logged(session: &Path) -> usize {
    let files = fs::read_dir(session.join("ledger")).into_iter();
    let files = files.flatten().flatten();
    files
        .map(|file| {
            fs::read_to_string(file.path()).map_or(0, |lines| lines.matches("\"trial\":").count())
        })
        .sum()
}

/// Wait for something a hunt does, which can take long on a busy machine. The
/// hunt is ended when it does not come.
fn until(what: &str, child: &mut Child, happened: impl Fn(u32) -> bool) {
    let limit = Instant::now() + Duration::from_secs(300);
    while !happened(child.id()) {
        let ended = child.try_wait().unwrap();
        if ended.is_some() || Instant::now() > limit {
            let _ = child.kill();
            panic!("{ended:?} before {what}");
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn workers_of(pid: u32) -> Vec<u32> {
    let children = output(Command::new("pgrep").args(["-P", &pid.to_string()]));
    let children = String::from_utf8(children.stdout).unwrap();
    children.lines().map(|pid| pid.parse().unwrap()).collect()
}

/// The same without a process of its own, which takes long on a busy machine.
#[cfg(target_os = "linux")]
fn workers_now(pid: u32) -> Vec<u32> {
    let threads = fs::read_dir(format!("/proc/{pid}/task")).into_iter();
    let lists = threads.flatten().flatten().filter_map(|thread| {
        // Each thread lists what it started.
        fs::read_to_string(thread.path().join("children")).ok()
    });
    let mut workers: Vec<u32> = lists
        .flat_map(|list| {
            let list: Vec<_> = list.split_whitespace().map(str::parse).collect();
            list.into_iter().flatten()
        })
        .collect();
    // The order they were started in, but for the wrap of the numbers.
    workers.sort_unstable();
    workers
}

/// The hunt is killed at many points, some of them right around its finds.
/// Whatever was on disk by then is listed by the next command.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_killed_hunt_loses_no_find_that_reached_the_disk() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let sessions = session.parent().unwrap();
    let hunt = [
        "--map",
        "ROUTE_29",
        "--target",
        "species:16",
        "--workers",
        "6",
    ];
    let hunt = [&hunt[..], &["--admission", "fixed", "--frames", "60000"]].concat();
    let (mut cut_short, mut surfaced) = (0, 0);
    for step in 0..24u64 {
        let mut child = start(&session, &hunt);
        if step % 4 == 0 {
            thread::sleep(Duration::from_millis(20 + step * 15));
        } else {
            // From the moment the first find is on disk.
            while on_disk(sessions).is_empty() && child.try_wait().unwrap().is_none() {
                thread::sleep(Duration::from_micros(200));
            }
            thread::sleep(Duration::from_millis(step / 2));
        }
        let killed = child.try_wait().unwrap().is_none();
        child.kill().unwrap();
        child.wait().unwrap();
        cut_short += u32::from(killed);
        let labels = on_disk(sessions);
        let list = well("hunt", &session, &["--finds"]);
        assert!(others(&session).is_empty(), "{list}");
        let entries = listed(&session);
        let listed: BTreeSet<_> = entries
            .iter()
            .map(|entry| finds::label(entry.find.species_index, &entry.find.dvs))
            .collect();
        assert!(labels.is_subset(&listed), "{labels:?} {listed:?}");
        for entry in entries {
            assert_eq!(entry.trouble, None);
            if entry.state == finds::State::Undecided {
                surfaced += u32::from(killed);
                let id = &entry.find.checkpoint;
                well("hunt", &session, &["--set-aside", id]);
            }
        }
        // Each hunt starts from a clean slate, so that it meets them again.
        for folder in ["finds", "checkpoints", "routes", "hunts"] {
            let _ = fs::remove_dir_all(session.join(folder));
        }
    }
    println!("{cut_short} hunts killed, {surfaced} finds surfaced afterwards");
    assert!(cut_short > 12 && surfaced > 8);
}

/// A worker can outlive its hunt and finish a checkpoint while the next
/// command looks for what was left. Nothing it has open is touched, no hunt
/// starts, and once it is gone its find is listed.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_worker_that_outlives_its_hunt_loses_nothing() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let sessions = session.parent().unwrap().to_owned();
    let hunt = ["--map", "ROUTE_29", "--target", "species:16"];
    let two = ["--workers", "2", "--admission", "fixed", "--wait", "0"];
    let hunt = [&hunt[..], &two, &["--frames", "60000"]].concat();
    let writing = || {
        others(&session).iter().any(|branch| {
            let entries = fs::read_dir(branch.join("checkpoints"));
            entries.into_iter().flatten().flatten().any(|entry| {
                let name = entry.file_name();
                name.to_str().unwrap().starts_with(".pending-")
            })
        })
    };
    let mut caught_writing = 0;
    for _ in 0..12 {
        let mut child = start(&session, &hunt);
        let mut workers = Vec::new();
        while child.try_wait().unwrap().is_none() && !writing() {
            if workers.len() < 2 {
                workers = workers_of(child.id());
            }
        }
        for worker in &workers {
            // One may be gone already.
            output(Command::new("kill").args(["-STOP", &worker.to_string()]));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        let stopped = writing() && on_disk(&sessions).is_empty();
        let list = well("hunt", &session, &["--finds"]);
        if stopped {
            caught_writing += 1;
            let left = list["branches_left"].as_array().unwrap();
            assert_eq!(left.len(), 2, "{list}");
            assert!(left[0]["why"].as_str().unwrap().contains("still has it"));
            let (_, ended_well, said) = run("hunt", &session, &hunt);
            assert!(!ended_well && said.contains("Not hunting"), "{said}");
        }
        for worker in &workers {
            output(Command::new("kill").args(["-CONT", &worker.to_string()]));
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        let list = loop {
            let list = well("hunt", &session, &["--finds"]);
            if list.get("branches_left").is_none() {
                break list;
            }
            assert!(Instant::now() < deadline, "{list}");
        };
        assert!(others(&session).is_empty());
        if stopped {
            assert!(!list["finds"].as_array().unwrap().is_empty(), "{list}");
        }
        for folder in ["finds", "checkpoints", "routes", "hunts"] {
            let _ = fs::remove_dir_all(session.join(folder));
        }
    }
    println!("{caught_writing} of 12 kills came while a checkpoint was written");
    assert!(caught_writing > 2);
}

/// What a hunt met, by worker or by its one worker, as the ledger has it.
fn ledgers(report: &Value) -> Vec<(u64, u64)> {
    let count = |ledger: &Value| {
        (
            ledger["new"].as_u64().unwrap(),
            ledger["repeated"].as_u64().unwrap(),
        )
    };
    match report["workers"].as_array() {
        Some(workers) => workers.iter().map(|seat| count(&seat["ledger"])).collect(),
        None => vec![count(&report["ledger"])],
    }
}

/// The same command plays on, and a find that no longer opens is met again
/// from the wait it was found after.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn the_same_command_plays_new_trials_and_a_wait_plays_old_ones() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let plain = ["--map", "ROUTE_29", "--target", "perfect"];
    let plain = [&plain[..], &["--pass-shinies", "--frames", "9000"]].concat();
    let several = [&plain[..], &["--workers", "2", "--admission", "fixed"]].concat();
    let mut waits = Vec::new();
    for hunt in [&plain, &several, &several, &plain] {
        let report = well("hunt", &session, hunt);
        for (new, repeated) in ledgers(&report) {
            assert!(new > 0 && repeated == 0, "{report}");
        }
        assert!(report.get("replayed").is_none());
        match report["workers"].as_array() {
            Some(seats) => waits.extend(seats.iter().map(|seat| seat["wait"].as_u64().unwrap())),
            None => waits.push(report["wait"].as_u64().unwrap()),
        }
    }
    assert_eq!(waits, [0, 1, 2, 3, 4, 5]);
    // The first two, played again on purpose, count for nothing.
    let again = [&several[..], &["--wait", "0"]].concat();
    let (report, ended_well, said) = run("hunt", &session, &again);
    assert!(ended_well, "{said}");
    assert!(ledgers(&report).iter().all(|&(new, _)| new == 0));
    assert_eq!(report["trials"]["distinct"], 0);
    assert!(report["trials"]["repeated"].as_u64().unwrap() > 0);
    assert!(said.contains("Leave --wait out"), "{said}");
    assert!(report["replayed"].is_string());

    // A find after a wait of its own. Its checkpoint is damaged later.
    let hunt = ["--map", "ROUTE_29", "--target", "species:16"];
    let hunt = [&hunt[..], &["--frames", "60000"]].concat();
    let report = well("hunt", &session, &hunt);
    assert_eq!(
        (&report["stop"], &report["wait"]),
        (&"match".into(), &6.into())
    );
    let id = report["match_checkpoint"].as_str().unwrap();
    let first = listed(&session).remove(0).find;
    well("hunt", &session, &["--set-aside", id]);
    fs::write(session.join("checkpoints").join(id).join("state.bin"), b"").unwrap();
    let list = well("hunt", &session, &["--finds"]);
    let find = &list["finds"][0];
    assert!(find["trouble"].is_string(), "{list}");
    let (report, ended_well, said) = played(&session, &find["meet_again"]["command"]);
    assert!(ended_well, "{said}");
    assert_eq!(report["stop"], "match");
    let entries = listed(&session);
    assert_eq!(entries.len(), 2);
    let met = entries.iter().find(|entry| entry.find.checkpoint != id);
    let met = &met.unwrap().find;
    assert_eq!(
        (met.dvs, met.frame, met.wait),
        (first.dvs, first.frame, first.wait)
    );
}

/// One worker, and a session folder that takes no checkpoint. The find is
/// told of at once, tried again, and met again by the command in the report.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn one_worker_that_cannot_write_its_find_says_how_to_meet_it_again() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let checkpoints = session.join("checkpoints");
    fs::create_dir_all(&checkpoints).unwrap();
    let open = |mode| fs::set_permissions(&checkpoints, fs::Permissions::from_mode(mode)).unwrap();
    let hunt = ["--map", "ROUTE_29", "--target", "species:16"];
    let hunt = [&hunt[..], &["--frames", "60000", "--catch"]].concat();
    open(0o555);
    let (report, ended_well, said) = run("hunt", &session, &hunt);
    open(0o755);
    assert!(!ended_well);
    assert!(said.contains("FOUND AND NOT WRITTEN YET: Pidgey"), "{said}");
    assert!(report["checkpoint_error"].is_string() && report.get("catch").is_none());
    let list = well("hunt", &session, &["--finds"]);
    assert!(list["finds"].as_array().unwrap().is_empty());
    assert_eq!(list["unfinished_hunts"][0]["again"], report["play_again"]);
    let (again, ended_well, said) = played(&session, &report["play_again"][0]);
    assert!(ended_well, "{said}");
    assert_eq!(again["reading"]["dvs"], report["reading"]["dvs"]);
    assert_eq!(listed(&session).len(), 1);

    // One that works at the second try is no loss.
    let id = again["match_checkpoint"].as_str().unwrap();
    well("hunt", &session, &["--set-aside", id]);
    open(0o555);
    let mut child = command("hunt", &session, &hunt[..6]);
    let mut child = spawn(child.stdout(Stdio::piped()).stderr(Stdio::piped()));
    let mut said = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut said, &mut line).unwrap();
    assert!(line.contains("FOUND AND NOT WRITTEN YET"), "{line}");
    open(0o755);
    assert!(child.wait_with_output().unwrap().status.success());
    assert_eq!(listed(&session).len(), 2);
}

/// Standard error is on a full disk, and so is the find. Saying so fails too,
/// and the find is reported as lost all the same.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_find_is_reported_as_lost_when_nothing_can_be_said() {
    use std::os::unix::fs::PermissionsExt;
    let full = || {
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap()
    };
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let checkpoints = session.join("checkpoints");
    fs::create_dir_all(&checkpoints).unwrap();
    let open = |mode| fs::set_permissions(&checkpoints, fs::Permissions::from_mode(mode)).unwrap();
    let hunt = ["--map", "ROUTE_29", "--target", "species:16"];
    let hunt = [&hunt[..], &["--frames", "60000", "--catch"]].concat();
    for workers in ["1", "2"] {
        open(0o555);
        let more = ["--workers", workers, "--admission", "fixed"];
        let mut hunt = command("hunt", &session, &[&hunt[..], &more].concat());
        let hunt = spawn(hunt.stdout(Stdio::piped()).stderr(full()));
        let hunt = hunt.wait_with_output().unwrap();
        open(0o755);
        assert_eq!(hunt.status.code(), Some(1), "{workers}");
        let report: Value = serde_json::from_slice(&hunt.stdout).unwrap();
        assert!(!report["play_again"].as_array().unwrap().is_empty());
        assert!(report.get("catch").is_none());
        let list = well("hunt", &session, &["--finds"]);
        if workers == "1" {
            let open = &list["unfinished_hunts"][0];
            assert_eq!(open["hunt"], report["hunt"], "{list}");
            assert_eq!(open["lost_after_waits"], serde_json::json!([0]));
            let id = open["hunt"].as_str().unwrap();
            well("hunt", &session, &["--set-aside", id]);
        } else {
            // The branches had room for them, and now the session has.
            let finds = list["finds"].as_array().unwrap();
            assert_eq!(finds.len(), report["not_kept"].as_array().unwrap().len());
        }
        let list = well("hunt", &session, &["--finds"]);
        assert!(list.get("unfinished_hunts").is_none(), "{list}");
    }
}

/// The catch is saved and its report is not written. That the other find was
/// set aside is said by the next command, and once it was, not again.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_report_that_was_not_written_counts_as_not_told() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let report = two_at_once(&session, &[]);
    let catch = arguments(&report["finds"][0]["catch"]);
    let catch: Vec<_> = catch.iter().map(String::as_str).collect();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let mut caught = command("hunt", &session, &catch);
    let caught = spawn(caught.stdout(full).stderr(Stdio::piped()));
    let caught = caught.wait_with_output().unwrap();
    let said = String::from_utf8(caught.stderr).unwrap();
    assert_eq!(caught.status.code(), Some(1), "{said}");
    assert!(said.contains("could not be written"), "{said}");
    assert_eq!(newest(&session), 2);
    let other = &report["finds"][1]["checkpoint"];
    // A hunt says it before it plays, and that does not count yet.
    let short = ["--map", "ROUTE_29", "--frames", "100"];
    let mut hunt = command("hunt", &session, &short);
    let hunt = spawn(hunt.stdout(Stdio::null()).stderr(Stdio::piped()));
    let hunt = hunt.wait_with_output().unwrap();
    let said = String::from_utf8(hunt.stderr).unwrap();
    assert!(said.contains(other.as_str().unwrap()), "{said}");
    let list = well("hunt", &session, &["--finds"]);
    assert!(list.get("set_aside_by_a_catch").is_none(), "{list}");
    let finds = list["finds"].as_array().unwrap();
    let find = finds.iter().find(|find| &find["checkpoint"] == other);
    let because = &find.unwrap()["set_aside_by_catching"]["checkpoint"];
    assert_eq!(because, &report["finds"][0]["checkpoint"]);
}

/// A hunt is killed. The next one names it before it plays, and nothing is
/// caught from that save before it was played again or let go.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_hunt_that_was_cut_short_is_not_forgotten() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let map = ["--map", "ROUTE_29", "--target", "perfect"];
    let hunt = [&map[..], &["--frames", "20000"]].concat();
    let mut child = start(&session, &hunt);
    while !planned(&session) {
        thread::sleep(Duration::from_millis(1));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    // Its worker may still be ending.
    let limit = Instant::now() + Duration::from_secs(20);
    let list = loop {
        let (list, ended_well, said) = run("hunt", &session, &["--finds"]);
        if ended_well {
            break list;
        }
        assert!(Instant::now() < limit, "{said}");
        thread::sleep(Duration::from_millis(20));
    };
    let first = list["unfinished_hunts"][0].clone();
    let id = first["hunt"].as_str().unwrap();
    let short = [&map[..], &["--frames", "100"]].concat();
    let mut next = start_saying(&session, &short);
    let mut said = String::new();
    std::io::Read::read_to_string(&mut next.stderr.take().unwrap(), &mut said).unwrap();
    assert!(next.wait().unwrap().success());
    assert!(said.contains(id), "{said}");
    let catch = [&short[..], &["--catch"]].concat();
    let (refused, ended_well, said) = run("hunt", &session, &catch);
    assert!(!ended_well && said.contains("Not catching"), "{said}");
    assert_eq!(refused["unfinished_hunts"][0]["hunt"], id);
    // Played again to its end, it is made up for.
    assert!(played(&session, &first["again"][0]).1);
    let list = well("hunt", &session, &["--finds"]);
    assert!(list.get("unfinished_hunts").is_none(), "{list}");
    assert!(run("hunt", &session, &catch).1);

    // Ctrl-C ends one worker's hunt with a report, and it is not cut short.
    let hunt = [&map[..], &["--frames", "2000000"]].concat();
    let before = logged(&session);
    let mut child = start(&session, &hunt);
    until("its first trial", &mut child, |_| logged(&session) > before);
    signal(child.id(), "-INT");
    let ended = child.wait_with_output().unwrap();
    assert!(ended.status.success());
    let report: Value = serde_json::from_slice(&ended.stdout).unwrap();
    assert_eq!(report["stop"], "interrupted");
    let list = well("hunt", &session, &["--finds"]);
    assert!(list.get("unfinished_hunts").is_none(), "{list}");
}

/// Ctrl-C while the workers are still starting ends a hunt with a report too.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_hunt_that_is_stopped_before_it_plays_is_not_cut_short() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    for workers in ["1", "2"] {
        let _ = fs::remove_dir_all(session.join("hunts"));
        let hunt = [
            "--map",
            "ROUTE_29",
            "--frames",
            "3000",
            "--workers",
            workers,
        ];
        let mut child = start(&session, &hunt);
        until("its plan", &mut child, |_| planned(&session));
        signal(child.id(), "-INT");
        let ended = child.wait_with_output().unwrap();
        assert!(ended.status.success(), "{workers}: {}", ended.status);
        let report: Value = serde_json::from_slice(&ended.stdout).unwrap();
        assert_eq!(report["stop"], "interrupted", "{report}");
        let list = well("hunt", &session, &["--finds"]);
        assert!(list.get("unfinished_hunts").is_none(), "{list}");
        assert!(others(&session).is_empty());
    }
}

/// No other hunt can find something between the look at what is undecided and
/// the plan of this one: the session is not let go before the plan is there.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_hunt_holds_the_session_from_its_look_to_its_plan() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let lock = session.join("writer.lock");
    for workers in ["1", "2"] {
        let _ = fs::remove_dir_all(session.join("hunts"));
        let hunt = ["--map", "ROUTE_29", "--frames", "100", "--workers", workers];
        let mut child = start(&session, &hunt);
        let files = PathBuf::from(format!("/proc/{}/fd", child.id()));
        let holds = || {
            let files = fs::read_dir(&files).into_iter().flatten().flatten();
            files
                .filter_map(|file| fs::read_link(file.path()).ok())
                .any(|file| file == lock)
        };
        while !holds() {
            assert!(child.try_wait().unwrap().is_none(), "it never held it");
        }
        while holds() {}
        assert!(planned(&session), "{workers}");
        assert!(child.wait().unwrap().success());
    }
}

/// Between its plan and its worker a hunt does not hold the session. What
/// another one found by then ends it before anything is pressed.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_find_made_before_the_worker_has_the_session_ends_the_hunt() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let twin = scratch.0.join("twin").join("session");
    copy_session(&session, &twin);
    let hunt = ["--map", "ROUTE_29", "--target", "species:16"];
    let other = well("hunt", &twin, &[&hunt[..], &["--frames", "60000"]].concat());
    let id = other["undecided"][0]["checkpoint"].as_str().unwrap();

    let lock = session.join("writer.lock");
    let mut stopped = false;
    'tries: for _ in 0..50 {
        let _ = fs::remove_dir_all(session.join("hunts"));
        // It meets no perfect one, so that a try that is too late finds nothing.
        let mut child = start_saying(&session, &["--map", "ROUTE_29", "--frames", "3000"]);
        let children = format!("/proc/{0}/task/{0}/children", child.id());
        let worker = loop {
            let list = fs::read_to_string(&children).unwrap_or_default();
            if let Some(worker) = list.split_whitespace().next() {
                break worker.parse::<u32>().unwrap();
            }
            if let Some(ended) = child.try_wait().unwrap() {
                // All of it went by while this test did not run. Try again.
                assert!(ended.success());
                continue 'tries;
            }
        };
        signal(worker, "-STOP");
        // What cannot be looked at, as in the middle of its start, does not
        // count as a worker without the lock.
        let held = fs::read_dir(format!("/proc/{worker}/fd")).map_or(true, |files| {
            files
                .flatten()
                .filter_map(|file| fs::read_link(file.path()).ok())
                .any(|file| file == lock)
        });
        if held {
            // Too late to be in between. Try again.
            signal(worker, "-CONT");
            child.wait_with_output().unwrap();
            continue;
        }
        assert!(planned(&session));
        for folder in ["finds", "checkpoints"] {
            copy_session(&twin.join(folder).join(id), &session.join(folder).join(id));
        }
        signal(worker, "-CONT");
        let ended = child.wait_with_output().unwrap();
        let said = String::from_utf8(ended.stderr).unwrap();
        assert!(!ended.status.success(), "{said}");
        assert!(said.contains("in the meantime"), "{said}");
        stopped = true;
        break;
    }
    assert!(
        stopped,
        "the worker was never seen before it had the session"
    );
    let list = well("hunt", &session, &["--finds"]);
    assert_eq!(list["finds"].as_array().unwrap().len(), 1);
    assert_eq!(list["finds"][0]["checkpoint"], id);
    assert_eq!(list["finds"][0]["state"], "undecided");
    // It played nothing, so there is nothing to make up for.
    let plans = |hunt: &Value| hunt["hunt"] != other["hunt"];
    let open = list["unfinished_hunts"].as_array();
    assert!(!open.into_iter().flatten().any(plans), "{list}");
}

/// The save has moved on and an older find does not open. The command that
/// meets it again plays from the older save, on a copy.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn an_encounter_of_an_older_save_is_met_again_on_a_copy() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let report = two_at_once(&session, &[]);
    assert!(played(&session, &report["finds"][0]["catch"]).1);
    let id = report["finds"][1]["checkpoint"].as_str().unwrap();
    fs::write(session.join("checkpoints").join(id).join("state.bin"), b"").unwrap();
    let again = |list: &Value| {
        let finds = list["finds"].as_array().unwrap();
        let find = finds.iter().find(|find| find["checkpoint"] == id);
        find.unwrap()["meet_again"]["command"].clone()
    };
    let command = again(&well("hunt", &session, &["--finds"]));
    let words = arguments(&command);
    assert_eq!(&words[words.len() - 2..], ["--from-revision", "1"]);
    let mut catching: Vec<_> = words.iter().map(String::as_str).collect();
    catching.push("--catch");
    assert!(!run("hunt", &session, &catching).1);
    let (met, ended_well, said) = played(&session, &command);
    assert!(ended_well, "{said}");
    assert_eq!(met["finds"][0]["found"], report["finds"][1]["found"]);
    assert!(others(&session).is_empty());
    assert_eq!(newest(&session), 2);
    // Catching it goes back, and is asked for as that.
    let catch = arguments(&met["finds"][0]["catch"]);
    assert_eq!(&catch[catch.len() - 2..], ["--instead-of", "2"]);
}

/// A catch that fails, here for want of a ball, decides nothing.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_failed_catch_leaves_every_find_undecided() {
    let scratch = Scratch::new();
    let session = reached(&scratch, "grass");
    let hunt = [
        "--map",
        "ROUTE_29",
        "--target",
        "species:16",
        "--workers",
        "4",
    ];
    let hunt = [
        &hunt[..],
        &["--admission", "fixed", "--frames", "60000", "--catch"],
    ]
    .concat();
    let (report, ended_well, _) = run("hunt", &session, &hunt);
    assert!(!ended_well);
    assert_eq!(report["catch"]["catch"]["end"], "no balls", "{report}");
    let found = report["finds"].as_array().unwrap();
    assert!(!found.is_empty());
    for _ in 0..2 {
        assert!(!played(&session, &found[0]["catch"]).1);
        let entries = listed(&session);
        assert_eq!(entries.len(), found.len());
        assert!(
            entries
                .iter()
                .all(|entry| entry.state == finds::State::Undecided)
        );
        assert_eq!(newest(&session), 1);
    }
}

/// The catch is killed at many points, once as the first choice and once
/// going back for the other find. The newest save is the old one or holds
/// the catch, and the finds say which.
#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_killed_catch_leaves_a_whole_save_and_an_honest_list() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let report = two_at_once(&session, &[]);
    let ids = [0, 1].map(|index| {
        let id = &report["finds"][index]["checkpoint"];
        id.as_str().unwrap().to_owned()
    });
    let commands = [0, 1].map(|index| arguments(&report["finds"][index]["catch"]));
    let after = scratch.0.join("after/session");
    copy_session(&session, &after);
    let first: Vec<_> = commands[0].iter().map(String::as_str).collect();
    well("hunt", &after, &first);
    let mut back: Vec<_> = commands[1].iter().map(String::as_str).collect();
    back.extend(["--instead-of", "2"]);

    let second: Vec<_> = commands[1].iter().map(String::as_str).collect();
    let tried = scratch.0.join("tried/session");
    let mut seen = BTreeSet::new();
    for (from, head, command, wanted) in [(&session, 1, &second, 1), (&after, 2, &back, 1)] {
        // How long it takes here, so that the kills fall all along it.
        copy_session(from, &tried);
        let started = Instant::now();
        well("hunt", &tried, command);
        let whole = started.elapsed();
        for part in 1..12u32 {
            copy_session(from, &tried);
            let mut child = start(&tried, command);
            thread::sleep(whole * part / 11);
            let _ = child.kill();
            child.wait().unwrap();
            // Its worker may still be ending.
            let limit = Instant::now() + Duration::from_secs(20);
            let list = loop {
                let (list, ended_well, said) = run("hunt", &tried, &["--finds"]);
                if ended_well {
                    break list;
                }
                assert!(
                    said.contains("already owned") && Instant::now() < limit,
                    "{said}"
                );
                thread::sleep(Duration::from_millis(20));
            };
            let state = |id: &str| {
                let finds = list["finds"].as_array().unwrap().iter();
                let mut finds = finds.filter(|find| find["checkpoint"] == id);
                finds.next().unwrap()["state"].as_str().unwrap().to_owned()
            };
            let (wanted, other) = (&ids[wanted], &ids[1 - wanted]);
            let entries = listed(&tried);
            let find = entries
                .iter()
                .find(|entry| &entry.find.checkpoint == wanted);
            let find = &find.unwrap().find;
            let now = newest(&tried);
            let holds = party(&tried, now).contains(&(find.species_index, find.dvs));
            assert_eq!(now, if holds { head + 1 } else { head });
            assert_eq!(state(wanted) == "caught", holds, "{list}");
            // Never lost: open, set aside by the catch, or caught before.
            let other = state(other);
            let allowed: &[&str] = if head == 2 {
                &["caught"]
            } else {
                &["undecided", "set_aside"]
            };
            assert!(allowed.contains(&other.as_str()), "{other}");
            seen.insert((head, holds));
        }
    }
    println!("{seen:?}");
    assert!(seen.contains(&(1, false)) && seen.contains(&(2, false)));
}

#[test]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_killed_worker_and_a_signal_end_a_hunt_with_a_report() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    // Nothing on this route is a perfect shiny soon.
    let hunt = [
        "--map",
        "ROUTE_29",
        "--workers",
        "3",
        "--admission",
        "fixed",
    ];
    let hunt = [&hunt[..], &["--frames", "2000000", "--pass-shinies"]].concat();
    for name in ["-INT", "-TERM"] {
        let before = logged(&session);
        let mut child = start(&session, &hunt);
        until("three workers and a trial", &mut child, |id| {
            workers_of(id).len() == 3 && logged(&session) > before
        });
        signal(workers_of(child.id())[0], "-KILL");
        // It is on the list until the hunt has noticed.
        until("the end of the worker", &mut child, |id| {
            workers_of(id).len() == 2
        });
        signal(child.id(), name);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["stop"], "interrupted");
        let seats = report["workers"].as_array().unwrap();
        let failed = seats.iter().filter(|seat| seat["stop"] == "failed");
        assert_eq!(failed.count(), 1, "{report}");
        assert!(report["trials"]["distinct"].as_u64().unwrap() > 0);
        assert!(others(&session).is_empty());
    }
}

/// Processor time of a process so far, in ticks.
#[cfg(target_os = "linux")]
fn ticks(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(fields[11].parse::<u64>().ok()? + fields[12].parse::<u64>().ok()?)
}

/// Lets the workers after the first have a tenth of the processor time it
/// gets, on a busy machine as on a free one: they are stopped whenever they
/// had more. So they add too little, and admission lets them rest.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Throttle {
    /// The processor time of the first worker and of this one when this one
    /// had started up, and since when it is stopped.
    seen: std::collections::BTreeMap<u32, (u64, u64, Option<Instant>)>,
}

#[cfg(target_os = "linux")]
impl Throttle {
    /// Processor time a worker has to itself, to start and to play a little.
    const START: u64 = 100;
    /// A hunt gives up on a worker that is silent for five seconds.
    const LONGEST_STOP: Duration = Duration::from_secs(1);

    /// Whether a later worker rests: it is free to run and does not.
    fn look(&mut self, workers: &[u32]) -> bool {
        let first = ticks(workers[0]).unwrap_or(0);
        let mut rests = false;
        for &worker in &workers[1..] {
            let Some(ran) = ticks(worker).filter(|&ran| ran >= Self::START) else {
                continue;
            };
            let (since, base, stopped) = self.seen.entry(worker).or_insert((first, ran, None));
            let over = (ran - *base) * 10 > first - *since;
            let long = stopped.is_some_and(|since| since.elapsed() > Self::LONGEST_STOP);
            if stopped.is_some() && (long || !over) {
                signal(worker, "-CONT");
                *stopped = None;
            } else if stopped.is_none() && over {
                signal(worker, "-STOP");
                *stopped = Some(Instant::now());
            }
            rests |= !over && !running(worker);
        }
        rests
    }

    fn release(&mut self) {
        for (worker, (_, _, stopped)) in &mut self.seen {
            if stopped.take().is_some() {
                // It may have ended.
                let _ = output(Command::new("kill").args(["-CONT", &worker.to_string()]));
            }
        }
    }
}

/// A stopped worker cannot notice that its hunt is gone.
#[cfg(target_os = "linux")]
impl Drop for Throttle {
    fn drop(&mut self) {
        self.release();
    }
}

/// A long hunt that does not outlive a test that fails.
#[cfg(target_os = "linux")]
struct Long(Option<Child>);

#[cfg(target_os = "linux")]
impl Drop for Long {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Whether any thread of a process runs or would, or is stopped.
#[cfg(target_os = "linux")]
fn running(pid: u32) -> bool {
    let threads = fs::read_dir(format!("/proc/{pid}/task")).into_iter();
    threads.flatten().flatten().any(|thread| {
        let stat = fs::read_to_string(thread.path().join("stat")).unwrap_or_default();
        let state = stat.rsplit_once(") ").map(|(_, rest)| rest.as_bytes()[0]);
        state != Some(b'S')
    })
}

/// Start a hunt and return when one of its workers rests. How long that may
/// take is counted in the processor time of its first worker: on a busy
/// machine that is little for a long while.
///
/// On a very busy machine admission can end with nobody resting: a worker that
/// is silent for five seconds is given up, and a rate from one or two trials
/// can seem to have risen by chance. Then another hunt is started.
#[cfg(target_os = "linux")]
fn resting_hunt(session: &Path, hunt: &[&str]) -> (Long, u32) {
    const WORK: u64 = 8_000;
    'hunts: for _ in 0..8 {
        let long = Long(Some(start(session, hunt)));
        let id = long.0.as_ref().unwrap().id();
        let mut throttle = Throttle::default();
        let mut known = Vec::new();
        let mut moved = (0, Instant::now());
        // One worker was free to run and did nothing at all, while the first
        // one played on for this many ticks.
        let mut still: Option<(u64, Vec<Option<u64>>)> = None;
        loop {
            thread::sleep(Duration::from_millis(10));
            let workers = workers_now(id);
            let first = workers.first().and_then(|&pid| ticks(pid));
            let given_up = known.iter().any(|worker| !workers.contains(worker));
            if given_up || first.is_some_and(|first| first > WORK) {
                drop(throttle);
                drop(long);
                forget_hunts(session);
                continue 'hunts;
            }
            let Some(first) = first else {
                assert!(moved.1.elapsed() < Duration::from_secs(300), "no worker");
                continue;
            };
            if first != moved.0 {
                moved = (first, Instant::now());
            }
            assert!(moved.1.elapsed() < Duration::from_secs(300), "it hangs");
            known.clone_from(&workers);
            if workers.len() < 2 {
                continue;
            }
            let rests = throttle.look(&workers);
            let ran: Vec<_> = workers.iter().map(|&pid| ticks(pid)).collect();
            match &still {
                Some((since, others)) if rests && *others == ran[1..] => {
                    if first >= since + 50 {
                        throttle.release();
                        return (long, id);
                    }
                }
                _ => still = rests.then(|| (first, ran[1..].to_vec())),
            }
        }
    }
    panic!("no worker rested in any hunt");
}

/// Let go of the hunts that were cut short, once their workers are gone.
#[cfg(target_os = "linux")]
fn forget_hunts(session: &Path) {
    let limit = Instant::now() + Duration::from_secs(300);
    let list = loop {
        let (list, ended_well, said) = run("hunt", session, &["--finds"]);
        if ended_well && list.get("branches_left").is_none() {
            break list;
        }
        assert!(Instant::now() < limit, "{list} {said}");
    };
    for hunt in list["unfinished_hunts"].as_array().into_iter().flatten() {
        let id = hunt["hunt"].as_str().unwrap();
        well("hunt", session, &["--set-aside", id]);
    }
}

/// Workers that add too little rest. A hunt is stopped, and one is killed,
/// while a worker rests.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM and built native bridge; see docs/development.md"]
fn a_hunt_can_be_stopped_or_killed_while_a_worker_rests() {
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let hunt = ["--map", "ROUTE_29", "--workers", "4", "--pass-shinies"];
    let hunt = [&hunt[..], &["--frames", "2000000"]].concat();
    for name in ["-INT", "-TERM", "-KILL"] {
        let (mut long, id) = resting_hunt(&session, &hunt);
        let asked = Instant::now();
        signal(id, name);
        let child = long.0.take().unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(asked.elapsed() < Duration::from_secs(20));
        if name == "-KILL" {
            // Its workers end when they notice.
            let limit = Instant::now() + Duration::from_secs(20);
            let list = loop {
                let list = well("hunt", &session, &["--finds"]);
                if list.get("branches_left").is_none() {
                    break list;
                }
                assert!(Instant::now() < limit, "{list}");
            };
            let unfinished = list["unfinished_hunts"].as_array().unwrap();
            assert_eq!(unfinished.len(), 1, "{list}");
        } else {
            assert!(output.status.success());
            let report: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(report["stop"], "interrupted");
            let seats = report["workers"].as_array().unwrap();
            assert!(seats.len() > 1);
            assert!(seats.iter().all(|seat| seat["stop"] == "interrupted"));
        }
        assert!(others(&session).is_empty());
    }
}

/// A really full disk: a small file system in memory, in a mount namespace
/// that only this test's processes see.
#[test]
#[cfg(target_os = "linux")]
#[ignore = "Requires the private Crystal ROM, built native bridge, and user namespaces; see docs/development.md"]
fn a_full_disk_stops_a_hunt_without_a_catch_and_the_same_hunt_finds_it_again() {
    const SCRIPT: &str = r#"
set -e
mkdir "$2/disk"
mount -t tmpfs -o size=64M tmpfs "$2/disk"
cp -r "$1" "$2/disk/session"
free=$(df -k --output=avail "$2/disk" | tail -1)
head -c "$((free - $4))K" /dev/zero > "$2/disk/ballast"
hunt() {
    "$3" hunt --session "$2/disk/session" --map ROUTE_29 --target species:16 \
        --workers 4 --admission fixed --frames 60000 --catch > "$2/$5" 2> "$2/$5.said" || true
}
hunt "$1" "$2" "$3" "$4" full.json
ls "$2/disk/session/revisions" > "$2/revisions"
rm "$2/disk/ballast"
# The first of the encounters that were not written, as the report says.
wait=$(grep -A1 '"play_again"' "$2/full.json" | sed -n 's/.*\(--wait [0-9]*\).*/\1/p')
"$3" hunt --session "$2/disk/session" --map ROUTE_29 --target species:16 \
    --frames 60000 $wait > "$2/again.json" || true
"$3" hunt --session "$2/disk/session" --finds > "$2/finds.json"
"#;
    let scratch = Scratch::new();
    let session = on_route_29(&scratch);
    let mut unwritten = 0;
    let mut some_of_each = 0;
    // Four copies of the 2 MiB ROM, and from no room for a checkpoint beside
    // them to room for one or two.
    for free in [8350, 8420, 8480, 8540, 8600, 8700, 8800] {
        let folder = scratch.0.join(free.to_string());
        fs::create_dir_all(&folder).unwrap();
        let mut command = Command::new("unshare");
        command
            .args(["-Urm", "sh", "-c", SCRIPT, "sh"])
            .args([
                session.as_path(),
                &folder,
                Path::new(env!("CARGO_BIN_EXE_pokebrute")),
            ])
            .arg(free.to_string());
        assert!(ended_well(&mut command));
        let read = |name: &str| -> Value {
            serde_json::from_slice(&fs::read(folder.join(name)).unwrap()).unwrap()
        };
        let full = read("full.json");
        let dvs = |report: &Value, list: &str| -> Vec<String> {
            let list = report[list].as_array().into_iter().flatten();
            list.map(|find| find["dvs"].to_string()).collect()
        };
        let lost = dvs(&full, "not_kept");
        let kept = dvs(&full, "finds");
        println!(
            "{free} KiB free: {} not kept, {} kept",
            lost.len(),
            kept.len()
        );
        if lost.is_empty() {
            continue;
        }
        unwritten += 1;
        let play_again = full["play_again"].as_array().unwrap();
        assert_eq!(play_again.len(), lost.len());
        let said = fs::read_to_string(folder.join("full.json.said")).unwrap();
        assert!(said.contains("FOUND AND NOT WRITTEN YET"), "{said}");
        assert!(kept.iter().all(|find| !lost.contains(find)), "{full}");
        // Catching one would save, and lose the way back to the others.
        assert!(full.get("catch").is_none(), "{full}");
        let revisions = fs::read_to_string(folder.join("revisions")).unwrap();
        assert_eq!(revisions.lines().count(), 1, "{revisions}");
        if kept.is_empty() {
            let again = dvs(&read("finds.json"), "finds");
            assert_eq!(again, lost[..1]);
        } else {
            some_of_each += 1;
        }
    }
    assert!(unwritten > 1 && some_of_each > 0);
}
