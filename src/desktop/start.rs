//! The Library start screen: the player's games, adding one from files or a
//! cartridge, and accepting a recovered save.
//!
//! The window's thread owns all of the screen's state. File, hash, and
//! reader work runs on other threads that send one event back, so nothing
//! waits on a lock and the window never waits on a disk. One job runs at a
//! time, and the buttons that start another are off until it ends.

use super::{
    place,
    theme::{self, ThemeKind},
    view::{Ability, GameCard, StartWindow},
};
use pokebrute::{
    Result,
    cart::Cartridge,
    game::{
        self, Capability, Game,
        collection::{Held, Place},
    },
    session::{
        self, Session,
        library::{self, Library, SessionView, age},
    },
};
use slint::{ComponentHandle, Model as _, ModelRc, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::{Duration, Instant, SystemTime},
};

/// Where cartridges read from this screen are kept, inside the sessions
/// folder. It holds no `session.json`, so it is never listed as a game.
const CARTRIDGES: &str = "cartridges";

const READER_LINE: &str = "A GB Operator is plugged in. This copies the cartridge's game and save here. Nothing is written to the cartridge.";

/// One of the player's games, as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    directory: PathBuf,
    title: String,
    player: String,
    team: String,
    when: String,
    /// Why it cannot be opened, or something to know about its saves.
    note: String,
    kind: Kind,
    /// Why each passed over save does not read, for the review.
    reasons: String,
    /// A copy made by a search, not a game the player added.
    copy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Ready,
    Broken,
    /// Waits for the player to accept a recovery that passed over these.
    Recovered(Vec<String>),
}

/// Files that were identified and can be added.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Checked {
    rom: PathBuf,
    save: Option<PathBuf>,
    title: String,
    save_line: String,
    abilities: Vec<Capability>,
}

/// What another thread found or did.
enum Event {
    Listed(std::result::Result<Library, String>),
    Reader(std::result::Result<(), String>),
    Checked(std::result::Result<Checked, String>),
    Added {
        play: bool,
        result: std::result::Result<PathBuf, String>,
    },
    CanOpen(PathBuf, std::result::Result<(), String>),
    Accepted(std::result::Result<u64, String>),
    /// The game and save files read from the cartridge.
    Read(std::result::Result<(PathBuf, PathBuf), String>),
}

/// Work for another thread.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Job {
    List,
    FindReader,
    Check(PathBuf, Option<PathBuf>),
    Add(Checked, bool),
    CanOpen(PathBuf),
    Accept(PathBuf, Vec<String>),
    ReadCartridge,
}

/// Everything the screen shows.
struct Model {
    root: PathBuf,
    entries: Vec<Entry>,
    loading: bool,
    copies_shown: bool,
    /// The game whose recovery is being reviewed.
    reviewing: Option<PathBuf>,
    /// The running job's sentence and when it started.
    busy: Option<(&'static str, Instant)>,
    notice: Option<(String, bool)>,
    rom: String,
    save: String,
    problem: String,
    checked: Option<Checked>,
    reader: std::result::Result<(), String>,
    theme: ThemeKind,
    /// The session to open; the screen then closes.
    chosen: Option<PathBuf>,
    tools_open: bool,
    lets_play_goal: i32,
    lets_play_value: i32,
    tools_notice: String,
}

impl Model {
    fn new(root: &Path) -> Self {
        Self {
            root: root.into(),
            entries: Vec::new(),
            loading: true,
            copies_shown: false,
            reviewing: None,
            busy: None,
            notice: None,
            rom: String::new(),
            save: String::new(),
            problem: String::new(),
            checked: None,
            reader: Err(String::new()),
            theme: ThemeKind::Night,
            chosen: None,
            tools_open: false,
            lets_play_goal: 0,
            lets_play_value: 0,
            tools_notice: String::new(),
        }
    }

    #[allow(dead_code)]
    fn close_tools(&mut self) -> bool {
        let was_open = self.tools_open;
        self.tools_open = false;
        was_open
    }

    fn handle_open_tool(&mut self, tool: &str) {
        self.tools_notice = match tool {
            "starter-search" => {
                "Open any game card below and choose Hand over -> Find a starter.".into()
            }
            "wild-hunt" => {
                "Wild, fishing, headbutt, and Odd Egg hunts run from the CLI today.".into()
            }
            "library" => {
                "Every added game appears in the list below; open one for read-only Library details.".into()
            }
            "cartridge" => {
                "Use From a cartridge on the right (read-only GB Operator backup).".into()
            }
            "export" => {
                "Open any game below and choose More -> Export saved progress.".into()
            }
            _ => "Choose a tool from the menu.".into(),
        };
    }

    /// The cards on the screen, in order.
    fn shown(&self) -> Vec<&Entry> {
        self.entries
            .iter()
            .filter(|entry| self.copies_shown || !entry.copy)
            .collect()
    }

    fn at(&self, index: i32) -> Option<&Entry> {
        self.shown().get(usize::try_from(index).ok()?).copied()
    }

    fn begin(&mut self, sentence: &'static str) {
        self.busy = Some((sentence, Instant::now()));
        self.notice = None;
    }

    fn say(&mut self, text: impl Into<String>, warning: bool) {
        self.notice = Some((text.into(), warning));
    }

    /// The typed paths changed, so what was identified no longer applies.
    fn edited(&mut self) {
        self.checked = None;
        self.problem.clear();
    }

