//! What English LeafGreen 1.0 keeps in memory, read from one snapshot
//! (pret/pokefirered, whose `leafgreen` build is this ROM; addresses from its
//! symbol file). A snapshot is EWRAM, then IWRAM. Nothing here writes, and
//! nothing reads the random number generator.
//!
//! The two save blocks move in memory on every warp and load, so they are
//! only reached through their pointers.

use super::gen3::{Gen3Member, Starter, party_member};
use crate::Result;

const EWRAM: u32 = 0x0200_0000;
const EWRAM_BYTES: usize = 0x4_0000;
const IWRAM: u32 = 0x0300_0000;
const SNAPSHOT_BYTES: usize = EWRAM_BYTES + 0x8000;

const TEXT_PRINTER: u32 = 0x0202_0034;
const STRING_VAR_4: u32 = 0x0202_1d18;
const PARTY_COUNT: u32 = 0x0202_4029;
const PARTY: u32 = 0x0202_4284;
const OBJECT_EVENTS: u32 = 0x0203_6e38;
const PLAYER_AVATAR: u32 = 0x0203_7078;
const MESSAGE_BOX_TYPE: u32 = 0x0203_709c;
const SPECIAL_RESULT: u32 = 0x0203_70d0;
const START_MENU: u32 = 0x0203_70f0;
const PALETTE_FADE: u32 = 0x0203_7ab8;
const MENU: u32 = 0x0203_ade4;
const SCRIPT_STATUS: u32 = 0x0300_0ea8;
const SCRIPT_CONTEXT: u32 = 0x0300_0eb0;
const FIELD_LOCK: u32 = 0x0300_0f9c;
const SAVE_DIALOG: u32 = 0x0300_0fa4;
const MAIN: u32 = 0x0300_30f0;
const SAVE_BLOCK_1: u32 = 0x0300_5008;
const SAVE_BLOCK_2: u32 = 0x0300_500c;
const TASKS: u32 = 0x0300_5090;
const DAMAGED_SECTORS: u32 = 0x0300_538c;
const SAVE_COUNTER: u32 = 0x0300_5390;
const SAVE_FILE_STATUS: u32 = 0x0300_53a0;
const SAVE_ATTEMPT_STATUS: u32 = 0x0300_5420;

/// A function pointer in memory has bit 0 set, for Thumb code.
const fn thumb(address: u32) -> u32 {
    address | 1
}

const CB1_OVERWORLD: u32 = thumb(0x0805_6534);
const CB2_OVERWORLD: u32 = thumb(0x0805_65b4);
const CB2_MAIN_MENU: u32 = thumb(0x0800_c2d4);
const CB2_NAMING_SCREEN: u32 = thumb(0x0809_fb44);
const TASK_NAMING_SCREEN: u32 = thumb(0x0809_dd5c);
const TASK_RIVAL_NAME: u32 = thumb(0x0813_02fc);
const TASK_YES_NO: u32 = thumb(0x0809_ce28);
const WAIT_FOR_A_OR_B: u32 = thumb(0x0806_b898);
const START_MENU_INPUT: u32 = thumb(0x0806_f280);

/// SAVE in the start menu's list of entries.
pub const MENU_SAVE: u8 = 4;

/// Maps on the way to the starter, as (group, number).
pub const BEDROOM: (u8, u8) = (4, 1);
pub const HOUSE: (u8, u8) = (4, 0);
pub const PALLET_TOWN: (u8, u8) = (3, 0);
pub const OAKS_LAB: (u8, u8) = (4, 3);

/// A map and the player's place on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub map: (u8, u8),
    pub x: i16,
    pub y: i16,
}

/// A step of the save dialog, by the function that runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveStep {
    /// "Would you like to save the game?" takes an answer.
    Ask,
    /// The question about the save already there takes an answer.
    AskOverwrite,
    Saved,
    Failed,
    Other,
}

/// One memory snapshot between two frames.
#[derive(Clone, Copy)]
pub struct Ram<'a>(&'a [u8]);

