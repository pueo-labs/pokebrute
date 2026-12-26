//! LeafGreen and Emerald saves (pret/pokefirered and pret/pokeemerald,
//! src/save.c and include/pokemon.h).
//!
//! The 128 KiB flash holds two save slots of 14 sectors each, then four
//! sectors of Hall of Fame and other records. Every in-game save writes the
//! slot the last one did not, so the older save survives an interrupted
//! write. The slot read here is the one the game itself would load.

use super::{Game, SaveSummary, sha256};
use crate::Result;
use serde::{Deserialize, Serialize};

const SECTOR: usize = 0x1000;
const SECTORS_PER_SLOT: usize = 14;
const SECTOR_DATA: usize = 0xf80;
const SIGNATURE: u32 = 0x0801_2025;
const MEMBER: usize = 100;
/// Both save slots. What follows them is not saved progress of a slot.
pub(super) const SLOTS_BYTES: usize = 2 * SECTORS_PER_SLOT * SECTOR;

/// Sizes of the saved structures, and where the party is in SaveBlock1.
struct Layout {
    save_block_1: usize,
    save_block_2: usize,
    party_count: usize,
}

const POKEMON_STORAGE: usize = 0x83d0;

fn layout(game: Game) -> Option<Layout> {
    match game {
        Game::LeafGreen => Some(Layout {
            save_block_1: 0x3d68,
            save_block_2: 0xf24,
            party_count: 0x34,
        }),
        Game::Emerald => Some(Layout {
            save_block_1: 0x3d88,
            save_block_2: 0xf2c,
            party_count: 0x234,
        }),
        _ => None,
    }
}

impl Layout {
    /// How many bytes of a section the game writes and checksums.
    fn section_bytes(&self, id: usize) -> usize {
        let (total, chunk) = match id {
            0 => (self.save_block_2, 0),
            1..=4 => (self.save_block_1, id - 1),
            _ => (POKEMON_STORAGE, id - 5),
        };
        (total - chunk * SECTOR_DATA).min(SECTOR_DATA)
    }
}

/// Individual values, 0 to 31 each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Ivs {
    pub hp: u8,
    pub attack: u8,
    pub defense: u8,
    pub speed: u8,
    pub special_attack: u8,
    pub special_defense: u8,
}

impl Ivs {
    /// From the packed word of the Misc substructure.
    pub fn from_packed(word: u32) -> Self {
        let value = |index: u32| (word >> (5 * index) & 31) as u8;
        Self {
            hp: value(0),
            attack: value(1),
            defense: value(2),
            speed: value(3),
            special_attack: value(4),
            special_defense: value(5),
        }
    }

    /// HP, Attack, Defense, Speed, Special Attack, Special Defense: the order
    /// the games keep them in.
    pub fn values(&self) -> [u8; 6] {
        [
            self.hp,
            self.attack,
            self.defense,
            self.speed,
            self.special_attack,
            self.special_defense,
        ]
    }

    /// The packed word `from_packed` reads, without the egg and ability bits.
    pub fn packed(&self) -> u32 {
        let values = self.values().into_iter().zip(0..);
        values.fold(0, |word, (value, index)| {
            word | u32::from(value & 31) << (5 * index)
        })
    }

    /// Their sum, at most 186.
    pub fn total(&self) -> u32 {
        self.values().into_iter().map(u32::from).sum()
    }
}

