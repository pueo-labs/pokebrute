//! Immutable runtime checkpoints: raw engine state plus the SRAM captured with
//! it. A checkpoint resumes play in the exact engine build that produced it; it
//! is never a cartridge save and is never offered for export.

use super::store::{publish, unique_name};
use crate::{
    Result,
    game::{self, Game, Platform},
};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

/// Schema 2 adds `origin`; schema 1 receipts remain readable.
pub const SCHEMA_VERSION: u32 = 2;
const MAX_LABEL: usize = 64;
const PREFIX: &str = "checkpoint-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub schema_version: u32,
    pub id: String,
    pub session_id: String,
    pub rom_sha256: String,
    /// Exact engine build; restores require the same value.
    pub engine: String,
    pub state_format: u32,
    /// Emulated Game Boy model recorded in the state header. A Game Boy
    /// Advance has one model, recorded as 0.
    pub model: u8,
    pub frame: u64,
    pub label: String,
    /// Latest published save revision when captured (0 for the starting save).
    pub save_revision: u64,
    pub state_sha256: String,
    pub save_sha256: String,
    /// The parent session checkpoint this copy was branched from, if any.
    #[serde(default)]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub session_id: String,
    pub checkpoint: String,
}

pub struct Checkpoint {
    pub receipt: Receipt,
    pub state: Vec<u8>,
    pub save: Vec<u8>,
}

/// The platform a ROM's checkpoints belong to. The doctor's probe is a Game
/// Boy program without a game of its own.
fn platform(rom_sha256: &str) -> Platform {
    Game::ALL
        .into_iter()
        .find(|game| game.rom_sha256() == rom_sha256)
        .map_or(Platform::GameBoy, Game::platform)
}

/// Header fields of a raw state, checked before any file is written.
pub fn state_header(platform: Platform, state: &[u8]) -> Result<(u32, u8)> {
    if state.len() != platform.state_bytes() {
        return Err("Engine state has the wrong size".into());
    }
    let format = u32::from_le_bytes([state[0], state[1], state[2], state[3]]);
    if format != platform.state_magic() {
        return Err("Engine state format is not supported".into());
    }
    let model = match platform {
        Platform::GameBoy => state[8],
        Platform::GameBoyAdvance => 0,
    };
    Ok((format, model))
}

fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= MAX_LABEL
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " -_.".contains(c))
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|rest| {
        !rest.is_empty() && rest.len() <= 64 && rest.chars().all(|c| c.is_ascii_digit() || c == '-')
    })
}

pub struct Capture<'a> {
    pub session_id: &'a str,
    pub rom_sha256: &'a str,
    pub engine: &'a str,
    pub frame: u64,
    pub label: &'a str,
    pub save_revision: u64,
    pub state: &'a [u8],
    pub save: &'a [u8],
    pub origin: Option<Origin>,
}

pub fn create(root: &Path, capture: Capture) -> Result<String> {
    if !valid_label(capture.label) {
        return Err("Checkpoint labels use 1-64 letters, digits, spaces, or -_.".into());
    }
    let platform = platform(capture.rom_sha256);
    if capture.save.len() != platform.save_bytes() {
        return Err("Checkpoint SRAM has the wrong size".into());
    }
    let (state_format, model) = state_header(platform, capture.state)?;
    let id = format!("{PREFIX}{}", unique_name()?);
    let receipt = Receipt {
        schema_version: SCHEMA_VERSION,
        id: id.clone(),
        session_id: capture.session_id.into(),
        rom_sha256: capture.rom_sha256.into(),
        engine: capture.engine.into(),
        state_format,
        model,
        frame: capture.frame,
        label: capture.label.into(),
        save_revision: capture.save_revision,
        state_sha256: game::sha256(capture.state),
        save_sha256: game::sha256(capture.save),
        origin: capture.origin,
    };
    publish(
        root,
        &id,
        &[
            ("state.bin", capture.state),
            ("save.sav", capture.save),
            ("receipt.json", &serde_json::to_vec_pretty(&receipt)?),
        ],
    )?;
    Ok(id)
}

