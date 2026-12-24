//! What a find is tied to: the engine that played it and the point it was
//! played from.

use crate::runtime;
use pokebrute::{
    Result, game, ledger,
    session::checkpoint::{self, Receipt},
};
use std::path::Path;

const MAX_BRIDGE: usize = 64 * 1024 * 1024;

/// The native bridge a run plays on.
pub struct Bridge {
    pub engine: String,
    pub abi: u32,
    pub sha256: String,
}

impl Bridge {
    pub fn read(path: &Path) -> Result<Self> {
        let info = runtime::describe(path)?;
        Ok(Self {
            engine: info.engine,
            abi: info.abi,
            sha256: game::sha256(&game::read_bounded(path, MAX_BRIDGE, "native bridge")?),
        })
    }

    /// The ledger key for `method` from a starting point: its SRAM and, for
    /// anything but power-on, its engine state.
    pub fn key(
        &self,
        game: game::Game,
        start_sha256: String,
        state_sha256: Option<String>,
        method: String,
    ) -> ledger::Key {
        ledger::Key {
            schema_version: ledger::SCHEMA_VERSION,
            schedule_version: ledger::SCHEDULE_VERSION,
            rom_sha256: game.rom_sha256().into(),
            engine: self.engine.clone(),
            bridge_abi: self.abi,
            bridge_sha256: self.sha256.clone(),
            start_sha256,
            state_sha256,
            method,
        }
    }
}

/// The receipt of a checkpoint a worker has just written or restored, which
/// is when its contents are checked against it.
pub fn receipt(session: &Path, id: &str) -> Result<Receipt> {
    let receipt: Receipt = serde_json::from_slice(&game::read_bounded(
        &session.join("checkpoints").join(id).join("receipt.json"),
        16384,
        "checkpoint receipt",
    )?)?;
    if receipt.id != id || !(1..=checkpoint::SCHEMA_VERSION).contains(&receipt.schema_version) {
        return Err("Checkpoint receipt does not name its checkpoint".into());
    }
    Ok(receipt)
}
