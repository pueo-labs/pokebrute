use crate::{Result, control::Owner};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const VERSION: u32 = 2;
pub const FRAME_BYTES: usize = 160 * 144 * 4;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub enum Command {
    Control {
        owner: Owner,
    },
    Step {
        frames: u32,
        keys: u8,
        epoch: u64,
        owner: Owner,
    },
    Export,
    Flush,
    AcknowledgeRecovery,
    Stop,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub protocol: u32,
    pub frame: u64,
    pub epoch: u64,
    pub owner: Owner,
    pub title_byte: u8,
    pub pixel_bytes: usize,
    pub export: Option<String>,
    pub revision: u64,
    pub recovery: Option<String>,
    pub save_error: Option<String>,
    pub error: Option<String>,
}

pub struct Reply {
    pub header: Header,
    pub pixels: Vec<u8>,
}

pub fn write_reply(writer: &mut impl Write, header: &Header, pixels: &[u8]) -> Result<()> {
    if header.protocol != VERSION
        || header.pixel_bytes != pixels.len()
        || (!pixels.is_empty() && pixels.len() != FRAME_BYTES)
    {
        return Err("Invalid outgoing worker frame".into());
    }
    let json = serde_json::to_vec(header)?;
    if json.len() > 4096 {
        return Err("Worker response metadata is too large".into());
    }
    writer.write_all(&(json.len() as u32).to_le_bytes())?;
    writer.write_all(&json)?;
    writer.write_all(pixels)?;
    writer.flush()?;
    Ok(())
}

pub fn read_reply(reader: &mut impl Read) -> Result<Reply> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > 4096 {
        return Err("Invalid worker metadata length".into());
    }
    let mut json = vec![0; length];
    reader.read_exact(&mut json)?;
    let header: Header = serde_json::from_slice(&json)?;
    if header.protocol != VERSION || (header.pixel_bytes != 0 && header.pixel_bytes != FRAME_BYTES)
    {
        return Err("Invalid worker protocol or frame dimensions".into());
    }
    let mut pixels = vec![0; header.pixel_bytes];
    reader.read_exact(&mut pixels)?;
    Ok(Reply { header, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_oversized_and_truncated_worker_packets() {
        assert!(read_reply(&mut &5000u32.to_le_bytes()[..]).is_err());
        assert!(read_reply(&mut &4u32.to_le_bytes()[..]).is_err());
        for (protocol, pixel_bytes) in [(1, 0), (VERSION, 100_000_000)] {
            let json = serde_json::to_vec(&serde_json::json!({
                "protocol": protocol, "frame": 0, "epoch": 0, "owner": "Paused",
                "title_byte": 80, "pixel_bytes": pixel_bytes, "export": null,
                "revision": 0, "recovery": null, "save_error": null, "error": null
            }))
            .unwrap();
            let mut packet = (json.len() as u32).to_le_bytes().to_vec();
            packet.extend(json);
            assert!(read_reply(&mut packet.as_slice()).is_err());
        }
    }
}
