// SPDX-License-Identifier: MIT OR Apache-2.0
//! Win32 calls are reached only by an explicit backend call, never by tests or
//! construction. No desktop switch, process launch, elevation or UI automation.
use crate::{
    coords::{normalize_uv, Rect},
    protocol::{canonical_key, validate_event, InputEvent, MouseButton, WheelAxis},
    BackendError, BackendErrorKind, InputBackend,
};
use std::{ffi::c_void, mem};

#[derive(Clone, Copy, Debug, Default)]
pub enum CaptureTarget {
    #[default]
    Primary,
    VirtualDesktop,
    Rectangle(Rect),
}
#[derive(Default)]
pub struct WindowsBackend {
    target: CaptureTarget,
}
impl WindowsBackend {
    pub fn new(target: CaptureTarget) -> Self {
        Self { target }
    }
    fn metrics(&self) -> Result<(Rect, Rect), BackendError> {
        // Metrics must be physical pixels. Change only this worker's temporary
        // thread context, restore it immediately, never set process DPI state.
        let previous = unsafe { SetThreadDpiAwarenessContext(-4_isize as *mut c_void) };
        if previous.is_null() {
            return Err(os_error(
                BackendErrorKind::Unavailable,
                "SetThreadDpiAwarenessContext",
            ));
        }
        let _dpi = DpiGuard(previous);
        let desktop = unsafe {
            Rect {
                left: GetSystemMetrics(76),
                top: GetSystemMetrics(77),
                width: GetSystemMetrics(78).try_into().unwrap_or(0),
                height: GetSystemMetrics(79).try_into().unwrap_or(0),
            }
        };
        let target = match self.target {
            CaptureTarget::VirtualDesktop => desktop,
            CaptureTarget::Rectangle(rect) => rect,
            CaptureTarget::Primary => unsafe {
                Rect {
                    left: 0,
                    top: 0,
                    width: GetSystemMetrics(0).try_into().unwrap_or(0),
                    height: GetSystemMetrics(1).try_into().unwrap_or(0),
                }
            },
        };
        target
            .validate()
            .and_then(|_| desktop.validate())
            .map_err(|_| BackendError {
                kind: BackendErrorKind::Unavailable,
                operation: "invalid desktop metrics",
                os_code: None,
            })?;
        Ok((target, desktop))
    }
}

