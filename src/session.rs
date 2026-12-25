use crate::{
    Result,
    game::{self, Game, SaveSummary},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub mod checkpoint;
#[cfg(all(test, unix))]
mod crash_tests;
pub mod durable;
pub mod evidence;
pub mod finds;
pub mod hunts;
pub mod keep;
pub mod library;
pub mod starter_result;
mod store;

pub use durable::write_new;
pub use store::Skipped;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub session_id: String,
    pub game_id: String,
    pub rom_sha256: String,
    /// None for a new game started from blank SRAM (schema 2 and later).
    /// In a branch, the save its line's first session imported (schema 4):
    /// searching rewrites a checkpoint's SRAM, so the starting SRAM is not
    /// what a cartridge holds. None in a line that began as a new game, and in
    /// a branch whose line does not say.
    pub source_save: Option<SaveSummary>,
    /// Lineage of a session branched from another session's checkpoint
    /// (schema 3). Its starting SRAM is that checkpoint's SRAM.
    #[serde(default)]
    pub parent: Option<Parent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    pub session_id: String,
    pub checkpoint: String,
    pub save_sha256: String,
}

/// The newest session manifest this build reads.
pub const SCHEMA_VERSION: u32 = 4;
/// What a manifest is written as, unless it is a branch that records an
/// import: earlier builds read this one, and refuse schema 4 as such.
const PLAIN_SCHEMA: u32 = 3;
/// Export receipt. Schema 1 named the session and the save summary.
/// Schema 2 also names the game, the cartridge length, and clock handling.
/// Schema 3 also names the SRAM the session started from.
const EXPORT_RECEIPT_SCHEMA: u32 = 3;

/// How many branches lie between a session and the first of its line, at
/// most, when an older branch's import is looked up.
const MAX_LINE: usize = 64;

/// The save a session's progress goes back to: its own import, or for a
/// branch the one the first session of its line had. None for a new game and
/// its branches. A branch made before that was recorded is followed to its
/// parent in the same folder; `Err` says that this did not lead to an answer.
fn import_of(directory: &Path, manifest: &Manifest) -> Result<Option<SaveSummary>> {
    let root = directory.parent().ok_or("The session has no folder")?;
    let Some(mut above) = manifest.parent.clone() else {
        return own_import(directory, manifest);
    };
    if manifest.source_save.is_some() {
        return Ok(manifest.source_save.clone());
    }
    for _ in 0..MAX_LINE {
        // The name was read from a file, and leads to a folder beside this
        // one or nowhere.
        if above.session_id.contains(['/', '\\', ':']) || above.session_id.starts_with('.') {
            return Err("The parent session has no usable name".into());
        }
        let directory = root.join(&above.session_id);
        let manifest = manifest_at(&directory)?;
        if manifest.session_id != above.session_id {
            return Err("The parent session's folder holds another session".into());
        }
        above = match (manifest.parent.clone(), &manifest.source_save) {
            (None, _) => return own_import(&directory, &manifest),
            (Some(_), Some(recorded)) => return Ok(Some(recorded.clone())),
            (Some(above), None) => above,
        };
    }
    Err("The session has too many parents".into())
}

/// What a session that is not a branch imported. Its files must still say
/// what its manifest says: another save put in place of `source.sav` would
/// otherwise pass for the one the progress was made from.
fn own_import(directory: &Path, manifest: &Manifest) -> Result<Option<SaveSummary>> {
    let source = directory.join("source.sav");
    let Some(summary) = &manifest.source_save else {
        return match fs::symlink_metadata(&source) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err("A new game has a source backup".into()),
        };
    };
    let bytes = game::read_bounded(&source, game::MAX_IMPORTED_SAVE, "source save")?;
    let found = manifest_game(manifest)?.inspect_save(game::cartridge_sram(&bytes)?)?;
    if found != *summary {
        return Err("Session source backup differs from its manifest".into());
    }
    Ok(Some(found))
}

/// What happened to an emulator clock footer. The cartridge file is SRAM
/// only. `file` is the length of this session's own import. The words go into
/// records that hold only short text, so each note is at most 110 characters.
fn clock_note(
    import: &Result<Option<SaveSummary>>,
    branch: bool,
    file: Option<u64>,
) -> &'static str {
    const GB: u64 = game::SAVE_SIZE as u64;
    const GB_CLOCK: u64 = GB + game::RTC_FOOTER_SIZE as u64;
    const GBA: u64 = game::MAX_SAVE_SIZE as u64;
    const GBA_CLOCK: u64 = GBA + game::GBA_RTC_FOOTER_SIZE as u64;
    match (import, branch) {
        (Ok(None), _) => "No imported save. There is no clock footer on this export.",
        // A branch has no copy of the imported file, only what it held.
        (Ok(Some(_)), true) => {
            "Any clock footer of the save this copy goes back to is not in this file."
        }
        (Err(_), true) => {
            "It is not known which save this copy goes back to. There is no clock footer in this file."
        }
        (Err(_), false) => {
            "The imported save is missing or changed. There is no clock footer in this file."
        }
        (Ok(Some(_)), false) => match file {
            Some(GB) => {
                "The imported save had no clock footer. This file is the 32768-byte cartridge SRAM."
            }
            Some(GB_CLOCK) => {
                "The imported save had a 48-byte clock footer. That footer stays on source.sav and is not in this file."
            }
            Some(GBA) => {
                "The imported save had no clock footer. This file is the 131072-byte cartridge flash."
            }
            Some(GBA_CLOCK) => {
                "The imported save had a 16-byte clock footer. That footer stays on source.sav and is not in this file."
            }
            _ => "There is no clock footer in this file.",
        },
    }
}

/// Read a session's manifest. An error can reach an agent, so another file
/// is not read in the manifest's place.
fn manifest_at(directory: &Path) -> Result<Manifest> {
    let path = directory.join("session.json");
    if fs::symlink_metadata(&path).is_ok_and(|found| found.is_symlink()) {
        return Err("session.json is a link, and links are not followed".into());
    }
    game::read_json(&path, 16384, "session manifest")
}

/// The game a manifest names, if its identity and ROM hash agree.
fn manifest_game(manifest: &Manifest) -> Result<Game> {
    let game = Game::from_id(&manifest.game_id).ok_or("Unsupported session game")?;
    if manifest.rom_sha256 != game.rom_sha256() {
        return Err("Session ROM identity differs from its game".into());
    }
    Ok(game)
}

fn prefix(game: Game) -> &'static str {
    match game {
        Game::Yellow => "yellow",
        Game::Blue => "blue",
        Game::Red => "red",
        Game::Crystal => "crystal",
        Game::LeafGreen => "leafgreen",
        Game::Emerald => "emerald",
    }
}

/// Publish a new session's manifest, which is what makes it a session. It
/// comes last, whole, and only once every file it speaks for is durable;
/// then the session's own name is made durable.
fn publish_manifest(directory: &Path, manifest: &Manifest) -> Result<()> {
    durable::sync_directory(directory)?;
    durable::replace(
        &directory.join("session.json"),
        &serde_json::to_vec_pretty(manifest)?,
    )?;
    durable::sync_parent(directory)
}

/// Removes a session folder that was made here and could not be finished, on
/// a full disk for example: a listing would not show it, and it holds copies
/// only. A folder with a manifest is a session, and stays.
struct Unfinished<'a>(&'a Path);

impl Drop for Unfinished<'_> {
    fn drop(&mut self) {
        if fs::symlink_metadata(self.0.join("session.json"))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            let _ = fs::remove_dir_all(self.0);
        }
    }
}

/// Create an isolated session. Without a save, the game starts from blank SRAM.
pub fn prepare(rom_path: &Path, save_path: Option<&Path>, root: &Path) -> Result<PathBuf> {
    let rom = game::read_bounded(rom_path, game::MAX_ROM_SIZE, "ROM")?;
    let game = Game::identify(&rom)?;
    // The source keeps the exact imported file, including any clock footer;
    // the working save is the cartridge SRAM alone.
    let (source, save, summary) = match save_path {
        Some(path) => {
            let source = game::read_bounded(path, game::MAX_IMPORTED_SAVE, "save")?;
            let sram = game::cartridge_sram(&source)?.to_vec();
            let summary = game.inspect_save(&sram)?;
            (Some(source), sram, Some(summary))
        }
        None => (None, game.blank_save(), None),
    };
    durable::create_dir_all(root)?;
    // Time, process id, and a per-process counter: two prepares in one
    // process within the same clock tick still get distinct sessions.
    let id = format!("{}-{}", prefix(game), store::unique_name()?);
    let directory = root.join(&id);
    durable::create_dir(&directory)?;
    let _made = Unfinished(&directory);
    write_new(&directory.join("game.gb"), &rom)?;
    if let Some(source) = &source {
        write_new(&directory.join("source.sav"), source)?;
    }
    write_new(&directory.join("working.sav"), &save)?;
    let manifest = Manifest {
        schema_version: PLAIN_SCHEMA,
        session_id: id,
        game_id: game.id().into(),
        rom_sha256: game.rom_sha256().into(),
        source_save: summary,
        parent: None,
    };
    // An interrupted import is not a usable session.
    publish_manifest(&directory, &manifest)?;
    Ok(fs::canonicalize(&directory)?)
}

