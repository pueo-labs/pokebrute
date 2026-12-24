//! Original Game Boy image used by `pokebrute doctor` and the native probe test.
//!
//! The program is a few dozen bytes of project code. The image is padded to 1 MiB
//! because the native bridge accepts only power-of-two ROMs of at least that size.
//! Nothing in the image is taken from a commercial cartridge: the header logo area
//! is zero, and the title is `PBPROBE`.

use std::sync::OnceLock;

/// Byte written to WRAM `0xC000` once the program has run.
pub const WRAM_SIGNATURE: u8 = 0xA5;
/// Offset of the per-frame key latch in a WRAM snapshot (`0xC002`).
///
/// Each frame the program samples JOYP and stores an active-high mask: A, B,
/// Select, Start, Right, Left, Up, Down. Those are the same bits the worker
/// sends. A zero mask means no button was down on that frame.
pub const KEY_LATCH: usize = 2;
/// Frame count the doctor and the probe test execute before hashing the screen.
pub const DOCTOR_FRAMES: u16 = 120;
/// SHA-256 of the RGBA frame after [`DOCTOR_FRAMES`] on the pinned mGBA bridge. The
/// value is the same on mGBA 0.10.5 and 0.11.0.
pub const FRAME_SHA256: &str = "fc25121efb4a45f650f86e5ba6acb8f0916478fe3c99ae04f5dbf1102a650462";

const ROM_BYTES: usize = 1024 * 1024;

/// The generated ROM, cached for the process.
pub fn rom() -> &'static [u8] {
    static ROM: OnceLock<Vec<u8>> = OnceLock::new();
    ROM.get_or_init(build)
}

fn build() -> Vec<u8> {
    let mut rom = vec![0u8; ROM_BYTES];
    // nop; jp 0x0150. Execution begins at 0x100 when the BIOS is skipped.
    rom[0x100] = 0x00;
    rom[0x101] = 0xC3;
    rom[0x102] = 0x50;
    rom[0x103] = 0x01;
    rom[0x134..0x134 + 7].copy_from_slice(b"PBPROBE");
    rom[0x147] = 0x03; // MBC1 + RAM + battery, so the bridge can attach a 32 KiB save.
    rom[0x148] = 0x05; // 1 MiB
    rom[0x149] = 0x03; // 32 KiB RAM
    let code: &[u8] = &[
        0x3E,
        0x00, // ld a, 0
        0xE0,
        0x40, // ldh (LCDC), a
        0x3E,
        WRAM_SIGNATURE, // ld a, signature
        0xEA,
        0x00,
        0xC0, // ld (0xC000), a
        0xAF, // xor a
        0xEA,
        0x01,
        0xC0, // ld (0xC001), a  ; per-frame counter
        0xEA,
        0x02,
        0xC0, // ld (0xC002), a  ; key latch starts clear
        0x21,
        0x00,
        0x80, // ld hl, 0x8000
        0x06,
        0x10, // ld b, 16
        0x3E,
        0xFF, // ld a, 0xFF
        0x22, // ld (hl+), a
        0x05, // dec b
        0x20,
        0xFC, // jr nz, tile
        0x21,
        0x00,
        0x98, // ld hl, 0x9800
        0x11,
        0x00,
        0x04, // ld de, 1024
        0xAF, // xor a
        0x22, // ld (hl+), a
        0x1B, // dec de
        0x7A, // ld a, d
        0xB3, // or e
        0x20,
        0xF9, // jr nz, map
        0x3E,
        0xE4, // ld a, 0xE4
        0xE0,
        0x47, // ldh (BGP), a
        0xAF, // xor a
        0xE0,
        0x43, // ldh (SCX), a
        0xAF, // xor a
        0xE0,
        0x42, // ldh (SCY), a
        0x3E,
        0x91, // ld a, 0x91
        0xE0,
        0x40, // ldh (LCDC), a
        0xF0,
        0x44, // ldh a, (LY)
        0xFE,
        0x90, // cp 144
        0x20,
        0xFA, // jr nz, wait_in
        0xF0,
        0x44, // ldh a, (LY)
        0xFE,
        0x90, // cp 144
        0x28,
        0xFA, // jr z, wait_out
        0x21,
        0x01,
        0xC0, // ld hl, 0xC001
        0x34, // inc (hl)
        0x3E,
        0x10, // ld a, 0x10      ; select button group
        0xE0,
        0x00, // ldh (JOYP), a
        0xF0,
        0x00, // ldh a, (JOYP)
        0xF0,
        0x00, // ldh a, (JOYP)
        0x2F, // cpl
        0xE6,
        0x0F, // and 0x0F
        0x4F, // ld c, a
        0x3E,
        0x20, // ld a, 0x20      ; select d-pad group
        0xE0,
        0x00, // ldh (JOYP), a
        0xF0,
        0x00, // ldh a, (JOYP)
        0xF0,
        0x00, // ldh a, (JOYP)
        0x2F, // cpl
        0xE6,
        0x0F, // and 0x0F
        0xCB,
        0x37, // swap a
        0xB1, // or c
        0xEA,
        0x02,
        0xC0, // ld (0xC002), a
        0x3E,
        0x30, // ld a, 0x30      ; release both groups
        0xE0,
        0x00, // ldh (JOYP), a
        0x18,
        0xCD, // jr wait_in      ; -51, the whole loop
    ];
    rom[0x150..0x150 + code.len()].copy_from_slice(code);
    rom[0x14D] = header_checksum(&rom);
    let global = global_checksum(&rom);
    rom[0x14E] = (global >> 8) as u8;
    rom[0x14F] = global as u8;
    rom
}

fn header_checksum(rom: &[u8]) -> u8 {
    let mut sum = 0u8;
    for byte in &rom[0x134..=0x14C] {
        sum = sum.wrapping_sub(*byte).wrapping_sub(1);
    }
    sum
}

fn global_checksum(rom: &[u8]) -> u16 {
    rom.iter()
        .enumerate()
        .filter(|(index, _)| *index != 0x14E && *index != 0x14F)
        .fold(0u16, |sum, (_, byte)| sum.wrapping_add(u16::from(*byte)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_is_original_and_header_checks() {
        let rom = rom();
        assert_eq!(rom.len(), ROM_BYTES);
        assert!(rom.len().is_power_of_two());
        assert!(rom[0x104..0x134].iter().all(|byte| *byte == 0));
        assert_eq!(&rom[0x134..0x13B], b"PBPROBE");
        assert_eq!(rom[0x14D], header_checksum(rom));
        assert!(
            rom[0x150..]
                .windows(3)
                .any(|bytes| bytes == [0x3E, WRAM_SIGNATURE, 0xEA])
        );
        assert!(
            rom[0x150..]
                .windows(3)
                .any(|bytes| bytes == [0xEA, 0x02, 0xC0]),
            "key latch store"
        );
        assert!(rom.len() < 2_000_000);
    }

    #[test]
    fn key_sample_loop_returns_to_its_start() {
        let rom = rom();
        let code = &rom[0x150..0x1C0];
        let wait = code
            .windows(2)
            .position(|bytes| bytes == [0xF0, 0x44])
            .expect("LY wait");
        let jump = code
            .windows(2)
            .position(|bytes| bytes == [0x18, 0xCD])
            .expect("loop jump");
        // 0xCD is the signed offset -51, the length of the sample loop.
        let target = (jump + 2) as i16 - 51;
        assert_eq!(target, wait as i16);
    }
}
