// SPDX-License-Identifier: MIT OR Apache-2.0
//! One explicit game request per connection on an authenticated loopback tunnel.

use std::io;

// Version 2 defers launch until PCVR readiness. Never let a v1 host treat a
// v2 headset's intent as permission to launch immediately.
const REQUEST_MAGIC: [u8; 8] = *b"OSXG0002";
const REPLY_MAGIC: [u8; 8] = *b"OSXGR002";
pub const REQUEST_LEN: usize = 44;
pub const REPLY_LEN: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Request {
    Status = 1,
    LaunchTheLab = 2,
    PcvrReady = 3,
}

impl Request {
    pub fn to_bytes(self, token: &[u8; 32]) -> [u8; REQUEST_LEN] {
        let mut bytes = [0; REQUEST_LEN];
        bytes[..8].copy_from_slice(&REQUEST_MAGIC);
        bytes[8..40].copy_from_slice(token);
        bytes[40] = self as u8;
        bytes
    }

    pub fn from_bytes(bytes: &[u8; REQUEST_LEN], token: &[u8; 32]) -> io::Result<Self> {
        super::verify_preamble(&mut &bytes[..40], token, &REQUEST_MAGIC)?;
        match bytes[40..] {
            [1, 0, 0, 0] => Ok(Self::Status),
            [2, 0, 0, 0] => Ok(Self::LaunchTheLab),
            [3, 0, 0, 0] => Ok(Self::PcvrReady),
            _ => Err(super::invalid(
                "unknown game request or invalid reserved bytes",
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Reply {
    Ready = 1,
    SteamMissing = 2,
    SteamVrMissing = 3,
    TheLabMissing = 4,
    LaunchAccepted = 5,
    LaunchFailed = 6,
    Busy = 7,
    LaunchQueued = 8,
    NoPending = 9,
}

impl Reply {
    pub fn to_bytes(self) -> [u8; REPLY_LEN] {
        let mut bytes = [0; REPLY_LEN];
        bytes[..8].copy_from_slice(&REPLY_MAGIC);
        bytes[8] = self as u8;
        bytes
    }

    pub fn from_bytes(bytes: &[u8; REPLY_LEN]) -> io::Result<Self> {
        if bytes[..8] != REPLY_MAGIC || bytes[9..] != [0; 3] {
            return Err(super::invalid("invalid game reply preamble"));
        }
        match bytes[8] {
            1 => Ok(Self::Ready),
            2 => Ok(Self::SteamMissing),
            3 => Ok(Self::SteamVrMissing),
            4 => Ok(Self::TheLabMissing),
            5 => Ok(Self::LaunchAccepted),
            6 => Ok(Self::LaunchFailed),
            7 => Ok(Self::Busy),
            8 => Ok(Self::LaunchQueued),
            9 => Ok(Self::NoPending),
            _ => Err(super::invalid("unknown game reply")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticated_requests_reject_other_protocols_and_payloads() {
        let token = [0xAB; 32];
        for request in [Request::Status, Request::LaunchTheLab, Request::PcvrReady] {
            let bytes = request.to_bytes(&token);
            assert_eq!(Request::from_bytes(&bytes, &token).unwrap(), request);
            assert_eq!(
                Request::from_bytes(&bytes, &[0; 32]).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
            let mut wrong_domain = bytes;
            wrong_domain[..8].copy_from_slice(&crate::VIDEO_AUTH_MAGIC);
            assert!(Request::from_bytes(&wrong_domain, &token).is_err());
            wrong_domain[..8].copy_from_slice(b"OSXG0001");
            assert!(Request::from_bytes(&wrong_domain, &token).is_err());
            for index in 40..REQUEST_LEN {
                let mut malformed = bytes;
                malformed[index] = 255;
                assert!(Request::from_bytes(&malformed, &token).is_err());
            }
        }
    }

    #[test]
    fn all_replies_roundtrip_and_reject_unrecognized_values() {
        for reply in [
            Reply::Ready,
            Reply::SteamMissing,
            Reply::SteamVrMissing,
            Reply::TheLabMissing,
            Reply::LaunchAccepted,
            Reply::LaunchFailed,
            Reply::Busy,
            Reply::LaunchQueued,
            Reply::NoPending,
        ] {
            let bytes = reply.to_bytes();
            assert_eq!(Reply::from_bytes(&bytes).unwrap(), reply);
            for index in [0, 8, 9, 10, 11] {
                let mut malformed = bytes;
                malformed[index] = 255;
                assert!(Reply::from_bytes(&malformed).is_err());
            }
        }
    }
}
