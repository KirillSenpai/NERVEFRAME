// SPDX-License-Identifier: MIT OR Apache-2.0
//! Version 1 desktop preview: authenticated, bounded JPEG frames over a local TCP tunnel.
//! Authentication is a session capability, not transport encryption. Keep the host on loopback.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};

pub mod games;
#[cfg(feature = "lan")]
pub mod lan;

pub const AUTH_MAGIC: [u8; 8] = *b"OSXR0001";
pub const FRAME_MAGIC: [u8; 4] = *b"OSXF";
pub const HEADER_LEN: usize = 32;
pub const MAX_PAYLOAD: usize = 8 * 1024 * 1024;
pub const MAX_WIDTH: u32 = 2560;
pub const MAX_HEIGHT: u32 = 1440;
pub const VIDEO_AUTH_MAGIC: [u8; 8] = *b"OSXR0002";
pub const VIDEO_FRAME_MAGIC: [u8; 4] = *b"OSV2";
pub const VIDEO_HEADER_LEN: usize = 40;
pub const VIDEO_MAX_WIDTH: u32 = 3840;
pub const VIDEO_MAX_HEIGHT: u32 = 2160;
pub const VIDEO_FLAG_KEYFRAME: u8 = 1;
pub const VIDEO_FLAG_CONFIG: u8 = 2;
pub const VIDEO_FLAG_DISCONTINUITY: u8 = 4;

/// The local session file contains a secret and deliberately does not implement Debug.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamConfig {
    pub endpoint: String,
    pub token_hex: String,
}

impl StreamConfig {
    pub fn validate(&self) -> io::Result<()> {
        if self.endpoint.is_empty() || self.endpoint.len() > 256 || self.endpoint.chars().any(char::is_whitespace) {
            return Err(invalid("invalid stream endpoint"));
        }
        parse_token_hex(&self.token_hex)?;
        Ok(())
    }
}

pub fn parse_token_hex(value: &str) -> io::Result<[u8; 32]> {
    if value.len() != 64 { return Err(invalid("session token must contain 64 hexadecimal characters")); }
    fn nibble(value: u8) -> Option<u8> {
        match value {
            b'0'..=b'9' => Some(value - b'0'),
            b'a'..=b'f' => Some(value - b'a' + 10),
            b'A'..=b'F' => Some(value - b'A' + 10),
            _ => None,
        }
    }
    let mut token = [0; 32];
    for (output, pair) in token.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        let high = nibble(pair[0]).ok_or_else(|| invalid("invalid hexadecimal session token"))?;
        let low = nibble(pair[1]).ok_or_else(|| invalid("invalid hexadecimal session token"))?;
        *output = high * 16 + low;
    }
    Ok(token)
}

pub fn write_auth(writer: &mut impl Write, token: &[u8; 32]) -> io::Result<()> {
    writer.write_all(&AUTH_MAGIC)?;
    writer.write_all(token)
}

/// Reject an invalid preamble before any desktop data is written.
pub fn verify_auth(reader: &mut impl Read, expected: &[u8; 32]) -> io::Result<()> {
    verify_preamble(reader, expected, &AUTH_MAGIC)
}

pub fn write_video_auth(writer: &mut impl Write, token: &[u8; 32]) -> io::Result<()> {
    writer.write_all(&VIDEO_AUTH_MAGIC)?;
    writer.write_all(token)
}

pub fn verify_video_auth(reader: &mut impl Read, expected: &[u8; 32]) -> io::Result<()> {
    verify_preamble(reader, expected, &VIDEO_AUTH_MAGIC)
}

fn verify_preamble(reader: &mut impl Read, expected: &[u8; 32], magic: &[u8; 8]) -> io::Result<()> {
    let mut bytes = [0_u8; 40];
    reader.read_exact(&mut bytes)?;
    let mut difference = 0_u8;
    for (actual, expected) in bytes[8..].iter().zip(expected) { difference |= actual ^ expected; }
    if bytes[..8] != *magic || difference != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "session authentication rejected"));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum VideoCodec { H264 = 1, Hevc = 2, Av1 = 3 }