/// Create a new session whose starting point is a verified checkpoint of an
/// existing session. The parent is only read; its writer may keep running.
/// Returns the new session directory and its copy of the checkpoint.
pub fn branch(parent: &Path, checkpoint_id: &str, root: &Path) -> Result<(PathBuf, String)> {
    let parent = fs::canonicalize(parent)?;
    let parent_manifest = manifest_at(&parent)?;
    if !(1..=SCHEMA_VERSION).contains(&parent_manifest.schema_version) {
        return Err("Unsupported parent session schema".into());
    }
    let game = manifest_game(&parent_manifest)?;
    let rom = game::read_bounded(&parent.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
    if Game::identify(&rom)? != game {
        return Err("Parent session ROM differs from its manifest".into());
    }
    let source = checkpoint::load_verified(
        &parent.join("checkpoints"),
        checkpoint_id,
        &parent_manifest.session_id,
        game.rom_sha256(),
    )?;
    // The starting SRAM is exactly the checkpoint's; it may hold partial game
    // writes that are not a valid save. Its hash is recorded as lineage.
    durable::create_dir_all(root)?;
    let id = format!("{}-branch-{}", prefix(game), store::unique_name()?);
    let directory = root.join(&id);
    durable::create_dir(&directory)?;
    let _made = Unfinished(&directory);
    write_new(&directory.join("game.gb"), &rom)?;
    write_new(&directory.join("working.sav"), &source.save)?;
    let copy = checkpoint::create(
        &directory.join("checkpoints"),
        checkpoint::Capture {
            session_id: &id,
            rom_sha256: game.rom_sha256(),
            engine: &source.receipt.engine,
            frame: source.receipt.frame,
            label: &source.receipt.label,
            save_revision: 0,
            state: &source.state,
            save: &source.save,
            origin: Some(checkpoint::Origin {
                session_id: parent_manifest.session_id.clone(),
                checkpoint: checkpoint_id.into(),
            }),
        },
    )?;
    // What cannot be found out is left out, and the branch is still made.
    let import = import_of(&parent, &parent_manifest).unwrap_or_default();
    let manifest = Manifest {
        schema_version: match import {
            Some(_) => SCHEMA_VERSION,
            None => PLAIN_SCHEMA,
        },
        session_id: id,
        game_id: game.id().into(),
        rom_sha256: game.rom_sha256().into(),
        source_save: import,
        parent: Some(Parent {
            session_id: parent_manifest.session_id,
            checkpoint: checkpoint_id.into(),
            save_sha256: source.receipt.save_sha256,
        }),
    };
    // An interrupted branch is not a usable session.
    publish_manifest(&directory, &manifest)?;
    Ok((fs::canonicalize(&directory)?, copy))
}

/// What a branch's parent names when it starts from a revision and not from
/// a checkpoint: a wild hunt's worker plays from power-on.
const FROM_REVISION: &str = "revision-";

/// A new folder name for a branch, so that it can be on record before the
/// branch exists.
pub fn branch_name(game: Game) -> Result<String> {
    Ok(format!("{}-branch-{}", prefix(game), store::unique_name()?))
}

/// Whether `name` is one that `branch_name` makes. A name that was read from
/// disk leads to a folder only when it is.
fn is_branch_name(game: Game, name: &str) -> bool {
    name.strip_prefix(prefix(game))
        .and_then(|rest| rest.strip_prefix("-branch-"))
        .is_some_and(store::is_unique)
}

/// Whether two paths lead to one folder. A session that is opened through
/// another mount has another path and is the same one. Where the system's
/// file number is not to be had from the standard library (Windows), the
/// resolved paths are compared.
fn same_folder(one: &Path, other: &Path) -> bool {
    #[cfg(unix)]
    let id = |path: &Path| {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).map(|found| (found.dev(), found.ino()))
    };
    #[cfg(not(unix))]
    let id = |path: &Path| fs::canonicalize(path);
    matches!((id(one), id(other)), (Ok(one), Ok(other)) if one == other)
}

/// Create the session `name` beside `parent`, starting from power-on with the
/// save of its revision `from`. The parent is only read.
pub fn branch_revision(parent: &Session, name: &str, from: u64) -> Result<PathBuf> {
    let save = parent.revision_save(from)?;
    let root = parent
        .directory
        .parent()
        .ok_or("The session has no containing directory")?;
    if !is_branch_name(parent.game, name) {
        return Err("Invalid branch name".into());
    }
    // Until its manifest is there it has the name of a folder that is being
    // removed, so that what a kill leaves of it is known to be nothing.
    let directory = root.join(format!("{REMOVING}{name}"));
    durable::create_dir(&directory)?;
    write_new(&directory.join("game.gb"), &parent.rom)?;
    write_new(&directory.join("working.sav"), &save)?;
    let manifest = Manifest {
        schema_version: PLAIN_SCHEMA,
        session_id: name.into(),
        game_id: parent.game.id().into(),
        rom_sha256: parent.game.rom_sha256().into(),
        source_save: None,
        parent: Some(Parent {
            session_id: parent.manifest.session_id.clone(),
            checkpoint: format!("{FROM_REVISION}{from:020}"),
            save_sha256: game::sha256(&save),
        }),
    };
    publish_manifest(&directory, &manifest)?;
    let finished = root.join(name);
    if fs::symlink_metadata(&finished).is_ok() {
        return Err("There is a folder with the branch's name already".into());
    }
    durable::rename(&directory, &finished)?;
    Ok(fs::canonicalize(finished)?)
}

/// The number of a session's newest revision, read without its lock.
pub fn newest_revision(directory: &Path) -> Result<u64> {
    let (revisions, _) = store::published(&directory.join("revisions"))?;
    Ok(revisions.last().map_or(0, |(sequence, _)| *sequence))
}

/// A session's manifest, read without its lock.
fn read_manifest(directory: &Path) -> Result<Manifest> {
    let manifest: Manifest = serde_json::from_slice(&game::read_bounded(
        &directory.join("session.json"),
        16384,
        "session manifest",
    )?)?;
    if !(1..=SCHEMA_VERSION).contains(&manifest.schema_version) {
        return Err("Unsupported session schema".into());
    }
    Ok(manifest)
}

/// The last name of a path that was read from a file, when it can only be an
/// entry of a folder. The path itself is never opened or looked at: it can
/// lead anywhere, on Windows also to another computer.
fn last_name(recorded: &str) -> Option<&str> {
    let name = Path::new(recorded).file_name()?.to_str()?;
    (!name.contains(['/', '\\', ':'])).then_some(name)
}

/// The search copy that a file in the session at `session` names, and the
/// checkpoint it was branched from. Only a folder beside the session is one,
/// whose manifest has the folder's name and says it came from this session.
pub fn search_copy(session: &Path, recorded: &str) -> Result<(PathBuf, String)> {
    let session = fs::canonicalize(session)?;
    let root = session.parent();
    let root = root.ok_or("The session has no containing directory")?;
    let name = last_name(recorded).ok_or("the search copy has no usable name")?;
    let copy = root.join(name);
    match fs::symlink_metadata(&copy) {
        Ok(found) if found.is_dir() && !is_link(&found) => {}
        _ => return Err("the search copy is not beside this session".into()),
    }
    no_links(&copy)?;
    let manifest = read_manifest(&copy)?;
    match manifest.parent {
        Some(parent)
            if manifest.session_id == name
                && parent.session_id == read_manifest(&session)?.session_id =>
        {
            Ok((copy, parent.checkpoint))
        }
        _ => Err("the search copy was not branched from this session".into()),
    }
}

/// The folders of a session that are written to.
const FOLDERS: [&str; 10] = [
    "checkpoints",
    "exports",
    "finds",
    "hunts",
    "keeps",
    "ledger",
    "proofs",
    "revisions",
    "roads",
    "routes",
];

/// A symbolic link, and on Windows also a junction or any other reparse
/// point: what is written there can end up anywhere.
fn is_link(found: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        found.file_attributes() & REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    found.file_type().is_symlink()
}

/// Refuse a path that is a link. One that is not there is none.
fn no_link(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|found| is_link(&found)) {
        return Err(format!(
            "{} is a link. A session keeps its files in its own folder, so nothing is written there",
            path.display()
        )
        .into());
    }
    Ok(())
}

/// Refuse a session whose lock file, or a folder it writes to, or an entry of
/// one, is a link. A session that somebody else made can hold any. The
/// session's own folder may be reached through one.
fn no_links(directory: &Path) -> Result<()> {
    no_link(&directory.join("writer.lock"))?;
    for folder in FOLDERS {
        let folder = directory.join(folder);
        no_link(&folder)?;
        // One that is missing or cannot be read says so where it is used.
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            no_link(&entry.path())?;
        }
    }
    Ok(())
}

/// Starts the name of a branch folder while it is removed.
const REMOVING: &str = "removing-";

/// A worker still has the session open.
#[derive(Debug)]
pub struct InUse;

impl std::fmt::Display for InUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a worker still has it open")
    }
}

impl std::error::Error for InUse {}

const LOCK_RETRY_BUDGET: Duration = Duration::from_millis(250);
const LOCK_RETRY_STEP: Duration = Duration::from_millis(2);

/// Releases the lock explicitly on drop so a child forked in another thread
/// holding a pre-exec copy of the descriptor does not keep the session locked.
struct WriterLock {
    file: File,
    locked: bool,
}

impl Drop for WriterLock {
    fn drop(&mut self) {
        if self.locked {
            let _ = self.file.unlock();
        }
    }
}

/// Open and acquire a session's writer lock, retrying briefly when a transient
/// holder releases it within `LOCK_RETRY_BUDGET`.
fn acquire_writer_lock(path: &Path) -> std::result::Result<WriterLock, TryLockError> {
    acquire_writer_lock_with_budget(path, LOCK_RETRY_BUDGET, |_| {}).map(|(lock, _)| lock)
}

/// Acquire a writer lock within `budget`, invoking `on_would_block` with the
/// 1-based retry count on each transient contention and returning total retries.
/// Shared by `Session::open`, `claim`, and retry tests.
fn acquire_writer_lock_with_budget(
    path: &Path,
    budget: Duration,
    mut on_would_block: impl FnMut(usize),
) -> std::result::Result<(WriterLock, usize), TryLockError> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(TryLockError::Error)?;
    let deadline = Instant::now() + budget;
    let mut retries = 0usize;
    loop {
        match lock.try_lock() {
            Ok(()) => {
                return Ok((
                    WriterLock {
                        file: lock,
                        locked: true,
                    },
                    retries,
                ));
            }
            Err(TryLockError::WouldBlock) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(TryLockError::WouldBlock);
                }
                retries += 1;
                on_would_block(retries);
                thread::sleep(remaining.min(LOCK_RETRY_STEP));
            }
            Err(error) => return Err(error),
        }
    }
}

/// A branch no worker can open: its writer lock is held here.
struct Claimed {
    folder: PathBuf,
    lock: WriterLock,
}

