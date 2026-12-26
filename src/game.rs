use crate::Result;

mod battle_tables;
pub mod collection;
pub mod crystal_campaign;
pub mod crystal_care;
pub mod crystal_facts;
pub mod crystal_prompts;
pub mod crystal_puzzles;
pub mod emerald_campaign;
pub mod emerald_live;
pub mod gen3;
pub mod gen3_battle;
pub mod leafgreen;
pub mod leafgreen_campaign;
pub mod leafgreen_live;
pub mod leafgreen_play;
mod method_tables;
pub mod methods;
pub mod observe;
pub mod observe_crystal;
pub mod platform;
mod tables;
pub use platform::Platform;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub const YELLOW_SHA256: &str = "8cbaa499397e4f1a679c992ea9382a2dd7942ab398b48c19829c2d9529de47bf";
/// English Pokemon Blue (UE), the build pret/pokered reproduces (SHA-1
/// d7037c83e1ae5b39bde3c30787637ba1d4c48ce2).
pub const BLUE_SHA256: &str = "2a951313c2640e8c2cb21f25d1db019ae6245d9c7121f754fa61afd7bee6452d";
/// English Pokemon Red (UE), the build pret/pokered reproduces (SHA-1
/// ea9bcae617fdf159b045185467ae58b2e4a48b9a).
pub const RED_SHA256: &str = "5ca7ba01642a3b27b0cc0b5349b52792795b62d3ed977e98a09390659af96b7b";
/// Crystal (USA, Europe) Rev A, built as pokecrystal11.gbc by pret/pokecrystal.
pub const CRYSTAL_SHA256: &str = "fdcc3c8c43813cf8731fc037d2a6d191bac75439c34b24ba1c27526e6acdc8a2";
/// English LeafGreen 1.0, the build pret/pokefirered reproduces (SHA-1
/// 574fa542ffebb14be69902d1d36f1ec0a4afd71e).
pub const LEAFGREEN_SHA256: &str =
    "78d310d557ceebc593bd393acc52d1b19a8f023fec40bc200e6063880d8531fc";
/// English Emerald, the build pret/pokeemerald reproduces (SHA-1
/// f3ae088181bf583e55daf962a92bb46f4f1d07b7).
pub const EMERALD_SHA256: &str = "a9dec84dfe7f62ab2220bafaef7479da0929d066ece16a6885f6226db19085af";
/// Game Boy cartridge SRAM. `Game::save_bytes` is a given game's size.
pub const SAVE_SIZE: usize = Platform::GameBoy.save_bytes();
/// The largest save any supported cartridge holds.
pub const MAX_SAVE_SIZE: usize = Platform::GameBoyAdvance.save_bytes();
pub const ROM_SIZE: usize = 1_048_576;
pub const MAX_ROM_SIZE: usize = 0x100_0000;
/// Emulators append a 48-byte real-time clock footer to MBC3 saves.
pub const RTC_FOOTER_SIZE: usize = 48;
/// mGBA appends its 16-byte clock state to the save of a GBA game with a
/// clock, such as Emerald.
pub const GBA_RTC_FOOTER_SIZE: usize = 16;
/// The longest save file an import reads.
pub const MAX_IMPORTED_SAVE: usize = MAX_SAVE_SIZE + GBA_RTC_FOOTER_SIZE;

/// A game build with a verified adapter. Identity is the exact ROM hash;
/// headers and file names never select an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Game {
    Yellow,
    Crystal,
    Blue,
    Red,
    LeafGreen,
    Emerald,
}

impl Game {
    pub const ALL: [Game; 6] = [
        Game::Yellow,
        Game::Crystal,
        Game::Blue,
        Game::Red,
        Game::LeafGreen,
        Game::Emerald,
    ];

    /// The machine this game runs on, and with it every size.
    pub fn platform(self) -> Platform {
        if self.gen3() {
            Platform::GameBoyAdvance
        } else {
            Platform::GameBoy
        }
    }

    /// The length of this game's cartridge save.
    pub fn save_bytes(self) -> usize {
        self.platform().save_bytes()
    }

    /// Unwritten save memory as a new game sees it; never a valid save.
    pub fn blank_save(self) -> Vec<u8> {
        self.platform().blank_save()
    }

    /// LeafGreen and Emerald: 128 KiB of flash, and a personality, IVs, and a
    /// nature in place of DVs. No observation is decoded from their memory, so
    /// only LeafGreen's starter search, which has its own reading, plays
    /// either by itself.
    pub fn gen3(self) -> bool {
        matches!(self, Game::LeafGreen | Game::Emerald)
    }

    /// Red, Blue, and Yellow: no shinies, one Special DV, and the Gen 1 save.
    pub fn gen1(self) -> bool {
        matches!(self, Game::Yellow | Game::Blue | Game::Red)
    }

    /// Red and Blue: one memory layout, and three starters on Oak's table.
    pub fn red_or_blue(self) -> bool {
        matches!(self, Game::Red | Game::Blue)
    }

    /// SRAM the game uses as scratch memory rather than saved progress. Gen 1
    /// decompresses Pokemon pictures into three sprite buffers at the start of
    /// bank 0 during battles (pret pokeyellow ram/sram.asm: sSpriteBuffer0-2
    /// and padding before sHallOfFame); Crystal keeps sScratch there.
    pub fn scratch_sram(self) -> std::ops::Range<usize> {
        match self {
            Game::Yellow | Game::Blue | Game::Red => 0..0x598,
            Game::Crystal => 0..0x600,
            // Flash is written only by saving, never as scratch memory.
            Game::LeafGreen | Game::Emerald => 0..0,
        }
    }

    /// The main save block an in-game save rewrites, with its check values
    /// and checksum. Other writes, such as Crystal's party mail when an egg is
    /// handed over, leave it alone.
    pub fn save_block(self) -> std::ops::Range<usize> {
        match self {
            Game::Yellow | Game::Blue | Game::Red => 0x2598..0x3524,
            Game::Crystal => bank1(0xa008)..bank1(0xad10),
            // Saves alternate between the two slots.
            Game::LeafGreen | Game::Emerald => 0..gen3::SLOTS_BYTES,
        }
    }

    /// Whether two SRAM images hold the same main save block.
    pub fn same_save_block(self, a: &[u8], b: &[u8]) -> bool {
        let block = self.save_block();
        a.len() == b.len() && a.len() >= block.end && a[block.clone()] == b[block]
    }

    /// Whether two SRAM images hold the same saved progress: equal outside
    /// the game's scratch memory.
    pub fn same_progress(self, a: &[u8], b: &[u8]) -> bool {
        let scratch = self.scratch_sram();
        a.len() == b.len()
            && a.len() >= scratch.end
            && a[scratch.end..] == b[scratch.end..]
            && a[..scratch.start] == b[..scratch.start]
    }