/// In personality order: the nature is the personality modulo 25.
pub const NATURES: [&str; 25] = [
    "Hardy", "Lonely", "Brave", "Adamant", "Naughty", "Bold", "Docile", "Relaxed", "Impish", "Lax",
    "Timid", "Hasty", "Serious", "Jolly", "Naive", "Modest", "Mild", "Quiet", "Bashful", "Rash",
    "Calm", "Gentle", "Sassy", "Careful", "Quirky",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gen3Member {
    /// The game's own species number. It is the National Pokedex number up
    /// to 251 and a different order from 277 on.
    pub species_index: u16,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
    /// Decides nature, shininess with the trainer's ids, gender and ability.
    pub personality: u32,
    pub nature: String,
    pub ivs: Ivs,
    pub shiny: bool,
    /// An unhatched egg. The species and values are what will hatch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub egg: bool,
}

/// What a game rolled for a gift Pokemon, with the trainer ids that decide
/// whether it is shiny. Nature and shininess follow from the rest, so they
/// are written out but not kept, and a file where they disagree is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "StarterForm", try_from = "StarterForm")]
pub struct Starter {
    pub species_index: u16,
    pub trainer_id: u16,
    pub secret_id: u16,
    pub personality: u32,
    pub ivs: Ivs,
}

impl Starter {
    /// From a 100-byte party record, with its level.
    pub fn read(record: &[u8]) -> Result<(Self, u8)> {
        let member = party_member(record)?;
        if member.egg {
            return Err("It is an egg".into());
        }
        let starter = Self {
            species_index: member.species_index,
            trainer_id: u16_at(record, 4),
            secret_id: u16_at(record, 6),
            personality: member.personality,
            ivs: member.ivs,
        };
        Ok((starter, member.level))
    }

    /// Both trainer ids as the game keeps them, the secret one on top.
    pub fn trainer(&self) -> u32 {
        u32::from(self.secret_id) << 16 | u32::from(self.trainer_id)
    }

    pub fn shiny(&self) -> bool {
        shiny(self.personality, self.trainer())
    }

    /// Its place in `NATURES`.
    pub fn nature(&self) -> usize {
        self.personality as usize % NATURES.len()
    }
}

/// `Starter` as it is written.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StarterForm {
    species_index: u16,
    trainer_id: u16,
    secret_id: u16,
    personality: u32,
    nature: String,
    ivs: Ivs,
    shiny: bool,
}

impl From<Starter> for StarterForm {
    fn from(starter: Starter) -> Self {
        Self {
            species_index: starter.species_index,
            trainer_id: starter.trainer_id,
            secret_id: starter.secret_id,
            personality: starter.personality,
            nature: NATURES[starter.nature()].into(),
            ivs: starter.ivs,
            shiny: starter.shiny(),
        }
    }
}

impl TryFrom<StarterForm> for Starter {
    type Error = &'static str;

    fn try_from(form: StarterForm) -> std::result::Result<Self, Self::Error> {
        let starter = Self {
            species_index: form.species_index,
            trainer_id: form.trainer_id,
            secret_id: form.secret_id,
            personality: form.personality,
            ivs: form.ivs,
        };
        if form.nature != NATURES[starter.nature()] || form.shiny != starter.shiny() {
            return Err("its nature or shininess does not follow from its personality");
        }
        if form.ivs.values().iter().any(|&value| value > 31) {
            return Err("an IV is above 31");
        }
        Ok(starter)
    }
}

/// Gen 3 shininess: the trainer's two ids and both halves of the
/// personality, combined, are below 8. That is 1 in 8,192.
pub fn shiny(personality: u32, trainer: u32) -> bool {
    let halves = |word: u32| (word >> 16) ^ (word & 0xffff);
    halves(personality) ^ halves(trainer) < 8
}

/// Species numbers the games give to a Pokemon. 252 to 276 are unused.
fn known_species(species: u16) -> bool {
    matches!(species, 1..=251 | 277..=411)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

/// Where the Growth, Attacks, EVs and Misc substructures are, for each value
/// of the personality modulo 24. The games keep all orders of the four.
fn substructure(personality: u32, wanted: usize) -> usize {
    let mut rest = personality as usize % 24;
    let mut left = vec![0, 1, 2, 3];
    for (place, orders) in [6, 2, 1, 1].into_iter().enumerate() {
        let kind = left.remove(rest / orders);
        rest %= orders;
        if kind == wanted {
            return place;
        }
    }
    unreachable!("the four kinds fill the four places")
}

const GROWTH: usize = 0;
const ATTACKS: usize = 1;
const MISC: usize = 3;

/// Full decoded view of one 100-byte Gen 3 party record (checksum verified).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gen3PartyDetail {
    pub member: Gen3Member,
    pub held_item: u16,
    pub experience: u32,
    pub moves: [u16; 4],
    pub pp: [u8; 4],
    pub status: u32,
    pub attack: u16,
    pub defense: u16,
    pub speed: u16,
    pub sp_attack: u16,
    pub sp_defense: u16,
}

