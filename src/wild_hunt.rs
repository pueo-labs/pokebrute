//! The hunt command's finds: what may start while one is undecided, how each
//! is caught or set aside, and the hunt with several workers.

use crate::{find::Bridge, hostmem, interrupt, session_game, shell_word};
use pokebrute::{
    Result,
    game::{self, methods::species_name},
    hunt::{self, Method, Reading, Target, Verdict},
    ledger::Ledger,
    search::Admission,
    session::{
        Session,
        finds::{self, Asked, Engine, Entry, Find, Kind, Plan, Recovered, State},
    },
    wild::{self, Hunt, Progress, Workers},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// Workers of a killed hunt may still be stopping.
const LEAVING: Duration = Duration::from_millis(200);

/// What the session holds before a hunt may start.
pub struct Standing {
    session: String,
    pub entries: Vec<Entry>,
    recovered: Recovered,
    older: Vec<String>,
    /// The newest revision, and the finds whose save it has moved past.
    head: u64,
    past: BTreeSet<String>,
}

/// Bring home what an earlier hunt left, note what was caught since, and read
/// every find. With `once`, older match checkpoints are named one time only.
pub fn look(directory: &Path, once: bool) -> Result<Standing> {
    // The lock keeps a running hunt's branches out of this.
    let open = Session::open(directory)?;
    let mut recovered = finds::recover(&open.directory)?;
    for _ in 0..10 {
        if recovered.branches.is_empty() {
            break;
        }
        std::thread::sleep(LEAVING);
        let again = finds::recover(&open.directory)?;
        recovered.finds.extend(again.finds);
        recovered.branches = again.branches;
    }
    let entries = finds::reconcile(&open.directory)?;
    let mut past = BTreeSet::new();
    for Entry { find, .. } in &entries {
        // A save that cannot be read is refused again when a worker opens the
        // find. Listing goes on.
        let base = open.revision_save(find.base_revision);
        if base.is_ok_and(|base| open.moved_past(&base, find.base_revision)) {
            past.insert(find.checkpoint.clone());
        }
    }
    Ok(Standing {
        session: directory.to_string_lossy().into_owned(),
        entries,
        recovered,
        older: finds::older_matches(&open.directory, once)?,
        head: open.revision(),
        past,
    })
}

pub fn name(find: &Find) -> String {
    format!(
        "{}{} {}/{}/{}/{}",
        if find.shiny { "shiny " } else { "" },
        species_name(find.species_index),
        find.dvs.attack,
        find.dvs.defense,
        find.dvs.speed,
        find.dvs.special
    )
}

/// The names of finds, for a sentence.
fn names<'a>(finds: impl IntoIterator<Item = &'a Find>) -> String {
    let names: Vec<_> = finds.into_iter().map(name).collect();
    names.join(", ")
}