    fn check(&mut self) -> Option<Job> {
        if self.busy.is_some() {
            return None;
        }
        self.edited();
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
        let home = home.as_deref().map(Path::new);
        let Some(rom) = typed_path(&self.rom, home) else {
            self.problem = "Name a game file first.".into();
            return None;
        };
        let save = typed_path(&self.save, home);
        self.begin("Checking the files.");
        Some(Job::Check(rom, save))
    }

    fn add(&mut self, play: bool) -> Option<Job> {
        if self.busy.is_some() {
            return None;
        }
        let checked = self.checked.clone()?;
        self.begin("Copying the files into a new session.");
        Some(Job::Add(checked, play))
    }

    fn open(&mut self, index: i32) -> Option<Job> {
        let entry = self.at(index)?;
        if self.busy.is_some() || entry.kind != Kind::Ready {
            return None;
        }
        let directory = entry.directory.clone();
        self.begin("Opening the game.");
        Some(Job::CanOpen(directory))
    }

    fn accept(&mut self, index: i32) -> Option<Job> {
        let entry = self.at(index)?;
        let Kind::Recovered(passed_over) = &entry.kind else {
            return None;
        };
        if self.busy.is_some() || self.reviewing.as_ref() != Some(&entry.directory) {
            return None;
        }
        let job = Job::Accept(entry.directory.clone(), passed_over.clone());
        self.begin("Recording that you accept this save.");
        Some(job)
    }

    fn read_cartridge(&mut self) -> Option<Job> {
        if self.busy.is_some() || self.reader.is_err() {
            return None;
        }
        self.edited();
        self.begin("Reading the cartridge. Leave it in the reader.");
        Some(Job::ReadCartridge)
    }

    /// Take in what a job found. Returns the jobs that follow from it.
    fn apply(&mut self, event: Event, now: SystemTime) -> Vec<Job> {
        // Listing and looking for the reader run beside other work.
        if !matches!(event, Event::Listed(_) | Event::Reader(_)) {
            self.busy = None;
        }
        match event {
            Event::Listed(Ok(library)) => {
                self.loading = false;
                self.entries = entries(&library, now);
            }
            Event::Listed(Err(error)) => {
                self.loading = false;
                self.entries.clear();
                self.say(format!("Your games could not be listed: {error}"), true);
            }
            Event::Reader(found) => self.reader = found,
            Event::Checked(Ok(checked)) => self.checked = Some(checked),
            Event::Checked(Err(error)) => self.problem = error,
            Event::Added { play, result } => match result {
                Ok(directory) => {
                    let title = self.checked.take().map(|checked| checked.title);
                    self.rom.clear();
                    self.save.clear();
                    if play {
                        self.chosen = Some(directory);
                    } else {
                        let title = title.unwrap_or_else(|| "The game".into());
                        self.say(
                            format!("{title} was added. Your own files were not changed."),
                            false,
                        );
                        return vec![Job::List];
                    }
                }
                Err(error) => self.problem = format!("Nothing was added: {error}"),
            },
            Event::CanOpen(directory, Ok(())) => self.chosen = Some(directory),
            Event::CanOpen(_, Err(error)) => {
                self.say(error, true);
                return vec![Job::List];
            }
            Event::Accepted(result) => {
                self.reviewing = None;
                match result {
                    Ok(revision) => self.say(
                        format!(
                            "Accepted. The game continues from {}. Nothing was deleted.",
                            continues_from(revision)
                        ),
                        false,
                    ),
                    Err(error) => self.say(error, true),
                }
                return vec![Job::List];
            }
            Event::Read(Ok((rom, save))) => {
                self.rom = rom.display().to_string();
                self.save = save.display().to_string();
                self.say(
                    format!(
                        "The cartridge was read and copied to {}. Nothing was written to it.",
                        rom.parent().unwrap_or(&rom).display()
                    ),
                    false,
                );
                // Shown in the form like any other files, so the player sees
                // what was found before a session is made from it.
                self.busy = Some(("Checking the files.", Instant::now()));
                return vec![Job::Check(rom, Some(save))];
            }
            Event::Read(Err(error)) => self.say(error, true),
        }
        Vec::new()
    }