/// Decode one 100-byte party record including decrypted moves, PP, held item,
/// experience, status, and live stats.
pub(crate) fn party_member_detail(record: &[u8]) -> Result<Gen3PartyDetail> {
    if record.len() != MEMBER {
        return Err("A Gen 3 party record is 100 bytes".into());
    }
    let personality = u32_at(record, 0);
    let trainer = u32_at(record, 4);
    let mut secure = [0u8; 48];
    for (offset, word) in secure.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *word = (u32_at(record, 0x20 + offset * 4) ^ personality ^ trainer).to_le_bytes();
    }
    let sum = secure.as_chunks::<2>().0.iter().fold(0u16, |sum, half| {
        sum.wrapping_add(u16::from_le_bytes(*half))
    });
    if sum != u16_at(record, 0x1c) {
        return Err("Its checksum does not match".into());
    }
    let growth = substructure(personality, GROWTH) * 12;
    let attacks = substructure(personality, ATTACKS) * 12;
    let misc = substructure(personality, MISC) * 12;
    let species_index = u16_at(&secure, growth);
    let held_item = u16_at(&secure, growth + 2);
    let experience = u32_at(&secure, growth + 4);
    let moves = [
        u16_at(&secure, attacks),
        u16_at(&secure, attacks + 2),
        u16_at(&secure, attacks + 4),
        u16_at(&secure, attacks + 6),
    ];
    let pp = [
        secure[attacks + 8],
        secure[attacks + 9],
        secure[attacks + 10],
        secure[attacks + 11],
    ];
    let packed = u32_at(&secure, misc + 4);
    let flags = record[0x13];
    let status = u32_at(record, 0x50);
    let level = record[0x54];
    let (hp, max_hp) = (u16_at(record, 0x56), u16_at(record, 0x58));
    if !known_species(species_index)
        || flags & 1 != 0
        || flags & 2 == 0
        || !(1..=100).contains(&level)
        || max_hp == 0
        || hp > max_hp
    {
        return Err("Its species, level or HP is not possible".into());
    }
    Ok(Gen3PartyDetail {
        member: Gen3Member {
            species_index,
            level,
            hp,
            max_hp,
            personality,
            nature: NATURES[personality as usize % 25].into(),
            ivs: Ivs::from_packed(packed),
            shiny: shiny(personality, trainer),
            egg: packed >> 30 & 1 != 0,
        },
        held_item,
        experience,
        moves,
        pp,
        status,
        attack: u16_at(record, 0x5a),
        defense: u16_at(record, 0x5c),
        speed: u16_at(record, 0x5e),
        sp_attack: u16_at(record, 0x60),
        sp_defense: u16_at(record, 0x62),
    })
}

/// Decode one 100-byte party record, as it is in a save and in memory.
pub fn party_member(record: &[u8]) -> Result<Gen3Member> {
    party_member_detail(record).map(|detail| detail.member)
}

/// The save counter of a complete slot, and where each section is.
type Slot = (u32, [usize; SECTORS_PER_SLOT]);

