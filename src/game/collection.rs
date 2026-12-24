//! What a save holds: the player, the place, the Pokemon in the party and
//! the boxes, and the game's own Pokedex flags.
//!
//! This only reads. Nothing here writes a save, and nothing changes a
//! Pokemon. A box that does not pass its structure check is reported as
//! unread, so a species missing from the read boxes is unknown, not absent.
//!
//! Crystal 1.1 offsets come from pret/pokecrystal symbols (pokecrystal11.sym,
//! symbols branch cc6fc04f19c645f5c40f64f8d88b2ab42c7bdde8). Yellow offsets
//! come from pret/pokeyellow symbols (symbols branch
//! 573535d742a347c6b20ab74f962df4c9820a0bbb).

use super::{CRYSTAL_EGG as GEN2_EGG, Game, gen2_shiny, observe::decode_text, tables};
use crate::{Result, game::Dvs};
use serde::{Deserialize, Serialize};

/// Where a held Pokemon is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Party,
    /// A PC box, numbered from 1 as the game shows it.
    Box(u8),
}

/// One Pokemon the save holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// National Pokedex number. 0 for a party member whose species index
    /// the game has no Pokedex entry for: it is listed and never counted
    /// as a species.
    pub dex: u8,
    pub species: String,
    pub level: u8,
    pub dvs: Dvs,
    /// Gen 2 shininess from the DVs. None in a game without shiny Pokemon:
    /// that is unknown, not "not shiny".
    pub shiny: Option<bool>,
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    /// None when the name bytes did not decode.
    pub player: Option<String>,
    /// None when the map is not in the table.
    pub location: Option<String>,
    /// Party first, then boxes in order.
    pub held: Vec<Held>,
    /// Eggs in the party and the read boxes. An egg is not a held species.
    pub eggs: u32,
    /// Pokedex numbers the game's own Pokedex marks as owned.
    pub owned: Vec<u8>,
    /// How many species this game's Pokedex has.
    pub species_total: u16,
    /// Boxes that passed their structure check, numbered from 1.
    pub boxes_read: Vec<u8>,
    /// Boxes that did not. Their contents are unknown.
    pub boxes_unread: Vec<u8>,
}

impl Collection {
    /// Whether every box was read, so a species not in `held` is not held.
    pub fn complete(&self) -> bool {
        self.boxes_unread.is_empty()
    }
}

const fn bank1(address: usize) -> usize {
    0x2000 + address - 0xa000
}

const BOX_CAPACITY: usize = 20;

fn flags(bytes: &[u8], total: u16) -> Vec<u8> {
    (1..=total)
        .filter(|number| {
            let bit = usize::from(*number - 1);
            bytes[bit / 8] & (1 << (bit % 8)) != 0
        })
        .filter_map(|number| u8::try_from(number).ok())
        .collect()
}

/// The name bytes of a save field. A blank save has no name, so a field
/// that does not decode is None and not an error.
fn name(bytes: &[u8]) -> Option<String> {
    decode_text(bytes).filter(|text| !text.is_empty())
}

struct Layout {
    /// Bytes in one stored Pokemon.
    record: usize,
    /// Offsets inside a record.
    level: usize,
    dvs: usize,
}

/// One box: a count, the species list with its terminator, then the
/// records. None when the structure is not what the game writes.
fn read_box(
    data: &[u8],
    layout: &Layout,
    place: Place,
    species: impl Fn(u8) -> Option<(u8, String, bool)>,
    egg: Option<u8>,
) -> Option<(Vec<Held>, u32)> {
    let count = usize::from(*data.first()?);
    if count > BOX_CAPACITY || data.get(1 + count) != Some(&0xff) {
        return None;
    }
    let mut held = Vec::with_capacity(count);
    let mut eggs = 0;
    for index in 0..count {
        let listed = data[1 + index];
        let start = 2 + BOX_CAPACITY + index * layout.record;
        let record = data.get(start..start + layout.record)?;
        let level = record[layout.level];
        if !(1..=100).contains(&level) {
            return None;
        }
        if Some(listed) == egg {
            eggs += 1;
            continue;
        }
        if listed != record[0] {
            return None;
        }
        let (dex, species, shiny_known) = species(listed)?;
        let dvs = Dvs::from_packed([record[layout.dvs], record[layout.dvs + 1]]);
        held.push(Held {
            dex,
            species,
            level,
            shiny: shiny_known.then(|| gen2_shiny(&dvs)),
            dvs,
            place,
        });
    }
    Some((held, eggs))
}

