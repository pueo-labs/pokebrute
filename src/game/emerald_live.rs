//! Tear-safe live reader for English Emerald 1.0 (#174).
//!
//! Follows Emerald's dynamic `SaveBlock1` (`0x03005d8c`), `SaveBlock2`
//! (`0x03005d90`), and `PokemonStorage` (`0x03005d94`) pointers and encryption
//! key (`block2 + 0xac`) freshly on every snapshot (never cached across
//! frames), requires two agreeing checksum-verified decodes, and never reads
//! `gRngValue`. Reuses `leafgreen_live` byte decoders and `gen3` / `gen3_battle`.

use super::{
    gen3::Gen3PartyDetail,
    leafgreen::Place,
    leafgreen_live::{
        BattleControl, BattleMon, Gen3ItemSlot, LeafGreenBattle, MapCell, agree,
        battle_mon_to_pokemon, decode_battle_mon, decode_current_cell_at, decode_foe_party_at,
        decode_party_list, decode_pocket, detail_to_pokemon, read_u8, read_u16, read_u32,
        valid_block_ptr,
    },
};
use crate::{
    observation::{
        Bag, Battle, BattleKind, ItemCount, Location, Observation, Player, Pokemon, Policy,
        SCHEMA_VERSION, Scene,
    },
    story::{Pockets, StoryFacts},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const EWRAM_BYTES: usize = 0x4_0000;
const IWRAM_BYTES: usize = 0x8000;
const SNAPSHOT_BYTES: usize = EWRAM_BYTES + IWRAM_BYTES;

// Dynamic save-block pointers (IWRAM) and block sizes (`pokeemerald` `include/global.h`).
const SAVE_BLOCK_1_PTR: u32 = 0x0300_5d8c;
const SAVE_BLOCK_2_PTR: u32 = 0x0300_5d90;
const POKEMON_STORAGE_PTR: u32 = 0x0300_5d94;
const SAVE_BLOCK_1_SIZE: u32 = 0x3d88;
const SAVE_BLOCK_2_SIZE: u32 = 0xf2c;
const POKEMON_STORAGE_SIZE: u32 = 0x83d0;

// SaveBlock2 offsets.
const SB2_TRAINER_ID_OFFSET: u32 = 0x0a;
const SB2_ENCRYPTION_KEY_OFFSET: u32 = 0xac;

// SaveBlock1 offsets.
const SB1_POS_X: u32 = 0x00;
const SB1_POS_Y: u32 = 0x02;
const SB1_MAP_GROUP: u32 = 0x04;
const SB1_MAP_NUM: u32 = 0x05;
const SB1_MONEY: u32 = 0x490;
const SB1_COINS: u32 = 0x494;
const SB1_ITEMS: u32 = 0x560;
const SB1_KEY_ITEMS: u32 = 0x5d8;
const SB1_POKE_BALLS: u32 = 0x650;
const SB1_TM_HMS: u32 = 0x690;
const SB1_BERRIES: u32 = 0x790;
const SB1_EVENT_FLAGS: u32 = 0x1270;
const SB1_BADGES_LOW_BYTE: u32 = 0x137c; // flag 0x867 in bit 7
const SB1_BADGES_HIGH_BYTE: u32 = 0x137d; // flags 0x868..=0x86e in bits 0..=6
const FLAG_GAME_CLEARED: u16 = 0x864;

const BAG_ITEMS_SLOTS: usize = 30;
const BAG_KEY_ITEMS_SLOTS: usize = 30;
const BAG_BALLS_SLOTS: usize = 16;
const BAG_TM_HM_SLOTS: usize = 64;
const BAG_BERRIES_SLOTS: usize = 46;

// Party, battle, map, and script addresses (`docs/roads.md`, `pokeemerald.sym`).
const PARTY_COUNT: u32 = 0x0202_44e9;
const PARTY: u32 = 0x0202_44ec;
const FOE_PARTY: u32 = 0x0202_4744;
const BATTLE_TYPE_FLAGS: u32 = 0x0202_2fec;
const BATTLE_MONS: u32 = 0x0202_4084;
const BATTLE_MON_SIZE: u32 = 0x58;
const BATTLE_OUTCOME: u32 = 0x0202_433a;
const ACTION_CURSOR: u32 = 0x0202_44ac;
const MOVE_CURSOR: u32 = 0x0202_44b0;
const BATTLER_CONTROLLER_FUNCS: u32 = 0x0300_5d60;
const VMAP_ADDR: u32 = 0x0300_5dc0;
const MAIN_CALLBACK_2: u32 = 0x0300_22c4;
const SCRIPT_STATUS: u32 = 0x0300_0e38;
const FIELD_LOCK: u32 = 0x0300_0f2c;

const fn thumb(addr: u32) -> u32 {
    addr | 1
}

// CB2_OVERWORLD verified live on emerald.gba + progress.sav (0x08085e5d).
// CB2_BATTLE_MAIN verified as the 15-ref 0x08038420 callback in emerald.gba
// (not yet live-tested inside an active Emerald battle).
const CB2_BATTLE_MAIN: u32 = thumb(0x0803_8420);
const CB2_OVERWORLD: u32 = thumb(0x0808_5e5c);
const HANDLE_INPUT_CHOOSE_ACTION: u32 = thumb(0x0805_7588);
const HANDLE_INPUT_CHOOSE_MOVE: u32 = thumb(0x0805_7bfc);

const BATTLE_TYPE_TRAINER: u32 = 1 << 3;
const BATTLE_TYPE_LINK: u32 = 1 << 1;

/// All five Emerald 1.0 bag pockets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmeraldBag {
    pub items: Vec<Gen3ItemSlot>,
    pub key_items: Vec<Gen3ItemSlot>,
    pub balls: Vec<Gen3ItemSlot>,
    pub tm_hms: Vec<Gen3ItemSlot>,
    pub berries: Vec<Gen3ItemSlot>,
}