fn slot(save: &[u8], first: usize, layout: &Layout) -> Option<Slot> {
    let mut places = [None; SECTORS_PER_SLOT];
    let mut counter = 0;
    for index in first..first + SECTORS_PER_SLOT {
        let sector = &save[index * SECTOR..(index + 1) * SECTOR];
        let id = usize::from(u16_at(sector, 0xff4));
        if u32_at(sector, 0xff8) != SIGNATURE || id >= SECTORS_PER_SLOT {
            continue;
        }
        let sum = sector[..layout.section_bytes(id)]
            .as_chunks::<4>()
            .0
            .iter()
            .fold(0u32, |sum, word| {
                sum.wrapping_add(u32::from_le_bytes(*word))
            });
        if ((sum >> 16) as u16).wrapping_add(sum as u16) == u16_at(sector, 0xff6) {
            // The game keeps the counter of the last good sector it reads.
            counter = u32_at(sector, 0xffc);
            places[id] = Some(index * SECTOR);
        }
    }
    let mut found = [0; SECTORS_PER_SLOT];
    for (found, place) in found.iter_mut().zip(places) {
        *found = place?;
    }
    Some((counter, found))
}

/// The slot the game would load.
fn active(save: &[u8], layout: &Layout) -> Result<Slot> {
    let slots = [slot(save, 0, layout), slot(save, SECTORS_PER_SLOT, layout)];
    let newest = match slots {
        [Some(a), Some(b)] => {
            // The counter wraps, and then 0 is newer than the largest value.
            let wrapped = matches!((a.0, b.0), (u32::MAX, 0) | (0, u32::MAX));
            if (a.0 < b.0) != wrapped { b } else { a }
        }
        [Some(only), None] | [None, Some(only)] => only,
        [None, None] => {
            return Err("Neither save slot is complete with matching checksums".into());
        }
    };
    // The game takes the slot from the counter's parity, not from where it
    // found the counter. They agree in every save the game wrote.
    if newest.1[0] / SECTOR / SECTORS_PER_SLOT != newest.0 as usize % 2 {
        return Err("The newest save slot is not where its counter says".into());
    }
    Ok(newest)
}

fn other_slot(first: &Slot) -> usize {
    match first.1[0] / SECTOR < SECTORS_PER_SLOT {
        true => SECTORS_PER_SLOT,
        false => 0,
    }
}

/// Whether the slot the game does not load was written and is damaged. It may
/// have held the newer save: the game then says that the save file is
/// corrupted and goes on from the older one.
pub fn damaged_slot(game: Game, save: &[u8]) -> bool {
    let Some(layout) = layout(game).filter(|_| save.len() == game.save_bytes()) else {
        return false;
    };
    active(save, &layout).is_ok_and(|loaded| {
        let first = other_slot(&loaded);
        let written = (first..first + SECTORS_PER_SLOT)
            .any(|index| u32_at(&save[index * SECTOR..], 0xff8) == SIGNATURE);
        written && slot(save, first, &layout).is_none()
    })
}

/// Whether `now` is `before` with a save under way or cut short: the game
/// would load the same slot, and the other one changed and is not complete.
/// It holds no progress that `before` does not.
pub fn half_written(game: Game, before: &[u8], now: &[u8]) -> bool {
    let Some(layout) = layout(game) else {
        return false;
    };
    if before.len() != game.save_bytes() || now.len() != before.len() {
        return false;
    }
    let (Ok(old), Ok(new)) = (active(before, &layout), active(now, &layout)) else {
        return false;
    };
    let bytes = |save: &'_ [u8], first: usize| {
        save[first * SECTOR..(first + SECTORS_PER_SLOT) * SECTOR].to_vec()
    };
    let other = other_slot(&new);
    let same = SECTORS_PER_SLOT - other;
    old == new
        && bytes(before, same) == bytes(now, same)
        && bytes(before, other) != bytes(now, other)
        && slot(now, other, &layout).is_none()
}