fn crystal_species(index: u8) -> Option<(u8, String, bool)> {
    (1..=251).contains(&index).then(|| {
        (
            index,
            tables::CRYSTAL_SPECIES[usize::from(index)].to_string(),
            true,
        )
    })
}

fn yellow_species(index: u8) -> Option<(u8, String, bool)> {
    let dex = *tables::DEX_NUMBER.get(usize::from(index))?;
    let species = (*tables::SPECIES.get(usize::from(index))?)?;
    (dex != 0).then(|| (dex, species.to_string(), false))
}

fn crystal(save: &[u8]) -> Collection {
    const PLAYER_NAME: usize = bank1(0xa00b);
    const CUR_BOX: usize = bank1(0xa700);
    const MAP_GROUP: usize = bank1(0xa843);
    const POKEMON_DATA: usize = bank1(0xa865);
    const POKEDEX_CAUGHT: usize = bank1(0xaa27);
    const BOX: usize = bank1(0xad10);
    const BOX_BYTES: usize = 0x44e;
    const BOX_STRIDE: usize = 0x450;
    const BOXES: u8 = 14;
    let party_layout = Layout {
        record: 48,
        level: 31,
        dvs: 21,
    };
    let box_layout = Layout {
        record: 32,
        level: 31,
        dvs: 21,
    };
    let mut held = Vec::new();
    let mut eggs = 0;
    // The party has six slots, not twenty, so its records start after an
    // eight-byte header. `inspect_crystal_save` has already checked it.
    let count = usize::from(save[POKEMON_DATA]).min(6);
    for index in 0..count {
        let listed = save[POKEMON_DATA + 1 + index];
        let start = POKEMON_DATA + 8 + index * party_layout.record;
        let record = &save[start..start + party_layout.record];
        if listed == GEN2_EGG {
            eggs += 1;
            continue;
        }
        if let Some((dex, species, _)) = crystal_species(record[0]) {
            let dvs = Dvs::from_packed([record[21], record[22]]);
            held.push(Held {
                dex,
                species,
                level: record[party_layout.level],
                shiny: Some(gen2_shiny(&dvs)),
                dvs,
                place: Place::Party,
            });
        }
    }
    let current = save[CUR_BOX];
    let mut boxes_read = Vec::new();
    let mut boxes_unread = Vec::new();
    for number in 1..=BOXES {
        let index = number - 1;
        // The open box lives in bank 1. Its own slot is stale until the
        // player changes boxes.
        let start = if index == current {
            BOX
        } else {
            let bank = if index < 7 { 0x4000 } else { 0x6000 };
            bank + usize::from(index % 7) * BOX_STRIDE
        };
        let read = (current < BOXES)
            .then(|| {
                read_box(
                    &save[start..start + BOX_BYTES],
                    &box_layout,
                    Place::Box(number),
                    crystal_species,
                    Some(GEN2_EGG),
                )
            })
            .flatten();
        match read {
            Some((mut found, found_eggs)) => {
                held.append(&mut found);
                eggs += found_eggs;
                boxes_read.push(number);
            }
            None => boxes_unread.push(number),
        }
    }
    Collection {
        player: name(&save[PLAYER_NAME..PLAYER_NAME + 11]),
        location: tables::CRYSTAL_MAPS
            .iter()
            .find(|(group, number, _)| *group == save[MAP_GROUP] && *number == save[MAP_GROUP + 1])
            .map(|(_, _, map)| (*map).to_string()),
        held,
        eggs,
        owned: flags(&save[POKEDEX_CAUGHT..POKEDEX_CAUGHT + 32], 251),
        species_total: 251,
        boxes_read,
        boxes_unread,
    }
}