/// Take a branch's writer lock before anything in it is looked at. A worker
/// that is still there has it.
fn claim(folder: &Path) -> Result<Claimed> {
    no_links(folder)?;
    match acquire_writer_lock(&folder.join("writer.lock")) {
        Ok(lock) => Ok(Claimed {
            folder: folder.into(),
            lock,
        }),
        Err(TryLockError::WouldBlock) => Err(InUse.into()),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

impl Claimed {
    /// An export, a keep, a proof, or a recording may be the only copy. A
    /// branch with one stays until someone removes it.
    fn nothing_kept(&self) -> Result<()> {
        for (folder, what) in [
            ("exports", "an export"),
            ("keeps", "a keep"),
            ("proofs", "a proof"),
            ("roads", "a recording"),
        ] {
            self.nothing_in(folder, what)?;
        }
        Ok(())
    }

    fn nothing_in(&self, folder: &str, what: &str) -> Result<()> {
        let held = match fs::read_dir(self.folder.join(folder)) {
            // A file the desktop left in the folder is not a result.
            Ok(mut entries) => {
                !entries.all(|entry| entry.as_ref().is_ok_and(store::is_system_file))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if held {
            return Err(format!(
                "Refusing to remove branch {}: it holds {what}",
                self.folder.display()
            )
            .into());
        }
        Ok(())
    }

    /// Give the folder the name of one that is being removed, so that nobody
    /// opens it by its own.
    fn set_aside(self) -> Result<Self> {
        let name = self.folder.file_name().and_then(|name| name.to_str());
        let name = name.ok_or("Invalid branch folder")?;
        if name.starts_with(REMOVING) {
            return Ok(self);
        }
        let aside = self.folder.with_file_name(format!("{REMOVING}{name}"));
        // Windows does not move a folder with an open file in it. A worker
        // that opens it in between makes the move fail there.
        #[cfg(windows)]
        drop(self.lock);
        durable::rename(&self.folder, &aside)?;
        #[cfg(windows)]
        return claim(&aside);
        #[cfg(not(windows))]
        Ok(Self {
            folder: aside,
            lock: self.lock,
        })
    }

    fn remove(self) -> Result<()> {
        #[cfg(windows)]
        drop(self.lock);
        durable::remove_session(&self.folder)?;
        #[cfg(not(windows))]
        drop(self.lock);
        Ok(())
    }
}

/// Remove a branch session directory safely. Refuses to remove anything that is
/// not a valid branch session manifest (with a parent lineage) to protect primary
/// sessions and unrelated directories. The branch's writer lock is held from
/// before the first look until it is gone.
pub fn remove_branch(directory: &Path) -> Result<()> {
    if !directory.is_dir() {
        return Ok(());
    }
    if fs::symlink_metadata(directory)?.is_symlink() {
        return Err("Refusing to remove what a link leads to".into());
    }
    let manifest_path = directory.join("session.json");
    if !manifest_path.is_file() {
        return Err("Refusing to remove a directory without a branch session manifest".into());
    }
    let bytes = game::read_bounded(&manifest_path, 16384, "session manifest")
        .map_err(|_| "Refusing to remove a directory with an unreadable session manifest")?;
    let manifest: Manifest = serde_json::from_slice(&bytes)
        .map_err(|_| "Refusing to remove a directory with an invalid session manifest")?;
    if manifest.parent.is_none() {
        return Err("Refusing to remove a session that is not a branch".into());
    }
    let name = directory.file_name().and_then(|name| name.to_str());
    let name = name.map(|name| name.strip_prefix(REMOVING).unwrap_or(name));
    if name != Some(&*manifest.session_id) {
        return Err("Refusing to remove a branch under another name than its own".into());
    }
    let refused = |why: String| format!("Refusing to remove branch {}: {why}", directory.display());
    let claimed = claim(directory).map_err(|error| refused(error.to_string()))?;
    if !finds::held_by(&claimed.folder)?.is_empty() {
        return Err(refused("it holds a find".into()).into());
    }
    claimed.nothing_in("revisions", "saved progress")?;
    claimed.nothing_kept()?;
    let claimed = claimed.set_aside()?;
    if !finds::held_by(&claimed.folder)?.is_empty() {
        return Err(refused("it holds a find".into()).into());
    }
    claimed.remove()
}

/// List active branch session directories that belong to `parent`.
pub fn branches_for(parent: &Path) -> Result<Vec<PathBuf>> {
    let parent_path = match fs::canonicalize(parent) {
        Ok(p) => p,
        Err(_) => return Ok(Vec::new()),
    };
    let parent_manifest_path = parent_path.join("session.json");
    if !parent_manifest_path.is_file() {
        return Ok(Vec::new());
    }
    let parent_manifest = manifest_at(&parent_path)?;
    let root = match parent_path.parent() {
        Some(r) => r,
        None => return Ok(Vec::new()),
    };
    let mut branches = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return Ok(Vec::new()),
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == parent_path || !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("session.json");
        if !manifest_path.is_file() {
            continue;
        }
        if let Ok(bytes) = game::read_bounded(&manifest_path, 16384, "manifest")
            && let Ok(manifest) = serde_json::from_slice::<Manifest>(&bytes)
            && manifest.parent.as_ref().map(|p| &p.session_id) == Some(&parent_manifest.session_id)
        {
            branches.push(path);
        }
    }
    Ok(branches)
}

/// Total disk size of branch copies for `parent`.
pub fn branches_size(parent: &Path) -> Result<u64> {
    let branches = branches_for(parent)?;
    let mut total = 0u64;
    for branch in branches {
        total += directory_size(&branch);
    }
    Ok(total)
}

fn directory_size(path: &Path) -> u64 {
    let mut size = 0;
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                size += entry.metadata().map(|m| m.len()).unwrap_or(0);
            } else if p.is_dir() {
                size += directory_size(&p);
            }
        }
    }
    size
}

const ACKNOWLEDGED: &str = "recovery-acknowledged.json";

/// Entries in `revisions/` whose recovery the player has accepted.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Acknowledged {
    schema_version: u32,
    session_id: String,
    entries: Vec<String>,
}

/// What this session has acknowledged. A record that is missing, unreadable,
/// or another session's acknowledges nothing, so the notice is shown again.
fn acknowledged(directory: &Path, session_id: &str) -> Acknowledged {
    game::read_bounded(&directory.join(ACKNOWLEDGED), 1 << 20, "acknowledgment")
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Acknowledged>(&bytes).ok())
        .filter(|record| record.schema_version == 1 && record.session_id == session_id)
        .unwrap_or_else(|| Acknowledged {
            schema_version: 1,
            session_id: session_id.into(),
            entries: Vec::new(),
        })
}

pub struct Session {
    pub directory: PathBuf,
    pub manifest: Manifest,
    pub game: Game,
    pub rom: Vec<u8>,
    pub save: Vec<u8>,
    store: store::Store,
    _lock: WriterLock,
}

/// A directory is a session only when `session.json` is already there.
/// This reads nothing else and creates no files, so a typo cannot leave
/// `writer.lock` in an ordinary directory.
pub fn require_session(directory: &Path) -> Result<PathBuf> {
    if !directory.join("session.json").is_file() {
        return Err(format!(
            "not a PokeBrute session directory: {}; create one with `pokebrute prepare`",
            directory.display()
        )
        .into());
    }
    fs::canonicalize(directory).map_err(|error| {
        format!(
            "Cannot read session manifest {}: {}",
            directory.join("session.json").display(),
            game::io_text(&error)
        )
        .into()
    })
}

/// Whether a session starts from the save its manifest says it does.
fn check_start(directory: &Path, manifest: &Manifest, game: Game, save: &[u8]) -> Result<()> {
    match (&manifest.source_save, &manifest.parent) {
        (_, Some(parent)) => {
            if directory.join("source.sav").exists() || game::sha256(save) != parent.save_sha256 {
                return Err("Branch starting save differs from its parent checkpoint".into());
            }
        }
        (Some(summary), None) => {
            let source = game::read_bounded(
                &directory.join("source.sav"),
                game::MAX_IMPORTED_SAVE,
                "save",
            )?;
            if &game.inspect_save(game::cartridge_sram(&source)?)? != summary {
                return Err("Session source backup differs from its manifest".into());
            }
            if &game.inspect_save(save)? != summary {
                return Err("Session starting save differs from its immutable import".into());
            }
        }
        (None, None) => {
            if directory.join("source.sav").exists() || save != game.blank_save() {
                return Err("New-game session files differ from blank SRAM".into());
            }
        }
    }
    Ok(())
}