    /// Stable identifier stored in session manifests.
    pub fn id(self) -> &'static str {
        match self {
            Game::Yellow => "yellow-en-canonical",
            Game::Blue => "blue-en",
            Game::Red => "red-en",
            Game::Crystal => "crystal-en-1.1",
            Game::LeafGreen => "leafgreen-en-1.0",
            Game::Emerald => "emerald-en",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Game::Yellow => "Yellow",
            Game::Blue => "Blue",
            Game::Red => "Red",
            Game::Crystal => "Crystal",
            Game::LeafGreen => "LeafGreen",
            Game::Emerald => "Emerald",
        }
    }

    pub fn rom_sha256(self) -> &'static str {
        match self {
            Game::Yellow => YELLOW_SHA256,
            Game::Blue => BLUE_SHA256,
            Game::Red => RED_SHA256,
            Game::Crystal => CRYSTAL_SHA256,
            Game::LeafGreen => LEAFGREEN_SHA256,
            Game::Emerald => EMERALD_SHA256,
        }
    }

    pub fn from_id(id: &str) -> Option<Game> {
        Game::ALL.into_iter().find(|game| game.id() == id)
    }

    /// Identify a ROM by its exact SHA-256.
    pub fn identify(rom: &[u8]) -> Result<Game> {
        // Unit tests of the session store need a ROM and may not hold one.
        #[cfg(test)]
        if rom == tests::SYNTHETIC_CRYSTAL {
            return Ok(Game::Crystal);
        }
        let hash = sha256(rom);
        Game::ALL
            .into_iter()
            .find(|game| game.rom_sha256() == hash)
            .ok_or_else(|| {
                "Unsupported ROM: no adapter exists for this exact build (supported: English Red, Blue, Yellow, Crystal 1.1, LeafGreen 1.0, Emerald)"
                    .into()
            })
    }

    /// What this build can do here, and why not for what it cannot. A
    /// build that is not identified has no list at all.
    pub fn capabilities(self) -> [Capability; 5] {
        let can = |name, note| Capability {
            name,
            available: true,
            window: true,
            note,
        };
        // Works, but only as a command: the window does not offer it yet.
        let command = |name, note| Capability {
            window: false,
            ..can(name, note)
        };
        let cannot = |name, note| Capability {
            name,
            available: false,
            window: false,
            note,
        };
        match self {
            Game::Yellow => [
                can(
                    "play",
                    "Keyboard or gamepad, with in-game saves kept as revisions.",
                ),
                can("co-play", "Route 1, Viridian City, and its Pokemon Center."),
                can("starter search", "Pikachu's DVs."),
                can(
                    "shiny hunt",
                    "Pikachu DVs that are shiny once traded to Gen 2 through the Time Capsule.",
                ),
                can("export", "A 32,768-byte cartridge save with a receipt."),
            ],
            Game::Red | Game::Blue => [
                can(
                    "play",
                    "Keyboard or gamepad, with in-game saves kept as revisions.",
                ),
                can("co-play", "Route 1, Viridian City, and its Pokemon Center."),
                can(
                    "starter search",
                    "Charmander, Squirtle, or Bulbasaur from Oak's table.",
                ),
                can(
                    "shiny hunt",
                    "Starter DVs that are shiny once traded to Gen 2 through the Time Capsule.",
                ),
                can("export", "A 32,768-byte cartridge save with a receipt."),
            ],
            Game::Crystal => [
                can(
                    "play",
                    "Keyboard or gamepad, with in-game saves kept as revisions.",
                ),
                command(
                    "co-play",
                    "On the command line: from a new game through two badges to the Day Care on Route 34.",
                ),
                can("starter search", "The starter's DVs in Elm's lab."),
                can(
                    "shiny hunt",
                    "The starter, in the window too. On the command line only: the Odd Egg, and wild grass, fishing, and headbutt encounters.",
                ),
                can("export", "A 32,768-byte cartridge save with a receipt."),
            ],
            Game::LeafGreen => [
                can(
                    "play",
                    "Keyboard or gamepad without the L and R buttons, with in-game saves kept as revisions.",
                ),
                cannot("co-play", "The co-player cannot read this game yet."),
                command(
                    "starter search",
                    "On the command line: Squirtle, Bulbasaur, or Charmander from a new game.",
                ),
                command("shiny hunt", "On the command line: the starter only."),
                can("export", "A 131,072-byte cartridge save with a receipt."),
            ],
            Game::Emerald => [
                can(
                    "play",
                    "Keyboard or gamepad without the L and R buttons, with in-game saves kept as revisions.",
                ),
                cannot("co-play", "The co-player cannot read this game yet."),
                cannot("starter search", "Not written for this game yet."),
                cannot("shiny hunt", "Not written for this game yet."),
                can("export", "A 131,072-byte cartridge save with a receipt."),
            ],
        }
    }

    /// Validate cartridge SRAM for this game.
    pub fn inspect_save(self, save: &[u8]) -> Result<SaveSummary> {
        match self {
            // Red and Blue keep the same save layout as Yellow (pret
            // ram/sram.asm), checked symbol by symbol.
            Game::Yellow | Game::Blue | Game::Red => inspect_yellow_save(save),
            Game::Crystal => inspect_crystal_save(save),
            Game::LeafGreen | Game::Emerald => gen3::inspect_save(self, save),
        }
    }
}

/// Where the Crystal co-player can stop, in road order, and how the place is
/// called. `reach`, the agent tools, and the co-play label all follow this list.
pub const CRYSTAL_STOPS: [(&str, &str); 5] = [
    ("grass", "Route 29"),
    ("poke-balls", "Route 29"),
    ("old-rod", "Route 32"),
    ("headbutt", "Ilex Forest"),
    ("day-care", "Day Care on Route 34"),
];

/// One thing a build can or cannot do here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Capability {
    pub name: &'static str,
    pub available: bool,
    /// Offered in the window too, not only as a command.
    pub window: bool,
    /// What it covers, or why it is not available.
    pub note: &'static str,
}

/// Decode an observation from two consecutive memory samples of `game`.
/// `rom` is the session's verified ROM. Crystal needs it for collision, and
/// both games need it for the whole-map `area`. Games whose memory is not
/// read yet are refused.
pub fn observe(
    game: Game,
    rom: Option<&[u8]>,
    previous: &observe::Snapshot,
    current: &observe::Snapshot,
    frame: u64,
) -> Result<crate::observation::Observation> {
    Ok(match game {
        Game::Yellow => observe::observe(rom, previous, current, frame),
        Game::Red | Game::Blue => {
            let mut observation = observe::observe(
                rom,
                &observe::from_red_blue(previous),
                &observe::from_red_blue(current),
                frame,
            );
            observation.game_id = game.id().into();
            observation
        }
        Game::Crystal => observe_crystal::observe(rom, previous, current, frame),
        Game::LeafGreen | Game::Emerald => return Err(unread(game)),
    })
}

/// Why nothing that plays by itself accepts `game`.
pub fn unread(game: Game) -> Box<dyn std::error::Error + Send + Sync> {
    if game == Game::LeafGreen {
        return "Only the starter search plays LeafGreen by itself so far (pokebrute starter-search, from a new game). Everything else in it is played by hand".into();
    }
    format!(
        "There is no reading of {}'s memory yet, so it can only be played by hand",
        game.name()
    )
    .into()
}

/// The cartridge's save from an imported save file: 32 KiB of Game Boy SRAM
/// or 128 KiB of GBA flash, optionally followed by an emulator's clock
/// footer, which is not cartridge data. Whether the length is right for the
/// game is `inspect_save`'s to say.
pub fn cartridge_sram(bytes: &[u8]) -> Result<&[u8]> {
    match bytes.len() {
        SAVE_SIZE | MAX_SAVE_SIZE => Ok(bytes),
        length if length == SAVE_SIZE + RTC_FOOTER_SIZE => Ok(&bytes[..SAVE_SIZE]),
        length if length == MAX_SAVE_SIZE + GBA_RTC_FOOTER_SIZE => Ok(&bytes[..MAX_SAVE_SIZE]),
        _ => Err("Save must be 32768 bytes, optionally with a 48-byte clock footer, or 131072 bytes for a Game Boy Advance game, optionally with a 16-byte one".into()),
    }
}

/// Uninitialized Game Boy SRAM as a new game sees it; never a valid save.
pub fn blank_save() -> Vec<u8> {
    Platform::GameBoy.blank_save()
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

/// Read `path` up to `limit` bytes. Failures name the caller's role and path:
/// `Cannot read ROM /tmp/missing.gb: No such file or directory`.
pub fn read_bounded(path: &Path, limit: usize, role: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // A named pipe or device would block the open or the read forever.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options
        .open(path)
        .map_err(|error| cannot_read(role, path, &error))?;
    if !file
        .metadata()
        .map_err(|error| cannot_read(role, path, &error))?
        .is_file()
    {
        return Err(format!("Cannot read {role} {}: not a regular file", path.display()).into());
    }
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| cannot_read(role, path, &error))?;
    if bytes.len() > limit {
        return Err(format!(
            "Cannot read {role} {}: file exceeds the {limit}-byte limit",
            path.display()
        )
        .into());
    }
    Ok(bytes)
}

/// The same error with the path it is about: "Permission denied" alone says
/// nothing about what to do. Its kind stays as it was.
pub fn named(path: &Path, error: std::io::Error) -> std::io::Error {
    let text = io_text(&error);
    std::io::Error::new(error.kind(), format!("{}: {text}", path.display()))
}

/// What is wrong with JSON the application should have written. A file can
/// come from someone else and an agent can read the error, so the errors that
/// quote the file, by a value or a field's name, only say where it is wrong.
pub fn json_error(error: &serde_json::Error) -> String {
    if error.is_data() {
        format!(
            "not what the application writes here (line {}, column {})",
            error.line(),
            error.column()
        )
    } else {
        error.to_string()
    }
}