fn yellow(save: &[u8]) -> Collection {
    const PLAYER_NAME: usize = 0x2598;
    const POKEDEX_OWNED: usize = 0x25a3;
    const CUR_MAP: usize = 0x260a;
    const CURRENT_BOX: usize = 0x284c;
    const PARTY: usize = 0x2f2c;
    const CUR_BOX_DATA: usize = 0x30c0;
    const BOX_BYTES: usize = 0x462;
    const BOXES: u8 = 12;
    /// Per-box checksums follow the six boxes of a bank.
    const BOX_CHECKSUMS: usize = 0x1a4d;
    let box_layout = Layout {
        record: 33,
        level: 3,
        dvs: 27,
    };
    let mut held = Vec::new();
    // `inspect_yellow_save` has already checked the party.
    let count = usize::from(save[PARTY]).min(6);
    for index in 0..count {
        let start = PARTY + 8 + index * 44;
        let record = &save[start..start + 44];
        // The save check allows any index from 1 to 190, and some of those
        // have no Pokedex entry. Such a member is still listed.
        let (dex, species, _) = yellow_species(record[0])
            .unwrap_or_else(|| (0, format!("Species index {}", record[0]), false));
        held.push(Held {
            dex,
            species,
            level: record[33],
            dvs: Dvs::from_packed([record[27], record[28]]),
            shiny: None,
            place: Place::Party,
        });
    }
    let current = save[CURRENT_BOX] & 0x7f;
    // The game formats the other boxes the first time the player changes
    // boxes, and sets bit 7 when it has. Until then they are empty.
    let formatted = save[CURRENT_BOX] & 0x80 != 0;
    let mut boxes_read = Vec::new();
    let mut boxes_unread = Vec::new();
    for number in 1..=BOXES {
        let index = number - 1;
        let read = if current >= BOXES {
            None
        } else if index == current {
            // Inside the main checksum.
            read_box(
                &save[CUR_BOX_DATA..CUR_BOX_DATA + BOX_BYTES],
                &box_layout,
                Place::Box(number),
                yellow_species,
                None,
            )
        } else if !formatted {
            Some((Vec::new(), 0))
        } else {
            let bank = if index < 6 { 0x4000 } else { 0x6000 };
            let start = bank + usize::from(index % 6) * BOX_BYTES;
            let data = &save[start..start + BOX_BYTES];
            let sum = !data.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
            (sum == save[bank + BOX_CHECKSUMS + usize::from(index % 6)])
                .then(|| read_box(data, &box_layout, Place::Box(number), yellow_species, None))
                .flatten()
        };
        match read {
            Some((mut found, _)) => {
                held.append(&mut found);
                boxes_read.push(number);
            }
            None => boxes_unread.push(number),
        }
    }
    Collection {
        player: name(&save[PLAYER_NAME..PLAYER_NAME + 11]),
        location: tables::MAPS[usize::from(save[CUR_MAP])].map(str::to_string),
        held,
        eggs: 0,
        owned: flags(&save[POKEDEX_OWNED..POKEDEX_OWNED + 19], 151),
        species_total: 151,
        boxes_read,
        boxes_unread,
    }
}

