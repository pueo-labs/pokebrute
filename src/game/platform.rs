//! The two machines a session can run on, and every size that differs
//! between them. Nothing here is guessed from a file: a ROM's exact hash
//! names its game, and the game names its platform.

use super::observe::SNAPSHOT_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    /// Game Boy and Game Boy Color.
    GameBoy,
    GameBoyAdvance,
}

impl Platform {
    /// Screen width and height in pixels.
    pub const fn screen(self) -> (usize, usize) {
        match self {
            Platform::GameBoy => (160, 144),
            Platform::GameBoyAdvance => (240, 160),
        }
    }

    /// One RGBA frame.
    pub const fn frame_bytes(self) -> usize {
        let (width, height) = self.screen();
        width * height * 4
    }

    /// The cartridge's save memory: 32 KiB SRAM, or 128 KiB flash.
    pub const fn save_bytes(self) -> usize {
        match self {
            Platform::GameBoy => 0x8000,
            Platform::GameBoyAdvance => 0x2_0000,
        }
    }

    /// One memory snapshot: WRAM then HRAM, or EWRAM then IWRAM.
    pub const fn snapshot_bytes(self) -> usize {
        match self {
            Platform::GameBoy => SNAPSHOT_BYTES,
            Platform::GameBoyAdvance => 0x4_0000 + 0x8000,
        }
    }

    /// A raw mGBA core state.
    pub const fn state_bytes(self) -> usize {
        match self {
            Platform::GameBoy => 0x1_1800,
            Platform::GameBoyAdvance => 0x6_1000,
        }
    }

    /// The first word of a state: mGBA's magic plus its format version.
    pub const fn state_magic(self) -> u32 {
        match self {
            Platform::GameBoy => 0x0040_0003,
            Platform::GameBoyAdvance => 0x0100_000b,
        }
    }

    /// Where the cartridge header keeps the first letter of the title.
    pub const fn title_offset(self) -> u16 {
        match self {
            Platform::GameBoy => 0x134,
            Platform::GameBoyAdvance => 0xa0,
        }
    }

    /// Unwritten save memory as a new game sees it; never a valid save.
    pub fn blank_save(self) -> Vec<u8> {
        vec![0xff; self.save_bytes()]
    }
}
