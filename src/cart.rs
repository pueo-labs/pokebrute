//! Client for the Epilogue GB Operator cartridge reader.
//!
//! The reader enumerates as a CDC-ACM serial device (USB 16d0:123d). This
//! module owns the command packets, the replies, and what they mean; the
//! serial port itself is a [`Transport`] supplied by the caller, so the
//! protocol is tested here against a scripted reader.
//!
//! Read commands are the [`Read`] values. The one write is
//! [`Operator::write_save`], which replaces battery-backed save memory only
//! after it confirms the cartridge still holds the save the caller backed
//! up, and which reads the result back. The reader also accepts commands
//! that write a cartridge's clock or flash and that change the device
//! itself; none of them can be built with this module.
//!
//! The layout comes from a static reading of Epilogue Playback 1.10.0.
//! Every command is 64 bytes: opcode, flag, two little-endian u32
//! parameters, zero padding, and a CRC-32/MPEG-2 of bytes 0..60 stored
//! little-endian at 60..64. Firmware 9.5.1 and later reply with 512-byte
//! packets: a ready packet, the data, then a done packet (the streaming
//! protocol). Older firmware replies with a 64-byte zero header and then the
//! data, with no done packet (the legacy protocol); that form was measured
//! on a reader with firmware 9.3.0, whose save read matched a Playback
//! backup byte for byte.

use crate::Result;
use std::time::Duration;

/// USB vendor and product id of a GB Operator on firmware with the
/// streaming protocol.
pub const VENDOR_ID: u16 = 0x16d0;
pub const PRODUCT_ID: u16 = 0x123d;

pub const COMMAND_LEN: usize = 64;
pub const PACKET_LEN: usize = 512;

/// The reader inserts this sequence into data when the cartridge contact is
/// unstable; such data is not cartridge contents.
const UNSTABLE: [u8; 8] = [0x55, 0xde, 0xc0, 0xde, 0xdb, 0xa1, 0x1a, 0xd5];

const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const DATA_TIMEOUT: Duration = Duration::from_secs(2);
const DONE_TIMEOUT: Duration = Duration::from_secs(30);

/// The serial line to the reader. `read` returns at most `len` bytes and
/// fewer only when `timeout` passed first.
pub trait Transport {
    fn write(&mut self, bytes: &[u8], timeout: Duration) -> Result<()>;
    fn read(&mut self, len: usize, timeout: Duration) -> Result<Vec<u8>>;
    /// Drop bytes written but not yet sent, so a failed save write stops
    /// sending at once. A transport without a queue has nothing to drop.
    fn discard_output(&mut self) {}
}

/// Largest ROM and save the reader can hold: 32 MiB GBA ROMs and 128 KiB
/// flash saves. A signature that reports more is misread, as a cartridge
/// with poor contact did (twice its real ROM size).
const MAX_ROM: u32 = 32 * 1024 * 1024;
const MAX_SAVE: u32 = 128 * 1024;

/// Commands this client may send. Writes and device commands are absent
/// on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// Device firmware and the inserted cartridge.
    Signature,
    /// The whole ROM.
    Game { rom_size: u32, save_size: u32 },
    /// Battery-backed save memory, on the given chip.
    Save {
        rom_size: u32,
        save_size: u32,
        chip: SaveChip,
    },
    /// The MBC3 real-time clock.
    Clock,
}

/// The kind of save memory, with the flag Playback sends for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveChip {
    Eeprom,
    Sram,
    Flash,
}

impl SaveChip {
    fn flag(self) -> u8 {
        match self {
            SaveChip::Eeprom => 1,
            SaveChip::Sram => 2,
            SaveChip::Flash => 3,
        }
    }
}

/// The save chip a GBA game uses, from the save library name Nintendo's SDK
/// embeds in the ROM, with the save size that library implies (EEPROM size
/// is not in the name). The reader does not report the chip; Playback takes
/// it from its own database.
pub fn gba_save_chip(rom: &[u8]) -> Option<(SaveChip, Option<u32>, String)> {
    const TAGS: [(&[u8], SaveChip, Option<u32>); 5] = [
        (b"FLASH1M_V", SaveChip::Flash, Some(128 * 1024)),
        (b"FLASH512_V", SaveChip::Flash, Some(64 * 1024)),
        (b"FLASH_V", SaveChip::Flash, Some(64 * 1024)),
        (b"SRAM_V", SaveChip::Sram, Some(32 * 1024)),
        (b"EEPROM_V", SaveChip::Eeprom, None),
    ];
    for (tag, chip, size) in TAGS {
        if let Some(at) = rom.windows(tag.len()).position(|window| window == tag) {
            let end = (at + tag.len() + 3).min(rom.len());
            let name = String::from_utf8_lossy(&rom[at..end]).into_owned();
            return Some((chip, size, name));
        }
    }
    None
}

impl Read {
    fn opcode(self) -> u8 {
        match self {
            Read::Game { .. } => 0x00,
            Read::Save { .. } => 0x02,
            Read::Signature => 0x04,
            Read::Clock => 0x09,
        }
    }

    /// The 64-byte command packet.
    pub fn packet(self) -> [u8; COMMAND_LEN] {
        let (flag, p1, p2) = self.parameters();
        command_packet(self.opcode(), flag, p1, p2)
    }

    fn parameters(self) -> (u8, u32, u32) {
        match self {
            Read::Signature | Read::Clock => (0, 0, 0),
            Read::Game {
                rom_size,
                save_size,
            } => (0, rom_size, save_size),
            Read::Save {
                rom_size,
                save_size,
                chip,
            } => (chip.flag(), rom_size, save_size),
        }
    }
}

/// Opcode of the save write, the only write this module sends.
const WRITE_SAVE: u8 = 0x03;
/// A save write streams its data in slices of this size, without headers.
const WRITE_SLICE: usize = 64;

fn command_packet(opcode: u8, flag: u8, p1: u32, p2: u32) -> [u8; COMMAND_LEN] {
    let mut packet = [0u8; COMMAND_LEN];
    packet[0] = opcode;
    packet[1] = flag;
    packet[2..6].copy_from_slice(&p1.to_le_bytes());
    packet[6..10].copy_from_slice(&p2.to_le_bytes());
    let crc = crc32_mpeg2(&packet[..60]);
    packet[60..].copy_from_slice(&crc.to_le_bytes());
    packet
}

