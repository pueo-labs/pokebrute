use super::durable::{self, sync_directory, write_new};
use crate::{
    Result,
    game::{self, Game, gen3},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub schema_version: u32,
    pub sequence: u64,
    pub parent: Option<u64>,
    pub session_id: String,
    pub rom_sha256: String,
    pub save_sha256: String,
}

/// One entry in the revision store that open passed over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// Its name under `revisions/`.
    pub entry: String,
    pub reason: String,
}

pub(super) const UNFINISHED: &str = "unfinished publication";

/// The owning Session must hold its writer lock for this store's entire lifetime.
pub(super) struct Store {
    root: PathBuf,
    session_id: String,
    game: Game,
    head: Option<Revision>,
    next: u64,
    save: Vec<u8>,
    skipped: Vec<Skipped>,
    recovery: Option<String>,
    /// Set while play goes on from an older revision than the head.
    gone_back: Option<GoneBack>,
}

/// Play that continues an older revision, at the player's explicit request.
/// Until the game itself saves there is nothing to publish: the older save
/// alone must never become the newest one.
struct GoneBack {
    /// The revision played from; 0 is the starting save.
    revision: u64,
    save: Vec<u8>,
}

impl Store {
    pub(super) fn open(
        root: PathBuf,
        session_id: &str,
        game: Game,
        baseline: Vec<u8>,
    ) -> Result<Self> {
        // Session::open validates the baseline for its kind: an import matches its
        // summary, a new game is blank SRAM, and a branch matches its lineage hash.
        // Only checksum-valid saves are ever published as revisions.
        if !root.is_dir() {
            durable::create_dir(&root)?;
        }
        // A process killed between a rename and its flush leaves an entry that
        // is here to read but not yet durable. Play continues from what is read
        // here, so it is made durable first, along with the store's own name.
        sync_directory(&root)?;
        durable::sync_parent(&root)?;
        let (entries, unfinished) = scan(&root, fs::read_dir(&root))?;
        let skipped = unfinished
            .into_iter()
            .map(|entry| Skipped {
                entry,
                reason: UNFINISHED.into(),
            })
            .collect();
        let next = entries.last_key_value().map_or(Ok(1), |(sequence, _)| {
            sequence.checked_add(1).ok_or("Save revision limit reached")
        })?;
        let mut store = Self {
            root,
            session_id: session_id.to_owned(),
            game,
            head: None,
            next,
            save: baseline,
            skipped,
            recovery: None,
            gone_back: None,
        };
        for (sequence, path) in entries.iter().rev() {
            match read_revision(path, session_id, game, *sequence) {
                Ok((revision, bytes)) => {
                    store.head = Some(revision);
                    store.save = bytes;
                    break;
                }
                Err(error) => store.skipped.push(Skipped {
                    entry: format!("revision-{sequence:020}"),
                    reason: error.to_string(),
                }),
            }
        }
        store.notice();
        Ok(store)
    }

    /// Set the recovery notice from the entries still to be acknowledged.
    fn notice(&mut self) {
        let interrupted = self
            .skipped
            .iter()
            .filter(|skipped| skipped.reason == UNFINISHED)
            .count();
        let rejected = self.skipped.len() - interrupted;
        self.recovery = (!self.skipped.is_empty()).then(|| {
            format!(
                "Recovered revision {}: {rejected} newer invalid and {interrupted} unfinished publications remain untouched. Review before resuming.",
                self.sequence()
            )
        });
    }

    /// Entries open passed over that nobody has acknowledged on disk.
    pub(super) fn skipped(&self) -> &[Skipped] {
        &self.skipped
    }

    /// Drop entries acknowledged earlier from the notice. Any other entry
    /// still raises it.
    pub(super) fn set_acknowledged(&mut self, entries: &[String]) {
        self.skipped
            .retain(|skipped| !entries.contains(&skipped.entry));
        self.notice();
    }

    pub(super) fn save(&self) -> &[u8] {
        &self.save
    }

    /// Whether the newest revision holds progress that `save`, captured at
    /// revision `revision`, does not.
    pub(super) fn moved_past(&self, save: &[u8], revision: u64) -> bool {
        self.sequence() > revision && !self.game.same_progress(save, &self.save)
    }