impl InputBackend for WindowsBackend {
    fn check_access(&mut self) -> Result<(), BackendError> {
        unsafe {
            let station = GetProcessWindowStation();
            if station.is_null() {
                return Err(os_error(
                    BackendErrorKind::AccessDenied,
                    "GetProcessWindowStation",
                ));
            }
            let mut flags: UserObjectFlags = mem::zeroed();
            let mut needed = 0;
            if GetUserObjectInformationW(
                station,
                1,
                (&mut flags as *mut UserObjectFlags).cast(),
                mem::size_of::<UserObjectFlags>() as u32,
                &mut needed,
            ) == 0
            {
                return Err(os_error(
                    BackendErrorKind::AccessDenied,
                    "window station flags",
                ));
            }
            if flags.flags & 1 == 0 {
                return Err(BackendError {
                    kind: BackendErrorKind::AccessDenied,
                    operation: "window station is not interactive/visible",
                    os_code: None,
                });
            }
            let input = OpenInputDesktop(0, 0, 1);
            if input.is_null() {
                return Err(os_error(
                    BackendErrorKind::AccessDenied,
                    "OpenInputDesktop (secure/locked desktop is unsupported)",
                ));
            }
            let input = DesktopHandle(input);
            let thread = GetThreadDesktop(GetCurrentThreadId());
            if thread.is_null() {
                return Err(os_error(BackendErrorKind::AccessDenied, "GetThreadDesktop"));
            }
            if object_name(input.0)? != object_name(thread)? {
                return Err(BackendError {
                    kind: BackendErrorKind::AccessDenied,
                    operation:
                        "input desktop differs from this worker desktop; no switching attempted",
                    os_code: None,
                });
            }
        }
        Ok(())
    }
    fn inject(&mut self, event: InputEvent) -> Result<(), BackendError> {
        validate_event(event).map_err(|_| BackendError {
            kind: BackendErrorKind::Unavailable,
            operation: "invalid input event",
            os_code: None,
        })?;
        if matches!(event, InputEvent::Heartbeat | InputEvent::ReleaseAll) {
            return Ok(());
        }
        self.check_access()?;
        let input = match event {
            InputEvent::Move { u, v } => {
                let (target, desktop) = self.metrics()?;
                let [x, y] = normalize_uv(target, desktop, u, v).map_err(|_| BackendError {
                    kind: BackendErrorKind::Unavailable,
                    operation: "capture is outside virtual desktop",
                    os_code: None,
                })?;
                mouse(x, y, 0, 0x0001 | 0x8000 | 0x4000)
            }
            InputEvent::Button { button, down } => {
                let (flag, data) = match button {
                    MouseButton::Left => (if down { 0x0002 } else { 0x0004 }, 0),
                    MouseButton::Right => (if down { 0x0008 } else { 0x0010 }, 0),
                    MouseButton::Middle => (if down { 0x0020 } else { 0x0040 }, 0),
                    MouseButton::X1 => (if down { 0x0080 } else { 0x0100 }, 1),
                    MouseButton::X2 => (if down { 0x0080 } else { 0x0100 }, 2),
                };
                mouse(0, 0, data, flag)
            }
            InputEvent::Wheel { axis, delta } => mouse(
                0,
                0,
                delta as u32,
                if axis == WheelAxis::Vertical {
                    0x0800
                } else {
                    0x1000
                },
            ),
            InputEvent::Key { vk, down } => key(canonical_key(vk), down),
            InputEvent::TextScalar(value) => {
                let batch = unicode_batch(value);
                let sent = send_raw(&batch);
                if sent == batch.len() as u32 {
                    return Ok(());
                }
                let mut failure = os_error(
                    BackendErrorKind::InjectionFailed,
                    "Unicode SendInput batch incomplete",
                );
                if sent > 0 {
                    // A partial batch must not strand a UTF-16 key-down. This
                    // is transient best effort, not persistent Unicode state.
                    let releases: Vec<_> = batch
                        .iter()
                        .copied()
                        .filter(|item| unsafe { item.data.keyboard.flags & 2 != 0 })
                        .collect();
                    if self.check_access().is_err() || send_raw(&releases) != releases.len() as u32
                    {
                        failure.operation =
                            "Unicode batch incomplete and immediate key-up cleanup failed";
                    }
                }
                return Err(failure);
            }
            InputEvent::Heartbeat | InputEvent::ReleaseAll => unreachable!(),
        };
        if send_raw(&[input]) != 1 {
            return Err(os_error(
                BackendErrorKind::InjectionFailed,
                "SendInput rejected event",
            ));
        }
        Ok(())
    }
}

