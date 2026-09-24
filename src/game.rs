use crate::Result;

pub mod observe;
mod tables;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};

pub const YELLOW_SHA256: &str = "8cbaa499397e4f1a679c992ea9382a2dd7942ab398b48c19829c2d9529de47bf";
pub const SAVE_SIZE: usize = 32_768;
pub const ROM_SIZE: usize = 1_048_576;

/// Uninitialized cartridge SRAM as a new game sees it; never a valid save.
pub fn blank_save() -> Vec<u8> {
    vec![0xff; SAVE_SIZE]
}

pub fn sha256(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 15) as usize] as char);
    }
    result
}

pub fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(format!("File exceeds the {limit}-byte limit").into());
    }
    Ok(bytes)
}

pub fn verify_yellow(rom: &[u8]) -> Result<()> {
    if rom.len() != ROM_SIZE || sha256(rom) != YELLOW_SHA256 {
        return Err(
            "Unsupported ROM: the current adapter requires the identified English Yellow revision"
                .into(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dvs {
    pub attack: u8,
    pub defense: u8,
    pub speed: u8,
    pub special: u8,
    pub hp: u8,
}

impl Dvs {
    pub fn from_packed(bytes: [u8; 2]) -> Self {
        let attack = bytes[0] >> 4;
        let defense = bytes[0] & 15;
        let speed = bytes[1] >> 4;
        let special = bytes[1] & 15;
        Self {
            attack,
            defense,
            speed,
            special,
            hp: ((attack & 1) << 3) | ((defense & 1) << 2) | ((speed & 1) << 1) | (special & 1),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PartyMember {
    pub species_index: u8,
    pub level: u8,
    pub hp: u16,
    pub max_hp: u16,
    pub dvs: Dvs,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveSummary {
    pub sha256: String,
    pub party: Vec<PartyMember>,
    pub validation_scope: String,
}

/// Checks the main Yellow checksum and party records, not every stored box or flag.
pub fn inspect_yellow_save(save: &[u8]) -> Result<SaveSummary> {
    if save.len() != SAVE_SIZE {
        return Err(
            "Yellow SRAM must be exactly 32768 bytes; RTC/container conversion is not implemented"
                .into(),
        );
    }
    let checksum = !save[0x2598..0x3523]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    if checksum != save[0x3523] {
        return Err("Yellow main save checksum does not match".into());
    }
    let count = save[0x2f2c] as usize;
    if !(1..=6).contains(&count) || save[0x2f2d + count] != 0xff {
        return Err("Invalid Yellow party count or terminator".into());
    }
    let mut party = Vec::with_capacity(count);
    for index in 0..count {
        let offset = 0x2f34 + index * 44;
        let record = &save[offset..offset + 44];
        let hp = u16::from_be_bytes([record[1], record[2]]);
        let max_hp = u16::from_be_bytes([record[34], record[35]]);
        let level = record[33];
        if record[0] == 0
            || record[0] > 190
            || record[0] != save[0x2f2d + index]
            || !(1..=100).contains(&level)
            || hp > max_hp
            || max_hp == 0
        {
            return Err(format!("Invalid Yellow party record {}", index + 1).into());
        }
        party.push(PartyMember {
            species_index: record[0],
            level,
            hp,
            max_hp,
            dvs: Dvs::from_packed([record[27], record[28]]),
        });
    }
    Ok(SaveSummary {
        sha256: sha256(save),
        party,
        validation_scope: "main_checksum_and_party_only".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn synthetic_save() -> Vec<u8> {
        let mut save = vec![0; SAVE_SIZE];
        save[0x2f2c] = 1;
        save[0x2f2d] = 84;
        save[0x2f2e] = 0xff;
        save[0x2f34] = 84;
        save[0x2f34 + 2] = 20;
        save[0x2f34 + 33] = 5;
        save[0x2f34 + 35] = 20;
        save[0x2f34 + 27] = 0x77;
        save[0x2f34 + 28] = 0x2c;
        checksum(&mut save);
        save
    }
    fn checksum(save: &mut [u8]) {
        save[0x3523] = !save[0x2598..0x3523]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    }
    #[test]
    fn gen1_hp_uses_all_four_low_bits() {
        assert_eq!(Dvs::from_packed([0x77, 0x2c]).hp, 12);
        assert_eq!(Dvs::from_packed([0x00, 0xf9]).hp, 3);
        for mask in 0u8..16 {
            let dvs = Dvs::from_packed([
                ((mask >> 3) << 4) | ((mask >> 2) & 1),
                (((mask >> 1) & 1) << 4) | (mask & 1),
            ]);
            assert_eq!(dvs.hp, mask);
        }
    }
    #[test]
    fn rejects_corruption_and_structurally_invalid_checksummed_saves() {
        let mut save = synthetic_save();
        assert_eq!(inspect_yellow_save(&save).unwrap().party[0].dvs.hp, 12);
        save[0x2600] ^= 1;
        assert!(inspect_yellow_save(&save).is_err());
        checksum(&mut save);
        save[0x2f2c] = 7;
        checksum(&mut save);
        assert!(inspect_yellow_save(&save).is_err());
        assert!(inspect_yellow_save(&save[..100]).is_err());
    }
    #[test]
    fn a_familiar_header_does_not_identify_a_rom() {
        let mut rom = vec![0; ROM_SIZE];
        rom[0x134..0x13b].copy_from_slice(b"POKEMON");
        assert!(verify_yellow(&rom).is_err());
    }
}