/// The party records of the save the game would load.
fn party_records<'a>(save: &'a [u8], layout: &Layout) -> Result<&'a [[u8; MEMBER]]> {
    let (_, sections) = active(save, layout)?;
    let block = &save[sections[1]..sections[1] + SECTOR_DATA];
    let count = u32_at(block, layout.party_count) as usize;
    if count > 6 {
        return Err("Invalid Gen 3 party count".into());
    }
    let first = layout.party_count + 4;
    Ok(block[first..first + count * MEMBER].as_chunks().0)
}

/// The party of a save with the trainer ids each Pokemon carries, which a
/// summary does not name.
pub fn saved_starters(game: Game, save: &[u8]) -> Result<Vec<Starter>> {
    inspect_save(game, save)?;
    let layout = layout(game).ok_or("This game has no Gen 3 save")?;
    let records = party_records(save, &layout)?.iter();
    // An egg is in the party but is nobody's starter.
    Ok(records
        .filter_map(|record| Starter::read(record).ok())
        .map(|(starter, _)| starter)
        .collect())
}

/// Checks every section of the save the game would load, and its party.
/// Boxes are covered by their sections' checksums and are not decoded.
pub fn inspect_save(game: Game, save: &[u8]) -> Result<SaveSummary> {
    let layout = layout(game).ok_or("This game has no Gen 3 save")?;
    if save.len() != game.save_bytes() {
        return Err(format!(
            "A {} save must be exactly {} bytes",
            game.name(),
            game.save_bytes()
        )
        .into());
    }
    let party = party_records(save, &layout)?
        .iter()
        .enumerate()
        .map(|(index, record)| {
            party_member(record)
                .map_err(|error| format!("Invalid Gen 3 party record {}: {error}", index + 1))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(SaveSummary {
        sha256: sha256(save),
        party: Vec::new(),
        gen3_party: Some(party),
        validation_scope: "all 14 sections of the newest save slot and party structure; boxes are checksummed, not decoded".into(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A party record encrypted the way the game does it.
    pub(crate) fn record(species: u16, personality: u32, trainer: u32, ivs: u32) -> [u8; MEMBER] {
        let mut secure = [0u8; 48];
        let growth = substructure(personality, GROWTH) * 12;
        secure[growth..growth + 2].copy_from_slice(&species.to_le_bytes());
        let misc = substructure(personality, MISC) * 12 + 4;
        secure[misc..misc + 4].copy_from_slice(&ivs.to_le_bytes());
        let sum = secure.as_chunks::<2>().0.iter().fold(0u16, |sum, half| {
            sum.wrapping_add(u16::from_le_bytes(*half))
        });
        let mut record = [0u8; MEMBER];
        record[..4].copy_from_slice(&personality.to_le_bytes());
        record[4..8].copy_from_slice(&trainer.to_le_bytes());
        record[0x13] = 2;
        record[0x1c..0x1e].copy_from_slice(&sum.to_le_bytes());
        for (index, word) in secure.as_chunks::<4>().0.iter().enumerate() {
            let word = u32::from_le_bytes(*word) ^ personality ^ trainer;
            record[0x20 + index * 4..0x24 + index * 4].copy_from_slice(&word.to_le_bytes());
        }
        record[0x54] = 5;
        record[0x56] = 19;
        record[0x58] = 20;
        record
    }

    /// Write one slot as the game does: sections rotated by the counter,
    /// into the slot of the counter's parity.
    pub(crate) fn write_slot(game: Game, save: &mut [u8], counter: u32, party: &[[u8; MEMBER]]) {
        let layout = layout(game).unwrap();
        for id in 0..SECTORS_PER_SLOT {
            let place = (id + counter as usize) % SECTORS_PER_SLOT
                + SECTORS_PER_SLOT * (counter as usize % 2);
            let sector = &mut save[place * SECTOR..(place + 1) * SECTOR];
            sector.fill(0);
            sector[0..4].copy_from_slice(&(counter ^ id as u32).to_le_bytes());
            // The last word the checksum covers.
            let end = layout.section_bytes(id);
            sector[end - 4..end].copy_from_slice(&0xdead_beefu32.to_le_bytes());
            if id == 1 {
                let at = layout.party_count;
                sector[at..at + 4].copy_from_slice(&(party.len() as u32).to_le_bytes());
                for (index, record) in party.iter().enumerate() {
                    sector[at + 4 + index * MEMBER..at + 104 + index * MEMBER]
                        .copy_from_slice(record);
                }
            }
            seal(&layout, sector, id, counter);
        }
    }

    fn seal(layout: &Layout, sector: &mut [u8], id: usize, counter: u32) {
        let sum = sector[..layout.section_bytes(id)]
            .as_chunks::<4>()
            .0
            .iter()
            .fold(0u32, |sum, word| {
                sum.wrapping_add(u32::from_le_bytes(*word))
            });
        let sum = ((sum >> 16) as u16).wrapping_add(sum as u16);
        sector[0xff4..0xff6].copy_from_slice(&(id as u16).to_le_bytes());
        sector[0xff6..0xff8].copy_from_slice(&sum.to_le_bytes());
        sector[0xff8..0xffc].copy_from_slice(&SIGNATURE.to_le_bytes());
        sector[0xffc..].copy_from_slice(&counter.to_le_bytes());
    }

    fn species(game: Game, save: &[u8]) -> Vec<u16> {
        let summary = game.inspect_save(save).unwrap();
        assert!(summary.party.is_empty());
        let party = summary.gen3_party.unwrap();
        party.iter().map(|member| member.species_index).collect()
    }

    #[test]
    fn every_order_of_the_four_substructures_decodes() {
        // The published table for personality modulo 24, as the place of
        // Growth and of Misc (G A E M is order 0, M E A G is order 23).
        assert_eq!((substructure(0, GROWTH), substructure(0, MISC)), (0, 3));
        assert_eq!((substructure(1, GROWTH), substructure(1, MISC)), (0, 2));
        assert_eq!((substructure(6, GROWTH), substructure(6, MISC)), (1, 3));
        assert_eq!((substructure(23, GROWTH), substructure(23, MISC)), (3, 0));
        for personality in 1000..1024 {
            let packed = 31 | 1 << 5 | 2 << 10 | 3 << 15 | 4 << 20 | 5 << 25;
            let member = party_member(&record(4, personality, 0x1234_5678, packed)).unwrap();
            assert_eq!(member.species_index, 4);
            assert_eq!(member.nature, NATURES[personality as usize % 25]);
            let ivs = member.ivs;
            assert_eq!(
                [
                    ivs.hp,
                    ivs.attack,
                    ivs.defense,
                    ivs.speed,
                    ivs.special_attack,
                    ivs.special_defense
                ],
                [31, 1, 2, 3, 4, 5]
            );
            assert!(!member.egg);
        }
    }

    #[test]
    fn shininess_uses_both_trainer_ids_and_the_personality() {
        // Trainer id 0x1111, secret id 0x2222.
        let trainer = 0x2222_1111;
        assert!(shiny(0x3333_0000, trainer));
        assert!(shiny(0x3333_0007, trainer));
        assert!(!shiny(0x3333_0008, trainer));
        assert!(!shiny(0x3333_0000, 0x2222_1191));
        let member = party_member(&record(7, 0x3333_0007, trainer, 1 << 30)).unwrap();
        assert!(member.shiny && member.egg);
    }

    #[test]
    fn a_starter_is_written_with_its_nature_and_shininess_and_read_back() {
        let packed = 31 | 1 << 5 | 2 << 10 | 3 << 15 | 4 << 20 | 30 << 25;
        let record = record(7, 0x3333_0007, 0x2222_1111, packed);
        let (starter, level) = Starter::read(&record).unwrap();
        assert_eq!((starter.trainer_id, starter.secret_id), (0x1111, 0x2222));
        assert_eq!((level, starter.trainer()), (5, 0x2222_1111));
        assert_eq!((starter.ivs.packed(), starter.ivs.total()), (packed, 71));
        assert_eq!(Ivs::from_packed(packed), starter.ivs);
        assert!(starter.shiny());
        let mut save = Game::LeafGreen.blank_save();
        assert!(saved_starters(Game::LeafGreen, &save).is_err());
        write_slot(Game::LeafGreen, &mut save, 1, &[record]);
        assert_eq!(saved_starters(Game::LeafGreen, &save).unwrap(), [starter]);
        let value = serde_json::to_value(starter).unwrap();
        assert_eq!(value["shiny"], true);
        assert_eq!(value["nature"], NATURES[0x3333_0007 % 25]);
        assert_eq!(
            serde_json::from_value::<Starter>(value.clone()).unwrap(),
            starter
        );
        for (field, wrong) in [
            ("shiny", serde_json::json!(false)),
            ("nature", serde_json::json!("Adamantine")),
            ("personality", serde_json::json!(8)),
        ] {
            let mut value = value.clone();
            value[field] = wrong;
            assert!(serde_json::from_value::<Starter>(value).is_err(), "{field}");
        }
    }

    #[test]
    fn a_damaged_party_record_is_refused() {
        let good = record(1, 77, 88, 0);
        for (offset, value) in [
            (0x20, 1),
            (0x1c, 9),
            (0x13, 3),
            (0x13, 0),
            (0x54, 0),
            (0x54, 101),
        ] {
            let mut bad = good;
            bad[offset] ^= good[offset] ^ value;
            if bad != good {
                assert!(party_member(&bad).is_err(), "{offset:#x} = {value}");
            }
        }
        assert!(party_member(&record(260, 77, 88, 0)).is_err());
        assert!(party_member(&good[..80]).is_err());
    }

    #[test]
    fn the_slot_the_game_would_load_is_the_one_read() {
        for game in [Game::LeafGreen, Game::Emerald] {
            let mut save = game.blank_save();
            assert!(game.inspect_save(&save).is_err());
            write_slot(game, &mut save, 1, &[]);
            assert_eq!(species(game, &save), [0u16; 0]);
            write_slot(game, &mut save, 2, &[record(4, 5, 6, 7)]);
            assert_eq!(species(game, &save), [4]);
            write_slot(
                game,
                &mut save,
                3,
                &[record(4, 5, 6, 7), record(16, 9, 6, 7)],
            );
            assert_eq!(species(game, &save), [4, 16]);
            // An interrupted write of save 4 leaves save 3 in charge.
            let before = save.clone();
            write_slot(game, &mut save, 4, &[]);
            assert_eq!(species(game, &save), [0u16; 0]);
            let whole = save.clone();
            for sector in 0..SECTORS_PER_SLOT {
                let mut torn = whole.clone();
                torn[sector * SECTOR..][..SECTOR]
                    .copy_from_slice(&before[sector * SECTOR..][..SECTOR]);
                // An old sector in the new slot is complete by its own
                // checksum, but holds another section's id.
                assert_eq!(species(game, &torn), [4, 16], "sector {sector}");
            }
            // One wrong byte in each slot leaves nothing to load.
            save[2 * SECTOR] ^= 1;
            assert_eq!(species(game, &save), [4, 16]);
            save[16 * SECTOR] ^= 1;
            assert!(game.inspect_save(&save).is_err());
        }
    }

    #[test]
    fn a_section_is_checked_to_its_own_length() {
        for (game, last_of_block_1) in [(Game::LeafGreen, 0xee8), (Game::Emerald, 0xf08)] {
            let layout = layout(game).unwrap();
            assert_eq!(layout.section_bytes(1), SECTOR_DATA);
            assert_eq!(layout.section_bytes(4), last_of_block_1);
            assert_eq!(layout.section_bytes(13), 0x7d0);
        }
        // The two games' lengths differ, so neither accepts the other's.
        let mut save = Game::Emerald.blank_save();
        write_slot(Game::Emerald, &mut save, 1, &[]);
        assert!(Game::Emerald.inspect_save(&save).is_ok());
        assert!(Game::LeafGreen.inspect_save(&save).is_err());
    }

    #[test]
    fn a_wrapped_counter_is_newer() {
        let game = Game::LeafGreen;
        let mut save = game.blank_save();
        write_slot(game, &mut save, u32::MAX, &[record(1, 2, 3, 4)]);
        write_slot(game, &mut save, 0, &[]);
        assert_eq!(species(game, &save), [0u16; 0]);
    }

    #[test]
    fn a_slot_in_the_wrong_half_is_refused() {
        let game = Game::Emerald;
        let mut save = game.blank_save();
        write_slot(game, &mut save, 1, &[]);
        save.copy_within(SECTORS_PER_SLOT * SECTOR..SLOTS_BYTES, 0);
        save[SECTORS_PER_SLOT * SECTOR..].fill(0xff);
        assert!(game.inspect_save(&save).is_err());
    }

    #[test]
    fn a_summary_shows_one_kind_of_party_and_reads_back() {
        let game = Game::LeafGreen;
        let mut save = game.blank_save();
        write_slot(game, &mut save, 1, &[record(4, 5, 6, 7)]);
        let summary = game.inspect_save(&save).unwrap();
        let value = serde_json::to_value(&summary).unwrap();
        assert!(value.get("party").is_none());
        assert_eq!(value["gen3_party"][0]["species_index"], 4);
        assert_eq!(
            serde_json::from_value::<SaveSummary>(value).unwrap(),
            summary
        );

        let yellow = Game::Yellow
            .inspect_save(&super::super::make_valid_yellow_save())
            .unwrap();
        let value = serde_json::to_value(&yellow).unwrap();
        assert!(value.get("gen3_party").is_none());
        assert_eq!(
            serde_json::from_value::<SaveSummary>(value).unwrap(),
            yellow
        );
        let none = serde_json::json!({ "sha256": "", "validation_scope": "" });
        assert!(serde_json::from_value::<SaveSummary>(none).is_err());
        let both = serde_json::json!({
            "sha256": "", "party": [], "gen3_party": [], "validation_scope": ""
        });
        assert!(serde_json::from_value::<SaveSummary>(both).is_err());
    }

    #[test]
    fn half_a_save_is_neither_progress_nor_silent() {
        for game in [Game::LeafGreen, Game::Emerald] {
            let team = [record(4, 1, 2, 3)];
            let mut before = vec![0xff; game.save_bytes()];
            write_slot(game, &mut before, 7, &team);
            assert!(!damaged_slot(game, &before), "an empty slot is not damage");
            write_slot(game, &mut before, 8, &team);
            let mut after = before.clone();
            write_slot(game, &mut after, 9, &[record(5, 1, 2, 3)]);
            assert!(!half_written(game, &before, &before));
            assert!(!half_written(game, &before, &after));
            // The game writes the slot sector by sector, from the one that
            // now holds section 0 around to the one before it.
            let mut now = before.clone();
            for id in 0..SECTORS_PER_SLOT {
                let place = (SECTORS_PER_SLOT + (id + 9) % SECTORS_PER_SLOT) * SECTOR;
                now[place..place + 0x800].copy_from_slice(&after[place..place + 0x800]);
                assert!(half_written(game, &before, &now), "within sector {id}");
                assert!(damaged_slot(game, &now), "within sector {id}");
                assert_eq!(species(game, &now), [4]);
                now[place..place + SECTOR].copy_from_slice(&after[place..place + SECTOR]);
                let done = id + 1 == SECTORS_PER_SLOT;
                assert_eq!(
                    half_written(game, &before, &now),
                    !done,
                    "after sector {id}"
                );
            }
            assert_eq!(species(game, &now), [5]);
            assert!(!damaged_slot(game, &now));
        }
    }
}
