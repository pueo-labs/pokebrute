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
        self, Session,
        finds::{self, Entry, Find, Kind, State},
        hunts::{self, Asked, Engine, Left, Plan, Recovered},
    },
    wild::{self, Hunt, Lost, Progress, Workers},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry as Slot},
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
    /// Hash of the newest save, and of each older one that a hunt or a find
    /// played from and that reads back.
    base: String,
    saves: BTreeMap<u64, String>,
    /// The engine here, when it is known.
    engine: Option<String>,
    /// Why what was found out about the finds is not on disk.
    unwritten: Option<String>,
}

/// Bring home what an earlier hunt left, note what was caught since, and read
/// every find. With `untold`, older match checkpoints that a report has named
/// are left out. Nothing counts as told before `told` is called.
pub fn look(directory: &Path, untold: bool, engine: Option<&str>) -> Result<Standing> {
    // The lock keeps a running hunt's branches out of this.
    look_in(&Session::open(directory)?, directory, untold, engine)
}

/// `look` in a session that the caller keeps open, so that nothing can come
/// between this and what it is looked at for.
pub fn look_in(
    open: &Session,
    directory: &Path,
    untold: bool,
    engine: Option<&str>,
) -> Result<Standing> {
    let mut recovered = hunts::recover(open)?;
    for _ in 0..10 {
        if !recovered.branches.iter().any(|left| left.busy) {
            break;
        }
        std::thread::sleep(LEAVING);
        let mut again = hunts::recover(open)?;
        // What the first look brought home is not found a second time.
        for plan in std::mem::take(&mut recovered.hunts) {
            if !again.hunts.iter().any(|known| known.id == plan.id) {
                again.hunts.push(plan);
            }
        }
        for (hunt, lost) in std::mem::take(&mut recovered.lost) {
            again.lost.entry(hunt).or_insert(lost);
        }
        again.finds.append(&mut recovered.finds);
        recovered = again;
    }
    let (mut entries, unwritten) = finds::reconcile(&open.directory)?;
    if let Some(engine) = engine {
        entries.iter_mut().for_each(|entry| needs(entry, engine));
    }
    let plans = recovered.hunts.iter();
    let plans = plans.chain(recovered.missing.iter().map(|(plan, _)| plan));
    let mut saves = BTreeMap::new();
    for revision in plans
        .map(|plan| plan.base_revision)
        .chain(entries.iter().map(|entry| entry.find.base_revision))
    {
        if let Slot::Vacant(entry) = saves.entry(revision)
            && let Ok(hash) = base_hash(open, revision)
        {
            entry.insert(hash);
        }
    }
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
        older: finds::older_matches(&open.directory, untold)?,
        head: open.revision(),
        past,
        base: game::sha256(open.newest_save()),
        saves,
        engine: engine.map(str::to_owned),
        unwritten,
    })
}