/// Version-two compressed-video packet. PTS is relative to the encoded stream,
/// not a synchronized capture clock. CONFIG contains parameter sets only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoHeader {
    pub payload_len: u32,
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
    pub pts_us: u64,
    pub duration_us: u32,
    pub codec: VideoCodec,
    pub flags: u8,
}

impl VideoHeader {
    pub fn validate(&self) -> io::Result<()> {
        if self.payload_len == 0 || self.payload_len as usize > MAX_PAYLOAD {
            return Err(invalid("video payload exceeds protocol bounds"));
        }
        if self.width == 0 || self.height == 0 || self.width > VIDEO_MAX_WIDTH || self.height > VIDEO_MAX_HEIGHT
            || self.width % 2 != 0 || self.height % 2 != 0 {
            return Err(invalid("video dimensions exceed protocol bounds or are not even"));
        }
        if self.duration_us == 0 || self.duration_us > 1_000_000 || self.pts_us > i64::MAX as u64 {
            return Err(invalid("invalid video stream timing"));
        }
        let known = VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_CONFIG | VIDEO_FLAG_DISCONTINUITY;
        if self.flags & !known != 0 || self.flags & (VIDEO_FLAG_CONFIG | VIDEO_FLAG_KEYFRAME) == (VIDEO_FLAG_CONFIG | VIDEO_FLAG_KEYFRAME) {
            return Err(invalid("invalid video packet flags"));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> io::Result<[u8; VIDEO_HEADER_LEN]> {
        self.validate()?;
        let mut bytes = [0; VIDEO_HEADER_LEN];
        bytes[..4].copy_from_slice(&VIDEO_FRAME_MAGIC);
        bytes[4..8].copy_from_slice(&self.payload_len.to_be_bytes());
        bytes[8..12].copy_from_slice(&self.width.to_be_bytes());
        bytes[12..16].copy_from_slice(&self.height.to_be_bytes());
        bytes[16..24].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[24..32].copy_from_slice(&self.pts_us.to_be_bytes());
        bytes[32..36].copy_from_slice(&self.duration_us.to_be_bytes());
        bytes[36] = self.codec as u8;
        bytes[37] = self.flags;
        Ok(bytes)
    }

    pub fn from_bytes(bytes: &[u8; VIDEO_HEADER_LEN]) -> io::Result<Self> {
        if bytes[..4] != VIDEO_FRAME_MAGIC || bytes[38..40] != [0, 0] {
            return Err(invalid("invalid video header magic or reserved bytes"));
        }
        let codec = match bytes[36] {
            1 => VideoCodec::H264,
            2 => VideoCodec::Hevc,
            3 => VideoCodec::Av1,
            _ => return Err(invalid("unsupported video codec")),
        };
        let header = Self {
            payload_len: u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
            width: u32::from_be_bytes(bytes[8..12].try_into().unwrap()),
            height: u32::from_be_bytes(bytes[12..16].try_into().unwrap()),
            sequence: u64::from_be_bytes(bytes[16..24].try_into().unwrap()),
            pts_us: u64::from_be_bytes(bytes[24..32].try_into().unwrap()),
            duration_us: u32::from_be_bytes(bytes[32..36].try_into().unwrap()),
            codec, flags: bytes[37],
        };
        header.validate()?;
        Ok(header)
    }

    pub fn read_from(reader: &mut impl Read) -> io::Result<Self> {
        let mut bytes = [0; VIDEO_HEADER_LEN];
        reader.read_exact(&mut bytes)?;
        Self::from_bytes(&bytes)
    }

    pub fn write_to(&self, writer: &mut impl Write) -> io::Result<()> { writer.write_all(&self.to_bytes()?) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub payload_len: u32,
    pub width: u32,
    pub height: u32,
    pub sequence: u64,
    pub capture_unix_us: u64,
}

impl FrameHeader {
    pub fn new(payload_len: u32, width: u32, height: u32, sequence: u64, capture_unix_us: u64) -> io::Result<Self> {
        let header = Self { payload_len, width, height, sequence, capture_unix_us };
        header.validate()?;
        Ok(header)
    }

    pub fn validate(&self) -> io::Result<()> {
        if self.payload_len == 0 || self.payload_len as usize > MAX_PAYLOAD {
            return Err(invalid("JPEG payload exceeds protocol bounds"));
        }
        if self.width == 0 || self.height == 0 || self.width > MAX_WIDTH || self.height > MAX_HEIGHT {
            return Err(invalid("frame dimensions exceed protocol bounds"));
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> io::Result<[u8; HEADER_LEN]> {
        self.validate()?;
        let mut bytes = [0; HEADER_LEN];
        bytes[..4].copy_from_slice(&FRAME_MAGIC);
        bytes[4..8].copy_from_slice(&self.payload_len.to_be_bytes());
        bytes[8..12].copy_from_slice(&self.width.to_be_bytes());
        bytes[12..16].copy_from_slice(&self.height.to_be_bytes());
        bytes[16..24].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[24..32].copy_from_slice(&self.capture_unix_us.to_be_bytes());
        Ok(bytes)
    }

    pub fn from_bytes(bytes: &[u8; HEADER_LEN]) -> io::Result<Self> {
        if bytes[..4] != FRAME_MAGIC { return Err(invalid("invalid desktop frame magic")); }
        Self::new(
            u32::from_be_bytes(bytes[4..8].try_into().unwrap()),
            u32::from_be_bytes(bytes[8..12].try_into().unwrap()),
            u32::from_be_bytes(bytes[12..16].try_into().unwrap()),
            u64::from_be_bytes(bytes[16..24].try_into().unwrap()),
            u64::from_be_bytes(bytes[24..32].try_into().unwrap()),
        )
    }

    /// Only the fixed-size header is read/allocated until all limits are checked.
    pub fn read_from(reader: &mut impl Read) -> io::Result<Self> {
        let mut bytes = [0; HEADER_LEN];
        reader.read_exact(&mut bytes)?;
        Self::from_bytes(&bytes)
    }

    pub fn write_to(&self, writer: &mut impl Write) -> io::Result<()> {
        writer.write_all(&self.to_bytes()?)
    }
}

fn invalid(message: &'static str) -> io::Error { io::Error::new(io::ErrorKind::InvalidData, message) }

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn header_roundtrip_and_wire_order() {
        let header = FrameHeader::new(123_456, 1280, 720, 0x0102_0304_0506_0708, 1_783_000_000_123_456).unwrap();
        let bytes = header.to_bytes().unwrap();
        assert_eq!(&bytes[..4], b"OSXF");
        assert_eq!(&bytes[4..8], &123_456_u32.to_be_bytes());
        assert_eq!(&bytes[16..24], &[1,2,3,4,5,6,7,8]);
        assert_eq!(FrameHeader::read_from(&mut Cursor::new(bytes)).unwrap(), header);
    }

    #[test]
    fn rejects_magic_dimensions_payload_and_truncation() {
        let good = FrameHeader::new(MAX_PAYLOAD as u32, MAX_WIDTH, MAX_HEIGHT, 1, 2).unwrap();
        let mut bytes = good.to_bytes().unwrap();
        bytes[0] = b'!';
        assert_eq!(FrameHeader::from_bytes(&bytes).unwrap_err().kind(), io::ErrorKind::InvalidData);
        for (length, width, height) in [(0, 1, 1), ((MAX_PAYLOAD+1) as u32,1,1), (1,0,1), (1,1,0), (1,MAX_WIDTH+1,1), (1,1,MAX_HEIGHT+1), (u32::MAX,u32::MAX,u32::MAX)] {
            assert!(FrameHeader::new(length,width,height,0,0).is_err());
        }
        assert_eq!(FrameHeader::read_from(&mut Cursor::new(&good.to_bytes().unwrap()[..31])).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn invalid_header_does_not_consume_payload() {
        let mut bytes = FrameHeader::new(1,1,1,0,0).unwrap().to_bytes().unwrap().to_vec();
        bytes[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        bytes.extend_from_slice(&[42; 100]);
        let mut stream = Cursor::new(bytes);
        assert!(FrameHeader::read_from(&mut stream).is_err());
        assert_eq!(stream.position(), HEADER_LEN as u64);
    }

    #[test]
    fn token_and_auth_roundtrip_and_rejection() {
        let token = parse_token_hex(&"aB".repeat(32)).unwrap();
        assert_eq!(token, [0xab;32]);
        for invalid in ["a".repeat(63), "a".repeat(65), "g".repeat(64), "é".repeat(32)] { assert!(parse_token_hex(&invalid).is_err()); }
        let mut bytes = Vec::new();
        write_auth(&mut bytes, &token).unwrap();
        assert_eq!(bytes.len(), 40);
        verify_auth(&mut Cursor::new(&bytes), &token).unwrap();
        assert_eq!(verify_auth(&mut Cursor::new(&bytes), &[1;32]).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        bytes[0] ^= 1;
        assert_eq!(verify_auth(&mut Cursor::new(&bytes), &token).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(verify_auth(&mut Cursor::new(&bytes[..39]), &token).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    fn valid_video() -> VideoHeader {
        VideoHeader { payload_len: 512_000, width: 3440, height: 1440, sequence: 100,
            pts_us: 1_500_000, duration_us: 16_667, codec: VideoCodec::H264, flags: VIDEO_FLAG_KEYFRAME }
    }

    #[test]
    fn video_wire_format_roundtrip_and_protocol_separation() {
        let video = valid_video();
        let bytes = video.to_bytes().unwrap();
        assert_eq!(&bytes[..4], b"OSV2");
        assert_eq!(bytes[36], 1);
        assert_eq!(bytes[37], VIDEO_FLAG_KEYFRAME);
        assert_eq!(VideoHeader::read_from(&mut Cursor::new(bytes)).unwrap(), video);
        let mut auth = Vec::new();
        write_video_auth(&mut auth, &[42;32]).unwrap();
        verify_video_auth(&mut Cursor::new(&auth), &[42;32]).unwrap();
        assert!(verify_auth(&mut Cursor::new(&auth), &[42;32]).is_err());
        assert!(verify_video_auth(&mut Cursor::new(&auth), &[43;32]).is_err());
        for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
            let header=VideoHeader {codec,..video};
            assert_eq!(VideoHeader::from_bytes(&header.to_bytes().unwrap()).unwrap().codec,codec);
        }
    }

    #[test]
    fn video_rejects_malformed_headers_before_payload() {
        let good = valid_video();
        for offset in [0, 36, 38, 39] {
            let mut bytes = good.to_bytes().unwrap();
            bytes[offset] = 255;
            assert!(VideoHeader::from_bytes(&bytes).is_err());
        }
        for (width,height,size,duration,flags) in [(3842,2160,1,1,0), (1,2,1,1,0),
            (2,2,0,1,0), (2,2,u32::MAX,1,0), (2,2,1,0,0), (2,2,1,1,128), (2,2,1,1,3)] {
            let header = VideoHeader {width,height,payload_len:size,duration_us:duration,flags,..good};
            assert!(header.validate().is_err());
        }
        let mut bytes = good.to_bytes().unwrap().to_vec();
        bytes[4..8].copy_from_slice(&u32::MAX.to_be_bytes());
        bytes.extend_from_slice(&[0;128]);
        let mut reader = Cursor::new(bytes);
        assert!(VideoHeader::read_from(&mut reader).is_err());
        assert_eq!(reader.position(), VIDEO_HEADER_LEN as u64);
        assert_eq!(VideoHeader::read_from(&mut Cursor::new(&good.to_bytes().unwrap()[..39])).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }
}
