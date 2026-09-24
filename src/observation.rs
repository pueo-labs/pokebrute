//! Versioned, game-neutral observation schema. Game adapters fill it from
//! tested readers; any field they cannot establish is listed in `unknown`.

use crate::game::Dvs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    /// Exact values decoded from game memory. Never writes memory.
    MemoryAssisted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scene {
    /// Title, intro, naming, or another screen outside the map engine.
    OutsideMap,
    /// The player can move freely on the map.
    Overworld,
    /// A wild or trainer battle is active.
    Battle,
    /// Text, a menu, or another font-backed screen is open outside battle.
    TextOrMenu,
    /// The game is moving the player or ignoring input.
    Scripted,
    /// Consecutive samples disagreed or the state was not recognized.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub map_id: u8,
    pub map: Option<String>,
    pub x: u8,
    pub y: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Player {
    pub name: String,
    pub trainer_id: u16,
    pub money: u32,
    pub badges: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moves {
    pub ids: [u8; 4],
    pub pp: [u8; 4],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pokemon {
    pub species_index: u8,
    pub species: Option<String>,
    pub nickname: Option<String>,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub status: u8,
    pub dvs: Dvs,
    pub moves: Moves,
    /// Party members only; battle structures do not carry experience.
    pub experience: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleKind {
    Wild,
    Trainer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battle {
    pub kind: BattleKind,
    pub player: Pokemon,
    pub opponent: Pokemon,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub schema_version: u32,
    pub game_id: String,
    pub policy: Policy,
    /// Emulated frame of the second sample. Can move backward after a restore.
    pub frame: u64,
    pub scene: Scene,
    pub location: Option<Location>,
    pub player: Option<Player>,
    pub party: Option<Vec<Pokemon>>,
    /// None with no `unknown["battle"]` entry means no battle is active.
    pub battle: Option<Battle>,
    /// Decoded tile-map text rows on text, menu, battle, and outside-map screens.
    pub screen_text: Option<Vec<String>>,
    /// Field path to the reason it could not be established.
    pub unknown: BTreeMap<String, String>,
}