    pub(super) fn unpublished(&self, save: &[u8]) -> bool {
        !self.game.same_save_block(save, self.played_from())
    }

    /// The save play goes on from: the head's, unless it went back.
    fn played_from(&self) -> &[u8] {
        self.gone_back
            .as_ref()
            .map_or(&self.save, |back| &back.save)
    }

    /// The revision play goes on from.
    pub(super) fn played_revision(&self) -> u64 {
        self.gone_back
            .as_ref()
            .map_or(self.sequence(), |back| back.revision)
    }

    /// Whether play went back and the game has not saved since.
    pub(super) fn gone_back(&self) -> bool {
        self.gone_back.is_some()
    }

    /// Go on from `revision`, whose save `save` is, instead of from the head.
    /// No revision is touched. The next in-game save is published after the
    /// head and names `revision` as its parent.
    pub(super) fn go_back(&mut self, revision: u64, save: &[u8]) -> Result<()> {
        if revision > self.sequence() {
            return Err("The checkpoint names a revision this session does not have".into());
        }
        // Revision 0 has no receipt to compare with; its checkpoint was
        // checked against its own.
        if revision > 0 && !self.game.same_save_block(save, &self.revision(revision)?.1) {
            return Err(format!(
                "The checkpoint's save is not revision {revision}, so what it continues is not known"
            )
            .into());
        }
        self.gone_back = Some(GoneBack {
            revision,
            save: save.to_vec(),
        });
        Ok(())
    }

    pub(super) fn would_publish(&self, save: &[u8]) -> bool {
        self.recovery.is_some()
            || match &self.gone_back {
                Some(_) => self.unpublished(save),
                None => !self.game.same_progress(save, &self.save),
            }
    }

    pub(super) fn sequence(&self) -> u64 {
        self.head.as_ref().map_or(0, |revision| revision.sequence)
    }

    pub(super) fn recovery(&self) -> Option<&str> {
        self.recovery.as_deref()
    }

    pub(super) fn acknowledge_recovery(&mut self) {
        self.recovery = None;
    }

    /// One published revision, validated the same way as on open.
    pub(super) fn revision(&self, sequence: u64) -> Result<(Revision, Vec<u8>)> {
        if sequence == 0 {
            return Err("Revision 0 is the session's starting save, not a publication".into());
        }
        read_revision(
            &self.root.join(format!("revision-{sequence:020}")),
            &self.session_id,
            self.game,
            sequence,
        )
    }

    /// Count a revision already on disk under the next number. An earlier
    /// call renamed it into place and then could not flush the directory, so
    /// this store never counted it. It holds the player's save: make it
    /// durable and continue after it. Anything else under that name is not
    /// touched, and publishing there is refused.
    fn catch_up(&mut self) -> Result<()> {
        loop {
            let path = self.root.join(format!("revision-{:020}", self.next));
            let Ok((revision, bytes)) =
                read_revision(&path, &self.session_id, self.game, self.next)
            else {
                return Ok(());
            };
            let next = self
                .next
                .checked_add(1)
                .ok_or("Save revision limit reached")?;
            sync_directory(&path)?;
            sync_directory(&self.root)?;
            self.save = bytes;
            self.head = Some(revision);
            self.next = next;
        }
    }

