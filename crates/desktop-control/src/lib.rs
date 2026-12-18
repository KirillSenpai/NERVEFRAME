// SPDX-License-Identifier: MIT OR Apache-2.0
//! Standalone authenticated desktop input. Parsing/tests never inject OS input.
//! Run a server and its backend on a dedicated worker, outside the XR loop.
pub mod coords;
pub mod protocol;
pub mod server;
pub mod state;
#[cfg(windows)]
pub mod windows;

use protocol::InputEvent;
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendErrorKind {
    AccessDenied,
    Unavailable,
    InjectionFailed,
}
#[derive(Clone, Debug)]
pub struct BackendError {
    pub kind: BackendErrorKind,
    pub operation: &'static str,
    pub os_code: Option<i32>,
}
impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}: {} (OS error {:?})",
            self.kind, self.operation, self.os_code
        )?;
        if self.kind == BackendErrorKind::InjectionFailed {
            write!(f,"; SendInput may be blocked by integrity/UIPI; Windows does not identify that cause reliably")?;
        }
        Ok(())
    }
}
impl std::error::Error for BackendError {}

/// The backend must return success only after accepting the entire event and
/// must not panic. No file/process/shell operation is represented by this API.
pub trait InputBackend {
    fn check_access(&mut self) -> Result<(), BackendError>;
    fn inject(&mut self, event: InputEvent) -> Result<(), BackendError>;
}
