//! Read-only client for the Epilogue GB Operator cartridge reader.
//!
//! The reader enumerates as a CDC-ACM serial device (USB 16d0:123d). This
//! module owns the command packets, the replies, and what they mean; the
//! serial port itself is a [`Transport`] supplied by the caller, so the
//! protocol is tested here against a scripted reader.
//!
//! Only read commands exist in [`Read`]. The reader also accepts commands
//! that write a cartridge's save, clock, or flash, and that change the
//! device itself; none of them can be built with this module.
//!
//! The layout comes from a static reading of Epilogue Playback 1.10.0 for
//! firmware 9.5.1 and later (the streaming protocol). Every command is 64
//! bytes: opcode, flag, two little-endian u32 parameters, zero padding, and
//! a CRC-32/MPEG-2 of bytes 0..60 stored little-endian at 60..64. Every
//! reply is a 512-byte packet: a ready packet, the data, then a done packet.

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
}

/// Commands this client may send. Writes and device commands are absent
/// on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Read {
    /// Device firmware and the inserted cartridge.
    Signature,
    /// The whole ROM.
    Game { rom_size: u32, save_size: u32 },
    /// Battery-backed save memory.
    Save { rom_size: u32, save_size: u32 },
    /// The MBC3 real-time clock.
    Clock,
}

/// Save chip flag for battery-backed SRAM, as Playback sends it.
const CHIP_SRAM: u8 = 2;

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
        let (flag, p1, p2) = match self {
            Read::Signature | Read::Clock => (0, 0, 0),
            Read::Game {
                rom_size,
                save_size,
            } => (0, rom_size, save_size),
            Read::Save {
                rom_size,
                save_size,
            } => (CHIP_SRAM, rom_size, save_size),
        };
        let mut packet = [0u8; COMMAND_LEN];
        packet[0] = self.opcode();
        packet[1] = flag;
        packet[2..6].copy_from_slice(&p1.to_le_bytes());
        packet[6..10].copy_from_slice(&p2.to_le_bytes());
        let crc = crc32_mpeg2(&packet[..60]);
        packet[60..].copy_from_slice(&crc.to_le_bytes());
        packet
    }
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
            })
        };
        Ok(Self {
            firmware: [packet[0x1a], packet[0x1b], packet[0x1c]],
            core_firmware: [packet[0x1d], packet[0x1e], packet[0x1f]],
            cartridge,
        })
    }

    /// Firmware 9.5.1 and later speak the protocol in this module.
    pub fn streaming(&self) -> bool {
        self.firmware > [9, 5, 0]
    }

    /// Firmware 9.5 and later can read the cartridge clock.
    pub fn reads_clock(&self) -> bool {
        u32::from(self.firmware[0]) * 10 + u32::from(self.firmware[1]) > 94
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
        if seconds > 59 || minutes > 59 || hours > 23 || low > 0xff || high > 0xff {
            return Err("The cartridge clock reported an out-of-range time".into());
        }
        if high & 0xc0 != 0 {
            return Err(
                "The cartridge clock is halted or its day counter overflowed; the battery may be dead"
                    .into(),
            );
        }
    }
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

/// A reader on a transport.
pub struct Operator<T: Transport> {
    transport: T,
}

impl<T: Transport> Operator<T> {
    pub fn new(transport: T) -> Self {
        Self { transport }
    }

    /// Send one read command and return its data packets, joined. A
    /// failure after the ready packet cancels the command and drains to its
    /// done packet, so the next command starts in step.
    fn exchange(&mut self, command: Read, packets: usize) -> Result<Vec<u8>> {
        let opcode = command.opcode();
        self.transport.write(&command.packet(), WRITE_TIMEOUT)?;
        let ready = self.transport.read(PACKET_LEN, READY_TIMEOUT)?;
        if !is_status(&ready, 0x00, opcode) {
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
            } else if packet
                .windows(UNSTABLE.len())
                .any(|window| window == UNSTABLE)
            {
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

    pub fn signature(&mut self) -> Result<Signature> {
        let packet = self.exchange(Read::Signature, 1)?;
        let signature = Signature::parse(&packet)?;
        if !signature.streaming() {
            let [major, minor, patch] = signature.firmware;
            return Err(format!(
                "Reader firmware {major}.{minor}.{patch} uses the older protocol; update it with Playback to 9.5.1 or later"
            )
            .into());
        }
        Ok(signature)
    }

    pub fn read_game(&mut self, cartridge: &Cartridge) -> Result<Vec<u8>> {
        let packets = usize::try_from(cartridge.rom_size)? / PACKET_LEN;
        if packets == 0 {
            return Err("The reader reported no ROM".into());
        }
        self.exchange(
            Read::Game {
                rom_size: cartridge.rom_size,
                save_size: cartridge.save_size,
            },
            packets,
        )
    }

    pub fn read_save(&mut self, cartridge: &Cartridge) -> Result<Vec<u8>> {
        let size = usize::try_from(cartridge.save_size)?;
        if size == 0 {
            return Err("The reader reported no save memory on this cartridge".into());
        }
        let mut data = self.exchange(
            Read::Save {
                rom_size: cartridge.rom_size,
                save_size: cartridge.save_size,
            },
            size.div_ceil(PACKET_LEN),
        )?;
        data.truncate(size);
        Ok(data)
    }

    /// The clock registers as the 48-byte footer, stamped with `unix_time`.
    pub fn read_clock(&mut self, unix_time: i64) -> Result<[u8; 48]> {
        let packet = self.exchange(Read::Clock, 1)?;
        clock_footer(&packet, unix_time)
    }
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
    }

    impl Transport for &mut Script {
        fn write(&mut self, bytes: &[u8], _: Duration) -> Result<()> {
            self.written.push(bytes.to_vec());
            Ok(())
        }
        fn read(&mut self, len: usize, _: Duration) -> Result<Vec<u8>> {
            let mut reply = self.replies.pop_front().unwrap_or_default();
            reply.truncate(len);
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
        }
        .packet();
        assert_eq!(yellow[60..], [0x31, 0xe3, 0x98, 0x6d]);
        assert!(crystal[10..60].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn no_command_this_module_builds_can_write() {
        // Writes and device commands: game, save, LED settings, clock,
        // factory reset, and both firmware-update reboots.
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
        let save = Operator::new(&mut script).read_save(&cartridge).unwrap();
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
        let error = Operator::new(&mut script)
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
        assert!(Operator::new(&mut script).read_save(&cartridge).is_err());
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
        // A halted clock is not passed off as a time.
        packet[16] = 0x41;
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
