//! Memory-assisted Crystal 1.1 observation from WRAM/HRAM snapshots.
//!
//! Addresses come from pret/pokecrystal's published symbols
//! (pokecrystal11.sym, symbols branch cc6fc04f19c645f5c40f64f8d88b2ab42c7bdde8),
//! which targets the exact ROM this adapter accepts. The snapshot holds WRAM
//! bank 1 at D000-DFFF. Fields must agree across two consecutive frames.

use super::{
    Dvs, gen2_shiny,
    methods::FishSwarm,
    observe::{Snapshot, cursor_line, decode_text, screen_rows, stable},
    tables,
};
use crate::{
    Result,
    observation::{
        AREA_BORDER, AREA_CUT_TREE, AREA_HEADBUTT_TREE, AREA_WATER, Bag, Battle, BattleKind,
        EncounterKind, Facing, ItemCount, Location, Menu, Moves, Observation, Player, Pokemon,
        Policy, RateMusic, SCHEMA_VERSION, Scene, Stats, Story, TimeOfDay, Travel,
    },
};
use std::collections::BTreeMap;

const TILE_MAP: u16 = 0xc4a0;
const BATTLE_MON: u16 = 0xc62c;
const MENU_CURSOR_Y: u16 = 0xcfa9;
const ENEMY_MON: u16 = 0xd206;
const BATTLE_MODE: u16 = 0xd22d;
/// `wBattleType`. 0 normal, 4 fish, 5 roaming, 6 contest, 8 tree.
const BATTLE_TYPE: u16 = 0xd230;
/// `wBugContestMinsRemaining` and `wBugContestSecsRemaining`.
const BUG_CONTEST_MINS: u16 = 0xd46c;
const BUG_CONTEST_SECS: u16 = 0xd46d;
const MAP_STATUS: u16 = 0xd432;
const SCRIPT_RUNNING: u16 = 0xd438;
const PLAYER_ID: u16 = 0xd47b;
const PLAYER_NAME: u16 = 0xd47d;
const MONEY: u16 = 0xd84e;
const JOHTO_BADGES: u16 = 0xd857;
const MAP_GROUP: u16 = 0xdcb5;
const MAP_NUMBER: u16 = 0xdcb6;
const Y_COORD: u16 = 0xdcb7;
const X_COORD: u16 = 0xdcb8;
/// `wTimeOfDay` in the pinned symbols. 0 morning, 1 day, 2 night.
/// 3 is darkness (a palette), not a fourth grass column.
const TIME_OF_DAY: u16 = 0xd269;
/// `wRepelEffect`. Remaining steps. Zero means Repel is off.
const REPEL_EFFECT: u16 = 0xdca1;
const PARTY_COUNT: u16 = 0xdcd7;
const PARTY_SPECIES: u16 = 0xdcd8;
const PARTY_MONS: u16 = 0xdcdf;
const PARTY_NICKS: u16 = 0xde41;
const PARTY_MON: usize = 48;
const OVERWORLD_MAP_BLOCKS: u16 = 0xc800;
const OVERWORLD_MAP_BLOCKS_END: u16 = 0xcd14;
const OBJECT_STRUCTS: u16 = 0xd4d6;
const OBJECT_LENGTH: u16 = 0x28;
const MAP_MUSIC: u16 = 0xc2c0;
const PLAYER_STATE: u16 = 0xd95d;
const SWARM_FLAGS: u16 = 0xdc20;
const REGISTERED_ITEM: u16 = 0xd95c;
const DAILY_FLAGS_1: u16 = 0xdc1e;
/// `DAILYFLAGS1_FISH_SWARM_F` is bit 2 (pret constants/ram_constants.asm).
const DAILYFLAGS1_FISH_SWARM: u8 = 1 << 2;
const FISHING_SWARM_FLAG: u16 = 0xdfce;
const YANMA_MAP: u16 = 0xdc5a;
const DUNSPARCE_MAP: u16 = 0xdfcc;
// pret constants/ram_constants.asm and constants/music_constants.asm at the
// tables pin.
const SWARMFLAGS_DUNSPARCE_SWARM: u8 = 1 << 2;
const SWARMFLAGS_YANMA_SWARM: u8 = 1 << 3;
const MUSIC_RUINS_OF_ALPH_RADIO: u8 = 0x4b;
const MUSIC_POKEMON_LULLABY: u8 = 0x50;
const MUSIC_POKEMON_MARCH: u8 = 0x51;
const MAP_HEIGHT: u16 = 0xd19e;
const MAP_WIDTH: u16 = 0xd19f;
/// `wNumBalls`, then `wBalls`: item and quantity pairs ended by 0xff.
const NUM_BALLS: u16 = 0xd8d7;
const BALLS: u16 = 0xd8d8;
/// `MAX_BALLS` in pret constants/item_data_constants.asm at the tables pin.
const MAX_BALLS: usize = 12;
/// `wNumKeyItems`, then `wKeyItems`: one item per byte, ended by 0xff.
const NUM_KEY_ITEMS: u16 = 0xd8bc;
const KEY_ITEMS: u16 = 0xd8bd;
/// `MAX_KEY_ITEMS` in the same file.
const MAX_KEY_ITEMS: usize = 25;
const COLLISION_BANK: u16 = 0xd1df;
const COLLISION_ADDRESS: u16 = 0xd1e0;
const COLL_LONG_GRASS: u8 = 0x14;
const COLL_TALL_GRASS: u8 = 0x18;
/// pret `COLL_CUT_TREE`, the tile `CheckMapForSomethingToCut` accepts.
const COLL_CUT_TREE: u8 = 0x12;
/// pret `wEventFlags` and `wFarfetchdPosition` in the pinned symbol file.
const EVENT_FLAGS: u16 = 0xda72;
const FARFETCHD_POSITION: u16 = 0xd964;
const EVENT_GOT_HM01_CUT: u16 = 0x10;
const EVENT_GAVE_MYSTERY_EGG_TO_ELM: u16 = 0x1f;
const EVENT_HERDED_FARFETCHD: u16 = 0x29;
const EVENT_CLEARED_SLOWPOKE_WELL: u16 = 0x2b;
const EVENT_GOT_TOGEPI_EGG: u16 = 0x2d;
const EVENT_GOT_TM02_HEADBUTT: u16 = 0x5f;
const EVENT_AZALEA_TOWN_SLOWPOKETAIL_ROCKET: u16 = 0x6fa;

fn story(memory: &Snapshot) -> Result<Story> {
    let set = |event: u16| memory.byte(EVENT_FLAGS + event / 8) & (1 << (event % 8)) != 0;
    Ok(Story {
        gave_mystery_egg: set(EVENT_GAVE_MYSTERY_EGG_TO_ELM),
        got_togepi_egg: set(EVENT_GOT_TOGEPI_EGG),
        kurt_left_for_well: set(EVENT_AZALEA_TOWN_SLOWPOKETAIL_ROCKET),
        cleared_slowpoke_well: set(EVENT_CLEARED_SLOWPOKE_WELL),
        herded_farfetchd: set(EVENT_HERDED_FARFETCHD),
        got_hm_cut: set(EVENT_GOT_HM01_CUT),
        got_tm_headbutt: set(EVENT_GOT_TM02_HEADBUTT),
        farfetchd_position: memory.byte(FARFETCHD_POSITION),
    })
}