/// Read a JSON file. What is wrong with it is said with its path.
pub fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    limit: usize,
    role: &str,
) -> Result<T> {
    serde_json::from_slice(&read_bounded(path, limit, role)?).map_err(|error| {
        let error = json_error(&error);
        format!("Cannot read {role} {}: {error}", path.display()).into()
    })
}

/// Write a file, replacing an earlier one, without following a symlink at
/// `path`: a planted link must not redirect the write to another file.
pub fn write_no_follow(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(not(unix))]
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!("Refusing to write through the link {}", path.display()).into());
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn cannot_read(
    role: &str,
    path: &Path,
    error: &std::io::Error,
) -> Box<dyn std::error::Error + Send + Sync> {
    format!("Cannot read {role} {}: {}", path.display(), io_text(error)).into()
}

/// OS text without the numeric suffix, so messages stay stable across libcs.
pub fn io_text(error: &std::io::Error) -> String {
    let full = error.to_string();
    match full.rfind(" (os error ") {
        Some(index) if full.ends_with(')') => full[..index].to_string(),
        _ => full,
    }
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

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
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
    /// Gen 2 shininess from DVs; absent for games without shiny Pokemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shiny: Option<bool>,
    /// An unhatched Gen 2 egg. The species and DVs are what will hatch.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub egg: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(into = "SaveSummaryForm", try_from = "SaveSummaryForm")]
pub struct SaveSummary {
    pub sha256: String,
    /// The party of a Gen 1 or Gen 2 save.
    pub party: Vec<PartyMember>,
    /// The party of a Gen 3 save, whose members have other values. `party`
    /// is then empty and is not written.
    pub gen3_party: Option<Vec<gen3::Gen3Member>>,
    pub validation_scope: String,
}

/// `SaveSummary` as it is written: exactly one of the two parties, so that
/// an empty list always means an empty party.
#[derive(Serialize, Deserialize)]
struct SaveSummaryForm {
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    party: Option<Vec<PartyMember>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gen3_party: Option<Vec<gen3::Gen3Member>>,
    validation_scope: String,
}

impl From<SaveSummary> for SaveSummaryForm {
    fn from(summary: SaveSummary) -> Self {
        Self {
            sha256: summary.sha256,
            party: summary.gen3_party.is_none().then_some(summary.party),
            gen3_party: summary.gen3_party,
            validation_scope: summary.validation_scope,
        }
    }
}

impl TryFrom<SaveSummaryForm> for SaveSummary {
    type Error = &'static str;

    fn try_from(form: SaveSummaryForm) -> std::result::Result<Self, Self::Error> {
        if form.party.is_some() == form.gen3_party.is_some() {
            return Err("a save summary has one party");
        }
        Ok(Self {
            sha256: form.sha256,
            party: form.party.unwrap_or_default(),
            gen3_party: form.gen3_party,
            validation_scope: form.validation_scope,
        })
    }
}

/// Checks the main Yellow checksum and party records, not every stored box or flag.
pub fn inspect_yellow_save(save: &[u8]) -> Result<SaveSummary> {
    if save.len() != SAVE_SIZE {
        return Err(
            "A Red, Blue, or Yellow save must be exactly 32768 bytes; RTC/container conversion is not implemented"
                .into(),
        );
    }
    let checksum = !save[0x2598..0x3523]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    if checksum != save[0x3523] {
        return Err("The Gen 1 main save checksum does not match".into());
    }
    let count = save[0x2f2c] as usize;
    // Zero is a save made before the first Pokemon, which the game allows.
    if count > 6 || save[0x2f2d + count] != 0xff {
        return Err("Invalid Gen 1 party count or terminator".into());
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
            return Err(format!("Invalid Gen 1 party record {}", index + 1).into());
        }
        party.push(PartyMember {
            species_index: record[0],
            level,
            hp,
            max_hp,
            dvs: Dvs::from_packed([record[27], record[28]]),
            shiny: None,
            egg: false,
        });
    }
    Ok(SaveSummary {
        sha256: sha256(save),
        party,
        gen3_party: None,
        validation_scope: "main_checksum_and_party_only".into(),
    })
}

/// Experience needed to reach `level` on a growth curve (pret
/// engine/pokemon/experience.asm): `a/b n^3 + c n^2 + d n - e`, with the cubic
/// term divided first and the total never below zero.
pub fn level_experience(growth: u8, level: u8) -> Option<u32> {
    let (a, b, c, d, e): (i64, i64, i64, i64, i64) = match growth {
        0 => (1, 1, 0, 0, 0),
        1 => (3, 4, 10, 0, 30),
        2 => (3, 4, 20, 0, 70),
        3 => (6, 5, -15, 100, 140),
        4 => (4, 5, 0, 0, 0),
        5 => (5, 4, 0, 0, 0),
        _ => return None,
    };
    let n = i64::from(level);
    let total = a * n * n * n / b + c * n * n + d * n - e;
    u32::try_from(total.max(0)).ok()
}

/// How far a Yellow Pokemon is from `level` to the next level, from 0 to 1,
/// using its species' growth curve.
pub fn yellow_level_progress(species_index: u8, level: u8, experience: u32) -> Option<f32> {
    let growth = (*tables::GROWTH.get(usize::from(species_index))?)?;
    if level >= 100 {
        return Some(1.0);
    }
    let floor = level_experience(growth, level)?;
    let next = level_experience(growth, level + 1)?;
    let span = next.checked_sub(floor).filter(|&span| span > 0)?;
    Some((experience.saturating_sub(floor) as f32 / span as f32).clamp(0.0, 1.0))
}

/// Gen 2 shininess: Defense, Speed, and Special DVs of 10 and an Attack DV
/// with bit 1 set (pret/pokecrystal engine/gfx/color.asm, CheckShininess).
pub fn gen2_shiny(dvs: &Dvs) -> bool {
    dvs.defense == 10 && dvs.speed == 10 && dvs.special == 10 && dvs.attack & 2 != 0
}

/// SRAM file offset of a bank 1 address (A000-BFFF).
const fn bank1(address: usize) -> usize {
    0x2000 + address - 0xa000
}

/// Checks Crystal 1.1's check values, main checksum, and party records, not
/// every stored box or flag. Addresses are from pret/pokecrystal symbols
/// (pokecrystal11.sym, symbols branch cc6fc04f19c645f5c40f64f8d88b2ab42c7bdde8).
/// How Crystal lists an egg in a party or box species list.
pub(crate) const CRYSTAL_EGG: u8 = 0xfd;

pub fn inspect_crystal_save(save: &[u8]) -> Result<SaveSummary> {
    const CHECK_VALUE_1: usize = bank1(0xa008);
    const GAME_DATA: usize = bank1(0xa009);
    const GAME_DATA_END: usize = bank1(0xab83);
    const CHECKSUM: usize = bank1(0xad0d);
    const CHECK_VALUE_2: usize = bank1(0xad0f);
    const POKEMON_DATA: usize = bank1(0xa865);
    const PARTY_MON: usize = 48;
    if save.len() != SAVE_SIZE {
        return Err("Crystal SRAM must be exactly 32768 bytes".into());
    }
    if save[CHECK_VALUE_1] != 99 || save[CHECK_VALUE_2] != 127 {
        return Err("Crystal save check values are missing".into());
    }
    let sum = save[GAME_DATA..GAME_DATA_END]
        .iter()
        .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
    if sum != u16::from_le_bytes([save[CHECKSUM], save[CHECKSUM + 1]]) {
        return Err("Crystal main save checksum does not match".into());
    }
    let count = usize::from(save[POKEMON_DATA]);
    let species = &save[POKEMON_DATA + 1..POKEMON_DATA + 8];
    if count > 6 || species[count] != 0xff {
        return Err("Invalid Crystal party count or terminator".into());
    }
    let mut party = Vec::with_capacity(count);
    for (index, &listed) in species[..count].iter().enumerate() {
        let offset = POKEMON_DATA + 8 + index * PARTY_MON;
        let record = &save[offset..offset + PARTY_MON];
        let hp = u16::from_be_bytes([record[34], record[35]]);
        let max_hp = u16::from_be_bytes([record[36], record[37]]);
        let level = record[31];
        // The game lists an egg as 0xfd and keeps the species that will
        // hatch in the record.
        let egg = listed == CRYSTAL_EGG;
        if !(1..=251).contains(&record[0])
            || (record[0] != listed && !egg)
            || !(1..=100).contains(&level)
            || hp > max_hp
            || max_hp == 0
        {
            return Err(format!("Invalid Crystal party record {}", index + 1).into());
        }
        let dvs = Dvs::from_packed([record[21], record[22]]);
        party.push(PartyMember {
            species_index: record[0],
            level,
            hp,
            max_hp,
            shiny: Some(gen2_shiny(&dvs)),
            dvs,
            egg,
        });
    }
    Ok(SaveSummary {
        sha256: sha256(save),
        party,
        gen3_party: None,
        validation_scope: "check_values_main_checksum_and_party_only".into(),
    })
}