impl std::fmt::Debug for Ram<'_> {
    /// The state a failed step stopped in.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ram")
            .field("callback", &format_args!("{:#010x}", self.callback()))
            .field("place", &self.place())
            .field("control", &self.control())
            .field("printer", &self.printer())
            .field("party", &self.party_count())
            .finish()
    }
}

impl<'a> Ram<'a> {
    pub fn new(snapshot: &'a [u8]) -> Result<Self> {
        if snapshot.len() != SNAPSHOT_BYTES {
            return Err("There is no memory of this frame to read".into());
        }
        Ok(Self(snapshot))
    }

    fn bytes(&self, address: u32, length: usize) -> &'a [u8] {
        let offset = if address >= IWRAM {
            EWRAM_BYTES + (address - IWRAM) as usize
        } else {
            (address - EWRAM) as usize
        };
        &self.0[offset..offset + length]
    }

    fn u8(&self, address: u32) -> u8 {
        self.bytes(address, 1)[0]
    }

    fn u16(&self, address: u32) -> u16 {
        let bytes = self.bytes(address, 2);
        u16::from_le_bytes([bytes[0], bytes[1]])
    }

    fn u32(&self, address: u32) -> u32 {
        let bytes = self.bytes(address, 4);
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
    }

    fn callback(&self) -> u32 {
        self.u32(MAIN + 4)
    }

    /// Where a save block is now. None when `pointer` is not into EWRAM.
    fn block(&self, pointer: u32) -> Option<u32> {
        let block = self.u32(pointer);
        (EWRAM..EWRAM + EWRAM_BYTES as u32 - 16)
            .contains(&block)
            .then_some(block)
    }

    /// The player's two ids as a party record holds them, the secret one on
    /// top.
    pub fn trainer(&self) -> Option<u32> {
        self.block(SAVE_BLOCK_2).map(|block| self.u32(block + 0xa))
    }

    /// None while the save block has no place yet.
    pub fn place(&self) -> Option<Place> {
        let block = self.block(SAVE_BLOCK_1)?;
        Some(Place {
            map: (self.u8(block + 4), self.u8(block + 5)),
            x: self.u16(block) as i16,
            y: self.u16(block + 2) as i16,
        })
    }

    pub fn in_overworld(&self) -> bool {
        self.callback() == CB2_OVERWORLD
    }

    /// The player can walk: no script, menu, text box, or fade holds them.
    pub fn control(&self) -> bool {
        self.in_overworld()
            && self.u32(MAIN) == CB1_OVERWORLD
            && self.u8(FIELD_LOCK) == 0
            && self.u8(SCRIPT_STATUS) == 2
            && self.u8(PALETTE_FADE + 7) & 0x80 == 0
            && self.u8(MESSAGE_BOX_TYPE) == 0
    }

    /// Between two tiles, or turning.
    pub fn moving(&self) -> bool {
        self.u8(PLAYER_AVATAR + 3) != 0
    }

    pub fn faces_up(&self) -> bool {
        // Sixteen objects; the player's is named by its number.
        let object = u32::from(self.u8(PLAYER_AVATAR + 5) & 15);
        self.u8(OBJECT_EVENTS + 0x24 * object + 0x18) & 15 == 2
    }

    fn task(&self, function: u32) -> Option<u32> {
        (0..16)
            .map(|index| TASKS + 0x28 * index)
            .find(|&task| self.u8(task + 4) != 0 && self.u32(task) == function)
    }

    pub fn main_menu(&self) -> bool {
        self.callback() == CB2_MAIN_MENU
    }

    /// The game found a save when it was switched on, even a damaged one. It
    /// is 1 for a whole save and 0xff when the newest slot is damaged, which
    /// the game says and then goes on from the older one. 0 is a new
    /// cartridge.
    pub fn has_save(&self) -> bool {
        self.u16(SAVE_FILE_STATUS) != 0
    }

    pub fn naming_screen(&self) -> bool {
        self.callback() == CB2_NAMING_SCREEN && self.task(TASK_NAMING_SCREEN).is_some()
    }

    /// The list of names for the rival takes an answer.
    pub fn rival_names(&self) -> bool {
        self.task(TASK_RIVAL_NAME).is_some()
    }

    /// The highlighted line of a menu.
    pub fn cursor(&self) -> u8 {
        self.u8(MENU + 2)
    }

    pub fn yes_no(&self) -> bool {
        self.task(TASK_YES_NO).is_some()
    }

    /// The YES/NO menu takes an answer: it ignores its first five frames.
    pub fn yes_no_ready(&self) -> bool {
        self.task(TASK_YES_NO)
            .is_some_and(|task| (5..0x8000).contains(&self.u16(task + 12)))
    }

    /// The last YES/NO question was answered YES.
    pub fn answered_yes(&self) -> bool {
        self.u16(SPECIAL_RESULT) == 1
    }

    /// Whether the text printer is active, and its state.
    fn printer(&self) -> (bool, u8) {
        (
            self.u8(TEXT_PRINTER + 0x1b) != 0,
            self.u8(TEXT_PRINTER + 0x1c),
        )
    }

    /// Text has stopped for a button before it goes on.
    pub fn text_waits(&self) -> bool {
        let (active, state) = self.printer();
        active && matches!(state, 1..=3)
    }

    /// A script has finished its text and waits for A or B to close the box.
    pub fn box_waits(&self) -> bool {
        self.u8(SCRIPT_CONTEXT + 1) == 2 && self.u32(SCRIPT_CONTEXT + 4) == WAIT_FOR_A_OR_B
    }

    /// The last text put in a field box contains `text`, in letters and
    /// spaces.
    pub fn text_has(&self, text: &str) -> bool {
        let shown = self.bytes(STRING_VAR_4, 1000);
        let end = shown.iter().position(|&byte| byte == 0xff);
        let wanted = encode(text);
        shown[..end.unwrap_or(shown.len())]
            .windows(wanted.len())
            .any(|window| window == wanted)
    }

    pub fn party_count(&self) -> u8 {
        self.u8(PARTY_COUNT)
    }

    fn party_record(&self, index: u8) -> &'a [u8] {
        self.bytes(PARTY + 100 * u32::from(index.min(5)), 100)
    }

    /// The party, if every record in it is whole.
    pub fn party(&self) -> Result<Vec<Gen3Member>> {
        (0..self.party_count().min(6))
            .map(|index| party_member(self.party_record(index)))
            .collect()
    }

    /// The only Pokemon of the party, and its level. None when the party is
    /// empty, holds more, or its record is not whole.
    pub fn only_member(&self) -> Option<(Starter, u8)> {
        (self.party_count() == 1)
            .then(|| Starter::read(self.party_record(0)).ok())
            .flatten()
    }

    /// The entry under the start menu's cursor, once it takes input.
    pub fn start_menu_entry(&self) -> Option<u8> {
        let (cursor, count) = (self.u8(START_MENU + 4), self.u8(START_MENU + 5));
        (self.u32(START_MENU) == START_MENU_INPUT && cursor < count.min(9))
            .then(|| self.u8(START_MENU + 6 + u32::from(cursor)))
    }

    pub fn save_step(&self) -> SaveStep {
        const ASK: u32 = thumb(0x0806_f7f8);
        const ASK_OVERWRITE: u32 = thumb(0x0806_f8dc);
        const SAVED: u32 = thumb(0x0806_f9e0);
        const ERROR_TEXT: u32 = thumb(0x0806_fa04);
        const ERROR: u32 = thumb(0x0806_fa2c);
        match self.u32(SAVE_DIALOG) {
            ASK => SaveStep::Ask,
            ASK_OVERWRITE => SaveStep::AskOverwrite,
            SAVED => SaveStep::Saved,
            ERROR_TEXT | ERROR => SaveStep::Failed,
            _ => SaveStep::Other,
        }
    }

    /// How many saves the game has made to this cartridge.
    pub fn save_counter(&self) -> u32 {
        self.u32(SAVE_COUNTER)
    }

    /// The last save attempt wrote every sector. It stays true from an
    /// earlier save, so `save_counter` has to have moved as well.
    pub fn save_succeeded(&self) -> bool {
        self.u16(SAVE_ATTEMPT_STATUS) == 1 && self.u32(DAMAGED_SECTORS) == 0
    }
}