impl Session {
    pub fn open(directory: &Path) -> Result<Self> {
        let directory = require_session(directory)?;
        let manifest = manifest_at(&directory)?;
        // Schema 1 predates new-game sessions and always recorded an import.
        if !(1..=SCHEMA_VERSION).contains(&manifest.schema_version)
            || (manifest.schema_version == 1 && manifest.source_save.is_none())
            || (manifest.schema_version < 3 && manifest.parent.is_some())
            || (manifest.schema_version < 4
                && manifest.parent.is_some()
                && manifest.source_save.is_some())
        {
            return Err("Unsupported session schema".into());
        }
        let game = manifest_game(&manifest)?;
        no_links(&directory)?;
        // The manifest is valid. Only then take the writer lock.
        let lock_path = directory.join("writer.lock");
        let lock = match acquire_writer_lock(&lock_path) {
            Ok(lock) => lock,
            Err(TryLockError::WouldBlock) => {
                return Err("Session is already owned by another worker".into());
            }
            Err(TryLockError::Error(error)) => return Err(game::named(&lock_path, error).into()),
        };
        let rom = game::read_bounded(&directory.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
        if Game::identify(&rom)? != game {
            return Err("Session ROM differs from its manifest".into());
        }
        let save = game::read_bounded(&directory.join("working.sav"), game.save_bytes(), "save")?;
        check_start(&directory, &manifest, game, &save)?;
        let mut store = store::Store::open(
            directory.join("revisions"),
            &manifest.session_id,
            game,
            save,
        )?;
        store.set_acknowledged(&acknowledged(&directory, &manifest.session_id).entries);
        // `prepare` may have been killed before it made the session's own name
        // durable. A sessions folder that cannot be opened for reading cannot
        // be flushed, and that must not keep a save from being opened.
        if let Err(error) = durable::sync_parent(&directory)
            && error
                .downcast_ref::<std::io::Error>()
                .is_none_or(|error| error.kind() != std::io::ErrorKind::PermissionDenied)
        {
            return Err(error);
        }
        let save = store.save().to_vec();
        Ok(Self {
            directory,
            manifest,
            game,
            rom,
            save,
            store,
            _lock: lock,
        })
    }

    /// Whether the session's newest save has progress a checkpoint's SRAM,
    /// taken at revision `revision`, does not. Restoring it and saving would
    /// make that newest save go backwards.
    pub fn moved_past(&self, save: &[u8], revision: u64) -> bool {
        self.store.moved_past(save, revision)
    }

    /// Whether `save` holds an in-game save the newest revision does not:
    /// its main save block differs.
    pub fn unpublished(&self, save: &[u8]) -> bool {
        self.store.unpublished(save)
    }

    pub fn revision(&self) -> u64 {
        self.store.sequence()
    }

    pub fn recovery(&self) -> Option<&str> {
        self.store.recovery()
    }

    /// Accept the recovered revision while this session stays open.
    pub fn acknowledge_recovery(&mut self) {
        self.store.acknowledge_recovery();
    }

    /// The entries behind the recovery notice.
    pub fn recovery_entries(&self) -> &[Skipped] {
        self.store.skipped()
    }

    /// Accept the recovered revision and remember it, so that these entries
    /// raise no notice on a later open. They are not touched, and an entry
    /// that is not among them still raises one.
    pub fn acknowledge_recovery_on_disk(&mut self) -> Result<()> {
        if self.store.skipped().is_empty() {
            return Ok(());
        }
        let mut record = acknowledged(&self.directory, &self.manifest.session_id);
        record.entries.extend(
            self.store
                .skipped()
                .iter()
                .map(|skipped| skipped.entry.clone()),
        );
        durable::replace(
            &self.directory.join(ACKNOWLEDGED),
            &serde_json::to_vec_pretty(&record)?,
        )?;
        self.store.set_acknowledged(&record.entries);
        Ok(())
    }

    /// Whether `persist` would write files for `save` or refuse it. This is
    /// wider than `unpublished`, which compares only the main save block.
    pub fn would_publish(&self, save: &[u8]) -> bool {
        self.store.would_publish(save)
    }

    /// The save of the newest revision, or the starting one. `save` is what
    /// the session was opened with.
    pub fn newest_save(&self) -> &[u8] {
        self.store.save()
    }

    /// Go on from an older revision because the player asked for it, after
    /// loading a checkpoint taken there. See `store::Store::go_back`.
    pub fn go_back(&mut self, revision: u64, save: &[u8]) -> Result<()> {
        self.store.go_back(revision, save)
    }

    /// Whether play went back and the game has not saved since, so that what
    /// is played is not the newest revision.
    pub fn gone_back(&self) -> bool {
        self.store.gone_back()
    }

    /// One published revision's save, checked as on open. Revision 0 is the
    /// starting save.
    pub fn revision_save(&self, sequence: u64) -> Result<Vec<u8>> {
        if sequence == 0 {
            return game::read_bounded(
                &self.directory.join("working.sav"),
                self.game.save_bytes(),
                "starting save",
            );
        }
        Ok(self.store.revision(sequence)?.1)
    }

    /// The revision that revision `sequence` continued; None for the
    /// starting save.
    pub fn revision_parent(&self, sequence: u64) -> Result<Option<u64>> {
        Ok(self.store.revision(sequence)?.0.parent)
    }

    /// Export a published revision, the newest or an older one. No revision
    /// changes.
    pub fn export_revision(&self, sequence: u64) -> Result<PathBuf> {
        if sequence == 0 {
            return Err(
                "Revision 0 is the save the session started from. Nothing was saved yet".into(),
            );
        }
        self.export_as(&self.revision_save(sequence)?, sequence)
    }

    pub fn persist(&mut self, save: &[u8]) -> Result<u64> {
        self.store.persist(save)
    }

    /// Export an immutable result; never replace the input or last successful result.
    ///
    /// The receipt names the game, the cartridge byte length, and the clock
    /// handling. Schema 1 receipts omitted those fields. This does not write
    /// the file to a cartridge.
    pub fn export(&self, save: &[u8]) -> Result<PathBuf> {
        self.export_as(save, self.revision())
    }

    fn export_as(&self, save: &[u8], revision: u64) -> Result<PathBuf> {
        let summary = self.game.inspect_save(save)?;
        // The save this session's line began with: the imported one, also for
        // a branch. cart-write compares it with the cartridge, so progress
        // made on hardware since is not replaced unnoticed. A branch whose
        // import is not known names its checkpoint's SRAM, and a session
        // whose source backup changed the hash its manifest has, so that only
        // a cartridge holding just that is written. None for a new game.
        let import = import_of(&self.directory, &self.manifest);
        let branch = self.manifest.parent.as_ref();
        let recorded = self.manifest.source_save.as_ref();
        let source_sram_sha256 = match (&import, branch) {
            (Ok(Some(import)), _) => Some(import.sha256.as_str()),
            (_, Some(parent)) => Some(parent.save_sha256.as_str()),
            (_, None) => recorded.map(|summary| summary.sha256.as_str()),
        };
        let file = fs::metadata(self.directory.join("source.sav"));
        let file = file.ok().map(|file| file.len());
        let directory = self.directory.join("exports");
        let receipt = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": EXPORT_RECEIPT_SCHEMA,
            "session_id": self.manifest.session_id,
            "game_id": self.manifest.game_id,
            "rom_sha256": self.manifest.rom_sha256,
            "revision": revision,
            "bytes": save.len(),
            "source_sram_sha256": source_sram_sha256,
            "clock": clock_note(&import, branch.is_some(), file),
            "save": summary,
            "kind": "cartridge_sram",
            "note": "This file is cartridge SRAM. Exporting does not write a cartridge; pokebrute cart-write does, only when asked, after a backup.",
        }))?;
        Ok(store::publish(
            &directory,
            &format!("{}-{}", prefix(self.game), store::unique_name()?),
            &[("save.sav", save), ("receipt.json", &receipt)],
        )?
        .join("save.sav"))
    }

    /// Publish an immutable engine checkpoint with the SRAM captured alongside it.
    pub fn checkpoint(
        &self,
        engine: &str,
        frame: u64,
        label: &str,
        state: &[u8],
        save: &[u8],
    ) -> Result<String> {
        checkpoint::create(
            &self.directory.join("checkpoints"),
            checkpoint::Capture {
                session_id: &self.manifest.session_id,
                rom_sha256: &self.manifest.rom_sha256,
                engine,
                frame,
                label,
                save_revision: self.store.played_revision(),
                state,
                save,
                origin: None,
            },
        )
    }

    /// Load and verify a checkpoint created by this session and engine build.
    pub fn load_checkpoint(&self, id: &str, engine: &str) -> Result<checkpoint::Checkpoint> {
        checkpoint::load(
            &self.directory.join("checkpoints"),
            id,
            &self.manifest.session_id,
            &self.manifest.rom_sha256,
            engine,
        )
    }

    pub fn checkpoints(&self, engine: &str) -> Result<Vec<checkpoint::Receipt>> {
        checkpoint::list(
            &self.directory.join("checkpoints"),
            &self.manifest.session_id,
            &self.manifest.rom_sha256,
            engine,
        )
    }

    /// Adopt a verified checkpoint created in a direct child branch of this
    /// session, keeping ROM, engine build, hash, lineage, and save-rollback
    /// checks intact. Returns the new checkpoint id inside this session.
    ///
    /// Refuses while a recovery notice is pending, when the branch is this
    /// session or does not directly descend from it, when the branch checkpoint
    /// contains an in-game save made inside the branch (`save_revision != 0`),
    /// or when adopting it would roll back a newer save already published in
    /// this session.
    pub fn adopt_checkpoint(
        &self,
        branch: &Path,
        checkpoint_id: &str,
        engine: &str,
    ) -> Result<String> {
        if let Some(notice) = self.recovery() {
            return Err(
                format!("A checkpoint cannot be adopted until recovery is read: {notice}").into(),
            );
        }
        no_links(branch)?;
        let branch = fs::canonicalize(branch)?;
        if branch == self.directory {
            return Err("Checkpoint already belongs to this session".into());
        }
        let branch_manifest = manifest_at(&branch)?;
        if !(1..=SCHEMA_VERSION).contains(&branch_manifest.schema_version) {
            return Err("Unsupported branch session schema".into());
        }
        let branch_game = manifest_game(&branch_manifest)?;
        if branch_game != self.game || branch_manifest.rom_sha256 != self.manifest.rom_sha256 {
            return Err("Branch session ROM differs from this session".into());
        }
        no_link(&self.directory.join("game.gb"))?;
        no_link(&branch.join("game.gb"))?;
        let parent_rom =
            game::read_bounded(&self.directory.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
        let rom = game::read_bounded(&branch.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
        if Game::identify(&rom)? != self.game || game::sha256(&rom) != game::sha256(&parent_rom) {
            return Err("Branch session ROM bytes differ from this session".into());
        }
        let Some(parent) = branch_manifest.parent.as_ref() else {
            return Err("Branch session has no parent lineage".into());
        };
        if parent.session_id != self.manifest.session_id {
            return Err("Branch session does not descend from this session".into());
        }
        if parent.checkpoint.starts_with(FROM_REVISION) {
            return Err("Cannot adopt a checkpoint from a revision-based branch".into());
        }
        let parent_checkpoint = self.load_checkpoint(&parent.checkpoint, engine)?;
        if parent_checkpoint.receipt.save_sha256 != parent.save_sha256 {
            return Err("Branch parent checkpoint save hash differs from this session".into());
        }
        let branch_checkpoints = branch.join("checkpoints");
        no_link(&branch_checkpoints)?;
        let source = checkpoint::load(
            &branch_checkpoints,
            checkpoint_id,
            &branch_manifest.session_id,
            &self.manifest.rom_sha256,
            engine,
        )?;
        if source.receipt.save_revision != 0 {
            return Err(
                "Branch checkpoint was captured after an in-game save inside the branch".into(),
            );
        }
        if self.moved_past(&source.save, parent_checkpoint.receipt.save_revision) {
            return Err(format!(
                "This session moved past checkpoint {} (revision {} is newer than {}), so adopting this branch checkpoint would roll back a newer save",
                parent.checkpoint,
                self.revision(),
                parent_checkpoint.receipt.save_revision
            )
            .into());
        }
        checkpoint::create(
            &self.directory.join("checkpoints"),
            checkpoint::Capture {
                session_id: &self.manifest.session_id,
                rom_sha256: &self.manifest.rom_sha256,
                engine: &source.receipt.engine,
                frame: source.receipt.frame,
                label: &source.receipt.label,
                save_revision: parent_checkpoint.receipt.save_revision,
                state: &source.state,
                save: &source.save,
                origin: Some(checkpoint::Origin {
                    session_id: branch_manifest.session_id,
                    checkpoint: checkpoint_id.into(),
                }),
            },
        )
    }

    /// Seal a kept encounter.
    ///
    /// Reads the revision from before the encounter and the current head
    /// (revision 0 is the save the session started from), checks that the
    /// head is newer and that its party holds a new Pokemon
    /// with the claimed species and DVs, and publishes an immutable record
    /// under `keeps/`. A second seal for the same later revision is refused,
    /// and so is a seal while a recovery notice is waiting to be read.
    pub fn seal_keep(&self, claim: &keep::Claim) -> Result<(PathBuf, keep::KeepRecord)> {
        if let Some(notice) = self.recovery() {
            return Err(format!("A keep cannot be sealed until recovery is read: {notice}").into());
        }
        // Revision 0 is the save the session started from. `open` has
        // already checked that file against the manifest.
        let before_save = if claim.before_revision == 0 {
            game::read_bounded(
                &self.directory.join("working.sav"),
                self.game.save_bytes(),
                "starting save",
            )?
        } else {
            self.store.revision(claim.before_revision)?.1
        };
        let (after, after_save) = self.store.revision(self.revision())?;
        let before_summary = self.game.inspect_save(&before_save)?;
        let after_summary = self.game.inspect_save(&after_save)?;
        let level = keep::verify(claim, &before_summary, after.sequence, &after_summary)?;
        let record = keep::KeepRecord {
            schema_version: keep::SCHEMA_VERSION,
            session_id: self.manifest.session_id.clone(),
            game_id: self.manifest.game_id.clone(),
            rom_sha256: self.manifest.rom_sha256.clone(),
            method: claim.method.clone(),
            target: claim.target.clone(),
            map: claim.map.clone(),
            x: claim.x,
            y: claim.y,
            time_of_day: claim.time_of_day,
            repel_steps: claim.repel_steps,
            species_index: claim.species_index,
            level,
            dvs: claim.dvs,
            held_item: claim.held_item,
            shiny: (self.game == Game::Crystal).then(|| game::gen2_shiny(&claim.dvs)),
            before: keep::RevisionRef {
                revision: claim.before_revision,
                save_sha256: before_summary.sha256,
            },
            after: keep::RevisionRef {
                revision: after.sequence,
                save_sha256: after.save_sha256,
            },
            readable: claim.readable,
            failures: claim.failures,
            distinct_spreads: claim.distinct_spreads,
            repeats: claim.repeats,
            balls_thrown: claim.balls_thrown,
            note: keep::NOTE.into(),
        };
        let directory = store::publish(
            &self.directory.join("keeps"),
            &format!("keep-{:020}", after.sequence),
            &[("keep.json", &serde_json::to_vec_pretty(&record)?)],
        )?;
        Ok((directory.join("keep.json"), record))
    }

    /// Persist a candidate starter receipt into this session.
    pub fn save_starter_result(
        &self,
        receipt: &starter_result::StarterResultReceipt,
    ) -> Result<PathBuf> {
        starter_result::save(&self.directory, receipt)
    }

    /// Load the preserved starter receipt if one exists in this session.
    pub fn load_starter_result(&self) -> Result<Option<starter_result::StarterResultReceipt>> {
        starter_result::load(&self.directory)
    }

    /// Construct a minimal session in memory and on disk for synthetic tests.
    #[doc(hidden)]
    pub fn mock(directory: &Path) -> Result<Self> {
        fs::create_dir_all(directory)?;
        let lock_path = directory.join("writer.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        fs::create_dir_all(directory.join("revisions"))?;
        fs::create_dir_all(directory.join("checkpoints"))?;
        let manifest = Manifest {
            schema_version: SCHEMA_VERSION,
            session_id: "mock-session".into(),
            game_id: Game::Yellow.id().into(),
            rom_sha256: Game::Yellow.rom_sha256().into(),
            source_save: None,
            parent: None,
        };
        let store = store::Store::open(
            directory.join("revisions"),
            &manifest.session_id,
            Game::Yellow,
            vec![0; game::SAVE_SIZE],
        )?;
        Ok(Self {
            directory: directory.to_path_buf(),
            manifest,
            game: Game::Yellow,
            rom: vec![0; 32768],
            save: vec![0; game::SAVE_SIZE],
            store,
            _lock: WriterLock {
                file: lock,
                locked: false,
            },
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A Crystal save that passes the save checks, with this party. Each
    /// member is a species and its two packed DV bytes.
    pub(crate) fn crystal_save(party: &[(u8, [u8; 2])]) -> Vec<u8> {
        let at = |address: usize| 0x2000 + address - 0xa000;
        let mut save = vec![0u8; game::SAVE_SIZE];
        save[at(0xa008)] = 99;
        save[at(0xad0f)] = 127;
        let start = at(0xa865);
        save[start] = party.len() as u8;
        for (index, (species, dvs)) in party.iter().enumerate() {
            save[start + 1 + index] = *species;
            let record = start + 8 + index * 48;
            save[record] = *species;
            save[record + 21..record + 23].copy_from_slice(dvs);
            save[record + 31] = 3;
            save[record + 34..record + 36].copy_from_slice(&12u16.to_be_bytes());
            save[record + 36..record + 38].copy_from_slice(&12u16.to_be_bytes());
        }
        save[start + 1 + party.len()] = 0xff;
        let sum = save[at(0xa009)..at(0xab83)]
            .iter()
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        save[at(0xad0d)..at(0xad0d) + 2].copy_from_slice(&sum.to_le_bytes());
        save
    }

    /// A folder a session writes to, an entry of one, and the lock may be links
    /// in a session that somebody else made.
    #[test]
    #[cfg(unix)]
    fn a_session_with_links_in_it_does_not_open() {
        use std::os::unix::fs::symlink;
        let session = crystal_session("links", &crystal_save(&[]));
        let directory = session.directory.clone();
        let manifest = serde_json::to_vec(&session.manifest).unwrap();
        fs::write(directory.join("session.json"), manifest).unwrap();
        let open = no_links(&directory);
        assert!(open.is_ok(), "{open:?}");
        let out = directory.with_extension("out");
        fs::create_dir(&out).unwrap();
        let refuses = |link: &Path, to: &Path| {
            let _ = fs::create_dir(link.parent().unwrap());
            let held = link.with_extension("held");
            let there = fs::rename(link, &held).is_ok();
            symlink(to, link).unwrap();
            for error in [
                Session::open(&directory).err().unwrap(),
                super::claim(&directory).err().unwrap(),
            ] {
                assert!(error.to_string().contains("is a link"), "{error}");
            }
            fs::remove_file(link).unwrap();
            if there {
                fs::rename(&held, link).unwrap();
            }
        };
        for folder in FOLDERS {
            refuses(&directory.join(folder), &out);
            refuses(&directory.join(folder).join("entry"), &out);
        }
        // Through a link that leads nowhere, the lock would be made there.
        let made = out.join("made");
        refuses(&directory.join("writer.lock"), &made);
        assert!(!made.exists());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        // The folder itself may be reached through one.
        let alias = directory.with_extension("alias");
        symlink(&directory, &alias).unwrap();
        assert!(no_links(&require_session(&alias).unwrap()).is_ok());
        fs::remove_file(alias).unwrap();
        fs::remove_dir(out).unwrap();
        fs::remove_dir_all(directory).unwrap();
    }

    /// A file in the session names its search copy, and that copy is removed
    /// in the end. It leads to no other folder.
    #[test]
    fn a_search_copy_is_only_a_branch_beside_its_session() {
        let session = crystal_session("copies", &crystal_save(&[]));
        let directory = session.directory.clone();
        let id = &session.manifest.session_id.clone();
        let manifest = serde_json::to_vec(&session.manifest).unwrap();
        fs::write(directory.join("session.json"), manifest).unwrap();
        // Windows does not move a folder with an open file in it, and the
        // session holds its lock.
        drop(session);
        let root = directory.with_extension("root");
        let own = root.join("own");
        fs::create_dir(&root).unwrap();
        fs::rename(&directory, &own).unwrap();
        let write = |folder: &Path, id: &str, parent: &str| {
            fs::create_dir_all(folder.join("photos")).unwrap();
            let mut manifest = read_manifest(&own).unwrap();
            manifest.session_id = id.into();
            manifest.source_save = None;
            manifest.parent = Some(Parent {
                session_id: parent.into(),
                checkpoint: "checkpoint-1-2-3".into(),
                save_sha256: String::new(),
            });
            let manifest = serde_json::to_vec(&manifest).unwrap();
            fs::write(folder.join("session.json"), manifest).unwrap();
        };
        let copy = |recorded: &Path| search_copy(&own, recorded.to_str().unwrap());
        // Far away, and whole.
        let far = root.join("far").join("branch-1");
        write(&far, "branch-1", id);
        assert!(copy(&far).is_err());
        // Beside the session, under a name that is not its own.
        write(&root.join("documents"), "branch-2", id);
        assert!(copy(&root.join("documents")).is_err());
        assert!(remove_branch(&root.join("documents")).is_err());
        assert!(root.join("documents/photos").exists());
        // Of another session.
        write(&root.join("branch-3"), "branch-3", "another");
        assert!(copy(&root.join("branch-3")).is_err());
        for name in ["..", "", "/", r"\\host\share\branch-4", "C:branch-4"] {
            assert!(search_copy(&own, name).is_err(), "{name}");
            let one = |last: &str| !last.contains(['/', '\\', ':']);
            assert!(last_name(name).is_none_or(one), "{name}");
        }
        // The right one, by its name, wherever the sessions were before.
        write(&root.join("branch-4"), "branch-4", id);
        let beside = fs::canonicalize(root.join("branch-4")).unwrap();
        for recorded in [root.join("branch-4"), root.join("before/branch-4")] {
            let (found, checkpoint) = copy(&recorded).unwrap();
            assert_eq!((&found, &*checkpoint), (&beside, "checkpoint-1-2-3"));
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&far, root.join("branch-1")).unwrap();
            assert!(copy(&root.join("branch-1")).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// A Crystal session on disk that started from `save`. Synthetic: no
    /// emulator and no ROM are involved.
    fn crystal_session(name: &str, save: &[u8]) -> Session {
        let directory = std::env::temp_dir().join(format!(
            "pokebrute-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut session = Session::mock(&directory).unwrap();
        session.game = Game::Crystal;
        session.manifest.game_id = Game::Crystal.id().into();
        session.manifest.rom_sha256 = Game::Crystal.rom_sha256().into();
        session.save = save.to_vec();
        session.store = store::Store::open(
            directory.join("revisions"),
            &session.manifest.session_id,
            Game::Crystal,
            save.to_vec(),
        )
        .unwrap();
        fs::write(directory.join("working.sav"), save).unwrap();
        session
    }

    pub(super) fn claim(species_index: u8, packed: [u8; 2], before_revision: u64) -> keep::Claim {
        keep::Claim {
            method: "grass".into(),
            target: "species:16".into(),
            map: Some("ROUTE_29".into()),
            x: Some(51),
            y: Some(13),
            time_of_day: None,
            repel_steps: Some(0),
            species_index,
            dvs: game::Dvs::from_packed(packed),
            held_item: Some(0),
            before_revision,
            readable: 1,
            failures: 0,
            distinct_spreads: 1,
            repeats: 0,
            balls_thrown: 2,
        }
    }

    #[test]
    fn a_keep_is_sealed_once_and_only_for_a_newer_save_that_holds_it() {
        let starter = (155, [0x93, 0x4b]);
        let wild = (16, [0x28, 0x54]);
        let before = crystal_save(&[starter]);
        let after = crystal_save(&[starter, wild]);
        let mut session = crystal_session("keep", &before);

        // Nothing has been published: there is no later save to bind.
        assert!(session.seal_keep(&claim(16, wild.1, 0)).is_err());
        assert!(!session.directory.join("keeps").exists());

        // A later save that does not hold the Pokemon cannot be sealed.
        let other = crystal_save(&[starter, (19, [0x11, 0x22])]);
        assert_eq!(session.persist(&other).unwrap(), 1);
        assert!(session.seal_keep(&claim(16, wild.1, 0)).is_err());
        assert!(!session.directory.join("keeps").exists());

        assert_eq!(session.persist(&after).unwrap(), 2);
        // Wrong DVs, a wrong species, and a before revision that is not
        // older are all refused.
        assert!(session.seal_keep(&claim(16, [0x28, 0x55], 0)).is_err());
        assert!(session.seal_keep(&claim(19, wild.1, 0)).is_err());
        assert!(session.seal_keep(&claim(16, wild.1, 2)).is_err());
        assert!(!session.directory.join("keeps").exists());

        // From a published revision. The starting save is the next test.
        let (path, record) = session.seal_keep(&claim(16, wild.1, 1)).unwrap();
        assert_eq!(record.before.revision, 1);
        assert_eq!(record.before.save_sha256, game::sha256(&other));
        assert_eq!(record.after.revision, 2);
        assert_eq!(record.after.save_sha256, game::sha256(&after));
        assert_eq!(record.level, 3);
        assert_eq!(record.shiny, Some(false));
        assert_eq!(record.balls_thrown, 2);
        let stored: keep::KeepRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored, record);

        // The record is immutable: a second seal of the same save is refused
        // and the first record is unchanged.
        let first = fs::read(&path).unwrap();
        assert!(session.seal_keep(&claim(16, wild.1, 0)).is_err());
        assert_eq!(fs::read(&path).unwrap(), first);
        let directory = session.directory.clone();
        drop(session);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_keep_from_the_starting_save_names_revision_zero() {
        let starter = (155, [0x93, 0x4b]);
        let wild = (161, [0xab, 0xb9]);
        let before = crystal_save(&[starter]);
        let after = crystal_save(&[starter, wild]);
        let mut session = crystal_session("keep-zero", &before);
        assert_eq!(session.persist(&after).unwrap(), 1);
        let (_, record) = session.seal_keep(&claim(161, wild.1, 0)).unwrap();
        assert_eq!(record.before.revision, 0);
        assert_eq!(record.before.save_sha256, game::sha256(&before));
        assert_eq!(record.after.revision, 1);
        let directory = session.directory.clone();
        drop(session);
        fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn publishing_cannot_overwrite_an_existing_result() {
        let path = std::env::temp_dir().join(format!(
            "pokebrute-{}-{}.test",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_new(&path, b"preserved").unwrap();
        assert!(write_new(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"preserved");
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn open_does_not_create_a_lock_outside_a_session() {
        let directory = std::env::temp_dir().join(format!(
            "pokebrute-nosession-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&directory).unwrap();
        let missing = directory.join("missing");
        let error = match Session::open(&missing) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("opened a missing directory"),
        };
        assert!(error.contains("not a PokeBrute session directory"));
        assert!(error.contains("pokebrute prepare"));
        assert!(!missing.join("writer.lock").exists());
        let error = match Session::open(&directory) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("opened an empty directory"),
        };
        assert!(error.contains(&directory.display().to_string()));
        assert!(!directory.join("writer.lock").exists());
        fs::write(directory.join("session.json"), b"[]").unwrap();
        assert!(Session::open(&directory).is_err());
        assert!(!directory.join("writer.lock").exists());
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn remove_branch_protects_parent_sessions_and_removes_branches() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("pokebrute-branch-test-{}-{id}", std::process::id()));
        fs::create_dir_all(&root).unwrap();

        // 1. Parent session: parent is None
        let parent = root.join("parent-session");
        fs::create_dir_all(&parent).unwrap();
        let parent_manifest = Manifest {
            schema_version: SCHEMA_VERSION,
            session_id: "parent-id".into(),
            game_id: "yellow".into(),
            rom_sha256: "sha".into(),
            source_save: None,
            parent: None,
        };
        fs::write(
            parent.join("session.json"),
            serde_json::to_vec_pretty(&parent_manifest).unwrap(),
        )
        .unwrap();

        // Refuse to delete parent session
        let err = remove_branch(&parent).unwrap_err();
        assert!(
            err.to_string()
                .contains("Refusing to remove a session that is not a branch")
        );
        assert!(parent.join("session.json").exists());

        // 2. Branch session: parent is Some
        let branch = root.join("yellow-branch-1");
        fs::create_dir_all(&branch).unwrap();
        let branch_manifest = Manifest {
            schema_version: SCHEMA_VERSION,
            session_id: "yellow-branch-1".into(),
            game_id: "yellow".into(),
            rom_sha256: "sha".into(),
            source_save: None,
            parent: Some(Parent {
                session_id: "parent-id".into(),
                checkpoint: "cp-1".into(),
                save_sha256: "save-sha".into(),
            }),
        };
        fs::write(
            branch.join("session.json"),
            serde_json::to_vec_pretty(&branch_manifest).unwrap(),
        )
        .unwrap();
        fs::write(branch.join("game.gb"), vec![0u8; 1024]).unwrap();

        let branches = branches_for(&parent).unwrap();
        assert_eq!(branches, vec![fs::canonicalize(&branch).unwrap()]);
        assert!(branches_size(&parent).unwrap() >= 1024);

        // A branch holding an export stays.
        fs::create_dir_all(branch.join("exports/only-copy")).unwrap();
        let err = remove_branch(&branch).unwrap_err();
        assert!(err.to_string().contains("it holds an export"), "{err}");
        assert!(branch.join("exports/only-copy").exists());
        fs::remove_dir_all(branch.join("exports")).unwrap();
        fs::create_dir_all(branch.join("revisions")).unwrap();
        // Nor are the files a desktop leaves a result.
        fs::write(branch.join("revisions/.DS_Store"), b"x").unwrap();
        fs::create_dir_all(branch.join("exports")).unwrap();
        fs::write(branch.join("exports/Thumbs.db"), b"x").unwrap();

        // An empty revisions folder holds nothing; the branch is removed.
        remove_branch(&branch).unwrap();
        assert!(!branch.exists());
        assert!(branches_for(&parent).unwrap().is_empty());
        assert_eq!(branches_size(&parent).unwrap(), 0);

        // Refuse to delete unrelated or corrupt directories (fail closed).
        let plain = root.join("unrelated-dir");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("keep.txt"), b"important").unwrap();
        assert!(remove_branch(&plain).is_err());
        assert!(plain.join("keep.txt").exists());

        let corrupt = root.join("corrupt-session");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("session.json"), b"{not valid json").unwrap();
        assert!(remove_branch(&corrupt).is_err());
        assert!(corrupt.join("session.json").exists());

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn export_receipt_names_the_game_length_and_clock_footer() {
        let directory = std::env::temp_dir().join(format!(
            "pokebrute-export-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut session = Session::mock(&directory).unwrap();
        let save = game::make_valid_yellow_save();
        let exported = session.export(&save).unwrap();
        let receipt: serde_json::Value = serde_json::from_slice(
            &fs::read(exported.parent().unwrap().join("receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["schema_version"], EXPORT_RECEIPT_SCHEMA);
        assert_eq!(receipt["game_id"], "yellow-en-canonical");
        assert_eq!(receipt["bytes"], game::SAVE_SIZE);
        assert_eq!(receipt["kind"], "cartridge_sram");
        assert_eq!(
            receipt["clock"],
            "No imported save. There is no clock footer on this export."
        );
        let note = receipt["note"].as_str().unwrap();
        assert!(note.contains("Exporting does not write a cartridge"));
        assert!(!note.to_lowercase().contains("legal"));
        assert_eq!(fs::read(&exported).unwrap().len(), game::SAVE_SIZE);

        fs::write(directory.join("source.sav"), &save).unwrap();
        session.manifest.source_save = Some(Game::Yellow.inspect_save(&save).unwrap());
        let plain = session.export(&save).unwrap();
        let plain_receipt: serde_json::Value = serde_json::from_slice(
            &fs::read(plain.parent().unwrap().join("receipt.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            plain_receipt["clock"],
            "The imported save had no clock footer. This file is the 32768-byte cartridge SRAM."
        );
        assert_eq!(receipt["source_sram_sha256"], serde_json::Value::Null);
        let sram = game::sha256(&save);
        assert_eq!(plain_receipt["source_sram_sha256"], sram.as_str());

        let mut imported = save.clone();
        imported.resize(game::SAVE_SIZE + game::RTC_FOOTER_SIZE, 0);
        imported[game::SAVE_SIZE] = 0xab;
        fs::write(directory.join("source.sav"), &imported).unwrap();
        let again = session.export(&save).unwrap();
        let labeled: serde_json::Value = serde_json::from_slice(
            &fs::read(again.parent().unwrap().join("receipt.json")).unwrap(),
        )
        .unwrap();
        // The clock footer is not part of the SRAM the cartridge compares.
        assert_eq!(labeled["source_sram_sha256"], sram.as_str());
        assert_eq!(
            labeled["clock"],
            "The imported save had a 48-byte clock footer. That footer stays on source.sav and is not in this file."
        );
        assert_eq!(fs::read(&again).unwrap().len(), game::SAVE_SIZE);
        assert_eq!(
            fs::read(directory.join("source.sav")).unwrap()[game::SAVE_SIZE],
            0xab
        );
        drop(session);
        fs::remove_dir_all(&directory).unwrap();
    }

    /// Every session of a line that began with an import names that import,
    /// and not the SRAM a search left in a checkpoint.
    #[test]
    fn a_branch_exports_with_the_save_its_line_was_imported_from() {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-line-{}-{}",
            std::process::id(),
            store::unique_name().unwrap()
        ));
        let imported = game::make_valid_yellow_save();
        let summary = Game::Yellow.inspect_save(&imported).unwrap();
        let sram = game::sha256(&imported);
        let mut source = imported.clone();
        source.extend_from_slice(&[7; game::RTC_FOOTER_SIZE]);
        let session = |name: &str, import: Option<&SaveSummary>, parent: Option<&str>| {
            let mut session = Session::mock(&root.join(name)).unwrap();
            session.manifest.session_id = name.into();
            session.manifest.source_save = import.cloned();
            session.manifest.parent = parent.map(|parent| Parent {
                session_id: parent.into(),
                checkpoint: "checkpoint-1".into(),
                save_sha256: "rewritten by the game".into(),
            });
            fs::write(
                session.directory.join("session.json"),
                serde_json::to_vec(&session.manifest).unwrap(),
            )
            .unwrap();
            session
        };
        let receipt = |session: &Session| -> serde_json::Value {
            let save = session.export(&imported).unwrap();
            serde_json::from_slice(&fs::read(save.with_file_name("receipt.json")).unwrap()).unwrap()
        };

        let first = session("first", Some(&summary), None);
        let backup = first.directory.join("source.sav");
        fs::write(&backup, &source).unwrap();
        // Recorded in the branch: the parent need not be there any more.
        let recorded = session("recorded", Some(&summary), Some("removed"));
        let below = session("below", None, Some("recorded"));
        // Made before that was recorded, and a branch of such a branch.
        let old = session("old", None, Some("first"));
        let older = session("older", None, Some("old"));
        for branch in [&recorded, &below, &old, &older] {
            assert_eq!(receipt(branch)["source_sram_sha256"], sram.as_str());
        }

        // Without an answer the export keeps a hash no cartridge has, so
        // that cart-write still refuses.
        fs::create_dir(root.join("elsewhere")).unwrap();
        for lost in ["removed", "../first", "elsewhere"] {
            let lost = receipt(&session("lost", None, Some(lost)));
            assert_eq!(lost["source_sram_sha256"], "rewritten by the game");
            assert!(lost["clock"].as_str().unwrap().contains("is not known"));
        }

        // Another valid save in place of the first session's import, such as
        // a later dump, is not what the progress was made from. Nor is a
        // file that is gone or damaged.
        let mut newer = imported.clone();
        newer[0] ^= 1;
        Game::Yellow.inspect_save(&newer).unwrap();
        for changed in [Some(&newer[..]), Some(&newer[..9]), None] {
            fs::remove_file(&backup).unwrap_or_default();
            if let Some(changed) = changed {
                fs::write(&backup, changed).unwrap();
            }
            for branch in [&old, &older] {
                let receipt = receipt(branch);
                assert_eq!(receipt["source_sram_sha256"], "rewritten by the game");
            }
            // The first session still knows what it imported.
            let receipt = receipt(&first);
            assert_eq!(receipt["source_sram_sha256"], sram.as_str());
            let clock = receipt["clock"].as_str().unwrap();
            assert!(clock.contains("missing or changed"), "{clock}");
        }

        let new_game = session("new-game", None, None);
        assert!(receipt(&new_game)["source_sram_sha256"].is_null());
        let branch = receipt(&session("new-branch", None, Some("new-game")));
        assert_eq!(branch["source_sram_sha256"], "rewritten by the game");
        assert!(branch["clock"].as_str().unwrap().starts_with("No imported"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn every_clock_note_is_short_and_a_branch_names_no_file_it_lacks() {
        let save = game::make_valid_yellow_save();
        let import = || Ok(Some(Game::Yellow.inspect_save(&save).unwrap()));
        let gb = game::SAVE_SIZE as u64;
        let gba = game::MAX_SAVE_SIZE as u64;
        let lengths = [
            None,
            Some(gb),
            Some(gb + game::RTC_FOOTER_SIZE as u64),
            Some(gba),
            Some(gba + game::GBA_RTC_FOOTER_SIZE as u64),
            Some(1),
        ];
        let mut notes = std::collections::BTreeSet::new();
        for file in lengths {
            for import in [import(), Ok(None), Err("not known".into())] {
                for branch in [false, true] {
                    let note = clock_note(&import, branch, file);
                    assert!(note.chars().count() <= 110, "{note}");
                    assert!(!(branch && note.contains("source.sav")), "{note}");
                    notes.insert(note);
                }
            }
        }
        assert_eq!(notes.len(), 9);
    }

    /// An imported session, and a checkpoint in it whose SRAM the game has
    /// rewritten in its scratch memory.
    #[cfg(unix)]
    fn searched_session(root: &Path) -> (PathBuf, String, String) {
        let rom = root.join("rom.gb");
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        let import = crystal_save(&[(155, [0x12, 0x34])]);
        let source = root.join("import.sav");
        fs::write(&source, &import).unwrap();
        let parent = prepare(&rom, Some(&source), &root.join("sessions")).unwrap();
        let session = Session::open(&parent).unwrap();
        let platform = game::platform::Platform::GameBoy;
        let mut state = vec![7; platform.state_bytes()];
        state[..4].copy_from_slice(&platform.state_magic().to_le_bytes());
        state[8] = 0x80;
        let mut sram = import.clone();
        sram[0] ^= 1;
        let checkpoint = session
            .checkpoint("engine", 1, "base", &state, &sram)
            .unwrap();
        (parent, checkpoint, game::sha256(&import))
    }

    #[cfg(unix)]
    fn unique_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-{label}-{}",
            store::unique_name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    #[cfg(unix)]
    #[test]
    fn a_branch_records_the_import_and_outlives_its_parent() {
        let root = unique_root("records");
        let (parent, checkpoint, import) = searched_session(&root);
        let sessions = root.join("sessions");
        // What an earlier build must read keeps the schema it knows.
        assert_eq!(manifest_at(&parent).unwrap().schema_version, 3);
        let (first, copy) = branch(&parent, &checkpoint, &sessions).unwrap();
        let (second, _) = branch(&first, &copy, &sessions).unwrap();
        fs::remove_dir_all(&parent).unwrap();
        for directory in [&first, &second] {
            let manifest = manifest_at(directory).unwrap();
            assert_eq!(manifest.schema_version, 4);
            // Only fields schema 3 has, so that an earlier build gets as far
            // as the number and says that it does not support it.
            let text = fs::read_to_string(directory.join("session.json")).unwrap();
            assert!(!text.contains("\"import\""), "{text}");
            let session = Session::open(directory).unwrap();
            let save = session
                .export(&crystal_save(&[(155, [0x12, 0x34])]))
                .unwrap();
            let receipt: serde_json::Value =
                game::read_json(&save.with_file_name("receipt.json"), 1 << 20, "receipt").unwrap();
            assert_eq!(receipt["source_sram_sha256"], import.as_str());
            // It is not listed as the save the branch started from.
            assert!(library::session(directory).imported.is_none());
        }
        // Schema 3 never had both, so one that does is not trusted.
        let mut manifest = manifest_at(&first).unwrap();
        manifest.schema_version = 3;
        fs::write(
            first.join("session.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(Session::open(&first).is_err());
        // A line that began as a new game records nothing.
        let new_game = prepare(&root.join("rom.gb"), None, &sessions).unwrap();
        assert_eq!(manifest_at(&new_game).unwrap().schema_version, 3);
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_disk_that_fills_up_leaves_no_half_made_session() {
        let root = unique_root("full");
        let (parent, checkpoint, _) = searched_session(&root);
        let sessions = root.join("sessions");
        let held = || {
            let names = fs::read_dir(&sessions).unwrap();
            let mut names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            names
        };
        let before = held();
        for file in ["game.gb", "working.sav", "state.bin"] {
            durable::record::refuse(Some(file));
            let error = branch(&parent, &checkpoint, &sessions).unwrap_err();
            assert_eq!(held(), before, "{file}: {error}");
            if file != "state.bin" {
                prepare(&root.join("rom.gb"), None, &sessions).unwrap_err();
                assert_eq!(held(), before, "{file}");
            }
        }
        durable::record::refuse(None);
        assert!(parent.join("source.sav").is_file());
        branch(&parent, &checkpoint, &sessions).unwrap();
        assert_eq!(held().len(), 2);
        fs::remove_dir_all(&root).unwrap();
    }

    /// A session that could not be made leaves nothing that no list shows.
    #[test]
    fn a_failed_prepare_or_branch_removes_only_its_own_folder() {
        let root = std::env::temp_dir().join(format!(
            "pokebrute-unfinished-{}-{}",
            std::process::id(),
            store::unique_name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let rom = root.join("rom.gb");
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        let sessions = root.join("sessions");
        let folders = || fs::read_dir(&sessions).unwrap().count();

        let kept = prepare(&rom, None, &sessions).unwrap();
        let session = Session::open(&kept).unwrap();
        let platform = game::platform::Platform::GameBoy;
        let mut state = vec![7; platform.state_bytes()];
        state[..4].copy_from_slice(&platform.state_magic().to_le_bytes());
        state[8] = 0x80;
        let checkpoint = session
            .checkpoint("engine", 1, "base", &state, &session.save)
            .unwrap();
        drop(session);
        branch(&kept, &checkpoint, &sessions).unwrap();
        assert_eq!(folders(), 2);
        // The guard both use: a folder that did not get its manifest goes,
        // and a session stays.
        let unfinished = sessions.join("crystal-unfinished");
        fs::create_dir(&unfinished).unwrap();
        fs::write(unfinished.join("game.gb"), b"half").unwrap();
        drop(Unfinished(&unfinished));
        drop(Unfinished(&kept));
        assert_eq!(folders(), 2);
        assert!(kept.join("session.json").is_file());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_damaged_or_closed_session_file_is_named() {
        let directory =
            std::env::temp_dir().join(format!("pokebrute-named-{}", store::unique_name().unwrap()));
        fs::create_dir(&directory).unwrap();
        fs::write(directory.join("session.json"), b"{").unwrap();
        let said = Session::open(&directory).err().unwrap().to_string();
        assert!(said.contains("session.json") && said.contains("EOF"));
        let taken = directory.join("taken");
        durable::create_dir(&taken).unwrap();
        for said in [
            durable::create_dir(&taken).unwrap_err().to_string(),
            write_new(&taken, b"").unwrap_err().to_string(),
        ] {
            assert!(said.contains(&taken.display().to_string()), "{said}");
            assert!(!said.contains("os error"), "{said}");
        }
        fs::remove_dir_all(&directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn opening_and_claiming_survive_concurrent_process_spawns() {
        use std::{
            process::Command,
            sync::{
                Arc,
                atomic::{AtomicBool, AtomicUsize, Ordering},
            },
        };

        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!(
            "pokebrute-lock-spawn-{}-{}",
            std::process::id(),
            store::unique_name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let _scratch = Scratch(root.clone());
        let rom = root.join("rom.gb");
        let save = root.join("save.sav");
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, crystal_save(&[])).unwrap();
        let dir = prepare(&rom, Some(&save), &root.join("sessions")).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let spawned = Arc::new(AtomicUsize::new(0));
        let stop_child = Arc::clone(&stop);
        let spawned_child = Arc::clone(&spawned);
        let spawner = thread::spawn(move || {
            while !stop_child.load(Ordering::Relaxed) {
                let status = Command::new("true").status().unwrap();
                assert!(status.success());
                spawned_child.fetch_add(1, Ordering::Relaxed);
            }
        });

        let mut cycles = 0usize;
        while (cycles < 500 || spawned.load(Ordering::Relaxed) < 500) && cycles < 5_000 {
            drop(Session::open(&dir).unwrap());
            drop(super::claim(&dir).unwrap());
            cycles += 1;
        }
        stop.store(true, Ordering::Relaxed);
        spawner.join().unwrap();
        assert!(spawned.load(Ordering::Relaxed) >= 500);
    }

    #[test]
    fn lock_retries_brief_holder_and_refuses_active_owner() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root = std::env::temp_dir().join(format!(
            "pokebrute-lock-retry-{}-{}",
            std::process::id(),
            store::unique_name().unwrap()
        ));
        fs::create_dir(&root).unwrap();
        let _scratch = Scratch(root.clone());
        let rom = root.join("rom.gb");
        let save = root.join("save.sav");
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, crystal_save(&[])).unwrap();
        let dir = prepare(&rom, Some(&save), &root.join("sessions")).unwrap();

        // Held Session refuses both open and claim.
        let held = Session::open(&dir).unwrap();
        let err = Session::open(&dir).err().unwrap();
        assert!(
            err.to_string()
                .contains("Session is already owned by another worker"),
            "{err}"
        );
        let err = super::claim(&dir).err().unwrap();
        assert!(err.is::<InUse>(), "{err}");
        drop(held);

        // Held Claimed refuses both open and claim.
        let claimed = super::claim(&dir).unwrap();
        let err = Session::open(&dir).err().unwrap();
        assert!(
            err.to_string()
                .contains("Session is already owned by another worker"),
            "{err}"
        );
        let err = super::claim(&dir).err().unwrap();
        assert!(err.is::<InUse>(), "{err}");
        drop(claimed);

        // Hold the lock until the waiter actually observes WouldBlock, then
        // wake the releaser via channel (no timers, no race in either direction).
        let lock_path = dir.join("writer.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        file.try_lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let releaser = thread::spawn(move || {
            let _ = rx.recv();
            let _ = file.unlock();
            drop(file);
        });
        let (writer_lock, retries) =
            acquire_writer_lock_with_budget(&lock_path, Duration::from_secs(5), |retry| {
                if retry == 1 {
                    tx.send(()).unwrap();
                }
            })
            .unwrap();
        assert!(retries >= 1, "expected at least one WouldBlock retry");
        drop(writer_lock);
        releaser.join().unwrap();

        // Both Session::open and claim succeed immediately once released.
        drop(Session::open(&dir).unwrap());
        drop(super::claim(&dir).unwrap());
    }

    #[test]
    fn adopt_checkpoint_verifies_lineage_rom_engine_hashes_and_save_rollback() {
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root =
            std::env::temp_dir().join(format!("pokebrute-adopt-{}", store::unique_name().unwrap()));
        fs::create_dir(&root).unwrap();
        let _scratch = Scratch(root.clone());

        let rom = root.join("rom.gb");
        let save = root.join("save.sav");
        let initial_save = crystal_save(&[]);
        fs::write(&rom, game::tests::SYNTHETIC_CRYSTAL).unwrap();
        fs::write(&save, &initial_save).unwrap();

        let make_state = |tag: u8| {
            let mut state = vec![tag; game::Platform::GameBoy.state_bytes()];
            state[..4].copy_from_slice(&game::Platform::GameBoy.state_magic().to_le_bytes());
            state[8] = 0x80;
            state
        };

        let parent_dir = prepare(&rom, Some(&save), &root.join("parents")).unwrap();
        let other_dir = prepare(&rom, Some(&save), &root.join("others")).unwrap();
        let parent_cp = {
            let parent = Session::open(&parent_dir).unwrap();
            parent
                .checkpoint(
                    "engine-a",
                    100,
                    "parent start",
                    &make_state(1),
                    &initial_save,
                )
                .unwrap()
        };
        let other_cp = {
            let other = Session::open(&other_dir).unwrap();
            other
                .checkpoint(
                    "engine-a",
                    100,
                    "other start",
                    &make_state(1),
                    &initial_save,
                )
                .unwrap()
        };

        // Valid adoption from a direct child branch.
        let (branch_dir, _seed_cp) =
            branch(&parent_dir, &parent_cp, &root.join("branches")).unwrap();
        let branch_state = make_state(2);
        let branch_save = crystal_save(&[(155, [0x12, 0x34])]);
        let branch_cp = {
            let child = Session::open(&branch_dir).unwrap();
            child
                .checkpoint("engine-a", 500, "piece 1", &branch_state, &branch_save)
                .unwrap()
        };
        let parent = Session::open(&parent_dir).unwrap();
        let adopted_id = parent
            .adopt_checkpoint(&branch_dir, &branch_cp, "engine-a")
            .unwrap();
        let adopted = parent.load_checkpoint(&adopted_id, "engine-a").unwrap();
        assert_eq!(adopted.state, branch_state);
        assert_eq!(adopted.save, branch_save);
        assert_eq!(adopted.receipt.frame, 500);
        assert_eq!(adopted.receipt.label, "piece 1");
        assert_eq!(adopted.receipt.save_revision, 0);
        assert_eq!(
            adopted
                .receipt
                .origin
                .as_ref()
                .map(|o| o.checkpoint.as_str()),
            Some(branch_cp.as_str())
        );

        // Wrong engine build, self-adoption, and unrelated branch are refused.
        assert!(
            parent
                .adopt_checkpoint(&branch_dir, &branch_cp, "engine-b")
                .is_err()
        );
        assert!(
            parent
                .adopt_checkpoint(&parent_dir, &parent_cp, "engine-a")
                .is_err()
        );
        let (other_branch, other_seed) =
            branch(&other_dir, &other_cp, &root.join("other-branches")).unwrap();
        assert!(
            parent
                .adopt_checkpoint(&other_branch, &other_seed, "engine-a")
                .is_err()
        );

        // Branch checkpoint created after an in-game save inside the branch is refused.
        let (saved_branch_dir, _) =
            branch(&parent_dir, &parent_cp, &root.join("saved-branches")).unwrap();
        let saved_branch_cp = {
            let mut child = Session::open(&saved_branch_dir).unwrap();
            let saved = crystal_save(&[(155, [0x56, 0x78])]);
            child.persist(&saved).unwrap();
            child
                .checkpoint("engine-a", 600, "after save", &make_state(3), &saved)
                .unwrap()
        };
        assert!(
            parent
                .adopt_checkpoint(&saved_branch_dir, &saved_branch_cp, "engine-a")
                .is_err()
        );

        // Tampered branch state is refused.
        let (bad_branch, _) = branch(&parent_dir, &parent_cp, &root.join("bad-branches")).unwrap();
        let bad_cp = {
            let child = Session::open(&bad_branch).unwrap();
            child
                .checkpoint("engine-a", 700, "tampered", &make_state(4), &initial_save)
                .unwrap()
        };
        let state_file = bad_branch
            .join("checkpoints")
            .join(&bad_cp)
            .join("state.bin");
        let mut bytes = fs::read(&state_file).unwrap();
        bytes[100] ^= 1;
        fs::write(&state_file, bytes).unwrap();
        assert!(
            parent
                .adopt_checkpoint(&bad_branch, &bad_cp, "engine-a")
                .is_err()
        );

        // Once the parent session persists a newer save, adopting an older
        // branch checkpoint that would roll it back is refused.
        drop(parent);
        let mut parent = Session::open(&parent_dir).unwrap();
        let newer = crystal_save(&[(155, [0x99, 0x99])]);
        parent.persist(&newer).unwrap();
        assert!(
            parent
                .adopt_checkpoint(&branch_dir, &branch_cp, "engine-a")
                .is_err()
        );
    }
}
