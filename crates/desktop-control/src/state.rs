// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::protocol::{canonical_key, validate_event, InputEvent, MouseButton};
use crate::{BackendError, InputBackend};
use std::{fmt, io};

pub const MAX_HELD_KEYS: usize = 32;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldInput {
    Button(MouseButton),
    Key(u16),
}
impl HeldInput {
    fn release(self) -> InputEvent {
        match self {
            Self::Button(button) => InputEvent::Button {
                button,
                down: false,
            },
            Self::Key(vk) => InputEvent::Key { vk, down: false },
        }
    }
}
#[derive(Debug)]
pub enum ApplyError {
    Invalid(io::Error),
    HeldKeyLimit,
    Backend(BackendError),
    Cleanup(CleanupFailure),
}
impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(e) => e.fmt(f),
            Self::HeldKeyLimit => write!(f, "held-key limit reached"),
            Self::Backend(e) => e.fmt(f),
            Self::Cleanup(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for ApplyError {}
#[derive(Debug)]
pub struct CleanupFailure {
    pub remaining: Vec<HeldInput>,
    pub errors: Vec<BackendError>,
}
impl fmt::Display for CleanupFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f,"failed to release {} remote-owned inputs; stop serving and surface the backend access error",self.remaining.len())
    }
}
impl std::error::Error for CleanupFailure {}

#[derive(Default)]
pub struct PressedState {
    held: Vec<HeldInput>,
}
impl PressedState {
    pub fn held(&self) -> &[HeldInput] {
        &self.held
    }
    /// State changes only after backend success. Unowned key/button-up events
    /// are ignored so disconnect cleanup never resets unrelated physical input.
    pub fn apply(
        &mut self,
        mut event: InputEvent,
        backend: &mut impl InputBackend,
    ) -> Result<(), ApplyError> {
        validate_event(event).map_err(ApplyError::Invalid)?;
        if event == InputEvent::ReleaseAll {
            return self.release_all(backend).map_err(ApplyError::Cleanup);
        }
        if event == InputEvent::Heartbeat {
            return Ok(());
        }
        if let InputEvent::Key { vk, down } = event {
            event = InputEvent::Key {
                vk: canonical_key(vk),
                down,
            };
        }
        let transition = match event {
            InputEvent::Key { vk, down } => Some((HeldInput::Key(vk), down)),
            InputEvent::Button { button, down } => Some((HeldInput::Button(button), down)),
            _ => None,
        };
        if let Some((input, down)) = transition {
            let exists = self.held.contains(&input);
            if !down && !exists {
                return Ok(());
            }
            if down && exists && matches!(input, HeldInput::Button(_)) {
                return Ok(());
            }
            if down
                && !exists
                && matches!(input, HeldInput::Key(_))
                && self
                    .held
                    .iter()
                    .filter(|item| matches!(item, HeldInput::Key(_)))
                    .count()
                    >= MAX_HELD_KEYS
            {
                return Err(ApplyError::HeldKeyLimit);
            }
            backend.inject(event).map_err(ApplyError::Backend)?;
            if down && !exists {
                self.held.push(input);
            } else if !down {
                self.held.retain(|item| *item != input);
            }
        } else {
            backend.inject(event).map_err(ApplyError::Backend)?;
        }
        Ok(())
    }
    /// Every release is attempted, in reverse press order. Failed inputs remain
    /// recorded; a caller must not start another session after cleanup failure.
    pub fn release_all(&mut self, backend: &mut impl InputBackend) -> Result<(), CleanupFailure> {
        let mut errors = Vec::new();
        for index in (0..self.held.len()).rev() {
            match backend.inject(self.held[index].release()) {
                Ok(()) => {
                    self.held.remove(index);
                }
                Err(error) => errors.push(error),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(CleanupFailure {
                remaining: self.held.clone(),
                errors,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BackendErrorKind;
    #[derive(Default)]
    struct Fake {
        events: Vec<InputEvent>,
        fail: Option<InputEvent>,
    }
    impl InputBackend for Fake {
        fn check_access(&mut self) -> Result<(), BackendError> {
            Ok(())
        }
        fn inject(&mut self, event: InputEvent) -> Result<(), BackendError> {
            if self.fail == Some(event) {
                return Err(BackendError {
                    kind: BackendErrorKind::AccessDenied,
                    operation: "fake",
                    os_code: Some(5),
                });
            }
            self.events.push(event);
            Ok(())
        }
    }
    #[test]
    fn cleanup_releases_only_accepted_remote_inputs_and_handles_modifier_aliases() {
        let mut state = PressedState::default();
        let mut backend = Fake::default();
        state
            .apply(
                InputEvent::Key {
                    vk: 0x11,
                    down: true,
                },
                &mut backend,
            )
            .unwrap();
        state
            .apply(
                InputEvent::Key {
                    vk: 0xa2,
                    down: true,
                },
                &mut backend,
            )
            .unwrap(); // repeat, one held key
        state
            .apply(
                InputEvent::Button {
                    button: MouseButton::Left,
                    down: true,
                },
                &mut backend,
            )
            .unwrap();
        state
            .apply(
                InputEvent::Key {
                    vk: 0x41,
                    down: false,
                },
                &mut backend,
            )
            .unwrap(); // not owned
        assert_eq!(state.held().len(), 2);
        state.release_all(&mut backend).unwrap();
        assert!(state.held().is_empty());
        assert_eq!(
            &backend.events[3..],
            &[
                InputEvent::Button {
                    button: MouseButton::Left,
                    down: false
                },
                InputEvent::Key {
                    vk: 0xa2,
                    down: false
                }
            ]
        );
    }
    #[test]
    fn failed_down_is_not_owned_and_failed_cleanup_is_visible_and_retained() {
        let event = InputEvent::Key {
            vk: 0x41,
            down: true,
        };
        let mut backend = Fake {
            fail: Some(event),
            ..Default::default()
        };
        let mut state = PressedState::default();
        assert!(state.apply(event, &mut backend).is_err());
        assert!(state.held().is_empty());
        backend.fail = None;
        state.apply(event, &mut backend).unwrap();
        backend.fail = Some(InputEvent::Key {
            vk: 0x41,
            down: false,
        });
        let failure = state.release_all(&mut backend).unwrap_err();
        assert_eq!(failure.remaining, vec![HeldInput::Key(0x41)]);
        backend.fail = None;
        state.release_all(&mut backend).unwrap();
    }
    #[test]
    fn text_is_ephemeral_and_held_keys_are_bounded() {
        let mut state = PressedState::default();
        let mut backend = Fake::default();
        state
            .apply(InputEvent::TextScalar('Я'), &mut backend)
            .unwrap();
        assert!(state.held().is_empty());
        for vk in (0x30..=0x39).chain(0x41..=0x5a).take(MAX_HELD_KEYS) {
            state
                .apply(InputEvent::Key { vk, down: true }, &mut backend)
                .unwrap();
        }
        assert!(matches!(
            state.apply(
                InputEvent::Key {
                    vk: 0x70,
                    down: true
                },
                &mut backend
            ),
            Err(ApplyError::HeldKeyLimit)
        ));
        assert_eq!(state.held().len(), MAX_HELD_KEYS);
    }
}
