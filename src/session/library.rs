//! A read-only view of the sessions under one directory.
//!
//! This reads `session.json`, the session's ROM, and its published
//! revisions. It takes no writer lock, creates no file, and changes
//! nothing, so it is safe beside a running session: a revision directory
//! appears by one rename and is never rewritten. Counts come only from a
//! revision whose receipt and fingerprint agree, on a ROM identified by its
//! hash. Each session is counted on its own; collections are not merged
//! across sessions.

use super::{
    Manifest, SCHEMA_VERSION as SESSION_SCHEMA, Skipped, acknowledged, manifest_game, store,
};
use crate::{
    Result,
    game::{
        self, Game,
        collection::{Collection, Held, Place},
    },
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RevisionView {
    pub sequence: u64,
    /// When the receipt file was last written, in seconds since 1970. This
    /// is the file's own time, so a copied session shows the copy's time.
    pub written_unix: Option<u64>,
    pub save_sha256: Option<String>,
    pub player: Option<String>,
    pub location: Option<String>,
    pub party: Vec<Held>,
    /// The party of a Gen 3 save. What else such a save holds is not counted
    /// yet, so the session then has no `dex`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gen3_party: Option<Vec<game::gen3::Gen3Member>>,
    /// The other slot of a Gen 3 save is damaged, so this may be an older
    /// save than the last one the game wrote.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub damaged_slot: bool,
    /// Why this revision was not read. Its contents are then not counted.
    pub problem: Option<String>,
}

impl RevisionView {
    fn unread(sequence: u64, written_unix: Option<u64>) -> Self {
        Self {
            sequence,
            written_unix,
            save_sha256: None,
            player: None,
            location: None,
            party: Vec::new(),
            gen3_party: None,
            damaged_slot: false,
            problem: None,
        }
    }

    /// Read what `save` holds, as far as this game's saves are read.
    fn holds_save(&mut self, game: Game, save: &[u8]) {
        let read = if game.gen3() {
            self.damaged_slot = game::gen3::damaged_slot(game, save);
            game.inspect_save(save)
                .map(|summary| self.gen3_party = summary.gen3_party)
        } else {
            game.collection(save)
                .map(|collection| self.holds(&collection))
        };
        if let Err(error) = read {
            self.problem = Some(error.to_string());
        }
    }

    fn holds(&mut self, collection: &Collection) {
        self.player.clone_from(&collection.player);
        self.location.clone_from(&collection.location);
        self.party = collection
            .held
            .iter()
            .filter(|held| held.place == Place::Party)
            .cloned()
            .collect();
    }
}

/// What one session holds at its newest readable revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dex {
    /// The revision every number here came from.
    pub revision: u64,
    pub species_total: u16,
    /// Pokedex numbers of the species in the party and the read boxes.
    pub held: Vec<u8>,
    /// Species held as a shiny. Empty with `shiny_read` false means
    /// unknown, not none.
    pub shiny: Vec<u8>,
    /// Whether shininess was read for what is held. False in a game
    /// without shiny Pokemon, and false when nothing is held.
    pub shiny_read: bool,
    /// Species the game's own Pokedex marks as owned.
    pub owned: Vec<u8>,
    pub eggs: u32,
    /// Boxes that were not read. With any, a species missing from `held`
    /// is unknown, not absent.
    pub boxes_unread: Vec<u8>,
    /// False when a box was not read. Then `held` and `shiny` cover only
    /// the boxes that were.
    pub complete: bool,
    /// Party members whose species index has no Pokedex entry. They are
    /// listed in the party and counted in no species list.
    pub unnamed: u32,
    /// Revisions newer than `revision` that could not be read. With any,
    /// these numbers are older than the session's newest save.
    pub newer_unread: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionView {
    pub directory: String,
    pub session_id: Option<String>,
    pub game_id: Option<String>,
    pub game: Option<String>,
    /// What the identified build supports. Empty when it is not identified.
    pub capabilities: Vec<game::Capability>,
    /// The session this one branched from, if any.
    pub parent_session_id: Option<String>,
    /// Why this session is not counted. Its revisions are then not listed.
    pub problem: Option<String>,
    /// Publications that were started and never finished.
    pub unfinished: u32,
    /// When the session was created, in seconds since 1970, by the file time
    /// of its manifest.
    pub created_unix: Option<u64>,
    /// The save the session was created from, as revision 0. None for a new
    /// game or a branch. It is shown, and never counted in `dex`.
    pub imported: Option<RevisionView>,
    /// What opening this session would pass over and nobody has accepted
    /// yet. With any, it opens paused at the newest revision that reads.
    pub recovery: Vec<Skipped>,
    /// Oldest first.
    pub revisions: Vec<RevisionView>,
    pub dex: Option<Dex>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Library {
    pub schema_version: u32,
    pub root: String,
    pub sessions: Vec<SessionView>,
}

fn dex(sequence: u64, collection: &Collection) -> Dex {
    let named = || collection.held.iter().filter(|held| held.dex != 0);
    let held: BTreeSet<u8> = named().map(|held| held.dex).collect();
    let shiny: BTreeSet<u8> = named()
        .filter(|held| held.shiny == Some(true))
        .map(|held| held.dex)
        .collect();
    Dex {
        revision: sequence,
        species_total: collection.species_total,
        held: held.into_iter().collect(),
        shiny: shiny.into_iter().collect(),
        shiny_read: !collection.held.is_empty()
            && collection.held.iter().all(|held| held.shiny.is_some()),
        owned: collection.owned.clone(),
        eggs: collection.eggs,
        boxes_unread: collection.boxes_unread.clone(),
        complete: collection.complete(),
        unnamed: (collection.held.len() - named().count()) as u32,
        newer_unread: 0,
    }
}

/// A file's modification time, in seconds since 1970.
fn written(file: &Path) -> Option<u64> {
    let modified = fs::metadata(file).ok()?.modified().ok()?;
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_secs())
}

fn identified(directory: &Path) -> Result<(Manifest, Game)> {
    let manifest = super::manifest_at(directory)?;
    if !(1..=SESSION_SCHEMA).contains(&manifest.schema_version) {
        return Err("Unsupported session schema".into());
    }
    let game = manifest_game(&manifest)?;
    let rom = game::read_bounded(&directory.join("game.gb"), game::MAX_ROM_SIZE, "ROM")?;
    if Game::identify(&rom)? != game {
        return Err("Session ROM differs from its manifest".into());
    }
    Ok((manifest, game))
}

/// One session directory. A session that cannot be identified is returned
/// with its problem and no revisions.
pub fn session(directory: &Path) -> SessionView {
    let mut view = SessionView {
        directory: directory.display().to_string(),
        session_id: None,
        game_id: None,
        game: None,
        capabilities: Vec::new(),
        parent_session_id: None,
        problem: None,
        unfinished: 0,
        created_unix: written(&directory.join("session.json")),
        imported: None,
        recovery: Vec::new(),
        revisions: Vec::new(),
        dex: None,
    };
    match identified(directory) {
        Ok((manifest, game)) => fill(&mut view, directory, &manifest, game),
        Err(error) => view.problem = Some(error.to_string()),
    }
    view
}

/// List the revisions of a session whose manifest and ROM are identified.
fn fill(view: &mut SessionView, directory: &Path, manifest: &Manifest, game: Game) {
    view.session_id = Some(manifest.session_id.clone());
    view.game_id = Some(manifest.game_id.clone());
    view.game = Some(game.name().into());
    view.capabilities = game.capabilities().to_vec();
    view.parent_session_id = manifest
        .parent
        .as_ref()
        .map(|parent| parent.session_id.clone());
    let (entries, unfinished) = match store::published(&directory.join("revisions")) {
        Ok(found) => found,
        Err(error) => {
            view.problem = Some(error.to_string());
            return;
        }
    };
    // `Session::open` refuses a session whose starting files are not whole,
    // so a listing must not show it as one that opens.
    let start = game::read_bounded(&directory.join("working.sav"), game.save_bytes(), "save");
    // A branch names the save its line began with, and starts from another.
    if manifest.source_save.is_some() && manifest.parent.is_none() {
        let mut imported = RevisionView::unread(0, view.created_unix);
        match &start {
            Ok(save) => imported.holds_save(game, save),
            Err(error) => imported.problem = Some(error.to_string()),
        }
        view.imported = Some(imported);
    }
    if let Err(error) = start.and_then(|save| super::check_start(directory, manifest, game, &save))
    {
        view.problem = Some(error.to_string());
    }
    view.unfinished = u32::try_from(unfinished.len()).unwrap_or(u32::MAX);
    view.recovery = unfinished
        .into_iter()
        .map(|entry| Skipped {
            entry,
            reason: store::UNFINISHED.into(),
        })
        .collect();
    // Unreadable revisions after the newest one that reads: open passes over
    // these. One before it changes nothing.
    let mut passed_over = Vec::new();
    for (sequence, path) in entries {
        let mut revision = RevisionView::unread(sequence, written(&path.join("receipt.json")));
        let opened = store::read_revision(&path, &manifest.session_id, game, sequence);
        match &opened {
            Ok(_) => passed_over.clear(),
            Err(error) => passed_over.push(Skipped {
                entry: format!("revision-{sequence:020}"),
                reason: error.to_string(),
            }),
        }
        if game.gen3() {
            match opened {
                Ok((receipt, save)) => {
                    revision.save_sha256 = Some(receipt.save_sha256);
                    revision.holds_save(game, &save);
                }
                Err(error) => revision.problem = Some(error.to_string()),
            }
            view.revisions.push(revision);
            continue;
        }
        let read = opened.and_then(|(receipt, save)| Ok((receipt, game.collection(&save)?)));
        match read {
            Ok((receipt, collection)) => {
                revision.save_sha256 = Some(receipt.save_sha256);
                revision.holds(&collection);
                // Later revisions replace earlier ones: the newest readable
                // revision is what the session holds now.
                view.dex = Some(dex(sequence, &collection));
            }
            Err(error) => {
                revision.problem = Some(error.to_string());
                // An unreadable revision after the counted one means the
                // count is not the newest save.
                if let Some(dex) = &mut view.dex {
                    dex.newer_unread += 1;
                }
            }
        }
        view.revisions.push(revision);
    }
    view.recovery.extend(passed_over);
    let accepted = acknowledged(directory, &manifest.session_id).entries;
    view.recovery
        .retain(|skipped| !accepted.contains(&skipped.entry));
    // The revisions are listed, but a session with a problem is not counted.
    if view.problem.is_some() {
        view.dex = None;
    }
}

/// Every session directory directly under `root`, by name. A directory
/// without `session.json` is not a session and is left out. A `root` that
/// is not a directory is an error: a mistyped path is not an empty library.
pub fn list(root: &Path) -> Result<Library> {
    if !root.is_dir() {
        return Err(format!(
            "No sessions folder at {}; create a session with `pokebrute prepare`",
            root.display()
        )
        .into());
    }
    let mut directories = Vec::new();
    let named = |error| game::named(root, error);
    for entry in fs::read_dir(root).map_err(named)? {
        let path = entry.map_err(named)?.path();
        if path.join("session.json").is_file() {
            directories.push(path);
        }
    }
    directories.sort();
    Ok(Library {
        schema_version: SCHEMA_VERSION,
        root: root.display().to_string(),
        sessions: directories.iter().map(|path| session(path)).collect(),
    })
}

/// "3 minutes ago" for a time in seconds since 1970, or the reason there is
/// no time to show.
pub fn age(written_unix: Option<u64>, now: SystemTime) -> String {
    let Some(written) = written_unix else {
        return "time not recorded".into();
    };
    let Ok(now) = now.duration_since(UNIX_EPOCH) else {
        return "time not recorded".into();
    };
    let seconds = now.as_secs().saturating_sub(written);
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::collection::tests::crystal_save;
    use std::path::PathBuf;

    const SHINY: [u8; 2] = [0x2a, 0xaa];
    const PLAIN: [u8; 2] = [0x11, 0x11];

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!(
            "pokebrute-library-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }

    /// A Crystal session directory with these saves as revisions 1, 2, and
    /// so on. Synthetic: `game.gb` is not a ROM unless `rom` is given, so
    /// the default session is not identified.
    fn session_with(root: &Path, name: &str, saves: &[Vec<u8>]) -> PathBuf {
        let directory = root.join(name);
        fs::create_dir_all(directory.join("revisions")).unwrap();
        let manifest = Manifest {
            schema_version: SESSION_SCHEMA,
            session_id: name.into(),
            game_id: Game::Crystal.id().into(),
            rom_sha256: Game::Crystal.rom_sha256().into(),
            source_save: None,
            parent: None,
        };
        fs::write(
            directory.join("session.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(directory.join("working.sav"), Game::Crystal.blank_save()).unwrap();
        for (index, save) in saves.iter().enumerate() {
            let sequence = index as u64 + 1;
            let receipt = store::Revision {
                schema_version: 1,
                sequence,
                parent: (sequence > 1).then(|| sequence - 1),
                session_id: name.into(),
                rom_sha256: Game::Crystal.rom_sha256().into(),
                save_sha256: game::sha256(save),
            };
            let path = directory.join(format!("revisions/revision-{sequence:020}"));
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("save.sav"), save).unwrap();
            fs::write(
                path.join("receipt.json"),
                serde_json::to_vec(&receipt).unwrap(),
            )
            .unwrap();
        }
        directory
    }

    /// The revisions of a session, read past the ROM check. The ROM hash
    /// cannot be met without the commercial ROM, so this first shows that
    /// `session` refuses the directory and then calls the same `fill` that
    /// `session` calls on an identified one.
    fn read(directory: &Path) -> SessionView {
        let mut view = session(directory);
        assert!(
            view.problem
                .as_deref()
                .is_some_and(|problem| problem.starts_with("Unsupported ROM")),
            "a session without the identified ROM is not counted"
        );
        assert!(view.revisions.is_empty() && view.dex.is_none());
        let manifest: Manifest =
            serde_json::from_slice(&fs::read(directory.join("session.json")).unwrap()).unwrap();
        view.problem = None;
        fill(&mut view, directory, &manifest, Game::Crystal);
        view
    }

    #[test]
    #[cfg(unix)]
    fn a_manifest_that_is_a_link_or_something_else_is_not_quoted() {
        let base = std::env::temp_dir().join(format!("pokebrute-manifest-{}", std::process::id()));
        let directory = base.join("one");
        fs::create_dir_all(&directory).unwrap();
        fs::write(base.join("other"), r#""hidden words""#).unwrap();
        let manifest = directory.join("session.json");
        std::os::unix::fs::symlink(base.join("other"), &manifest).unwrap();
        let problem = session(&directory).problem.unwrap();
        assert!(problem.contains("is a link"), "{problem}");
        let opened = || super::super::Session::open(&directory).err().unwrap();
        assert!(opened().to_string().contains("is a link"));
        fs::remove_file(&manifest).unwrap();
        fs::copy(base.join("other"), &manifest).unwrap();
        let problem = session(&directory).problem.unwrap();
        assert!(problem.contains("line 1") && !problem.contains("hidden"));
        assert!(!opened().to_string().contains("hidden"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_session_whose_rom_is_not_the_identified_build_is_not_counted() {
        let root = scratch("unidentified");
        let directory = session_with(&root.0, "one", &[crystal_save(&[(155, PLAIN)], &[])]);
        // No ROM at all.
        let listed = session(&directory);
        assert!(listed.problem.is_some());
        assert!(listed.dex.is_none() && listed.revisions.is_empty());
        // A file that is not the build the manifest names.
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        let listed = session(&directory);
        assert!(listed.problem.is_some());
        assert!(listed.dex.is_none() && listed.revisions.is_empty());
        assert!(listed.capabilities.is_empty(), "no build, no capabilities");
        // The listing still names the directory, and leaves out others.
        fs::create_dir_all(root.0.join("not-a-session")).unwrap();
        let library = list(&root.0).unwrap();
        assert_eq!(library.sessions.len(), 1);
        assert_eq!(library.schema_version, SCHEMA_VERSION);
        // A folder that is not there, or a file, is not an empty library.
        let missing = list(&root.0.join("missing")).unwrap_err().to_string();
        assert!(missing.starts_with("No sessions folder at"), "{missing}");
        assert!(list(&directory.join("session.json")).is_err());
        assert!(!root.0.join("missing").exists());
    }

    /// The listing must name exactly what open would pass over: accepting it
    /// from the listing compares the two.
    #[test]
    fn a_recovery_is_listed_until_it_is_accepted() {
        let root = scratch("recovery");
        let save = crystal_save(&[(155, PLAIN)], &[]);
        let directory = session_with(&root.0, "one", &[save.clone(), save]);
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        assert!(read(&directory).recovery.is_empty());
        let revisions = directory.join("revisions");
        fs::create_dir(revisions.join(".pending-9")).unwrap();
        // One that does not read, before a good one, changes nothing.
        fs::write(
            revisions.join("revision-00000000000000000001/save.sav"),
            [0],
        )
        .unwrap();
        let entries = |view: &SessionView| -> Vec<String> {
            view.recovery
                .iter()
                .map(|skipped| skipped.entry.clone())
                .collect()
        };
        assert_eq!(entries(&read(&directory)), [".pending-9"]);
        fs::write(
            revisions.join("revision-00000000000000000002/save.sav"),
            [0],
        )
        .unwrap();
        let view = read(&directory);
        let listed = entries(&view);
        assert_eq!(
            listed,
            [
                ".pending-9",
                "revision-00000000000000000001",
                "revision-00000000000000000002"
            ]
        );
        let store = store::Store::open(
            revisions,
            view.session_id.as_deref().unwrap(),
            Game::Crystal,
            game::blank_save(),
        )
        .unwrap();
        let mut opened: Vec<String> = store
            .skipped()
            .iter()
            .map(|skipped| skipped.entry.clone())
            .collect();
        opened.sort();
        assert_eq!(opened, listed);
        fs::write(
            directory.join("recovery-acknowledged.json"),
            serde_json::json!({
                "schema_version": 1,
                "session_id": view.session_id,
                "entries": listed,
            })
            .to_string(),
        )
        .unwrap();
        assert!(read(&directory).recovery.is_empty());
    }

    #[test]
    fn the_dex_comes_from_the_newest_readable_revision_and_names_it() {
        let root = scratch("dex");
        let first = crystal_save(&[(155, PLAIN)], &[(16, PLAIN)]);
        let second = crystal_save(&[(155, PLAIN)], &[(16, SHINY), (16, PLAIN), (19, PLAIN)]);
        let directory = session_with(&root.0, "one", &[first, second.clone()]);
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        let view = read(&directory);
        let named = |name: &str| view.capabilities.iter().find(|entry| entry.name == name);
        assert!(named("shiny hunt").unwrap().available);
        let road = named("co-play").unwrap();
        assert!(road.available && !road.window);
        let dex = view.dex.clone().unwrap();
        assert_eq!(dex.revision, 2);
        assert_eq!(dex.held, vec![16, 19, 155]);
        assert_eq!(dex.shiny, vec![16]);
        assert!(dex.shiny_read && dex.complete);
        assert_eq!((dex.unnamed, dex.newer_unread), (0, 0));
        assert_eq!(dex.owned, vec![155]);
        assert_eq!(view.revisions[1].player.as_deref(), Some("GOLD"));
        assert!(view.revisions[1].written_unix.is_some());

        // A third revision whose save was changed after its receipt was
        // written is not read, and the count stays on revision 2.
        let mut changed = second;
        changed[0x2000 + 0xd10 + 1] = 19;
        let path = directory.join("revisions/revision-00000000000000000003");
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("save.sav"), &changed).unwrap();
        fs::write(
            path.join("receipt.json"),
            serde_json::to_vec(&store::Revision {
                schema_version: 1,
                sequence: 3,
                parent: Some(2),
                session_id: "one".into(),
                rom_sha256: Game::Crystal.rom_sha256().into(),
                save_sha256: "0".repeat(64),
            })
            .unwrap(),
        )
        .unwrap();
        fs::create_dir_all(directory.join("revisions/.pending-x")).unwrap();
        let view = read(&directory);
        let dex = view.dex.unwrap();
        assert_eq!(dex.revision, 2);
        assert_eq!(dex.newer_unread, 1, "the count is marked as behind");
        assert!(view.revisions[2].problem.is_some());
        assert_eq!(view.unfinished, 1);
    }

    #[test]
    fn an_unread_box_makes_the_dex_incomplete_not_smaller() {
        let root = scratch("unread");
        let mut save = crystal_save(&[(155, PLAIN)], &[]);
        save[0x4000 + 0x450 + 1] = 0;
        let directory = session_with(&root.0, "one", &[save]);
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        let dex = read(&directory).dex.unwrap();
        assert!(!dex.complete);
        assert_eq!(dex.boxes_unread, vec![2]);
        assert_eq!(dex.held, vec![155]);
    }

    #[test]
    fn listing_creates_and_changes_nothing() {
        let root = scratch("untouched");
        let directory = session_with(&root.0, "one", &[crystal_save(&[(155, PLAIN)], &[])]);
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        // Every path with its modification time and, for a file, its
        // bytes.
        type Entry = (String, Option<SystemTime>, Option<Vec<u8>>);
        fn names(path: &Path, into: &mut Vec<Entry>) {
            for entry in fs::read_dir(path).unwrap() {
                let entry = entry.unwrap().path();
                into.push((
                    entry.display().to_string(),
                    fs::metadata(&entry).unwrap().modified().ok(),
                    entry.is_file().then(|| fs::read(&entry).unwrap()),
                ));
                if entry.is_dir() {
                    names(&entry, into);
                }
            }
        }
        let mut before = Vec::new();
        names(&root.0, &mut before);
        list(&root.0).unwrap();
        read(&directory);
        let mut after = Vec::new();
        names(&root.0, &mut after);
        before.sort();
        after.sort();
        assert_eq!(before, after);
        assert!(!directory.join("writer.lock").exists());
    }

    #[test]
    fn ages_read_plainly() {
        let now = UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        assert_eq!(age(Some(999_990), now), "just now");
        assert_eq!(age(Some(999_940), now), "1 minute ago");
        assert_eq!(age(Some(1_000_000 - 7200), now), "2 hours ago");
        assert_eq!(age(Some(1_000_000 - 3 * 86_400), now), "3 days ago");
        assert_eq!(age(None, now), "time not recorded");
    }

    /// What `Session::open` refuses is not listed as a session that opens.
    #[test]
    fn a_session_without_its_starting_save_has_a_problem() {
        let root = scratch("no-start");
        let save = crystal_save(&[(155, PLAIN)], &[]);
        let directory = session_with(&root.0, "one", std::slice::from_ref(&save));
        fs::write(directory.join("game.gb"), vec![0u8; 1024]).unwrap();
        assert!(read(&directory).problem.is_none());
        // Not the blank save a new game starts from.
        fs::write(directory.join("working.sav"), save).unwrap();
        let view = read(&directory);
        assert!(view.problem.unwrap().contains("blank SRAM"));
        fs::remove_file(directory.join("working.sav")).unwrap();
        let view = read(&directory);
        assert!(view.problem.unwrap().contains("working.sav"));
        // Its revisions are still named, and nothing is counted.
        assert!(view.revisions.len() == 1 && view.dex.is_none());
    }
}