/// A checkpoint of another engine does not open on `here`: a real restore
/// refuses it. So it is no way back to the find.
fn needs(entry: &mut Entry, here: &str) {
    if let Some(needs) = entry.engine.as_ref().filter(|needs| *needs != here) {
        entry.openable = false;
        let trouble = format!("Its checkpoint needs engine {needs}, and this is {here}");
        entry.trouble = Some(match entry.trouble.take() {
            Some(before) => format!("{before}. {trouble}"),
            None => trouble,
        });
    }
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

/// Write a report to standard output. Only then may it count as told.
pub fn say(report: &Value) -> Result<()> {
    crate::write_out(format_args!("{}", serde_json::to_string_pretty(report)?))
}

/// The finds a report says a catch set aside, and the older matches it names.
fn told_by(report: &Value) -> (BTreeSet<String>, Vec<String>) {
    fn collect(value: &Value, aside: &mut BTreeSet<String>, older: &mut Vec<String>) {
        match value {
            Value::Array(values) => values.iter().for_each(|value| collect(value, aside, older)),
            Value::Object(fields) => {
                if fields.contains_key("set_aside_by_catching")
                    && let Some(id) = fields.get("checkpoint").and_then(Value::as_str)
                {
                    aside.insert(id.into());
                }
                let named = fields.get("older_matches").map(|old| &old["checkpoints"]);
                let named = named.and_then(Value::as_array).into_iter().flatten();
                older.extend(named.filter_map(Value::as_str).map(str::to_owned));
                fields
                    .values()
                    .for_each(|value| collect(value, aside, older));
            }
            _ => {}
        }
    }
    let (mut aside, mut older) = (BTreeSet::new(), Vec::new());
    collect(report, &mut aside, &mut older);
    (aside, older)
}

/// Write a report out, and note on disk what the player was told by it and
/// is told only once. When that note fails, it is told again.
pub fn tell_once(directory: &Path, report: &Value) -> Result<()> {
    say(report)?;
    let (aside, older) = told_by(report);
    if !aside.is_empty() || !older.is_empty() {
        let _ = Session::open(directory).and_then(|open| {
            finds::told(&open.directory, &aside)?;
            finds::older_told(&open.directory, &older)
        });
    }
    Ok(())
}

impl Standing {
    /// Why nothing may be played from here, if something did change. What was
    /// found out and could not be written looks like a change on disk.
    fn changed(&self, now: &[Entry], head: u64) -> Option<String> {
        if self.still(now, head) {
            return None;
        }
        Some(match &self.unwritten {
            Some(error) if head == self.head => format!(
                "What became of this session's finds could not be written to disk: {error}. Nothing was pressed. Make the session's folders writable, and run the command again."
            ),
            _ => "Another hunt or game used this session in the meantime. Nothing was pressed. Run the command again.".into(),
        })
    }

    /// Nothing new waits for a decision, and no save was made.
    fn still(&self, now: &[Entry], head: u64) -> bool {
        let known = |entry: &Entry| {
            let id = &entry.find.checkpoint;
            self.undecided().any(|known| &known.find.checkpoint == id)
        };
        let mut open = now.iter().filter(|entry| entry.state == State::Undecided);
        head == self.head && open.all(known)
    }

    fn undecided(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|entry| entry.state == State::Undecided)
    }

    /// The finds a hunt may run from when it meets them again.
    pub fn decided(&self) -> Vec<Find> {
        self.entries
            .iter()
            .filter(|entry| entry.may_pass())
            .map(|entry| entry.find.clone())
            .collect()
    }

    /// The command that hunts in this session.
    fn hunt(&self) -> String {
        format!("pokebrute hunt --session {}", shell_word(&self.session))
    }

    /// The command that meets a find again when its checkpoint does not open.
    fn meet_again(&self, find: &Find) -> Option<String> {
        if find.method.is_empty() || find.delay.is_some() {
            return None;
        }
        let from = self.from(find.base_revision, &find.base_save_sha256)?;
        Some(format!(
            "{} --method {} --map {} --target {} --frames {} --wait {}{from}",
            self.hunt(),
            shell_word(&find.method),
            shell_word(&find.map),
            shell_word(&find.target),
            find.frames,
            find.wait
        ))
    }

    /// The option that plays from this save again: none for the newest one.
    /// Nothing when the save is not here any more.
    fn from(&self, revision: u64, save_sha256: &str) -> Option<String> {
        if save_sha256 == self.base {
            return Some(String::new());
        }
        let here = self.saves.get(&revision)?;
        (here == save_sha256).then(|| from_revision(revision))
    }

    /// The exact command that catches a find.
    fn catch_command(&self, find: &Find) -> String {
        let session = shell_word(&self.session);
        let id = &find.checkpoint;
        if find.kind == Kind::UnplayedShiny && !find.method.is_empty() {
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
                shell_word(&find.target),
                find.frames
            );
        }
        // Without its record the method and the map are read from the
        // checkpoint.
        let place = if find.method.is_empty() {
            String::new()
        } else {
            format!(
                " --method {} --map {}",
                shell_word(&find.method),
                shell_word(&find.map)
            )
        };
        format!(
            "pokebrute hunt --session {session}{place} --target {} --frames {} --checkpoint {id} --catch{back}",
            shell_word(catch_target(find)),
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
            // Nothing is left to open when not even its species is known.
            "catch": (find.species_index != 0).then(|| self.catch_command(find)),
        });
        tell(&mut described, entry.state);
        if let (State::SetAside, Some(instead)) = (entry.state, &entry.instead) {
            let mut finds = self.entries.iter().map(|entry| &entry.find);
            let caught = finds.find(|find| find.checkpoint == instead.caught);
            described["set_aside_by_catching"] = json!({
                "checkpoint": instead.caught,
                "found": caught.map(name),
            });
        }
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
        if !entry.openable {
            described["meet_again"] = match self.meet_again(find) {
                Some(again) => json!({
                    "command": again,
                    "note": "The checkpoint cannot be opened, so catch does not work. From the same save this meets it again, on the engine it was met with; another one may play differently. Set this one aside first; that deletes nothing, and a hunt does not run from it.",
                }),
                None => json!({
                    "command": Value::Null,
                    "note": "The checkpoint cannot be opened, so catch does not work, and there is no command that meets it again: the save it was met on, or how it was met, is not known here any more.",
                }),
            };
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
        if let Some(error) = &self.unwritten {
            report["not_written"] = json!(format!(
                "The states listed are right, and could not be written to disk: {error}. The next command works them out again."
            ));
        }
        let told = |entry: &&Entry| entry.instead.as_ref().is_none_or(|instead| instead.told);
        let aside = self
            .entries
            .iter()
            .filter(|entry| entry.state == State::SetAside);
        let aside: Vec<_> = aside.filter(|entry| !told(entry)).collect();
        if !aside.is_empty() {
            report["set_aside_by_a_catch"] = json!({
                "finds": self.describe_all(aside.into_iter()),
                "note": "These were set aside because another find of their hunt was caught, and the run that did it ended before it could say so. They are kept. The command in catch catches one of them.",
            });
        }
        let recovered = &self.recovered;
        let mut unfinished = Vec::new();
        for plan in &recovered.hunts {
            unfinished.push(self.unfinished(
                plan,
                "This hunt was cut short, or could not write down what it met. What it had kept is in finds. again plays the same encounters from the same save. Nothing is caught from that save until that is done, or set_aside lets it go; it stays named here until then.",
            ));
        }
        for (plan, folder) in &recovered.missing {
            let mut told = self.unfinished(
                plan,
                "This hunt was cut short, and folders of its workers are not accounted for. If they still exist in folders_were_in, put them beside this session's folder and run --finds: what they hold is brought here. Otherwise again plays the same encounters from the same save. Nothing is caught from that save until then, or until set_aside lets it go.",
            );
            told["folders_were_in"] = json!(folder.display().to_string());
            unfinished.push(told);
        }
        for (plan, folder) in &recovered.elsewhere {
            unfinished.push(json!({
                "hunt": plan.id,
                "belongs_to": folder.display().to_string(),
                "note": "This session is a copy. That one made this hunt, and hunt --finds there brings its finds home.",
            }));
        }
        if !unfinished.is_empty() {
            report["unfinished_hunts"] = json!(unfinished);
        }
        if !recovered.unreadable.is_empty() {
            report["unreadable_hunts"] = json!(recovered.unreadable);
        }
        if !recovered.branches.is_empty() {
            report["branches_left"] = self.left(&recovered.branches);
        }
        if !recovered.strangers.is_empty() {
            report["other_branches"] = json!({
                "folders": recovered
                    .strangers
                    .iter()
                    .map(|folder| json!({
                        "folder": folder.display().to_string(),
                        "look": look_inside(folder),
                    }))
                    .collect::<Vec<_>>(),
                "note": "These name this session, and no readable plan here names them. They may belong to a copy of it, so they are not touched.",
            });
        }
        if !recovered.strays.is_empty() {
            report["ignored_files"] = recovered
                .strays
                .iter()
                .map(|path| json!(path.display().to_string()))
                .collect();
        }
        if !self.older.is_empty() {
            report["older_matches"] = json!({
                "checkpoints": self.older,
                "note": "Match checkpoints from before finds had a state. They stop no hunt and stay where they are. hunt --checkpoint ID --catch opens one.",
            });
        }
    }

    fn unfinished(&self, plan: &Plan, note: &str) -> Value {
        let again = self.again(plan);
        let mut told = json!({
            "hunt": plan.id,
            "base_revision": plan.base_revision,
            "waits": plan.seats.iter().map(|seat| seat.wait).collect::<Vec<_>>(),
            "note": note,
            "again": again,
            "set_aside": self.let_go(plan),
        });
        if let Some(lost) = self
            .recovered
            .lost
            .get(&plan.id)
            .filter(|lost| !lost.is_empty())
        {
            told["lost_after_waits"] = json!(lost);
        }
        if again.is_none() {
            told["cannot_be_met_again"] = json!(format!(
                "Revision {}, the save this hunt played from, does not read back here as it was. What it met cannot be met again.",
                plan.base_revision
            ));
        } else if self
            .engine
            .as_ref()
            .is_some_and(|engine| *engine != plan.engine)
        {
            told["other_engine"] = json!(format!(
                "It played on engine {}. The one here may play it differently.",
                plan.engine
            ));
        }
        told
    }

    fn let_go(&self, plan: &Plan) -> String {
        format!("{} --set-aside {}", self.hunt(), plan.id)
    }

    /// Hunts from the newest save that lost an encounter or were cut short.
    /// A catch saves, and the way back to what they met is this save.
    fn open_here(&self) -> impl Iterator<Item = &Plan> {
        let missing = self.recovered.missing.iter().map(|(plan, _)| plan);
        let plans = self.recovered.hunts.iter().chain(missing);
        plans.filter(|plan| plan.base_save_sha256 == self.base)
    }

    /// Say what the player has to know before a hunt plays, because its report
    /// may never come.
    pub fn warn(&self) {
        let mut told = json!({});
        self.note(&mut told);
        let all = told.as_object_mut().map(std::mem::take).unwrap_or_default();
        let first: serde_json::Map<_, _> = all
            .into_iter()
            .filter(|(name, _)| {
                [
                    "unfinished_hunts",
                    "set_aside_by_a_catch",
                    "recovered_finds",
                ]
                .contains(&name.as_str())
            })
            .collect();
        if !first.is_empty() {
            eprintln!(
                "From earlier hunts in this session: {:#}",
                Value::Object(first)
            );
        }
    }

    /// The commands that play a hunt again: each worker that lost an
    /// encounter alone, because another one's find would stop it, or else
    /// the whole hunt. None when its save is not here any more.
    fn again(&self, plan: &Plan) -> Option<Vec<String>> {
        let from = self.from(plan.base_revision, &plan.base_save_sha256)?;
        let lost = self.recovered.lost.get(&plan.id);
        let seats = plan.seats.iter().enumerate();
        let mut again: Vec<_> = seats
            .filter(|(_, seat)| lost.is_some_and(|lost| lost.contains(&seat.wait)))
            .map(|(worker, _)| hunt_command(&self.session, &seat_alone(plan, worker), &from))
            .collect();
        if again.is_empty() {
            again.push(hunt_command(&self.session, plan, &from));
        }
        Some(again)
    }

    /// The folders of workers that stay, and what to do about each.
    fn left(&self, left: &[Left]) -> Value {
        left.iter()
            .map(|left| {
                json!({
                    "folder": left.folder.display().to_string(),
                    "why": left.why,
                    "hunt": left.hunt,
                    "what_to_do": if left.home {
                        "Everything it had found is in this session, and nothing waits for it. It is not removed here. Delete it when you do not need it."
                    } else if left.busy {
                        "Wait for that worker, or end its process. Then run hunt --finds."
                    } else {
                        "Make room on the disk, or repair the folder, and run hunt --finds. look lists what the folder holds. set_aside leaves it where it is and lets this session hunt."
                    },
                    "look": look_inside(&left.folder),
                    "set_aside": left.open().then(|| format!("{} --set-aside {}", self.hunt(), left.hunt)),
                })
            })
            .collect()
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
        if catch {
            self.nothing_to_meet_again()?;
        }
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
                return self.nothing_left().map(|()| None);
            }
            let mut refusal = json!({
                "refused": "This session has a find that is not decided. Catch it or set it aside first. No worker was started.",
                "finds": self.describe_all(self.undecided()),
            });
            self.note(&mut refusal);
            tell_once(Path::new(&self.session), &refusal)?;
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