/// pret `COLL_HEADBUTT_TREE`, the tile `CheckHeadbuttTreeTile` accepts.
const COLL_HEADBUTT_TREE: u8 = 0x15;
/// pret `wPlayerDirection`: the player object's direction byte.
const PLAYER_DIRECTION: u16 = 0xd4de;

/// `WATER_TILE` in pret `data/collision/collision_permissions.asm`: every id
/// in 0x20..=0x3f and 0xc0..=0xcf except 0x23, 0x27, 0x2b, and 0x2f, which
/// are land. A rod
/// works on exactly these (`FishFunction`).
fn water_tile(collision: u8) -> bool {
    match collision {
        0x23 | 0x27 | 0x2b | 0x2f => false,
        0x20..=0x3f | 0xc0..=0xcf => true,
        _ => false,
    }
}

/// The facing bits of the direction byte: `OW_DOWN` 0, `OW_UP` 4, `OW_LEFT`
/// 8, `OW_RIGHT` 12. The low two bits are the step frame.
fn facing(memory: &Snapshot) -> Result<Facing> {
    Ok(match memory.byte(PLAYER_DIRECTION) & 0x0c {
        0 => Facing::Down,
        4 => Facing::Up,
        8 => Facing::Left,
        _ => Facing::Right,
    })
}
/// Map blocks carry a three-block border on each side (six steps).
const BORDER_STEPS: i32 = AREA_BORDER;
const NAME_BYTES: usize = 11;
/// MAPSTATUS_HANDLE: the map engine is running the overworld.
const MAP_HANDLE: u8 = 2;

fn species(index: u8) -> Option<String> {
    tables::CRYSTAL_SPECIES
        .get(usize::from(index))
        .filter(|name| !name.is_empty())
        .map(|name| (*name).to_owned())
}

fn map_name(group: u8, number: u8) -> Option<String> {
    tables::CRYSTAL_MAPS
        .iter()
        .find(|(g, n, _)| *g == group && *n == number)
        .map(|(_, _, name)| (*name).to_owned())
}