fn os_error(kind: BackendErrorKind, operation: &'static str) -> BackendError {
    BackendError {
        kind,
        operation,
        os_code: Some(unsafe { GetLastError() } as i32),
    }
}
unsafe fn object_name(handle: *mut c_void) -> Result<Vec<u16>, BackendError> {
    let mut buffer = [0_u16; 256];
    let mut needed = 0;
    if unsafe {
        GetUserObjectInformationW(
            handle,
            2,
            buffer.as_mut_ptr().cast(),
            mem::size_of_val(&buffer) as u32,
            &mut needed,
        )
    } == 0
    {
        return Err(os_error(
            BackendErrorKind::AccessDenied,
            "desktop name access",
        ));
    }
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .ok_or(BackendError {
            kind: BackendErrorKind::Unavailable,
            operation: "desktop name exceeds bounded buffer",
            os_code: None,
        })?;
    Ok(buffer[..end].to_vec())
}
struct DesktopHandle(*mut c_void);
impl Drop for DesktopHandle {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.0);
        }
    }
}
struct DpiGuard(*mut c_void);
impl Drop for DpiGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput {
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyboardInput {
    vk: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}
#[repr(C)]
#[derive(Clone, Copy)]
union InputData {
    mouse: MouseInput,
    keyboard: KeyboardInput,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Input {
    kind: u32,
    data: InputData,
}
#[repr(C)]
struct UserObjectFlags {
    inherit: i32,
    reserved: i32,
    flags: u32,
}
fn mouse(x: i32, y: i32, data: u32, flags: u32) -> Input {
    Input {
        kind: 0,
        data: InputData {
            mouse: MouseInput {
                dx: x,
                dy: y,
                data,
                flags,
                time: 0,
                extra: 0,
            },
        },
    }
}
fn key(vk: u16, down: bool) -> Input {
    let extended = matches!(vk,0x21..=0x28|0x2c..=0x2e|0x5b..=0x5d|0x6f|0x90|0xa3|0xa5);
    Input {
        kind: 1,
        data: InputData {
            keyboard: KeyboardInput {
                vk,
                scan: 0,
                flags: u32::from(extended) | if down { 0 } else { 2 },
                time: 0,
                extra: 0,
            },
        },
    }
}
fn unicode_batch(value: char) -> Vec<Input> {
    let mut utf16 = [0; 2];
    let units = value.encode_utf16(&mut utf16);
    let mut inputs = Vec::with_capacity(units.len() * 2);
    for unit in units {
        for flags in [4, 4 | 2] {
            inputs.push(Input {
                kind: 1,
                data: InputData {
                    keyboard: KeyboardInput {
                        vk: 0,
                        scan: *unit,
                        flags,
                        time: 0,
                        extra: 0,
                    },
                },
            });
        }
    }
    inputs
}
fn send_raw(inputs: &[Input]) -> u32 {
    // SAFETY: INPUT uses Win32 layout, the bounded array remains alive, and the
    // size argument is exactly sizeof(INPUT). No pointer is retained by Win32.
    unsafe {
        SetLastError(0);
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            mem::size_of::<Input>() as i32,
        )
    }
}
#[link(name = "user32")]
unsafe extern "system" {
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetThreadDpiAwarenessContext(context: *mut c_void) -> *mut c_void;
    fn GetProcessWindowStation() -> *mut c_void;
    fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> *mut c_void;
    fn CloseDesktop(desktop: *mut c_void) -> i32;
    fn GetThreadDesktop(thread: u32) -> *mut c_void;
    fn GetUserObjectInformationW(
        handle: *mut c_void,
        index: i32,
        buffer: *mut c_void,
        size: u32,
        needed: *mut u32,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn GetLastError() -> u32;
    fn SetLastError(code: u32);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ffi_layout_matches_windows_input_without_calling_windows() {
        assert_eq!(
            mem::size_of::<Input>(),
            if cfg!(target_pointer_width = "64") {
                40
            } else {
                28
            }
        );
        assert_eq!(
            mem::size_of::<KeyboardInput>(),
            if cfg!(target_pointer_width = "64") {
                24
            } else {
                16
            }
        );
        let input = key(0xa3, false);
        assert_eq!(unsafe { input.data.keyboard.flags }, 3);
    }
    #[test]
    fn unicode_plans_are_atomic_utf16_down_up_without_os_injection() {
        for (value, units) in [('Я', vec![0x42f]), ('🦀', vec![0xd83e, 0xdd80])] {
            let batch = unicode_batch(value);
            assert_eq!(batch.len(), units.len() * 2);
            for (index, unit) in units.into_iter().enumerate() {
                let down = unsafe { batch[index * 2].data.keyboard };
                let up = unsafe { batch[index * 2 + 1].data.keyboard };
                assert_eq!((down.vk, down.scan, down.flags), (0, unit, 4));
                assert_eq!((up.vk, up.scan, up.flags), (0, unit, 6));
            }
        }
    }
}
