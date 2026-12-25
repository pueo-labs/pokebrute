//! Versioned, game-neutral observation schema. Game adapters fill it from
//! tested readers; any field they cannot establish is listed in `unknown`.

use crate::game::Dvs;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Schema 2 adds stored stats and the visible menu cursor; schema 3 adds
/// the walkable map view; schema 4 adds map groups and shininess.
/// Later schema 4 fields (`held_item`, `time_of_day`, `repel_steps`, `area`,
/// `bag`, `travel`, `grass_swarm`, `rate_music`, `towns_visited`, `registered_item`, `fish_swarm`) are optional and deserialize as absent when an older payload omits
/// them.
pub const SCHEMA_VERSION: u32 = 4;

/// Crystal morning, day, or night. Darkness and any other value are unknown,
/// not night. Yellow does not have this clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeOfDay {
    Morning,
    Day,
    Night,
}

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
    /// Map group in games that group maps (Gen 2); None otherwise.
    #[serde(default)]
    pub map_group: Option<u8>,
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
    /// Stored Attack, Defense, Speed, and Special. In battle these are the
    /// active values, which can include badge boosts.
    pub stats: Stats,
    /// Party members only; battle structures do not carry experience.
    pub experience: Option<u32>,
    /// Shininess in games that have it, decided from DVs.
    #[serde(default)]
    pub shiny: Option<bool>,
    /// Held item when the reader established it. Absence is unknown, not "no item".
    #[serde(default)]
    pub held_item: Option<u8>,
    /// True for an unhatched Egg in the party. Its species and moves are
    /// what will hatch, and it cannot battle or use a field move.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub egg: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stats {
    pub attack: u16,
    pub defense: u16,
    pub speed: u16,
    pub special: u16,
    /// Gen 2 Special Defense; absent in Gen 1 where Special is one stat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub special_defense: Option<u16>,
}

/// A menu with a visible cursor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    /// The screen text row holding the cursor, trimmed.
    pub cursor_line: String,
    pub current_item: u8,
    pub max_item: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleKind {
    Wild,
    Trainer,
}

/// Crystal `wBattleType` when two frames agreed. `Normal` is grass or surf.
/// Surfing is not a separate value. Yellow leaves this empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncounterKind {
    /// `BATTLETYPE_NORMAL` (0). Grass and surf both use it.
    Normal,
    /// `BATTLETYPE_FISH` (4).
    Fish,
    /// `BATTLETYPE_ROAMING` (5).
    Roaming,
    /// `BATTLETYPE_CONTEST` (6).
    Contest,
    /// `BATTLETYPE_TREE` (8). A headbutt.
    Tree,
    /// Another named Crystal battle type. It is not a grass trial.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Battle {
    pub kind: BattleKind,
    pub player: Pokemon,
    pub opponent: Pokemon,
}

/// The way the player faces on the overworld, from Crystal
/// `wPlayerDirection`. A rod and Headbutt act on the tile in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    Down,
    Up,
    Left,
    Right,
}

impl Facing {
    /// One step in this direction, in map coordinates.
    pub fn step(self) -> (i32, i32) {
        match self {
            Self::Down => (0, 1),
            Self::Up => (0, -1),
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
        }
    }
}

/// `Observation::area` mark for water, as the game's own permission table
/// classes the tile.
pub const AREA_WATER: u8 = b'~';
/// `Observation::area` mark for a tree that Headbutt can shake.
pub const AREA_HEADBUTT_TREE: u8 = b'T';
/// `Observation::area` mark for a small tree that Cut removes.
pub const AREA_CUT_TREE: u8 = b'c';

/// Story progress on the way to Headbutt, from the game's own event flags
/// (pret `constants/event_flags.asm`). Crystal only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    /// `EVENT_GAVE_MYSTERY_EGG_TO_ELM`: the errand that opens the story
    /// past New Bark Town is done.
    pub gave_mystery_egg: bool,
    /// `EVENT_GOT_TOGEPI_EGG_FROM_ELMS_AIDE`.
    pub got_togepi_egg: bool,
    /// `EVENT_AZALEA_TOWN_SLOWPOKETAIL_ROCKET`: Kurt has run to the well
    /// and its guard is gone.
    pub kurt_left_for_well: bool,
    /// `EVENT_CLEARED_SLOWPOKE_WELL`.
    pub cleared_slowpoke_well: bool,
    /// `EVENT_HERDED_FARFETCHD`.
    pub herded_farfetchd: bool,
    /// `EVENT_GOT_HM01_CUT`.
    pub got_hm_cut: bool,
    /// `EVENT_GOT_TM02_HEADBUTT`.
    pub got_tm_headbutt: bool,
    /// `wFarfetchdPosition`: where the bird stands in Ilex Forest, 1 to 10.
    pub farfetchd_position: u8,
}

/// How the player is moving, from Crystal `wPlayerState`. Wild Pokemon on
/// water come from the water table, so a grass hunt needs this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Travel {
    /// `PLAYER_NORMAL` (0).
    OnFoot,
    /// `PLAYER_BIKE` (1).
    Bike,
    /// `PLAYER_SURF` (4) and `PLAYER_SURF_PIKA` (8).
    Surf,
    /// `PLAYER_SKATE` (2), which the game never sets.
    Other,
}

/// What the music does to the chance of a wild battle on each step. The
/// species slots are not changed by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RateMusic {
    Normal,
    /// Pokemon March or the Ruins of Alph radio signal is playing.
    Doubled,
    /// Pokemon Lullaby is playing.
    Halved,
}