/// CRC-32/MPEG-2: polynomial 0x04C11DB7, initial 0xFFFFFFFF, no reflection,
/// no final XOR.
pub fn crc32_mpeg2(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04c1_1db7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// The cancel packet: "EPIABORT", its bitwise complement, and zeros. It
/// carries no CRC.
fn abort_packet() -> [u8; COMMAND_LEN] {
    let mut packet = [0u8; COMMAND_LEN];
    packet[..8].copy_from_slice(b"EPIABORT");
    for index in 0..8 {
        packet[8 + index] = !packet[index];
    }
    packet
}

fn is_status(packet: &[u8], kind: u8, opcode: u8) -> bool {
    packet.len() > 4
        && packet[..3] == [0xc0, 0xde, kind]
        && packet[3] == opcode
        && packet[4] == !opcode
}

/// What the reader says about itself and the inserted cartridge.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Signature {
    pub firmware: [u8; 3],
    pub core_firmware: [u8; 3],
    /// None when no cartridge is inserted.
    pub cartridge: Option<Cartridge>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Cartridge {
    /// "gb" for Game Boy and Game Boy Color, "gba", or "other".
    pub platform: &'static str,
    pub rom_size: u32,
    pub save_size: u32,
    pub nintendo_logo: bool,
    /// The reader's 7-byte key for this cartridge, as hex.
    pub key: String,
    /// Game Boy cartridges keep their save in SRAM. A GBA cartridge's chip is
    /// unknown until its ROM is read: see `gba_save_chip`.
    pub save_chip: Option<SaveChip>,
}

fn check_sizes(cartridge: &Option<Cartridge>) -> Result<()> {
    if let Some(cartridge) = cartridge
        && (cartridge.rom_size > MAX_ROM || cartridge.save_size > MAX_SAVE)
    {
        return Err(format!(
            "The reader reported a {} byte ROM and {} bytes of save, more than any cartridge it reads; reseat the cartridge and clean its contacts",
            cartridge.rom_size, cartridge.save_size
        )
        .into());
    }
    Ok(())
}

impl Signature {
    pub fn parse(packet: &[u8]) -> Result<Self> {
        if packet.len() < 0x21 || packet.iter().all(|byte| *byte == 0) {
            return Err("The reader sent an empty signature".into());
        }
        let size = |shift: u8| -> Result<u32> {
            match shift {
                0 => Ok(0),
                1..=31 => Ok(1u32 << shift),
                _ => Err(format!("The reader reported an impossible size shift {shift}").into()),
            }
        };
        let cartridge = if packet[2] == 0 {
            None
        } else {
            Some(Cartridge {
                platform: match packet[2] & 0xf0 {
                    0x20 => "gb",
                    0x30 => "gba",
                    _ => "other",
                },
                rom_size: size(packet[5])?,
                save_size: size(packet[6])?,
                nintendo_logo: packet[3] != 0,
                key: packet[0x0d..0x14]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                save_chip: (packet[2] & 0xf0 == 0x20).then_some(SaveChip::Sram),
            })
        };
        check_sizes(&cartridge)?;
        Ok(Self {
            firmware: [packet[0x1a], packet[0x1b], packet[0x1c]],
            core_firmware: [packet[0x1d], packet[0x1e], packet[0x1f]],
            cartridge,
        })
    }

    /// A legacy signature. Measured on firmware 9.3.0 with Crystal inserted:
    /// the ROM and save sizes are little-endian u32 values at 5 and 9, not
    /// the size shifts the streaming signature carries.
    pub fn parse_legacy(packet: &[u8]) -> Result<Self> {
        if packet.len() < 0x21 || packet.iter().all(|byte| *byte == 0) {
            return Err("The reader sent an empty signature".into());
        }
        let word = |at: usize| u32::from_le_bytes(packet[at..at + 4].try_into().expect("4 bytes"));
        let size = |value: u32, what: &str| -> Result<u32> {
            if value == 0 || value.is_power_of_two() {
                Ok(value)
            } else {
                Err(format!("The reader reported an impossible {what} size {value}").into())
            }
        };
        let cartridge = if packet[2] == 0 {
            None
        } else {
            Some(Cartridge {
                platform: match packet[2] & 0xf0 {
                    0x20 => "gb",
                    0x30 => "gba",
                    _ => "other",
                },
                rom_size: size(word(5), "ROM")?,
                save_size: size(word(9), "save")?,
                nintendo_logo: packet[3] != 0,
                key: packet[0x0d..0x14]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect(),
                save_chip: (packet[2] & 0xf0 == 0x20).then_some(SaveChip::Sram),
            })
        };
        check_sizes(&cartridge)?;
        Ok(Self {
            firmware: [packet[0x1a], packet[0x1b], packet[0x1c]],
            core_firmware: [packet[0x1d], packet[0x1e], packet[0x1f]],
            cartridge,
        })
    }

    /// Firmware 9.5.1 and later speak the streaming protocol.
    pub fn streaming(&self) -> bool {
        self.firmware > [9, 5, 0]
    }

    /// Firmware 9.5 and later can read the cartridge clock.
    /// Playback reads the clock from firmware 9.5 on, but this client reads
    /// it only in the streaming protocol, from 9.5.1.
    pub fn reads_clock(&self) -> bool {
        self.streaming()
    }
}

/// The MBC3 clock registers in the 48-byte footer emulators append to a
/// save: seconds, minutes, hours, day low, day high, the latched copy of
/// those five, each a little-endian u32, then a little-endian i64 Unix time.
pub fn clock_footer(packet: &[u8], unix_time: i64) -> Result<[u8; 48]> {
    if packet.len() < 40 {
        return Err("The reader sent a short clock reply".into());
    }
    let register = |index: usize| {
        u32::from_le_bytes(
            packet[index * 4..index * 4 + 4]
                .try_into()
                .expect("4 bytes"),
        )
    };
    for set in [0, 5] {
        let (seconds, minutes, hours, low, high) = (
            register(set),
            register(set + 1),
            register(set + 2),
            register(set + 3),
            register(set + 4),
        );
        // Bits other than day 8, halt (6), and carry (7) do not exist in
        // the day high register.
        if seconds > 59 || minutes > 59 || hours > 23 || low > 0xff || high & !0xc1 != 0 {
            return Err("The cartridge clock reported an out-of-range time".into());
        }
    }
    // Halt and carry are kept as the cartridge holds them. Carry means the
    // day counter passed 511 days, which a running clock reaches by itself;
    // the game, not this reader, decides what to do about it.
    let mut footer = [0u8; 48];
    footer[..40].copy_from_slice(&packet[..40]);
    footer[40..].copy_from_slice(&unix_time.to_le_bytes());
    Ok(footer)
}

/// Header facts read from a Game Boy ROM image.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Header {
    pub title: String,
    pub cartridge_type: u8,
    /// MBC3 with a timer: types 0x0F and 0x10.
    pub has_clock: bool,
    pub header_checksum_ok: bool,
}

impl Header {
    pub fn parse(rom: &[u8]) -> Result<Self> {
        if rom.len() < 0x150 {
            return Err("ROM is shorter than its header".into());
        }
        let checksum = rom[0x134..0x14d]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
        let title = rom[0x134..0x144]
            .iter()
            .take_while(|byte| **byte != 0 && byte.is_ascii_graphic() || **byte == b' ')
            .map(|byte| char::from(*byte))
            .collect::<String>()
            .trim_end()
            .to_owned();
        Ok(Self {
            title,
            cartridge_type: rom[0x147],
            has_clock: matches!(rom[0x147], 0x0f | 0x10),
            header_checksum_ok: checksum == rom[0x14d],
        })
    }
}

