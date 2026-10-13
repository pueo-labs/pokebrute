use crate::{
    Result,
    game::{self, Game, SaveSummary},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::{Path, PathBuf},
};

pub mod checkpoint;
mod store;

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
        Game::Crystal => "crystal",
    }
}

pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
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
        None => (None, game::blank_save(), None),
    };
    fs::create_dir_all(root)?;
    // Time, process id, and a per-process counter: two prepares in one
    // process within the same clock tick still get distinct sessions.
    let id = format!("{}-{}", prefix(game), store::unique_name()?);
    let directory = root.join(&id);
    fs::create_dir(&directory)?;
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
    // Publish the manifest last. An interrupted import is not a usable session.
    write_new(
        &directory.join("session.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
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
    fs::create_dir_all(root)?;
    let id = format!("{}-branch-{}", prefix(game), store::unique_name()?);
    let directory = root.join(&id);
    fs::create_dir(&directory)?;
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
    // Publish the manifest last. An interrupted branch is not a usable session.
    write_new(
        &directory.join("session.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok((fs::canonicalize(directory)?, copy))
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
        let save = game::read_bounded(&directory.join("working.sav"), game::SAVE_SIZE, "save")?;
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
                if directory.join("source.sav").exists() || save != game::blank_save() {
                    return Err("New-game session files differ from blank SRAM".into());
                }
            }
        }
        let store = store::Store::open(
            directory.join("revisions"),
            &manifest.session_id,
            game,
            save,
        )?;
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

    pub fn revision(&self) -> u64 {
        self.store.sequence()
    }

    pub fn recovery(&self) -> Option<&str> {
        self.store.recovery()
    }

    pub fn acknowledge_recovery(&mut self) {
        self.store.acknowledge_recovery();
    }

    pub fn persist(&mut self, save: &[u8]) -> Result<u64> {
        self.store.persist(save)
    }

    /// Export an immutable result; never replace the input or last successful result.
    pub fn export(&self, save: &[u8]) -> Result<PathBuf> {
        let summary = self.game.inspect_save(save)?;
        let directory = self.directory.join("exports");
        let receipt = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1, "session_id": self.manifest.session_id,
            "rom_sha256": self.manifest.rom_sha256, "revision": self.revision(),
            "save": summary, "kind": "cartridge_sram"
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
                save_revision: self.revision(),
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
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