fn scene(memory: &Snapshot) -> Scene {
    match memory.byte(BATTLE_MODE) {
        0 => {}
        1 | 2 => return Scene::Battle,
        _ => return Scene::Unknown,
    }
    if memory.byte(MAP_STATUS) != MAP_HANDLE {
        return Scene::OutsideMap;
    }
    // Text, menus, and movement all run as scripts in Crystal; they are not
    // separated yet, so any running script is reported as scripted.
    if memory.byte(SCRIPT_RUNNING) != 0 {
        return Scene::Scripted;
    }
    Scene::Overworld
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([bytes[at], bytes[at + 1]])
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

fn moves(ids: &[u8], pp: &[u8]) -> Moves {
    let mut result = Moves {
        ids: [0; 4],
        pp: [0; 4],
    };
    result.ids.copy_from_slice(&ids[..4]);
    for (slot, value) in pp[..4].iter().enumerate() {
        result.pp[slot] = value & 0x3f;
    }
    result
}

/// Party records: species, item, moves, ID, experience, stat experience,
/// DVs (21), PP (23), happiness, Pokerus, caught data, level (31), status,
/// HP (34), max HP (36), Attack, Defense, Speed, Special Attack, Special Defense.
fn party(memory: &Snapshot) -> Result<Vec<Pokemon>> {
    let count = usize::from(memory.byte(PARTY_COUNT));
    if count > 6 || memory.byte(PARTY_SPECIES + count as u16) != 0xff {
        return Err("invalid party count or terminator".into());
    }
    let mut party = Vec::with_capacity(count);
    for index in 0..count {
        let record = memory.slice(PARTY_MONS + (index * PARTY_MON) as u16, PARTY_MON);
        // The species list names an Egg as `EGG`, and its record holds
        // the species that will hatch.
        let listed = memory.byte(PARTY_SPECIES + index as u16);
        let egg = listed == crate::game::CRYSTAL_EGG;
        if record[0] != listed && !egg {
            return Err(format!("party slot {} species list mismatch", index + 1).into());
        }
        let dvs = Dvs::from_packed([record[21], record[22]]);
        let nickname = memory.slice(PARTY_NICKS + (index * NAME_BYTES) as u16, NAME_BYTES);
        party.push(checked(Pokemon {
            species_index: record[0],
            species: species(record[0]),
            nickname: decode_text(nickname),
            level: record[31],
            hp: word(record, 34),
            max_hp: word(record, 36),
            status: record[32],
            dvs,
            moves: moves(&record[2..6], &record[23..27]),
            stats: Stats {
                attack: word(record, 38),
                defense: word(record, 40),
                speed: word(record, 42),
                special: word(record, 44),
                special_defense: Some(word(record, 46)),
            },
            experience: Some(u32::from_be_bytes([0, record[8], record[9], record[10]])),
            shiny: Some(gen2_shiny(&dvs)),
            held_item: Some(record[1]),
            egg,
        })?);
    }
    Ok(party)
}

/// Battle records: species, item, moves, DVs (6), PP (8), happiness, level
/// (13), status (14), HP (16), max HP (18), Attack, Defense, Speed, Special
/// Attack, Special Defense.
fn battle_mon(memory: &Snapshot, address: u16) -> Result<Pokemon> {
    let record = memory.slice(address, 30);
    let dvs = Dvs::from_packed([record[6], record[7]]);
    checked(Pokemon {
        species_index: record[0],
        species: species(record[0]),
        nickname: None,
        level: record[13],
        hp: word(record, 16),
        max_hp: word(record, 18),
        status: record[14],
        dvs,
        moves: moves(&record[2..6], &record[8..12]),
        stats: Stats {
            attack: word(record, 20),
            defense: word(record, 22),
            speed: word(record, 24),
            special: word(record, 26),
            special_defense: Some(word(record, 28)),
        },
        experience: None,
        shiny: Some(gen2_shiny(&dvs)),
        held_item: Some(record[1]),
        egg: false,
    })
}

fn battle(memory: &Snapshot) -> Result<Option<Battle>> {
    let kind = match memory.byte(BATTLE_MODE) {
        0 => return Ok(None),
        1 => BattleKind::Wild,
        2 => BattleKind::Trainer,
        _ => return Err("battle mode is not recognized".into()),
    };
    Ok(Some(Battle {
        kind,
        player: player_side(memory)?,
        opponent: battle_mon(memory, ENEMY_MON)?,
    }))
}

/// The battle struct's player side is copied when the lead is sent out.
/// Until that byte is filled, the party lead is the Pokemon that will fight.
fn player_side(memory: &Snapshot) -> Result<Pokemon> {
    if memory.byte(BATTLE_MON) == 0 {
        return party(memory)?
            .into_iter()
            .next()
            .ok_or("no party lead to send out".into());
    }
    battle_mon(memory, BATTLE_MON)
}

fn player(memory: &Snapshot) -> Result<Player> {
    let name = decode_text(memory.slice(PLAYER_NAME, NAME_BYTES)).ok_or("unterminated name")?;
    let money = memory.slice(MONEY, 3);
    Ok(Player {
        name,
        trainer_id: word(memory.slice(PLAYER_ID, 2), 0),
        // Gen 2 stores money as a 3-byte big-endian binary number.
        money: u32::from_be_bytes([0, money[0], money[1], money[2]]),
        badges: memory.byte(JOHTO_BADGES),
    })
}

fn time_of_day(memory: &Snapshot) -> Result<TimeOfDay> {
    match memory.byte(TIME_OF_DAY) {
        0 => Ok(TimeOfDay::Morning),
        1 => Ok(TimeOfDay::Day),
        2 => Ok(TimeOfDay::Night),
        _ => Err("time of day is not morning, day, or night".into()),
    }
}

fn repel_steps(memory: &Snapshot) -> Result<u8> {
    Ok(memory.byte(REPEL_EFFECT))
}

fn encounter_kind(memory: &Snapshot) -> Result<EncounterKind> {
    // Values are the `const_def` order in pret constants/battle_constants.asm
    // at e058e4f50b3bbf7377e036b81c25a72c54656c5c, the tables pin.
    match memory.byte(BATTLE_TYPE) {
        0 => Ok(EncounterKind::Normal),
        4 => Ok(EncounterKind::Fish),
        5 => Ok(EncounterKind::Roaming),
        6 => Ok(EncounterKind::Contest),
        8 => Ok(EncounterKind::Tree),
        1 | 2 | 3 | 7 | 9 | 10 | 11 | 12 => Ok(EncounterKind::Other),
        _ => Err("battle type is not a known Crystal kind".into()),
    }
}

fn travel(memory: &Snapshot) -> Result<Travel> {
    match memory.byte(PLAYER_STATE) {
        0 => Ok(Travel::OnFoot),
        1 => Ok(Travel::Bike),
        2 => Ok(Travel::Other),
        4 | 8 => Ok(Travel::Surf),
        _ => Err("player state is not a known Crystal value".into()),
    }
}

/// pret engine/overworld/wildmons.asm, `_SwarmWildmonCheck`: a swarm table
/// is used when its flag is set and its stored map is the current map. The
/// game also needs that map in the swarm table. A phone call sets the map,
/// and only to the two maps that table lists.
fn grass_swarm(memory: &Snapshot) -> Result<bool> {
    let here = memory.slice(MAP_GROUP, 2);
    let flags = memory.byte(SWARM_FLAGS);
    Ok(
        (flags & SWARMFLAGS_DUNSPARCE_SWARM != 0 && memory.slice(DUNSPARCE_MAP, 2) == here)
            || (flags & SWARMFLAGS_YANMA_SWARM != 0 && memory.slice(YANMA_MAP, 2) == here),
    )
}

/// pret engine/events/fish.asm, `GetFishGroupIndex`: a fishing swarm counts
/// only while today's flag is set. The value is `FISHSWARM_*` from pret
/// constants/script_constants.asm.
fn fish_swarm(memory: &Snapshot) -> Result<FishSwarm> {
    if memory.byte(DAILY_FLAGS_1) & DAILYFLAGS1_FISH_SWARM == 0 {
        return Ok(FishSwarm::None);
    }
    match memory.byte(FISHING_SWARM_FLAG) {
        0 => Ok(FishSwarm::None),
        1 => Ok(FishSwarm::Qwilfish),
        2 => Ok(FishSwarm::Remoraid),
        _ => Err("fishing swarm is not a known Crystal value".into()),
    }
}

/// pret `ApplyMusicEffectOnEncounterRate`: the rate is doubled or halved.
fn rate_music(memory: &Snapshot) -> Result<RateMusic> {
    Ok(match memory.byte(MAP_MUSIC) {
        MUSIC_POKEMON_MARCH | MUSIC_RUINS_OF_ALPH_RADIO => RateMusic::Doubled,
        MUSIC_POKEMON_LULLABY => RateMusic::Halved,
        _ => RateMusic::Normal,
    })
}

fn bug_contest(memory: &Snapshot) -> Result<bool> {
    // The countdown ticks, so two frames are stable when they agree that
    // time remains, not when the displayed minute is identical.
    let minutes = memory.byte(BUG_CONTEST_MINS);
    let seconds = memory.byte(BUG_CONTEST_SECS);
    Ok(minutes != 0 || seconds != 0)
}

fn location(memory: &Snapshot) -> Location {
    let (group, number) = (memory.byte(MAP_GROUP), memory.byte(MAP_NUMBER));
    Location {
        map_group: Some(group),
        map_id: number,
        map: map_name(group, number),
        x: memory.byte(X_COORD),
        y: memory.byte(Y_COORD),
    }
}

/// Walkability of the 10 by 9 steps around the player, in the same format as
/// Yellow's map view. Each step is a quadrant of a 4 by 4 tile block; its
/// collision id comes from the tileset's collision table in the ROM, and the
/// game's permission table decides land, water, or wall.
fn map_view(memory: &Snapshot, rom: &[u8]) -> Option<Vec<String>> {
    let width = usize::from(memory.byte(MAP_WIDTH));
    if width == 0 {
        return None;
    }
    let stride = width + 6;
    let bank = usize::from(memory.byte(COLLISION_BANK));
    let address = usize::from(u16::from_le_bytes([
        memory.byte(COLLISION_ADDRESS),
        memory.byte(COLLISION_ADDRESS + 1),
    ]));
    if !(0x4000..0x8000).contains(&address) {
        return None;
    }
    let table = bank * 0x4000 + address - 0x4000;
    let blocks = memory.slice(
        OVERWORLD_MAP_BLOCKS,
        usize::from(OVERWORLD_MAP_BLOCKS_END - OVERWORLD_MAP_BLOCKS),
    );
    let (px, py) = (
        i32::from(memory.byte(X_COORD)),
        i32::from(memory.byte(Y_COORD)),
    );
    let mut grid = [[b'#'; 10]; 9];
    for (row, cells) in grid.iter_mut().enumerate() {
        for (column, cell) in cells.iter_mut().enumerate() {
            let gx = px + column as i32 - 4 + BORDER_STEPS;
            let gy = py + row as i32 - 4 + BORDER_STEPS;
            if gx < 0 || gy < 0 {
                continue;
            }
            let index = (gy as usize / 2) * stride + gx as usize / 2;
            let Some(&block) = blocks.get(index) else {
                continue;
            };
            let offset = table + usize::from(block) * 4 + (gy as usize % 2) * 2 + gx as usize % 2;
            let Some(&collision) = rom.get(offset) else {
                continue;
            };
            if tables::CRYSTAL_LAND[usize::from(collision)] {
                *cell = if collision == COLL_LONG_GRASS || collision == COLL_TALL_GRASS {
                    b','
                } else {
                    b'.'
                };
            }
        }
    }
    // Object structs keep map coordinates offset by 4; slot 0 is the player.
    for slot in 1..13u16 {
        let object = memory.slice(OBJECT_STRUCTS + slot * OBJECT_LENGTH, 0x14);
        if object[0] == 0 {
            continue;
        }
        let column = i32::from(object[0x10]) - 4 - px + 4;
        let row = i32::from(object[0x11]) - 4 - py + 4;
        if (0..10).contains(&column) && (0..9).contains(&row) {
            grid[row as usize][column as usize] = b'o';
        }
    }
    grid[4][4] = b'@';
    Some(
        grid.iter()
            .map(|row| String::from_utf8_lossy(row).into_owned())
            .collect(),
    )
}

/// The whole loaded map with its border, in the map view's marks. The game
/// keeps every block of the current map in `wOverworldMapBlocks`, and a
/// connected map's edge strip is loaded into the border.
fn area(memory: &Snapshot, rom: &[u8]) -> Option<Vec<String>> {
    let width = usize::from(memory.byte(MAP_WIDTH));
    let height = usize::from(memory.byte(MAP_HEIGHT));
    if width == 0 || height == 0 {
        return None;
    }
    let stride = width + 6;
    let blocks = memory.slice(
        OVERWORLD_MAP_BLOCKS,
        usize::from(OVERWORLD_MAP_BLOCKS_END - OVERWORLD_MAP_BLOCKS),
    );
    if stride * (height + 6) > blocks.len() {
        return None;
    }
    let bank = usize::from(memory.byte(COLLISION_BANK));
    let address = usize::from(u16::from_le_bytes([
        memory.byte(COLLISION_ADDRESS),
        memory.byte(COLLISION_ADDRESS + 1),
    ]));
    if !(0x4000..0x8000).contains(&address) {
        return None;
    }
    let table = bank * 0x4000 + address - 0x4000;
    let (columns, rows) = (stride * 2, (height + 6) * 2);
    let mut grid = vec![vec![b'#'; columns]; rows];
    for (gy, cells) in grid.iter_mut().enumerate() {
        for (gx, cell) in cells.iter_mut().enumerate() {
            let block = blocks[(gy / 2) * stride + gx / 2];
            let offset = table + usize::from(block) * 4 + (gy % 2) * 2 + gx % 2;
            let Some(&collision) = rom.get(offset) else {
                continue;
            };
            if tables::CRYSTAL_LAND[usize::from(collision)] {
                *cell = if collision == COLL_LONG_GRASS || collision == COLL_TALL_GRASS {
                    b','
                } else {
                    b'.'
                };
            } else if collision == COLL_HEADBUTT_TREE {
                *cell = AREA_HEADBUTT_TREE;
            } else if collision == COLL_CUT_TREE {
                *cell = AREA_CUT_TREE;
            } else if water_tile(collision) {
                *cell = AREA_WATER;
            }
        }
    }
    for slot in 1..13u16 {
        let object = memory.slice(OBJECT_STRUCTS + slot * OBJECT_LENGTH, 0x14);
        if object[0] == 0 {
            continue;
        }
        let column = i32::from(object[0x10]) - 4 + BORDER_STEPS;
        let row = i32::from(object[0x11]) - 4 + BORDER_STEPS;
        if (0..columns as i32).contains(&column) && (0..rows as i32).contains(&row) {
            grid[row as usize][column as usize] = b'o';
        }
    }
    Some(
        grid.iter()
            .map(|row| String::from_utf8_lossy(row).into_owned())
            .collect(),
    )
}

/// The Balls and Key Items pockets. In each, the count, every entry, and the
/// 0xff terminator must fit.
fn bag(memory: &Snapshot) -> Result<Bag> {
    let count = usize::from(memory.byte(NUM_BALLS));
    if count > MAX_BALLS {
        return Err("ball pocket count is out of range".into());
    }
    let pocket = memory.slice(BALLS, MAX_BALLS * 2 + 1);
    if pocket[count * 2] != 0xff {
        return Err("ball pocket has no terminator after its count".into());
    }
    let mut balls = Vec::with_capacity(count);
    for pair in pocket[..count * 2].as_chunks::<2>().0 {
        if pair[0] == 0 || pair[0] == 0xff || pair[1] == 0 || pair[1] > 99 {
            return Err("ball pocket entry is not an item and a quantity".into());
        }
        balls.push(ItemCount {
            item: pair[0],
            count: pair[1],
        });
    }
    let count = usize::from(memory.byte(NUM_KEY_ITEMS));
    if count > MAX_KEY_ITEMS {
        return Err("key item pocket count is out of range".into());
    }
    let pocket = memory.slice(KEY_ITEMS, MAX_KEY_ITEMS + 1);
    if pocket[count] != 0xff
        || pocket[..count]
            .iter()
            .any(|&item| item == 0 || item == 0xff)
    {
        return Err("key item pocket does not end after its count".into());
    }
    Ok(Bag {
        balls,
        key_items: pocket[..count].to_vec(),
    })
}

/// Build a Crystal observation from samples ending two consecutive frames.
/// Without the ROM the map view is reported unknown.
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
    let time_of_day = stable(
        &mut unknown,
        "time_of_day",
        time_of_day(previous),
        time_of_day(current),
    );
    let repel_steps = stable(
        &mut unknown,
        "repel_steps",
        repel_steps(previous),
        repel_steps(current),
    );
    let encounter_kind = stable(
        &mut unknown,
        "encounter_kind",
        encounter_kind(previous),
        encounter_kind(current),
    );
    let bug_contest = stable(
        &mut unknown,
        "bug_contest",
        bug_contest(previous),
        bug_contest(current),
    );
    let screen_text = Some(screen_rows(current.slice(TILE_MAP, 20 * 18)));
    let menu = screen_text
        .as_deref()
        .and_then(cursor_line)
        .map(|cursor_line| Menu {
            cursor_line,
            current_item: current.byte(MENU_CURSOR_Y),
            max_item: 0,
        });
    let bag = stable(&mut unknown, "bag", bag(previous), bag(current));
    let travel = stable(&mut unknown, "travel", travel(previous), travel(current));
    let grass_swarm = stable(
        &mut unknown,
        "grass_swarm",
        grass_swarm(previous),
        grass_swarm(current),
    );
    let rate_music = stable(
        &mut unknown,
        "rate_music",
        rate_music(previous),
        rate_music(current),
    );
    let registered_item = stable(
        &mut unknown,
        "registered_item",
        Ok(previous.byte(REGISTERED_ITEM)),
        Ok(current.byte(REGISTERED_ITEM)),
    );
    let fish_swarm = stable(
        &mut unknown,
        "fish_swarm",
        fish_swarm(previous),
        fish_swarm(current),
    );
    let facing = stable(&mut unknown, "facing", facing(previous), facing(current));
    let story = stable(&mut unknown, "story", story(previous), story(current));
    let story_facts = super::crystal_facts::read_story_facts(previous, current);
    if story_facts.flags.len() < super::crystal_facts::CRYSTAL_FLAGS.len() {
        unknown.insert(
            "story_facts.flags".into(),
            "one or more story flags changed between frames".into(),
        );
    }
    if story_facts.johto_badges.is_none() {
        unknown.insert(
            "story_facts.johto_badges".into(),
            "changed between frames".into(),
        );
    }
    if story_facts.kanto_badges.is_none() {
        unknown.insert(
            "story_facts.kanto_badges".into(),
            "changed between frames".into(),
        );
    }
    if story_facts.pokegear_flags.is_none() {
        unknown.insert(
            "story_facts.pokegear_flags".into(),
            "changed between frames".into(),
        );
    }
    if story_facts.indigo_fly_unlocked.is_none() {
        unknown.insert(
            "story_facts.indigo_fly_unlocked".into(),
            "changed between frames".into(),
        );
    }
    if story_facts.weekday.is_none() {
        unknown.insert(
            "story_facts.weekday".into(),
            "invalid or changed weekday".into(),
        );
    }
    let pockets = super::crystal_facts::read_pockets(previous, current);
    for (name, present) in [
        ("pockets.items", pockets.items.is_some()),
        ("pockets.key_items", pockets.key_items.is_some()),
        ("pockets.balls", pockets.balls.is_some()),
        ("pockets.tm_hms", pockets.tm_hms.is_some()),
    ] {
        if !present {
            unknown.insert(
                name.into(),
                "pocket failed checks or changed between frames".into(),
            );
        }
    }
    let story_facts = Some(story_facts);
    let pockets = Some(pockets);
    let area = match (scene, rom) {
        (Scene::Overworld, Some(rom)) => area(current, rom),
        _ => None,
    };
    let map_view = match (scene, rom) {
        (Scene::Overworld, Some(rom)) => map_view(current, rom),
        (Scene::Overworld, None) => {
            unknown.insert("map_view".into(), "the session ROM is not available".into());
            None
        }
        _ => None,
    };
    Observation {
        schema_version: SCHEMA_VERSION,
        game_id: super::Game::Crystal.id().into(),
        policy: Policy::MemoryAssisted,
        frame,
        scene,
        location,
        player,
        party,
        battle,
        screen_text,
        menu,
        map_view,
        unknown,
        time_of_day,
        repel_steps,
        encounter_kind,
        bug_contest,
        area,
        bag,
        travel,
        grass_swarm,
        rate_music,
        towns_visited: None,
        registered_item,
        fish_swarm,
        facing,
        story,
        story_facts,
        pockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::observe::{SNAPSHOT_BYTES, WRAM_START};

    fn snapshot(edit: impl Fn(&mut dyn FnMut(u16, &[u8]))) -> Snapshot {
        let mut bytes = vec![0u8; SNAPSHOT_BYTES];
        let mut set = |address: u16, values: &[u8]| {
            let offset = usize::from(address - WRAM_START);
            bytes[offset..offset + values.len()].copy_from_slice(values);
        };
        set(MAP_STATUS, &[MAP_HANDLE]);
        set(MAP_GROUP, &[24, 5]);
        set(PLAYER_NAME, &[0x8f, 0xb4, 0xa4, 0xae, 0x50]);
        set(PARTY_SPECIES, &[0xff]);
        set(BALLS, &[0xff]);
        set(KEY_ITEMS, &[0xff]);
        edit(&mut set);
        Snapshot::new(bytes).unwrap()
    }

    #[test]
    fn reads_travel_swarm_and_the_music_rate() {
        fn read(edit: impl Fn(&mut dyn FnMut(u16, &[u8]))) -> Observation {
            let memory = snapshot(edit);
            observe(None, &memory, &memory, 1)
        }
        let plain = read(|_| {});
        assert_eq!(plain.travel, Some(Travel::OnFoot));
        assert_eq!(plain.grass_swarm, Some(false));
        assert_eq!(plain.rate_music, Some(RateMusic::Normal));

        for (state, travel) in [
            (1u8, Travel::Bike),
            (2, Travel::Other),
            (4, Travel::Surf),
            (8, Travel::Surf),
        ] {
            let seen = read(|set| set(PLAYER_STATE, &[state]));
            assert_eq!(seen.travel, Some(travel), "state {state}");
        }
        let odd = read(|set| set(PLAYER_STATE, &[3]));
        assert_eq!(odd.travel, None);
        assert!(odd.unknown.contains_key("travel"));

        // The test map is group 24, number 5. A swarm counts only with its
        // flag set and its stored map equal to the current one.
        let dunsparce = read(|set| {
            set(SWARM_FLAGS, &[SWARMFLAGS_DUNSPARCE_SWARM]);
            set(DUNSPARCE_MAP, &[24, 5]);
        });
        assert_eq!(dunsparce.grass_swarm, Some(true));
        let yanma = read(|set| {
            set(SWARM_FLAGS, &[SWARMFLAGS_YANMA_SWARM]);
            set(YANMA_MAP, &[24, 5]);
        });
        assert_eq!(yanma.grass_swarm, Some(true));
        let elsewhere = read(|set| {
            set(
                SWARM_FLAGS,
                &[SWARMFLAGS_DUNSPARCE_SWARM | SWARMFLAGS_YANMA_SWARM],
            );
            set(DUNSPARCE_MAP, &[24, 6]);
            set(YANMA_MAP, &[10, 5]);
        });
        assert_eq!(elsewhere.grass_swarm, Some(false));
        let no_flag = read(|set| {
            set(SWARM_FLAGS, &[0b0001_0011]);
            set(DUNSPARCE_MAP, &[24, 5]);
            set(YANMA_MAP, &[24, 5]);
        });
        assert_eq!(no_flag.grass_swarm, Some(false));

        for (music, rate) in [
            (MUSIC_POKEMON_MARCH, RateMusic::Doubled),
            (MUSIC_RUINS_OF_ALPH_RADIO, RateMusic::Doubled),
            (MUSIC_POKEMON_LULLABY, RateMusic::Halved),
            (0x26, RateMusic::Normal),
        ] {
            let seen = read(|set| set(MAP_MUSIC, &[music]));
            assert_eq!(seen.rate_music, Some(rate), "music {music:#x}");
        }

        // Two frames that disagree leave the field unread.
        let before = snapshot(|_| {});
        let after = snapshot(|set| set(PLAYER_STATE, &[4]));
        let split = observe(None, &before, &after, 1);
        assert_eq!(split.travel, None);
    }

    #[test]
    fn decodes_elms_lab_and_a_shiny_starter() {
        let empty = snapshot(|_| {});
        let observation = observe(None, &empty, &empty, 1);
        assert_eq!(observation.scene, Scene::Overworld);
        let location = observation.location.unwrap();
        assert_eq!(
            (location.map_group, location.map.as_deref()),
            (Some(24), Some("ELMS_LAB"))
        );
        assert_eq!(observation.player.unwrap().name, "Pueo");
        assert_eq!(observation.party, Some(vec![]));

        let with_starter = snapshot(|set| {
            set(PARTY_COUNT, &[1, 155, 0xff]);
            let mut record = [0u8; PARTY_MON];
            record[0] = 155; // Cyndaquil
            record[21] = 0xaa;
            record[22] = 0xaa;
            record[31] = 5;
            record[34..36].copy_from_slice(&20u16.to_be_bytes());
            record[36..38].copy_from_slice(&20u16.to_be_bytes());
            record[38..40].copy_from_slice(&11u16.to_be_bytes());
            record[40..42].copy_from_slice(&10u16.to_be_bytes());
            record[42..44].copy_from_slice(&12u16.to_be_bytes());
            record[44..46].copy_from_slice(&13u16.to_be_bytes());
            record[46..48].copy_from_slice(&14u16.to_be_bytes());
            set(PARTY_MONS, &record);
        });
        let party = observe(None, &with_starter, &with_starter, 2)
            .party
            .unwrap();
        assert_eq!(party[0].species.as_deref(), Some("Cyndaquil"));
        assert_eq!(party[0].shiny, Some(true));
        assert_eq!(party[0].held_item, Some(0));
        assert_eq!(party[0].stats.special, 13);
        assert_eq!(party[0].stats.special_defense, Some(14));
        // Gen 1 / older JSON without `special_defense` still deserializes as None
        // and omits the field when serialized back out.
        let legacy: Stats =
            serde_json::from_str(r#"{"attack":11,"defense":10,"speed":12,"special":13}"#).unwrap();
        assert_eq!(legacy.special_defense, None);
        let encoded = serde_json::to_string(&legacy).unwrap();
        assert!(!encoded.contains("special_defense"));

        let wild = snapshot(|set| {
            set(BATTLE_MODE, &[1]);
            let mut record = [0u8; 30];
            record[0] = 155;
            record[1] = 0x20;
            record[6] = 0xaa;
            record[7] = 0xaa;
            record[13] = 3;
            record[16..18].copy_from_slice(&12u16.to_be_bytes());
            record[18..20].copy_from_slice(&12u16.to_be_bytes());
            record[20..22].copy_from_slice(&8u16.to_be_bytes());
            record[22..24].copy_from_slice(&9u16.to_be_bytes());
            record[24..26].copy_from_slice(&10u16.to_be_bytes());
            record[26..28].copy_from_slice(&11u16.to_be_bytes());
            record[28..30].copy_from_slice(&12u16.to_be_bytes());
            set(BATTLE_MON, &record);
            record[1] = 0x20;
            set(ENEMY_MON, &record);
        });
        let opponent = observe(None, &wild, &wild, 3).battle.unwrap().opponent;
        assert_eq!(opponent.held_item, Some(0x20));
        assert_eq!(opponent.shiny, Some(true));
        assert_eq!(opponent.stats.special, 11);
        assert_eq!(opponent.stats.special_defense, Some(12));

        // The wild text is on screen before the lead is copied into the
        // battle struct. The party lead stands in for that side.
        let opening = snapshot(|set| {
            set(BATTLE_MODE, &[1]);
            set(PARTY_COUNT, &[1, 155, 0xff]);
            let mut lead = [0u8; PARTY_MON];
            lead[0] = 155;
            lead[31] = 5;
            lead[34..36].copy_from_slice(&20u16.to_be_bytes());
            lead[36..38].copy_from_slice(&20u16.to_be_bytes());
            set(PARTY_MONS, &lead);
            let mut enemy = [0u8; 30];
            enemy[0] = 161;
            enemy[6] = 0xf7;
            enemy[7] = 0xa7;
            enemy[13] = 2;
            enemy[16..18].copy_from_slice(&13u16.to_be_bytes());
            enemy[18..20].copy_from_slice(&13u16.to_be_bytes());
            set(ENEMY_MON, &enemy);
        });
        let battle = observe(None, &opening, &opening, 4).battle.unwrap();
        assert_eq!(battle.opponent.species.as_deref(), Some("Sentret"));
        assert_eq!(battle.opponent.level, 2);
        assert_eq!(battle.opponent.dvs.attack, 15);
        assert_eq!(battle.opponent.dvs.defense, 7);
        assert_eq!(battle.player.species.as_deref(), Some("Cyndaquil"));
        assert_eq!(battle.player.level, 5);
        assert_eq!(battle.player.hp, 20);
    }

    #[test]
    fn map_view_reads_block_collision_from_the_rom_table() {
        // A 2-block-wide map: stride 8 with the 3-block border.
        let view_of = |player: (u8, u8)| {
            let memory = snapshot(|set| {
                set(MAP_WIDTH, &[2]);
                set(COLLISION_BANK, &[1]);
                set(COLLISION_ADDRESS, &0x4000u16.to_le_bytes());
                set(X_COORD, &[player.0]);
                set(Y_COORD, &[player.1]);
                // Block 1 everywhere, block 2 at map block (1, 0).
                let mut blocks = vec![1u8; 8 * 9];
                blocks[3 * 8 + 4] = 2;
                set(OVERWORLD_MAP_BLOCKS, &blocks);
                // An NPC at map step (0, 1), stored with the +4 object offset.
                let mut object = [0u8; 0x14];
                object[0] = 1;
                object[0x10] = 4;
                object[0x11] = 5;
                set(OBJECT_STRUCTS + OBJECT_LENGTH, &object);
            });
            // Collision table in bank 1: block 1 is floor, block 2 is wall on
            // its top row and tall grass on its bottom row.
            let mut rom = vec![0u8; 0x8000];
            rom[0x4000 + 4..0x4000 + 8].copy_from_slice(&[0x00; 4]);
            rom[0x4000 + 8..0x4000 + 12].copy_from_slice(&[0x07, 0x07, 0x18, 0x18]);
            map_view(&memory, &rom).unwrap()
        };
        let view = view_of((0, 0));
        assert_eq!(view[4].as_bytes()[4], b'@');
        // Map steps (2, 0) and (3, 0) are walls; (2, 1) and (3, 1) are grass.
        assert_eq!(&view[4][6..8], "##");
        assert_eq!(&view[5][6..8], ",,");
        assert_eq!(view[5].as_bytes()[4], b'o');
        assert_eq!(view[4].as_bytes()[5], b'.');
    }

    #[test]
    fn title_screens_and_changing_records_stay_unknown() {
        let title = snapshot(|set| set(MAP_STATUS, &[0]));
        let observation = observe(None, &title, &title, 3);
        assert_eq!(observation.scene, Scene::OutsideMap);
        assert!(observation.location.is_none());
        let before = snapshot(|_| {});
        let after = snapshot(|set| set(MAP_GROUP, &[24, 4]));
        assert!(observe(None, &before, &after, 4).location.is_none());
    }

    #[test]
    fn time_of_day_and_repel_agree_or_stay_unknown() {
        let morning = snapshot(|set| {
            set(TIME_OF_DAY, &[0]);
            set(REPEL_EFFECT, &[0]);
        });
        let observation = observe(None, &morning, &morning, 1);
        assert_eq!(observation.time_of_day, Some(TimeOfDay::Morning));
        assert_eq!(observation.repel_steps, Some(0));
        let restored: Observation =
            serde_json::from_str(&serde_json::to_string(&observation).unwrap()).unwrap();
        assert_eq!(restored.time_of_day, Some(TimeOfDay::Morning));
        assert_eq!(restored.repel_steps, Some(0));
        assert!(!observation.unknown.contains_key("time_of_day"));
        assert!(!observation.unknown.contains_key("repel_steps"));

        let day = snapshot(|set| set(TIME_OF_DAY, &[1]));
        assert_eq!(
            observe(None, &day, &day, 2).time_of_day,
            Some(TimeOfDay::Day)
        );
        let night = snapshot(|set| set(TIME_OF_DAY, &[2]));
        assert_eq!(
            observe(None, &night, &night, 3).time_of_day,
            Some(TimeOfDay::Night)
        );

        // Darkness is a palette, not a grass column, and neither is any other byte.
        for value in [3u8, 9] {
            let dark = snapshot(|set| set(TIME_OF_DAY, &[value]));
            let observation = observe(None, &dark, &dark, 4);
            assert!(observation.time_of_day.is_none());
            assert!(
                observation.unknown["time_of_day"].contains("not morning"),
                "{value}: {}",
                observation.unknown["time_of_day"]
            );
        }

        let before = snapshot(|set| set(TIME_OF_DAY, &[0]));
        let after = snapshot(|set| set(TIME_OF_DAY, &[2]));
        let observation = observe(None, &before, &after, 5);
        assert!(observation.time_of_day.is_none());
        assert!(observation.unknown["time_of_day"].contains("changed"));

        let steps = snapshot(|set| set(REPEL_EFFECT, &[40]));
        assert_eq!(observe(None, &steps, &steps, 6).repel_steps, Some(40));
        let before = snapshot(|set| set(REPEL_EFFECT, &[40]));
        let after = snapshot(|set| set(REPEL_EFFECT, &[39]));
        let observation = observe(None, &before, &after, 7);
        assert!(observation.repel_steps.is_none());
        assert!(observation.unknown["repel_steps"].contains("changed"));

        let json = serde_json::to_string(&observation).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("time_of_day");
        object.remove("repel_steps");
        object.remove("encounter_kind");
        object.remove("bug_contest");
        let restored: Observation = serde_json::from_value(value).unwrap();
        assert!(restored.time_of_day.is_none());
        assert!(restored.repel_steps.is_none());
        assert_eq!(restored.schema_version, SCHEMA_VERSION);
    }

    #[test]
    fn battle_type_and_the_contest_timer_agree_or_stay_unknown() {
        let grass = snapshot(|set| set(BATTLE_TYPE, &[0]));
        let observation = observe(None, &grass, &grass, 1);
        assert_eq!(observation.encounter_kind, Some(EncounterKind::Normal));
        assert_eq!(observation.bug_contest, Some(false));

        let cases = [
            (4u8, EncounterKind::Fish),
            (5, EncounterKind::Roaming),
            (6, EncounterKind::Contest),
            (8, EncounterKind::Tree),
            (12, EncounterKind::Other),
        ];
        for (value, kind) in cases {
            let memory = snapshot(|set| set(BATTLE_TYPE, &[value]));
            assert_eq!(
                observe(None, &memory, &memory, 2).encounter_kind,
                Some(kind)
            );
        }

        let unknown = snapshot(|set| set(BATTLE_TYPE, &[30]));
        let observation = observe(None, &unknown, &unknown, 3);
        assert!(observation.encounter_kind.is_none());
        assert!(observation.unknown["encounter_kind"].contains("not a known"));

        let before = snapshot(|set| set(BATTLE_TYPE, &[0]));
        let after = snapshot(|set| set(BATTLE_TYPE, &[4]));
        let observation = observe(None, &before, &after, 4);
        assert!(observation.encounter_kind.is_none());
        assert!(observation.unknown["encounter_kind"].contains("changed"));

        let contest = snapshot(|set| {
            set(BUG_CONTEST_MINS, &[20]);
            set(BUG_CONTEST_SECS, &[0]);
        });
        assert_eq!(observe(None, &contest, &contest, 5).bug_contest, Some(true));
        // A ticking minute still says the contest is running.
        let before = snapshot(|set| set(BUG_CONTEST_MINS, &[20]));
        let after = snapshot(|set| set(BUG_CONTEST_MINS, &[19]));
        assert_eq!(observe(None, &before, &after, 6).bug_contest, Some(true));
        // Crossing to zero is a real change, so the field stays unread.
        let running = snapshot(|set| set(BUG_CONTEST_SECS, &[1]));
        let done = snapshot(|set| set(BUG_CONTEST_SECS, &[0]));
        let observation = observe(None, &running, &done, 7);
        assert!(observation.bug_contest.is_none());
        assert!(observation.unknown["bug_contest"].contains("changed"));
    }

    #[test]
    fn the_ball_pocket_is_read_only_when_count_pairs_and_terminator_fit() {
        let empty = snapshot(|_| {});
        let observation = observe(None, &empty, &empty, 1);
        assert_eq!(observation.bag.unwrap().balls, Vec::new());

        let five = snapshot(|set| {
            set(NUM_BALLS, &[2]);
            set(BALLS, &[0x05, 5, 0x04, 1, 0xff]);
        });
        let bag = observe(None, &five, &five, 1).bag.unwrap();
        assert!(!bag.has_key_item(0x45));
        let egg = snapshot(|set| {
            set(NUM_KEY_ITEMS, &[1]);
            set(KEY_ITEMS, &[0x45, 0xff]);
        });
        assert!(observe(None, &egg, &egg, 1).bag.unwrap().has_key_item(0x45));
        assert_eq!(bag.balls_of(0x05), 5);
        assert_eq!(bag.balls_of(0x04), 1);
        assert_eq!(bag.balls_of(0x01), 0);

        // A count that disagrees with the terminator is unread, not empty.
        let torn = snapshot(|set| {
            set(NUM_BALLS, &[1]);
            set(BALLS, &[0x05, 5, 0x04, 1, 0xff]);
        });
        let observation = observe(None, &torn, &torn, 1);
        assert!(observation.bag.is_none());
        assert!(observation.unknown.contains_key("bag"));

        // A ball that left the bag between the two frames is unread too.
        let observation = observe(None, &five, &empty, 1);
        assert!(observation.bag.is_none());
        assert!(observation.unknown.contains_key("bag"));
    }

    #[test]
    fn the_area_covers_the_whole_map_and_its_border() {
        // Collision table in bank 1 at 0x4000: block 0 is wall, block 1 is
        // land with tall grass in its bottom-right step.
        let mut rom = vec![0u8; 0x8000];
        rom[0x4000..0x4004].copy_from_slice(&[0x07; 4]);
        rom[0x4004..0x4008].copy_from_slice(&[0x00, 0x00, 0x00, COLL_TALL_GRASS]);
        let memory = snapshot(|set| {
            set(MAP_HEIGHT, &[1]);
            set(MAP_WIDTH, &[2]);
            set(COLLISION_BANK, &[1]);
            set(COLLISION_ADDRESS, &[0x00, 0x40]);
            // Stride is width plus six. The map row is the fourth block row.
            let stride = 8u16;
            set(OVERWORLD_MAP_BLOCKS + 3 * stride + 3, &[1, 1]);
            // One land block in the border above the first map block.
            set(OVERWORLD_MAP_BLOCKS + 2 * stride + 3, &[1]);
            // An object standing at map (3, 1).
            set(OBJECT_STRUCTS + OBJECT_LENGTH, &[1]);
            set(OBJECT_STRUCTS + OBJECT_LENGTH + 0x10, &[7, 5]);
        });
        let area = area(&memory, &rom).unwrap();
        assert_eq!((area.len(), area[0].len()), (14, 16));
        let border = AREA_BORDER as usize;
        // Map row 0 and row 1, columns 0 to 3.
        assert_eq!(&area[border][border..border + 4], "....");
        assert_eq!(&area[border + 1][border..border + 4], ".,.o");
        // The border shows the connected strip above column 0 and wall elsewhere.
        assert_eq!(&area[border - 1][border..border + 4], ".,##");
        assert_eq!(&area[border][..border], "######");
    }

    #[test]
    fn story_flags_are_read_from_the_event_bits() {
        let memory = snapshot(|set| {
            // 0x1f is byte 3 bit 7, 0x2d is byte 5 bit 5, 0x6fa is byte
            // 0xdf bit 2.
            set(EVENT_FLAGS + 3, &[0x80]);
            set(EVENT_FLAGS + 5, &[0x20]);
            set(EVENT_FLAGS + 0xdf, &[0x04]);
            set(FARFETCHD_POSITION, &[7]);
        });
        let read = story(&memory).unwrap();
        assert_eq!(
            read,
            Story {
                gave_mystery_egg: true,
                got_togepi_egg: true,
                kurt_left_for_well: true,
                farfetchd_position: 7,
                ..Story::default()
            }
        );
        assert_eq!(story(&snapshot(|_| {})).unwrap(), Story::default());
        // Disagreement across frames records unknown entries for pokegear,
        // indigo fly unlock, and torn story flags.
        let before = snapshot(|_| {});
        let after = snapshot(|set| {
            set(EVENT_FLAGS + 3, &[0x80]);
            set(super::super::crystal_facts::POKEGEAR_FLAGS_ADDR, &[0x02]);
            set(
                super::super::crystal_facts::VISITED_SPAWNS_ADDR + 1,
                &[1 << 5],
            );
        });
        let split = observe(None, &before, &after, 1);
        assert!(split.unknown.contains_key("story_facts.flags"));
        assert!(split.unknown.contains_key("story_facts.pokegear_flags"));
        assert!(
            split
                .unknown
                .contains_key("story_facts.indigo_fly_unlocked")
        );
    }

    #[test]
    fn water_and_headbutt_trees_are_marked_and_the_facing_is_read() {
        // Block 1: water, a headbutt tree, a wall, and one of the four ids
        // in the water range that the permission table classes as land.
        let mut rom = vec![0u8; 0x8000];
        rom[0x4000..0x4004].copy_from_slice(&[0x07; 4]);
        rom[0x4004..0x4008].copy_from_slice(&[0x29, COLL_HEADBUTT_TREE, 0x07, 0x23]);
        let memory = snapshot(|set| {
            set(MAP_HEIGHT, &[1]);
            set(MAP_WIDTH, &[1]);
            set(COLLISION_BANK, &[1]);
            set(COLLISION_ADDRESS, &[0x00, 0x40]);
            set(OVERWORLD_MAP_BLOCKS + 3 * 7 + 3, &[1]);
        });
        let area = area(&memory, &rom).unwrap();
        let border = AREA_BORDER as usize;
        assert_eq!(&area[border][border..border + 2], "~T");
        assert_eq!(&area[border + 1][border..border + 2], "#.");
        for id in 0u8..=255 {
            // The table as pret lists it at the pin.
            let listed = match id {
                0x20..=0x2f => id & 3 != 3,
                0x30..=0x3f | 0xc0..=0xcf => true,
                _ => false,
            };
            assert_eq!(water_tile(id), listed, "{id:#x}");
        }
        // The facing bits, with the step frame in the low two bits.
        for (byte, facing) in [
            (0x00, Facing::Down),
            (0x05, Facing::Up),
            (0x0a, Facing::Left),
            (0x0f, Facing::Right),
        ] {
            let memory = snapshot(|set| set(PLAYER_DIRECTION, &[byte]));
            assert_eq!(observe(None, &memory, &memory, 1).facing, Some(facing));
        }
        // A turn between the two frames is unread, not either direction.
        let down = snapshot(|set| set(PLAYER_DIRECTION, &[0]));
        let up = snapshot(|set| set(PLAYER_DIRECTION, &[4]));
        let turning = observe(None, &down, &up, 1);
        assert_eq!(turning.facing, None);
        assert!(turning.unknown.contains_key("facing"));
    }

    #[test]
    fn an_egg_in_the_party_is_read_as_an_egg_and_the_party_stays_readable() {
        let record = |species: u8, hp: u16| {
            let mut record = [0u8; PARTY_MON];
            record[0] = species;
            record[31] = 5;
            record[34..36].copy_from_slice(&hp.to_be_bytes());
            record[36..38].copy_from_slice(&20u16.to_be_bytes());
            record
        };
        // The list names the second slot EGG, and its record is a Togepi.
        let carrying = snapshot(|set| {
            set(PARTY_COUNT, &[2, 155, 0xfd, 0xff]);
            set(PARTY_MONS, &record(155, 20));
            set(PARTY_MONS + PARTY_MON as u16, &record(175, 0));
        });
        let party = observe(None, &carrying, &carrying, 1).party.unwrap();
        assert_eq!((party[0].egg, party[1].egg), (false, true));
        assert_eq!(party[1].species.as_deref(), Some("Togepi"));
        // Any other disagreement between the list and a record is unread.
        let torn = snapshot(|set| {
            set(PARTY_COUNT, &[2, 155, 16, 0xff]);
            set(PARTY_MONS, &record(155, 20));
            set(PARTY_MONS + PARTY_MON as u16, &record(175, 20));
        });
        assert!(observe(None, &torn, &torn, 1).party.is_none());
    }
}