/// Whether the unstable marker is in `packet`, including one that starts in
/// the last bytes of `before` and ends in `packet`.
fn has_marker(before: &[u8], packet: &[u8]) -> bool {
    let tail = &before[before.len().saturating_sub(UNSTABLE.len() - 1)..];
    [tail, packet]
        .concat()
        .windows(UNSTABLE.len())
        .any(|window| window == UNSTABLE)
}

/// How a ROM read settled.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RomRead {
    /// Whole-ROM reads made.
    pub reads: usize,
    /// 512-byte packets the first two reads disagreed on.
    pub packets_that_differed: usize,
}

/// Each packet as two of the reads agree on it, and the packets no two reads
/// agree on yet.
fn agreed_packets(reads: &[Vec<u8>]) -> (Vec<u8>, Vec<usize>) {
    let len = reads[0].len();
    let mut rom = vec![0u8; len];
    let mut unsettled = Vec::new();
    for (packet, start) in (0..len).step_by(PACKET_LEN).enumerate() {
        let end = (start + PACKET_LEN).min(len);
        // Dirty contacts were seen to drop bits, never to add them, so two
        // reads that lost the same bit could agree. A packet settles only on
        // a value that two reads agree on and that no read has a bit beyond.
        let mut union = vec![0u8; end - start];
        for read in reads {
            for (bit, byte) in union.iter_mut().zip(&read[start..end]) {
                *bit |= byte;
            }
        }
        let agreed = (0..reads.len()).find_map(|i| {
            ((i + 1)..reads.len())
                .find(|j| reads[i][start..end] == reads[*j][start..end])
                .map(|_| &reads[i][start..end])
                .filter(|bytes| *bytes == union.as_slice())
        });
        match agreed {
            Some(bytes) => rom[start..end].copy_from_slice(bytes),
            None => unsettled.push(packet),
        }
    }
    (rom, unsettled)
}

/// Header facts read from a Game Boy Advance ROM image.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct GbaHeader {
    pub title: String,
    /// Four letters, such as BPGE: B, the title code, then the region.
    pub game_code: String,
    pub maker: String,
    pub version: u8,
    /// The fixed byte 0x96 at 0xB2 and the complement check at 0xBD.
    pub header_checksum_ok: bool,
}