    fn busy_line(&self, now: Instant) -> String {
        match &self.busy {
            None => String::new(),
            Some((sentence, started)) => match now.duration_since(*started).as_secs() {
                0..2 => (*sentence).to_owned(),
                seconds => format!("{sentence} {seconds} s."),
            },
        }
    }
}

fn continues_from(revision: u64) -> String {
    match revision {
        0 => "the save the session started with".into(),
        revision => format!("saved revision {revision}"),
    }
}

/// A path as a person types or pastes it: quoted, with `~`, or as the
/// `file://` address a file manager copies.
fn typed_path(text: &str, home: Option<&Path>) -> Option<PathBuf> {
    let text = text.trim();
    let text = ['"', '\'']
        .iter()
        .find_map(|&quote| text.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(text);
    if text.is_empty() {
        return None;
    }
    if let Some(address) = text.strip_prefix("file://") {
        return Some(PathBuf::from(unescape(address)));
    }
    match (text.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => Some(home.join(rest)),
        _ => Some(PathBuf::from(text)),
    }
}

/// `%20` and the like, as they appear in a `file://` address.
fn unescape(address: &str) -> String {
    let bytes = address.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let code = address
            .get(index + 1..index + 3)
            .filter(|_| bytes[index] == b'%')
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        plain.push(code.unwrap_or(bytes[index]));
        index += if code.is_some() { 3 } else { 1 };
    }
    // A Windows address has a slash before its drive letter.
    let plain = String::from_utf8_lossy(&plain).into_owned();
    match plain.strip_prefix('/') {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
        _ => plain,
    }
}

/// The cards for a library, most recently saved first. A game that was never
/// saved counts from when it was added.
fn entries(library: &Library, now: SystemTime) -> Vec<Entry> {
    let mut sessions: Vec<&SessionView> = library.sessions.iter().collect();
    let latest = |session: &SessionView| {
        session
            .revisions
            .iter()
            .filter_map(|revision| revision.written_unix)
            .chain(session.created_unix)
            .max()
    };
    // Games that cannot be opened go last, however recent.
    sessions.sort_by_key(|session| {
        (
            session.problem.is_some(),
            std::cmp::Reverse(latest(session)),
        )
    });
    sessions
        .into_iter()
        .map(|session| entry(session, now))
        .collect()
}

fn member_line(member: &Held) -> String {
    let shiny = if member.shiny == Some(true) {
        "Shiny "
    } else {
        ""
    };
    format!("{shiny}{} Lv {}", member.species, member.level)
}

fn entry(session: &SessionView, now: SystemTime) -> Entry {
    let directory = PathBuf::from(&session.directory);
    let newest = session
        .revisions
        .iter()
        .rev()
        .find(|revision| revision.problem.is_none());
    let holds = newest.or(session.imported.as_ref());
    let who: Vec<String> = holds
        .into_iter()
        .flat_map(|revision| {
            revision
                .player
                .clone()
                .into_iter()
                .chain(revision.location.as_deref().map(place))
        })
        .collect();
    let team: Vec<String> = holds
        .into_iter()
        .flat_map(|revision| {
            let gen3 = revision.gen3_party.iter().filter(|party| !party.is_empty());
            revision
                .party
                .iter()
                .map(member_line)
                .chain(gen3.map(|party| super::library::gen3_line(party)))
        })
        .collect();
    let when = match newest {
        Some(revision) => format!("Saved {}", age(revision.written_unix, now)),
        None if session.problem.is_some() => String::new(),
        None => format!(
            "Added {}{}. Not saved here yet.",
            age(session.created_unix, now),
            if session.imported.is_some() {
                " with your save"
            } else {
                " as a new game"
            }
        ),
    };
    let (kind, note) = if let Some(problem) = &session.problem {
        (Kind::Broken, format!("Cannot be opened: {problem}"))
    } else if session.recovery.is_empty() {
        let damaged = holds.is_some_and(|revision| revision.damaged_slot);
        let note = if damaged {
            super::library::DAMAGED_SLOT
        } else {
            ""
        };
        (Kind::Ready, note.to_owned())
    } else {
        let reasons: Vec<String> = session
            .recovery
            .iter()
            .map(|skipped| {
                let number = skipped
                    .entry
                    .strip_prefix("revision-")
                    .and_then(|number| number.parse::<u64>().ok());
                match number {
                    Some(number) => format!("saved revision {number} does not read back"),
                    None => "a save was started and never finished".to_owned(),
                }
            })
            .collect();
        let opens_at = newest.map_or(0, |revision| revision.sequence);
        (
            Kind::Recovered(
                session
                    .recovery
                    .iter()
                    .map(|skipped| skipped.entry.clone())
                    .collect(),
            ),
            format!(
                "Something interrupted a save here: {}. The game would continue from {}.",
                reasons.join("; "),
                continues_from(opens_at)
            ),
        )
    };
    let folder = directory
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Entry {
        title: session.game.clone().unwrap_or(folder),
        player: who.join("  \u{b7}  "),
        team: team.join(", "),
        when,
        note,
        kind,
        reasons: session
            .recovery
            .iter()
            .filter(|skipped| skipped.entry.starts_with("revision-"))
            .map(|skipped| format!(" {}: {}.", skipped.entry, skipped.reason))
            .collect(),
        copy: session.parent_session_id.is_some(),
        directory,
    }
}

/// Identify the files without creating anything.
fn check(rom_path: &Path, save_path: Option<&Path>) -> Result<Checked> {
    let rom = game::read_bounded(rom_path, game::MAX_ROM_SIZE, "game file")?;
    let game = Game::identify(&rom)?;
    let save_line = match save_path {
        None => "No save: this starts a new game.".to_owned(),
        Some(path) => {
            let bytes = game::read_bounded(path, game::MAX_IMPORTED_SAVE, "save file")?;
            let (who, team) = game::cartridge_sram(&bytes)
                .and_then(|save| {
                    let summary = game.inspect_save(save)?;
                    if game.gen3() {
                        let party = summary.gen3_party.unwrap_or_default();
                        let team = (!party.is_empty()).then(|| super::library::gen3_line(&party));
                        return Ok((Vec::new(), Vec::from_iter(team)));
                    }
                    let held = game.collection(save)?;
                    let team: Vec<String> = held
                        .held
                        .iter()
                        .filter(|member| member.place == Place::Party)
                        .map(member_line)
                        .collect();
                    let who: Vec<String> = held
                        .player
                        .into_iter()
                        .chain(held.location.as_deref().map(place))
                        .collect();
                    Ok((who, team))
                })
                .map_err(|error| {
                    format!(
                        "This is {}, but the save does not belong to it or is damaged: {error}. Clear the save file to start a new game.",
                        game.name()
                    )
                })?;
            let damaged =
                game::cartridge_sram(&bytes).is_ok_and(|save| game::gen3::damaged_slot(game, save));
            let other = game::cartridge_sram(&bytes)
                .ok()
                .and_then(|save| game::other_version(game, save));
            format!(
                "Save: {}. {}.{}{}",
                if who.is_empty() {
                    "read".to_owned()
                } else {
                    who.join(", ")
                },
                if team.is_empty() {
                    "No Pokémon in the party".to_owned()
                } else {
                    team.join(", ")
                },
                if damaged {
                    format!(" {}", super::library::DAMAGED_SLOT)
                } else {
                    String::new()
                },
                other.map(|text| format!(" {text}")).unwrap_or_default()
            )
        }
    };
    Ok(Checked {
        rom: rom_path.into(),
        save: save_path.map(Path::to_owned),
        title: game.name().into(),
        save_line,
        abilities: game.capabilities().to_vec(),
    })
}

/// Whether the session can be opened now. This takes the writer lock and
/// gives it back, so the reason appears on this screen instead of in a
/// window that stops as it starts.
fn can_open(directory: &Path) -> Result<()> {
    open_here(directory).map(|_| ())
}

fn open_here(directory: &Path) -> Result<Session> {
    match Session::open(directory) {
        Ok(session) => Ok(session),
        Err(error) if error.to_string().contains("already owned") => Err(
            "This game is open in another window or a search is using it. Close that first.".into(),
        ),
        Err(error) => Err(format!("This game cannot be opened: {error}").into()),
    }
}

/// Accept the recovery the player was shown. If the session now holds
/// anything else, accept nothing, so that no entry is accepted unseen.
fn accept(directory: &Path, shown: &[String]) -> Result<u64> {
    let mut session = open_here(directory)?;
    let found: std::collections::BTreeSet<&str> = session
        .recovery_entries()
        .iter()
        .map(|skipped| skipped.entry.as_str())
        .collect();
    if found != shown.iter().map(String::as_str).collect() {
        return Err("This game's saves changed since they were listed, so nothing was accepted. Look at its card again.".into());
    }
    session.acknowledge_recovery_on_disk()?;
    Ok(session.revision())
}

/// Why this cartridge cannot become a session, before the time a full read
/// takes. The reader names the platform and the sizes at once; which game it
/// is shows only in the whole ROM.
fn cartridge_refusal(cartridge: &Cartridge) -> Result<()> {
    match (
        cartridge.platform,
        cartridge.rom_size >> 20,
        cartridge.save_size,
    ) {
        ("gb", 1 | 2, 0x8000) | ("gba", 16, 0x2_0000) => return Ok(()),
        _ => {}
    }
    Err(format!(
        "No supported game has this cartridge's sizes: the reader reports {} KiB of game and {} KiB of save. If it should be supported, clean its contacts and put it in again.",
        cartridge.rom_size / 1024,
        cartridge.save_size / 1024
    )
    .into())
}

fn read_cartridge(root: &Path) -> Result<(PathBuf, PathBuf)> {
    let folder = root.join(CARTRIDGES);
    session::durable::create_dir_all(&folder)?;
    let seconds = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs();
    let out = folder.join(format!("cartridge-{seconds}-{}", std::process::id()));
    if let Err(error) = crate::dump_cartridge(&out, &BTreeMap::new(), cartridge_refusal) {
        // Leaves no empty folder behind. One that holds a dump stays.
        let _ = std::fs::remove_dir(&folder);
        return Err(error);
    }
    let game = ["game.gb", "game.gba"]
        .map(|name| out.join(name))
        .into_iter()
        .find(|path| path.is_file())
        .ok_or("The cartridge dump holds no game file")?;
    Ok((game, out.join("save.sav")))
}

fn work(job: Job, root: &Path) -> Event {
    fn text<T>(result: Result<T>) -> std::result::Result<T, String> {
        result.map_err(|error| error.to_string())
    }
    match job {
        // The default folder appears with the first game.
        Job::List if !root.exists() => Event::Listed(Ok(Library {
            schema_version: library::SCHEMA_VERSION,
            root: root.display().to_string(),
            sessions: Vec::new(),
        })),
        Job::List => Event::Listed(text(library::list(root))),
        Job::FindReader => Event::Reader(text(crate::cart_reader_attached())),
        Job::Check(rom, save) => Event::Checked(text(check(&rom, save.as_deref()))),
        Job::Add(checked, play) => Event::Added {
            play,
            result: text(session::prepare(
                &checked.rom,
                checked.save.as_deref(),
                root,
            )),
        },
        Job::CanOpen(directory) => {
            let result = text(can_open(&directory));
            Event::CanOpen(directory, result)
        }
        Job::Accept(directory, shown) => Event::Accepted(text(accept(&directory, &shown))),
        Job::ReadCartridge => Event::Read(text(read_cartridge(root))),
    }
}

fn spawn(job: Job, root: &Path, events: &Sender<Event>) {
    let (root, events) = (root.to_owned(), events.clone());
    thread::spawn(move || {
        // A closed screen no longer listens, which is fine.
        let _ = events.send(work(job, &root));
    });
}

/// Put the model on the screen. Only cards that changed are replaced, so
/// keyboard focus stays on the button that has it.
fn render(app: &StartWindow, model: &Model, shown: &VecModel<GameCard>) {
    let games = model.shown();
    let first = games.iter().position(|entry| entry.kind == Kind::Ready);
    let cards: Vec<GameCard> = games
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let reviewing = model.reviewing.as_ref() == Some(&entry.directory);
            let mut note = entry.note.clone();
            if reviewing {
                note.push_str(&entry.reasons);
                note.push_str(" Accepting records that you have seen this. Nothing is deleted, and your save is not changed.");
            }
            GameCard {
                title: entry.title.as_str().into(),
                player: entry.player.as_str().into(),
                team: entry.team.as_str().into(),
                when: entry.when.as_str().into(),
                note: note.into(),
                kind: match entry.kind {
                    Kind::Ready => 0,
                    Kind::Broken => 1,
                    Kind::Recovered(_) => 2,
                },
                primary: first == Some(index),
                reviewing,
            }
        })
        .collect();
    if shown.row_count() == cards.len() {
        for (row, card) in cards.into_iter().enumerate() {
            if shown.row_data(row).as_ref() != Some(&card) {
                shown.set_row_data(row, card);
            }
        }
    } else {
        shown.set_vec(cards);
    }
    app.set_loading(model.loading);
    let copies = model.entries.iter().filter(|entry| entry.copy).count();
    app.set_copies(i32::try_from(copies).unwrap_or(i32::MAX));
    app.set_copies_shown(model.copies_shown);
    app.set_folder_line(format!("Kept in {}", model.root.display()).into());
    let (notice, warning) = model.notice.clone().unwrap_or_default();
    app.set_notice(notice.into());
    app.set_notice_warning(warning);
    app.set_busy(model.busy_line(Instant::now()).into());
    app.set_add_problem(model.problem.as_str().into());
    let found = model.checked.as_ref();
    let abilities = found.map_or(0, |checked| checked.abilities.len());
    app.set_found_save(found.map_or("", |checked| &checked.save_line).into());
    if app.get_found_title() != found.map_or("", |checked| &checked.title) || abilities == 0 {
        app.set_found_title(found.map_or("", |checked| &checked.title).into());
        app.set_found_abilities(ModelRc::new(VecModel::from(found.map_or_else(
            Vec::new,
            |checked| {
                checked
                    .abilities
                    .iter()
                    .map(|ability| Ability {
                        name: capital(ability.name).into(),
                        note: ability.note.into(),
                        available: ability.available,
                    })
                    .collect()
            },
        ))));
    }
    app.set_reader_found(model.reader.is_ok());
    app.set_tools_open(model.tools_open);
    app.set_lets_play_goal(model.lets_play_goal);
    app.set_lets_play_value(model.lets_play_value);
    app.set_tools_notice(model.tools_notice.as_str().into());
    app.set_reader_line(match &model.reader {
        Ok(()) => READER_LINE.into(),
        Err(reason) if reason.is_empty() => "Looking for a GB Operator.".into(),
        Err(reason) => reason.replace(", or name its port with --port", "").into(),
    });
}