pub fn load(
    root: &Path,
    id: &str,
    session_id: &str,
    rom_sha256: &str,
    engine: &str,
) -> Result<Checkpoint> {
    let checkpoint = load_verified(root, id, session_id, rom_sha256)?;
    if checkpoint.receipt.engine != engine {
        return Err(format!(
            "Checkpoint requires engine {}, but this worker runs {engine}",
            checkpoint.receipt.engine
        )
        .into());
    }
    Ok(checkpoint)
}

/// Verify identity, files, and hashes without requiring a running engine.
pub(super) fn load_verified(
    root: &Path,
    id: &str,
    session_id: &str,
    rom_sha256: &str,
) -> Result<Checkpoint> {
    if !valid_id(id) {
        return Err("Invalid checkpoint identifier".into());
    }
    let directory = root.join(id);
    if !fs::symlink_metadata(&directory)?.file_type().is_dir() {
        return Err("Checkpoint must be an owned directory".into());
    }
    for name in ["state.bin", "save.sav", "receipt.json"] {
        if !fs::symlink_metadata(directory.join(name))?
            .file_type()
            .is_file()
        {
            return Err("Checkpoint files must be regular files".into());
        }
    }
    let receipt: Receipt = serde_json::from_slice(&game::read_bounded(
        &directory.join("receipt.json"),
        16384,
        "checkpoint receipt",
    )?)?;
    if !(1..=SCHEMA_VERSION).contains(&receipt.schema_version)
        || (receipt.schema_version == 1 && receipt.origin.is_some())
        || receipt.id != id
        || receipt.session_id != session_id
        || receipt.rom_sha256 != rom_sha256
    {
        return Err("Checkpoint identity differs from this session".into());
    }
    let platform = platform(rom_sha256);
    let state = game::read_bounded(
        &directory.join("state.bin"),
        platform.state_bytes(),
        "checkpoint state",
    )?;
    let save = game::read_bounded(
        &directory.join("save.sav"),
        platform.save_bytes(),
        "checkpoint save",
    )?;
    if save.len() != platform.save_bytes()
        || game::sha256(&state) != receipt.state_sha256
        || game::sha256(&save) != receipt.save_sha256
        || state_header(platform, &state)? != (receipt.state_format, receipt.model)
    {
        return Err("Checkpoint contents do not match their receipt".into());
    }
    Ok(Checkpoint {
        receipt,
        state,
        save,
    })
}

