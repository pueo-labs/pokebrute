use crate::{
    Result,
    control::Owner,
    game::{Game, Platform},
};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const VERSION: u32 = 8;
/// Valid active-high button bits matching mGBA's key order:
/// A=0, B=1, Select=2, Start=3, Right=4, Left=5, Up=6, Down=7, R=8, L=9.
pub const KEY_MASK: u16 = 0x03ff;
pub const KEY_R: u16 = 1 << 8;
pub const KEY_L: u16 = 1 << 9;
pub const GB_KEY_MASK: u16 = 0x00ff;
/// One Game Boy frame. A reply carries a frame of its own game's platform.
pub const FRAME_BYTES: usize = Platform::GameBoy.frame_bytes();
/// Two Game Boy snapshots from consecutive frames, so readers can reject
/// torn state.
pub const MEMORY_BYTES: usize = 2 * Platform::GameBoy.snapshot_bytes();
/// Upper bound for one reply's stereo audio frames (about 1.4 s at 48 kHz).
pub const MAX_AUDIO_FRAMES: usize = 65_536;
pub const MAX_RUN_FRAMES: u32 = 7200;
pub const MAX_SEGMENTS: usize = 128;
const MAX_METADATA: usize = 4096;

/// Hold `keys` (A=0..Down=7, R=8, L=9) for `frames` consecutive frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub keys: u16,
    pub frames: u16,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Command {
    Control {
        owner: Owner,
    },
    Step {
        frames: u32,
        keys: u16,
        epoch: u64,
        owner: Owner,
    },
    /// Run an input schedule. `video` returns the final frame; `observe`
    /// returns work memory from the last two frames.
    Run {
        segments: Vec<Segment>,
        epoch: u64,
        owner: Owner,
        video: bool,
        observe: bool,
    },
    /// Capture the engine state and SRAM together as an immutable checkpoint.
    Checkpoint {
        label: String,
        epoch: u64,
        owner: Owner,
    },
    /// Restore a checkpoint. Advances the control epoch for the same owner so
    /// actions planned before the restore are rejected.
    Restore {
        checkpoint: String,
        epoch: u64,
        owner: Owner,
        /// Go back past a newer save. It names the session's newest
        /// revision, so that a request made before a later save is refused.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instead_of: Option<u64>,
    },
    /// Keep the engine state and SRAM in worker memory as a transient mark,
    /// replacing any earlier mark. A mark is never written to disk, is not a
    /// checkpoint, and ends with the worker process.
    Mark {
        epoch: u64,
        owner: Owner,
    },
    /// Return to the mark. Advances the control epoch like `Restore`.
    Rewind {
        epoch: u64,
        owner: Owner,
    },
    /// Zero disables audio; otherwise replies carry samples at this rate.
    Audio {
        rate: u32,
    },
    Export,
    Flush,
    AcknowledgeRecovery,
    Stop,
}

