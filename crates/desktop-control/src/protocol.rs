// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io::{self, Write};

pub const AUTH_MAGIC: [u8; 8] = *b"OSXC0001";
pub const AUTH_LEN: usize = 40;
pub const COMMAND_LEN: usize = 24;
pub const RESPONSE_LEN: usize = 24;
pub const MAX_WHEEL_DELTA: i32 = 1200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MouseButton {
    Left = 0,
    Right = 1,
    Middle = 2,
    X1 = 3,
    X2 = 4,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum WheelAxis {
    Vertical = 0,
    Horizontal = 1,
}

/// UV uses the captured rectangle's top-left origin: right is +u, down is +v.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputEvent {
    Heartbeat,
    Move { u: f32, v: f32 },
    Button { button: MouseButton, down: bool },
    Wheel { axis: WheelAxis, delta: i32 },
    Key { vk: u16, down: bool },
    ReleaseAll,
    TextScalar(char),
}

pub fn allowed_key(vk: u16) -> bool {
    matches!(vk, 0x08 | 0x09 | 0x0d | 0x10..=0x14 | 0x1b | 0x20..=0x28 | 0x2c..=0x2e |
        0x30..=0x39 | 0x41..=0x5a | 0x5b..=0x5d | 0x60..=0x87 | 0x90..=0x91 |
        0xa0..=0xa5 | 0xba..=0xc0 | 0xdb..=0xdf | 0xe2)
}

/// Generic modifier VKs refer to their left-hand physical counterpart.
pub fn canonical_key(vk: u16) -> u16 {
    match vk {
        0x10 => 0xa0,
        0x11 => 0xa2,
        0x12 => 0xa4,
        other => other,
    }
}

pub fn validate_event(event: InputEvent) -> io::Result<()> {
    match event {
        InputEvent::Move { u, v }
            if !u.is_finite()
                || !v.is_finite()
                || !(0.0..=1.0).contains(&u)
                || !(0.0..=1.0).contains(&v) =>
        {
            Err(invalid("UV must be finite and inside 0..1"))
        }
        InputEvent::Wheel { delta, .. }
            if delta == 0 || !(-MAX_WHEEL_DELTA..=MAX_WHEEL_DELTA).contains(&delta) =>
        {
            Err(invalid("wheel delta outside nonzero -1200..1200"))
        }
        InputEvent::Key { vk, .. } if !allowed_key(vk) => {
            Err(invalid("virtual key is not allowlisted"))
        }
        InputEvent::TextScalar(value) if value.is_control() => {
            Err(invalid("text scalar must not be a control character"))
        }
        _ => Ok(()),
    }
}

pub fn parse_token_hex(text: &str) -> io::Result<[u8; 32]> {
    if text.len() != 64 {
        return Err(invalid("token must be 64 hexadecimal ASCII characters"));
    }
    let mut token = [0; 32];
    for (index, pair) in text.as_bytes().chunks_exact(2).enumerate() {
        let digit = |byte| match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            b'A'..=b'F' => Ok(byte - b'A' + 10),
            _ => Err(invalid("non-hexadecimal token")),
        };
        token[index] = digit(pair[0])? * 16 + digit(pair[1])?;
    }
    Ok(token)
}

pub fn write_auth(writer: &mut impl Write, token: &[u8; 32]) -> io::Result<()> {
    writer.write_all(&AUTH_MAGIC)?;
    writer.write_all(token)
}