impl Standing {
    /// No catch starts while an encounter can only be met again from the
    /// newest save: the catch would move the save on.
    fn nothing_to_meet_again(&self) -> Result<()> {
        let open: Vec<_> = self.open_here().collect();
        if open.is_empty() {
            return Ok(());
        }
        let mut refusal = json!({
            "refused": "An earlier hunt from this save was cut short or lost an encounter, and a catch would move the save on. No worker was started.",
            "leave_it": {
                "commands": open.iter().map(|plan| self.let_go(plan)).collect::<Vec<_>>(),
                "note": "Each deletes nothing. What that hunt met and could not write is then not waited for.",
            },
        });
        self.note(&mut refusal);
        tell_once(Path::new(&self.session), &refusal)?;
        let ids: Vec<_> = open.iter().map(|plan| &*plan.id).collect();
        Err(format!(
            "Not catching: what {} met can only be met again from the newest save. Run its command in again, or let it go: {}",
            ids.join(", "),
            open.iter().map(|plan| self.let_go(plan)).collect::<Vec<_>>().join("; ")
        )
        .into())
    }

    /// No hunt starts while a worker's folder may hold a find that is not in
    /// this session yet.
    fn nothing_left(&self) -> Result<()> {
        if !self.recovered.open() {
            return Ok(());
        }
        let mut refusal = json!({
            "refused": "A worker of an earlier hunt left a folder that may hold a find, and it is not brought home. No worker was started.",
        });
        self.note(&mut refusal);
        let mut hunts: Vec<_> = self.recovered.unreadable.iter().collect();
        hunts.extend(
            self.recovered
                .branches
                .iter()
                .filter(|left| left.open())
                .map(|left| &left.hunt),
        );
        hunts.dedup();
        let ways: Vec<_> = hunts
            .iter()
            .map(|id| format!("{} --set-aside {id}", self.hunt()))
            .collect();
        refusal["leave_it"] = json!({
            "commands": ways,
            "note": "Each deletes nothing and leaves the folder where it is.",
        });
        tell_once(Path::new(&self.session), &refusal)?;
        let why: Vec<_> = self
            .recovered
            .branches
            .iter()
            .filter(|left| left.open())
            .map(|left| format!("{}: {}", left.folder.display(), left.why))
            .chain(
                self.recovered
                    .unreadable
                    .iter()
                    .map(|id| format!("the plan of {id} cannot be read")),
            )
            .collect();
        Err(format!(
            "Not hunting: a folder of an earlier hunt may hold a find. {}. Run hunt --finds once that is repaired, or a command in leave_it.",
            why.join("; ")
        )
        .into())
    }
}