    pub(super) fn persist(&mut self, bytes: &[u8]) -> Result<u64> {
        if self.recovery.is_some() {
            return Err("Acknowledge recovered progress before writing a new revision".into());
        }
        // After going back only a real in-game save counts.
        if self.gone_back.is_some() && !self.unpublished(bytes) {
            return Ok(self.sequence());
        }
        // Unchanged progress needs no revision: that includes a new game's
        // untouched SRAM and changes only in the game's scratch memory, which
        // Gen 1 rewrites whenever a battle decompresses Pokemon pictures.
        if self.game.same_progress(bytes, &self.save) {
            // After going back the game saved what the head holds, so play
            // goes on from the head.
            self.gone_back = None;
            return Ok(self.sequence());
        }
        // Half a save holds nothing new. The finished one is published.
        if gen3::half_written(self.game, &self.save, bytes) {
            return Ok(self.sequence());
        }
        let summary = self.game.inspect_save(bytes)?;
        self.catch_up()?;
        if self.game.same_progress(bytes, &self.save) {
            return Ok(self.sequence());
        }
        let next = self
            .next
            .checked_add(1)
            .ok_or("Save revision limit reached")?;
        let revision = Revision {
            schema_version: 1,
            sequence: self.next,
            parent: match &self.gone_back {
                Some(back) => Some(back.revision).filter(|&revision| revision > 0),
                None => self.head.as_ref().map(|head| head.sequence),
            },
            session_id: self.session_id.clone(),
            rom_sha256: self.game.rom_sha256().into(),
            save_sha256: summary.sha256,
        };
        publish(
            &self.root,
            &format!("revision-{:020}", revision.sequence),
            &[
                ("save.sav", bytes),
                ("receipt.json", &serde_json::to_vec_pretty(&revision)?),
            ],
        )?;
        self.next = next;
        self.save = bytes.to_vec();
        self.head = Some(revision);
        self.gone_back = None;
        Ok(self.sequence())
    }
}

/// Revision directories by sequence, oldest first, and the names of
/// unfinished publications.
pub(super) type Published = (Vec<(u64, PathBuf)>, Vec<String>);

/// The published revision directories under `root`, oldest first, and the
/// names of the unfinished publications beside them. Reads only: a missing
/// directory is an empty store, and nothing is created.
pub(super) fn published(root: &Path) -> Result<Published> {
    let listing = match fs::read_dir(root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        listing => listing,
    };
    let (entries, unfinished) = scan(root, listing)?;
    Ok((entries.into_iter().collect(), unfinished))
}

/// Sort a revision store's entries into revisions and unfinished
/// publications. An entry that is neither is refused by its name, because
/// play may not go on beside something that is not understood. A file the
/// desktop left there says nothing about the store and is passed over.
fn scan(
    root: &Path,
    listing: std::io::Result<fs::ReadDir>,
) -> Result<(BTreeMap<u64, PathBuf>, Vec<String>)> {
    let named = |error| game::named(root, error);
    let mut entries = BTreeMap::new();
    let mut unfinished = Vec::new();
    for entry in listing.map_err(named)? {
        let entry = entry.map_err(named)?;
        if is_system_file(&entry) {
            continue;
        }
        let refused = |what: &str| {
            format!(
                "{what} in the revision store: {}. Move it out of the session to open it",
                entry.path().display()
            )
        };
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| refused("A name that is not UTF-8"))?;
        if name.starts_with(".pending-") {
            unfinished.push(name.to_owned());
            continue;
        }
        let sequence = name
            .strip_prefix("revision-")
            .ok_or_else(|| refused("Unrecognized entry"))?;
        let sequence: u64 = sequence
            .parse()
            .map_err(|_| refused("Invalid revision directory name"))?;
        if sequence == 0 || name != format!("revision-{sequence:020}") {
            return Err(refused("Invalid revision directory name").into());
        }
        entries.insert(sequence, entry.path());
    }
    Ok((entries, unfinished))
}

/// A file that macOS or Windows puts into any folder it shows: Finder's
/// `.DS_Store`, the `._` companions macOS writes on other file systems, and
/// Explorer's `Thumbs.db` and `desktop.ini`. No store writes such a name.
pub(super) fn is_system_file(entry: &fs::DirEntry) -> bool {
    let name = entry.file_name();
    let name = name.to_string_lossy();
    let known = name == ".DS_Store"
        || name.starts_with("._")
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini");
    known && entry.file_type().is_ok_and(|kind| kind.is_file())
}