fn capital(name: &str) -> String {
    let mut letters = name.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Show the screen until the player opens a game or closes it.
pub fn choose(root: &Path) -> Result<Option<(PathBuf, ThemeKind)>> {
    let app = StartWindow::new()?;
    let (sender, events) = channel();
    let model = Rc::new(RefCell::new(Model::new(root)));
    theme::apply_start(&app, model.borrow().theme);
    let shown = Rc::new(VecModel::default());
    app.set_games(ModelRc::from(Rc::clone(&shown)));
    connect(&app, &model, &shown, &sender);
    spawn(Job::List, root, &sender);
    spawn(Job::FindReader, root, &sender);
    render(&app, &model.borrow(), &shown);
    let timer = Timer::default();
    {
        let weak = app.as_weak();
        let model = Rc::clone(&model);
        timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            if let Some(app) = weak.upgrade() {
                tick(&app, &model, &shown, &events, &sender);
            }
        });
    }
    app.run()?;
    drop(timer);
    let model = model.borrow();
    super::set_lets_play_prefs(model.lets_play_goal, model.lets_play_value);
    Ok(model
        .chosen
        .clone()
        .map(|directory| (directory, model.theme)))
}

fn tick(
    app: &StartWindow,
    model: &RefCell<Model>,
    shown: &VecModel<GameCard>,
    events: &Receiver<Event>,
    sender: &Sender<Event>,
) {
    let mut model = model.borrow_mut();
    let mut changed = model.busy.is_some();
    while let Ok(event) = events.try_recv() {
        changed = true;
        let form = (model.rom.clone(), model.save.clone());
        let jobs = model.apply(event, SystemTime::now());
        if form != (model.rom.clone(), model.save.clone()) {
            app.set_rom_path(model.rom.as_str().into());
            app.set_save_path(model.save.as_str().into());
        }
        for job in jobs {
            spawn(job, &model.root, sender);
        }
    }
    if changed {
        render(app, &model, shown);
    }
    if model.chosen.is_some() {
        let _ = app.hide();
    }
}

