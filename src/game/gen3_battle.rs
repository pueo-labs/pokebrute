//! Clean-room Generation 3 factual type chart, status decoder, and core move
//! table used by the LeafGreen 1.0 live reader and battle chooser (#172).
//!
//! Only factual game numbers are stored here; no upstream code or text is copied.

use crate::story::StatusCondition;
use serde::{Deserialize, Serialize};

/// The 17 standard Generation 3 types using their internal IDs (Mystery = 9 omitted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum Gen3Type {
    Normal = 0,
    Fighting = 1,
    Flying = 2,
    Poison = 3,
    Ground = 4,
    Rock = 5,
    Bug = 6,
    Ghost = 7,
    Steel = 8,
    Fire = 10,
    Water = 11,
    Grass = 12,
    Electric = 13,
    Psychic = 14,
    Ice = 15,
    Dragon = 16,
    Dark = 17,
}

impl Gen3Type {
    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Normal),
            1 => Some(Self::Fighting),
            2 => Some(Self::Flying),
            3 => Some(Self::Poison),
            4 => Some(Self::Ground),
            5 => Some(Self::Rock),
            6 => Some(Self::Bug),
            7 => Some(Self::Ghost),
            8 => Some(Self::Steel),
            10 => Some(Self::Fire),
            11 => Some(Self::Water),
            12 => Some(Self::Grass),
            13 => Some(Self::Electric),
            14 => Some(Self::Psychic),
            15 => Some(Self::Ice),
            16 => Some(Self::Dragon),
            17 => Some(Self::Dark),
            _ => None,
        }
    }

    const fn chart_index(self) -> usize {
        match self {
            Self::Normal => 0,
            Self::Fighting => 1,
            Self::Flying => 2,
            Self::Poison => 3,
            Self::Ground => 4,
            Self::Rock => 5,
            Self::Bug => 6,
            Self::Ghost => 7,
            Self::Steel => 8,
            Self::Fire => 9,
            Self::Water => 10,
            Self::Grass => 11,
            Self::Electric => 12,
            Self::Psychic => 13,
            Self::Ice => 14,
            Self::Dragon => 15,
            Self::Dark => 16,
        }
    }
}

/// Gen 3 type multiplier scaled by 10: `0` (immune), `5` (0.5x), `10` (1x), `20` (2x).
/// Rows are attacker, columns are defender in `chart_index` order.
const GEN3_CHART: [[u8; 17]; 17] = [
    // NOR FIG FLY POI GRD ROC BUG GHO STL FIR WAT GRA ELE PSY ICE DRG DRK
    [
        10, 10, 10, 10, 10, 5, 10, 0, 5, 10, 10, 10, 10, 10, 10, 10, 10,
    ], // Normal
    [
        20, 10, 5, 5, 10, 20, 5, 0, 20, 10, 10, 10, 10, 5, 20, 10, 20,
    ], // Fighting
    [
        10, 20, 10, 10, 10, 5, 20, 10, 5, 10, 10, 20, 5, 10, 10, 10, 10,
    ], // Flying
    [
        10, 10, 10, 5, 5, 5, 10, 5, 0, 10, 10, 20, 10, 10, 10, 10, 10,
    ], // Poison
    [
        10, 10, 0, 20, 10, 20, 5, 10, 20, 20, 10, 5, 20, 10, 10, 10, 10,
    ], // Ground
    [
        10, 5, 20, 10, 5, 10, 20, 10, 5, 20, 10, 10, 10, 10, 20, 10, 10,
    ], // Rock
    [10, 5, 5, 5, 10, 10, 10, 5, 5, 5, 10, 20, 10, 20, 10, 10, 20], // Bug
    [
        0, 10, 10, 10, 10, 10, 10, 20, 5, 10, 10, 10, 10, 20, 10, 10, 5,
    ], // Ghost
    [
        10, 10, 10, 10, 10, 20, 10, 10, 5, 5, 5, 10, 5, 10, 20, 10, 10,
    ], // Steel
    [
        10, 10, 10, 10, 10, 5, 20, 10, 20, 5, 5, 20, 10, 10, 20, 5, 10,
    ], // Fire
    [
        10, 10, 10, 10, 20, 20, 10, 10, 10, 20, 5, 5, 10, 10, 10, 5, 10,
    ], // Water
    [10, 10, 5, 5, 20, 20, 5, 10, 5, 5, 20, 5, 10, 10, 10, 5, 10],  // Grass
    [
        10, 10, 20, 10, 0, 10, 10, 10, 10, 10, 20, 5, 5, 10, 10, 5, 10,
    ], // Electric
    [
        10, 20, 10, 20, 10, 10, 10, 10, 5, 10, 10, 10, 10, 5, 10, 10, 0,
    ], // Psychic
    [
        10, 10, 20, 10, 20, 10, 10, 10, 5, 5, 5, 20, 10, 10, 5, 20, 10,
    ], // Ice
    [
        10, 10, 10, 10, 10, 10, 10, 10, 5, 10, 10, 10, 10, 10, 10, 20, 10,
    ], // Dragon
    [
        10, 5, 10, 10, 10, 10, 10, 20, 5, 10, 10, 10, 10, 20, 10, 10, 5,
    ], // Dark
];

