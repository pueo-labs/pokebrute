//! Fishing, headbutt, and Odd Egg rules of English Crystal 1.1.
//!
//! The tables are generated from pret/pokecrystal (`method_tables.rs`). The
//! rules here follow `engine/events/fish.asm`, `engine/events/treemons.asm`,
//! and `engine/events/odd_egg.asm` at the same commit. Nothing here reads a
//! game or presses a button: these are the denominators and the species a
//! method can roll, so a log can name them.

use super::{Dvs, gen2_shiny, method_tables as data, tables};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rod {
    Old,
    Good,
    Super,
}

impl Rod {
    /// The rod an item id names (`OLD_ROD` 0x3a, `GOOD_ROD` 0x3b,
    /// `SUPER_ROD` 0x3d in pret constants/item_constants.asm).
    pub fn from_item(item: u8) -> Option<Self> {
        match item {
            0x3a => Some(Self::Old),
            0x3b => Some(Self::Good),
            0x3d => Some(Self::Super),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Old => "Old Rod",
            Self::Good => "Good Rod",
            Self::Super => "Super Rod",
        }
    }
}

/// The fishing swarm the game has active today, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FishSwarm {
    None,
    Qwilfish,
    Remoraid,
}

/// One thing a method can produce, with its share of `Rolls::of`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Roll {
    pub species: u8,
    pub level: u8,
    pub share: u16,
}

/// What one table can produce. Shares add up to `of`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rolls {
    pub rolls: Vec<Roll>,
    pub of: u16,
}

impl Rolls {
    fn merged(slots: impl Iterator<Item = Roll>, of: u16) -> Self {
        let mut rolls: Vec<Roll> = Vec::new();
        for slot in slots {
            match rolls
                .iter_mut()
                .find(|roll| roll.species == slot.species && roll.level == slot.level)
            {
                Some(roll) => roll.share += slot.share,
                None => rolls.push(slot),
            }
        }
        Self { rolls, of }
    }

    pub fn has(&self, species: u8) -> bool {
        self.rolls.iter().any(|roll| roll.species == species)
    }

    /// "Magikarp Lv 10 (85%), Krabby Lv 10 (15%)".
    pub fn describe(&self) -> String {
        self.rolls
            .iter()
            .map(|roll| {
                format!(
                    "{} Lv {} ({}%)",
                    species_name(roll.species),
                    roll.level,
                    (u32::from(roll.share) * 100 + u32::from(self.of) / 2) / u32::from(self.of)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

pub fn species_name(index: u8) -> &'static str {
    tables::CRYSTAL_SPECIES
        .get(usize::from(index))
        .copied()
        .filter(|name| !name.is_empty())
        .unwrap_or("an unknown species")
}

const FISHGROUP_QWILFISH_SWARM: u8 = 6;
const FISHGROUP_REMORAID_SWARM: u8 = 7;
const FISHGROUP_QWILFISH: u8 = 11;
const FISHGROUP_REMORAID: u8 = 12;

/// The fish group the game uses on this map today (`GetFishGroupIndex`).
/// None when the map has no fishing table or is not a known map.
pub fn fish_group(map: &str, swarm: FishSwarm) -> Option<u8> {
    let (group, number, _) = tables::CRYSTAL_MAPS.iter().find(|entry| entry.2 == map)?;
    let own = data::MAP_FISH_GROUP
        .iter()
        .find(|entry| entry.0 == *group && entry.1 == *number)?
        .2;
    // `FISHGROUP_NONE`: the game has no fish there.
    if own == 0 {
        return None;
    }
    Some(match (own, swarm) {
        (FISHGROUP_QWILFISH, FishSwarm::Qwilfish) => FISHGROUP_QWILFISH_SWARM,
        (FISHGROUP_REMORAID, FishSwarm::Remoraid) => FISHGROUP_REMORAID_SWARM,
        _ => own,
    })
}

/// Named maps the pinned table gives no fish group.
#[cfg(test)]
pub(crate) fn maps_without_fish() -> Vec<&'static str> {
    tables::CRYSTAL_MAPS
        .iter()
        .filter(|entry| fish_group(entry.2, FishSwarm::None).is_none())
        .map(|entry| entry.2)
        .collect()
}

/// The group and number of a named Crystal map.
pub fn map_key(map: &str) -> Option<(u8, u8)> {
    tables::CRYSTAL_MAPS
        .iter()
        .find(|entry| entry.2 == map)
        .map(|entry| (entry.0, entry.1))
}

/// The name of a Crystal map by group and number.
pub fn map_name(group: u8, number: u8) -> Option<&'static str> {
    tables::CRYSTAL_MAPS
        .iter()
        .find(|entry| entry.0 == group && entry.1 == number)
        .map(|entry| entry.2)
}

/// Every named Crystal 1.1 map entry `(group, number, name)`.
pub fn crystal_maps() -> &'static [(u8, u8, &'static str)] {
    &tables::CRYSTAL_MAPS
}