impl Command {
    /// Validate a schedule and return its total frame count.
    pub fn schedule_frames(segments: &[Segment]) -> Result<u32> {
        if segments.is_empty() || segments.len() > MAX_SEGMENTS {
            return Err("Input schedule is empty or has too many segments".into());
        }
        let mut total = 0u32;
        for segment in segments {
            if segment.frames == 0 {
                return Err("Input schedule contains an empty segment".into());
            }
            if segment.keys & !KEY_MASK != 0 {
                return Err("Input schedule contains unsupported button bits".into());
            }
            total += u32::from(segment.frames);
        }
        if total > MAX_RUN_FRAMES {
            return Err("Input schedule exceeds the frame budget".into());
        }
        Ok(total)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub protocol: u32,
    /// The session's game, which decides how memory payloads are decoded.
    pub game_id: String,
    pub frame: u64,
    pub epoch: u64,
    pub owner: Owner,
    pub title_byte: u8,
    pub pixel_bytes: usize,
    pub memory_bytes: usize,
    pub audio_frames: usize,
    pub export: Option<String>,
    pub checkpoint: Option<String>,
    pub revision: u64,
    pub recovery: Option<String>,
    pub save_error: Option<String>,
    pub error: Option<String>,
}

pub struct Reply {
    pub header: Header,
    pub pixels: Vec<u8>,
    /// Empty, or two consecutive work memory snapshots.
    pub memory: Vec<u8>,
    /// Interleaved stereo i16 samples.
    pub audio: Vec<i16>,
}

fn valid_sizes(header: &Header) -> bool {
    // The doctor's probe is a Game Boy program and names no game.
    let platform = Game::from_id(&header.game_id).map_or(Platform::GameBoy, Game::platform);
    header.protocol == VERSION
        && (header.pixel_bytes == 0 || header.pixel_bytes == platform.frame_bytes())
        && (header.memory_bytes == 0 || header.memory_bytes == 2 * platform.snapshot_bytes())
        && header.audio_frames <= MAX_AUDIO_FRAMES
}

pub fn write_reply(writer: &mut impl Write, reply: &Reply) -> Result<()> {
    let header = &reply.header;
    if !valid_sizes(header)
        || header.pixel_bytes != reply.pixels.len()
        || header.memory_bytes != reply.memory.len()
        || header.audio_frames * 2 != reply.audio.len()
    {
        return Err("Invalid outgoing worker reply".into());
    }
    let json = serde_json::to_vec(header)?;
    if json.len() > MAX_METADATA {
        return Err("Worker response metadata is too large".into());
    }
    writer.write_all(&(json.len() as u32).to_le_bytes())?;
    writer.write_all(&json)?;
    writer.write_all(&reply.pixels)?;
    writer.write_all(&reply.memory)?;
    let audio: Vec<u8> = reply.audio.iter().flat_map(|s| s.to_le_bytes()).collect();
    writer.write_all(&audio)?;
    writer.flush()?;
    Ok(())
}

/// Tell the client that files are being published before the reply, so its
/// watchdog allows the disk the time a publish may take. It is a zero length
/// where a reply's metadata length would be.
pub fn write_publishing(writer: &mut impl Write) -> Result<()> {
    writer.write_all(&0u32.to_le_bytes())?;
    writer.flush()?;
    Ok(())
}

/// Stands where a reply's metadata length would be when the worker ends
/// instead of answering. The length of its reason follows, then the reason.
const ENDED: [u8; 4] = u32::MAX.to_le_bytes();

/// Why a worker ended without a reply, in its own words.
#[derive(Debug)]
pub struct Ended(pub String);

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Ended {}

/// Say why the worker ends. The client reads it in place of the next reply,
/// so it is known also where nobody sees the worker's standard error.
pub fn write_ended(writer: &mut impl Write, reason: &str) -> Result<()> {
    let mut end = reason.len().min(MAX_METADATA);
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    writer.write_all(&ENDED)?;
    writer.write_all(&(end as u32).to_le_bytes())?;
    writer.write_all(&reason.as_bytes()[..end])?;
    writer.flush()?;
    Ok(())
}

pub fn read_reply(reader: &mut impl Read) -> Result<Reply> {
    read_reply_with(reader, || {})
}

/// Read one reply, calling `publishing` if the worker first says it is
/// publishing files. A second notice for the same reply is refused.
pub fn read_reply_with(reader: &mut impl Read, publishing: impl FnOnce()) -> Result<Reply> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    if length == [0; 4] {
        publishing();
        reader.read_exact(&mut length)?;
    }
    if length == ENDED {
        reader.read_exact(&mut length)?;
        let length = u32::from_le_bytes(length) as usize;
        let mut reason = vec![0; length.min(MAX_METADATA)];
        reader.read_exact(&mut reason)?;
        return Err(Ended(String::from_utf8_lossy(&reason).into_owned()).into());
    }
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_METADATA {
        return Err("Invalid worker metadata length".into());
    }
    let mut json = vec![0; length];
    reader.read_exact(&mut json)?;
    let header: Header = serde_json::from_slice(&json)?;
    if !valid_sizes(&header) {
        return Err("Invalid worker protocol or payload sizes".into());
    }
    let mut pixels = vec![0; header.pixel_bytes];
    reader.read_exact(&mut pixels)?;
    let mut memory = vec![0; header.memory_bytes];
    reader.read_exact(&mut memory)?;
    let mut audio = vec![0; header.audio_frames * 4];
    reader.read_exact(&mut audio)?;
    let audio = audio
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| i16::from_le_bytes(*pair))
        .collect();
    Ok(Reply {
        header,
        pixels,
        memory,
        audio,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_sizes_are_those_of_the_reply_s_own_game() {
        for (game, other) in [
            (Game::Yellow, Platform::GameBoyAdvance),
            (Game::LeafGreen, Platform::GameBoy),
        ] {
            let own = game.platform();
            for (platform, accepted) in [(own, true), (other, false)] {
                let reply = Reply {
                    header: Header {
                        game_id: game.id().into(),
                        pixel_bytes: platform.frame_bytes(),
                        memory_bytes: 2 * platform.snapshot_bytes(),
                        audio_frames: 0,
                        ..header()
                    },
                    pixels: vec![1; platform.frame_bytes()],
                    memory: vec![2; 2 * platform.snapshot_bytes()],
                    audio: Vec::new(),
                };
                let mut bytes = Vec::new();
                assert_eq!(
                    write_reply(&mut bytes, &reply).is_ok(),
                    accepted,
                    "{game:?}"
                );
                if accepted {
                    let back = read_reply(&mut bytes.as_slice()).unwrap();
                    assert_eq!((back.pixels, back.memory), (reply.pixels, reply.memory));
                }
            }
        }
    }

    fn header() -> Header {
        Header {
            protocol: VERSION,
            game_id: "yellow-en-canonical".into(),
            frame: 7,
            epoch: 1,
            owner: Owner::Agent,
            title_byte: b'P',
            pixel_bytes: 0,
            memory_bytes: MEMORY_BYTES,
            audio_frames: 2,
            export: None,
            checkpoint: Some("checkpoint-1".into()),
            revision: 0,
            recovery: None,
            save_error: None,
            error: None,
        }
    }

    #[test]
    fn rejects_oversized_and_truncated_worker_packets() {
        assert!(read_reply(&mut &5000u32.to_le_bytes()[..]).is_err());
        assert!(read_reply(&mut &4u32.to_le_bytes()[..]).is_err());
        for (protocol, pixel_bytes, memory_bytes, audio_frames) in [
            (2, 0, 0, 0),
            (VERSION, 100_000_000, 0, 0),
            (VERSION, 0, 17, 0),
            (VERSION, 0, 0, MAX_AUDIO_FRAMES + 1),
        ] {
            let mut value = serde_json::to_value(header()).unwrap();
            value["protocol"] = protocol.into();
            value["pixel_bytes"] = pixel_bytes.into();
            value["memory_bytes"] = memory_bytes.into();
            value["audio_frames"] = audio_frames.into();
            let json = serde_json::to_vec(&value).unwrap();
            let mut packet = (json.len() as u32).to_le_bytes().to_vec();
            packet.extend(json);
            assert!(read_reply(&mut packet.as_slice()).is_err());
        }
    }

    #[test]
    fn round_trips_memory_and_audio_payloads() {
        let reply = Reply {
            header: header(),
            pixels: Vec::new(),
            memory: vec![9; MEMORY_BYTES],
            audio: vec![-3, 4, i16::MIN, i16::MAX],
        };
        let mut bytes = Vec::new();
        write_reply(&mut bytes, &reply).unwrap();
        let decoded = read_reply(&mut bytes.as_slice()).unwrap();
        assert_eq!(decoded.memory, reply.memory);
        assert_eq!(decoded.audio, reply.audio);
        assert_eq!(decoded.header.checkpoint.as_deref(), Some("checkpoint-1"));
        // A declared payload that does not match the data is refused before writing.
        let mut mismatched = reply;
        mismatched.header.audio_frames = 3;
        assert!(write_reply(&mut Vec::new(), &mismatched).is_err());
    }

    #[test]
    fn a_worker_that_ends_says_why_in_place_of_a_reply() {
        let read = |bytes: &[u8]| read_reply(&mut &bytes[..]).err().unwrap();
        for publishing in [false, true] {
            let mut bytes = Vec::new();
            if publishing {
                write_publishing(&mut bytes).unwrap();
            }
            write_ended(&mut bytes, "Session is already owned").unwrap();
            let error = read(&bytes);
            assert!(error.downcast_ref::<Ended>().is_some());
            assert_eq!(error.to_string(), "Session is already owned");
        }
        // A long reason is cut between characters.
        let mut bytes = Vec::new();
        write_ended(&mut bytes, &"\u{e9}".repeat(MAX_METADATA)).unwrap();
        assert_eq!(read(&bytes).to_string(), "\u{e9}".repeat(MAX_METADATA / 2));
    }

    #[test]
    fn schedules_are_bounded() {
        let segment = |frames| Segment { keys: 1, frames };
        assert_eq!(
            Command::schedule_frames(&[segment(10), segment(20)]).unwrap(),
            30
        );
        assert_eq!(
            Command::schedule_frames(&[
                Segment {
                    keys: KEY_R,
                    frames: 2
                },
                Segment {
                    keys: KEY_L,
                    frames: 3
                },
                Segment {
                    keys: KEY_MASK,
                    frames: 1
                },
            ])
            .unwrap(),
            6
        );
        assert!(
            Command::schedule_frames(&[Segment {
                keys: 1 << 10,
                frames: 1
            }])
            .is_err()
        );
        assert!(
            Command::schedule_frames(&[Segment {
                keys: u16::MAX,
                frames: 1
            }])
            .is_err()
        );
        assert!(Command::schedule_frames(&[]).is_err());
        assert!(Command::schedule_frames(&[segment(0)]).is_err());
        assert!(Command::schedule_frames(&[segment(7000), segment(201)]).is_err());
        assert!(Command::schedule_frames(&vec![segment(1); MAX_SEGMENTS + 1]).is_err());
    }

    #[test]
    fn one_publishing_notice_may_come_before_a_reply() {
        let reply = Reply {
            header: Header {
                memory_bytes: 0,
                audio_frames: 0,
                ..header()
            },
            pixels: Vec::new(),
            memory: Vec::new(),
            audio: Vec::new(),
        };
        let mut wire = Vec::new();
        write_publishing(&mut wire).unwrap();
        write_reply(&mut wire, &reply).unwrap();
        let mut told = false;
        let read = read_reply_with(&mut wire.as_slice(), || told = true).unwrap();
        assert!(told);
        assert_eq!(read.header.frame, 7);
        // A worker that only repeats the notice cannot hold the client.
        let mut twice = Vec::new();
        write_publishing(&mut twice).unwrap();
        twice.extend_from_slice(&wire);
        assert!(read_reply(&mut twice.as_slice()).is_err());
    }
}