/// Return single-type Gen 3 effectiveness scaled by 10 (`0`, `5`, `10`, `20`).
pub const fn type_effectiveness(attack: Gen3Type, defend: Gen3Type) -> u8 {
    GEN3_CHART[attack.chart_index()][defend.chart_index()]
}

/// Return dual-type Gen 3 effectiveness scaled by 10 (`0`, `2`, `5`, `10`, `20`, `40`).
pub const fn battle_effectiveness(attack: Gen3Type, defend_1: Gen3Type, defend_2: Gen3Type) -> u8 {
    let first = type_effectiveness(attack, defend_1) as u16;
    if defend_1 as u8 == defend_2 as u8 {
        return first as u8;
    }
    let second = type_effectiveness(attack, defend_2) as u16;
    ((first * second) / 10) as u8
}

/// Decode a Gen 3 `status1` bitfield into `story::StatusCondition`.
pub const fn decode_gen3_status(raw: u32) -> StatusCondition {
    if raw == 0 {
        StatusCondition::Healthy
    } else if raw & 0x07 != 0 {
        StatusCondition::Asleep {
            turns: (raw & 0x07) as u8,
        }
    } else if raw & (1 << 7) != 0 || raw & (1 << 3) != 0 {
        StatusCondition::Poisoned
    } else if raw & (1 << 4) != 0 {
        StatusCondition::Burned
    } else if raw & (1 << 5) != 0 {
        StatusCondition::Frozen
    } else if raw & (1 << 6) != 0 {
        StatusCondition::Paralyzed
    } else {
        StatusCondition::Other((raw & 0xff) as u8)
    }
}

/// Factual metadata for a Generation 3 move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gen3Move {
    pub id: u16,
    pub name: &'static str,
    pub move_type: Gen3Type,
    pub power: u8,
    pub accuracy: u8,
    pub pp: u8,
}

const fn mv(
    id: u16,
    name: &'static str,
    move_type: Gen3Type,
    power: u8,
    accuracy: u8,
    pp: u8,
) -> Gen3Move {
    Gen3Move {
        id,
        name,
        move_type,
        power,
        accuracy,
        pp,
    }
}