/// The command that lists what a worker's folder holds. It is a session.
fn look_inside(folder: &Path) -> String {
    format!(
        "pokebrute hunt --session {} --finds",
        shell_word(&folder.to_string_lossy())
    )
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

/// The option for a hunt from an older save.
pub fn from_revision(revision: u64) -> String {
    format!(" --from-revision {revision}")
}

/// The command that plays a plan again, with the option for the save it is
/// played from, if any.
pub fn hunt_command(session: &str, plan: &Plan, from: &str) -> String {
    format!(
        "pokebrute hunt --session {} --method {} --map {} --target {} --frames {} --wait {}{}{}{from}",
        shell_word(session),
        shell_word(&plan.method),
        shell_word(&plan.map),
        shell_word(&plan.target),
        plan.frames,
        plan.first_wait(),
        match plan.seats.len() {
            1 => String::new(),
            workers => format!(" --workers {workers} --admission fixed"),
        },
        if plan.pass_shinies {
            " --pass-shinies"
        } else {
            ""
        },
    )
}

/// `hunt --finds`: every find of a session and its state.
pub fn list(directory: &Path, engine: Option<&str>) -> Result<()> {
    let standing = look(directory, false, engine)?;
    let mut report = json!({
        "revision": standing.head,
        "finds": standing.describe_all(standing.entries.iter()),
        "undecided": standing.undecided().count(),
    });
    standing.note(&mut report);
    tell_once(directory, &report)
}

/// `hunt --set-aside ID`: of a find, or of what is missing of a hunt.
pub fn set_aside(directory: &Path, id: &str, engine: Option<&str>) -> Result<()> {
    look(directory, true, engine)?;
    if id.starts_with("hunt-") {
        let open = Session::open(directory)?;
        hunts::set_aside(&open.directory, id)?;
        drop(open);
        let mut report = json!({
            "set_aside": { "hunt": id },
            "note": "Nothing was deleted. This session does not wait for the folders of that hunt any more. hunt --finds still brings home what it can read there.",
        });
        look(directory, true, engine)?.note(&mut report);
        return tell_once(directory, &report);
    }
    {
        let open = Session::open(directory)?;
        finds::set_aside(&open.directory, id)?;
    }
    let standing = look(directory, true, engine)?;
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
    tell_once(directory, &report)
}

/// After a hunt that kept or caught a find: what is decided now, and what is
/// not. `went_back` names the revision that was the newest before.
pub fn settle(
    directory: &Path,
    checkpoint: &str,
    saved: bool,
    went_back: Option<u64>,
    engine: &str,
    report: &mut Value,
) -> Result<()> {
    if saved {
        let open = Session::open(directory)?;
        let revision = open.revision();
        let others = finds::caught(&open.directory, checkpoint, revision)?;
        drop(open);
        let standing = look(directory, true, Some(engine))?;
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
    let standing = look(directory, true, Some(engine))?;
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
    /// The first worker's wait, when the player names it.
    pub wait: Option<u32>,
    pub catch: bool,
    /// With several finds, leave the choice to the player.
    pub ask_if_several: bool,
    /// An older revision to play from. Only read: each worker plays on a copy.
    pub from_revision: Option<u64>,
}

/// Hunt with several workers, and catch the best find when asked to.
pub fn many(
    many: &Many,
    session: Session,
    standing: &Standing,
    method_label: &str,
) -> Result<(Value, Option<String>)> {
    let game = session_game(many.directory)?;
    let executable = std::env::current_exe()?;
    let base_revision = many.from_revision.unwrap_or(session.revision());
    let from = many.from_revision.map_or(String::new(), from_revision);
    let engine = Engine {
        name: &many.bridge.engine,
        abi: many.bridge.abi,
        sha256: &many.bridge.sha256,
    };
    // Set before anything is played, and never changed by what is.
    let first = first_wait(
        &session,
        many.bridge,
        method_label,
        many.wait,
        many.workers,
        base_revision,
    )?;
    let waits: Vec<u32> = (first..).take(many.workers).collect();
    // From before the plan is on disk, so that every hunt with one reports.
    let watch = interrupt::watch();
    let plan =
        Plan::new(&session, &engine, many.asked, &waits, base_revision)?.publish(&session)?;
    let start = plan.base_save_sha256.clone();
    let ledger = |wait: u32| {
        let method = wait_label(method_label, wait);
        let key = many.bridge.key(game, start.clone(), None, method);
        Ledger::open(&session.directory, &key)
            .inspect_err(|error| eprintln!("The trials of wait {wait} are not logged: {error}"))
            .ok()
    };
    let decided = standing.decided();
    let progress = Progress::default();
    let done = AtomicBool::new(false);
    let hunted = std::thread::scope(|scope| {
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
                patience: PATIENCE,
                trouble: &|lost| announce(&standing.session, &plan, &from, lost),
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
    let after = look(many.directory, true, Some(&many.bridge.engine))?;
    let through = hunted.through();
    let conflicts: u32 = hunted
        .seats
        .iter()
        .filter_map(|seat| Some(seat.ledger.as_ref()?.conflicts))
        .sum();
    let known: u32 = hunted
        .seats
        .iter()
        .filter_map(|seat| Some(seat.ledger.as_ref()?.repeated))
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
            "note": "A trial counts once whichever worker played it, and not again when an earlier hunt did. Repeats are recognized by the memory a trial starts from and by three equal encounters in a row. The console's divider register also feeds the game's random numbers and cannot be read here, so the first of these alone does not show that two trials differ.",
        },
        "workers": seats,
        "admission": hunted.admission,
        "finds": after.describe_all(after.entries.iter().filter(ours)),
    });
    standing.note(&mut report);
    if known > 0 {
        report["replayed"] = json!(replayed(known));
        eprintln!("{}", replayed(known));
    }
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
    // The look above removed the folders, so there may be room now. A lost
    // encounter keeps the hunt named as unfinished until it is met again.
    let waits: Vec<u32> = lost.iter().map(|lost| lost.wait).collect();
    let settled = Session::open(many.directory)
        .and_then(|open| hunts::finished(&open.directory, &plan, &waits, &through));
    if let Err(error) = settled {
        report["not_written"] = json!(format!(
            "What came of this hunt is in this report and could not be written to disk: {error}. The next command names the hunt as one that was cut short."
        ));
    }
    if !lost.is_empty() {
        report["not_kept"] = lost.iter().map(not_kept).collect();
        report["play_again"] = lost
            .iter()
            .map(|lost| {
                json!(hunt_command(
                    &standing.session,
                    &seat_alone(&plan, lost.worker),
                    &from
                ))
            })
            .collect();
        failures.push(format!(
            "{} encounter(s) could not be written to disk. Each command in play_again meets one of them again, as long as the save stays the same: make room, set the finds that were kept aside if there are any (that deletes nothing), and run them all before anything is caught",
            lost.len()
        ));
    }
    // One that held nothing was removed when the hunt was settled.
    let left: Vec<Left> = after
        .recovered
        .branches
        .iter()
        .filter(|left| left.hunt == plan.id)
        .cloned()
        .collect();
    if !left.is_empty() {
        report["branches_left"] = after.left(&left);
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
                let now = look(many.directory, true, Some(&many.bridge.engine))?;
                report["finds"] = now.describe_all(now.entries.iter().filter(ours));
            }
        }
    }
    let failure = (!failures.is_empty()).then(|| failures.join("; "));
    Ok((report, failure))
}