/// Letters and spaces in the game's own character set.
fn encode(text: &str) -> Vec<u8> {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' => 0xbb + (byte - b'A'),
            b'a'..=b'z' => 0xd5 + (byte - b'a'),
            _ => 0,
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::game::gen3::tests::record;

    /// Memory a test can write to.
    pub(crate) struct Memory(pub(crate) Vec<u8>);

    impl Memory {
        pub(crate) fn blank() -> Self {
            Self(vec![0; SNAPSHOT_BYTES])
        }

        pub(crate) fn put(&mut self, address: u32, bytes: &[u8]) {
            let offset = if address >= IWRAM {
                EWRAM_BYTES + (address - IWRAM) as usize
            } else {
                (address - EWRAM) as usize
            };
            self.0[offset..offset + bytes.len()].copy_from_slice(bytes);
        }

        fn word(&mut self, address: u32, word: u32) {
            self.put(address, &word.to_le_bytes());
        }

        pub(crate) fn give(&mut self, record: &[u8; 100]) {
            self.put(PARTY, record);
            self.put(PARTY_COUNT, &[1]);
        }

        fn ram(&self) -> Ram<'_> {
            Ram::new(&self.0).unwrap()
        }

        /// The menu before a game, with this status of the save.
        pub(crate) fn main_menu(status: u16) -> Self {
            let mut memory = Self::blank();
            memory.word(MAIN + 4, CB2_MAIN_MENU);
            memory.put(SAVE_FILE_STATUS, &status.to_le_bytes());
            memory
        }

        /// A YES/NO question that takes an answer.
        pub(crate) fn asking() -> Self {
            let mut memory = Self::walking();
            memory.word(TASKS, TASK_YES_NO);
            memory.put(TASKS + 4, &[1]);
            memory.put(TASKS + 12, &[5]);
            memory
        }

        pub(crate) fn answer(&mut self, yes: bool) {
            self.put(TASKS + 4, &[0]);
            self.put(SPECIAL_RESULT, &[u8::from(yes)]);
        }

        /// The start menu on SAVE, after one earlier save.
        pub(crate) fn start_menu() -> Self {
            let mut memory = Self::walking();
            memory.word(START_MENU, START_MENU_INPUT);
            memory.put(START_MENU + 4, &[0, 1, MENU_SAVE]);
            memory.word(SAVE_COUNTER, 1);
            memory.put(SAVE_ATTEMPT_STATUS, &[1]);
            memory
        }

        /// The dialog says the game was saved. `whole` is the game's own
        /// record of it, and `counted` whether its count of saves moved.
        pub(crate) fn save(&mut self, whole: bool, counted: bool) {
            self.word(SAVE_DIALOG, thumb(0x0806_f9e0));
            self.put(SAVE_ATTEMPT_STATUS, &[u8::from(whole)]);
            self.word(SAVE_COUNTER, 1 + u32::from(counted));
        }

        pub(crate) fn walking() -> Self {
            let mut memory = Self::blank();
            memory.word(MAIN, CB1_OVERWORLD);
            memory.word(MAIN + 4, CB2_OVERWORLD);
            memory.put(SCRIPT_STATUS, &[2]);
            memory
        }
    }

    #[test]
    fn only_a_whole_snapshot_is_read() {
        assert!(Ram::new(&[]).is_err());
        assert!(Ram::new(&vec![0; 2 * SNAPSHOT_BYTES]).is_err());
        // Zeros read as nothing at all, without a panic.
        let blank = Memory::blank();
        let ram = blank.ram();
        assert_eq!((ram.place(), ram.only_member()), (None, None));
        assert!(!ram.control() && !ram.naming_screen() && !ram.yes_no_ready());
        assert_eq!(ram.start_menu_entry(), None);
        assert_eq!(ram.save_step(), SaveStep::Other);
        assert_eq!(ram.party().unwrap(), []);
        assert!(!format!("{ram:?}").is_empty());
    }

    #[test]
    fn the_place_follows_the_save_block_wherever_it_moves() {
        for block in [0x0202_5558, 0x0202_5538, 0x0202_5598] {
            let mut memory = Memory::blank();
            memory.word(SAVE_BLOCK_1, block);
            memory.put(block, &[6, 0, 0xff, 0xff, 4, 3]);
            memory.word(SAVE_BLOCK_2, block + 0x4000);
            memory.word(block + 0x400a, 0x0754_40b0);
            assert_eq!(memory.ram().trainer(), Some(0x0754_40b0));
            assert_eq!(
                memory.ram().place(),
                Some(Place {
                    map: OAKS_LAB,
                    x: 6,
                    y: -1
                })
            );
        }
        // A pointer that is not into EWRAM is not followed.
        for block in [0, 0x0203_ffff, 0x0204_0000, 0x0300_0000, u32::MAX] {
            let mut memory = Memory::blank();
            memory.word(SAVE_BLOCK_1, block);
            memory.word(SAVE_BLOCK_2, block);
            assert_eq!(memory.ram().place(), None, "{block:#x}");
            assert_eq!(memory.ram().trainer(), None, "{block:#x}");
        }
    }

    #[test]
    fn control_needs_every_hold_released() {
        assert!(Memory::walking().ram().control());
        for (address, byte) in [
            (FIELD_LOCK, 1),
            (SCRIPT_STATUS, 0),
            (SCRIPT_STATUS, 1),
            (PALETTE_FADE + 7, 0x80),
            (MESSAGE_BOX_TYPE, 2),
            (MAIN, 0),
            (MAIN + 4, 0),
        ] {
            let mut memory = Memory::walking();
            memory.put(address, &[byte]);
            assert!(!memory.ram().control(), "{address:#x}");
        }
    }

    #[test]
    fn a_question_is_ready_only_after_the_frames_it_ignores() {
        for (timer, ready) in [(0u16, false), (4, false), (5, true), (900, true)] {
            let mut memory = Memory::blank();
            let task = TASKS + 0x28 * 3;
            memory.word(task, TASK_YES_NO);
            assert!(!memory.ram().yes_no(), "the task is not active");
            memory.put(task + 4, &[1]);
            memory.put(task + 12, &timer.to_le_bytes());
            assert!(memory.ram().yes_no());
            assert_eq!(memory.ram().yes_no_ready(), ready, "{timer}");
        }
    }

    #[test]
    fn text_is_compared_in_the_game_s_letters_up_to_its_end() {
        let mut memory = Memory::blank();
        let mut text = encode("the FIRE CHARMANDER");
        text.push(0xff);
        text.extend(encode("SQUIRTLE"));
        memory.put(STRING_VAR_4, &text);
        assert_eq!(encode("Ab z"), [0xbb, 0xd6, 0, 0xee]);
        assert!(memory.ram().text_has("CHARMANDER"));
        assert!(!memory.ram().text_has("SQUIRTLE"));
    }

    #[test]
    fn only_one_whole_pokemon_is_a_starter() {
        let mut memory = Memory::blank();
        let good = record(4, 0x1234_5678, 0x0754_40b0, 0x3fff_ffff);
        memory.give(&good);
        let (starter, level) = memory.ram().only_member().unwrap();
        assert_eq!((starter.species_index, level), (4, 5));
        assert_eq!(starter.ivs.total(), 186);
        assert_eq!((starter.trainer_id, starter.secret_id), (0x40b0, 0x0754));
        memory.put(PARTY_COUNT, &[2]);
        assert_eq!(memory.ram().only_member(), None);
        // A record still being written fails its checksum.
        memory.put(PARTY_COUNT, &[1]);
        memory.put(PARTY + 0x30, &[good[0x30] ^ 1]);
        assert_eq!(memory.ram().only_member(), None);
    }

    #[test]
    fn the_start_menu_names_the_entry_under_its_cursor() {
        let mut memory = Memory::blank();
        memory.put(START_MENU + 4, &[3, 6, 1, 2, 3, 4, 5, 6]);
        assert_eq!(memory.ram().start_menu_entry(), None);
        memory.word(START_MENU, START_MENU_INPUT);
        assert_eq!(memory.ram().start_menu_entry(), Some(MENU_SAVE));
        memory.put(START_MENU + 4, &[6]);
        assert_eq!(memory.ram().start_menu_entry(), None);
    }
}