/// Gen 1 `CalcStat`: `ceil(sqrt(stat_exp))` capped at 255, then
/// `((base + dv) * 2 + root / 4) * level / 100`, plus 5, or plus `level + 10`
/// for HP, capped at 999.
pub fn gen1_stat(base: u8, dv: u8, stat_exp: u16, level: u8, hp: bool) -> u16 {
    let mut root = 0u32;
    while root < 255 && root * root < u32::from(stat_exp) {
        root += 1;
    }
    let value = ((u32::from(base) + u32::from(dv)) * 2 + root / 4) * u32::from(level) / 100
        + if hp { u32::from(level) + 10 } else { 5 };
    value.min(999) as u16
}

/// Whether stored stats (HP, Attack, Defense, Speed, Special) fit the species,
/// level, DVs, and stat experience. The game recalculates stored stats only on
/// events such as level-up, so each must lie between the value with no stat
/// experience and the value with the current stat experience. None when the
/// species has no base stats.
pub fn gen1_stats_consistent(
    species: u8,
    level: u8,
    dvs: &Dvs,
    stat_exp: [u16; 5],
    stored: [u16; 5],
) -> Option<bool> {
    let base = tables::BASE_STATS
        .get(usize::from(species))
        .copied()
        .flatten()?;
    let dv = [dvs.hp, dvs.attack, dvs.defense, dvs.speed, dvs.special];
    Some((0..5).all(|stat| {
        let low = gen1_stat(base[stat], dv[stat], 0, level, stat == 0);
        let high = gen1_stat(base[stat], dv[stat], stat_exp[stat], level, stat == 0);
        (low..=high).contains(&stored[stat])
    }))
}

/// Stat experience then stored stats from a 44-byte Gen 1 party record.
pub fn gen1_party_stats(record: &[u8]) -> ([u16; 5], [u16; 5]) {
    let word = |offset: usize| u16::from_be_bytes([record[offset], record[offset + 1]]);
    (
        [word(17), word(19), word(21), word(23), word(25)],
        [word(34), word(36), word(38), word(40), word(42)],
    )
}

/// A move from the pinned move table of its game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveData {
    pub name: &'static str,
    pub effect: &'static str,
    pub power: u8,
    pub kind: u8,
    pub accuracy: u8,
    pub pp: u8,
}

/// Move ids, species indexes, and the type chart differ between the two
/// games: Crystal adds moves, species, and the Dark and Steel types, and it
/// numbers species by Pokedex where Yellow uses its internal order.
pub fn move_data(game: Game, id: u8) -> Option<MoveData> {
    let table: &[Option<tables::MoveRow>] = match game {
        // Blue's move table and type chart are byte-identical to Yellow's
        // in the two ROMs, and so are the species types in its base stats.
        Game::Yellow | Game::Blue | Game::Red => &tables::MOVES,
        Game::Crystal => &battle_tables::CRYSTAL_MOVES,
        Game::LeafGreen | Game::Emerald => &[],
    };
    let (name, effect, power, kind, accuracy, pp) =
        table.get(usize::from(id)).copied().flatten()?;
    Some(MoveData {
        name,
        effect,
        power,
        kind,
        accuracy,
        pp,
    })
}

pub fn species_types(game: Game, species: u8) -> Option<[u8; 2]> {
    let table: &[Option<[u8; 2]>] = match game {
        Game::Yellow | Game::Blue | Game::Red => &tables::SPECIES_TYPES,
        Game::Crystal => &battle_tables::CRYSTAL_SPECIES_TYPES,
        Game::LeafGreen | Game::Emerald => &[],
    };
    table.get(usize::from(species)).copied().flatten()
}

/// Type effectiveness in tenths (10 neutral) of `kind` against both of the
/// defender's types; a single-type defender lists its type twice.
pub fn effectiveness(game: Game, kind: u8, defender: [u8; 2]) -> u32 {
    let chart: &[(u8, u8, u8)] = match game {
        Game::Yellow | Game::Blue | Game::Red => &tables::TYPE_MATCHUPS,
        Game::Crystal => &battle_tables::CRYSTAL_TYPE_MATCHUPS,
        Game::LeafGreen | Game::Emerald => &[],
    };
    let one = |target: u8| {
        chart
            .iter()
            .find(|(attacker, defending, _)| *attacker == kind && *defending == target)
            .map_or(10, |(_, _, multiplier)| u32::from(*multiplier))
    };
    let first = one(defender[0]);
    if defender[1] == defender[0] {
        first
    } else {
        first * one(defender[1]) / 10
    }
}

/// Effects whose move the policy never picks: it faints the user, rarely
/// hits, or needs a state the policy does not set up.
const UNHELPFUL: [&str; 9] = [
    "EXPLODE_EFFECT",
    "OHKO_EFFECT",
    "EFFECT_SELFDESTRUCT",
    "EFFECT_OHKO",
    "EFFECT_COUNTER",
    "EFFECT_MIRROR_COAT",
    // It fails unless the opponent sleeps.
    "DREAM_EATER_EFFECT",
    "EFFECT_DREAM_EATER",
    // It leaves the opponent at 1 HP, so it can never end a battle.
    "EFFECT_FALSE_SWIPE",
];

/// Expected single-turn damage estimate for a damaging move against a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveEstimate {
    /// Minimum damage on a hit (lowest random roll, 217/255), in HP.
    pub min_damage: u32,
    /// Average damage on a hit (mean random roll, 236/255), in HP.
    pub average_damage: u32,
    /// Scaled expected damage per turn (average roll times accuracy, x100),
    /// preserving fractional differences when comparing close moves.
    pub expected_score: u32,
    /// Accuracy percentage from the game's move table.
    pub accuracy: u8,
    /// Maximum base PP from the game's move table (for conserving low-PP moves).
    pub max_pp: u8,
    /// True when the move takes a charge or recharge turn (two turns total).
    pub two_turn: bool,
}

/// In Gen 1 and Gen 2, Fire, Water, Grass, Electric, Psychic, Ice, Dragon,
/// and Dark (type ids 20..=27) are Special; Normal, Fighting, Flying, Poison,
/// Ground, Rock, Bug, Ghost, and Steel (0..=9) are Physical.
pub fn is_special_type(kind: u8) -> bool {
    matches!(kind, 20..=27)
}

/// Look up a move id by its display name (normalizing spaces and underscores,
/// case-insensitively). Returns `None` when the name is unknown or ambiguous.
pub fn find_move_id(game: Game, name: &str) -> Option<u8> {
    let normalize = |raw: &str| {
        raw.trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect::<String>()
    };
    let needle = normalize(name);
    if needle.is_empty() {
        return None;
    }
    let table: &[Option<tables::MoveRow>] = match game {
        Game::Yellow | Game::Blue | Game::Red => &tables::MOVES,
        Game::Crystal => &battle_tables::CRYSTAL_MOVES,
        Game::LeafGreen | Game::Emerald => &[],
    };
    let mut found = None;
    for (index, row) in table.iter().enumerate() {
        if let Some((move_name, ..)) = row
            && normalize(move_name) == needle
        {
            if found.is_some() {
                return None;
            }
            found = u8::try_from(index).ok();
        }
    }
    found
}