/// How long to wait before a failed write is tried again.
pub const PATIENCE: Duration = Duration::from_secs(1);

/// The wait of a new hunt's first worker, from the save of revision `from`:
/// the one the player names, or the lowest from which no hunt has planned
/// any, and that has no trials from before hunts were planned.
pub fn first_wait(
    session: &Session,
    bridge: &Bridge,
    method_label: &str,
    named: Option<u32>,
    workers: usize,
    from: u64,
) -> Result<u32> {
    if let Some(wait) = named {
        if u64::from(wait) + workers as u64 > u64::from(hunts::MAX_WAIT) + 1 {
            return Err(format!(
                "Each worker waits one frame more than the one before, and none may wait more than {}. Name a lower --wait",
                hunts::MAX_WAIT
            )
            .into());
        }
        return Ok(wait);
    }
    let base = base_hash(session, from)?;
    let key = bridge.key(session.game, base.clone(), None, method_label.into());
    let played = Ledger::<game::Dvs>::open(&session.directory, &key)?;
    let played = !played.trials().is_empty();
    hunts::free_waits(&session.directory, &base, workers, played)
}

/// Whether the session is still as `standing` had it, once a worker holds it.
/// Another hunt may have run between the look and that.
pub fn unchanged(directory: &Path, standing: &Standing) -> Result<()> {
    let entries = finds::list(directory)?;
    match standing.changed(&entries, session::newest_revision(directory)?) {
        Some(why) => Err(why.into()),
        None => Ok(()),
    }
}

