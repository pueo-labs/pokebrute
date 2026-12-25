use crate::{
    Result,
    game::{self, Game, SaveSummary},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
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

pub const SCHEMA_VERSION: u32 = 3;
/// Export receipt. Schema 1 named the session and the save summary.
/// Schema 2 also names the game, the cartridge length, and clock handling.
/// Schema 3 also names the SRAM the session started from.
const EXPORT_RECEIPT_SCHEMA: u32 = 3;

/// What happened to an emulator clock footer. The cartridge file is SRAM only.
fn clock_note(directory: &Path) -> Result<&'static str> {
    let path = directory.join("source.sav");
    if !path.is_file() {
        return Ok("No imported save. There is no clock footer on this export.");
    }
    let len = fs::metadata(&path)?.len();
    const GB: u64 = game::SAVE_SIZE as u64;
    const GB_CLOCK: u64 = GB + game::RTC_FOOTER_SIZE as u64;
    const GBA: u64 = game::MAX_SAVE_SIZE as u64;
    const GBA_CLOCK: u64 = GBA + game::GBA_RTC_FOOTER_SIZE as u64;
    match len {
        GB => {
            Ok("The imported save had no clock footer. This file is the 32768-byte cartridge SRAM.")
        }
        GB_CLOCK => Ok(
            "The imported save had a 48-byte clock footer. That footer stays on source.sav and is not in this file.",
        ),
        GBA => Ok(
            "The imported save had no clock footer. This file is the 131072-byte cartridge flash.",
        ),
        GBA_CLOCK => Ok(
            "The imported save had a 16-byte clock footer. That footer stays on source.sav and is not in this file.",
        ),
        _ => Err(
            "Imported save length is not that of a cartridge save with or without a clock footer"
                .into(),
        ),
    }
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
    write_new(&directory.join("game.gb"), &rom)?;
    if let Some(source) = &source {
        write_new(&directory.join("source.sav"), source)?;
    }
    write_new(&directory.join("working.sav"), &save)?;
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        session_id: id,
        game_id: game.id().into(),
        rom_sha256: game.rom_sha256().into(),
        source_save: summary,
        parent: None,
    };
    // An interrupted import is not a usable session.
    publish_manifest(&directory, &manifest)?;
    Ok(fs::canonicalize(directory)?)
}