/// Relative value of keeping `id` on `learner` when deciding whether to learn
/// a newly offered level-up move. Uses the learner's own types and Physical
/// vs Special offensive stat, STAB, accuracy, multi-hit, and two-turn cost.
/// Accuracy-drop moves keep a small positive floor above plain stat-drop moves.
pub fn move_keep_score(game: Game, id: u8, learner: &crate::observation::Pokemon) -> u32 {
    let Some(data) = move_data(game, id) else {
        return 0;
    };
    if UNHELPFUL.contains(&data.effect) || data.effect == "EFFECT_SNORE" {
        return 0;
    }
    if matches!(
        data.effect,
        "ACCURACY_DOWN1_EFFECT" | "EFFECT_ACCURACY_DOWN"
    ) {
        return 500;
    }
    let power = match data.name {
        "SEISMIC_TOSS" | "NIGHT_SHADE" => u64::from(learner.level).max(1),
        "SONICBOOM" => 20,
        "DRAGON_RAGE" => 40,
        _ if data.power == 0 => return 0,
        _ if (game == Game::Crystal && data.power == 1)
            || matches!(
                data.effect,
                "SPECIAL_DAMAGE_EFFECT"
                    | "EFFECT_STATIC_DAMAGE"
                    | "EFFECT_LEVEL_DAMAGE"
                    | "EFFECT_PSYWAVE"
            ) =>
        {
            40
        }
        _ => u64::from(data.power),
    };
    let hits = match data.effect {
        "EFFECT_DOUBLE_HIT"
        | "ATTACK_TWICE_EFFECT"
        | "EFFECT_POISON_MULTI_HIT"
        | "TWINEEDLE_EFFECT" => 2u64,
        "EFFECT_MULTI_HIT" | "TWO_TO_FIVE_ATTACKS_EFFECT" => 3u64,
        _ => 1u64,
    };
    let two_turn = matches!(
        data.effect,
        "EFFECT_RAZOR_WIND"
            | "EFFECT_SOLARBEAM"
            | "EFFECT_SKULL_BASH"
            | "EFFECT_SKY_ATTACK"
            | "EFFECT_HYPER_BEAM"
            | "CHARGE_EFFECT"
            | "HYPER_BEAM_EFFECT"
            | "EFFECT_FLY"
    );
    let attacker_types = species_types(game, learner.species_index);
    let stab = if attacker_types.is_some_and(|types| types.contains(&data.kind)) {
        15u64
    } else {
        10u64
    };
    let best_stat = u64::from(learner.stats.attack.max(learner.stats.special)).max(1);
    let own_stat = if is_special_type(data.kind) {
        u64::from(learner.stats.special).max(1)
    } else {
        u64::from(learner.stats.attack).max(1)
    };
    let score = power * hits * u64::from(data.accuracy) * stab * own_stat
        / (best_stat * if two_turn { 20 } else { 10 });
    score.min(u64::from(u32::MAX)) as u32
}

/// True for non-damaging moves that lower the opponent's accuracy stage
/// (Smokescreen, Sand-Attack, Flash, Kinesis).
pub fn is_accuracy_drop_move(game: Game, id: u8) -> bool {
    move_data(game, id).is_some_and(|data| {
        matches!(
            data.effect,
            "ACCURACY_DOWN1_EFFECT" | "EFFECT_ACCURACY_DOWN"
        )
    })
}

fn type_multipliers(game: Game, kind: u8, defender: [u8; 2]) -> (u32, Option<u32>) {
    let chart: &[(u8, u8, u8)] = match game {
        Game::Yellow | Game::Blue | Game::Red => &tables::TYPE_MATCHUPS,
        Game::Crystal => &battle_tables::CRYSTAL_TYPE_MATCHUPS,
        Game::LeafGreen | Game::Emerald => &[],
    };
    let one = |target: u8| {
        chart
            .iter()
            .find(|(attacker, defending, _)| *attacker == kind && *defending == target)
            .map_or(10, |(_, _, multiplier)| u32::from(*multiplier))
    };
    let first = one(defender[0]);
    if defender[1] == defender[0] {
        (first, None)
    } else {
        (first, Some(one(defender[1])))
    }
}

/// Estimate damage for a move using Gen 1/2 attacker level, Physical vs
/// Special stats (falling back to `special` when `special_defense` is absent
/// in Gen 1), STAB, sequential type effectiveness, and accuracy.
/// Returns None for status, immune, or unhelpful moves.
pub fn estimate_move(
    game: Game,
    id: u8,
    attacker: &crate::observation::Pokemon,
    defender: &crate::observation::Pokemon,
) -> Option<MoveEstimate> {
    let data = move_data(game, id)?;
    if UNHELPFUL.contains(&data.effect) || data.effect == "EFFECT_SNORE" {
        return None;
    }
    let attacker_types = species_types(game, attacker.species_index)?;
    let defender_types = species_types(game, defender.species_index)?;
    let (m0, m1) = type_multipliers(game, data.kind, defender_types);
    if m0 == 0 || m1 == Some(0) {
        return None;
    }
    let fixed_damage = match data.name {
        "SEISMIC_TOSS" | "NIGHT_SHADE" => Some(u32::from(attacker.level).max(1)),
        "SONICBOOM" => Some(20),
        "DRAGON_RAGE" => Some(40),
        "SUPER_FANG" => Some((u32::from(defender.hp) / 2).max(1)),
        _ => None,
    };
    if let Some(damage) = fixed_damage {
        return Some(MoveEstimate {
            min_damage: damage,
            average_damage: damage,
            expected_score: damage.saturating_mul(u32::from(data.accuracy)),
            accuracy: data.accuracy,
            max_pp: data.pp,
            two_turn: false,
        });
    }
    if data.power == 0 {
        return None;
    }
    let variable = matches!(
        data.effect,
        "SPECIAL_DAMAGE_EFFECT" | "EFFECT_STATIC_DAMAGE" | "EFFECT_LEVEL_DAMAGE" | "EFFECT_PSYWAVE"
    ) || (game == Game::Crystal && data.power == 1);
    let power = if variable { 40 } else { u64::from(data.power) };
    let (atk, def) = if is_special_type(data.kind) {
        (
            u64::from(attacker.stats.special).max(1),
            u64::from(
                defender
                    .stats
                    .special_defense
                    .unwrap_or(defender.stats.special),
            )
            .max(1),
        )
    } else {
        (
            u64::from(attacker.stats.attack).max(1),
            u64::from(defender.stats.defense).max(1),
        )
    };
    let level_factor = 2 * u64::from(attacker.level) / 5 + 2;
    let base = (level_factor * power * atk / def / 50).min(997) + 2;
    let stab = attacker_types.contains(&data.kind);
    let mut single_max = if stab { base + base / 2 } else { base };
    single_max = single_max * u64::from(m0) / 10;
    if let Some(m) = m1 {
        single_max = single_max * u64::from(m) / 10;
    }
    single_max = single_max.max(1);
    let single_min = (single_max * 217 / 255).max(1);
    let single_avg = (single_max * 236 / 255).max(1);

    let base_x100 = (level_factor * power * atk * 100 / def / 50).min(997 * 100) + 200;
    let mut single_x100 = if stab {
        base_x100 + base_x100 / 2
    } else {
        base_x100
    };
    single_x100 = single_x100 * u64::from(m0) / 10;
    if let Some(m) = m1 {
        single_x100 = single_x100 * u64::from(m) / 10;
    }
    single_x100 = (single_x100 * 236 / 255).max(100);

    let (min_hits, avg_hits) = match data.effect {
        "EFFECT_DOUBLE_HIT"
        | "ATTACK_TWICE_EFFECT"
        | "EFFECT_POISON_MULTI_HIT"
        | "TWINEEDLE_EFFECT" => (2, 2),
        "EFFECT_MULTI_HIT" | "TWO_TO_FIVE_ATTACKS_EFFECT" => (2, 3),
        _ => (1, 1),
    };
    let charges_turn_one = matches!(
        data.effect,
        "EFFECT_RAZOR_WIND"
            | "EFFECT_SOLARBEAM"
            | "EFFECT_SKULL_BASH"
            | "EFFECT_SKY_ATTACK"
            | "CHARGE_EFFECT"
            | "EFFECT_FLY"
    );
    let recharges = matches!(data.effect, "EFFECT_HYPER_BEAM" | "HYPER_BEAM_EFFECT");
    let two_turn = charges_turn_one || recharges;
    let expected =
        single_x100 * avg_hits * u64::from(data.accuracy) / 100 / if two_turn { 2 } else { 1 };
    let clamp = |value: u64| value.min(u64::from(u32::MAX)) as u32;
    Some(MoveEstimate {
        min_damage: if charges_turn_one {
            0
        } else {
            clamp(single_min * min_hits)
        },
        average_damage: if charges_turn_one {
            0
        } else {
            clamp(single_avg * avg_hits)
        },
        expected_score: clamp(expected),
        accuracy: data.accuracy,
        max_pp: data.pp,
        two_turn,
    })
}