/// The ledger's name for the trials after one wait.
pub fn wait_label(method_label: &str, wait: u32) -> String {
    match wait {
        0 => method_label.to_owned(),
        _ => format!("{method_label}/wait-{wait}"),
    }
}

pub fn replayed(known: u32) -> String {
    format!(
        "{known} of these trials were played by an earlier hunt from this save, and do not count again. The same save and the same wait play the same trials. Leave --wait out to play new ones."
    )
}

/// The plan of one worker of a hunt, for the command that plays it alone.
fn seat_alone(plan: &Plan, worker: usize) -> Plan {
    let mut alone = plan.clone();
    alone.seats = plan.seats.get(worker).cloned().into_iter().collect();
    alone
}

fn lost_name(lost: &Lost) -> String {
    let species = lost.species_index.map_or("an unread Pokemon", species_name);
    let shiny = lost.dvs.as_ref().is_some_and(game::gen2_shiny);
    lost.dvs.map_or(species.into(), |dvs| {
        format!(
            "{}{species} {}/{}/{}/{}",
            if shiny { "shiny " } else { "" },
            dvs.attack,
            dvs.defense,
            dvs.speed,
            dvs.special
        )
    })
}

/// Say at once, while it is still tried, that a find could not be written.
pub fn announce(session: &str, plan: &Plan, from: &str, lost: &Lost) {
    eprintln!(
        "FOUND AND NOT WRITTEN YET: {}, after a wait of {} frames, {} frames from power-on. The error: {}. It is tried again. If it is never written, this meets it again from the same save: {}",
        lost_name(lost),
        lost.wait,
        lost.frame,
        lost.error,
        hunt_command(session, &seat_alone(plan, lost.worker), from),
    );
}

/// The error of a hunt that failed with an encounter it had read.
pub fn unkept(session: &str, plan: &Plan, lost: &Lost) -> String {
    format!(
        "{}. {} was met and not written. This meets it again from the same save: {}",
        lost.error,
        lost_name(lost),
        hunt_command(session, plan, "")
    )
}