/// Core factual Gen 3 move table covering Kanto starters, common early moves,
/// and all 7 FireRed/LeafGreen HMs.
pub const GEN3_CORE_MOVES: &[Gen3Move] = &[
    mv(10, "SCRATCH", Gen3Type::Normal, 40, 100, 35),
    mv(15, "CUT", Gen3Type::Normal, 50, 95, 30),
    mv(16, "GUST", Gen3Type::Flying, 40, 100, 35),
    mv(17, "WING_ATTACK", Gen3Type::Flying, 60, 100, 35),
    mv(19, "FLY", Gen3Type::Flying, 70, 95, 15),
    mv(22, "VINE_WHIP", Gen3Type::Grass, 35, 100, 10),
    mv(33, "TACKLE", Gen3Type::Normal, 35, 95, 35),
    mv(39, "TAIL_WHIP", Gen3Type::Normal, 0, 100, 30),
    mv(40, "POISON_STING", Gen3Type::Poison, 15, 100, 35),
    mv(44, "BITE", Gen3Type::Dark, 60, 100, 25),
    mv(45, "GROWL", Gen3Type::Normal, 0, 100, 40),
    mv(52, "EMBER", Gen3Type::Fire, 40, 100, 25),
    mv(53, "FLAMETHROWER", Gen3Type::Fire, 95, 100, 15),
    mv(55, "WATER_GUN", Gen3Type::Water, 40, 100, 25),
    mv(57, "SURF", Gen3Type::Water, 95, 100, 15),
    mv(58, "ICE_BEAM", Gen3Type::Ice, 95, 100, 10),
    mv(70, "STRENGTH", Gen3Type::Normal, 80, 100, 15),
    mv(73, "LEECH_SEED", Gen3Type::Grass, 0, 90, 10),
    mv(75, "RAZOR_LEAF", Gen3Type::Grass, 55, 95, 25),
    mv(79, "SLEEP_POWDER", Gen3Type::Grass, 0, 75, 15),
    mv(85, "THUNDERBOLT", Gen3Type::Electric, 95, 100, 15),
    mv(89, "EARTHQUAKE", Gen3Type::Ground, 100, 100, 10),
    mv(93, "CONFUSION", Gen3Type::Psychic, 50, 100, 25),
    mv(94, "PSYCHIC", Gen3Type::Psychic, 90, 100, 10),
    mv(98, "QUICK_ATTACK", Gen3Type::Normal, 40, 100, 30),
    mv(127, "WATERFALL", Gen3Type::Water, 80, 100, 15),
    mv(145, "BUBBLE", Gen3Type::Water, 20, 100, 30),
    mv(148, "FLASH", Gen3Type::Normal, 0, 70, 20),
    mv(163, "SLASH", Gen3Type::Normal, 70, 100, 20),
    mv(232, "METAL_CLAW", Gen3Type::Steel, 50, 95, 35),
    mv(249, "ROCK_SMASH", Gen3Type::Fighting, 20, 100, 15),
    mv(280, "BRICK_BREAK", Gen3Type::Fighting, 75, 100, 15),
];

/// Look up a move in `GEN3_CORE_MOVES` by Gen 3 move ID.
pub fn gen3_move(id: u16) -> Option<Gen3Move> {
    GEN3_CORE_MOVES.iter().copied().find(|entry| entry.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gen3_type_chart_and_status_match_generation_3_rules() {
        assert_eq!(type_effectiveness(Gen3Type::Normal, Gen3Type::Ghost), 0);
        assert_eq!(type_effectiveness(Gen3Type::Ghost, Gen3Type::Psychic), 20);
        assert_eq!(type_effectiveness(Gen3Type::Psychic, Gen3Type::Dark), 0);
        assert_eq!(type_effectiveness(Gen3Type::Dark, Gen3Type::Steel), 5);
        assert_eq!(type_effectiveness(Gen3Type::Fire, Gen3Type::Steel), 20);
        assert_eq!(
            battle_effectiveness(Gen3Type::Electric, Gen3Type::Water, Gen3Type::Flying),
            40
        );
        assert_eq!(
            battle_effectiveness(Gen3Type::Ground, Gen3Type::Fire, Gen3Type::Flying),
            0
        );
        assert_eq!(
            battle_effectiveness(Gen3Type::Grass, Gen3Type::Water, Gen3Type::Ground),
            40
        );
        assert_eq!(
            battle_effectiveness(Gen3Type::Water, Gen3Type::Fire, Gen3Type::Rock),
            40
        );
        assert_eq!(decode_gen3_status(0), StatusCondition::Healthy);
        assert_eq!(decode_gen3_status(3), StatusCondition::Asleep { turns: 3 });
        assert_eq!(decode_gen3_status(1 << 3), StatusCondition::Poisoned);
        assert_eq!(decode_gen3_status(1 << 4), StatusCondition::Burned);
        assert_eq!(decode_gen3_status(1 << 5), StatusCondition::Frozen);
        assert_eq!(decode_gen3_status(1 << 6), StatusCondition::Paralyzed);
        assert_eq!(decode_gen3_status(1 << 7), StatusCondition::Poisoned);
        assert_eq!(gen3_move(232).unwrap().move_type, Gen3Type::Steel);
        assert_eq!(gen3_move(52).unwrap().power, 40);
    }
}