impl Game {
    /// Read what a save holds. The save must pass `inspect_save` first, and
    /// this checks that again.
    pub fn collection(self, save: &[u8]) -> Result<Collection> {
        self.inspect_save(save)?;
        debug_assert_eq!(save.len(), self.save_bytes());
        match self {
            Game::Yellow | Game::Blue | Game::Red => Ok(yellow(save)),
            Game::Crystal => Ok(crystal(save)),
            Game::LeafGreen | Game::Emerald => {
                Err(format!("What a {} save holds is not counted yet", self.name()).into())
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::game::make_valid_yellow_save;

    /// A Crystal save that passes the save checks. `party` and `boxed` are
    /// species with their packed DV bytes; `boxed` goes into the open box.
    /// Synthetic: no game wrote this.
    pub(crate) fn crystal_save(party: &[(u8, [u8; 2])], boxed: &[(u8, [u8; 2])]) -> Vec<u8> {
        let mut save = vec![0u8; crate::game::SAVE_SIZE];
        save[bank1(0xa008)] = 99;
        save[bank1(0xad0f)] = 127;
        let start = bank1(0xa865);
        save[start] = party.len() as u8;
        for (index, (species, dvs)) in party.iter().enumerate() {
            save[start + 1 + index] = *species;
            let record = start + 8 + index * 48;
            save[record] = *species;
            save[record + 21..record + 23].copy_from_slice(dvs);
            save[record + 31] = 3;
            save[record + 34..record + 36].copy_from_slice(&12u16.to_be_bytes());
            save[record + 36..record + 38].copy_from_slice(&12u16.to_be_bytes());
        }
        save[start + 1 + party.len()] = 0xff;
        // GOLD, in New Bark Town (group 24, map 4).
        save[bank1(0xa00b)..bank1(0xa00b) + 5].copy_from_slice(&[0x86, 0x8e, 0x8b, 0x83, 0x50]);
        save[bank1(0xa843)] = 24;
        save[bank1(0xa844)] = 4;
        // The Pokedex owns Cyndaquil (155).
        save[bank1(0xaa27) + 154 / 8] |= 1 << (154 % 8);
        // Every box is empty and terminated, as a new game leaves them.
        for index in 0..14usize {
            let bank = if index < 7 { 0x4000 } else { 0x6000 };
            save[bank + (index % 7) * 0x450 + 1] = 0xff;
        }
        write_box(&mut save, bank1(0xad10), 32, 31, 21, boxed);
        let sum = save[bank1(0xa009)..bank1(0xab83)]
            .iter()
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        save[bank1(0xad0d)..bank1(0xad0d) + 2].copy_from_slice(&sum.to_le_bytes());
        save
    }

    fn write_box(
        save: &mut [u8],
        start: usize,
        record: usize,
        level: usize,
        dvs: usize,
        mons: &[(u8, [u8; 2])],
    ) {
        save[start] = mons.len() as u8;
        for (index, (species, packed)) in mons.iter().enumerate() {
            save[start + 1 + index] = *species;
            let at = start + 2 + BOX_CAPACITY + index * record;
            save[at] = *species;
            save[at + level] = 7;
            save[at + dvs..at + dvs + 2].copy_from_slice(packed);
        }
        save[start + 1 + mons.len()] = 0xff;
    }

    fn reseal_yellow(save: &mut [u8]) {
        save[0x3523] = !save[0x2598..0x3523]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    }

    const SHINY: [u8; 2] = [0x2a, 0xaa];
    const PLAIN: [u8; 2] = [0x11, 0x11];

    #[test]
    fn a_crystal_save_names_the_player_the_place_and_what_is_held() {
        let save = crystal_save(&[(155, PLAIN)], &[(16, SHINY), (19, PLAIN)]);
        let seen = Game::Crystal.collection(&save).unwrap();
        assert_eq!(seen.player.as_deref(), Some("GOLD"));
        assert_eq!(seen.location.as_deref(), Some("NEW_BARK_TOWN"));
        assert_eq!(seen.species_total, 251);
        assert_eq!(seen.owned, vec![155]);
        let held: Vec<_> = seen
            .held
            .iter()
            .map(|held| (held.dex, held.shiny, held.place))
            .collect();
        assert_eq!(
            held,
            vec![
                (155, Some(false), Place::Party),
                (16, Some(true), Place::Box(1)),
                (19, Some(false), Place::Box(1)),
            ]
        );
        assert_eq!(seen.held[1].species, "Pidgey");
        assert_eq!(seen.boxes_read.len(), 14);
        assert!(seen.complete());
    }

    #[test]
    fn a_crystal_egg_is_counted_as_an_egg_and_not_as_its_species() {
        let mut save = crystal_save(&[(155, PLAIN)], &[(16, PLAIN), (175, PLAIN)]);
        // The species list marks the second boxed Pokemon as an egg.
        save[bank1(0xad10) + 2] = GEN2_EGG;
        let seen = Game::Crystal.collection(&save).unwrap();
        assert_eq!(seen.eggs, 1);
        assert!(seen.held.iter().all(|held| held.dex != 175));
    }

    #[test]
    fn a_crystal_party_egg_is_read_and_counted_as_an_egg() {
        let mut save = crystal_save(&[(155, PLAIN), (175, SHINY)], &[]);
        save[bank1(0xa865) + 2] = GEN2_EGG;
        let sum = save[bank1(0xa009)..bank1(0xab83)]
            .iter()
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        save[bank1(0xad0d)..bank1(0xad0d) + 2].copy_from_slice(&sum.to_le_bytes());
        let seen = Game::Crystal.collection(&save).unwrap();
        assert_eq!(seen.eggs, 1);
        let held: Vec<u8> = seen.held.iter().map(|held| held.dex).collect();
        assert_eq!(held, vec![155]);
    }

    #[test]
    fn a_yellow_party_member_without_a_pokedex_number_is_still_listed() {
        let mut save = make_valid_yellow_save();
        // Index 0x1f has no Pokedex entry. The save check allows it.
        assert_eq!(tables::DEX_NUMBER[0x1f], 0);
        save[0x2f2d] = 0x1f;
        save[0x2f2c + 8] = 0x1f;
        save[0x30c0 + 1] = 0xff;
        reseal_yellow(&mut save);
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.held.len(), 1);
        assert_eq!(seen.held[0].dex, 0);
        assert_eq!(seen.held[0].species, "Species index 31");
    }

    #[test]
    fn a_box_that_fails_its_structure_is_unread_and_not_empty() {
        let mut save = crystal_save(&[(155, PLAIN)], &[(16, PLAIN)]);
        // Box 3 loses its terminator, and box 9 claims 21 Pokemon.
        save[0x4000 + 2 * 0x450 + 1] = 0;
        save[0x6000 + 0x450] = 21;
        // The open box lists a species its record does not hold.
        let mut mixed = save.clone();
        mixed[bank1(0xad10) + 1] = 17;
        let seen = Game::Crystal.collection(&save).unwrap();
        assert_eq!(seen.boxes_unread, vec![3, 9]);
        assert!(!seen.complete());
        assert_eq!(seen.held.len(), 2);
        assert_eq!(
            Game::Crystal.collection(&mixed).unwrap().boxes_unread,
            vec![1, 3, 9]
        );
        // An open box number the game cannot have leaves every box unread.
        let mut lost = save.clone();
        lost[bank1(0xa700)] = 14;
        let sum = lost[bank1(0xa009)..bank1(0xab83)]
            .iter()
            .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
        lost[bank1(0xad0d)..bank1(0xad0d) + 2].copy_from_slice(&sum.to_le_bytes());
        assert_eq!(
            Game::Crystal.collection(&lost).unwrap().boxes_unread.len(),
            14
        );
    }

    #[test]
    fn the_open_crystal_box_is_read_from_bank_one_not_its_stale_slot() {
        let mut save = crystal_save(&[(155, PLAIN)], &[(16, PLAIN)]);
        // Box 1's own slot still holds an old Rattata.
        write_box(&mut save, 0x4000, 32, 31, 21, &[(19, PLAIN)]);
        let seen = Game::Crystal.collection(&save).unwrap();
        let boxed: Vec<u8> = seen
            .held
            .iter()
            .filter(|held| held.place == Place::Box(1))
            .map(|held| held.dex)
            .collect();
        assert_eq!(boxed, vec![16]);
    }

    #[test]
    fn a_yellow_save_has_no_shiny_reading_and_empty_boxes_before_the_first_change() {
        let mut save = make_valid_yellow_save();
        save[0x2598..0x259c].copy_from_slice(&[0x80, 0x92, 0x87, 0x50]);
        save[0x260a] = 0x0c;
        // The Pokedex owns Pikachu (25).
        save[0x25a3 + 24 / 8] |= 1 << (24 % 8);
        save[0x30c0 + 1] = 0xff;
        write_box(&mut save, 0x30c0, 33, 3, 27, &[(0x24, PLAIN)]);
        reseal_yellow(&mut save);
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.player.as_deref(), Some("ASH"));
        assert_eq!(seen.location.as_deref(), Some("ROUTE_1"));
        assert_eq!(seen.owned, vec![25]);
        assert_eq!(seen.species_total, 151);
        let held: Vec<_> = seen
            .held
            .iter()
            .map(|held| (held.dex, held.species.as_str(), held.shiny, held.place))
            .collect();
        assert_eq!(
            held,
            vec![
                (25, "Pikachu", None, Place::Party),
                (16, "Pidgey", None, Place::Box(1)),
            ]
        );
        // Banks 2 and 3 are all zero, which is not a box the game wrote,
        // but the game has not formatted them yet, so they are empty.
        assert_eq!(seen.boxes_read.len(), 12);
    }

    #[test]
    fn formatted_yellow_boxes_need_their_checksum() {
        let mut save = make_valid_yellow_save();
        save[0x284c] = 0x80;
        save[0x30c0 + 1] = 0xff;
        reseal_yellow(&mut save);
        // Formatted, but banks 2 and 3 are still zero: the complemented
        // checksum of an all-zero box is 0xff, and zero is stored.
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.boxes_read, vec![1]);
        assert_eq!(seen.boxes_unread.len(), 11);
        // Box 2 written properly, with its checksum.
        let start = 0x4000 + 0x462;
        write_box(&mut save, start, 33, 3, 27, &[(0xa5, PLAIN)]);
        save[0x4000 + 0x1a4d + 1] = !save[start..start + 0x462]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.boxes_read, vec![1, 2]);
        assert_eq!(seen.held.last().unwrap().species, "Rattata");
        // One changed byte and the box is unread again.
        save[start + 30] ^= 1;
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.boxes_read, vec![1]);
        // Box 9 is the third box of the second bank. With a good checksum
        // it is read, and with a good checksum over a list that has no
        // terminator it is not.
        let seal = |save: &mut Vec<u8>, bank: usize, slot: usize| {
            let start = bank + slot * 0x462;
            save[bank + 0x1a4d + slot] = !save[start..start + 0x462]
                .iter()
                .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        };
        let ninth = 0x6000 + 2 * 0x462;
        write_box(&mut save, ninth, 33, 3, 27, &[(0x24, PLAIN)]);
        seal(&mut save, 0x6000, 2);
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.boxes_read, vec![1, 9]);
        assert_eq!(seen.held.last().unwrap().place, Place::Box(9));
        assert_eq!(seen.held.last().unwrap().dex, 16);
        save[ninth + 2] = 0;
        seal(&mut save, 0x6000, 2);
        let seen = Game::Yellow.collection(&save).unwrap();
        assert_eq!(seen.boxes_read, vec![1]);
    }

    #[test]
    fn a_save_that_fails_its_checks_has_no_collection() {
        let mut save = crystal_save(&[(155, PLAIN)], &[]);
        save[bank1(0xa865) + 9] ^= 1;
        assert!(Game::Crystal.collection(&save).is_err());
        assert!(Game::Yellow.collection(&save).is_err());
    }

    #[test]
    fn every_yellow_species_has_one_pokedex_number() {
        let mut numbers: Vec<u8> = tables::DEX_NUMBER
            .iter()
            .copied()
            .filter(|n| *n != 0)
            .collect();
        numbers.sort_unstable();
        assert_eq!(numbers, (1..=151).collect::<Vec<u8>>());
        for (index, number) in tables::DEX_NUMBER.iter().enumerate() {
            assert_eq!(*number != 0, tables::SPECIES[index].is_some(), "{index}");
        }
        assert_eq!(tables::DEX_NUMBER[0x54], 25);
        assert_eq!(tables::DEX_NUMBER[0x99], 1);
    }
}