impl Standing {
    fn undecided(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.state == State::Undecided)
    }

    /// The finds a hunt may run from when it meets them again.
    pub fn decided(&self) -> Vec<Find> {
        self.entries
            .iter()
            .filter(|entry| entry.state != State::Undecided)
            .map(|entry| entry.find.clone())
            .collect()
    }

    /// The exact command that catches a find.
    fn catch_command(&self, find: &Find) -> String {
        let session = shell_word(&self.session);
        let id = &find.checkpoint;
        if find.kind == Kind::UnplayedShiny || find.method.is_empty() {
            return format!("pokebrute play --session {session} --checkpoint {id}");
        }
        let back = if self.past.contains(id) {
            format!(" --instead-of {}", self.head)
        } else {
            String::new()
        };
        if find.method == "odd-egg" {
            return format!(
                "pokebrute hunt --session {session} --method odd-egg --target {} --frames {} --checkpoint {id} --catch{back}",
                find.target, find.frames
            );
        }
        format!(
            "pokebrute hunt --session {session} --method {} --map {} --target {} --frames {} --checkpoint {id} --catch{back}",
            find.method,
            find.map,
            catch_target(find),
            find.frames
        )
    }

    fn describe(&self, entry: &Entry) -> Value {
        let find = &entry.find;
        let mut described = json!({
            "checkpoint": find.checkpoint,
            "state": Value::Null,
            "found": name(find),
            "species": species_name(find.species_index),
            "species_index": find.species_index,
            "level": find.level,
            "shiny": find.shiny,
            "dvs": find.dvs,
            "held_item": find.held_item,
            "kind": find.kind,
            "target": find.target,
            "target_met": find.target_met(),
            "method": find.method,
            "map": find.map,
            "hunt": find.hunt,
            "worker": find.worker,
            "wait": find.wait,
            "base_revision": find.base_revision,
            "catch": self.catch_command(find),
        });
        tell(&mut described, entry.state);
        if entry.state == State::Undecided {
            described["set_aside"] = json!(format!(
                "pokebrute hunt --session {} --set-aside {}",
                shell_word(&self.session),
                find.checkpoint
            ));
        }
        if self.past.contains(&find.checkpoint) {
            described["goes_back"] = json!(self.going_back(find));
        }
        if let Some(trouble) = &entry.trouble {
            described["trouble"] = json!(trouble);
        }
        described
    }

    fn describe_all<'a>(&self, entries: impl Iterator<Item = &'a Entry>) -> Value {
        entries.map(|entry| self.describe(entry)).collect()
    }

    /// What catching a find does to a session whose save has moved past it.
    fn going_back(&self, find: &Find) -> String {
        let head = self.head;
        let held = self
            .entries
            .iter()
            .filter(|other| {
                other.find.checkpoint != find.checkpoint
                    && matches!(other.state, State::Caught { revision } if revision > find.base_revision)
            })
            .map(|other| &other.find);
        let held = names(held);
        let held = if held.is_empty() {
            "anything saved".to_owned()
        } else {
            format!("{held}, or anything else saved")
        };
        format!(
            "This goes back to revision {}. The newest save will then hold {} and not {held} after revision {}. Revision {head} stays as it is: `pokebrute export --session {} --revision {head}` writes it out. Nothing is merged.",
            find.base_revision,
            name(find),
            find.base_revision,
            shell_word(&self.session),
        )
    }

    /// What was found on the way in, for the report of a hunt that starts.
    pub fn note(&self, report: &mut Value) {
        if !self.recovered.finds.is_empty() {
            report["recovered_finds"] = self
                .recovered
                .finds
                .iter()
                .map(|kept| json!(kept.find().checkpoint))
                .collect();
        }
        if !self.recovered.hunts.is_empty() {
            report["unfinished_hunts"] = self
                .recovered
                .hunts
                .iter()
                .map(|plan| {
                    json!({
                        "hunt": plan.id,
                        "base_revision": plan.base_revision,
                        "waits": plan.seats.iter().map(|seat| seat.wait).collect::<Vec<_>>(),
                        "note": "This hunt was cut short. What it had kept is in finds. From the same save this plays the same encounters again:",
                        "again": hunt_command(&self.session, plan),
                    })
                })
                .collect();
        }
        if !self.recovered.unreadable.is_empty() {
            report["unreadable_hunts"] = json!(self.recovered.unreadable);
        }
        if !self.recovered.branches.is_empty() {
            report["branches_left"] = branches(&self.recovered.branches);
        }
        if !self.older.is_empty() {
            report["older_matches"] = json!({
                "checkpoints": self.older,
                "note": "Match checkpoints from before finds had a state. They stop no hunt and stay where they are. hunt --checkpoint ID --catch opens one.",
            });
        }
    }

    /// Whether this hunt may start. Opening a find to catch it always may;
    /// anything else waits until every find is caught or set aside.
    pub fn admit(
        &self,
        open: Option<&str>,
        catch: bool,
        target: Target,
        instead_of: Option<u64>,
    ) -> Result<Option<Find>> {
        let known = open.and_then(|id| {
            self.entries
                .iter()
                .find(|entry| entry.find.checkpoint == id)
        });
        let Some(Entry { find, .. }) = known else {
            if instead_of.is_some() {
                return Err("--instead-of goes with --catch and the --checkpoint of a find".into());
            }
            if self.undecided().next().is_none() {
                return Ok(None);
            }
            let mut refusal = json!({
                "refused": "This session has a find that is not decided. Catch it or set it aside first. No worker was started.",
                "finds": self.describe_all(self.undecided()),
            });
            self.note(&mut refusal);
            println!("{}", serde_json::to_string_pretty(&refusal)?);
            return Err(format!(
                "Not hunting: {} waits for a decision. Run the catch or the set_aside command of each find.",
                names(self.undecided().map(|entry| &entry.find))
            )
            .into());
        };
        if !catch {
            return Err(format!(
                "{} is a find. Add --catch to catch it: {}",
                find.checkpoint,
                self.catch_command(find)
            )
            .into());
        }
        let reading = Reading {
            species_index: Some(find.species_index),
            dvs: Some(find.dvs),
            held_item: find.held_item,
        };
        if hunt::judge(target, reading) != Verdict::Keep {
            return Err(format!(
                "{} is not what --target asks for, so the hunt would run from it. This catches it: {}",
                name(find),
                self.catch_command(find)
            )
            .into());
        }
        match (self.past.contains(&find.checkpoint), instead_of) {
            (false, None) => {}
            (false, Some(_)) => {
                return Err(
                    "The newest save is the one this find continues. Leave --instead-of out."
                        .into(),
                );
            }
            (true, Some(head)) if head == self.head => eprintln!("{}", self.going_back(find)),
            (true, _) => {
                return Err(format!(
                    "{} To do that, add --instead-of {}. Nothing was started.",
                    self.going_back(find),
                    self.head
                )
                .into());
            }
        }
        Ok(Some(find.clone()))
    }
}

