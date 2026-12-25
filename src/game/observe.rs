//! Memory-assisted Yellow observation from WRAM/HRAM snapshots.
//!
//! Addresses come from pret/pokeyellow's published symbols (symbols branch
//! 573535d742a347c6b20ab74f962df4c9820a0bbb, built from master
//! e89ead154b9968aa50eed9328ff2b38b6c194382), which targets the exact ROM this
//! adapter accepts. Reads never modify the game. A field is reported only when
//! two samples from consecutive frames agree and pass structural checks.

use super::{Dvs, tables};
use crate::{
    Result,
    observation::{
        AREA_BORDER, Bag, Battle, BattleKind, ItemCount, Location, Menu, Moves, Observation,
        Player, Pokemon, Policy, SCHEMA_VERSION, Scene, Stats,
    },
};
use std::collections::BTreeMap;

pub const WRAM_START: u16 = 0xc000;
pub const WRAM_BYTES: usize = 0x2000;
pub const HRAM_START: u16 = 0xff80;
pub const HRAM_BYTES: usize = 0x7f;
/// WRAM followed by HRAM, as transported by the worker protocol.
pub const SNAPSHOT_BYTES: usize = WRAM_BYTES + HRAM_BYTES;

const TILE_MAP: u16 = 0xc3a0;
const SPRITE_STATE_1: u16 = 0xc100;
const CUR_MAP_TILESET: u16 = 0xd366;
const SIMULATED_JOYPAD_INDEX: u16 = 0xcd38;
const JOY_IGNORE: u16 = 0xcd6b;
const FONT_LOADED: u16 = 0xcfc3;
const ENEMY_MON: u16 = 0xcfe4;
const ENEMY_MON_NICK: u16 = 0xcfd9;
const BATTLE_MON: u16 = 0xd013;
const BATTLE_MON_NICK: u16 = 0xd008;
const IS_IN_BATTLE: u16 = 0xd056;
const PLAYER_NAME: u16 = 0xd157;
const PARTY_COUNT: u16 = 0xd162;
const PARTY_SPECIES: u16 = 0xd163;
const PARTY_MONS: u16 = 0xd16a;
const PARTY_NICKS: u16 = 0xd2b4;
const PLAYER_MONEY: u16 = 0xd346;
const OBTAINED_BADGES: u16 = 0xd355;
const PLAYER_ID: u16 = 0xd358;
const UPDATE_SPRITES_ENABLED: u16 = 0xcfca;
const CUR_MAP: u16 = 0xd35d;
const CUR_MAP_HEIGHT: u16 = 0xd367;
const CUR_MAP_WIDTH: u16 = 0xd368;
const Y_COORD: u16 = 0xd360;
const X_COORD: u16 = 0xd361;
const STATUS_FLAGS_5: u16 = 0xd72f;
const CURRENT_MENU_ITEM: u16 = 0xcc26;
const MAX_MENU_ITEM: u16 = 0xcc28;
const OVERWORLD_MAP: u16 = 0xc6e8;
const OVERWORLD_MAP_END: u16 = 0xcbfc;
const TILESET_BANK: u16 = 0xd52a;
const TILESET_BLOCKS: u16 = 0xd52b;
const TOWN_VISITED_FLAG: u16 = 0xd70a;
const NUM_BAG_ITEMS: u16 = 0xd31c;
const BAG_ITEMS: u16 = 0xd31d;
/// `BAG_ITEM_CAPACITY` in pret constants/item_constants.asm.
const MAX_BAG_ITEMS: usize = 20;
/// Master, Ultra, Great, Poke, and Safari Ball item ids.
const BALL_ITEMS: [u8; 5] = [0x01, 0x02, 0x03, 0x04, 0x08];
/// Blocks of connected map kept around the current map in `wOverworldMap`.
const MAP_BORDER_BLOCKS: usize = 3;
const PARTY_STRUCT: usize = 44;
const NAME_BYTES: usize = 11;

/// One coherent copy of work RAM and high RAM taken at a frame boundary.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    bytes: Vec<u8>,
    /// Sprite 15 is Yellow's following Pikachu. Red and Blue have no
    /// follower, and their sprite 15 is an ordinary person or object.
    follower: bool,
}