/// Changes the model for a button and returns the work that starts. The
/// number is the card the button is on, where there is one.
type Action = dyn Fn(&StartWindow, &mut Model, i32) -> Vec<Job>;

/// Wire the window's callbacks to the model.
fn connect(
    app: &StartWindow,
    model: &Rc<RefCell<Model>>,
    shown: &Rc<VecModel<GameCard>>,
    sender: &Sender<Event>,
) {
    // Every action changes the model, may start jobs, and redraws.
    let act = |action: Box<Action>| {
        let (weak, model) = (app.as_weak(), Rc::clone(model));
        let (shown, sender) = (Rc::clone(shown), sender.clone());
        move |index: i32| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut model = model.borrow_mut();
            for job in action(&app, &mut model, index) {
                spawn(job, &model.root, &sender);
            }
            render(&app, &model, &shown);
        }
    };
    let one = |job: Option<Job>| job.into_iter().collect::<Vec<_>>();
    app.on_open_game(act(Box::new(move |_, model, index| one(model.open(index)))));
    app.on_accept_game(act(Box::new(move |_, model, index| {
        one(model.accept(index))
    })));
    app.on_review_game(act(Box::new(|_, model, index| {
        model.reviewing = model.at(index).map(|entry| entry.directory.clone());
        Vec::new()
    })));
    let leave = act(Box::new(|_, model, _| {
        model.reviewing = None;
        Vec::new()
    }));
    app.on_leave_review(move || leave(0));
    let copies = act(Box::new(|_, model, _| {
        model.copies_shown = !model.copies_shown;
        Vec::new()
    }));
    app.on_toggle_copies(move || copies(0));
    let refresh = act(Box::new(|_, model, _| {
        model.notice = None;
        vec![Job::List, Job::FindReader]
    }));
    app.on_refresh(move || refresh(0));
    let edited = act(Box::new(|app, model, _| {
        model.rom = app.get_rom_path().into();
        model.save = app.get_save_path().into();
        model.edited();
        Vec::new()
    }));
    app.on_paths_edited(move || edited(0));
    let check = act(Box::new(move |app, model, _| {
        model.rom = app.get_rom_path().into();
        model.save = app.get_save_path().into();
        one(model.check())
    }));
    app.on_check_files(move || check(0));
    let add = act(Box::new(move |_, model, play| one(model.add(play == 1))));
    app.on_add_game(move |play| add(i32::from(play)));
    let cartridge = act(Box::new(move |_, model, _| one(model.read_cartridge())));
    app.on_read_cartridge(move || cartridge(0));
    let theme = act(Box::new(|app, model, _| {
        model.theme = model.theme.next();
        theme::apply_start(app, model.theme);
        Vec::new()
    }));
    app.on_cycle_theme(move || theme(0));
    let toggle_tools = act(Box::new(|_, model, _| {
        model.tools_open = !model.tools_open;
        Vec::new()
    }));
    app.on_toggle_tools(move || toggle_tools(0));
    let set_goal = act(Box::new(|_, model, goal| {
        model.lets_play_goal = goal.clamp(0, 1);
        super::set_lets_play_prefs(model.lets_play_goal, model.lets_play_value);
        Vec::new()
    }));
    app.on_set_lets_play_goal(set_goal);
    let set_value = act(Box::new(|_, model, value| {
        model.lets_play_value = value.clamp(0, 2);
        super::set_lets_play_prefs(model.lets_play_goal, model.lets_play_value);
        Vec::new()
    }));
    app.on_set_lets_play_value(set_value);
    {
        let (weak, model) = (app.as_weak(), Rc::clone(model));
        let shown = Rc::clone(shown);
        app.on_open_tool(move |tool| {
            let Some(app) = weak.upgrade() else {
                return;
            };
            let mut model = model.borrow_mut();
            model.handle_open_tool(&tool);
            render(&app, &model, &shown);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pokebrute::session::{
        Skipped,
        library::{RevisionView, SCHEMA_VERSION},
    };
    use std::time::UNIX_EPOCH;

    const NOW: u64 = 10_000_000;

    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(NOW)
    }

    fn revision(sequence: u64, hours_ago: u64) -> RevisionView {
        RevisionView {
            sequence,
            written_unix: Some(NOW - hours_ago * 3600),
            save_sha256: None,
            player: Some("GOLD".into()),
            location: Some("ROUTE_29".into()),
            party: vec![Held {
                dex: 155,
                species: "Cyndaquil".into(),
                level: 8,
                dvs: game::Dvs::from_packed([0xaa, 0xaa]),
                shiny: Some(true),
                place: Place::Party,
            }],
            gen3_party: None,
            damaged_slot: false,
            problem: None,
        }
    }

    fn view(name: &str, added_hours_ago: u64) -> SessionView {
        SessionView {
            directory: format!("games/{name}"),
            session_id: Some(name.into()),
            game_id: Some("crystal-en-1.1".into()),
            game: Some("Crystal".into()),
            capabilities: Vec::new(),
            parent_session_id: None,
            problem: None,
            unfinished: 0,
            created_unix: Some(NOW - added_hours_ago * 3600),
            imported: None,
            recovery: Vec::new(),
            revisions: Vec::new(),
            dex: None,
        }
    }

    fn library(sessions: Vec<SessionView>) -> Library {
        Library {
            schema_version: SCHEMA_VERSION,
            root: "games".into(),
            sessions,
        }
    }

    fn names(model: &Model) -> Vec<String> {
        model
            .shown()
            .iter()
            .map(|entry| entry.directory.display().to_string())
            .collect()
    }

    /// A model that has listed: an old saved game, a new one, a search
    /// copy, one that cannot be opened, and one with an interrupted save.
    fn listed() -> Model {
        let mut saved = view("saved", 90);
        saved.revisions = vec![revision(1, 80), revision(2, 3)];
        let mut copy = view("copy", 1);
        copy.parent_session_id = Some("saved".into());
        let mut broken = view("broken", 200);
        broken.game = None;
        broken.problem = Some("Unsupported ROM".into());
        let mut torn = view("torn", 300);
        torn.revisions = vec![revision(1, 100)];
        torn.recovery = vec![
            Skipped {
                entry: ".pending-7".into(),
                reason: "unfinished publication".into(),
            },
            Skipped {
                entry: "revision-00000000000000000002".into(),
                reason: "checksum".into(),
            },
        ];
        let mut model = Model::new(Path::new("games"));
        let library = library(vec![broken, copy, view("new", 2), saved, torn]);
        assert!(model.apply(Event::Listed(Ok(library)), now()).is_empty());
        model
    }

    #[test]
    fn games_are_listed_newest_first_and_search_copies_are_folded_away() {
        let mut model = listed();
        assert!(!model.loading);
        assert_eq!(
            names(&model),
            ["games/new", "games/saved", "games/torn", "games/broken"]
        );
        let shown = model.shown();
        assert_eq!(
            shown[0].when,
            "Added 2 hours ago as a new game. Not saved here yet."
        );
        assert_eq!(shown[1].player, "GOLD  \u{b7}  Route 29");
        assert_eq!(shown[1].team, "Shiny Cyndaquil Lv 8");
        assert_eq!(shown[1].when, "Saved 3 hours ago");
        assert_eq!(shown[3].title, "broken");
        assert_eq!(shown[3].note, "Cannot be opened: Unsupported ROM");
        model.copies_shown = true;
        assert_eq!(names(&model)[0], "games/copy");
    }

    #[test]
    fn a_game_added_with_a_save_shows_what_the_save_holds() {
        let mut added = view("added", 1);
        added.imported = Some(revision(0, 1));
        let entry = entry(&added, now());
        assert_eq!(entry.team, "Shiny Cyndaquil Lv 8");
        assert_eq!(
            entry.when,
            "Added 1 hour ago with your save. Not saved here yet."
        );
        assert_eq!(entry.kind, Kind::Ready);
    }

    #[test]
    fn only_a_game_that_opens_is_opened_and_one_job_runs_at_a_time() {
        let mut model = listed();
        // The last two wait for a recovery, or cannot be opened.
        assert_eq!(model.open(2), None);
        assert_eq!(model.open(3), None);
        assert_eq!(model.open(9), None);
        assert_eq!(model.open(-1), None);
        assert_eq!(model.open(1), Some(Job::CanOpen("games/saved".into())));
        assert_eq!(model.open(0), None, "another job is running");
        model.rom = "x.gb".into();
        assert_eq!(model.check(), None);
        assert_eq!(model.chosen, None, "not before the check");
        // Another program owns it: say so, stay here, and list again.
        let refused = Event::CanOpen("games/saved".into(), Err("in use".into()));
        assert_eq!(model.apply(refused, now()), [Job::List]);
        assert_eq!(model.notice, Some(("in use".into(), true)));
        assert_eq!(model.chosen, None);
        model.open(1).unwrap();
        model.apply(Event::CanOpen("games/saved".into(), Ok(())), now());
        assert_eq!(model.chosen, Some("games/saved".into()));
    }

    #[test]
    fn a_recovery_is_explained_and_accepted_only_after_its_review() {
        let mut model = listed();
        let torn = model.shown()[2].clone();
        assert!(torn.note.contains("saved revision 2 does not read back"));
        assert!(torn.note.contains("never finished"));
        assert!(torn.note.contains("continue from saved revision 1"));
        assert_eq!(model.accept(2), None, "not reviewed yet");
        model.reviewing = Some(torn.directory.clone());
        assert_eq!(model.accept(1), None, "another card");
        let Some(Job::Accept(directory, entries)) = model.accept(2) else {
            panic!("no job");
        };
        assert_eq!(directory, torn.directory);
        assert_eq!(entries, [".pending-7", "revision-00000000000000000002"]);
        assert_eq!(model.apply(Event::Accepted(Ok(1)), now()), [Job::List]);
        assert_eq!(model.reviewing, None);
        assert!(model.notice.unwrap().0.contains("saved revision 1"));
    }

    #[test]
    fn files_are_added_only_after_they_are_identified() {
        let mut model = listed();
        assert_eq!(model.add(true), None);
        assert_eq!(model.check(), None);
        assert!(!model.problem.is_empty());
        model.rom = "/games/crystal.gbc".into();
        let job = model.check().unwrap();
        assert_eq!(job, Job::Check("/games/crystal.gbc".into(), None));
        assert!(model.problem.is_empty());
        let checked = Checked {
            rom: "/games/crystal.gbc".into(),
            save: None,
            title: "Crystal".into(),
            save_line: String::new(),
            abilities: Vec::new(),
        };
        model.apply(Event::Checked(Ok(checked.clone())), now());
        // Another path is another game: the earlier answer is dropped.
        model.edited();
        assert_eq!(model.add(true), None);
        model.apply(Event::Checked(Ok(checked)), now());
        assert!(matches!(model.add(false), Some(Job::Add(_, false))));
        let failed = Event::Added {
            play: true,
            result: Err("disk full".into()),
        };
        assert!(model.apply(failed, now()).is_empty());
        assert_eq!(model.problem, "Nothing was added: disk full");
        assert_eq!(model.chosen, None);
        let added = Event::Added {
            play: false,
            result: Ok("games/next".into()),
        };
        assert_eq!(model.apply(added, now()), [Job::List]);
        assert_eq!((model.chosen, model.rom.as_str()), (None, ""));
    }

    #[test]
    fn a_cartridge_is_shown_before_a_game_is_made_from_it() {
        let mut model = listed();
        assert_eq!(model.read_cartridge(), None, "no reader");
        model.apply(Event::Reader(Ok(())), now());
        assert_eq!(model.read_cartridge(), Some(Job::ReadCartridge));
        // Looking for a reader again does not end the read.
        model.apply(Event::Reader(Ok(())), now());
        assert!(model.busy.is_some());
        let files = ("games/c/game.gb".into(), "games/c/save.sav".into());
        let jobs = model.apply(Event::Read(Ok(files)), now());
        assert_eq!(
            jobs,
            [Job::Check(
                "games/c/game.gb".into(),
                Some("games/c/save.sav".into())
            )]
        );
        assert!(model.busy.is_some() && model.chosen.is_none());
        let mut cartridge = Cartridge {
            platform: "gba",
            rom_size: 1 << 24,
            save_size: 1 << 17,
            nintendo_logo: true,
            key: String::new(),
            save_chip: None,
        };
        assert!(cartridge_refusal(&cartridge).is_ok());
        // Another save chip, then Game Boy sizes.
        cartridge.save_size = 1 << 13;
        let refused = cartridge_refusal(&cartridge).unwrap_err().to_string();
        assert!(refused.contains("16384 KiB of game and 8 KiB"), "{refused}");
        for (rom_size, save_size, supported) in [
            (1 << 20, 1 << 15, true),
            (1 << 21, 1 << 15, true),
            (1 << 19, 1 << 13, false),
            (1 << 24, 1 << 17, false),
        ] {
            cartridge.platform = "gb";
            (cartridge.rom_size, cartridge.save_size) = (rom_size, save_size);
            assert_eq!(cartridge_refusal(&cartridge).is_ok(), supported);
        }
    }

    #[test]
    fn paths_are_read_as_people_paste_them() {
        let home = Path::new("/home/me");
        let read = |text: &str| typed_path(text, Some(home)).map(|path| path.display().to_string());
        assert_eq!(read("   "), None);
        assert_eq!(read("\"\""), None);
        assert_eq!(read(" /a/b c.gb\n").as_deref(), Some("/a/b c.gb"));
        assert_eq!(read("'/a/b.gb'").as_deref(), Some("/a/b.gb"));
        assert_eq!(
            read("file:///a/b%20c%C3%A9.gb").as_deref(),
            Some("/a/b c\u{e9}.gb")
        );
        assert_eq!(read("file:///C:/a.gb").as_deref(), Some("C:/a.gb"));
        assert_eq!(read("/a/100%.gb").as_deref(), Some("/a/100%.gb"));
        assert_eq!(unescape("/a/%zz%4"), "/a/%zz%4");
        #[cfg(unix)]
        assert_eq!(read("~/x.gb").as_deref(), Some("/home/me/x.gb"));
    }

    #[test]
    fn nothing_is_created_by_a_check_that_fails_or_by_listing() {
        let root = std::env::temp_dir().join(format!("pokebrute-start-{}", std::process::id()));
        assert!(!root.exists());
        let Event::Listed(Ok(library)) = work(Job::List, &root) else {
            panic!("the default folder may not exist yet");
        };
        assert!(library.sessions.is_empty() && !root.exists());
        std::fs::create_dir_all(&root).unwrap();
        let rom = root.join("other.gb");
        std::fs::write(&rom, [0u8; 512]).unwrap();
        let Event::Checked(Err(error)) = work(Job::Check(rom, None), &root) else {
            panic!("not a supported game");
        };
        assert!(error.starts_with("Unsupported ROM"), "{error}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn lets_play_goal_value_and_tools_menu_work_without_window() {
        let mut model = Model::new(Path::new("/tmp"));
        assert!(!model.tools_open);
        assert_eq!(model.lets_play_goal, 0);
        assert_eq!(model.lets_play_value, 0);

        model.tools_open = true;
        model.handle_open_tool("starter-search");
        assert!(model.tools_notice.contains("Find a starter"));
        model.handle_open_tool("export");
        assert!(model.tools_notice.contains("Export saved progress"));
        model.handle_open_tool("wild-hunt");
        assert!(model.tools_notice.contains("CLI"));
        assert!(model.close_tools());
        assert!(!model.tools_open);
        assert!(!model.close_tools());
    }

    #[test]
    #[ignore = "Writes offscreen Let's Play start screen PNG/PPM for visual inspection"]
    fn render_lets_play_start_offscreen() {
        use slint::platform::{
            Platform, WindowAdapter,
            software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType},
        };
        struct Offscreen(Rc<MinimalSoftwareWindow>);
        impl Platform for Offscreen {
            fn create_window_adapter(
                &self,
            ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
                Ok(self.0.clone())
            }
        }
        let (width, height) = (1120u32, 700u32);
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
        let app = StartWindow::new().unwrap();
        window
            .window()
            .set_size(slint::PhysicalSize::new(width, height));
        app.show().unwrap();
        let mut model = listed();
        model.loading = false;
        model.tools_open = true;
        model.handle_open_tool("starter-search");
        let shown = Rc::new(VecModel::default());
        app.set_games(ModelRc::from(Rc::clone(&shown)));
        theme::apply_start(&app, model.theme);
        render(&app, &model, &shown);

        let mut buf = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
        window.draw_if_needed(|renderer| {
            renderer.render(&mut buf, width as usize);
        });
        let out = std::env::var("POKEBRUTE_START_PREVIEW")
            .unwrap_or_else(|_| "lets-play-start-preview.ppm".into());
        let mut ppm = format!("P6\n{width} {height}\n255\n").into_bytes();
        ppm.reserve((width * height * 3) as usize);
        for px in buf {
            ppm.extend_from_slice(&[px.red, px.green, px.blue]);
        }
        std::fs::write(out, ppm).unwrap();
    }
}