pub(super) fn read_revision(
    path: &Path,
    session_id: &str,
    game: Game,
    sequence: u64,
) -> Result<(Revision, Vec<u8>)> {
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err("Revision must be an owned directory".into());
    }
    for name in ["save.sav", "receipt.json"] {
        if !fs::symlink_metadata(path.join(name))?.file_type().is_file() {
            return Err("Revision files must be regular files".into());
        }
    }
    let revision: Revision =
        game::read_json(&path.join("receipt.json"), 16384, "revision receipt")?;
    if revision.schema_version != 1
        || revision.session_id != session_id
        || revision.rom_sha256 != game.rom_sha256()
        || revision.sequence != sequence
        || revision
            .parent
            .is_some_and(|parent| parent == 0 || parent >= sequence)
    {
        return Err("Revision identity or schema differs from its session".into());
    }
    let bytes = game::read_bounded(&path.join("save.sav"), game.save_bytes(), "revision save")?;
    if game.inspect_save(&bytes)?.sha256 != revision.save_sha256 {
        return Err("Revision fingerprint does not match its receipt".into());
    }
    Ok((revision, bytes))
}

pub(super) fn unique_name() -> Result<String> {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    Ok(format!(
        "{}-{}-{}",
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Whether `name` is what `unique_name` makes: three numbers.
pub(super) fn is_unique(name: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    name.split('-').count() == 3 && name.split('-').all(digits)
}

/// Stage on the same filesystem, flush/read back every file, then publish the
/// complete directory. Never mutate committed directories or clean up evidence.
/// Returns the published directory.
pub(super) fn publish(root: &Path, name: &str, files: &[(&str, &[u8])]) -> Result<PathBuf> {
    durable::create_dir_all(root)?;
    let target = root.join(name);
    match fs::symlink_metadata(&target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        // An earlier call can rename and then fail to sync the directory. The
        // same files under the same name are that publication: finish it.
        // Anything else there is evidence and is never replaced.
        Ok(_) if holds(&target, files) => {
            sync_directory(&target)?;
            sync_directory(root)?;
            return Ok(target);
        }
        Ok(_) => return Err("Save publication target already exists".into()),
    }
    let pending = root.join(format!(".pending-{}", unique_name()?));
    durable::create_dir(&pending)?;
    for (file, bytes) in files {
        write_new(&pending.join(file), bytes)?;
    }
    for (file, bytes) in files {
        if game::read_bounded(&pending.join(file), bytes.len(), "published file")? != *bytes {
            return Err("Save publication readback differs from its input".into());
        }
    }
    sync_directory(&pending)?;
    // The session lock excludes cooperating writers; committed target directories
    // are nonempty, so rename cannot replace a previously published result.
    durable::rename(&pending, &target)?;
    Ok(target)
}

/// Whether `directory` holds exactly these files with exactly these bytes.
fn holds(directory: &Path, files: &[(&str, &[u8])]) -> bool {
    let entries = match fs::read_dir(directory) {
        // An entry that cannot be read is counted, so it is not passed over.
        Ok(entries) => entries
            .filter(|entry| !entry.as_ref().is_ok_and(is_system_file))
            .count(),
        Err(_) => return false,
    };
    entries == files.len()
        && files.iter().all(|(file, bytes)| {
            game::read_bounded(&directory.join(file), bytes.len(), "published file")
                .is_ok_and(|found| found == *bytes)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("pokebrute-save-{}", unique_name().unwrap()));
            fs::create_dir(&path).unwrap();
            Self(fs::canonicalize(path).unwrap())
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            assert_eq!(
                self.0.parent(),
                Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
            );
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    /// A Hall of Fame byte: saved progress outside the main checksum and
    /// outside Gen 1's scratch sprite buffers.
    const PROGRESS: usize = 0x600;

    fn baseline() -> Vec<u8> {
        // Synthetic SRAM only, not commercial game data.
        let mut bytes = vec![0; game::SAVE_SIZE];
        bytes[0x2f2c] = 1;
        bytes[0x2f2d] = 84;
        bytes[0x2f2e] = 255;
        bytes[0x2f34] = 84;
        bytes[0x2f34 + 33] = 5;
        bytes[0x2f34 + 35] = 20;
        bytes[0x3523] = !bytes[0x2598..0x3523]
            .iter()
            .fold(0u8, |sum, value| sum.wrapping_add(*value));
        bytes
    }

    /// A rename followed by a failed directory sync leaves the revision on
    /// disk and the store behind it. The next save must finish it.
    #[test]
    fn a_publication_that_stopped_after_its_rename_is_finished() {
        let scratch = Scratch::new();
        let original = baseline();
        let open = || Store::open(scratch.0.clone(), "test", Game::Yellow, original.clone());
        let mut changed = original.clone();
        changed[PROGRESS] = 7;
        // Another store at the same head stands in for the call that failed.
        let mut behind = open().unwrap();
        assert_eq!(open().unwrap().persist(&changed).unwrap(), 1);
        assert!(behind.would_publish(&changed));
        assert_eq!(behind.persist(&changed).unwrap(), 1);
        assert!(!behind.would_publish(&changed));
        changed[PROGRESS] = 8;
        assert_eq!(behind.persist(&changed).unwrap(), 2);

        // The player saved something else before the next try, which is the
        // usual case: the stopped revision is kept and the new one follows.
        let mut later = open().unwrap();
        changed[PROGRESS] = 10;
        assert_eq!(open().unwrap().persist(&changed).unwrap(), 3);
        changed[PROGRESS] = 11;
        assert_eq!(later.persist(&changed).unwrap(), 4);
        assert_eq!(later.revision(3).unwrap().1[PROGRESS], 10);
        assert_eq!(later.revision(4).unwrap().0.parent, Some(3));
        assert_eq!(open().unwrap().save()[PROGRESS], 11);
        assert!(open().unwrap().recovery().is_none());

        // A name that holds something else stops the publication untouched,
        // and saving works again once it is gone.
        let odd = scratch.0.join("revision-00000000000000000005");
        fs::create_dir(&odd).unwrap();
        fs::write(odd.join("save.sav"), b"not a save").unwrap();
        changed[PROGRESS] = 12;
        assert!(later.persist(&changed).is_err());
        assert_eq!(fs::read(odd.join("save.sav")).unwrap(), b"not a save");
        fs::remove_dir_all(&odd).unwrap();
        assert_eq!(later.persist(&changed).unwrap(), 5);

        // Different bytes under the same name are never adopted or replaced.
        let mut other = original.clone();
        other[PROGRESS] = 9;
        let kept = fs::read(scratch.0.join("revision-00000000000000000001/save.sav")).unwrap();
        let files: [(&str, &[u8]); 1] = [("save.sav", &other)];
        assert!(publish(&scratch.0, "revision-00000000000000000001", &files).is_err());
        assert_eq!(
            fs::read(scratch.0.join("revision-00000000000000000001/save.sav")).unwrap(),
            kept
        );
    }

    #[test]
    fn scratch_memory_changes_publish_no_revision() {
        let scratch = Scratch::new();
        let original = baseline();
        let mut store =
            Store::open(scratch.0.clone(), "test", Game::Yellow, original.clone()).unwrap();
        // A battle rewrites the sprite buffers at the start of bank 0.
        let mut pictures = original.clone();
        pictures[0x10..0x498].fill(0x5a);
        assert_eq!(store.persist(&pictures).unwrap(), 0);
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
        let mut progress = pictures.clone();
        progress[PROGRESS] = 7;
        assert_eq!(store.persist(&progress).unwrap(), 1);
        assert!(!Game::Yellow.same_progress(&original, &progress));
        assert!(Game::Crystal.same_progress(&original, &pictures));
    }

    #[test]
    fn reopen_preserves_latest_revision_and_rejects_invalid_updates() {
        let scratch = Scratch::new();
        let original = baseline();
        let mut store =
            Store::open(scratch.0.clone(), "test", Game::Yellow, original.clone()).unwrap();
        let mut changed = original.clone();
        changed[PROGRESS] = 42;
        assert_eq!(store.persist(&changed).unwrap(), 1);
        assert_eq!(store.persist(&changed).unwrap(), 1);
        let mut broken = changed.clone();
        broken[0x2600] ^= 1;
        assert!(store.persist(&broken).is_err());
        drop(store);
        let reopened = Store::open(scratch.0.clone(), "test", Game::Yellow, original).unwrap();
        assert_eq!(reopened.save(), changed);
        assert_eq!(reopened.sequence(), 1);
        assert!(reopened.recovery().is_none());
    }

    #[test]
    fn corrupt_latest_and_interrupted_writes_preserve_previous_revision() {
        let scratch = Scratch::new();
        let original = baseline();
        let mut store =
            Store::open(scratch.0.clone(), "test", Game::Yellow, original.clone()).unwrap();
        let mut first = original.clone();
        first[PROGRESS] = 1;
        store.persist(&first).unwrap();
        let mut second = first.clone();
        second[PROGRESS] = 2;
        store.persist(&second).unwrap();
        drop(store);
        let latest = scratch.0.join("revision-00000000000000000002/save.sav");
        // Still checksum-valid: the stored SHA must catch corruption outside it.
        second[0] = 99;
        fs::write(&latest, &second).unwrap();
        let unfinished = scratch.0.join(".pending-interrupted");
        fs::create_dir(&unfinished).unwrap();
        fs::write(unfinished.join("save.sav"), b"partial").unwrap();
        let mut recovered = Store::open(scratch.0.clone(), "test", Game::Yellow, original).unwrap();
        assert_eq!(recovered.save(), first);
        assert!(recovered.recovery().is_some());
        assert!(recovered.persist(&first).is_err());
        recovered.acknowledge_recovery();
        first[PROGRESS] = 3;
        assert_eq!(recovered.persist(&first).unwrap(), 3);
        assert_eq!(fs::read(latest).unwrap(), second);
        assert_eq!(fs::read(unfinished.join("save.sav")).unwrap(), b"partial");
    }

    #[test]
    fn foreign_identity_and_existing_exports_cannot_replace_good_data() {
        let scratch = Scratch::new();
        let original = baseline();
        let mut store =
            Store::open(scratch.0.clone(), "first", Game::Yellow, original.clone()).unwrap();
        let mut changed = original.clone();
        changed[PROGRESS] = 1;
        store.persist(&changed).unwrap();
        let foreign =
            Store::open(scratch.0.clone(), "second", Game::Yellow, original.clone()).unwrap();
        assert_eq!(foreign.save(), original);
        assert!(foreign.recovery().is_some());
        let files = |save| [("save.sav", save), ("receipt.json", &b"{}"[..])];
        let path = publish(&scratch.0, "export", &files(&original)).unwrap();
        assert!(publish(&scratch.0, "export", &files(&changed)).is_err());
        assert_eq!(fs::read(path.join("save.sav")).unwrap(), original);
    }

    #[test]
    fn files_the_desktop_leaves_are_passed_over_and_nothing_else_is() {
        let scratch = Scratch::new();
        let open = || Store::open(scratch.0.clone(), "test", Game::Yellow, baseline());
        let mut store = open().unwrap();
        let mut save = baseline();
        save[PROGRESS] ^= 1;
        assert_eq!(store.persist(&save).unwrap(), 1);
        drop(store);
        let folder = scratch.0.join(format!("revision-{:020}", 1));
        for name in [".DS_Store", "._revision-1", "Thumbs.db", "Desktop.ini"] {
            fs::write(scratch.0.join(name), b"desktop").unwrap();
            fs::write(folder.join(name), b"desktop").unwrap();
        }
        let store = open().unwrap();
        assert_eq!((store.sequence(), store.recovery()), (1, None));
        assert_eq!(published(&scratch.0).unwrap().0.len(), 1);
        // The revision itself still reads as what was published.
        let receipt = fs::read(folder.join("receipt.json")).unwrap();
        assert!(holds(
            &folder,
            &[("save.sav", &save), ("receipt.json", &receipt)]
        ));
        drop(store);

        // Anything else is refused by name, also under a known file's name
        // when it is a folder.
        for name in ["notes.txt", ".DS_Store2", "revision-1", "revision-x"] {
            fs::write(scratch.0.join(name), b"?").unwrap();
            let refused = published(&scratch.0).unwrap_err().to_string();
            assert!(refused.contains(name), "{refused}");
            assert!(open().err().unwrap().to_string().contains(name));
            fs::remove_file(scratch.0.join(name)).unwrap();
        }
        fs::remove_file(scratch.0.join("Thumbs.db")).unwrap();
        fs::create_dir(scratch.0.join("Thumbs.db")).unwrap();
        assert!(published(&scratch.0).is_err());
    }
}
