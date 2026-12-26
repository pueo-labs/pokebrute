//! Tear-safe live reader and battle chooser for English LeafGreen 1.0 (#172).
//!
//! Follows the dynamic `SaveBlock1`, `SaveBlock2`, and `PokemonStorage`
//! pointers and encryption key freshly on every snapshot (never cached across
//! frames), requires two agreeing decodes with valid checksums, and never reads
//! `gRngValue`. All addresses come from `docs/roads.md` (`pokeleafgreen.sym`).

use super::{
    gen3::{Gen3PartyDetail, party_member_detail},
    gen3_battle::{Gen3Type, battle_effectiveness, gen3_move},
    leafgreen::{Place, Ram},
};
use crate::{
    observation::{
        Bag, Battle, BattleKind, ItemCount, Location, Moves, Observation, Player, Pokemon, Policy,
        SCHEMA_VERSION, Scene, Stats,
    },
    story::{Pockets, StoryFacts},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const EWRAM: u32 = 0x0200_0000;
const EWRAM_BYTES: usize = 0x4_0000;
const EWRAM_END: u32 = EWRAM + EWRAM_BYTES as u32;
const IWRAM: u32 = 0x0300_0000;
const IWRAM_BYTES: usize = 0x8000;
const SNAPSHOT_BYTES: usize = EWRAM_BYTES + IWRAM_BYTES;

// Dynamic save-block pointers (IWRAM) and block sizes (pokefirered `include/global.h`).
const SAVE_BLOCK_1_PTR: u32 = 0x0300_5008;
const SAVE_BLOCK_2_PTR: u32 = 0x0300_500c;
const POKEMON_STORAGE_PTR: u32 = 0x0300_5010;
const SAVE_BLOCK_1_SIZE: u32 = 0x3d68;
const SAVE_BLOCK_2_SIZE: u32 = 0xf24;
const POKEMON_STORAGE_SIZE: u32 = 0x83d0;

// SaveBlock2 offsets.
const SB2_TRAINER_ID_OFFSET: u32 = 0x0a;
const SB2_ENCRYPTION_KEY_OFFSET: u32 = 0xf20;

// SaveBlock1 offsets.
const SB1_POS_X: u32 = 0x00;
const SB1_POS_Y: u32 = 0x02;
const SB1_MAP_GROUP: u32 = 0x04;
const SB1_MAP_NUM: u32 = 0x05;
const SB1_MONEY: u32 = 0x290;
const SB1_COINS: u32 = 0x294;
const SB1_ITEMS: u32 = 0x310;
const SB1_KEY_ITEMS: u32 = 0x3b8;
const SB1_POKE_BALLS: u32 = 0x430;
const SB1_TM_HMS: u32 = 0x464;
const SB1_BERRIES: u32 = 0x54c;
const SB1_EVENT_FLAGS: u32 = 0xee0;
const SB1_BADGES_BYTE: u32 = 0xfe4; // flags 0x820..=0x827
const FLAG_GAME_CLEARED: u16 = 0x82c;

const BAG_ITEMS_SLOTS: usize = 42;
const BAG_KEY_ITEMS_SLOTS: usize = 30;
const BAG_BALLS_SLOTS: usize = 13;
const BAG_TM_HM_SLOTS: usize = 58;
const BAG_BERRIES_SLOTS: usize = 43;

// Party and battle memory addresses (EWRAM / IWRAM).
const PARTY_COUNT: u32 = 0x0202_4029;
const FOE_PARTY: u32 = 0x0202_402c;
const PARTY: u32 = 0x0202_4284;
const BATTLE_TYPE_FLAGS: u32 = 0x0202_2b4c;
const BATTLE_MONS: u32 = 0x0202_3be4;
const BATTLE_MON_SIZE: u32 = 0x58;
const BATTLE_OUTCOME: u32 = 0x0202_3e8a;
const ACTION_CURSOR: u32 = 0x0202_3ff8;
const MOVE_CURSOR: u32 = 0x0202_3ffc;
const BATTLER_CONTROLLER_FUNCS: u32 = 0x0300_4fe0;
const VMAP_ADDR: u32 = 0x0300_5040;
const MAIN_CALLBACK_2: u32 = 0x0300_30f4;

const fn thumb(addr: u32) -> u32 {
    addr | 1
}

const CB2_BATTLE_MAIN: u32 = thumb(0x0801_1100);
const HANDLE_INPUT_CHOOSE_ACTION: u32 = thumb(0x0802_e438);
const HANDLE_INPUT_CHOOSE_MOVE: u32 = thumb(0x0802_ea10);

const BATTLE_TYPE_TRAINER: u32 = 1 << 3;
const BATTLE_TYPE_LINK: u32 = 1 << 1;

/// One decoded Gen 3 bag pocket slot (quantity decrypted with key's low 16 bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gen3ItemSlot {
    pub item_id: u16,
    pub quantity: u16,
}