pub fn verify_auth(bytes: &[u8; AUTH_LEN], token: &[u8; 32]) -> io::Result<()> {
    // Every secret byte is compared before branching. Magic is public and
    // separates control from the existing desktop/video authentication domains.
    let mut difference = 0;
    for index in 0..32 {
        difference |= bytes[index + 8] ^ token[index];
    }
    if difference != 0 || bytes[..8] != AUTH_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "control authentication rejected",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Command {
    pub sequence: u64,
    pub event: InputEvent,
}
impl Command {
    pub fn to_bytes(self) -> io::Result<[u8; COMMAND_LEN]> {
        validate_event(self.event)?;
        if self.sequence == 0 {
            return Err(invalid("sequence starts at one"));
        }
        let (kind, a, b) = match self.event {
            InputEvent::Heartbeat => (0, 0, 0),
            InputEvent::Move { u, v } => (
                1,
                (f64::from(u) * 65535.0).round() as u32,
                (f64::from(v) * 65535.0).round() as u32,
            ),
            InputEvent::Button { button, down } => (2, button as u32, u32::from(down)),
            InputEvent::Wheel { axis, delta } => (3, axis as u32, delta as u32),
            InputEvent::Key { vk, down } => (4, u32::from(vk), u32::from(down)),
            InputEvent::ReleaseAll => (5, 0, 0),
            InputEvent::TextScalar(value) => (6, value as u32, 0),
        };
        let mut bytes = [0; COMMAND_LEN];
        bytes[..4].copy_from_slice(b"OSC1");
        bytes[4..12].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[12] = kind;
        bytes[16..20].copy_from_slice(&a.to_be_bytes());
        bytes[20..24].copy_from_slice(&b.to_be_bytes());
        Ok(bytes)
    }
    pub fn from_bytes(bytes: &[u8; COMMAND_LEN]) -> io::Result<Self> {
        if &bytes[..4] != b"OSC1" || bytes[13..16] != [0; 3] {
            return Err(invalid("control magic/flags/reserved mismatch"));
        }
        let sequence = u64::from_be_bytes(bytes[4..12].try_into().unwrap());
        if sequence == 0 {
            return Err(invalid("sequence starts at one"));
        }
        let a = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
        let b = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
        let boolean = || match b {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid("invalid boolean")),
        };
        let event = match bytes[12] {
            0 if a == 0 && b == 0 => InputEvent::Heartbeat,
            1 if a <= 65535 && b <= 65535 => InputEvent::Move {
                u: a as f32 / 65535.0,
                v: b as f32 / 65535.0,
            },
            2 => InputEvent::Button {
                button: match a {
                    0 => MouseButton::Left,
                    1 => MouseButton::Right,
                    2 => MouseButton::Middle,
                    3 => MouseButton::X1,
                    4 => MouseButton::X2,
                    _ => return Err(invalid("invalid mouse button")),
                },
                down: boolean()?,
            },
            3 => InputEvent::Wheel {
                axis: match a {
                    0 => WheelAxis::Vertical,
                    1 => WheelAxis::Horizontal,
                    _ => return Err(invalid("invalid wheel axis")),
                },
                delta: b as i32,
            },
            4 if a <= u16::MAX as u32 => InputEvent::Key {
                vk: a as u16,
                down: boolean()?,
            },
            5 if a == 0 && b == 0 => InputEvent::ReleaseAll,
            6 if b == 0 => InputEvent::TextScalar(
                char::from_u32(a).ok_or_else(|| invalid("invalid Unicode scalar"))?,
            ),
            _ => return Err(invalid("unknown command or invalid fields")),
        };
        validate_event(event)?;
        Ok(Self { sequence, event })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Status {
    Ok = 0,
    AuthRejected = 1,
    Malformed = 2,
    Sequence = 3,
    RateLimited = 4,
    BackendDenied = 5,
    BackendFailure = 6,
    IdleTimeout = 7,
    Stopping = 8,
    CleanupFailed = 9,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Response {
    pub sequence: u64,
    pub status: Status,
    pub detail: u32,
}
impl Response {
    pub fn to_bytes(self) -> [u8; RESPONSE_LEN] {
        let mut bytes = [0; RESPONSE_LEN];
        bytes[..4].copy_from_slice(b"OSCA");
        bytes[4..12].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[12..14].copy_from_slice(&(self.status as u16).to_be_bytes());
        bytes[16..20].copy_from_slice(&self.detail.to_be_bytes());
        bytes
    }
    pub fn from_bytes(bytes: &[u8; RESPONSE_LEN]) -> io::Result<Self> {
        if &bytes[..4] != b"OSCA" || bytes[14..16] != [0; 2] || bytes[20..24] != [0; 4] {
            return Err(invalid("response magic/reserved mismatch"));
        }
        let status = match u16::from_be_bytes(bytes[12..14].try_into().unwrap()) {
            0 => Status::Ok,
            1 => Status::AuthRejected,
            2 => Status::Malformed,
            3 => Status::Sequence,
            4 => Status::RateLimited,
            5 => Status::BackendDenied,
            6 => Status::BackendFailure,
            7 => Status::IdleTimeout,
            8 => Status::Stopping,
            9 => Status::CleanupFailed,
            _ => return Err(invalid("invalid response status")),
        };
        Ok(Self {
            sequence: u64::from_be_bytes(bytes[4..12].try_into().unwrap()),
            status,
            detail: u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
        })
    }
}
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_order_and_all_event_shapes_roundtrip() {
        for event in [
            InputEvent::Heartbeat,
            InputEvent::Move { u: 0.0, v: 1.0 },
            InputEvent::Button {
                button: MouseButton::X2,
                down: true,
            },
            InputEvent::Wheel {
                axis: WheelAxis::Horizontal,
                delta: -120,
            },
            InputEvent::Key {
                vk: 0xa2,
                down: false,
            },
            InputEvent::ReleaseAll,
            InputEvent::TextScalar('Я'),
            InputEvent::TextScalar('🦀'),
        ] {
            let command = Command {
                sequence: 0x0102030405060708,
                event,
            };
            let bytes = command.to_bytes().unwrap();
            assert_eq!(&bytes[4..12], &[1, 2, 3, 4, 5, 6, 7, 8]);
            assert_eq!(Command::from_bytes(&bytes).unwrap(), command);
        }
        let reply = Response {
            sequence: 42,
            status: Status::BackendDenied,
            detail: 5,
        };
        assert_eq!(Response::from_bytes(&reply.to_bytes()).unwrap(), reply);
    }
    #[test]
    fn auth_is_separate_from_video_and_has_no_hex_ambiguity() {
        let token = parse_token_hex(&"aB".repeat(32)).unwrap();
        let mut bytes = Vec::new();
        write_auth(&mut bytes, &token).unwrap();
        let mut auth: [u8; AUTH_LEN] = bytes.try_into().unwrap();
        verify_auth(&auth, &token).unwrap();
        auth[..8].copy_from_slice(b"OSXR0002");
        assert_eq!(
            verify_auth(&auth, &token).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        for index in 8..AUTH_LEN {
            let mut altered = auth;
            altered[..8].copy_from_slice(&AUTH_MAGIC);
            altered[index] ^= 1;
            assert!(verify_auth(&altered, &token).is_err());
        }
        for text in [
            "a".repeat(63),
            "a".repeat(65),
            "g".repeat(64),
            "é".repeat(32),
        ] {
            assert!(parse_token_hex(&text).is_err());
        }
    }
    #[test]
    fn malformed_reserved_bounds_and_key_types_fail_before_backend() {
        let good = Command {
            sequence: 1,
            event: InputEvent::Move { u: 0.5, v: 0.5 },
        }
        .to_bytes()
        .unwrap();
        for index in [0, 13, 14, 15] {
            let mut bad = good;
            bad[index] ^= 1;
            assert!(Command::from_bytes(&bad).is_err());
        }
        let mut bad = good;
        bad[16..20].copy_from_slice(&65536_u32.to_be_bytes());
        assert!(Command::from_bytes(&bad).is_err());
        for event in [
            InputEvent::Move {
                u: f32::NAN,
                v: 0.0,
            },
            InputEvent::Move { u: 0.0, v: 1.01 },
            InputEvent::Wheel {
                axis: WheelAxis::Vertical,
                delta: i32::MIN,
            },
            InputEvent::Key {
                vk: 0xe7,
                down: true,
            },
        ] {
            assert!(Command { sequence: 1, event }.to_bytes().is_err());
        }
        assert_eq!(canonical_key(0x11), 0xa2);
        assert!(!allowed_key(0x01));
        assert!(!allowed_key(0xe7));
    }
    #[test]
    fn literal_text_rejects_surrogates_controls_nul_and_extra_fields() {
        let valid = Command {
            sequence: 1,
            event: InputEvent::TextScalar('Ж'),
        }
        .to_bytes()
        .unwrap();
        for scalar in [0, 0x0a, 0x1b, 0x7f, 0x85, 0xd800, 0xdfff, 0x110000] {
            let mut bad = valid;
            bad[16..20].copy_from_slice(&(scalar as u32).to_be_bytes());
            assert!(Command::from_bytes(&bad).is_err(), "scalar {scalar:x}");
        }
        let mut bad = valid;
        bad[23] = 1;
        assert!(Command::from_bytes(&bad).is_err());
        assert!(Command {
            sequence: 1,
            event: InputEvent::TextScalar('\n')
        }
        .to_bytes()
        .is_err());
    }
}