/// Create a new session whose starting point is a verified checkpoint of an
/// existing session. The parent is only read; its writer may keep running.
/// Returns the new session directory and its copy of the checkpoint.
pub fn branch(parent: &Path, checkpoint_id: &str, root: &Path) -> Result<(PathBuf, String)> {
    let parent = fs::canonicalize(parent)?;
    let parent_manifest: Manifest = serde_json::from_slice(&game::read_bounded(
        &parent.join("session.json"),
        16384,
        "session manifest",
    )?)?;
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
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        session_id: id,
        game_id: game.id().into(),
        rom_sha256: game.rom_sha256().into(),
        source_save: None,
        parent: Some(Parent {
            session_id: parent_manifest.session_id,
            checkpoint: checkpoint_id.into(),
            save_sha256: source.receipt.save_sha256,
        }),
    };
    // An interrupted branch is not a usable session.
    publish_manifest(&directory, &manifest)?;
    Ok((fs::canonicalize(directory)?, copy))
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
        schema_version: SCHEMA_VERSION,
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
const FOLDERS: [&str; 9] = [
    "checkpoints",
    "exports",
    "finds",
    "hunts",
    "keeps",
    "ledger",
    "proofs",
    "revisions",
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

/// A branch no worker can open: its writer lock is held here.
struct Claimed {
    folder: PathBuf,
    lock: File,
}

/// Take a branch's writer lock before anything in it is looked at. A worker
/// that is still there has it.
fn claim(folder: &Path) -> Result<Claimed> {
    no_links(folder)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join("writer.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(Claimed {
            folder: folder.into(),
            lock,
        }),
        Err(TryLockError::WouldBlock) => Err(InUse.into()),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

impl Claimed {
    /// An export, a keep, or a proof may be the only copy of a result. A
    /// branch with one stays until someone removes it.
    fn nothing_kept(&self) -> Result<()> {
        for (folder, what) in [
            ("exports", "an export"),
            ("keeps", "a keep"),
            ("proofs", "a proof"),
        ] {
            self.nothing_in(folder, what)?;
        }
        Ok(())
    }

    fn nothing_in(&self, folder: &str, what: &str) -> Result<()> {
        let held = match fs::read_dir(self.folder.join(folder)) {
            Ok(mut entries) => entries.next().is_some(),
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
    let parent_manifest: Manifest = serde_json::from_slice(&game::read_bounded(
        &parent_manifest_path,
        16384,
        "session manifest",
    )?)?;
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
    _lock: File,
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

impl Session {
    pub fn open(directory: &Path) -> Result<Self> {
        let directory = require_session(directory)?;
        let manifest: Manifest = serde_json::from_slice(&game::read_bounded(
            &directory.join("session.json"),
            16384,
            "session manifest",
        )?)?;
        // Schema 1 predates new-game sessions and always recorded an import.
        if !(1..=SCHEMA_VERSION).contains(&manifest.schema_version)
            || (manifest.schema_version == 1 && manifest.source_save.is_none())
            || (manifest.schema_version < 3 && manifest.parent.is_some())
            || (manifest.parent.is_some() && manifest.source_save.is_some())
        {
            return Err("Unsupported session schema".into());
        }
        let game = manifest_game(&manifest)?;
        no_links(&directory)?;
        // The manifest is valid. Only then take the writer lock.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("writer.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err("Session is already owned by another worker".into());
            }
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let rom = game::read_bounded(&directory.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
        if Game::identify(&rom)? != game {
            return Err("Session ROM differs from its manifest".into());
        }
        let save = game::read_bounded(&directory.join("working.sav"), game.save_bytes(), "save")?;
        match (&manifest.source_save, &manifest.parent) {
            (_, Some(parent)) => {
                if directory.join("source.sav").exists()
                    || game::sha256(&save) != parent.save_sha256
                {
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
                if &game.inspect_save(&save)? != summary {
                    return Err("Session starting save differs from its immutable import".into());
                }
            }
            (None, None) => {
                if directory.join("source.sav").exists() || save != game.blank_save() {
                    return Err("New-game session files differ from blank SRAM".into());
                }
            }
        }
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
        // The SRAM this session started from: its imported save, or for a
        // branch the parent checkpoint's. cart-write compares it with the
        // cartridge, so progress made on hardware since is not replaced
        // unnoticed. None for a new game.
        let source = self.directory.join("source.sav");
        let source_sram_sha256 = if source.is_file() {
            let bytes = game::read_bounded(&source, game::MAX_IMPORTED_SAVE, "source save")?;
            Some(game::sha256(game::cartridge_sram(&bytes)?))
        } else {
            self.manifest
                .parent
                .as_ref()
                .map(|parent| parent.save_sha256.clone())
        };
        let directory = self.directory.join("exports");
        let receipt = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": EXPORT_RECEIPT_SCHEMA,
            "session_id": self.manifest.session_id,
            "game_id": self.manifest.game_id,
            "rom_sha256": self.manifest.rom_sha256,
            "revision": revision,
            "bytes": save.len(),
            "source_sram_sha256": source_sram_sha256,
            "clock": clock_note(&self.directory)?,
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
            _lock: lock,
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
        let root = session.directory.with_extension("root");
        let own = root.join("own");
        fs::create_dir(&root).unwrap();
        fs::rename(&session.directory, &own).unwrap();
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
        fs::write(
            own.join("session.json"),
            serde_json::to_vec(&session.manifest).unwrap(),
        )
        .unwrap();
        let id = &session.manifest.session_id;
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
        let session = Session::mock(&directory).unwrap();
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

        fs::write(directory.join("source.sav"), vec![0u8; game::SAVE_SIZE]).unwrap();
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
        let blank = game::sha256(&vec![0u8; game::SAVE_SIZE]);
        assert_eq!(plain_receipt["source_sram_sha256"], blank.as_str());

        let mut imported = vec![0u8; game::SAVE_SIZE + game::RTC_FOOTER_SIZE];
        imported[game::SAVE_SIZE] = 0xab;
        fs::write(directory.join("source.sav"), &imported).unwrap();
        let again = session.export(&save).unwrap();
        let labeled: serde_json::Value = serde_json::from_slice(
            &fs::read(again.parent().unwrap().join("receipt.json")).unwrap(),
        )
        .unwrap();
        // The clock footer is not part of the SRAM the cartridge compares.
        assert_eq!(labeled["source_sram_sha256"], blank.as_str());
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
}