/// Expected-damage preference for choosing a move, in arbitrary units:
/// power times accuracy, 1.5x for a type the attacker shares, times type
/// effectiveness. Status moves, self-destructing moves, one-hit KO moves,
/// and moves that only answer another move score 0. A move whose damage
/// the table does not give (fixed damage, or Crystal's power of 1 for a
/// value worked out in battle) counts as power 40.
pub fn move_score(game: Game, id: u8, attacker: [u8; 2], defender: [u8; 2]) -> u32 {
    let Some(data) = move_data(game, id) else {
        return 0;
    };
    if data.power == 0 || UNHELPFUL.contains(&data.effect) || data.effect == "EFFECT_SNORE" {
        return 0;
    }
    let fixed = matches!(
        data.effect,
        "SPECIAL_DAMAGE_EFFECT" | "EFFECT_STATIC_DAMAGE" | "EFFECT_LEVEL_DAMAGE"
    );
    // Yellow's table keeps its own power for such moves, as before.
    let worked_out = game == Game::Crystal && data.power == 1;
    let power = if fixed || worked_out {
        40
    } else {
        u32::from(data.power)
    };
    let stab = if attacker.contains(&data.kind) {
        15
    } else {
        10
    };
    power * u32::from(data.accuracy) * stab * effectiveness(game, data.kind, defender) / 100
}

/// What to tell a player whose Gen 1 save was probably made by another
/// version. All three lay their saves out alike, so such a save reads as
/// valid. The one sound sign is the starter the save recorded: Yellow gives
/// only Pikachu, Red and Blue never do. None before the starter is chosen,
/// and Red and Blue cannot be told apart.
pub fn other_version(game: Game, sram: &[u8]) -> Option<&'static str> {
    const PLAYER_STARTER: usize = 0x29c3;
    const PIKACHU: u8 = 0x54;
    const KANTO: [u8; 3] = [0xb0, 0xb1, 0x99];
    match (game, sram.get(PLAYER_STARTER)?) {
        (Game::Yellow, starter) if KANTO.contains(starter) => Some(
            "This save looks like one from Red or Blue: its first Pokemon was not Pikachu. Yellow may not play it as it was. Check that the ROM and the save belong together.",
        ),
        (Game::Red | Game::Blue, &PIKACHU) => Some(
            "This save looks like one from Yellow: its first Pokemon was Pikachu. Red and Blue may not play it as it was. Check that the ROM and the save belong together.",
        ),
        _ => None,
    }
}