/// Decoded single-snapshot state from Emerald 1.0 RAM (every pointer resolved
/// freshly inside this snapshot only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmeraldSnapshot {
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
    pub bag: Option<EmeraldBag>,
    pub party: Option<Vec<Gen3PartyDetail>>,
    pub foe_party: Option<Vec<Gen3PartyDetail>>,
    pub battle: Option<LeafGreenBattle>,
    pub current_cell: Option<MapCell>,
    pub callback2: u32,
    pub in_overworld: bool,
    pub control: bool,
}

/// Read an event flag from a validated Emerald `SaveBlock1` slice.
pub fn read_save_block_flag(snapshot: &[u8], sb1: u32, flag_id: u16) -> Option<bool> {
    let byte_off = u32::from(flag_id / 8);
    if byte_off >= 0x120 {
        return None;
    }
    let byte = read_u8(snapshot, sb1 + SB1_EVENT_FLAGS + byte_off)?;
    Some(byte & (1 << (flag_id % 8)) != 0)
}

/// Decode Emerald's 8 Hoenn badges (`flags 0x867..=0x86e`) from bytes `0x137c..=0x137d`.
fn read_emerald_badges(snapshot: &[u8], sb1: u32) -> Option<u8> {
    let low = read_u8(snapshot, sb1 + SB1_BADGES_LOW_BYTE)?;
    let high = read_u8(snapshot, sb1 + SB1_BADGES_HIGH_BYTE)?;
    Some((low >> 7) | ((high & 0x7f) << 1))
}

