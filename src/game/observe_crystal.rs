//! Memory-assisted Crystal 1.1 observation from WRAM/HRAM snapshots.
//!
//! Addresses come from pret/pokecrystal's published symbols
//! (pokecrystal11.sym, symbols branch cc6fc04f19c645f5c40f64f8d88b2ab42c7bdde8),
//! which targets the exact ROM this adapter accepts. The snapshot holds WRAM
//! bank 1 at D000-DFFF. Fields must agree across two consecutive frames.

use super::{
    Dvs, gen2_shiny,
    observe::{Snapshot, cursor_line, decode_text, screen_rows, stable},
    tables,
};
use crate::{
    Result,
    observation::{
        Battle, BattleKind, Location, Menu, Moves, Observation, Player, Pokemon, Policy,
        SCHEMA_VERSION, Scene, Stats,
    },
};
use std::collections::BTreeMap;

const TILE_MAP: u16 = 0xc4a0;
const BATTLE_MON: u16 = 0xc62c;
const MENU_CURSOR_Y: u16 = 0xcfa9;
const ENEMY_MON: u16 = 0xd206;
const BATTLE_MODE: u16 = 0xd22d;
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
const PARTY_COUNT: u16 = 0xdcd7;
const PARTY_SPECIES: u16 = 0xdcd8;
const PARTY_MONS: u16 = 0xdcdf;
const PARTY_NICKS: u16 = 0xde41;
const PARTY_MON: usize = 48;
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
        if record[0] != memory.byte(PARTY_SPECIES + index as u16) {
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
            },
            experience: Some(u32::from_be_bytes([0, record[8], record[9], record[10]])),
            shiny: Some(gen2_shiny(&dvs)),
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
        },
        experience: None,
        shiny: Some(gen2_shiny(&dvs)),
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
        player: battle_mon(memory, BATTLE_MON)?,
        opponent: battle_mon(memory, ENEMY_MON)?,
    }))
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

/// Build a Crystal observation from samples ending two consecutive frames.
pub fn observe(previous: &Snapshot, current: &Snapshot, frame: u64) -> Observation {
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
    let screen_text = Some(screen_rows(current.slice(TILE_MAP, 20 * 18)));
    let menu = screen_text
        .as_deref()
        .and_then(cursor_line)
        .map(|cursor_line| Menu {
            cursor_line,
            current_item: current.byte(MENU_CURSOR_Y),
            max_item: 0,
        });
    unknown.insert(
        "map_view".into(),
        "Crystal collision decoding is not implemented".into(),
    );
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
        map_view: None,
        unknown,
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
        edit(&mut set);
        Snapshot::new(bytes).unwrap()
    }

    #[test]
    fn decodes_elms_lab_and_a_shiny_starter() {
        let empty = snapshot(|_| {});
        let observation = observe(&empty, &empty, 1);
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
            set(PARTY_MONS, &record);
        });
        let party = observe(&with_starter, &with_starter, 2).party.unwrap();
        assert_eq!(party[0].species.as_deref(), Some("Cyndaquil"));
        assert_eq!(party[0].shiny, Some(true));
    }

    #[test]
    fn title_screens_and_changing_records_stay_unknown() {
        let title = snapshot(|set| set(MAP_STATUS, &[0]));
        let observation = observe(&title, &title, 3);
        assert_eq!(observation.scene, Scene::OutsideMap);
        assert!(observation.location.is_none());
        let before = snapshot(|_| {});
        let after = snapshot(|set| set(MAP_GROUP, &[24, 4]));
        assert!(observe(&before, &after, 4).location.is_none());
    }
}