/// Receipts of every readable checkpoint, oldest first. Unreadable entries are
/// skipped here and reported by `load` when explicitly requested.
pub(super) fn list(
    root: &Path,
    session_id: &str,
    rom_sha256: &str,
    engine: &str,
) -> Result<Vec<Receipt>> {
    let mut receipts = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return Ok(receipts);
    };
    for entry in entries {
        let name = entry?.file_name();
        if let Some(name) = name.to_str().filter(|name| valid_id(name))
            && let Ok(checkpoint) = load(root, name, session_id, rom_sha256, engine)
        {
            receipts.push(checkpoint.receipt);
        }
    }
    receipts.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(receipts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            assert_eq!(
                self.0.parent(),
                Some(fs::canonicalize(std::env::temp_dir()).unwrap().as_path())
            );
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn state() -> Vec<u8> {
        let mut state = vec![7; Platform::GameBoy.state_bytes()];
        state[..4].copy_from_slice(&Platform::GameBoy.state_magic().to_le_bytes());
        state[8] = 0x80;
        state
    }

    fn capture<'a>(state: &'a [u8], save: &'a [u8], label: &'a str) -> Capture<'a> {
        Capture {
            session_id: "session",
            rom_sha256: game::YELLOW_SHA256,
            engine: "engine-a",
            frame: 99,
            label,
            save_revision: 0,
            state,
            save,
            origin: None,
        }
    }

    #[test]
    fn checkpoints_round_trip_and_bind_session_engine_and_contents() {
        let root =
            std::env::temp_dir().join(format!("pokebrute-checkpoint-{}", unique_name().unwrap()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(fs::canonicalize(root).unwrap());
        let (state, save) = (state(), game::blank_save());
        let id = create(&scratch.0, capture(&state, &save, "before starter")).unwrap();
        let loaded = load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-a").unwrap();
        assert_eq!((loaded.state, loaded.save), (state.clone(), save.clone()));
        assert_eq!(loaded.receipt.model, 0x80);
        assert_eq!(loaded.receipt.frame, 99);
        assert!(load(&scratch.0, &id, "other", game::YELLOW_SHA256, "engine-a").is_err());
        assert!(load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-b").is_err());
        assert!(
            load(
                &scratch.0,
                "../revisions",
                "session",
                game::YELLOW_SHA256,
                "engine-a"
            )
            .is_err()
        );
        assert!(
            load(
                &scratch.0,
                "checkpoint-1/../x",
                "session",
                game::YELLOW_SHA256,
                "engine-a"
            )
            .is_err()
        );

        let mut altered = state.clone();
        altered[100] ^= 1;
        fs::write(scratch.0.join(&id).join("state.bin"), altered).unwrap();
        assert!(load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-a").is_err());
        assert!(
            list(&scratch.0, "session", game::YELLOW_SHA256, "engine-a")
                .unwrap()
                .is_empty()
        );

        let second = create(&scratch.0, capture(&state, &save, "candidate 1")).unwrap();
        let listed = list(&scratch.0, "session", game::YELLOW_SHA256, "engine-a").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, second);
    }

    #[test]
    fn schema_one_receipts_still_load_but_cannot_claim_an_origin() {
        let root =
            std::env::temp_dir().join(format!("pokebrute-checkpoint-{}", unique_name().unwrap()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(fs::canonicalize(root).unwrap());
        let (state, save) = (state(), game::blank_save());
        let id = create(&scratch.0, capture(&state, &save, "old format")).unwrap();
        let path = scratch.0.join(&id).join("receipt.json");
        let mut receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        receipt["schema_version"] = 1.into();
        receipt.as_object_mut().unwrap().remove("origin");
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(
            load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-a")
                .unwrap()
                .receipt
                .origin
                .is_none()
        );
        receipt["origin"] =
            serde_json::json!({"session_id": "parent", "checkpoint": "checkpoint-1"});
        fs::write(&path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        assert!(load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-a").is_err());
    }

    #[test]
    fn rejects_unknown_formats_sizes_and_labels() {
        let root =
            std::env::temp_dir().join(format!("pokebrute-checkpoint-{}", unique_name().unwrap()));
        fs::create_dir(&root).unwrap();
        let scratch = Scratch(fs::canonicalize(root).unwrap());
        let save = game::blank_save();
        let mut foreign = state();
        foreign[0] = 2;
        assert!(create(&scratch.0, capture(&foreign, &save, "x")).is_err());
        assert!(create(&scratch.0, capture(&state()[1..], &save, "x")).is_err());
        assert!(create(&scratch.0, capture(&state(), &save[1..], "x")).is_err());
        assert!(create(&scratch.0, capture(&state(), &save, "../x")).is_err());
        assert!(create(&scratch.0, capture(&state(), &save, "")).is_err());
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0);
    }

    #[test]
    fn a_checkpoint_has_its_own_platform_s_sizes_and_format() {
        let scratch = Scratch(
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(format!(
                    "pokebrute-gba-checkpoint-{}",
                    unique_name().unwrap()
                )),
        );
        fs::create_dir_all(&scratch.0).unwrap();
        let gba = Platform::GameBoyAdvance;
        let mut wide = vec![7; gba.state_bytes()];
        wide[..4].copy_from_slice(&gba.state_magic().to_le_bytes());
        let flash = gba.blank_save();
        let (small, sram) = (state(), Platform::GameBoy.blank_save());
        let with = |rom: &'static str, state, save| {
            let capture = Capture {
                rom_sha256: rom,
                ..capture(state, save, "wide")
            };
            create(&scratch.0, capture)
        };
        let leafgreen = Game::LeafGreen.rom_sha256();
        let id = with(leafgreen, &wide, &flash).unwrap();
        let loaded = load(&scratch.0, &id, "session", leafgreen, "engine-a").unwrap();
        assert_eq!((loaded.state, loaded.save), (wide.clone(), flash.clone()));
        assert_eq!(loaded.receipt.model, 0);
        // Neither platform's checkpoint is taken for the other's.
        assert!(with(leafgreen, &small, &sram).is_err());
        assert!(with(leafgreen, &wide, &sram).is_err());
        assert!(with(game::YELLOW_SHA256, &wide, &flash).is_err());
        assert!(load(&scratch.0, &id, "session", game::YELLOW_SHA256, "engine-a").is_err());
    }
}
