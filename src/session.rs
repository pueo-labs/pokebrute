use crate::{
    Result,
    game::{self, SaveSummary},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

mod store;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u32,
    pub session_id: String,
    pub game_id: String,
    pub rom_sha256: String,
    pub source_save: SaveSummary,
}

pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

pub fn prepare(rom_path: &Path, save_path: &Path, root: &Path) -> Result<PathBuf> {
    let rom = game::read_bounded(rom_path, game::ROM_SIZE)?;
    game::verify_yellow(&rom)?;
    let save = game::read_bounded(save_path, game::SAVE_SIZE)?;
    let summary = game::inspect_yellow_save(&save)?;
    fs::create_dir_all(root)?;
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let id = format!("yellow-{timestamp}-{}", std::process::id());
    let directory = root.join(&id);
    fs::create_dir(&directory)?;
    write_new(&directory.join("game.gb"), &rom)?;
    write_new(&directory.join("source.sav"), &save)?;
    write_new(&directory.join("working.sav"), &save)?;
    let manifest = Manifest {
        schema_version: 1,
        session_id: id,
        game_id: "yellow-en-canonical".into(),
        rom_sha256: game::YELLOW_SHA256.into(),
        source_save: summary,
    };
    // Publish the manifest last. An interrupted import is not a usable session.
    write_new(
        &directory.join("session.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(fs::canonicalize(directory)?)
}

pub struct Session {
    pub directory: PathBuf,
    pub manifest: Manifest,
    pub rom: Vec<u8>,
    pub save: Vec<u8>,
    store: store::Store,
    _lock: File,
}

impl Session {
    pub fn open(directory: &Path) -> Result<Self> {
        let directory = fs::canonicalize(directory)?;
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
        let manifest: Manifest =
            serde_json::from_slice(&game::read_bounded(&directory.join("session.json"), 16384)?)?;
        if manifest.schema_version != 1
            || manifest.game_id != "yellow-en-canonical"
            || manifest.rom_sha256 != game::YELLOW_SHA256
        {
            return Err("Unsupported session identity or schema".into());
        }
        let rom = game::read_bounded(&directory.join("game.gb"), game::ROM_SIZE)?;
        game::verify_yellow(&rom)?;
        let source = game::read_bounded(&directory.join("source.sav"), game::SAVE_SIZE)?;
        if game::inspect_yellow_save(&source)? != manifest.source_save {
            return Err("Session source backup differs from its manifest".into());
        }
        let save = game::read_bounded(&directory.join("working.sav"), game::SAVE_SIZE)?;
        if game::inspect_yellow_save(&save)? != manifest.source_save {
            return Err("Session starting save differs from its immutable import".into());
        }
        let store = store::Store::open(directory.join("revisions"), &manifest.session_id, save)?;
        let save = store.save().to_vec();
        Ok(Self {
            directory,
            manifest,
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
        let summary = game::inspect_yellow_save(save)?;
        let directory = self.directory.join("exports");
        let receipt = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1, "session_id": self.manifest.session_id,
            "rom_sha256": self.manifest.rom_sha256, "revision": self.revision(),
            "save": summary, "kind": "cartridge_sram"
        }))?;
        store::publish(
            &directory,
            &format!("yellow-{}", store::unique_name()?),
            save,
            &receipt,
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
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        write_new(&path, b"preserved").unwrap();
        assert!(write_new(&path, b"replacement").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"preserved");
        fs::remove_file(path).unwrap();
    }
}