/// An encounter that was never written, for the report.
pub fn not_kept(lost: &Lost) -> Value {
    let mut told = serde_json::to_value(lost).unwrap_or_default();
    told["found"] = json!(lost_name(lost));
    told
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

#[cfg(test)]
mod tests {
    use super::*;
    use pokebrute::{
        game::Dvs,
        session::{finds::Instead, hunts::Seat},
    };

    const HERE: &str = "the newest save";
    const OLD: &str = "an older save";

    fn plan(base: &str) -> Plan {
        Plan {
            schema_version: 1,
            id: "hunt-1-2-3".into(),
            session_id: "s".into(),
            folder: None,
            game_id: "crystal-en-1.1".into(),
            rom_sha256: "rom".into(),
            engine: "engine".into(),
            bridge_abi: 1,
            bridge_sha256: "bridge".into(),
            base_revision: 1,
            base_save_sha256: base.into(),
            method: "grass".into(),
            map: "ROUTE_29".into(),
            target: "species:16".into(),
            pass_shinies: false,
            frames: 60_000,
            seats: [4, 5]
                .map(|wait| Seat {
                    wait,
                    branch: format!("crystal-branch-1-2-{wait}"),
                })
                .into(),
        }
    }

    fn entry(id: &str, state: State) -> Entry {
        let plan = plan(OLD);
        Entry {
            find: Find {
                schema_version: 1,
                session_id: plan.session_id,
                game_id: plan.game_id,
                rom_sha256: plan.rom_sha256,
                checkpoint: id.into(),
                delay: None,
                hunt: plan.id,
                worker: 0,
                wait: 4,
                base_revision: 1,
                base_save_sha256: OLD.into(),
                frame: 9,
                kind: Kind::Match,
                method: plan.method,
                map: plan.map,
                target: plan.target,
                frames: plan.frames,
                species_index: 16,
                level: Some(3),
                shiny: false,
                dvs: Dvs::from_packed([0xff, 0xfe]),
                held_item: None,
                memory_sha256: None,
                origin: None,
            },
            state,
            instead: None,
            engine: Some("engine".into()),
            openable: true,
            trouble: None,
        }
    }

    /// Revision 1 is an older save, and the newest one is another.
    fn standing(entries: Vec<Entry>, hunts: Vec<Plan>) -> Standing {
        Standing {
            session: "my session".into(),
            entries,
            recovered: Recovered {
                hunts,
                ..Recovered::default()
            },
            older: Vec::new(),
            head: 3,
            past: BTreeSet::new(),
            base: HERE.into(),
            saves: [(1, OLD.to_owned())].into(),
            engine: Some("engine".into()),
            unwritten: None,
        }
    }

    /// A catch moves the save on, and what an open hunt met can only be met
    /// again from this one. A hunt from another save is not in the way.
    #[test]
    fn nothing_is_caught_from_a_save_that_is_still_needed() {
        let admitted = |standing: &Standing, open: Option<&str>, catch: bool| {
            let admitted = standing.admit(open, catch, Target::Species(16), None);
            admitted.map(|_| ()).map_err(|error| error.to_string())
        };
        let find = || vec![entry("checkpoint-1-2-3", State::Undecided)];
        let open = standing(find(), vec![plan(HERE)]);
        let error = admitted(&open, Some("checkpoint-1-2-3"), true).unwrap_err();
        assert!(error.contains("Not catching"), "{error}");
        assert!(error.contains("--set-aside hunt-1-2-3"), "{error}");
        let new = standing(Vec::new(), vec![plan(HERE)]);
        assert!(admitted(&new, None, true).is_err());
        assert_eq!(admitted(&new, None, false), Ok(()));
        let mut gone = standing(Vec::new(), Vec::new());
        gone.recovered.missing = vec![(plan(HERE), "x".into())];
        assert!(admitted(&gone, None, true).is_err());
        let other = standing(find(), vec![plan(OLD)]);
        assert_eq!(admitted(&other, Some("checkpoint-1-2-3"), true), Ok(()));
    }

    /// Between the look and the hunt another one can find something or save.
    #[test]
    fn a_session_that_another_hunt_used_is_looked_at_again() {
        let caught = entry("checkpoint-1-2-3", State::Caught { revision: 3 });
        let open = entry("checkpoint-1-2-4", State::Undecided);
        let before = standing(vec![caught.clone(), open.clone()], Vec::new());
        assert!(before.still(&[caught.clone(), open.clone()], 3));
        assert!(!before.still(&[caught.clone(), open.clone()], 4));
        let new = entry("checkpoint-1-2-5", State::Undecided);
        assert!(!before.still(&[caught.clone(), open.clone(), new], 3));
        let again = [entry("checkpoint-1-2-3", State::Undecided), open];
        assert!(!before.still(&again, 3));
        // A catch that could not be noted is no other hunt's doing.
        let mut unwritten = before;
        let said = |standing: &Standing, head| standing.changed(&again, head).unwrap();
        assert!(said(&unwritten, 3).contains("Another hunt"));
        unwritten.unwritten = Some("Permission denied".into());
        assert!(said(&unwritten, 3).contains("written to disk: Permission denied"));
        assert!(said(&unwritten, 4).contains("Another hunt"));
    }

    /// The command that meets something again names the save it was met on
    /// when that is not the newest, and there is none when the save is gone.
    #[test]
    fn a_command_plays_from_the_save_it_is_about() {
        let mut lost = standing(Vec::new(), vec![plan(OLD)]);
        lost.recovered.lost = [("hunt-1-2-3".into(), [5].into())].into();
        let mut report = json!({});
        lost.note(&mut report);
        let told = &report["unfinished_hunts"][0];
        assert_eq!(
            told["again"],
            json!([format!(
                "pokebrute hunt --session {} --method grass --map ROUTE_29 --target species:16 --frames 60000 --wait 5 --from-revision 1",
                shell_word("my session")
            )])
        );
        let find = entry("checkpoint-1-2-3", State::SetAside).find;
        let again = lost.meet_again(&find).unwrap();
        assert!(again.ends_with("--wait 4 --from-revision 1"), "{again}");
        // From the newest save it is the plain command.
        let again = standing(Vec::new(), Vec::new()).again(&plan(HERE)).unwrap();
        assert!(again[0].ends_with("--wait 4 --workers 2 --admission fixed"));
        // Revision 1 does not read back, or is not what it was.
        for saves in [BTreeMap::new(), [(1, "else".to_owned())].into()] {
            lost.saves = saves;
            assert_eq!(lost.meet_again(&find), None);
            let mut report = json!({});
            lost.note(&mut report);
            let told = &report["unfinished_hunts"][0];
            assert!(told["again"].is_null() && told["cannot_be_met_again"].is_string());
        }
    }

    /// Records are checked when they are read. This is the second line.
    #[test]
    fn every_value_in_a_command_is_quoted() {
        let bad = "ROUTE_29; touch PWNED #";
        let quoted = shell_word(bad);
        assert_ne!(quoted, bad);
        let mut made_up = plan(OLD);
        let mut find = entry("checkpoint-1-2-3", State::Undecided).find;
        for (method, map, target) in [
            (&mut made_up.method, &mut made_up.map, &mut made_up.target),
            (&mut find.method, &mut find.map, &mut find.target),
        ] {
            *method = bad.into();
            *map = bad.into();
            *target = bad.into();
        }
        let standing = standing(Vec::new(), Vec::new());
        for command in [
            hunt_command("s", &made_up, ""),
            standing.catch_command(&find),
            standing.meet_again(&find).unwrap(),
        ] {
            assert_eq!(command.matches(bad).count(), 3, "{command}");
            assert_eq!(command.matches(&quoted).count(), 3, "{command}");
        }
        find.method = "odd-egg".into();
        assert!(standing.catch_command(&find).contains(&quoted));
    }

    /// A restore refuses a checkpoint of another engine, so a hunt does not
    /// run from that find, and the list says how it is met again.
    #[test]
    fn a_find_of_another_engine_is_not_one_to_run_from() {
        let mut same = entry("checkpoint-1-2-3", State::SetAside);
        let mut other = same.clone();
        needs(&mut same, "engine");
        needs(&mut other, "engine 2");
        assert!(same.may_pass() && same.trouble.is_none());
        assert!(!other.may_pass());
        let standing = standing(vec![other], Vec::new());
        assert!(standing.decided().is_empty());
        let told = standing.describe(&standing.entries[0]);
        assert!(told["trouble"].as_str().unwrap().contains("engine 2"));
        assert!(told["meet_again"]["command"].is_string());
    }

    /// Set aside by a catch and told by nobody: named, and once a report has
    /// named it, that is what counts as told.
    #[test]
    fn what_a_catch_set_aside_is_named_until_it_was_told() {
        let mut aside = entry("checkpoint-1-2-4", State::SetAside);
        aside.instead = Some(Instead {
            caught: "checkpoint-1-2-3".into(),
            told: false,
        });
        let caught = entry("checkpoint-1-2-3", State::Caught { revision: 2 });
        let mut standing = standing(vec![caught, aside], Vec::new());
        standing.older = vec!["checkpoint-7-8-9".into()];
        let mut report = json!({});
        standing.note(&mut report);
        let find = &report["set_aside_by_a_catch"]["finds"][0];
        assert_eq!(find["checkpoint"], "checkpoint-1-2-4");
        assert!(find["catch"].is_string());
        let (aside, older) = told_by(&json!({ "catch": report }));
        assert_eq!(aside, ["checkpoint-1-2-4".to_owned()].into());
        assert_eq!(older, ["checkpoint-7-8-9"]);
        assert_eq!(told_by(&json!({ "finds": [] })), Default::default());

        standing.entries[1].instead.as_mut().unwrap().told = true;
        let mut report = json!({});
        standing.note(&mut report);
        assert!(report.get("set_aside_by_a_catch").is_none());
    }
}