/// All five LeafGreen 1.0 bag pockets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeafGreenBag {
    pub items: Vec<Gen3ItemSlot>,
    pub key_items: Vec<Gen3ItemSlot>,
    pub balls: Vec<Gen3ItemSlot>,
    pub tm_hms: Vec<Gen3ItemSlot>,
    pub berries: Vec<Gen3ItemSlot>,
}

/// Unencrypted active battler (`struct BattlePokemon`, `0x58` bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BattleMon {
    pub species: u16,
    pub attack: u16,
    pub defense: u16,
    pub speed: u16,
    pub sp_attack: u16,
    pub sp_defense: u16,
    pub moves: [u16; 4],
    pub pp: [u8; 4],
    pub type1: u8,
    pub type2: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub level: u8,
    pub item: u16,
    pub status1: u32,
    pub status2: u32,
    pub stat_stages: [u8; 8],
    pub personality: u32,
    pub ot_id: u32,
}

/// Whose turn the battle controller is currently waiting on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BattleControl {
    ChooseAction,
    ChooseMove,
    Waiting,
}

/// Decoded active LeafGreen battle snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeafGreenBattle {
    pub battle_type_flags: u32,
    pub outcome: u8,
    pub action_cursor: u8,
    pub move_cursor: u8,
    pub control: BattleControl,
    pub player: BattleMon,
    pub opponent: BattleMon,
}

/// One decoded 16-bit cell from the live LeafGreen map grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapCell {
    pub metatile: u16,
    pub collision: u8,
    pub elevation: u8,
}

impl MapCell {
    pub const fn from_raw(raw: u16) -> Self {
        Self {
            metatile: raw & 0x03ff,
            collision: ((raw >> 10) & 0x03) as u8,
            elevation: ((raw >> 12) & 0x0f) as u8,
        }
    }
}

/// Decoded single-snapshot state from LeafGreen 1.0 RAM (every pointer resolved
/// freshly inside this snapshot only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafGreenSnapshot {
    pub save_block_1: Option<u32>,
    pub save_block_2: Option<u32>,
    pub storage: Option<u32>,
    pub encryption_key: Option<u32>,
    pub trainer_id: Option<u32>,
    pub place: Option<Place>,
    pub money: Option<u32>,
    pub coins: Option<u16>,
    pub badges: Option<u8>,
    pub game_cleared: Option<bool>,
    pub bag: Option<LeafGreenBag>,
    pub party: Option<Vec<Gen3PartyDetail>>,
    pub foe_party: Option<Vec<Gen3PartyDetail>>,
    pub battle: Option<LeafGreenBattle>,
    pub current_cell: Option<MapCell>,
    pub in_overworld: bool,
    pub control: bool,
}

fn read_slice(snapshot: &[u8], address: u32, len: usize) -> Option<&[u8]> {
    let offset = if address >= IWRAM {
        let rel = address.checked_sub(IWRAM)?;
        let end = rel.checked_add(len as u32)?;
        if end > IWRAM_BYTES as u32 {
            return None;
        }
        EWRAM_BYTES + rel as usize
    } else {
        let rel = address.checked_sub(EWRAM)?;
        let end = rel.checked_add(len as u32)?;
        if end > EWRAM_BYTES as u32 {
            return None;
        }
        rel as usize
    };
    snapshot.get(offset..offset + len)
}

pub(crate) fn read_u8(snapshot: &[u8], address: u32) -> Option<u8> {
    read_slice(snapshot, address, 1).map(|bytes| bytes[0])
}