impl Snapshot {
    pub fn new(bytes: Vec<u8>) -> Result<Self> {
        if bytes.len() != SNAPSHOT_BYTES {
            return Err("Memory snapshot has the wrong size".into());
        }
        Ok(Self {
            bytes,
            follower: true,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn byte(&self, address: u16) -> u8 {
        self.slice(address, 1)[0]
    }

    /// Panics on addresses outside WRAM/HRAM; callers use fixed symbols.
    pub fn slice(&self, address: u16, length: usize) -> &[u8] {
        let offset = match address {
            WRAM_START..=0xdfff => usize::from(address - WRAM_START),
            HRAM_START..=0xfffe => WRAM_BYTES + usize::from(address - HRAM_START),
            _ => panic!("address {address:#06x} is outside the snapshot"),
        };
        &self.bytes[offset..offset + length]
    }

    fn word(&self, address: u16) -> u16 {
        let bytes = self.slice(address, 2);
        u16::from_be_bytes([bytes[0], bytes[1]])
    }
}

/// First Yellow WRAM address that is one byte lower than in Red and Blue.
/// From here to the stack, pret's pokeyellow and pokered symbols differ by
/// exactly one for every one of 1,327 shared labels; below it, and at the
/// stack top, they are equal.
const RED_BLUE_SHIFT_START: u16 = 0xcf1a;

/// A Red or Blue snapshot rearranged into Yellow's layout, so the Yellow
/// observer reads it unchanged.
pub fn from_red_blue(memory: &Snapshot) -> Snapshot {
    let mut bytes = memory.bytes.clone();
    let start = usize::from(RED_BLUE_SHIFT_START - WRAM_START);
    let stack = WRAM_BYTES - 1;
    bytes.copy_within(start + 1..stack + 1, start);
    bytes[stack - 1] = 0;
    bytes[stack] = memory.bytes[stack];
    Snapshot {
        bytes,
        follower: false,
    }
}

/// Decode Gen 1 text bytes up to the 0x50 terminator. Unmapped bytes fail.
pub fn decode_text(bytes: &[u8]) -> Option<String> {
    let mut text = String::new();
    for &byte in bytes {
        if byte == 0x50 {
            return Some(text);
        }
        text.push_str(glyph(byte)?);
    }
    None
}

pub(super) fn glyph(byte: u8) -> Option<&'static str> {
    const UPPER: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ():;[]";
    const LOWER: &str = "abcdefghijklmnopqrstuvwxyzé";
    const DIGITS: &str = "0123456789";
    Some(match byte {
        0x80..=0x9f => &UPPER[usize::from(byte - 0x80)..usize::from(byte - 0x7f)],
        0xa0..=0xb9 => &LOWER[usize::from(byte - 0xa0)..usize::from(byte - 0x9f)],
        0xba => "é",
        0xbb => "'d",
        0xbc => "'l",
        0xbd => "'s",
        0xbe => "'t",
        0xbf => "'v",
        0xe0 => "'",
        0xe1 => "PK",
        0xe2 => "MN",
        0xe3 => "-",
        0xe4 => "'r",
        0xe5 => "'m",
        0xe6 => "?",
        0xe7 => "!",
        0xe8 => ".",
        0xec => "▷",
        0xed => "▶",
        0xee => "▼",
        0xef => "♂",
        0xf0 => "¥",
        0xf1 => "×",
        0xf3 => "/",
        0xf4 => ",",
        0xf5 => "♀",
        0xf6..=0xff => &DIGITS[usize::from(byte - 0xf6)..usize::from(byte - 0xf5)],
        0x7f => " ",
        _ => return None,
    })
}

fn screen_text(memory: &Snapshot) -> Vec<String> {
    screen_rows(memory.slice(TILE_MAP, 20 * 18))
}

/// Decode a 20 by 18 tile map into text rows.
pub(super) fn screen_rows(tiles: &[u8]) -> Vec<String> {
    tiles
        .as_chunks::<20>()
        .0
        .iter()
        .map(|row| {
            // Borders, cursors, and sprites are not text; render them as spaces.
            let line: String = row.iter().map(|&tile| glyph(tile).unwrap_or(" ")).collect();
            line.trim_end().to_owned()
        })
        .collect()
}

fn scene(memory: &Snapshot) -> Scene {
    let battle = memory.byte(IS_IN_BATTLE);
    if battle == 1 || battle == 2 {
        return Scene::Battle;
    }
    if battle != 0 {
        return Scene::Unknown;
    }
    // Init clears WRAM, and the title/intro write map variables before any map
    // loads. Loaded dimensions plus sprite updates indicate the map engine.
    if memory.byte(CUR_MAP_HEIGHT) == 0
        || memory.byte(CUR_MAP_WIDTH) == 0
        || memory.byte(UPDATE_SPRITES_ENABLED) != 1
    {
        return Scene::OutsideMap;
    }
    if memory.byte(FONT_LOADED) & 1 != 0 {
        return Scene::TextOrMenu;
    }
    let flags = memory.byte(STATUS_FLAGS_5);
    if memory.byte(JOY_IGNORE) != 0
        || memory.byte(SIMULATED_JOYPAD_INDEX) != 0
        || flags & 0b0010_0001 != 0
    {
        return Scene::Scripted;
    }
    Scene::Overworld
}

fn species(index: u8) -> Option<String> {
    tables::SPECIES
        .get(usize::from(index))
        .copied()
        .flatten()
        .map(str::to_owned)
}

fn bcd(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0u32, |value, &byte| {
        let (high, low) = (byte >> 4, byte & 15);
        (high < 10 && low < 10).then(|| value * 100 + u32::from(high) * 10 + u32::from(low))
    })
}

fn player(memory: &Snapshot) -> Result<Player> {
    let name = decode_text(memory.slice(PLAYER_NAME, NAME_BYTES)).ok_or("unterminated name")?;
    let money = bcd(memory.slice(PLAYER_MONEY, 3)).ok_or("money is not decimal")?;
    Ok(Player {
        name,
        trainer_id: memory.word(PLAYER_ID),
        money,
        badges: memory.byte(OBTAINED_BADGES),
    })
}

fn moves(bytes: &[u8], moves: usize, pp: usize) -> Moves {
    let mut result = Moves {
        ids: [0; 4],
        pp: [0; 4],
    };
    result.ids.copy_from_slice(&bytes[moves..moves + 4]);
    // The top two bits hold PP Ups; the remaining six are current PP.
    for (slot, value) in bytes[pp..pp + 4].iter().enumerate() {
        result.pp[slot] = value & 0x3f;
    }
    result
}

/// Visible steps: 10 columns by 9 rows of 2x2 tiles around the player.
pub const VIEW_COLUMNS: usize = 10;
pub const VIEW_ROWS: usize = 9;
/// The player's step in the view.
pub const VIEW_PLAYER: (usize, usize) = (4, 4);

/// View cells, as (row, column), touched by a sprite other than the player.
/// Sprite 0 is the player; others block the steps they touch. Moving sprites
/// can straddle two steps, so both are returned. Sprite 15 is the Pikachu
/// that follows the player. It gives way when walked into, so it is not an
/// obstacle and is left out.
fn sprite_cells(memory: &Snapshot) -> Vec<(usize, usize)> {
    let mut cells = Vec::new();
    let last = if memory.follower { 15u16 } else { 16 };
    for sprite in 1..last {
        let data = memory.slice(SPRITE_STATE_1 + sprite * 16, 16);
        if data[0] == 0 || data[2] == 0xff {
            continue;
        }
        let (y, x) = (usize::from(data[4]) + 4, usize::from(data[6]));
        for row in [y / 16, y.div_ceil(16)] {
            for column in [x / 16, x.div_ceil(16)] {
                if row < VIEW_ROWS && column < VIEW_COLUMNS {
                    cells.push((row, column));
                }
            }
        }
    }
    cells
}

/// The game tests the bottom-left tile of each 2x2 step for collision (the
/// player stands on screen tile 8, 9) against the tileset's passable list.
fn map_view(memory: &Snapshot) -> Option<Vec<String>> {
    let tileset = usize::from(memory.byte(CUR_MAP_TILESET));
    let passable = tables::PASSABLE_TILES.get(tileset)?;
    let grass = tables::GRASS_TILE.get(tileset).copied().flatten();
    let screen = memory.slice(TILE_MAP, 20 * 18);
    let mut grid = [[b'#'; VIEW_COLUMNS]; VIEW_ROWS];
    for (row, cells) in grid.iter_mut().enumerate() {
        for (column, cell) in cells.iter_mut().enumerate() {
            let tile = screen[(row * 2 + 1) * 20 + column * 2];
            if passable.contains(&tile) {
                *cell = if Some(tile) == grass { b',' } else { b'.' };
            }
        }
    }
    for (row, column) in sprite_cells(memory) {
        grid[row][column] = b'o';
    }
    grid[VIEW_PLAYER.1][VIEW_PLAYER.0] = b'@';
    Some(
        grid.iter()
            .map(|row| String::from_utf8_lossy(row).into_owned())
            .collect(),
    )
}

/// The whole current map with its border of connected maps, in steps.
///
/// `wOverworldMap` holds block ids for the map and three blocks of border on
/// every side. A block is four by four tiles from the tileset's block data
/// in the ROM, which is two by two steps. Each step is judged the way
/// `map_view` judges it: by its bottom-left tile. Sprites on screen are
/// marked from their screen positions. A sprite that is off screen is not
/// marked, and the walker finds it by being refused that step.
fn area(memory: &Snapshot, rom: &[u8]) -> Option<Vec<String>> {
    let tileset = usize::from(memory.byte(CUR_MAP_TILESET));
    let passable = tables::PASSABLE_TILES.get(tileset)?;
    let grass = tables::GRASS_TILE.get(tileset).copied().flatten();
    let width = usize::from(memory.byte(CUR_MAP_WIDTH));
    let height = usize::from(memory.byte(CUR_MAP_HEIGHT));
    let stride = width + 2 * MAP_BORDER_BLOCKS;
    let rows = height + 2 * MAP_BORDER_BLOCKS;
    let capacity = usize::from(OVERWORLD_MAP_END - OVERWORLD_MAP);
    if width == 0 || height == 0 || stride * rows > capacity {
        return None;
    }
    let bank = usize::from(memory.byte(TILESET_BANK));
    let pointer = memory.slice(TILESET_BLOCKS, 2);
    let pointer = usize::from(u16::from_le_bytes([pointer[0], pointer[1]]));
    if !(0x4000..0x8000).contains(&pointer) {
        return None;
    }
    let blocks = bank * 0x4000 + pointer - 0x4000;
    let ids = memory.slice(OVERWORLD_MAP, stride * rows);
    let mut grid = vec![vec![b'#'; stride * 2]; rows * 2];
    for (index, id) in ids.iter().enumerate() {
        let start = blocks + usize::from(*id) * 16;
        let block = rom.get(start..start + 16)?;
        let (row, column) = (index / stride, index % stride);
        for step_y in 0..2 {
            for step_x in 0..2 {
                let tile = block[(step_y * 2 + 1) * 4 + step_x * 2];
                if passable.contains(&tile) {
                    grid[row * 2 + step_y][column * 2 + step_x] =
                        if Some(tile) == grass { b',' } else { b'.' };
                }
            }
        }
    }
    // The player's step is view cell (4, 4), so a view cell maps to the
    // player's coordinates plus its offset from there.
    let (x, y) = (
        i32::from(memory.byte(X_COORD)),
        i32::from(memory.byte(Y_COORD)),
    );
    for (row, column) in sprite_cells(memory) {
        let grid_row = y + row as i32 - VIEW_PLAYER.1 as i32 + AREA_BORDER;
        let grid_column = x + column as i32 - VIEW_PLAYER.0 as i32 + AREA_BORDER;
        if let Some(cell) = usize::try_from(grid_row)
            .ok()
            .and_then(|row| grid.get_mut(row))
            .and_then(|cells| cells.get_mut(usize::try_from(grid_column).ok()?))
        {
            *cell = b'o';
        }
    }
    grid.into_iter()
        .map(|row| String::from_utf8(row).ok())
        .collect()
}

fn towns_visited(memory: &Snapshot) -> u16 {
    let flags = memory.slice(TOWN_VISITED_FLAG, 2);
    u16::from_le_bytes([flags[0], flags[1]])
}

/// The bag's ball stacks. Gen 1 has one bag, so there is no Key Items
/// pocket to list.
fn bag(memory: &Snapshot) -> Result<Bag> {
    let count = usize::from(memory.byte(NUM_BAG_ITEMS));
    if count > MAX_BAG_ITEMS {
        return Err("bag item count is above the bag's capacity".into());
    }
    let entries = memory.slice(BAG_ITEMS, count * 2 + 1);
    if entries[count * 2] != 0xff {
        return Err("bag item list is not terminated".into());
    }
    let (pairs, _) = entries[..count * 2].as_chunks::<2>();
    if pairs.iter().any(|[item, _]| *item == 0 || *item == 0xff) {
        return Err("bag item list holds an empty entry".into());
    }
    Ok(Bag {
        balls: pairs
            .iter()
            .filter(|[item, _]| BALL_ITEMS.contains(item))
            .map(|&[item, count]| ItemCount { item, count })
            .collect(),
        key_items: Vec::new(),
    })
}

fn stats(record: &[u8], offset: usize) -> Stats {
    let word = |at: usize| u16::from_be_bytes([record[offset + at], record[offset + at + 1]]);
    Stats {
        attack: word(0),
        defense: word(2),
        speed: word(4),
        special: word(6),
        special_defense: None,
    }
}

pub(super) fn cursor_line(text: &[String]) -> Option<String> {
    text.iter()
        .find(|line| line.contains('▶'))
        .map(|line| line.trim().to_owned())
}

fn menu(memory: &Snapshot, text: &[String]) -> Option<Menu> {
    let line = text.iter().find(|line| line.contains('▶'))?;
    Some(Menu {
        cursor_line: line.trim().to_owned(),
        current_item: memory.byte(CURRENT_MENU_ITEM),
        max_item: memory.byte(MAX_MENU_ITEM),
    })
}

fn checked(pokemon: Pokemon) -> Result<Pokemon> {
    if pokemon.species.is_none()
        || !(1..=100).contains(&pokemon.level)
        || pokemon.max_hp == 0
        || pokemon.hp > pokemon.max_hp
    {
        return Err("record fails species, level, or HP checks".into());
    }
    Ok(pokemon)
}

fn party(memory: &Snapshot) -> Result<Vec<Pokemon>> {
    let count = usize::from(memory.byte(PARTY_COUNT));
    if count > 6 || memory.byte(PARTY_SPECIES + count as u16) != 0xff {
        return Err("invalid party count or terminator".into());
    }
    let mut party = Vec::with_capacity(count);
    for index in 0..count {
        let record = memory.slice(PARTY_MONS + (index * PARTY_STRUCT) as u16, PARTY_STRUCT);
        if record[0] != memory.byte(PARTY_SPECIES + index as u16) {
            return Err(format!("party slot {} species list mismatch", index + 1).into());
        }
        let nickname = memory.slice(PARTY_NICKS + (index * NAME_BYTES) as u16, NAME_BYTES);
        let pokemon = checked(Pokemon {
            species_index: record[0],
            species: species(record[0]),
            nickname: decode_text(nickname),
            level: record[33],
            hp: u16::from_be_bytes([record[1], record[2]]),
            max_hp: u16::from_be_bytes([record[34], record[35]]),
            status: record[4],
            dvs: Dvs::from_packed([record[27], record[28]]),
            moves: moves(record, 8, 29),
            stats: stats(record, 36),
            experience: Some(u32::from_be_bytes([0, record[14], record[15], record[16]])),
            shiny: None,
            held_item: None,
            egg: false,
        })?;
        // A torn or misread record rarely fits the stat formula.
        let (stat_exp, stored) = super::gen1_party_stats(record);
        if super::gen1_stats_consistent(
            pokemon.species_index,
            pokemon.level,
            &pokemon.dvs,
            stat_exp,
            stored,
        ) != Some(true)
        {
            return Err(format!(
                "party slot {} stats do not fit species, level, DVs, and stat experience",
                index + 1
            )
            .into());
        }
        party.push(pokemon);
    }
    Ok(party)
}

/// Battle structures: species, HP, party slot, status, types, catch rate,
/// moves, DVs, level, max HP, four stats, PP.
fn battle_mon(memory: &Snapshot, address: u16, nick: u16) -> Result<Pokemon> {
    let record = memory.slice(address, 29);
    checked(Pokemon {
        species_index: record[0],
        species: species(record[0]),
        nickname: decode_text(memory.slice(nick, NAME_BYTES)),
        level: record[14],
        hp: u16::from_be_bytes([record[1], record[2]]),
        max_hp: u16::from_be_bytes([record[15], record[16]]),
        status: record[4],
        dvs: Dvs::from_packed([record[12], record[13]]),
        moves: moves(record, 8, 25),
        stats: stats(record, 17),
        experience: None,
        shiny: None,
        held_item: None,
        egg: false,
    })
}

fn battle(memory: &Snapshot) -> Result<Option<Battle>> {
    let kind = match memory.byte(IS_IN_BATTLE) {
        0 => return Ok(None),
        1 => BattleKind::Wild,
        2 => BattleKind::Trainer,
        _ => return Err("battle is ending or in an unrecognized state".into()),
    };
    Ok(Some(Battle {
        kind,
        player: battle_mon(memory, BATTLE_MON, BATTLE_MON_NICK)?,
        opponent: battle_mon(memory, ENEMY_MON, ENEMY_MON_NICK)?,
    }))
}

fn location(memory: &Snapshot) -> Location {
    let map_id = memory.byte(CUR_MAP);
    Location {
        map_group: None,
        map_id,
        map: tables::MAPS[usize::from(map_id)].map(str::to_owned),
        x: memory.byte(X_COORD),
        y: memory.byte(Y_COORD),
    }
}

/// Decode a field from two consecutive samples, recording why it is unknown.
pub(super) fn stable<T: PartialEq>(
    unknown: &mut BTreeMap<String, String>,
    name: &str,
    first: Result<T>,
    second: Result<T>,
) -> Option<T> {
    match (first, second) {
        (Ok(first), Ok(second)) if first == second => Some(second),
        (Ok(_), Ok(_)) => {
            unknown.insert(name.into(), "changed between consecutive frames".into());
            None
        }
        (Err(error), _) | (_, Err(error)) => {
            unknown.insert(name.into(), error.to_string());
            None
        }
    }
}

/// Build an observation from samples taken at the end of two consecutive frames.
pub fn observe(
    rom: Option<&[u8]>,
    previous: &Snapshot,
    current: &Snapshot,
    frame: u64,
) -> Observation {
    let mut unknown = BTreeMap::new();
    let scene = match (scene(previous), scene(current)) {
        (first, second) if first == second => second,
        _ => Scene::Unknown,
    };
    let location = if scene == Scene::OutsideMap {
        unknown.insert("location".into(), "map engine is not active".into());
        None
    } else {
        stable(
            &mut unknown,
            "location",
            Ok(location(previous)),
            Ok(location(current)),
        )
    };
    let player = stable(&mut unknown, "player", player(previous), player(current));
    let party = stable(&mut unknown, "party", party(previous), party(current));
    let battle = stable(&mut unknown, "battle", battle(previous), battle(current)).flatten();
    let screen_text = matches!(scene, Scene::TextOrMenu | Scene::Battle | Scene::OutsideMap)
        .then(|| screen_text(current));
    let bag = stable(&mut unknown, "bag", bag(previous), bag(current));
    let towns_visited = stable(
        &mut unknown,
        "towns_visited",
        Ok(towns_visited(previous)),
        Ok(towns_visited(current)),
    );
    let area = match (scene, rom) {
        (Scene::Overworld, Some(rom)) => area(current, rom),
        _ => None,
    };
    Observation {
        schema_version: SCHEMA_VERSION,
        game_id: "yellow-en-canonical".into(),
        policy: Policy::MemoryAssisted,
        frame,
        scene,
        location,
        player,
        party,
        battle,
        menu: screen_text.as_deref().and_then(|text| menu(current, text)),
        map_view: (scene == Scene::Overworld)
            .then(|| map_view(current))
            .flatten(),
        screen_text,
        unknown,
        // Yellow has no Crystal clock and no Repel step counter at these
        // addresses. Leaving the fields empty is not a failed read.
        time_of_day: None,
        repel_steps: None,
        encounter_kind: None,
        bug_contest: None,
        area,
        bag,
        travel: None,
        grass_swarm: None,
        rate_music: None,
        towns_visited,
        registered_item: None,
        fish_swarm: None,
        facing: None,
        story: None,
        story_facts: None,
        pockets: None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn blank() -> Vec<u8> {
        let mut bytes = vec![0; SNAPSHOT_BYTES];
        let mut set = |address: u16, values: &[u8]| {
            let offset = usize::from(address - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
        };
        set(
            PLAYER_NAME,
            &[0x80 + 13, 0x80 + 8, 0x80 + 2, 0x80 + 10, 0x50],
        );
        set(PLAYER_MONEY, &[0x00, 0x30, 0x00]);
        set(PARTY_SPECIES, &[0xff]);
        set(BAG_ITEMS, &[0xff]);
        set(CUR_MAP, &[0x26]);
        set(CUR_MAP_HEIGHT, &[4, 4]);
        set(UPDATE_SPRITES_ENABLED, &[1]);
        bytes
    }

    pub(crate) fn with_pikachu(mut bytes: Vec<u8>) -> Vec<u8> {
        let mut set = |address: u16, values: &[u8]| {
            let offset = usize::from(address - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
        };
        set(PARTY_COUNT, &[1, 0x54, 0xff]);
        let mut record = [0u8; PARTY_STRUCT];
        record[0] = 0x54;
        record[1..3].copy_from_slice(&19u16.to_be_bytes());
        record[8] = 84;
        record[27] = 0xa7;
        record[28] = 0x3c;
        record[29] = 30;
        record[33] = 5;
        record[34..36].copy_from_slice(&19u16.to_be_bytes());
        // Level 5 stats for these DVs with no stat experience.
        for (slot, value) in [11u16, 8, 14, 11].into_iter().enumerate() {
            record[36 + slot * 2..38 + slot * 2].copy_from_slice(&value.to_be_bytes());
        }
        set(PARTY_MONS, &record);
        set(
            PARTY_NICKS,
            &[0x8f, 0x88, 0x8a, 0x80, 0x82, 0x87, 0x94, 0x50],
        );
        bytes
    }

    #[test]
    fn red_blue_memory_is_read_in_yellow_layout() {
        // Red and Blue keep wPartyCount at 0xd163 and wCurMap at 0xd35e,
        // one byte above Yellow's; wTileMap at 0xc3a0 does not move.
        let mut blue = vec![0u8; SNAPSHOT_BYTES];
        blue[usize::from(0xd163 - WRAM_START)] = 1;
        blue[usize::from(0xd35e - WRAM_START)] = 0x28;
        blue[usize::from(0xc3a0 - WRAM_START)] = 0x7f;
        blue[WRAM_BYTES - 1] = 0x99;
        blue[WRAM_BYTES] = 0x42;
        let yellow = from_red_blue(&Snapshot::new(blue).unwrap());
        assert_eq!(yellow.byte(PARTY_COUNT), 1);
        assert_eq!(yellow.byte(CUR_MAP), 0x28);
        assert_eq!(yellow.byte(TILE_MAP), 0x7f);
        // The stack top and high RAM stay where they are.
        assert_eq!(yellow.byte(0xdfff), 0x99);
        assert_eq!(yellow.byte(HRAM_START), 0x42);
        // Below the shift nothing moves: wJoyIgnore is 0xcd6b in both.
        assert_eq!(yellow.byte(JOY_IGNORE), 0);
        // Blue's sprite 15 is a person, not Yellow's Pikachu.
        let mut bytes = vec![0u8; SNAPSHOT_BYTES];
        let slot = usize::from(SPRITE_STATE_1 - WRAM_START) + 15 * 16;
        bytes[slot] = 1;
        bytes[slot + 4] = 4 * 16 - 4;
        bytes[slot + 6] = 5 * 16;
        let yellow_view = Snapshot::new(bytes.clone()).unwrap();
        assert!(sprite_cells(&yellow_view).is_empty());
        let blue_view = from_red_blue(&Snapshot::new(bytes).unwrap());
        assert!(sprite_cells(&blue_view).contains(&(4, 5)));
    }

    #[test]
    fn the_bag_lists_ball_stacks_only_when_the_list_is_well_formed() {
        let read = |items: &[u8], count: u8| {
            let mut bytes = blank();
            let offset = usize::from(NUM_BAG_ITEMS - WRAM_START);
            bytes[offset] = count;
            bytes[offset + 1..offset + 1 + items.len()].copy_from_slice(items);
            let memory = Snapshot::new(bytes).unwrap();
            observe(None, &memory, &memory, 1)
        };
        // A Potion, five Poke Balls, and two Great Balls.
        let seen = read(&[0x14, 1, 0x04, 5, 0x03, 2, 0xff], 3);
        let bag = seen.bag.unwrap();
        assert_eq!(bag.balls_of(0x04), 5);
        assert_eq!(bag.balls_of(0x03), 2);
        assert_eq!(bag.balls.len(), 2);
        assert!(bag.key_items.is_empty());
        assert_eq!(read(&[0xff], 0).bag.unwrap().balls, vec![]);
        // A count that disagrees with the terminator, or is too large, is
        // an unread bag, not an empty one.
        for (items, count) in [(&[0x04u8, 5, 0xff][..], 2u8), (&[0xff][..], 21)] {
            let seen = read(items, count);
            assert!(seen.bag.is_none());
            assert!(seen.unknown.contains_key("bag"));
        }
    }

    #[test]
    fn the_area_is_the_whole_map_with_its_border_from_the_rom_blocks() {
        // A two by one block map on the Overworld tileset. Block 1 is all
        // path tile 0x00, block 2 has grass 0x52 under its left steps, and
        // block 0, the border, is all wall.
        let mut rom = vec![0xffu8; 0x8000 * 2];
        let blocks = 3 * 0x4000 + 0x100;
        rom[blocks..blocks + 16].fill(0x01);
        rom[blocks + 16..blocks + 32].fill(0x00);
        rom[blocks + 32..blocks + 48].fill(0x00);
        for row in [1, 3] {
            rom[blocks + 32 + row * 4] = 0x52;
        }
        assert!(tables::PASSABLE_TILES[0].contains(&0x00));
        assert!(tables::PASSABLE_TILES[0].contains(&0x52));
        assert!(!tables::PASSABLE_TILES[0].contains(&0x01));
        let mut bytes = blank();
        let mut set = |address: u16, values: &[u8]| {
            let offset = usize::from(address - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
        };
        set(CUR_MAP_TILESET, &[0]);
        set(CUR_MAP_HEIGHT, &[1, 2]);
        set(TILESET_BANK, &[3]);
        set(TILESET_BLOCKS, &0x4100u16.to_le_bytes());
        // Stride is 2 + 6 and there are 1 + 6 rows. The map row is row 3.
        let mut map = vec![0u8; 8 * 7];
        map[3 * 8 + 3] = 1;
        map[3 * 8 + 4] = 2;
        // One block of the connected map above the left block.
        map[2 * 8 + 3] = 1;
        set(OVERWORLD_MAP, &map);
        set(Y_COORD, &[0, 0]);
        let memory = Snapshot::new(bytes).unwrap();
        let seen = observe(Some(&rom), &memory, &memory, 1);
        let area = seen.area.unwrap();
        assert_eq!(area.len(), 14);
        assert!(area.iter().all(|row| row.len() == 16));
        // Map step (x, y) is at row y + 6, column x + 6.
        assert_eq!(&area[6][6..10], "..,.");
        assert_eq!(&area[7][6..10], "..,.");
        assert_eq!(&area[5][6..10], "..##");
        assert_eq!(&area[8][6..10], "####");
        assert_eq!(&area[6][..6], "######");
        // Without the ROM the area is absent, not guessed.
        assert!(observe(None, &memory, &memory, 1).area.is_none());
        // So it is with a block pointer outside the switchable bank, and
        // with block data that runs past the end of the ROM.
        let with = |address: u16, values: &[u8]| {
            let mut bytes = memory.as_bytes().to_vec();
            let offset = usize::from(address - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
            Snapshot::new(bytes).unwrap()
        };
        for pointer in [0x3fffu16, 0x8000] {
            let bad = with(TILESET_BLOCKS, &pointer.to_le_bytes());
            assert!(observe(Some(&rom), &bad, &bad, 1).area.is_none());
        }
        let past = with(TILESET_BANK, &[4]);
        assert!(observe(Some(&rom), &past, &past, 1).area.is_none());
    }

    #[test]
    fn the_following_pikachu_is_not_an_obstacle() {
        let mut bytes = blank();
        let mut sprite = |slot: u16, y: u8, x: u8| {
            let offset = usize::from(SPRITE_STATE_1 + slot * 16 - WRAM_START);
            bytes[offset] = 1;
            bytes[offset + 2] = 0;
            bytes[offset + 4] = y;
            bytes[offset + 6] = x;
        };
        // A person one step right of the player, Pikachu one step left.
        sprite(1, 60, 80);
        sprite(15, 60, 48);
        let memory = Snapshot::new(bytes).unwrap();
        let cells = sprite_cells(&memory);
        assert!(!cells.is_empty());
        assert!(cells.iter().all(|cell| *cell == (4, 5)), "{cells:?}");
    }

    #[test]
    fn decodes_text_and_rejects_unterminated_or_unmapped_bytes() {
        assert_eq!(
            decode_text(&[0x8f, 0xa8, 0xe7, 0xf7, 0x50]).unwrap(),
            "Pi!1"
        );
        assert!(decode_text(&[0x80, 0x81]).is_none());
        assert!(decode_text(&[0x80, 0x01, 0x50]).is_none());
    }

    #[test]
    fn reports_empty_party_before_the_starter_and_exact_dvs_after() {
        let empty = Snapshot::new(blank()).unwrap();
        let observation = observe(None, &empty, &empty, 10);
        assert_eq!(observation.party, Some(vec![]));
        assert_eq!(observation.scene, Scene::Overworld);
        assert_eq!(observation.player.unwrap().money, 3000);
        assert_eq!(
            observation.location.unwrap().map.as_deref(),
            Some("REDS_HOUSE_2F")
        );
        assert!(observation.unknown.is_empty(), "{:?}", observation.unknown);
        assert!(observation.time_of_day.is_none());
        assert!(observation.repel_steps.is_none());
        assert!(observation.encounter_kind.is_none());
        assert!(observation.bug_contest.is_none());

        let got = Snapshot::new(with_pikachu(blank())).unwrap();
        let party = observe(None, &got, &got, 11).party.unwrap();
        assert_eq!(party[0].species.as_deref(), Some("Pikachu"));
        assert_eq!(party[0].nickname.as_deref(), Some("PIKACHU"));
        assert_eq!(party[0].dvs, Dvs::from_packed([0xa7, 0x3c]));
        assert_eq!(party[0].moves.pp[0], 30);
    }

    #[test]
    fn disagreeing_or_malformed_samples_stay_unknown() {
        let before = Snapshot::new(blank()).unwrap();
        let after = Snapshot::new(with_pikachu(blank())).unwrap();
        let observation = observe(None, &before, &after, 12);
        assert!(observation.party.is_none());
        assert_eq!(
            observation.unknown["party"],
            "changed between consecutive frames"
        );

        let mut bytes = with_pikachu(blank());
        bytes[usize::from(PARTY_MONS - WRAM_START) + 41] += 3; // Speed off the formula
        let torn = Snapshot::new(bytes).unwrap();
        let observation = observe(None, &torn, &torn, 13);
        assert!(observation.party.is_none());
        assert!(observation.unknown["party"].contains("stats do not fit"));

        let mut bytes = with_pikachu(blank());
        bytes[usize::from(PARTY_MONS - WRAM_START) + 33] = 0; // level 0
        let broken = Snapshot::new(bytes).unwrap();
        let observation = observe(None, &broken, &broken, 13);
        assert!(observation.party.is_none());
        assert!(observation.unknown.contains_key("party"));

        let mut bytes = blank();
        bytes[usize::from(IS_IN_BATTLE - WRAM_START)] = 0xff;
        let ending = Snapshot::new(bytes).unwrap();
        let observation = observe(None, &ending, &ending, 14);
        assert_eq!(observation.scene, Scene::Unknown);
        assert!(observation.unknown.contains_key("battle"));
        assert!(Snapshot::new(vec![0; 10]).is_err());
    }

    #[test]
    fn title_and_intro_screens_do_not_report_stale_map_positions() {
        let mut bytes = blank();
        bytes[usize::from(CUR_MAP_HEIGHT - WRAM_START)] = 0;
        let intro = Snapshot::new(bytes).unwrap();
        let observation = observe(None, &intro, &intro, 15);
        assert_eq!(observation.scene, Scene::OutsideMap);
        assert!(observation.location.is_none());
        assert!(observation.unknown.contains_key("location"));
        assert!(observation.screen_text.is_some());
    }
}