/// Construct a valid 32 KiB Yellow save with one party Pokemon for tests and validation.
#[doc(hidden)]
pub fn make_valid_yellow_save() -> Vec<u8> {
    let mut save = vec![0u8; SAVE_SIZE];
    save[0x2f2c] = 1;
    save[0x2f2d] = 0x54;
    save[0x2f2e] = 0xff;
    let record = 0x2f34;
    save[record] = 0x54;
    save[record + 1] = 0;
    save[record + 2] = 20;
    save[record + 33] = 5;
    save[record + 34] = 0;
    save[record + 35] = 20;
    let checksum = !save[0x2598..0x3523]
        .iter()
        .fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    save[0x3523] = checksum;
    save
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Stands in for a Crystal ROM in unit tests of the session store. Not
    /// game data, and not accepted outside this crate's unit tests.
    pub(crate) const SYNTHETIC_CRYSTAL: &[u8] = b"synthetic stand-in, not a ROM";

    #[test]
    fn a_save_of_another_gen_1_version_is_told_by_its_starter() {
        let with = |starter| {
            let mut save = make_valid_yellow_save();
            save[0x29c3] = starter;
            save
        };
        for starter in [0xb0, 0xb1, 0x99] {
            assert!(other_version(Game::Yellow, &with(starter)).is_some());
            assert_eq!(other_version(Game::Red, &with(starter)), None);
            assert_eq!(other_version(Game::Blue, &with(starter)), None);
        }
        assert_eq!(other_version(Game::Yellow, &with(0x54)), None);
        assert!(other_version(Game::Red, &with(0x54)).is_some());
        assert!(other_version(Game::Blue, &with(0x54)).is_some());
        // No starter yet, another byte, and another generation say nothing.
        for game in [Game::Yellow, Game::Red, Game::Crystal] {
            assert_eq!(other_version(game, &with(0)), None);
            assert_eq!(other_version(game, &with(0x24)), None);
        }
        assert_eq!(other_version(Game::Crystal, &with(0x54)), None);
        assert_eq!(other_version(Game::Yellow, &[]), None);
    }

    #[test]
    fn synthetic_valid_yellow_save_passes_inspection() {
        let save = make_valid_yellow_save();
        let summary = Game::Yellow.inspect_save(&save).unwrap();
        assert_eq!(summary.party.len(), 1);
        assert_eq!(summary.party[0].species_index, 0x54);
        assert_eq!(summary.party[0].level, 5);
    }

    #[test]
    fn experience_curves_match_the_games_tables() {
        // Known values: medium fast 1,000 at Lv 10; medium slow 135 at Lv 5
        // and 560 at Lv 10; fast 800 at Lv 10; slow 1,250 at Lv 10.
        assert_eq!(level_experience(0, 10), Some(1000));
        assert_eq!(level_experience(3, 5), Some(135));
        assert_eq!(level_experience(3, 10), Some(560));
        assert_eq!(level_experience(4, 10), Some(800));
        assert_eq!(level_experience(5, 10), Some(1250));
        assert_eq!(level_experience(3, 1), Some(0));
        assert_eq!(level_experience(9, 10), None);
        // Pikachu (index 0x54) grows medium fast: Lv 9 at 729, Lv 10 at 1,000.
        assert_eq!(yellow_level_progress(0x54, 9, 729), Some(0.0));
        let halfway = yellow_level_progress(0x54, 9, 729 + 271 / 2).unwrap();
        assert!((halfway - 0.5).abs() < 0.01, "{halfway}");
        assert_eq!(yellow_level_progress(0x54, 9, 5000), Some(1.0));
        assert_eq!(yellow_level_progress(0, 9, 729), None);
    }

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
    /// The game can save before Oak or the rival scene gives a Pokemon.
    #[test]
    fn a_gen1_save_from_before_the_first_pokemon_is_valid() {
        let mut save = synthetic_save();
        save[0x2f2c] = 0;
        save[0x2f2d] = 0xff;
        checksum(&mut save);
        assert!(inspect_yellow_save(&save).unwrap().party.is_empty());
        // The empty list still needs its terminator, and blank memory of
        // either kind is not a save.
        save[0x2f2d] = 0;
        checksum(&mut save);
        assert!(inspect_yellow_save(&save).is_err());
        assert!(inspect_yellow_save(&vec![0; SAVE_SIZE]).is_err());
        assert!(inspect_yellow_save(&vec![0xff; SAVE_SIZE]).is_err());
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
    fn gen1_stats_follow_calcstat_and_bound_stored_values() {
        // A received level 5 Pikachu has no stat experience.
        assert_eq!(gen1_stat(35, 4, 0, 5, true), 18);
        assert_eq!(gen1_stat(35, 5, 0, 5, true), 19);
        assert_eq!(gen1_stat(35, 15, 0, 5, true), 20);
        assert_eq!(gen1_stat(90, 10, 0, 5, false), 15);
        // Stat experience uses ceil(sqrt(x)) capped at 255, then divides by 4.
        assert_eq!(gen1_stat(100, 15, 65535, 100, false), 298);
        // Chansey (base HP 250) reaches the well-known maximum of 703 HP.
        assert_eq!(gen1_stat(250, 15, 65535, 100, true), 703);
        let dvs = Dvs::from_packed([0xf3, 0x0b]);
        let stored = [
            gen1_stat(35, dvs.hp, 0, 5, true),
            gen1_stat(55, 15, 0, 5, false),
            gen1_stat(30, 3, 0, 5, false),
            gen1_stat(90, 0, 0, 5, false),
            gen1_stat(50, 11, 0, 5, false),
        ];
        assert_eq!(
            gen1_stats_consistent(0x54, 5, &dvs, [0; 5], stored),
            Some(true)
        );
        let mut wrong = stored;
        wrong[3] += 3;
        assert_eq!(
            gen1_stats_consistent(0x54, 5, &dvs, [0; 5], wrong),
            Some(false)
        );
        assert_eq!(gen1_stats_consistent(0x1f, 5, &dvs, [0; 5], stored), None);
    }

    #[test]
    fn move_scores_follow_type_matchups_and_skip_unhelpful_moves() {
        const THUNDERSHOCK: u8 = 84;
        const TACKLE: u8 = 33;
        const GROWL: u8 = 45;
        let species_types = |species| species_types(Game::Yellow, species);
        let move_data = |id| move_data(Game::Yellow, id);
        let move_score = |id, attacker, defender| move_score(Game::Yellow, id, attacker, defender);
        let pikachu = species_types(0x54).unwrap();
        let eevee = species_types(0x66).unwrap();
        let geodude = species_types(0xa9).unwrap();
        let pidgey = species_types(0x24).unwrap();
        assert_eq!(move_data(THUNDERSHOCK).unwrap().name, "THUNDERSHOCK");
        assert_eq!(
            effectiveness(Game::Yellow, move_data(THUNDERSHOCK).unwrap().kind, eevee),
            10
        );
        // Electric has no effect on Ground; Geodude is Rock and Ground.
        assert_eq!(move_score(THUNDERSHOCK, pikachu, geodude), 0);
        // Electric is super effective on Flying Pidgey, with same-type bonus.
        assert!(move_score(THUNDERSHOCK, pikachu, pidgey) > move_score(TACKLE, pikachu, pidgey));
        assert_eq!(move_score(GROWL, pikachu, eevee), 0);
        // Counter has power 1 in Yellow's table and scores as that, far
        // below Tackle.
        const COUNTER: u8 = 68;
        assert_eq!(move_data(COUNTER).unwrap().power, 1);
        assert!(move_score(COUNTER, pikachu, eevee) * 10 < move_score(TACKLE, pikachu, eevee));
        assert!(move_score(TACKLE, pikachu, geodude) > 0);
        // Dream Eater needs a sleeping opponent, in both generations.
        const DREAM_EATER: u8 = 138;
        for game in [Game::Red, Game::Blue, Game::Yellow, Game::Crystal] {
            assert_eq!(
                super::move_data(game, DREAM_EATER).unwrap().name,
                "DREAM_EATER"
            );
            assert_eq!(super::move_score(game, DREAM_EATER, [24, 24], [0, 0]), 0);
        }
    }

    #[test]
    fn crystal_moves_are_scored_with_crystal_species_and_types() {
        const TACKLE: u8 = 33;
        const EMBER: u8 = 52;
        const LEER: u8 = 43;
        const CUT: u8 = 15;
        const HEADBUTT: u8 = 29;
        const BITE: u8 = 44;
        const FURY_CUTTER: u8 = 210;
        const NIGHT_SHADE: u8 = 101;
        let types = |species| species_types(Game::Crystal, species).unwrap();
        let score = |id, attacker, defender| move_score(Game::Crystal, id, attacker, defender);
        // Species are Pokedex numbers: Quilava 156, Gastly 92, Croconaw
        // 159, Scyther 123, Magnemite 81, Rattata 19.
        let (quilava, gastly, croconaw) = (types(156), types(92), types(159));
        assert_eq!(quilava, [20, 20]);
        assert_eq!(gastly, [8, 3]);
        assert_eq!(move_data(Game::Crystal, CUT).unwrap().name, "CUT");
        assert_eq!(move_data(Game::Crystal, HEADBUTT).unwrap().name, "HEADBUTT");
        assert_eq!(move_data(Game::Crystal, FURY_CUTTER).unwrap().kind, 7);
        // Normal moves do nothing to a Ghost. Ember does.
        assert_eq!(score(TACKLE, quilava, gastly), 0);
        assert!(score(EMBER, quilava, gastly) > 0);
        assert_eq!(score(LEER, quilava, gastly), 0);
        // Water resists Fire, so Tackle is the better move on Croconaw.
        assert!(score(TACKLE, quilava, croconaw) > score(EMBER, quilava, croconaw));
        // Fire is doubled on Bug and Flying Scyther is hit normally by it.
        assert!(score(EMBER, quilava, types(123)) > score(TACKLE, quilava, types(123)));
        // Bite is Dark in this game and Steel resists Normal.
        assert_eq!(move_data(Game::Crystal, BITE).unwrap().kind, 27);
        assert_eq!(effectiveness(Game::Crystal, 0, types(81)), 5);
        // A level-damage move still cannot touch a Normal type.
        assert_eq!(score(NIGHT_SHADE, gastly, types(19)), 0);
        assert!(score(NIGHT_SHADE, gastly, quilava) > 0);
        // The same number is another species in Yellow's own order.
        assert_ne!(species_types(Game::Yellow, 92), Some(gastly));
    }

    #[test]
    fn estimate_move_uses_gen12_split_stats_and_special_cases() {
        use crate::observation::{Moves, Pokemon, Stats};
        let mon = |species_index, level, hp, stats| Pokemon {
            species_index,
            species: None,
            nickname: None,
            level,
            hp,
            max_hp: hp.max(1),
            status: 0,
            dvs: Dvs::from_packed([0x88, 0x88]),
            moves: Moves {
                ids: [0; 4],
                pp: [0; 4],
            },
            stats,
            experience: None,
            shiny: None,
            held_item: None,
            egg: false,
        };
        // Physical vs Special type classification.
        for kind in 0..=9 {
            assert!(!is_special_type(kind), "type {kind} should be physical");
        }
        for kind in 20..=27 {
            assert!(is_special_type(kind), "type {kind} should be special");
        }
        // Quilava (156, Lv 22) vs Croconaw (159, Lv 20) from the Azalea rival fight:
        // Ember beats Tackle once Attack/Defense vs SpAtk/SpDef are used, even
        // though the legacy type-only score rates Tackle higher.
        const TACKLE: u8 = 33;
        const EMBER: u8 = 52;
        const SMOKESCREEN: u8 = 108;
        const SAND_ATTACK: u8 = 28;
        let quilava = mon(
            156,
            22,
            56,
            Stats {
                attack: 36,
                defense: 34,
                speed: 44,
                special: 43,
                special_defense: Some(36),
            },
        );
        let croconaw = mon(
            159,
            20,
            54,
            Stats {
                attack: 40,
                defense: 40,
                speed: 31,
                special: 32,
                special_defense: Some(33),
            },
        );
        assert!(
            move_score(Game::Crystal, TACKLE, [20, 20], [21, 21])
                > move_score(Game::Crystal, EMBER, [20, 20], [21, 21])
        );
        let tackle = estimate_move(Game::Crystal, TACKLE, &quilava, &croconaw).unwrap();
        let ember = estimate_move(Game::Crystal, EMBER, &quilava, &croconaw).unwrap();
        assert!(
            ember.expected_score > tackle.expected_score,
            "ember {ember:?} should beat tackle {tackle:?}"
        );
        assert_eq!(
            estimate_move(Game::Crystal, SMOKESCREEN, &quilava, &croconaw),
            None
        );
        assert!(is_accuracy_drop_move(Game::Crystal, SMOKESCREEN));
        assert!(is_accuracy_drop_move(Game::Crystal, SAND_ATTACK));
        assert!(!is_accuracy_drop_move(Game::Crystal, TACKLE));
        assert!(is_accuracy_drop_move(Game::Yellow, SMOKESCREEN));

        // Gen 1 fallback uses `special` when `special_defense` is None.
        let pikachu = mon(
            0x54,
            15,
            35,
            Stats {
                attack: 25,
                defense: 20,
                speed: 35,
                special: 28,
                special_defense: None,
            },
        );
        let soft_special = mon(
            0x66,
            15,
            40,
            Stats {
                attack: 25,
                defense: 50,
                speed: 20,
                special: 15,
                special_defense: None,
            },
        );
        let thundershock = estimate_move(Game::Yellow, 84, &pikachu, &soft_special).unwrap();
        let slam_like = estimate_move(Game::Yellow, 33, &pikachu, &soft_special).unwrap();
        assert!(thundershock.expected_score > slam_like.expected_score);

        // Sequential 0.25x resistance: Razor Leaf (Grass) vs Scyther (Bug/Flying).
        const RAZOR_LEAF: u8 = 75;
        let bayleef = mon(
            153,
            18,
            50,
            Stats {
                attack: 30,
                defense: 36,
                speed: 29,
                special: 30,
                special_defense: Some(36),
            },
        );
        let scyther = mon(
            123,
            16,
            47,
            Stats {
                attack: 42,
                defense: 33,
                speed: 41,
                special: 25,
                special_defense: Some(33),
            },
        );
        let razor = estimate_move(Game::Crystal, RAZOR_LEAF, &bayleef, &scyther).unwrap();
        let bayleef_tackle = estimate_move(Game::Crystal, TACKLE, &bayleef, &scyther).unwrap();
        assert!(bayleef_tackle.expected_score > razor.expected_score);

        // Fixed damage moves work in both generations and still respect immunity.
        const NIGHT_SHADE: u8 = 101;
        const SONICBOOM: u8 = 49;
        const DRAGON_RAGE: u8 = 82;
        const SUPER_FANG: u8 = 162;
        assert_eq!(
            estimate_move(
                Game::Crystal,
                NIGHT_SHADE,
                &quilava,
                &mon(19, 10, 25, croconaw.stats)
            ),
            None
        );
        assert_eq!(
            estimate_move(Game::Crystal, NIGHT_SHADE, &quilava, &croconaw)
                .unwrap()
                .min_damage,
            22
        );
        assert_eq!(
            estimate_move(Game::Yellow, NIGHT_SHADE, &pikachu, &soft_special),
            None
        );
        assert_eq!(
            estimate_move(
                Game::Yellow,
                NIGHT_SHADE,
                &pikachu,
                &mon(0x54, 10, 30, pikachu.stats)
            )
            .unwrap()
            .min_damage,
            15
        );
        assert_eq!(
            estimate_move(Game::Crystal, SONICBOOM, &quilava, &croconaw)
                .unwrap()
                .min_damage,
            20
        );
        assert_eq!(
            estimate_move(Game::Crystal, DRAGON_RAGE, &quilava, &croconaw)
                .unwrap()
                .min_damage,
            40
        );
        assert_eq!(
            estimate_move(Game::Crystal, SUPER_FANG, &quilava, &croconaw)
                .unwrap()
                .min_damage,
            27
        );

        // Multi-hit and two-turn charge moves.
        const DOUBLE_KICK: u8 = 24;
        const SOLARBEAM: u8 = 76;
        let single_kick = estimate_move(Game::Crystal, 64, &quilava, &croconaw).unwrap();
        let double_kick = estimate_move(Game::Crystal, DOUBLE_KICK, &quilava, &croconaw).unwrap();
        assert!(double_kick.average_damage > single_kick.average_damage);
        let solar = estimate_move(Game::Crystal, SOLARBEAM, &bayleef, &croconaw).unwrap();
        assert!(solar.two_turn);
        assert_eq!(solar.min_damage, 0);
        assert_eq!(solar.average_damage, 0);

        // Move name lookup and learner move value scoring (#163).
        assert_eq!(find_move_id(Game::Crystal, "FLAME WHEEL"), Some(172));
        assert_eq!(find_move_id(Game::Crystal, "flame_wheel"), Some(172));
        assert_eq!(find_move_id(Game::Crystal, "NOT_A_MOVE"), None);
        assert_eq!(find_move_id(Game::Crystal, ""), None);
        let leer_val = move_keep_score(Game::Crystal, 43, &quilava);
        let smoke_val = move_keep_score(Game::Crystal, SMOKESCREEN, &quilava);
        let tackle_val = move_keep_score(Game::Crystal, TACKLE, &quilava);
        let ember_val = move_keep_score(Game::Crystal, EMBER, &quilava);
        let flame_wheel_val = move_keep_score(Game::Crystal, 172, &quilava);
        assert!(leer_val < smoke_val);
        assert!(smoke_val < tackle_val);
        assert!(tackle_val < ember_val);
        assert!(ember_val < flame_wheel_val);
    }

    #[test]
    fn crystal_saves_need_check_values_checksum_and_party_structure() {
        let mut save = vec![0u8; SAVE_SIZE];
        let at = |address: usize| bank1(address);
        save[at(0xa008)] = 99;
        save[at(0xad0f)] = 127;
        let party = at(0xa865);
        save[party] = 1;
        save[party + 1] = 152; // Chikorita
        save[party + 2] = 0xff;
        let record = party + 8;
        save[record] = 152;
        save[record + 21] = 0xaa; // Attack 10, Defense 10
        save[record + 22] = 0xaa; // Speed 10, Special 10
        save[record + 31] = 5;
        save[record + 34..record + 36].copy_from_slice(&21u16.to_be_bytes());
        save[record + 36..record + 38].copy_from_slice(&21u16.to_be_bytes());
        let fix = |save: &mut Vec<u8>| {
            let sum = save[at(0xa009)..at(0xab83)]
                .iter()
                .fold(0u16, |sum, byte| sum.wrapping_add(u16::from(*byte)));
            save[at(0xad0d)..at(0xad0d) + 2].copy_from_slice(&sum.to_le_bytes());
        };
        fix(&mut save);
        let summary = inspect_crystal_save(&save).unwrap();
        assert_eq!(summary.party[0].shiny, Some(true));
        save[record + 21] = 0x9a; // Attack 9 has bit 1 clear
        fix(&mut save);
        assert_eq!(
            inspect_crystal_save(&save).unwrap().party[0].shiny,
            Some(false)
        );
        // An egg is listed as 0xfd over the species that will hatch, with
        // no HP yet. The save is valid and the member is marked as an egg.
        save[party + 1] = CRYSTAL_EGG;
        save[record + 34..record + 36].copy_from_slice(&0u16.to_be_bytes());
        fix(&mut save);
        let summary = inspect_crystal_save(&save).unwrap();
        assert!(summary.party[0].egg);
        assert_eq!(summary.party[0].species_index, 152);
        // Any other listed species that differs from the record is refused.
        save[party + 1] = 153;
        fix(&mut save);
        assert!(inspect_crystal_save(&save).is_err());
        save[party + 1] = 152;
        fix(&mut save);
        assert!(!inspect_crystal_save(&save).unwrap().party[0].egg);
        save[record + 30] ^= 1; // game data changed without updating the checksum
        assert!(inspect_crystal_save(&save).is_err());
        fix(&mut save);
        save[at(0xa008)] = 0;
        assert!(inspect_crystal_save(&save).is_err());
        assert!(Game::Yellow.inspect_save(&save).is_err());
        assert_eq!(
            cartridge_sram(&vec![0; SAVE_SIZE + RTC_FOOTER_SIZE])
                .unwrap()
                .len(),
            SAVE_SIZE
        );
        assert_eq!(
            cartridge_sram(&vec![0; MAX_IMPORTED_SAVE]).unwrap().len(),
            MAX_SAVE_SIZE
        );
        assert!(cartridge_sram(&vec![0; MAX_SAVE_SIZE + RTC_FOOTER_SIZE]).is_err());
        assert!(cartridge_sram(&[0; 100]).is_err());
        assert_eq!(Game::from_id("crystal-en-1.1"), Some(Game::Crystal));
        assert!(Game::identify(&[0; 16]).is_err());
    }

    #[test]
    fn the_crystal_label_names_where_the_road_ends() {
        let entry = |game: Game, name: &str| {
            let found = game.capabilities().into_iter().find(|e| e.name == name);
            found.unwrap()
        };
        let road = entry(Game::Crystal, "co-play");
        // `reach` and the agent tools take exactly these stops, so a longer
        // road fails here until the label says so too.
        let (_, last) = CRYSTAL_STOPS[CRYSTAL_STOPS.len() - 1];
        assert!(road.available && !road.window);
        assert!(road.note.contains(last), "{}", road.note);
        // The window searches for Crystal's starter and hunts nothing else.
        let shiny = entry(Game::Crystal, "shiny hunt");
        assert!(shiny.window);
        let (window, command) = shiny.note.split_once("On the command line only:").unwrap();
        assert!(window.contains("starter") && !window.contains("wild"));
        assert!(command.contains("Odd Egg") && command.contains("wild grass"));
        for name in ["starter search", "shiny hunt"] {
            let found = entry(Game::LeafGreen, name);
            assert!(found.available && !found.window);
            assert!(!entry(Game::Emerald, name).available);
        }
        for game in Game::ALL {
            for entry in game.capabilities() {
                assert!(entry.available || !entry.window);
                let command = entry.note.starts_with("On the command line");
                assert_eq!(command, entry.available && !entry.window, "{}", entry.note);
            }
        }
    }

    #[test]
    fn a_familiar_header_does_not_identify_a_rom() {
        let mut rom = vec![0; ROM_SIZE];
        rom[0x134..0x13b].copy_from_slice(b"POKEMON");
        assert!(verify_yellow(&rom).is_err());
    }
}