pub(crate) fn read_u16(snapshot: &[u8], address: u32) -> Option<u16> {
    let bytes = read_slice(snapshot, address, 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

pub(crate) fn read_u32(snapshot: &[u8], address: u32) -> Option<u32> {
    let bytes = read_slice(snapshot, address, 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

pub(crate) fn valid_block_ptr(snapshot: &[u8], ptr_addr: u32, block_size: u32) -> Option<u32> {
    let addr = read_u32(snapshot, ptr_addr)?;
    let end = addr.checked_add(block_size)?;
    if addr >= EWRAM && end <= EWRAM_END {
        Some(addr)
    } else {
        None
    }
}

pub(crate) fn decode_pocket(
    snapshot: &[u8],
    base: u32,
    slots: usize,
    key_lo: u16,
) -> Option<Vec<Gen3ItemSlot>> {
    let mut items = Vec::new();
    for index in 0..slots {
        let addr = base + (index as u32) * 4;
        let item_id = read_u16(snapshot, addr)?;
        let raw_qty = read_u16(snapshot, addr + 2)?;
        if item_id == 0 {
            continue;
        }
        let quantity = raw_qty ^ key_lo;
        // Reject impossible counts caused by tearing or an uninitialized key.
        if quantity == 0 || quantity > 999 {
            return None;
        }
        items.push(Gen3ItemSlot { item_id, quantity });
    }
    Some(items)
}

pub(crate) fn decode_party_list(
    snapshot: &[u8],
    base: u32,
    count: usize,
) -> Option<Vec<Gen3PartyDetail>> {
    if count > 6 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let bytes = read_slice(snapshot, base + (index as u32) * 100, 100)?;
        out.push(party_member_detail(bytes).ok()?);
    }
    Some(out)
}

pub(crate) fn decode_foe_party_at(snapshot: &[u8], base: u32) -> Option<Vec<Gen3PartyDetail>> {
    let mut out = Vec::new();
    for index in 0..6 {
        let bytes = read_slice(snapshot, base + (index as u32) * 100, 100)?;
        if bytes.iter().all(|&b| b == 0) {
            break;
        }
        out.push(party_member_detail(bytes).ok()?);
    }
    Some(out)
}

fn decode_foe_party(snapshot: &[u8]) -> Option<Vec<Gen3PartyDetail>> {
    decode_foe_party_at(snapshot, FOE_PARTY)
}

pub(crate) fn decode_battle_mon(snapshot: &[u8], addr: u32) -> Option<BattleMon> {
    let raw = read_slice(snapshot, addr, BATTLE_MON_SIZE as usize)?;
    let u16_at = |off: usize| u16::from_le_bytes([raw[off], raw[off + 1]]);
    let u32_at =
        |off: usize| u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
    let species = u16_at(0x00);
    let max_hp = u16_at(0x2c);
    let hp = u16_at(0x28);
    let level = raw[0x2a];
    if species == 0 || max_hp == 0 || hp > max_hp || !(1..=100).contains(&level) {
        return None;
    }
    let mut stat_stages = [0u8; 8];
    stat_stages.copy_from_slice(&raw[0x18..0x20]);
    Some(BattleMon {
        species,
        attack: u16_at(0x02),
        defense: u16_at(0x04),
        speed: u16_at(0x06),
        sp_attack: u16_at(0x08),
        sp_defense: u16_at(0x0a),
        moves: [u16_at(0x0c), u16_at(0x0e), u16_at(0x10), u16_at(0x12)],
        pp: [raw[0x24], raw[0x25], raw[0x26], raw[0x27]],
        type1: raw[0x21],
        type2: raw[0x22],
        hp,
        max_hp,
        level,
        item: u16_at(0x2e),
        status1: u32_at(0x4c),
        status2: u32_at(0x50),
        stat_stages,
        personality: u32_at(0x48),
        ot_id: u32_at(0x54),
    })
}

pub(crate) fn decode_current_cell_at(
    snapshot: &[u8],
    vmap_addr: u32,
    place: Place,
) -> Option<MapCell> {
    let xsize = read_u32(snapshot, vmap_addr)? as i32;
    let ysize = read_u32(snapshot, vmap_addr + 4)? as i32;
    let map_ptr = read_u32(snapshot, vmap_addr + 8)?;
    if xsize <= 0 || ysize <= 0 || xsize > 512 || ysize > 512 {
        return None;
    }
    // Live virtual map includes a 7-tile border on each side in Gen 3.
    let gx = i32::from(place.x) + 7;
    let gy = i32::from(place.y) + 7;
    if !(0..xsize).contains(&gx) || !(0..ysize).contains(&gy) {
        return None;
    }
    let idx = (gy as u32)
        .checked_mul(xsize as u32)?
        .checked_add(gx as u32)?;
    let cell_addr = map_ptr.checked_add(idx.checked_mul(2)?)?;
    read_u16(snapshot, cell_addr).map(MapCell::from_raw)
}

fn decode_current_cell(snapshot: &[u8], place: Place) -> Option<MapCell> {
    decode_current_cell_at(snapshot, VMAP_ADDR, place)
}

/// Read an event flag from a validated `SaveBlock1` slice.
pub fn read_save_block_flag(snapshot: &[u8], sb1: u32, flag_id: u16) -> Option<bool> {
    let byte_off = u32::from(flag_id / 8);
    if byte_off >= 0x120 {
        return None;
    }
    let byte = read_u8(snapshot, sb1 + SB1_EVENT_FLAGS + byte_off)?;
    Some(byte & (1 << (flag_id % 8)) != 0)
}

/// Decode one LeafGreen 1.0 snapshot strictly from its own pointers and key.
pub fn decode_leafgreen_snapshot(snapshot: &[u8]) -> Option<LeafGreenSnapshot> {
    if snapshot.len() != SNAPSHOT_BYTES {
        return None;
    }
    let ram = Ram::new(snapshot).ok()?;
    let save_block_1 = valid_block_ptr(snapshot, SAVE_BLOCK_1_PTR, SAVE_BLOCK_1_SIZE);
    let save_block_2 = valid_block_ptr(snapshot, SAVE_BLOCK_2_PTR, SAVE_BLOCK_2_SIZE);
    let storage = valid_block_ptr(snapshot, POKEMON_STORAGE_PTR, POKEMON_STORAGE_SIZE);

    let (encryption_key, trainer_id) = match save_block_2 {
        Some(sb2) => (
            read_u32(snapshot, sb2 + SB2_ENCRYPTION_KEY_OFFSET),
            read_u32(snapshot, sb2 + SB2_TRAINER_ID_OFFSET),
        ),
        None => (None, None),
    };

    let (place, money, coins, badges, game_cleared, bag) = match save_block_1 {
        Some(sb1) => {
            let place = (|| {
                Some(Place {
                    map: (
                        read_u8(snapshot, sb1 + SB1_MAP_GROUP)?,
                        read_u8(snapshot, sb1 + SB1_MAP_NUM)?,
                    ),
                    x: read_u16(snapshot, sb1 + SB1_POS_X)? as i16,
                    y: read_u16(snapshot, sb1 + SB1_POS_Y)? as i16,
                })
            })();
            let (money, coins, bag) = match encryption_key {
                Some(key) => {
                    let key_lo = key as u16;
                    let money = read_u32(snapshot, sb1 + SB1_MONEY).map(|raw| raw ^ key);
                    let coins = read_u16(snapshot, sb1 + SB1_COINS).map(|raw| raw ^ key_lo);
                    let bag = (|| {
                        Some(LeafGreenBag {
                            items: decode_pocket(
                                snapshot,
                                sb1 + SB1_ITEMS,
                                BAG_ITEMS_SLOTS,
                                key_lo,
                            )?,
                            key_items: decode_pocket(
                                snapshot,
                                sb1 + SB1_KEY_ITEMS,
                                BAG_KEY_ITEMS_SLOTS,
                                key_lo,
                            )?,
                            balls: decode_pocket(
                                snapshot,
                                sb1 + SB1_POKE_BALLS,
                                BAG_BALLS_SLOTS,
                                key_lo,
                            )?,
                            tm_hms: decode_pocket(
                                snapshot,
                                sb1 + SB1_TM_HMS,
                                BAG_TM_HM_SLOTS,
                                key_lo,
                            )?,
                            berries: decode_pocket(
                                snapshot,
                                sb1 + SB1_BERRIES,
                                BAG_BERRIES_SLOTS,
                                key_lo,
                            )?,
                        })
                    })();
                    (money, coins, bag)
                }
                None => (None, None, None),
            };
            let badges = read_u8(snapshot, sb1 + SB1_BADGES_BYTE);
            let game_cleared = read_save_block_flag(snapshot, sb1, FLAG_GAME_CLEARED);
            (place, money, coins, badges, game_cleared, bag)
        }
        None => (None, None, None, None, None, None),
    };

    let party = read_u8(snapshot, PARTY_COUNT)
        .and_then(|count| decode_party_list(snapshot, PARTY, usize::from(count)));
    let foe_party = decode_foe_party(snapshot);

    let cb2 = read_u32(snapshot, MAIN_CALLBACK_2).unwrap_or(0);
    let battle_flags = read_u32(snapshot, BATTLE_TYPE_FLAGS).unwrap_or(0);
    // Gate solely on CB2_BATTLE_MAIN; LeafGreen leaves gBattleTypeFlags and
    // gBattleMons stale in EWRAM after a battle ends.
    let battle = if cb2 == CB2_BATTLE_MAIN {
        (|| {
            let player = decode_battle_mon(snapshot, BATTLE_MONS)?;
            let opponent = decode_battle_mon(snapshot, BATTLE_MONS + BATTLE_MON_SIZE)?;
            let func = read_u32(snapshot, BATTLER_CONTROLLER_FUNCS)?;
            let control = match func {
                HANDLE_INPUT_CHOOSE_ACTION => BattleControl::ChooseAction,
                HANDLE_INPUT_CHOOSE_MOVE => BattleControl::ChooseMove,
                _ => BattleControl::Waiting,
            };
            Some(LeafGreenBattle {
                battle_type_flags: battle_flags,
                outcome: read_u8(snapshot, BATTLE_OUTCOME)?,
                action_cursor: read_u8(snapshot, ACTION_CURSOR)?,
                move_cursor: read_u8(snapshot, MOVE_CURSOR)?,
                control,
                player,
                opponent,
            })
        })()
    } else {
        None
    };

    let current_cell = place.and_then(|p| decode_current_cell(snapshot, p));

    Some(LeafGreenSnapshot {
        save_block_1,
        save_block_2,
        storage,
        encryption_key,
        trainer_id,
        place,
        money,
        coins,
        badges,
        game_cleared,
        bag,
        party,
        foe_party,
        battle,
        current_cell,
        in_overworld: ram.in_overworld(),
        control: ram.control(),
    })
}

pub(crate) fn agree<T: PartialEq>(a: Option<T>, b: Option<T>) -> Option<T> {
    match (a, b) {
        (Some(x), Some(y)) if x == y => Some(x),
        _ => None,
    }
}

/// Tear-safe two-snapshot LeafGreen 1.0 decode.
///
/// Every field is `Some(...)` ONLY when both snapshots resolve valid dynamic
/// pointers, pass checksums, and agree; any mismatch reports `None` ("not yet").
pub fn read_leafgreen_live(previous: &[u8], current: &[u8]) -> Option<LeafGreenSnapshot> {
    let a = decode_leafgreen_snapshot(previous)?;
    let b = decode_leafgreen_snapshot(current)?;
    Some(LeafGreenSnapshot {
        save_block_1: agree(a.save_block_1, b.save_block_1),
        save_block_2: agree(a.save_block_2, b.save_block_2),
        storage: agree(a.storage, b.storage),
        encryption_key: agree(a.encryption_key, b.encryption_key),
        trainer_id: agree(a.trainer_id, b.trainer_id),
        place: agree(a.place, b.place),
        money: agree(a.money, b.money),
        coins: agree(a.coins, b.coins),
        badges: agree(a.badges, b.badges),
        game_cleared: agree(a.game_cleared, b.game_cleared),
        bag: agree(a.bag, b.bag),
        party: agree(a.party, b.party),
        foe_party: agree(a.foe_party, b.foe_party),
        battle: agree(a.battle, b.battle),
        current_cell: agree(a.current_cell, b.current_cell),
        in_overworld: a.in_overworld && b.in_overworld,
        control: a.control && b.control,
    })
}

pub(crate) fn detail_to_pokemon(detail: &Gen3PartyDetail) -> Option<Pokemon> {
    let species_index = u8::try_from(detail.member.species_index).ok()?;
    let held_item = u8::try_from(detail.held_item).ok()?;
    let mut ids = [0u8; 4];
    for (dst, &src) in ids.iter_mut().zip(&detail.moves) {
        *dst = u8::try_from(src).ok()?;
    }
    Some(Pokemon {
        species_index,
        species: None,
        nickname: None,
        level: detail.member.level,
        hp: detail.member.hp,
        max_hp: detail.member.max_hp,
        status: detail.status as u8,
        dvs: crate::game::Dvs::from_packed([0, 0]),
        moves: Moves { ids, pp: detail.pp },
        stats: Stats {
            attack: detail.attack,
            defense: detail.defense,
            speed: detail.speed,
            special: detail.sp_attack,
            special_defense: Some(detail.sp_defense),
        },
        experience: Some(detail.experience),
        shiny: Some(detail.member.shiny),
        held_item: Some(held_item),
        egg: detail.member.egg,
    })
}

pub(crate) fn battle_mon_to_pokemon(mon: &BattleMon) -> Option<Pokemon> {
    let species_index = u8::try_from(mon.species).ok()?;
    let held_item = u8::try_from(mon.item).ok()?;
    let mut ids = [0u8; 4];
    for (dst, &src) in ids.iter_mut().zip(&mon.moves) {
        *dst = u8::try_from(src).ok()?;
    }
    Some(Pokemon {
        species_index,
        species: None,
        nickname: None,
        level: mon.level,
        hp: mon.hp,
        max_hp: mon.max_hp,
        status: mon.status1 as u8,
        dvs: crate::game::Dvs::from_packed([0, 0]),
        moves: Moves { ids, pp: mon.pp },
        stats: Stats {
            attack: mon.attack,
            defense: mon.defense,
            speed: mon.speed,
            special: mon.sp_attack,
            special_defense: Some(mon.sp_defense),
        },
        experience: None,
        shiny: None,
        held_item: Some(held_item),
        egg: false,
    })
}

impl LeafGreenSnapshot {
    /// Convert badges and `game_cleared` into game-neutral `StoryFacts`.
    pub fn to_story_facts(&self) -> StoryFacts {
        let mut flags = BTreeMap::new();
        if let Some(cleared) = self.game_cleared {
            flags.insert("game_cleared".into(), cleared);
        }
        StoryFacts {
            flags,
            // Single-region Gen 3 sets the unused Johto byte to Some(0) once
            // badges are read so `total_badges()` reflects all 8 Kanto badges.
            johto_badges: self.badges.map(|_| 0),
            kanto_badges: self.badges,
            pokegear_flags: None,
            indigo_fly_unlocked: None,
            weekday: None,
        }
    }

    /// Convert LeafGreen's bag into `story::Pockets` (truncating IDs/counts only
    /// when within `u8` bounds; out-of-range entries stay `None` rather than
    /// misreporting).
    pub fn to_pockets(&self) -> Pockets {
        let convert = |list: &[Gen3ItemSlot]| -> Option<Vec<ItemCount>> {
            let mut out = Vec::with_capacity(list.len());
            for slot in list {
                let item = u8::try_from(slot.item_id).ok()?;
                let count = u8::try_from(slot.quantity).ok()?;
                out.push(ItemCount { item, count });
            }
            Some(out)
        };
        let convert_keys = |list: &[Gen3ItemSlot]| -> Option<Vec<u8>> {
            list.iter()
                .map(|slot| u8::try_from(slot.item_id).ok())
                .collect()
        };
        match self.bag.as_ref() {
            Some(bag) => Pockets {
                items: convert(&bag.items),
                key_items: convert_keys(&bag.key_items),
                balls: convert(&bag.balls),
                tm_hms: convert(&bag.tm_hms),
            },
            None => Pockets::default(),
        }
    }

    /// Convert into the shared `Observation`, explicitly recording every unread
    /// field inside `unknown`.
    pub fn to_observation(&self, frame: u64) -> Observation {
        let mut unknown = BTreeMap::new();
        let scene = if self.battle.is_some() {
            Scene::Battle
        } else if self.in_overworld {
            Scene::Overworld
        } else {
            Scene::Unknown
        };
        let location = self.place.map(|place| Location {
            map_group: Some(place.map.0),
            map_id: place.map.1,
            map: None,
            x: place.x.clamp(0, i16::from(u8::MAX)) as u8,
            y: place.y.clamp(0, i16::from(u8::MAX)) as u8,
        });
        if location.is_none() {
            unknown.insert("location".into(), "SaveBlock1 unread or torn".into());
        }
        let player = match (self.trainer_id, self.money, self.badges) {
            (Some(tid), Some(money), Some(badges)) => Some(Player {
                name: String::new(),
                trainer_id: tid as u16,
                money,
                badges,
            }),
            _ => {
                unknown.insert(
                    "player".into(),
                    "SaveBlock1/SaveBlock2 unread or torn".into(),
                );
                None
            }
        };
        let party = match self.party.as_ref() {
            Some(list) => {
                let converted: Option<Vec<Pokemon>> = list.iter().map(detail_to_pokemon).collect();
                if converted.is_none() {
                    unknown.insert(
                        "party".into(),
                        "Gen 3 party species, move, or held item exceeds u8 range".into(),
                    );
                }
                converted
            }
            None => {
                unknown.insert("party".into(), "party checksum invalid or torn".into());
                None
            }
        };
        let battle = match self.battle.as_ref() {
            Some(b) if b.battle_type_flags & BATTLE_TYPE_LINK != 0 => {
                unknown.insert(
                    "battle".into(),
                    "link battle is not represented in BattleKind".into(),
                );
                None
            }
            Some(b) => {
                match (
                    battle_mon_to_pokemon(&b.player),
                    battle_mon_to_pokemon(&b.opponent),
                ) {
                    (Some(player), Some(opponent)) => Some(Battle {
                        kind: if b.battle_type_flags & BATTLE_TYPE_TRAINER != 0 {
                            BattleKind::Trainer
                        } else {
                            BattleKind::Wild
                        },
                        player,
                        opponent,
                    }),
                    _ => {
                        unknown.insert(
                            "battle".into(),
                            "Gen 3 battle species, move, or held item exceeds u8 range".into(),
                        );
                        None
                    }
                }
            }
            None => None,
        };
        let bag = match self.bag.as_ref() {
            Some(raw) => {
                let balls: Option<Vec<ItemCount>> = raw
                    .balls
                    .iter()
                    .map(|slot| {
                        Some(ItemCount {
                            item: u8::try_from(slot.item_id).ok()?,
                            count: u8::try_from(slot.quantity).ok()?,
                        })
                    })
                    .collect();
                let key_items: Option<Vec<u8>> = raw
                    .key_items
                    .iter()
                    .map(|slot| u8::try_from(slot.item_id).ok())
                    .collect();
                match (balls, key_items) {
                    (Some(balls), Some(key_items)) => Some(Bag { balls, key_items }),
                    _ => {
                        unknown.insert(
                            "bag".into(),
                            "Gen 3 bag item IDs or counts exceed u8 range".into(),
                        );
                        None
                    }
                }
            }
            None => {
                unknown.insert("bag".into(), "bag unread or torn".into());
                None
            }
        };
        Observation {
            schema_version: SCHEMA_VERSION,
            game_id: "leafgreen-en-1.0".into(),
            policy: Policy::MemoryAssisted,
            frame,
            scene,
            location,
            player,
            party,
            battle,
            screen_text: None,
            menu: None,
            map_view: None,
            unknown,
            time_of_day: None,
            repel_steps: None,
            encounter_kind: None,
            bug_contest: None,
            area: None,
            towns_visited: None,
            registered_item: None,
            fish_swarm: None,
            facing: None,
            story: None,
            story_facts: Some(self.to_story_facts()),
            pockets: Some(self.to_pockets()),
            bag,
            travel: None,
            grass_swarm: None,
            rate_music: None,
        }
    }
}

/// Action decision returned by `choose_leafgreen_move`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafGreenAction {
    /// Wait; controller is not yet accepting player input.
    Wait,
    /// Select Fight from the action menu (row 0).
    OpenFight,
    /// Select move slot `0..4` maximizing effective power against the opponent.
    UseMove(usize),
}

/// Pick the safest damaging move slot when LeafGreen's battle controller holds
/// input, returning `Wait` whenever the controller is busy.
pub fn choose_leafgreen_move(battle: &LeafGreenBattle) -> LeafGreenAction {
    match battle.control {
        BattleControl::Waiting => LeafGreenAction::Wait,
        BattleControl::ChooseAction => LeafGreenAction::OpenFight,
        BattleControl::ChooseMove => {
            let d1 = Gen3Type::from_id(battle.opponent.type1);
            let d2 = Gen3Type::from_id(battle.opponent.type2);
            let mut best: Option<(u32, usize)> = None;
            for slot in 0..4 {
                if battle.player.pp[slot] == 0 {
                    continue;
                }
                let id = battle.player.moves[slot];
                let Some(mv) = gen3_move(id) else {
                    continue;
                };
                if mv.power == 0 {
                    continue;
                }
                let stab = if battle.player.type1 == mv.move_type as u8
                    || battle.player.type2 == mv.move_type as u8
                {
                    15u32
                } else {
                    10u32
                };
                let eff = match (d1, d2) {
                    (Some(t1), Some(t2)) => u32::from(battle_effectiveness(mv.move_type, t1, t2)),
                    (Some(t1), None) => u32::from(crate::game::gen3_battle::type_effectiveness(
                        mv.move_type,
                        t1,
                    )),
                    _ => 10u32,
                };
                let score = u32::from(mv.power) * stab * eff;
                if best.is_none_or(|(prev, _)| score > prev) {
                    best = Some((score, slot));
                }
            }
            if let Some((_, slot)) = best {
                LeafGreenAction::UseMove(slot)
            } else {
                // Fall back to the first slot with remaining PP.
                let fallback = (0..4).find(|&slot| battle.player.pp[slot] > 0).unwrap_or(0);
                LeafGreenAction::UseMove(fallback)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::gen3::tests::record;

    fn put(mem: &mut [u8], addr: u32, bytes: &[u8]) {
        let off = if addr >= IWRAM {
            EWRAM_BYTES + (addr - IWRAM) as usize
        } else {
            (addr - EWRAM) as usize
        };
        mem[off..off + bytes.len()].copy_from_slice(bytes);
    }

    fn put_u16(mem: &mut [u8], addr: u32, val: u16) {
        put(mem, addr, &val.to_le_bytes());
    }

    fn put_u32(mem: &mut [u8], addr: u32, val: u32) {
        put(mem, addr, &val.to_le_bytes());
    }

    fn synthetic_lg() -> Vec<u8> {
        let mut mem = vec![0u8; SNAPSHOT_BYTES];
        let sb1 = 0x0202_5000u32;
        let sb2 = 0x0202_9000u32;
        let storage = 0x0202_a000u32;
        let key = 0x1234_5678u32;
        put_u32(&mut mem, SAVE_BLOCK_1_PTR, sb1);
        put_u32(&mut mem, SAVE_BLOCK_2_PTR, sb2);
        put_u32(&mut mem, POKEMON_STORAGE_PTR, storage);
        put_u32(&mut mem, sb2 + SB2_ENCRYPTION_KEY_OFFSET, key);
        put_u32(&mut mem, sb2 + SB2_TRAINER_ID_OFFSET, 0x1111_2222);

        put_u16(&mut mem, sb1 + SB1_POS_X, 6);
        put_u16(&mut mem, sb1 + SB1_POS_Y, 4);
        put(&mut mem, sb1 + SB1_MAP_GROUP, &[4, 3]);
        put_u32(&mut mem, sb1 + SB1_MONEY, 3000 ^ key);
        put_u16(&mut mem, sb1 + SB1_COINS, 50 ^ (key as u16));
        // 3 Potions (item 13), 5 Poke Balls (item 4).
        put_u16(&mut mem, sb1 + SB1_ITEMS, 13);
        put_u16(&mut mem, sb1 + SB1_ITEMS + 2, 3 ^ (key as u16));
        put_u16(&mut mem, sb1 + SB1_POKE_BALLS, 4);
        put_u16(&mut mem, sb1 + SB1_POKE_BALLS + 2, 5 ^ (key as u16));
        // Boulder + Cascade badges.
        put(&mut mem, sb1 + SB1_BADGES_BYTE, &[0b0000_0011]);
        // Game cleared flag 0x82c.
        put(&mut mem, sb1 + SB1_EVENT_FLAGS + 0x105, &[1 << 4]);

        let mon = record(4, 0x1234_5678, 0x1111_2222, 0x3fff_ffff);
        put(&mut mem, PARTY, &mon);
        put(&mut mem, PARTY_COUNT, &[1]);
        mem
    }

    #[test]
    fn follows_moved_save_blocks_and_rejects_tearing() {
        let a = synthetic_lg();
        let live = read_leafgreen_live(&a, &a).unwrap();
        assert_eq!(live.money, Some(3000));
        assert_eq!(live.coins, Some(50));
        assert_eq!(live.badges, Some(0b11));
        assert_eq!(live.game_cleared, Some(true));
        assert_eq!(live.bag.as_ref().unwrap().items[0].quantity, 3);
        assert_eq!(live.bag.as_ref().unwrap().balls[0].quantity, 5);
        assert_eq!(live.party.as_ref().unwrap()[0].member.species_index, 4);

        // Moving save block + changing encryption key between two snapshots
        // yields None for every changed pointer/key field rather than tearing.
        let mut b = a.clone();
        put_u32(&mut b, SAVE_BLOCK_1_PTR, 0x0202_5100);
        let torn = read_leafgreen_live(&a, &b).unwrap();
        assert_eq!(torn.save_block_1, None);
        assert_eq!(torn.money, None);
        assert_eq!(torn.bag, None);

        // Out-of-bounds SaveBlock1 pointer is refused.
        let mut bad = a.clone();
        put_u32(&mut bad, SAVE_BLOCK_1_PTR, EWRAM_END - 16);
        let bad_read = decode_leafgreen_snapshot(&bad).unwrap();
        assert_eq!(bad_read.save_block_1, None);
        assert_eq!(bad_read.money, None);
        assert_eq!(bad_read.bag, None);

        let obs = live.to_observation(42);
        assert_eq!(obs.game_id, "leafgreen-en-1.0");
        assert_eq!(obs.player.unwrap().money, 3000);
    }

    #[test]
    fn stale_battle_flags_and_wide_gen3_ids_fail_closed() {
        // Stale non-zero BATTLE_TYPE_FLAGS while cb2 == CB2_OVERWORLD must NOT report Battle.
        let mut overworld = synthetic_lg();
        put_u32(&mut overworld, MAIN_CALLBACK_2, thumb(0x0805_65b4)); // CB2_OVERWORLD
        put_u32(&mut overworld, BATTLE_TYPE_FLAGS, BATTLE_TYPE_TRAINER);
        let snap = decode_leafgreen_snapshot(&overworld).unwrap();
        assert_eq!(snap.battle, None);
        assert_eq!(snap.to_observation(1).scene, Scene::Overworld);

        // Key item ID > 255 must not be silently dropped into an empty Vec.
        let mut wide_bag = synthetic_lg();
        let sb1 = 0x0202_5000u32;
        let key_lo = 0x5678u16;
        put_u16(&mut wide_bag, sb1 + SB1_KEY_ITEMS, 361);
        put_u16(&mut wide_bag, sb1 + SB1_KEY_ITEMS + 2, 1 ^ key_lo);
        let wide_snap = decode_leafgreen_snapshot(&wide_bag).unwrap();
        assert_eq!(wide_snap.bag.as_ref().unwrap().key_items[0].item_id, 361);
        assert_eq!(wide_snap.to_pockets().key_items, None);
        let obs = wide_snap.to_observation(2);
        assert_eq!(obs.bag, None);
        assert!(obs.unknown.contains_key("bag"));

        // Move ID > 255 (e.g. BRICK_BREAK = 280) and link battles fail closed in Observation.
        let mut wide_mon = BattleMon {
            species: 4,
            attack: 12,
            defense: 10,
            speed: 13,
            sp_attack: 12,
            sp_defense: 10,
            moves: [280, 0, 0, 0],
            pp: [15, 0, 0, 0],
            type1: Gen3Type::Fire as u8,
            type2: Gen3Type::Fire as u8,
            hp: 20,
            max_hp: 20,
            level: 5,
            item: 0,
            status1: 0,
            status2: 0,
            stat_stages: [6; 8],
            personality: 1,
            ot_id: 2,
        };
        assert_eq!(battle_mon_to_pokemon(&wide_mon), None);
        wide_mon.moves = [33, 0, 0, 0];
        let mut link_snap = wide_snap;
        link_snap.battle = Some(LeafGreenBattle {
            battle_type_flags: BATTLE_TYPE_LINK,
            outcome: 0,
            action_cursor: 0,
            move_cursor: 0,
            control: BattleControl::Waiting,
            player: wide_mon.clone(),
            opponent: wide_mon,
        });
        let link_obs = link_snap.to_observation(3);
        assert_eq!(link_obs.scene, Scene::Battle);
        assert_eq!(link_obs.battle, None);
        assert!(link_obs.unknown.contains_key("battle"));
    }

    #[test]
    fn battle_chooser_picks_best_effective_move_and_waits_when_busy() {
        let base_mon = BattleMon {
            species: 4,
            attack: 12,
            defense: 10,
            speed: 13,
            sp_attack: 12,
            sp_defense: 10,
            moves: [33, 52, 45, 0], // Tackle, Ember, Growl
            pp: [35, 25, 40, 0],
            type1: Gen3Type::Fire as u8,
            type2: Gen3Type::Fire as u8,
            hp: 20,
            max_hp: 20,
            level: 5,
            item: 0,
            status1: 0,
            status2: 0,
            stat_stages: [6; 8],
            personality: 1,
            ot_id: 2,
        };
        let foe = BattleMon {
            species: 1,
            type1: Gen3Type::Grass as u8,
            type2: Gen3Type::Poison as u8,
            ..base_mon.clone()
        };
        let mut battle = LeafGreenBattle {
            battle_type_flags: 0,
            outcome: 0,
            action_cursor: 0,
            move_cursor: 0,
            control: BattleControl::Waiting,
            player: base_mon,
            opponent: foe,
        };
        assert_eq!(choose_leafgreen_move(&battle), LeafGreenAction::Wait);
        battle.control = BattleControl::ChooseAction;
        assert_eq!(choose_leafgreen_move(&battle), LeafGreenAction::OpenFight);
        battle.control = BattleControl::ChooseMove;
        assert_eq!(choose_leafgreen_move(&battle), LeafGreenAction::UseMove(1)); // Ember vs Grass
    }
}