/// Steps of border around `Observation::area`. Map coordinate (x, y) is at
/// row `y + AREA_BORDER`, column `x + AREA_BORDER`.
pub const AREA_BORDER: i32 = 6;

/// One stack in a bag pocket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemCount {
    pub item: u8,
    pub count: u8,
}

/// Bag pockets the adapter reads. A pocket that failed its checks leaves the
/// whole bag unread; an empty pocket is an empty list. Yellow has one bag:
/// its ball stacks are listed as `balls` and `key_items` stays empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bag {
    /// The Balls pocket, in the order the game lists it.
    pub balls: Vec<ItemCount>,
    /// The Key Items pocket, in the order the game lists it.
    #[serde(default)]
    pub key_items: Vec<u8>,
}

impl Bag {
    /// How many of one ball the pocket holds. Zero when it is not listed.
    pub fn balls_of(&self, item: u8) -> u8 {
        self.balls
            .iter()
            .filter(|stack| stack.item == item)
            .fold(0u8, |total, stack| total.saturating_add(stack.count))
    }

    pub fn has_key_item(&self, item: u8) -> bool {
        self.key_items.contains(&item)
    }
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
    /// Present when a menu cursor is visible in the screen text.
    pub menu: Option<Menu>,
    /// Walkability of the visible 10x9 step grid while the player can move:
    /// `@` player, `.` walkable, `,` grass, `o` another sprite, `#` blocked.
    /// Rows run top to bottom; the player is always at column 4, row 4.
    pub map_view: Option<Vec<String>>,
    /// Field path to the reason it could not be established.
    pub unknown: BTreeMap<String, String>,
    /// Morning, day, or night when the adapter read it from two agreeing
    /// frames. Absence is unknown, not a guess at night. Yellow leaves this
    /// empty and does not record an `unknown` entry for it.
    #[serde(default)]
    pub time_of_day: Option<TimeOfDay>,
    /// Remaining Repel steps when both frames agreed. `Some(0)` is off.
    /// Absence means the counter was not read, or the frames disagreed.
    /// Yellow leaves this empty.
    #[serde(default)]
    pub repel_steps: Option<u8>,
    /// How this wild battle was met, from `wBattleType`. Absence is unread.
    /// Yellow leaves this empty and does not record an `unknown` entry.
    #[serde(default)]
    pub encounter_kind: Option<EncounterKind>,
    /// `Some(true)` when the Bug-Catching Contest timer still has time.
    /// `Some(false)` is not in the contest. Absence is unread.
    /// Yellow leaves this empty.
    #[serde(default)]
    pub bug_contest: Option<bool>,
    /// The whole current map while the player can move, with the same marks
    /// as `map_view` and no `@`. It carries `AREA_BORDER` steps of border on
    /// every side, which is where a connected map shows. It needs the ROM.
    /// Yellow marks only the sprites that are on screen.
    #[serde(default)]
    pub area: Option<Vec<String>>,
    /// How the player is moving when both frames agreed. Absence is unread.
    /// Yellow leaves this empty.
    #[serde(default)]
    pub travel: Option<Travel>,
    /// `Some(true)` when a swarm replaces the grass table of the current
    /// map: the Dunsparce or Yanma swarm flag is set and its map is this one.
    /// Absence is unread. Yellow leaves this empty.
    #[serde(default)]
    pub grass_swarm: Option<bool>,
    /// The music's effect on the encounter rate. Absence is unread. Yellow
    /// leaves this empty.
    #[serde(default)]
    pub rate_music: Option<RateMusic>,
    /// Towns the save has visited, as the game's own flag bits: bit n is
    /// town map id n, so bit 0 is Pallet Town and bit 1 is Viridian City.
    /// Yellow only. Absence is unread.
    #[serde(default)]
    pub towns_visited: Option<u16>,
    /// The item on SELECT, as the game's item id. `Some(0)` is nothing
    /// registered. Absence is unread. Crystal only.
    #[serde(default)]
    pub registered_item: Option<u8>,
    /// Today's fishing swarm. Absence is unread. Crystal only.
    #[serde(default)]
    pub fish_swarm: Option<crate::game::methods::FishSwarm>,
    /// Which way the player faces. Crystal only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facing: Option<Facing>,
    /// Story flags the road to Headbutt decides from. Crystal only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<Story>,
    /// Expanded named story facts, both badge bytes, Pokegear flags, Indigo
    /// fly unlock, and weekday (#160). Absent means unread, never false/0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story_facts: Option<crate::story::StoryFacts>,
    /// All four bag pockets read independently (#160). Any pocket that is
    /// `None` was unread or failed validation, never empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pockets: Option<crate::story::Pockets>,
    /// Bag pockets when both frames agreed. Absence is unread, not empty.
    /// Crystal only.
    #[serde(default)]
    pub bag: Option<Bag>,
}

impl Observation {
    /// The `area` mark of the tile in front of the player. None when the
    /// place, the facing, or the map was not read.
    pub fn ahead(&self) -> Option<u8> {
        let location = self.location.as_ref()?;
        let (dx, dy) = self.facing?.step();
        let column = usize::try_from(i32::from(location.x) + dx + AREA_BORDER).ok()?;
        let row = usize::try_from(i32::from(location.y) + dy + AREA_BORDER).ok()?;
        self.area
            .as_ref()?
            .get(row)?
            .as_bytes()
            .get(column)
            .copied()
    }
}