/// Whether Crystal 1.1's permission table marks `collision` as land.
pub fn is_crystal_land(collision: u8) -> bool {
    tables::CRYSTAL_LAND[usize::from(collision)]
}

/// The chance of a bite on one cast, out of 256. Every group in the pinned
/// table uses the same threshold.
pub fn bite_chance(group: u8) -> Option<u16> {
    let (threshold, _) = data::FISH_GROUPS.get(usize::from(group.checked_sub(1)?))?;
    // `call Random` then `cp [hl]`, `jr nc, .no_bite`: a bite when the byte
    // is below the threshold.
    Some(u16::from(*threshold))
}

/// What a bite can be with this rod, out of 256. `night` picks the night
/// column of a time slot; morning and day share the other.
pub fn fish_rolls(group: u8, rod: Rod, night: bool) -> Option<Rolls> {
    let (_, tables) = data::FISH_GROUPS.get(usize::from(group.checked_sub(1)?))?;
    let slots = tables[rod as usize];
    let mut below = 0u16;
    let mut rolls = Vec::with_capacity(slots.len());
    for (index, (threshold, species, level)) in slots.iter().enumerate() {
        // The byte is compared with each threshold in turn and the first
        // slot that is not below it wins, so a slot covers the values
        // above the last threshold up to and including its own.
        let upto = u16::from(*threshold) + 1;
        let share = if index == 0 { upto } else { upto - below };
        below = upto;
        let (species, level) = if *species == 0 {
            let (day, day_level, dark, dark_level) = *data::TIME_FISH.get(usize::from(*level))?;
            if night {
                (dark, dark_level)
            } else {
                (day, day_level)
            }
        } else {
            (*species, *level)
        };
        rolls.push(Roll {
            species,
            level,
            share,
        });
    }
    (below == 256).then(|| Rolls::merged(rolls.into_iter(), 256))
}

/// The two tables of a map's headbutt trees, out of 100.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trees {
    /// pret's name for the set: canyon, town, route, kanto, lake, forest.
    pub set: &'static str,
    pub common: Rolls,
    pub rare: Rolls,
}

/// What one tree is to one trainer (pret `GetTreeScore` and `GetTreeMon`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeScore {
    /// A battle 1 time in 10, from the common table.
    Bad,
    /// A battle 5 times in 10, from the common table.
    Good,
    /// A battle 8 times in 10, from the rare table.
    Rare,
}

impl TreeScore {
    pub fn name(self) -> &'static str {
        match self {
            TreeScore::Bad => "bad",
            TreeScore::Good => "good",
            TreeScore::Rare => "rare",
        }
    }

    /// Shakes out of ten that start a battle.
    pub fn battles_in_ten(self) -> u8 {
        match self {
            TreeScore::Bad => 1,
            TreeScore::Good => 5,
            TreeScore::Rare => 8,
        }
    }

    pub fn rare_table(self) -> bool {
        self == TreeScore::Rare
    }
}

/// The score of the tree at map tile (`x`, `y`) for a trainer ID.
///
/// The game takes the tile the player faces in its object coordinates,
/// which are the map coordinates plus four, works out
/// `(x * y + x + y) / 5 mod 10`, and subtracts the trainer ID mod 10. A
/// difference of 0 is the rare tree, 1 to 4 a good one, and 5 to 9 a bad
/// one. The game keeps each coordinate in one byte, so the four is added
/// in 8 bits and the sum fits in 16.
pub fn tree_score(x: u8, y: u8, trainer_id: u16) -> TreeScore {
    let (x, y) = (u16::from(x.wrapping_add(4)), u16::from(y.wrapping_add(4)));
    let sum = x * y + x + y;
    let place = (sum / 5) % 10;
    match (place + 10 - trainer_id % 10) % 10 {
        0 => TreeScore::Rare,
        1..=4 => TreeScore::Good,
        _ => TreeScore::Bad,
    }
}

/// The headbutt tables of this map. None when its trees hold nothing or
/// the map has none. Which table one tree uses is its `tree_score`.
pub fn trees(map: &str) -> Option<Trees> {
    let set = data::TREE_MAPS.iter().find(|entry| entry.0 == map)?.1;
    let (name, common, rare) = data::TREE_SETS.get(usize::from(set.checked_sub(1)?))?;
    let rolls = |slots: &[data::TreeSlot]| {
        Rolls::merged(
            slots.iter().map(|(percent, species, level)| Roll {
                species: *species,
                level: *level,
                share: u16::from(*percent),
            }),
            100,
        )
    };
    Some(Trees {
        set: name,
        common: rolls(common),
        rare: rolls(rare),
    })
}