/// Decode one Emerald 1.0 snapshot strictly from its own pointers and key.
pub fn decode_emerald_snapshot(snapshot: &[u8]) -> Option<EmeraldSnapshot> {
    if snapshot.len() != SNAPSHOT_BYTES {
        return None;
    }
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
                        Some(EmeraldBag {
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
            let badges = read_emerald_badges(snapshot, sb1);
            let game_cleared = read_save_block_flag(snapshot, sb1, FLAG_GAME_CLEARED);
            (place, money, coins, badges, game_cleared, bag)
        }
        None => (None, None, None, None, None, None),
    };

    let party = read_u8(snapshot, PARTY_COUNT)
        .and_then(|count| decode_party_list(snapshot, PARTY, usize::from(count)));
    let foe_party = decode_foe_party_at(snapshot, FOE_PARTY);

    let callback2 = read_u32(snapshot, MAIN_CALLBACK_2).unwrap_or(0);
    let battle_flags = read_u32(snapshot, BATTLE_TYPE_FLAGS).unwrap_or(0);
    // Gate solely on CB2_BATTLE_MAIN; never trust stale post-battle flags.
    let battle = if callback2 == CB2_BATTLE_MAIN {
        (|| {
            let player: BattleMon = decode_battle_mon(snapshot, BATTLE_MONS)?;
            let opponent: BattleMon = decode_battle_mon(snapshot, BATTLE_MONS + BATTLE_MON_SIZE)?;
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

    let current_cell = place.and_then(|p| decode_current_cell_at(snapshot, VMAP_ADDR, p));
    let in_overworld = callback2 == CB2_OVERWORLD;
    let control = in_overworld
        && read_u8(snapshot, FIELD_LOCK) == Some(0)
        && read_u8(snapshot, SCRIPT_STATUS) == Some(2);

    Some(EmeraldSnapshot {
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
        callback2,
        in_overworld,
        control,
    })
}

/// Tear-safe two-snapshot Emerald 1.0 decode.
pub fn read_emerald_live(previous: &[u8], current: &[u8]) -> Option<EmeraldSnapshot> {
    let a = decode_emerald_snapshot(previous)?;
    let b = decode_emerald_snapshot(current)?;
    Some(EmeraldSnapshot {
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
        callback2: if a.callback2 == b.callback2 {
            a.callback2
        } else {
            0
        },
        in_overworld: a.in_overworld && b.in_overworld,
        control: a.control && b.control,
    })
}

impl EmeraldSnapshot {
    pub fn to_story_facts(&self) -> StoryFacts {
        let mut flags = BTreeMap::new();
        if let Some(cleared) = self.game_cleared {
            flags.insert("game_cleared".into(), cleared);
        }
        StoryFacts {
            flags,
            // Single-region Gen 3 sets the unused Johto byte to Some(0) once
            // badges are read so `total_badges()` reflects all 8 Hoenn badges.
            johto_badges: self.badges.map(|_| 0),
            kanto_badges: self.badges,
            pokegear_flags: None,
            indigo_fly_unlocked: None,
            weekday: None,
        }
    }

    pub fn to_pockets(&self) -> Pockets {
        let convert = |list: &[Gen3ItemSlot]| -> Option<Vec<ItemCount>> {
            let mut out = Vec::with_capacity(list.len());
            for slot in list {
                out.push(ItemCount {
                    item: u8::try_from(slot.item_id).ok()?,
                    count: u8::try_from(slot.quantity).ok()?,
                });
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

    /// Convert into `Observation`, never clamping wide Gen 3 IDs and recording
    /// every unread or unrepresentable field inside `unknown`.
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
            game_id: "emerald-en-1.0".into(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::gen3::tests::record;

    fn put(mem: &mut [u8], addr: u32, bytes: &[u8]) {
        let off = if addr >= 0x0300_0000 {
            EWRAM_BYTES + (addr - 0x0300_0000) as usize
        } else {
            (addr - 0x0200_0000) as usize
        };
        mem[off..off + bytes.len()].copy_from_slice(bytes);
    }

    fn synthetic_emerald() -> Vec<u8> {
        let mut mem = vec![0u8; SNAPSHOT_BYTES];
        let sb1 = 0x0202_5800u32;
        let sb2 = 0x0202_4400u32;
        let storage = 0x0202_9600u32;
        let key = 0x55aa_1234u32;
        put(&mut mem, SAVE_BLOCK_1_PTR, &sb1.to_le_bytes());
        put(&mut mem, SAVE_BLOCK_2_PTR, &sb2.to_le_bytes());
        put(&mut mem, POKEMON_STORAGE_PTR, &storage.to_le_bytes());
        put(
            &mut mem,
            sb2 + SB2_ENCRYPTION_KEY_OFFSET,
            &key.to_le_bytes(),
        );
        put(
            &mut mem,
            sb2 + SB2_TRAINER_ID_OFFSET,
            &0x2222_3333u32.to_le_bytes(),
        );
        put(&mut mem, sb1 + SB1_POS_X, &10u16.to_le_bytes());
        put(&mut mem, sb1 + SB1_POS_Y, &12u16.to_le_bytes());
        put(&mut mem, sb1 + SB1_MAP_GROUP, &[0, 9]);
        put(&mut mem, sb1 + SB1_MONEY, &(4200u32 ^ key).to_le_bytes());
        put(
            &mut mem,
            sb1 + SB1_COINS,
            &(25u16 ^ (key as u16)).to_le_bytes(),
        );
        put(&mut mem, sb1 + SB1_ITEMS, &13u16.to_le_bytes());
        put(
            &mut mem,
            sb1 + SB1_ITEMS + 2,
            &(2u16 ^ (key as u16)).to_le_bytes(),
        );
        // Badges: Stone (0x137c bit 7) + Knuckle (0x137d bit 0) + game_cleared (0x137c bit 4).
        put(&mut mem, sb1 + SB1_BADGES_LOW_BYTE, &[0x90, 0x01]);
        let mon = record(255, 0x1234_5678, 0x2222_3333, 0x3fff_ffff);
        put(&mut mem, PARTY, &mon);
        put(&mut mem, PARTY_COUNT, &[1]);
        put(&mut mem, MAIN_CALLBACK_2, &CB2_OVERWORLD.to_le_bytes());
        put(
            &mut mem,
            BATTLE_TYPE_FLAGS,
            &BATTLE_TYPE_TRAINER.to_le_bytes(),
        );
        mem
    }

    #[test]
    fn emerald_reader_decodes_split_badges_rejects_tearing_and_ignores_stale_battle_flags() {
        let a = synthetic_emerald();
        let live = read_emerald_live(&a, &a).unwrap();
        assert_eq!(live.money, Some(4200));
        assert_eq!(live.coins, Some(25));
        assert_eq!(live.badges, Some(0b11)); // Stone + Knuckle across 0x137c/0x137d
        assert_eq!(live.game_cleared, Some(true));
        assert_eq!(live.battle, None); // stale BATTLE_TYPE_FLAGS ignored in overworld
        assert_eq!(live.to_observation(1).scene, Scene::Overworld);
        assert_eq!(live.to_observation(1).game_id, "emerald-en-1.0");
        assert_eq!(live.bag.as_ref().unwrap().items[0].quantity, 2);

        // Moving SaveBlock1 pointer between snapshots rejects torn reads.
        let mut b = a.clone();
        put(&mut b, SAVE_BLOCK_1_PTR, &0x0202_5900u32.to_le_bytes());
        let torn = read_emerald_live(&a, &b).unwrap();
        assert_eq!(torn.save_block_1, None);
        assert_eq!(torn.money, None);
        assert_eq!(torn.bag, None);

        // Wide key item ID (> 255) fails closed in Observation.
        let mut wide = a.clone();
        let sb1 = 0x0202_5800u32;
        put(&mut wide, sb1 + SB1_KEY_ITEMS, &360u16.to_le_bytes());
        put(
            &mut wide,
            sb1 + SB1_KEY_ITEMS + 2,
            &(1u16 ^ 0x1234u16).to_le_bytes(),
        );
        let wide_snap = decode_emerald_snapshot(&wide).unwrap();
        assert_eq!(wide_snap.to_pockets().key_items, None);
        let obs = wide_snap.to_observation(2);
        assert_eq!(obs.bag, None);
        assert!(obs.unknown.contains_key("bag"));
    }
}
