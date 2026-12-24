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
    process::{Child, Command, Stdio},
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
    let output = command(name, session, arguments).output().unwrap();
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

/// Every folder beside the session: a hunt that ended leaves none.
fn others(session: &Path) -> Vec<PathBuf> {
    fs::read_dir(session.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path != session)
        .collect()
}

fn party(session: &Path, revision: u64) -> Vec<(u8, Dvs)> {
    let save = Session::open(session)
        .unwrap()
        .revision_save(revision)
        .unwrap();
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
/// The hunt that did not find two is settled first.
fn two_at_once(session: &Path, more: &[&str]) -> Value {
    for frames in 0..6u32 {
        let frames = (60_000 + frames).to_string();
        let mut arguments = vec!["--map", "ROUTE_29", "--target", "species:16"];
        arguments.extend([
            "--workers",
            "8",
            "--admission",
            "fixed",
            "--frames",
            &frames,
        ]);
        arguments.extend(more);
        let report = well("hunt", session, &arguments);
        assert!(others(session).is_empty());
        if report["finds"].as_array().unwrap().len() > 1 {
            return report;
        }
        for find in report["finds"].as_array().unwrap() {
            if find["state"] == "undecided" {
                let id = find["checkpoint"].as_str().unwrap();
                well("hunt", session, &["--set-aside", id]);
            }
        }
    }
    panic!("no two finds at once in six hunts");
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
    assert_eq!(Session::open(&session).unwrap().revision(), 1);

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
    assert_eq!(Session::open(&session).unwrap().revision(), 3);

    let (chosen, ended_well, said) = played(&session, &other["catch"]);
    assert!(ended_well, "{said}");
    assert!(said.contains("goes back to revision 1"), "{said}");
    assert_eq!(chosen["sealed"], true);
    assert_eq!(chosen["current_save"]["revision"], 4);
    assert_eq!(chosen["current_save"]["instead_of"], 3);
    let open = Session::open(&session).unwrap();
    assert_eq!(
        (open.revision(), open.revision_parent(4).unwrap()),
        (4, Some(1))
    );
    drop(open);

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
    assert!(
        Command::new("cp")
            .arg("-r")
            .args([&session, &copy])
            .status()
            .unwrap()
            .success()
    );

    let report = two_at_once(&session, &["--catch"]);
    assert_eq!(report["catch"]["sealed"], true, "{report}");
    let found = report["finds"].as_array().unwrap();
    assert_eq!(found[0]["state"], "caught");
    assert!(found[1..].iter().all(|find| find["state"] == "set_aside"));
    let head = Session::open(&session).unwrap().revision();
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
            labels.insert(receipt["label"].as_str().unwrap().to_owned());
        }
    }
    labels
}

fn start(session: &Path, arguments: &[&str]) -> Child {
    command("hunt", session, arguments)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn signal(pid: u32, name: &str) {
    let sent = Command::new("kill").args([name, &pid.to_string()]).status();
    assert!(sent.unwrap().success());
}

fn workers_of(pid: u32) -> Vec<u32> {
    let children = Command::new("pgrep")
        .args(["-P", &pid.to_string()])
        .output();
    let children = String::from_utf8(children.unwrap().stdout).unwrap();
    children.lines().map(|pid| pid.parse().unwrap()).collect()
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
        assert_eq!(Session::open(&session).unwrap().revision(), 1);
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
    let copy = |from: &Path, to: &Path| {
        let _ = fs::remove_dir_all(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        let copied = Command::new("cp").arg("-r").args([from, to]).status();
        assert!(copied.unwrap().success());
    };
    copy(&session, &after);
    let first: Vec<_> = commands[0].iter().map(String::as_str).collect();
    well("hunt", &after, &first);
    let mut back: Vec<_> = commands[1].iter().map(String::as_str).collect();
    back.extend(["--instead-of", "2"]);

    let second: Vec<_> = commands[1].iter().map(String::as_str).collect();
    let tried = scratch.0.join("tried/session");
    let mut seen = BTreeSet::new();
    for (from, head, command, wanted) in [(&session, 1, &second, 1), (&after, 2, &back, 1)] {
        // How long it takes here, so that the kills fall all along it.
        copy(from, &tried);
        let started = Instant::now();
        well("hunt", &tried, command);
        let whole = started.elapsed();
        for part in 1..12u32 {
            copy(from, &tried);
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
            let now = Session::open(&tried).unwrap().revision();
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
        let child = start(&session, &hunt);
        let limit = Instant::now() + Duration::from_secs(30);
        while workers_of(child.id()).len() < 3 {
            assert!(Instant::now() < limit);
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(700));
        signal(workers_of(child.id())[0], "-KILL");
        thread::sleep(Duration::from_millis(700));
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
        --workers 4 --admission fixed --frames 60000 --catch > "$2/$5" || true
}
hunt "$1" "$2" "$3" "$4" full.json
ls "$2/disk/session/revisions" > "$2/revisions"
rm "$2/disk/ballast"
hunt "$1" "$2" "$3" "$4" again.json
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
        let status = Command::new("unshare")
            .args(["-Urm", "sh", "-c", SCRIPT, "sh"])
            .args([
                session.as_path(),
                &folder,
                Path::new(env!("CARGO_BIN_EXE_pokebrute")),
            ])
            .arg(free.to_string())
            .status();
        assert!(status.unwrap().success());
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
        assert!(kept.iter().all(|find| !lost.contains(find)), "{full}");
        // Catching one would save, and lose the way back to the others.
        assert!(full.get("catch").is_none(), "{full}");
        let revisions = fs::read_to_string(folder.join("revisions")).unwrap();
        assert_eq!(revisions.lines().count(), 1, "{revisions}");
        if kept.is_empty() {
            let again = dvs(&read("finds.json"), "finds");
            assert!(again.iter().any(|find| lost.contains(find)), "{again:?}");
        } else {
            some_of_each += 1;
        }
    }
    assert!(unwritten > 1 && some_of_each > 0);
}