/// The state by its name, and the revision a caught find is in.
fn tell(described: &mut Value, state: State) {
    described["state"] = json!(match state {
        State::Undecided => "undecided",
        State::Caught { .. } => "caught",
        State::SetAside => "set_aside",
    });
    if let State::Caught { revision } = state {
        described["caught_in_revision"] = json!(revision);
    }
}

/// The target under which a hunt keeps this find.
fn catch_target(find: &Find) -> &str {
    if find.kind == Kind::OtherShiny {
        "shiny"
    } else {
        &find.target
    }
}

fn branches(left: &[(std::path::PathBuf, String)]) -> Value {
    left.iter()
        .map(|(folder, why)| json!({ "folder": folder.display().to_string(), "why": why }))
        .collect()
}

fn hunt_command(session: &str, plan: &Plan) -> String {
    format!(
        "pokebrute hunt --session {} --method {} --map {} --target {} --frames {} --workers {} --admission fixed{}",
        shell_word(session),
        plan.method,
        plan.map,
        plan.target,
        plan.frames,
        plan.seats.len(),
        if plan.pass_shinies {
            " --pass-shinies"
        } else {
            ""
        },
    )
}

/// `hunt --finds`: every find of a session and its state.
pub fn list(directory: &Path) -> Result<()> {
    let standing = look(directory, false)?;
    let mut report = json!({
        "revision": standing.head,
        "finds": standing.describe_all(standing.entries.iter()),
        "undecided": standing.undecided().count(),
    });
    standing.note(&mut report);
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// `hunt --set-aside ID`.
pub fn set_aside(directory: &Path, id: &str) -> Result<()> {
    look(directory, true)?;
    {
        let open = Session::open(directory)?;
        finds::set_aside(&open.directory, id)?;
    }
    let standing = look(directory, true)?;
    let entry = standing
        .entries
        .iter()
        .find(|entry| entry.find.checkpoint == id)
        .ok_or("The find is gone after it was set aside")?;
    let report = json!({
        "set_aside": standing.describe(entry),
        "undecided": standing.describe_all(standing.undecided()),
        "note": "Nothing was deleted. The command in catch still catches it.",
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

/// After a hunt that kept or caught a find: what is decided now, and what is
/// not. `went_back` names the revision that was the newest before.
pub fn settle(
    directory: &Path,
    checkpoint: &str,
    saved: bool,
    went_back: Option<u64>,
    report: &mut Value,
) -> Result<()> {
    if saved {
        let open = Session::open(directory)?;
        let revision = open.revision();
        let others = finds::caught(&open.directory, checkpoint, revision)?;
        drop(open);
        let standing = look(directory, true)?;
        report["find"] = json!({ "checkpoint": checkpoint });
        tell(&mut report["find"], State::Caught { revision });
        if !others.is_empty() {
            let set_aside: BTreeSet<_> = others.iter().map(|find| &find.checkpoint).collect();
            report["others_set_aside"] = standing.describe_all(
                standing
                    .entries
                    .iter()
                    .filter(|entry| set_aside.contains(&entry.find.checkpoint)),
            );
            report["others_note"] = json!(format!(
                "Not caught, and still kept: {}. They were found from the same save, so one save cannot hold them and this one. The command in catch goes back for one of them instead.",
                names(&others)
            ));
        }
        if let Some(before) = went_back {
            let held = names(standing.entries.iter().filter_map(|entry| {
                matches!(entry.state, State::Caught { revision: at } if at != revision && at <= before)
                    .then_some(&entry.find)
            }));
            report["current_save"] = json!({
                "revision": revision,
                "instead_of": before,
                "note": format!(
                    "Revision {revision} is now the newest save. It continues an older one, so it does not hold {} revision {before}. That one is unchanged and still does.",
                    if held.is_empty() {
                        "what was saved after that, up to".to_owned()
                    } else {
                        format!("{held} or anything else saved up to")
                    }
                ),
                "export_the_other": format!(
                    "pokebrute export --session {} --revision {before}",
                    shell_word(&directory.to_string_lossy())
                ),
            });
        }
        return Ok(());
    }
    let standing = look(directory, true)?;
    report["undecided"] = standing.describe_all(standing.undecided());
    report["undecided_note"] = json!(
        "This session does not hunt again until each of these is caught or set aside. Nothing is deleted either way."
    );
    Ok(())
}

/// What `hunt --workers N` was asked for, past what one worker needs.
pub struct Many<'a> {
    pub directory: &'a Path,
    pub backend: &'a Path,
    pub bridge: &'a Bridge,
    pub method: Method,
    pub target: Target,
    pub asked: &'a Asked<'a>,
    pub workers: usize,
    pub admission: Admission,
    pub catch: bool,
    /// With several finds, leave the choice to the player.
    pub ask_if_several: bool,
}

/// Hunt with several workers, and catch the best find when asked to.
pub fn many(
    many: &Many,
    standing: &Standing,
    method_label: &str,
) -> Result<(Value, Option<String>)> {
    let game = session_game(many.directory)?;
    let session = Session::open(many.directory)?;
    let base_revision = session.revision();
    let engine = Engine {
        name: &many.bridge.engine,
        abi: many.bridge.abi,
        sha256: &many.bridge.sha256,
    };
    // Set before anything is played, and never changed by what is.
    let waits: Vec<u32> = (0..u32::try_from(many.workers)?).collect();
    let plan = Plan::new(&session, &engine, many.asked, &waits)?.publish(&session)?;
    let start = plan.base_save_sha256.clone();
    let ledger = |wait: u32| {
        let method = match wait {
            0 => method_label.to_owned(),
            _ => format!("{method_label}/wait-{wait}"),
        };
        let key = many.bridge.key(game, start.clone(), None, method);
        Ledger::open(&session.directory, &key)
            .inspect_err(|error| eprintln!("The trials of wait {wait} are not logged: {error}"))
            .ok()
    };
    let decided = standing.decided();
    let executable = std::env::current_exe()?;
    let progress = Progress::default();
    let done = AtomicBool::new(false);
    let hunted = std::thread::scope(|scope| {
        let watch = interrupt::watch();
        scope.spawn(|| report_progress(&progress, &done));
        let hunted = wild::run(
            &Workers {
                executable: &executable,
                backend: many.backend,
            },
            &Hunt {
                session: &session,
                plan: &plan,
                method: many.method,
                target: many.target,
                admission: many.admission,
                memory: Some(hostmem::sample),
                decided: &decided,
                ledger: &ledger,
                interrupted: &interrupt::requested,
                patience: Duration::from_secs(1),
            },
            &progress,
        );
        done.store(true, Ordering::Release);
        drop(watch);
        hunted
    });
    let interrupted = interrupt::requested();
    let hunted = hunted?;
    // The worker that catches needs the session.
    drop(session);
    let after = look(many.directory, true)?;
    let conflicts: u32 = hunted
        .seats
        .iter()
        .filter_map(|seat| Some(seat.ledger.as_ref()?.conflicts))
        .sum();
    let mut seats = serde_json::to_value(&hunted.seats)?;
    for seat in seats.as_array_mut().into_iter().flatten() {
        if let Some(ledger) = seat["ledger"].as_object_mut() {
            // Neither resumes anything here: a wild hunt walks from power-on.
            ledger.remove("next_delay");
            ledger.remove("cumulative");
        }
    }
    let ours = |entry: &&Entry| entry.find.hunt == plan.id;
    let mut report = json!({
        "hunt": plan.id,
        "method": many.method.name(),
        "map": plan.map,
        "target": plan.target,
        "stop": if interrupted {
            wild::INTERRUPTED
        } else if after.entries.iter().filter(ours).any(|entry| entry.find.target_met()) {
            "match"
        } else if !after.entries.iter().any(|entry| ours(&entry)) {
            "no find"
        } else {
            hunt::OTHER_SHINY
        },
        "before_revision": base_revision,
        "odds": hunted.odds,
        "trials": {
            "distinct": hunted.distinct,
            "repeated": hunted.repeated,
            "per_second": f64::from(hunted.distinct) / hunted.elapsed.as_secs_f64(),
            "elapsed_ms": u64::try_from(hunted.elapsed.as_millis())?,
            "note": "A trial counts once whichever worker played it. Repeats are recognized by the memory a trial starts from and by three equal encounters in a row. The console's divider register also feeds the game's random numbers and cannot be read here, so the first of these alone does not show that two trials differ.",
        },
        "workers": seats,
        "admission": hunted.admission,
        "finds": after.describe_all(after.entries.iter().filter(ours)),
    });
    standing.note(&mut report);
    if conflicts > 0 {
        report["warning"] = json!(
            "A repeated trial came out differently, so this engine did not replay exactly here. The ledgers' counts cannot be trusted."
        );
    }
    let mut failures = Vec::new();
    // Settling may have kept one after all, once other folders were gone.
    let mut lost = hunted.lost;
    lost.retain(|lost| {
        let mut kept = after.entries.iter().filter(ours);
        !kept.any(|entry| entry.find.worker as usize == lost.worker)
    });
    if !lost.is_empty() {
        report["not_kept"] = serde_json::to_value(&lost)?;
        report["play_again"] = json!(hunt_command(&standing.session, &plan));
        failures.push(format!(
            "{} encounter(s) could not be written to disk. The command in play_again meets them again, as long as the save stays the same: make room, set the finds that were kept aside if there are any (that deletes nothing), and run it before anything is caught",
            lost.len()
        ));
    }
    // One that held nothing was removed when the hunt was settled.
    let mut left = hunted.branches;
    left.retain(|(folder, _)| folder.exists());
    if !left.is_empty() {
        report["branches_left"] = branches(&left);
        failures.push("a worker's folder stays, see branches_left".into());
    }
    if hunted.seats.iter().all(|seat| seat.failure.is_some()) {
        failures.push("every worker failed".into());
    }
    let undecided: Vec<&Entry> = after
        .entries
        .iter()
        .filter(ours)
        .filter(|entry| entry.state == State::Undecided)
        .collect();
    if let Some(best) = undecided.first() {
        let several = undecided.len() > 1;
        let why = if !many.catch {
            Some("Nothing was caught.")
        } else if interrupted {
            Some("The hunt was interrupted, so nothing was caught.")
        } else if !lost.is_empty() {
            // The catch saves, and the way back to those is this save.
            Some(
                "Nothing was caught, because an encounter that could not be written can only be met again while the save stays the same.",
            )
        } else if several && many.ask_if_several {
            Some("There are several finds and --ask-if-several was given, so nothing was caught.")
        } else if !best.find.target_met() {
            Some("The best find is a shiny that is not the target, so it was not caught by itself.")
        } else {
            None
        };
        match why {
            Some(why) => {
                report["note"] = json!(format!(
                    "{why} finds lists each one, best first, with the command that catches it and the one that sets it aside. This session does not hunt again until each is decided."
                ));
            }
            None => {
                let again = again(many, &best.find);
                match crate::hunt_report(&again) {
                    Ok((caught, failure)) => {
                        if caught["find"]["state"] == json!("caught") {
                            report["note"] = json!(if several {
                                "The best find was caught and saved. The others were not caught: they are set aside in catch.others_set_aside, each with the command that goes back for it instead."
                            } else {
                                "The find was caught and saved."
                            });
                        } else {
                            report["note"] = json!(
                                "The best find was not caught. No other was tried. Every one of them is still there, this one too."
                            );
                        }
                        report["catch"] = caught;
                        failures.extend(failure);
                    }
                    Err(error) => failures.push(format!(
                        "the best find was not caught, and every find is still kept: {error}"
                    )),
                }
                let now = look(many.directory, true)?;
                report["finds"] = now.describe_all(now.entries.iter().filter(ours));
            }
        }
    }
    let failure = (!failures.is_empty()).then(|| failures.join("; "));
    Ok((report, failure))
}

/// The options that catch one find, as the player would type them.
fn again(many: &Many, find: &Find) -> BTreeMap<String, String> {
    let frames = find.frames.to_string();
    let session = many.directory.to_string_lossy();
    let backend = many.backend.to_string_lossy();
    [
        ("--session", &*session),
        ("--backend", &*backend),
        ("--method", &find.method),
        ("--map", &find.map),
        ("--target", catch_target(find)),
        ("--frames", &frames),
        ("--checkpoint", &find.checkpoint),
        ("--catch", ""),
    ]
    .map(|(name, value)| (name.to_owned(), value.to_owned()))
    .into()
}

fn report_progress(progress: &Progress, done: &AtomicBool) {
    let started = Instant::now();
    let mut printed = started;
    let mut told = false;
    while !done.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
        if interrupt::requested() && !told {
            told = true;
            eprintln!(
                "Stopping once no encounter is half read, then printing the report. Press Ctrl-C again to quit at once."
            );
        }
        if printed.elapsed() < Duration::from_secs(5) {
            continue;
        }
        printed = Instant::now();
        let finished = progress.finished.load(Ordering::Relaxed);
        eprintln!(
            "{finished} encounters, {:.1} per second, {} finds kept",
            f64::from(finished) / started.elapsed().as_secs_f64(),
            progress.kept.load(Ordering::Relaxed)
        );
    }
}

/// Hash of the save a find's hunt played from.
pub fn base_hash(open: &Session, revision: u64) -> Result<String> {
    Ok(game::sha256(&open.revision_save(revision)?))
}