/// One Odd Egg the game can hand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OddEgg {
    pub species: u8,
    pub dvs: Dvs,
    pub shiny: bool,
    pub percent: u8,
}

/// Every Odd Egg of the international game, with its chance in percent.
/// The DVs are fixed by the table: each species has one plain egg at 0 in
/// every DV and one shiny egg at Attack 2 and Defense, Speed, and Special
/// 10. There is no other spread, so there is no perfect Odd Egg.
pub fn odd_eggs() -> Vec<OddEgg> {
    data::ODD_EGGS
        .iter()
        .map(|(percent, species, [attack, defense, speed, special])| {
            let dvs = Dvs::from_packed([attack << 4 | defense, speed << 4 | special]);
            OddEgg {
                species: *species,
                shiny: gen2_shiny(&dvs),
                dvs,
                percent: *percent,
            }
        })
        .collect()
}

/// The chance in percent that an Odd Egg is shiny.
pub fn odd_egg_shiny_percent() -> u8 {
    odd_eggs()
        .iter()
        .filter(|egg| egg.shiny)
        .map(|egg| egg.percent)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGIKARP: u8 = 129;
    const KRABBY: u8 = 98;
    const CORSOLA: u8 = 222;
    const STARYU: u8 = 120;
    const QWILFISH: u8 = 211;
    const HERACROSS: u8 = 214;

    #[test]
    fn a_tree_is_scored_from_its_tile_and_the_trainer_id() {
        // Tile (0, 0) is (4, 4) to the game: 4 * 4 + 4 + 4 = 24, a fifth
        // of it is 4, and 4 mod 10 is 4.
        assert_eq!(tree_score(0, 0, 4), TreeScore::Rare);
        assert_eq!(tree_score(0, 0, 65534), TreeScore::Rare);
        for id in [0, 1, 2, 3] {
            assert_eq!(tree_score(0, 0, id), TreeScore::Good, "id {id}");
        }
        for id in [5, 6, 7, 8, 9] {
            assert_eq!(tree_score(0, 0, id), TreeScore::Bad, "id {id}");
        }
        // Every trainer has one rare tree score in ten, four good, and
        // five bad, whatever the tile.
        for (x, y) in [(16, 14), (3, 40), (255, 255)] {
            let scores: Vec<_> = (0..10).map(|id| tree_score(x, y, id)).collect();
            let count = |wanted| scores.iter().filter(|score| **score == wanted).count();
            assert_eq!(count(TreeScore::Rare), 1);
            assert_eq!(count(TreeScore::Good), 4);
            assert_eq!(count(TreeScore::Bad), 5);
        }
        // The game adds the four in one byte: 255 becomes 3, and
        // 3 * 3 + 3 + 3 = 15, a fifth of which is 3. The largest sum,
        // 255 * 255 + 510 = 65535, fits in 16 bits.
        assert_eq!(tree_score(255, 255, 3), TreeScore::Rare);
        // 65535 / 5 = 13107, and 13107 mod 10 is 7.
        assert_eq!(tree_score(251, 251, 7), TreeScore::Rare);
        assert_eq!(TreeScore::Rare.battles_in_ten(), 8);
        assert_eq!(TreeScore::Good.battles_in_ten(), 5);
        assert_eq!(TreeScore::Bad.battles_in_ten(), 1);
        assert!(TreeScore::Rare.rare_table());
        assert!(!TreeScore::Good.rare_table());
        assert_eq!(TreeScore::Bad.name(), "bad");
    }

    #[test]
    fn every_fishing_table_adds_up_and_names_real_species() {
        for group in 1..=13u8 {
            assert_eq!(bite_chance(group), Some(128), "group {group}");
            for rod in [Rod::Old, Rod::Good, Rod::Super] {
                for night in [false, true] {
                    let rolls = fish_rolls(group, rod, night).unwrap();
                    let total: u16 = rolls.rolls.iter().map(|roll| roll.share).sum();
                    assert_eq!((total, rolls.of), (256, 256), "group {group} {rod:?}");
                    for roll in &rolls.rolls {
                        assert!((1..=251).contains(&roll.species));
                        assert!([5, 10, 20, 40].contains(&roll.level));
                    }
                }
            }
        }
        assert!(fish_rolls(0, Rod::Old, false).is_none());
        assert!(fish_rolls(14, Rod::Old, false).is_none());
        assert!(bite_chance(0).is_none());
    }

    #[test]
    fn the_shore_tables_match_the_pinned_source() {
        // Route 29 is FISHGROUP_SHORE. Old Rod: Magikarp twice, then Krabby.
        let group = fish_group("ROUTE_29", FishSwarm::None).unwrap();
        assert_eq!(group, 1);
        let old = fish_rolls(group, Rod::Old, false).unwrap();
        assert_eq!(
            old.rolls,
            vec![
                Roll {
                    species: MAGIKARP,
                    level: 10,
                    share: 218
                },
                Roll {
                    species: KRABBY,
                    level: 10,
                    share: 38
                },
            ]
        );
        assert_eq!(old.describe(), "Magikarp Lv 10 (85%), Krabby Lv 10 (15%)");
        // The Good Rod's last slot is by time: Corsola by day, Staryu at
        // night, and the rest does not change.
        let day = fish_rolls(group, Rod::Good, false).unwrap();
        let night = fish_rolls(group, Rod::Good, true).unwrap();
        assert!(day.has(CORSOLA) && !day.has(STARYU));
        assert!(night.has(STARYU) && !night.has(CORSOLA));
        assert_eq!(day.rolls[0], night.rolls[0]);
        // A rod is read from an item id, and nothing else is a rod.
        assert_eq!(Rod::from_item(0x3a), Some(Rod::Old));
        assert_eq!(Rod::from_item(0x3d), Some(Rod::Super));
        assert_eq!(Rod::from_item(0x3c), None);
        assert_eq!(Rod::from_item(0), None);
    }

    #[test]
    fn a_fishing_swarm_changes_the_group_only_where_the_game_does() {
        // Route 32 is FISHGROUP_QWILFISH. No map in the pinned table uses
        // FISHGROUP_REMORAID, so the Remoraid swarm changes no map: Route 44
        // is FISHGROUP_POND.
        assert_eq!(fish_group("ROUTE_32", FishSwarm::None), Some(11));
        assert_eq!(fish_group("ROUTE_32", FishSwarm::Qwilfish), Some(6));
        assert_eq!(fish_group("ROUTE_32", FishSwarm::Remoraid), Some(11));
        assert_eq!(fish_group("ROUTE_44", FishSwarm::Remoraid), Some(4));
        // Routes 12 and 13 have the Qwilfish table that no swarm replaces.
        assert_eq!(fish_group("ROUTE_12", FishSwarm::Qwilfish), Some(13));
        assert_eq!(fish_group("ROUTE_29", FishSwarm::Qwilfish), Some(1));
        assert_eq!(fish_group("NOT_A_MAP", FishSwarm::None), None);
        // The swarm makes Qwilfish far more likely on the Old Rod.
        let share = |group: u8| {
            fish_rolls(group, Rod::Old, false)
                .unwrap()
                .rolls
                .iter()
                .filter(|roll| roll.species == QWILFISH)
                .map(|roll| roll.share)
                .sum::<u16>()
        };
        assert_eq!(share(11), 0);
        assert!(share(6) > 0);
    }

    #[test]
    fn headbutt_trees_have_a_common_and_a_rare_table() {
        let route = trees("ROUTE_29").unwrap();
        assert_eq!(route.set, "route");
        for rolls in [&route.common, &route.rare] {
            assert_eq!(rolls.of, 100);
            assert_eq!(rolls.rolls.iter().map(|roll| roll.share).sum::<u16>(), 100);
        }
        // Heracross is only on the rare table of the canyon set.
        let canyon = trees("ROUTE_45").unwrap();
        assert_eq!(canyon.set, "canyon");
        assert!(canyon.rare.has(HERACROSS) && !canyon.common.has(HERACROSS));
        // A map whose trees hold nothing, and a map without trees.
        assert!(trees("NEW_BARK_TOWN").is_none());
        assert!(trees("ELMS_LAB").is_none());
    }

    #[test]
    fn the_odd_egg_is_fourteen_percent_shiny_with_one_shiny_spread() {
        let eggs = odd_eggs();
        assert_eq!(eggs.len(), 14);
        assert_eq!(
            eggs.iter().map(|egg| u16::from(egg.percent)).sum::<u16>(),
            100
        );
        assert_eq!(odd_egg_shiny_percent(), 14);
        for egg in &eggs {
            let spread = (
                egg.dvs.attack,
                egg.dvs.defense,
                egg.dvs.speed,
                egg.dvs.special,
            );
            if egg.shiny {
                assert_eq!(spread, (2, 10, 10, 10));
            } else {
                assert_eq!(spread, (0, 0, 0, 0));
            }
        }
        // Seven species, each with one plain and one shiny egg.
        let mut species: Vec<u8> = eggs.iter().map(|egg| egg.species).collect();
        species.dedup();
        assert_eq!(species, vec![172, 173, 174, 238, 240, 239, 236]);
    }
}