impl GbaHeader {
    pub fn parse(rom: &[u8]) -> Result<Self> {
        if rom.len() < 0xc0 {
            return Err("ROM is shorter than its header".into());
        }
        let text = |range: std::ops::Range<usize>| {
            rom[range]
                .iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| {
                    if byte.is_ascii_graphic() || *byte == b' ' {
                        char::from(*byte)
                    } else {
                        '?'
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        let complement = rom[0xa0..0xbd]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_sub(*byte))
            .wrapping_sub(0x19);
        Ok(Self {
            title: text(0xa0..0xac),
            game_code: text(0xac..0xb0),
            maker: text(0xb0..0xb2),
            version: rom[0xbc],
            header_checksum_ok: rom[0xb2] == 0x96 && complement == rom[0xbd],
        })
    }
}

/// Which reply format the reader's firmware uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    /// Firmware 9.5.1 and later: ready, data, and done packets.
    Streaming,
    /// Older firmware: a 64-byte zero header, then the data.
    Legacy,
}

/// Length of the header a legacy reply starts with.
const LEGACY_HEADER: usize = 64;
/// A legacy signature follows its header.
const LEGACY_SIGNATURE: usize = 256;
/// Legacy data arrives in reads of this size.
const LEGACY_PACKET: usize = 256;

/// A reader on a transport.
pub struct Operator<T: Transport> {
    transport: T,
    /// Learned from the first reply, to the signature.
    protocol: Option<Protocol>,
}

impl<T: Transport> Operator<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            protocol: None,
        }
    }

    #[cfg(test)]
    fn with_protocol(transport: T, protocol: Protocol) -> Self {
        Self {
            transport,
            protocol: Some(protocol),
        }
    }

    pub fn protocol(&self) -> Option<Protocol> {
        self.protocol
    }

    /// A legacy command: the zero header, then exactly `len` bytes of data.
    /// A failure reads the line until it is quiet, so the next command
    /// starts in step.
    fn exchange_legacy(&mut self, command: Read, len: usize) -> Result<Vec<u8>> {
        self.transport.write(&command.packet(), WRITE_TIMEOUT)?;
        let header = self.transport.read(LEGACY_HEADER, READY_TIMEOUT)?;
        self.legacy_data(&header, len)
    }

    fn legacy_data(&mut self, header: &[u8], len: usize) -> Result<Vec<u8>> {
        if header.len() != LEGACY_HEADER || header.iter().any(|byte| *byte != 0) {
            self.settle();
            return Err("The reader sent an unexpected reply header".into());
        }
        let mut data = Vec::with_capacity(len);
        while data.len() < len {
            let want = LEGACY_PACKET.min(len - data.len());
            let packet = self.transport.read(want, DATA_TIMEOUT)?;
            let failure = if packet.len() != want {
                Some("The reader stopped sending data")
            } else if has_marker(&data, &packet) {
                Some("The cartridge contact is unstable; reseat the cartridge and try again")
            } else {
                None
            };
            if let Some(reason) = failure {
                self.settle();
                return Err(reason.into());
            }
            data.extend_from_slice(&packet);
        }
        Ok(data)
    }

    /// Read until nothing arrives for half a second, at most 3 s.
    fn settle(&mut self) {
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < until {
            match self.transport.read(PACKET_LEN, Duration::from_millis(500)) {
                Ok(packet) if !packet.is_empty() => {}
                _ => return,
            }
        }
    }

    /// One read command in the reader's protocol.
    fn command(&mut self, command: Read, len: usize) -> Result<Vec<u8>> {
        match self.protocol {
            Some(Protocol::Legacy) => self.exchange_legacy(command, len),
            Some(Protocol::Streaming) => {
                let mut data = self.exchange(command, len.div_ceil(PACKET_LEN))?;
                data.truncate(len);
                Ok(data)
            }
            None => Err("Read the reader's signature first".into()),
        }
    }

    /// Send one read command and return its data packets, joined. A
    /// failure after the ready packet cancels the command and drains to its
    /// done packet, so the next command starts in step.
    fn exchange(&mut self, command: Read, packets: usize) -> Result<Vec<u8>> {
        self.transport.write(&command.packet(), WRITE_TIMEOUT)?;
        let ready = self.transport.read(PACKET_LEN, READY_TIMEOUT)?;
        self.streaming_data(command, &ready, packets)
    }

    fn streaming_data(&mut self, command: Read, ready: &[u8], packets: usize) -> Result<Vec<u8>> {
        let opcode = command.opcode();
        if !is_status(ready, 0x00, opcode) {
            self.settle();
            return Err(format!(
                "The reader did not accept command {opcode:#04x}; is the firmware older than 9.5.1?"
            )
            .into());
        }
        let mut data = Vec::with_capacity(packets * PACKET_LEN);
        for _ in 0..packets {
            let packet = self.transport.read(PACKET_LEN, DATA_TIMEOUT)?;
            let failure = if packet.len() != PACKET_LEN {
                Some("The reader stopped sending data")
            } else if has_marker(&data, &packet) {
                Some("The cartridge contact is unstable; reseat the cartridge and try again")
            } else {
                None
            };
            if let Some(reason) = failure {
                self.abort(opcode);
                return Err(reason.into());
            }
            data.extend_from_slice(&packet);
        }
        let done = self.transport.read(PACKET_LEN, DONE_TIMEOUT)?;
        if !is_status(&done, 0x01, opcode) {
            self.settle();
            return Err(format!("The reader did not finish command {opcode:#04x}").into());
        }
        Ok(data)
    }

    fn abort(&mut self, opcode: u8) {
        if self
            .transport
            .write(&abort_packet(), WRITE_TIMEOUT)
            .is_err()
        {
            return;
        }
        let until = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < until {
            match self.transport.read(PACKET_LEN, Duration::from_millis(200)) {
                Ok(packet) if is_status(&packet, 0x01, opcode) => return,
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }

    /// Ask for the signature, and learn the reply format from its start:
    /// a streaming reader answers with a ready packet, a legacy one with a
    /// zero header.
    pub fn signature(&mut self) -> Result<Signature> {
        self.transport
            .write(&Read::Signature.packet(), WRITE_TIMEOUT)?;
        let start = self.transport.read(LEGACY_HEADER, READY_TIMEOUT)?;
        let (protocol, signature) = if start.starts_with(&[0xc0, 0xde, 0x00]) {
            let rest = self
                .transport
                .read(PACKET_LEN - start.len(), READY_TIMEOUT)?;
            let ready = [start, rest].concat();
            let packet = self.streaming_data(Read::Signature, &ready, 1)?;
            (Protocol::Streaming, Signature::parse(&packet)?)
        } else {
            let packet = self.legacy_data(&start, LEGACY_SIGNATURE)?;
            (Protocol::Legacy, Signature::parse_legacy(&packet)?)
        };
        // The firmware decides the format; a signature that disagrees with
        // the format it came in is not trusted.
        if signature.streaming() != (protocol == Protocol::Streaming) {
            let [major, minor, patch] = signature.firmware;
            return Err(format!(
                "Reader firmware {major}.{minor}.{patch} answered in an unexpected format"
            )
            .into());
        }
        self.protocol = Some(protocol);
        Ok(signature)
    }

    pub fn read_game(&mut self, cartridge: &Cartridge) -> Result<Vec<u8>> {
        let size = usize::try_from(cartridge.rom_size)?;
        if size < PACKET_LEN {
            return Err("The reader reported no ROM".into());
        }
        self.command(
            Read::Game {
                rom_size: cartridge.rom_size,
                save_size: cartridge.save_size,
            },
            size,
        )
    }

    /// Read the ROM until every 512-byte packet has come back the same in
    /// two reads, at most `max_reads` times. One read is not trusted: on the
    /// owner's Mystery Dungeon cartridge, single reads lost bits (a 1 read as
    /// 0) in the first 128 KiB, differently each time, with no unstable
    /// marker and a valid header.
    pub fn read_game_agreed(
        &mut self,
        cartridge: &Cartridge,
        max_reads: usize,
    ) -> Result<(Vec<u8>, RomRead)> {
        let mut reads = vec![self.read_game(cartridge)?];
        let mut first_disagreement = None;
        loop {
            reads.push(self.read_game(cartridge)?);
            let (rom, unsettled) = agreed_packets(&reads);
            if first_disagreement.is_none() {
                first_disagreement = Some(unsettled.len());
            }
            if unsettled.is_empty() {
                return Ok((
                    rom,
                    RomRead {
                        reads: reads.len(),
                        packets_that_differed: first_disagreement.unwrap_or_default(),
                    },
                ));
            }
            if reads.len() >= max_reads {
                return Err(format!(
                    "{} ROM packets never read the same twice in {} reads, starting at byte {:#x}; reseat the cartridge and clean its contacts",
                    unsettled.len(),
                    reads.len(),
                    unsettled[0] * PACKET_LEN
                )
                .into());
            }
        }
    }

    pub fn read_save(&mut self, cartridge: &Cartridge) -> Result<Vec<u8>> {
        let size = usize::try_from(cartridge.save_size)?;
        if size == 0 {
            return Err("The reader reported no save memory on this cartridge".into());
        }
        let chip = cartridge
            .save_chip
            .ok_or("The save chip is not known yet; read the ROM to find it")?;
        self.command(
            Read::Save {
                rom_size: cartridge.rom_size,
                save_size: cartridge.save_size,
                chip,
            },
            size,
        )
    }

    /// The clock registers as the 48-byte footer, stamped with `unix_time`.
    /// Replace the cartridge's save memory with `save`.
    ///
    /// `backed_up` is the save the caller has already stored as its backup.
    /// The cartridge is read twice first and must still hold exactly that,
    /// so a stale backup or a swapped cartridge stops the write before any
    /// byte is sent. Afterwards the save is read back twice and must equal
    /// `save`. Only the save memory is written: never the clock, the ROM,
    /// or the reader's settings. Legacy firmware is refused, because its
    /// write form was not measured.
    pub fn write_save(
        &mut self,
        cartridge: &Cartridge,
        save: &[u8],
        backed_up: &[u8],
    ) -> Result<()> {
        if self.protocol != Some(Protocol::Streaming) {
            return Err("Writing a save needs reader firmware 9.5.1 or later".into());
        }
        if cartridge.platform != "gb" || cartridge.save_chip != Some(SaveChip::Sram) {
            return Err(
                "Only Game Boy SRAM saves can be written so far; nothing was written".into(),
            );
        }
        let size = usize::try_from(cartridge.save_size)?;
        if size == 0 || save.len() != size || backed_up.len() != size {
            return Err(format!(
                "The cartridge has {size} bytes of save memory; the save and its backup must be that size"
            )
            .into());
        }
        for _ in 0..2 {
            if self.read_save(cartridge)? != backed_up {
                return Err(
                    "The cartridge no longer holds the backed-up save; nothing was written".into(),
                );
            }
        }
        // From the write command on, the reader may be waiting for save data.
        // Like Playback, a failure only stops sending and drains: a cancel
        // packet sent now could be taken as save data. The reader must then
        // be unplugged.
        const REPLUG: &str = "UNPLUG THE READER AND PLUG IT BACK IN before anything else";
        if let Err(error) = self.transport.write(
            &command_packet(
                WRITE_SAVE,
                SaveChip::Sram.flag(),
                cartridge.rom_size,
                cartridge.save_size,
            ),
            WRITE_TIMEOUT,
        ) {
            self.transport.discard_output();
            self.settle();
            return Err(format!(
                "The save write command did not go out whole ({error}), and no save data was sent. {REPLUG}, then run cart-verify against the backup"
            )
            .into());
        }
        let ready = self
            .transport
            .read(PACKET_LEN, READY_TIMEOUT)
            .unwrap_or_default();
        if !is_status(&ready, 0x00, WRITE_SAVE) {
            self.settle();
            return Err(format!(
                "The reader did not accept the save write, so no save data was sent. {REPLUG}, then run cart-verify against the backup"
            )
            .into());
        }
        // The reader prepares the save chip before it takes data. The line
        // queues slices, so that pause can fall on any early slice: each
        // slice may wait until 20 s after the ready packet, and at least 2 s.
        let prepared_by = std::time::Instant::now() + Duration::from_secs(20);
        for slice in save.chunks(WRITE_SLICE) {
            let timeout =
                WRITE_TIMEOUT.max(prepared_by.saturating_duration_since(std::time::Instant::now()));
            if let Err(error) = self.transport.write(slice, timeout) {
                self.transport.discard_output();
                self.settle();
                return Err(format!(
                    "The save write stopped partway ({error}), and the cartridge's save is now incomplete. {REPLUG}, then restore the backup"
                )
                .into());
            }
        }
        let done = self
            .transport
            .read(PACKET_LEN, DONE_TIMEOUT)
            .unwrap_or_default();
        if !is_status(&done, 0x01, WRITE_SAVE) {
            self.settle();
            return Err(format!(
                "The reader did not confirm the save write. {REPLUG}, then run cart-verify, and restore the backup if it differs"
            )
            .into());
        }
        for _ in 0..2 {
            match self.read_save(cartridge) {
                Ok(read) if read == save => {}
                Ok(_) => {
                    return Err(
                        "The save was written, but it reads back different from the file; restore the backup"
                            .into(),
                    );
                }
                Err(error) => {
                    return Err(format!(
                        "The save was written and confirmed, but it could not be read back ({error}). Run cart-verify with the file; if it differs, restore the backup"
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    pub fn read_clock(&mut self, unix_time: i64) -> Result<[u8; 48]> {
        clock_footer(&self.read_clock_packet()?, unix_time)
    }

    /// The clock reply as the reader sent it, checked only for its length.
    pub fn read_clock_packet(&mut self) -> Result<Vec<u8>> {
        if self.protocol != Some(Protocol::Streaming) {
            return Err("The clock is read only on reader firmware 9.5 and later".into());
        }
        let packet = self.exchange(Read::Clock, 1)?;
        if packet.len() < 40 {
            return Err("The reader sent a short clock reply".into());
        }
        Ok(packet)
    }
}

/// Whether the clock reply says the clock is halted and whether its day
/// counter has overflowed (passed 511 days).
pub fn clock_flags(packet: &[u8]) -> Option<(bool, bool)> {
    let high = clock_registers(packet)?[4];
    Some((high & 0x40 != 0, high & 0x80 != 0))
}

/// The ten clock registers in a clock reply: seconds, minutes, hours, day
/// low, day high, then the latched copies.
pub fn clock_registers(packet: &[u8]) -> Option<[u32; 10]> {
    let mut registers = [0u32; 10];
    for (index, register) in registers.iter_mut().enumerate() {
        *register = u32::from_le_bytes(packet.get(index * 4..index * 4 + 4)?.try_into().ok()?);
    }
    Some(registers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// A scripted reader: replies are queued; every write is recorded.
    #[derive(Default)]
    struct Script {
        replies: VecDeque<Vec<u8>>,
        written: Vec<Vec<u8>>,
        /// Fail the write with this index (counting from 0).
        fail_write: Option<usize>,
        discarded: bool,
    }

    impl Transport for &mut Script {
        fn write(&mut self, bytes: &[u8], _: Duration) -> Result<()> {
            if self.fail_write == Some(self.written.len()) {
                return Err("Timed out writing to the reader".into());
            }
            self.written.push(bytes.to_vec());
            Ok(())
        }
        fn discard_output(&mut self) {
            self.discarded = true;
        }
        /// Each queued reply is one burst on the line: a read takes up to
        /// `len` bytes of it and leaves the rest for the next read.
        fn read(&mut self, len: usize, _: Duration) -> Result<Vec<u8>> {
            let mut reply = self.replies.pop_front().unwrap_or_default();
            if reply.len() > len {
                self.replies.push_front(reply.split_off(len));
            }
            Ok(reply)
        }
    }

    fn status(kind: u8, opcode: u8) -> Vec<u8> {
        let mut packet = vec![0u8; PACKET_LEN];
        packet[..5].copy_from_slice(&[0xc0, 0xde, kind, opcode, !opcode]);
        packet
    }

    fn signature_packet(firmware: [u8; 3], platform: u8) -> Vec<u8> {
        let mut packet = vec![0u8; PACKET_LEN];
        packet[2] = platform;
        packet[3] = 1;
        packet[5] = 21; // 2 MiB
        packet[6] = 15; // 32 KiB
        packet[0x0d..0x14].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7]);
        packet[0x1a..0x1d].copy_from_slice(&firmware);
        packet
    }

    #[test]
    fn crc_matches_the_mpeg2_check_value() {
        assert_eq!(crc32_mpeg2(b"123456789"), 0x0376_e6e7);
    }

    #[test]
    fn read_commands_match_the_bytes_playback_sends() {
        // CRC trailers read from Playback 1.10.0 for the same parameters.
        assert_eq!(Read::Signature.packet()[60..], [0xb3, 0x55, 0x6b, 0x81]);
        assert_eq!(Read::Clock.packet()[60..], [0x9c, 0x0b, 0xe4, 0x28]);
        let crystal = Read::Save {
            rom_size: 0x20_0000,
            save_size: 0x8000,
            chip: SaveChip::Sram,
        }
        .packet();
        assert_eq!(
            crystal[..10],
            [0x02, 0x02, 0x00, 0x00, 0x20, 0x00, 0x00, 0x80, 0x00, 0x00]
        );
        assert_eq!(crystal[60..], [0x68, 0xdc, 0x13, 0x4a]);
        let yellow = Read::Save {
            rom_size: 0x10_0000,
            save_size: 0x8000,
            chip: SaveChip::Sram,
        }
        .packet();
        assert_eq!(yellow[60..], [0x31, 0xe3, 0x98, 0x6d]);
        assert!(crystal[10..60].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn no_read_command_can_write() {
        // Writes and device commands: game, save, LED settings, clock,
        // factory reset, and both firmware-update reboots. The save write
        // is reachable only through write_save.
        const FORBIDDEN: [u8; 7] = [0x01, 0x03, 0x05, 0x08, 0x10, 0x20, 0x35];
        for command in [
            Read::Signature,
            Read::Clock,
            Read::Game {
                rom_size: 1,
                save_size: 1,
            },
            Read::Save {
                rom_size: 1,
                save_size: 1,
                chip: SaveChip::Flash,
            },
        ] {
            assert!(!FORBIDDEN.contains(&command.packet()[0]));
        }
    }

    #[test]
    fn signature_reads_firmware_and_cartridge() {
        let mut script = Script::default();
        script.replies.extend([
            status(0, 4),
            signature_packet([9, 6, 2], 0x20),
            status(1, 4),
        ]);
        let signature = Operator::new(&mut script).signature().unwrap();
        assert_eq!(signature.firmware, [9, 6, 2]);
        assert!(signature.reads_clock());
        let cartridge = signature.cartridge.unwrap();
        assert_eq!(cartridge.platform, "gb");
        assert_eq!(cartridge.rom_size, 0x20_0000);
        assert_eq!(cartridge.save_size, 0x8000);
        assert_eq!(cartridge.key, "01020304050607");
        assert_eq!(script.written, vec![Read::Signature.packet().to_vec()]);
    }

    /// The legacy reply to a signature request, as a reader on firmware
    /// 9.3.0 sent it with a Crystal cartridge inserted: a 64-byte zero
    /// header, then the 256-byte signature.
    fn legacy_signature_reply() -> Vec<u8> {
        let mut reply = vec![0u8; LEGACY_HEADER + LEGACY_SIGNATURE];
        reply[LEGACY_HEADER..LEGACY_HEADER + 32].copy_from_slice(&[
            0x09, 0x00, 0x20, 0x01, 0x01, 0x00, 0x00, 0x20, 0x00, 0x00, 0x80, 0x00, 0x00, 0x50,
            0x10, 0x06, 0x03, 0x26, 0x18, 0xd2, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x09, 0x03,
            0x00, 0x02, 0x00, 0x00,
        ]);
        reply
    }

    #[test]
    fn a_legacy_reader_is_recognized_from_its_reply() {
        let mut script = Script::default();
        let reply = legacy_signature_reply();
        script.replies.push_back(reply[..LEGACY_HEADER].to_vec());
        script.replies.push_back(reply[LEGACY_HEADER..].to_vec());
        let mut reader = Operator::new(&mut script);
        let signature = reader.signature().unwrap();
        assert_eq!(reader.protocol(), Some(Protocol::Legacy));
        assert_eq!(signature.firmware, [9, 3, 0]);
        assert!(!signature.reads_clock());
        let cartridge = signature.cartridge.unwrap();
        assert_eq!(cartridge.platform, "gb");
        assert_eq!(cartridge.rom_size, 0x20_0000);
        assert_eq!(cartridge.save_size, 0x8000);
        assert!(cartridge.nintendo_logo);
    }

    #[test]
    fn a_legacy_save_skips_the_header_and_reads_every_byte() {
        let mut script = Script::default();
        let reply = legacy_signature_reply();
        script.replies.push_back(reply[..LEGACY_HEADER].to_vec());
        script.replies.push_back(reply[LEGACY_HEADER..].to_vec());
        script.replies.push_back(vec![0u8; LEGACY_HEADER]);
        for index in 0..128u8 {
            script.replies.push_back(vec![index; LEGACY_PACKET]);
        }
        let mut reader = Operator::new(&mut script);
        let cartridge = reader.signature().unwrap().cartridge.unwrap();
        let save = reader.read_save(&cartridge).unwrap();
        assert_eq!(save.len(), 0x8000);
        assert_eq!(save[0], 0);
        assert_eq!(save[0x7fff], 127);
        assert!(reader.read_clock(0).is_err(), "no clock before 9.5");
    }

    #[test]
    fn a_legacy_header_that_is_not_zero_is_refused() {
        let mut script = Script::default();
        let mut reply = legacy_signature_reply();
        reply[3] = 1;
        script.replies.push_back(reply[..LEGACY_HEADER].to_vec());
        assert!(Operator::new(&mut script).signature().is_err());
    }

    #[test]
    fn an_empty_slot_has_no_cartridge() {
        let parsed = Signature::parse(&signature_packet([9, 6, 2], 0)).unwrap();
        assert!(parsed.cartridge.is_none());
    }

    #[test]
    fn older_firmware_is_refused_not_guessed() {
        let mut script = Script::default();
        script.replies.extend([
            status(0, 4),
            signature_packet([9, 5, 0], 0x20),
            status(1, 4),
        ]);
        let error = Operator::new(&mut script).signature().unwrap_err();
        assert!(error.to_string().contains("9.5.0"));
    }

    #[test]
    fn a_wrong_ready_packet_is_an_error() {
        let mut script = Script::default();
        let mut bad = status(0, 4);
        bad[4] = 4; // not the complement
        script.replies.push_back(bad);
        assert!(Operator::new(&mut script).signature().is_err());
    }

    #[test]
    fn save_reads_every_packet_and_checks_done() {
        let cartridge = Signature::parse(&signature_packet([9, 6, 2], 0x20))
            .unwrap()
            .cartridge
            .unwrap();
        let mut script = Script::default();
        script.replies.push_back(status(0, 2));
        for index in 0..64u8 {
            script.replies.push_back(vec![index; PACKET_LEN]);
        }
        script.replies.push_back(status(1, 2));
        let save = Operator::with_protocol(&mut script, Protocol::Streaming)
            .read_save(&cartridge)
            .unwrap();
        assert_eq!(save.len(), 0x8000);
        assert_eq!(save[0], 0);
        assert_eq!(save[0x7fff], 63);
        assert_eq!(script.written.len(), 1);
        assert_eq!(script.written[0][0], 0x02);
    }

    #[test]
    fn unstable_contact_cancels_and_drains() {
        let cartridge = Signature::parse(&signature_packet([9, 6, 2], 0x20))
            .unwrap()
            .cartridge
            .unwrap();
        let mut script = Script::default();
        script.replies.push_back(status(0, 2));
        let mut noisy = vec![0u8; PACKET_LEN];
        noisy[100..108].copy_from_slice(&UNSTABLE);
        script.replies.push_back(noisy);
        script.replies.push_back(vec![0u8; PACKET_LEN]);
        script.replies.push_back(status(1, 2));
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .read_save(&cartridge)
            .unwrap_err();
        assert!(error.to_string().contains("unstable"));
        // The command, then the cancel packet; nothing else.
        assert_eq!(script.written.len(), 2);
        assert_eq!(&script.written[1][..8], b"EPIABORT");
        assert!(script.replies.is_empty(), "drained to the done packet");
    }

    #[test]
    fn a_short_save_is_refused() {
        let cartridge = Signature::parse(&signature_packet([9, 6, 2], 0x20))
            .unwrap()
            .cartridge
            .unwrap();
        let mut script = Script::default();
        script.replies.push_back(status(0, 2));
        script.replies.push_back(vec![0u8; PACKET_LEN]);
        script.replies.push_back(vec![0u8; 100]);
        assert!(
            Operator::with_protocol(&mut script, Protocol::Streaming)
                .read_save(&cartridge)
                .is_err()
        );
    }

    #[test]
    fn a_gba_save_chip_comes_from_the_rom_not_the_signature() {
        let mut packet = signature_packet([10, 1, 2], 0x30);
        packet[5] = 0x18;
        packet[6] = 0x11;
        let cartridge = Signature::parse(&packet).unwrap().cartridge.unwrap();
        assert_eq!(cartridge.platform, "gba");
        assert_eq!(cartridge.save_size, 128 * 1024);
        assert_eq!(cartridge.save_chip, None);
        let mut script = Script::default();
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .read_save(&cartridge)
            .unwrap_err()
            .to_string();
        assert!(error.contains("save chip is not known"), "{error}");
        assert!(script.written.is_empty(), "nothing was sent");

        let mut rom = vec![0u8; 4096];
        rom[3000..3012].copy_from_slice(b"FLASH1M_V103");
        assert_eq!(
            gba_save_chip(&rom),
            Some((SaveChip::Flash, Some(128 * 1024), "FLASH1M_V103".to_owned()))
        );
        rom[3000..3012].copy_from_slice(b"SRAM_V113\0\0\0");
        assert_eq!(
            gba_save_chip(&rom).map(|found| found.0),
            Some(SaveChip::Sram)
        );
        assert_eq!(gba_save_chip(&[0u8; 64]), None);
        let flash = Read::Save {
            rom_size: 0x100_0000,
            save_size: 0x2_0000,
            chip: SaveChip::Flash,
        }
        .packet();
        assert_eq!(flash[..2], [0x02, 0x03]);
    }

    #[test]
    fn a_gba_header_is_read_and_checked() {
        let mut rom = vec![0u8; 0xc0];
        rom[0xa0..0xac].copy_from_slice(b"POKEMON LEAF");
        rom[0xac..0xb0].copy_from_slice(b"BPGE");
        rom[0xb0..0xb2].copy_from_slice(b"01");
        rom[0xb2] = 0x96;
        rom[0xbc] = 1;
        let complement = rom[0xa0..0xbd]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_sub(*byte))
            .wrapping_sub(0x19);
        rom[0xbd] = complement;
        let header = GbaHeader::parse(&rom).unwrap();
        assert_eq!(header.title, "POKEMON LEAF");
        assert_eq!(header.game_code, "BPGE");
        assert_eq!(header.version, 1);
        assert!(header.header_checksum_ok);
        rom[0xbd] ^= 1;
        assert!(!GbaHeader::parse(&rom).unwrap().header_checksum_ok);
        assert!(GbaHeader::parse(&rom[..0x80]).is_err());
    }

    #[test]
    fn a_gba_save_is_never_written() {
        let mut cartridge = Signature::parse(&signature_packet([10, 1, 2], 0x30))
            .unwrap()
            .cartridge
            .unwrap();
        cartridge.save_chip = Some(SaveChip::Flash);
        let save = vec![0u8; cartridge.save_size as usize];
        let mut script = Script::default();
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &save, &save)
            .unwrap_err()
            .to_string();
        assert!(error.contains("nothing was written"), "{error}");
        assert!(script.written.is_empty());
    }

    #[test]
    fn two_reads_that_lost_the_same_bit_do_not_settle() {
        let clean: Vec<u8> = vec![0xff; PACKET_LEN];
        let mut dropped = clean.clone();
        dropped[3] = 0xfe;
        // Reads 1 and 3 lost the same bit; read 2 has it. The packet must
        // not settle on the dropped value.
        let (rom, unsettled) = agreed_packets(&[dropped.clone(), clean.clone(), dropped.clone()]);
        assert_eq!(unsettled, vec![0]);
        let (rom2, unsettled) = agreed_packets(&[dropped, clean.clone(), clean.clone()]);
        assert!(unsettled.is_empty());
        assert_eq!(rom2, clean);
        let _ = rom;
    }

    #[test]
    fn a_marker_split_across_packets_is_found() {
        let mut before = vec![0u8; PACKET_LEN];
        before[PACKET_LEN - 3..].copy_from_slice(&UNSTABLE[..3]);
        let mut packet = vec![0u8; PACKET_LEN];
        packet[..5].copy_from_slice(&UNSTABLE[3..]);
        assert!(has_marker(&before, &packet));
        assert!(!has_marker(&before, &[0u8; PACKET_LEN]));
        assert!(has_marker(&[], &UNSTABLE));
    }

    #[test]
    fn a_signature_larger_than_any_cartridge_is_refused() {
        let mut packet = signature_packet([10, 1, 2], 0x30);
        packet[5] = 26; // 64 MiB
        let error = Signature::parse(&packet).unwrap_err().to_string();
        assert!(error.contains("reseat"), "{error}");
        packet[5] = 25; // 32 MiB is the largest
        assert!(Signature::parse(&packet).is_ok());
    }

    #[test]
    fn rom_packets_need_two_reads_that_agree() {
        let clean: Vec<u8> = (0..PACKET_LEN * 3).map(|i| (i % 251) as u8 | 1).collect();
        let mut flipped = clean.clone();
        flipped[10] &= 0xfe;
        let mut other = clean.clone();
        other[PACKET_LEN + 7] &= 0xfe;
        // Three reads that each lose a different bit still settle.
        let (rom, unsettled) = agreed_packets(&[flipped.clone(), other.clone(), clean.clone()]);
        assert!(unsettled.is_empty());
        assert_eq!(rom, clean);
        // Two reads that disagree leave those packets unsettled.
        let (_, unsettled) = agreed_packets(&[flipped, other]);
        assert_eq!(unsettled, vec![0, 1]);
    }

    fn crystal_cartridge() -> Cartridge {
        Signature::parse(&signature_packet([10, 1, 2], 0x20))
            .unwrap()
            .cartridge
            .unwrap()
    }

    /// One streaming save read of `save`.
    fn push_save(script: &mut Script, save: &[u8]) {
        script.replies.push_back(status(0, 2));
        for packet in save.chunks(PACKET_LEN) {
            script.replies.push_back(packet.to_vec());
        }
        script.replies.push_back(status(1, 2));
    }

    #[test]
    fn a_save_write_checks_the_backup_writes_slices_and_reads_back() {
        let cartridge = crystal_cartridge();
        let before = vec![0x11u8; 0x8000];
        let after = vec![0x22u8; 0x8000];
        let mut script = Script::default();
        push_save(&mut script, &before);
        push_save(&mut script, &before);
        script.replies.push_back(status(0, 3));
        script.replies.push_back(status(1, 3));
        push_save(&mut script, &after);
        push_save(&mut script, &after);
        Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &after, &before)
            .unwrap();
        // Two reads, the write command, 512 slices, then two reads.
        assert_eq!(script.written.len(), 2 + 1 + 512 + 2);
        let command = &script.written[2];
        assert_eq!(command[..2], [0x03, 0x02]);
        assert_eq!(
            u32::from_le_bytes(command[6..10].try_into().unwrap()),
            0x8000
        );
        assert_eq!(crc32_mpeg2(&command[..60]).to_le_bytes(), command[60..64]);
        let sent: Vec<u8> = script.written[3..515].concat();
        assert_eq!(sent, after);
        assert!(script.replies.is_empty());
    }

    #[test]
    fn a_refused_save_write_sends_no_data_and_says_so() {
        let cartridge = crystal_cartridge();
        let before = vec![0x11u8; 0x8000];
        let mut script = Script::default();
        push_save(&mut script, &before);
        push_save(&mut script, &before);
        script.replies.push_back(status(1, 9));
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &vec![0x22u8; 0x8000], &before)
            .unwrap_err()
            .to_string();
        assert!(error.contains("no save data was sent"), "{error}");
        assert!(error.contains("UNPLUG THE READER"), "{error}");
        // Two reads and the write command: no slices, and no cancel.
        assert_eq!(script.written.len(), 3);
        assert_eq!(script.written[2][0], WRITE_SAVE);
    }

    #[test]
    fn a_save_write_cut_off_partway_stops_without_a_cancel() {
        let cartridge = crystal_cartridge();
        let before = vec![0x11u8; 0x8000];
        let mut script = Script {
            fail_write: Some(3 + 40),
            ..Script::default()
        };
        push_save(&mut script, &before);
        push_save(&mut script, &before);
        script.replies.push_back(status(0, 3));
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &vec![0x22u8; 0x8000], &before)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("incomplete") && error.contains("restore the backup"),
            "{error}"
        );
        assert!(script.discarded, "queued slices are dropped");
        // Every packet after the command is a 64-byte slice of the save:
        // no cancel packet went into the data stream.
        assert_eq!(script.written.len(), 3 + 40);
        assert!(
            script.written[3..]
                .iter()
                .all(|slice| slice == &vec![0x22u8; 64])
        );
    }

    #[test]
    fn an_unconfirmed_save_write_asks_for_a_verify() {
        let cartridge = crystal_cartridge();
        let before = vec![0x11u8; 0x8000];
        let mut script = Script::default();
        push_save(&mut script, &before);
        push_save(&mut script, &before);
        script.replies.push_back(status(0, 3));
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &vec![0x22u8; 0x8000], &before)
            .unwrap_err()
            .to_string();
        assert!(error.contains("cart-verify"), "{error}");
        assert_eq!(script.written.len(), 3 + 512);
    }

    #[test]
    fn a_cartridge_that_changed_since_the_backup_is_not_written() {
        let cartridge = crystal_cartridge();
        let backup = vec![0x11u8; 0x8000];
        let mut script = Script::default();
        push_save(&mut script, &vec![0x33u8; 0x8000]);
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &vec![0x22u8; 0x8000], &backup)
            .unwrap_err();
        assert!(error.to_string().contains("nothing was written"));
        assert!(script.written.iter().all(|packet| packet[0] != WRITE_SAVE));
    }

    #[test]
    fn a_write_that_reads_back_wrong_fails_and_names_the_backup() {
        let cartridge = crystal_cartridge();
        let before = vec![0x11u8; 0x8000];
        let after = vec![0x22u8; 0x8000];
        let mut script = Script::default();
        push_save(&mut script, &before);
        push_save(&mut script, &before);
        script.replies.push_back(status(0, 3));
        script.replies.push_back(status(1, 3));
        push_save(&mut script, &before);
        let error = Operator::with_protocol(&mut script, Protocol::Streaming)
            .write_save(&cartridge, &after, &before)
            .unwrap_err();
        assert!(error.to_string().contains("restore the backup"));
    }

    #[test]
    fn legacy_firmware_and_wrong_sizes_never_write() {
        let cartridge = crystal_cartridge();
        let save = vec![0u8; 0x8000];
        let mut script = Script::default();
        assert!(
            Operator::with_protocol(&mut script, Protocol::Legacy)
                .write_save(&cartridge, &save, &save)
                .is_err()
        );
        assert!(
            Operator::with_protocol(&mut script, Protocol::Streaming)
                .write_save(&cartridge, &save[..100], &save)
                .is_err()
        );
        assert!(script.written.is_empty());
    }

    #[test]
    fn clock_footer_keeps_registers_and_stamps_time() {
        let mut packet = vec![0u8; PACKET_LEN];
        for (index, value) in [30u32, 15, 9, 200, 1, 30, 15, 9, 200, 1].iter().enumerate() {
            packet[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        let footer = clock_footer(&packet, 1_798_000_000).unwrap();
        assert_eq!(footer[..40], packet[..40]);
        assert_eq!(
            i64::from_le_bytes(footer[40..].try_into().unwrap()),
            1_798_000_000
        );
        // A clock that ran past 511 days (carry) or was halted is copied as
        // it is: measured on a Crystal cartridge after about 643 days.
        packet[16] = 0x80;
        packet[36] = 0x80;
        assert_eq!(clock_footer(&packet, 0).unwrap()[16], 0x80);
        packet[16] = 0x41;
        assert_eq!(clock_footer(&packet, 0).unwrap()[16], 0x41);
        // Bits the register does not have, and out-of-range times, are not.
        packet[16] = 0x02;
        assert!(clock_footer(&packet, 0).is_err());
        packet[16] = 1;
        packet[0] = 60;
        assert!(clock_footer(&packet, 0).is_err());
    }

    #[test]
    fn header_names_the_clock_cartridges() {
        let mut rom = vec![0u8; 0x8000];
        rom[0x134..0x13f].copy_from_slice(b"PM_CRYSTAL\0");
        rom[0x147] = 0x10;
        rom[0x14d] = rom[0x134..0x14d]
            .iter()
            .fold(0u8, |sum, byte| sum.wrapping_sub(*byte).wrapping_sub(1));
        let header = Header::parse(&rom).unwrap();
        assert_eq!(header.title, "PM_CRYSTAL");
        assert!(header.has_clock);
        assert!(header.header_checksum_ok);
        rom[0x147] = 0x1b; // MBC5+RAM+BATTERY, as Yellow
        assert!(!Header::parse(&rom).unwrap().has_clock);
    }
}
