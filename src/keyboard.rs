// SPDX-License-Identifier: MIT OR Apache-2.0
//! Input state and hit testing for the controller-operated spatial keyboard.
use openstreamxr_desktop_control::protocol::InputEvent;

const PRESS_THRESHOLD: f32 = 0.65;
const RELEASE_THRESHOLD: f32 = 0.4;
const LEFT_SHIFT: u16 = 0xa0;
const LEFT_CTRL: u16 = 0xa2;
const LEFT_ALT: u16 = 0xa4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyLabel {
    Char(char),
    Text(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyVisual {
    pub index: usize,
    /// [x, y, width, height] in top-left normalized panel coordinates.
    pub rect: [f32; 4],
    pub label: KeyLabel,
    pub active: bool,
}

#[derive(Clone, Copy, Default)]
struct Modifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
}

impl Modifiers {
    fn shortcut(self) -> bool {
        self.ctrl || self.alt
    }

    fn chord(self, vk: u16) -> Vec<InputEvent> {
        let modifiers = [
            self.ctrl.then_some(LEFT_CTRL),
            self.alt.then_some(LEFT_ALT),
            self.shift.then_some(LEFT_SHIFT),
        ];
        let key = |vk, down| InputEvent::Key { vk, down };
        let mut events = Vec::with_capacity(2 + 2 * modifiers.iter().flatten().count());
        events.extend(modifiers.into_iter().flatten().map(|vk| key(vk, true)));
        events.extend([key(vk, true), key(vk, false)]);
        events.extend(
            modifiers
                .into_iter()
                .rev()
                .flatten()
                .map(|vk| key(vk, false)),
        );
        events
    }
}

#[derive(Default)]
pub struct Keyboard {
    russian: bool,
    symbols: bool,
    modifiers: Modifiers,
    hovered: Option<usize>,
    epoch: Option<u64>,
    armed: bool,
    trigger_down: bool,
    just_activated: bool,
}

impl Keyboard {
    pub fn keys(&self) -> impl Iterator<Item = KeyVisual> + '_ {
        slots().map(move |(index, rect, action)| KeyVisual {
            index,
            rect,
            label: self.label(action),
            active: match action {
                Action::Shift => self.modifiers.shift,
                Action::Ctrl => self.modifiers.ctrl,
                Action::Alt => self.modifiers.alt,
                Action::Symbols => self.symbols,
                _ => false,
            },
        })
    }

    /// Stable appearance ID for caching. Hover updates do not change it.
    pub fn layout_revision(&self) -> u64 {
        u64::from(self.russian)
            | (u64::from(self.symbols) << 1)
            | (u64::from(self.modifiers.shift) << 2)
            | (u64::from(self.modifiers.ctrl) << 3)
            | (u64::from(self.modifiers.alt) << 4)
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hovered
    }

    pub fn just_activated(&self) -> bool { self.just_activated }

    /// Call when the keyboard is hidden or input loses focus or tracking.
    pub fn reset_input(&mut self) {
        self.modifiers = Modifiers::default();
        self.hovered = None;
        self.epoch = None;
        self.armed = false;
        self.trigger_down = false;
        self.just_activated = false;
    }

    /// Call every visible frame, even when the ray misses the panel. An
    /// already-held trigger cannot type when it enters the panel or a new epoch.
    pub fn update(
        &mut self,
        uv: Option<[f32; 2]>,
        trigger: f32,
        ready_epoch: Option<u64>,
    ) -> Vec<InputEvent> {
        self.just_activated = false;
        if self.epoch != ready_epoch {
            self.reset_input();
            self.epoch = ready_epoch;
        }
        let hit = uv.and_then(key_at);
        self.hovered = hit.map(|(index, _)| index);
        if ready_epoch.is_none() {
            return Vec::new();
        }
        if !trigger.is_finite() {
            self.reset_input();
            return Vec::new();
        }
        if !self.armed {
            self.armed = trigger < RELEASE_THRESHOLD;
            return Vec::new();
        }
        let threshold = if self.trigger_down {
            RELEASE_THRESHOLD
        } else {
            PRESS_THRESHOLD
        };
        let pressed = trigger >= threshold;
        let rising = pressed && !self.trigger_down;
        self.trigger_down = pressed;
        if rising && let Some((_, action)) = hit {
            self.just_activated = true;
            return self.activate(action);
        }
        Vec::new()
    }

    fn label(&self, action: Action) -> KeyLabel {
        match action {
            Action::Printable(printable) => KeyLabel::Char(self.printable_char(printable)),
            Action::Virtual(label, _) => label,
            Action::Shift => KeyLabel::Text("Shift"),
            Action::Ctrl => KeyLabel::Text("Ctrl"),
            Action::Alt => KeyLabel::Text("Alt"),
            Action::Language => KeyLabel::Text(if self.russian { "RU" } else { "EN" }),
            Action::Symbols => KeyLabel::Text(if self.symbols { "ABC" } else { "123" }),
        }
    }

    fn printable_char(&self, printable: Printable) -> char {
        let case = usize::from(self.modifiers.shift);
        // Show the actual physical shortcut key while Ctrl or Alt is armed.
        if self.modifiers.shortcut() {
            return printable.english[case];
        }
        if self.symbols
            && let Some(symbol) = printable.symbol
        {
            return symbol;
        }
        if self.russian {
            printable.russian[case]
        } else {
            printable.english[case]
        }
    }

    fn activate(&mut self, action: Action) -> Vec<InputEvent> {
        let events = match action {
            Action::Printable(printable) if self.modifiers.shortcut() => {
                self.modifiers.chord(printable.vk)
            }
            Action::Printable(printable) => {
                vec![InputEvent::TextScalar(self.printable_char(printable))]
            }
            Action::Virtual(_, vk) => self.modifiers.chord(vk),
            Action::Shift => {
                self.modifiers.shift = !self.modifiers.shift;
                return Vec::new();
            }
            Action::Ctrl => {
                self.modifiers.ctrl = !self.modifiers.ctrl;
                return Vec::new();
            }
            Action::Alt => {
                self.modifiers.alt = !self.modifiers.alt;
                return Vec::new();
            }
            Action::Language => {
                self.russian = !self.russian;
                self.modifiers = Modifiers::default();
                return Vec::new();
            }
            Action::Symbols => {
                self.symbols = !self.symbols;
                self.modifiers = Modifiers::default();
                return Vec::new();
            }
        };
        // A shortcut is one transport batch including every release. No
        // physical modifier is held while the user aims at the next key.
        self.modifiers = Modifiers::default();
        events
    }
}

#[derive(Clone, Copy)]
struct Printable {
    vk: u16,
    english: [char; 2],
    russian: [char; 2],
    symbol: Option<char>,
}

#[derive(Clone, Copy)]
enum Action {
    Printable(Printable),
    Virtual(KeyLabel, u16),
    Shift,
    Ctrl,
    Alt,
    Language,
    Symbols,
}

#[derive(Clone, Copy)]
struct Slot {
    units: f32,
    action: Action,
}

const fn slot(units: f32, action: Action) -> Slot {
    Slot { units, action }
}

const fn printable(vk: u16, english: [char; 2], russian: [char; 2], symbol: Option<char>) -> Slot {
    slot(
        1.0,
        Action::Printable(Printable {
            vk,
            english,
            russian,
            symbol,
        }),
    )
}

const fn key(units: f32, label: &'static str, vk: u16) -> Slot {
    slot(units, Action::Virtual(KeyLabel::Text(label), vk))
}

const fn arrow(label: char, vk: u16) -> Slot {
    slot(1.0, Action::Virtual(KeyLabel::Char(label), vk))
}

const ROWS: [&[Slot]; 5] = [
    &[
        key(1.10, "Esc", 0x1b),
        printable(0xc0, ['`', '~'], ['ё', 'Ё'], None),
        printable(b'1' as u16, ['1', '!'], ['1', '!'], None),
        printable(b'2' as u16, ['2', '@'], ['2', '"'], None),
        printable(b'3' as u16, ['3', '#'], ['3', '№'], None),
        printable(b'4' as u16, ['4', '$'], ['4', ';'], None),
        printable(b'5' as u16, ['5', '%'], ['5', '%'], None),
        printable(b'6' as u16, ['6', '^'], ['6', ':'], None),
        printable(b'7' as u16, ['7', '&'], ['7', '?'], None),
        printable(b'8' as u16, ['8', '*'], ['8', '*'], None),
        printable(b'9' as u16, ['9', '('], ['9', '('], None),
        printable(b'0' as u16, ['0', ')'], ['0', ')'], None),
        printable(0xbd, ['-', '_'], ['-', '_'], None),
        printable(0xbb, ['=', '+'], ['=', '+'], None),
        key(1.45, "Back", 0x08),
    ],
    &[
        key(1.25, "Tab", 0x09),
        printable(b'Q' as u16, ['q', 'Q'], ['й', 'Й'], Some('@')),
        printable(b'W' as u16, ['w', 'W'], ['ц', 'Ц'], Some('#')),
        printable(b'E' as u16, ['e', 'E'], ['у', 'У'], Some('$')),
        printable(b'R' as u16, ['r', 'R'], ['к', 'К'], Some('%')),
        printable(b'T' as u16, ['t', 'T'], ['е', 'Е'], Some('^')),
        printable(b'Y' as u16, ['y', 'Y'], ['н', 'Н'], Some('&')),
        printable(b'U' as u16, ['u', 'U'], ['г', 'Г'], Some('*')),
        printable(b'I' as u16, ['i', 'I'], ['ш', 'Ш'], Some('(')),
        printable(b'O' as u16, ['o', 'O'], ['щ', 'Щ'], Some(')')),
        printable(b'P' as u16, ['p', 'P'], ['з', 'З'], Some('_')),
        printable(0xdb, ['[', '{'], ['х', 'Х'], Some('+')),
        printable(0xdd, [']', '}'], ['ъ', 'Ъ'], Some('{')),
        printable(0xdc, ['\\', '|'], ['\\', '/'], Some('}')),
        key(1.15, "Del", 0x2e),
    ],
    &[
        slot(1.30, Action::Ctrl),
        printable(b'A' as u16, ['a', 'A'], ['ф', 'Ф'], Some('!')),
        printable(b'S' as u16, ['s', 'S'], ['ы', 'Ы'], Some('"')),
        printable(b'D' as u16, ['d', 'D'], ['в', 'В'], Some('\'')),
        printable(b'F' as u16, ['f', 'F'], ['а', 'А'], Some(':')),
        printable(b'G' as u16, ['g', 'G'], ['п', 'П'], Some(';')),
        printable(b'H' as u16, ['h', 'H'], ['р', 'Р'], Some('<')),
        printable(b'J' as u16, ['j', 'J'], ['о', 'О'], Some('>')),
        printable(b'K' as u16, ['k', 'K'], ['л', 'Л'], Some('[')),
        printable(b'L' as u16, ['l', 'L'], ['д', 'Д'], Some(']')),
        printable(0xba, [';', ':'], ['ж', 'Ж'], Some('=')),
        printable(0xde, ['\'', '"'], ['э', 'Э'], Some('|')),
        key(2.0, "Enter", 0x0d),
    ],
    &[
        slot(1.90, Action::Shift),
        printable(b'Z' as u16, ['z', 'Z'], ['я', 'Я'], Some('~')),
        printable(b'X' as u16, ['x', 'X'], ['ч', 'Ч'], Some('`')),
        printable(b'C' as u16, ['c', 'C'], ['с', 'С'], Some('\\')),
        printable(b'V' as u16, ['v', 'V'], ['м', 'М'], Some('/')),
        printable(b'B' as u16, ['b', 'B'], ['и', 'И'], Some('?')),
        printable(b'N' as u16, ['n', 'N'], ['т', 'Т'], Some(',')),
        printable(b'M' as u16, ['m', 'M'], ['ь', 'Ь'], Some('.')),
        printable(0xbc, [',', '<'], ['б', 'Б'], Some('№')),
        printable(0xbe, ['.', '>'], ['ю', 'Ю'], Some('€')),
        printable(0xbf, ['/', '?'], ['.', ','], Some('₽')),
        key(1.10, "Home", 0x24),
        key(1.10, "End", 0x23),
    ],
    &[
        slot(1.35, Action::Symbols),
        slot(1.25, Action::Language),
        slot(1.45, Action::Alt),
        key(6.5, "Space", 0x20),
        arrow('←', 0x25),
        arrow('↑', 0x26),
        arrow('↓', 0x28),
        arrow('→', 0x27),
    ],
];

fn slots() -> impl Iterator<Item = (usize, [f32; 4], Action)> {
    const UNIT: f32 = 0.96 / 15.55;
    const ROW_HEIGHT: f32 = 0.88 / ROWS.len() as f32;
    ROWS.into_iter()
        .enumerate()
        .flat_map(|(row, keys)| {
            let width = keys.iter().map(|key| key.units).sum::<f32>() * UNIT;
            let y = 0.10 + row as f32 * ROW_HEIGHT;
            keys.iter().scan((1.0 - width) * 0.5, move |x, key| {
                let width = key.units * UNIT;
                let rect = [*x + 0.003, y, width - 0.006, ROW_HEIGHT - 0.012];
                *x += width;
                Some((rect, key.action))
            })
        })
        .enumerate()
        .map(|(index, (rect, action))| (index, rect, action))
}

fn key_at([u, v]: [f32; 2]) -> Option<(usize, Action)> {
    slots().find_map(|(index, [x, y, w, h], action)| {
        (u >= x && u < x + w && v >= y && v < y + h).then_some((index, action))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openstreamxr_desktop_control::protocol::validate_event;

    fn location(keyboard: &Keyboard, label: KeyLabel) -> Option<[f32; 2]> {
        let [x, y, w, h] = keyboard.keys().find(|key| key.label == label).unwrap().rect;
        Some([x + w * 0.5, y + h * 0.5])
    }

    fn tap(keyboard: &mut Keyboard, label: KeyLabel) -> Vec<InputEvent> {
        let uv = location(keyboard, label);
        assert!(keyboard.update(uv, 0.0, Some(1)).is_empty());
        keyboard.update(uv, 1.0, Some(1))
    }

    #[test]
    fn grid_is_bounded_and_every_key_can_be_targeted() {
        for (index, [x, y, w, h], _) in slots() {
            assert!(x >= 0.0 && y >= 0.10 && w > 0.0 && h > 0.0);
            assert!(x + w <= 1.0 && y + h <= 1.0);
            assert_eq!(
                key_at([x + w * 0.5, y + h * 0.5]).map(|(i, _)| i),
                Some(index)
            );
        }
        assert!(key_at([0.0, 0.0]).is_none());
        assert!(key_at([f32::NAN, 0.2]).is_none());
    }

    #[test]
    fn held_trigger_never_types_on_open_crossing_or_reconnect() {
        let mut keyboard = Keyboard::default();
        let a = location(&keyboard, KeyLabel::Char('a'));
        assert!(keyboard.update(a, 1.0, Some(1)).is_empty());
        keyboard.update(None, 0.0, Some(1));
        assert!(keyboard.update(None, 1.0, Some(1)).is_empty());
        assert!(keyboard.update(a, 1.0, Some(1)).is_empty());
        assert!(keyboard.update(a, 0.5, Some(1)).is_empty());
        assert!(keyboard.update(a, 0.8, Some(1)).is_empty());
        assert!(keyboard.update(a, 1.0, Some(2)).is_empty());
        keyboard.update(a, 0.0, Some(2));
        assert_eq!(
            keyboard.update(a, 0.7, Some(2)),
            [InputEvent::TextScalar('a')]
        );
        assert!(keyboard.update(a, 0.7, Some(2)).is_empty());
    }

    #[test]
    fn text_and_symbols_are_unicode_and_shift_applies_once() {
        let mut keyboard = Keyboard::default();
        let text = KeyLabel::Text;
        let ch = KeyLabel::Char;
        assert_eq!(tap(&mut keyboard, ch('a')), [InputEvent::TextScalar('a')]);
        tap(&mut keyboard, text("EN"));
        tap(&mut keyboard, text("Shift"));
        assert_eq!(tap(&mut keyboard, ch('Ё')), [InputEvent::TextScalar('Ё')]);
        assert_eq!(tap(&mut keyboard, ch('ё')), [InputEvent::TextScalar('ё')]);
        tap(&mut keyboard, text("123"));
        assert_eq!(tap(&mut keyboard, ch('₽')), [InputEvent::TextScalar('₽')]);
        assert_eq!(tap(&mut keyboard, ch('3')), [InputEvent::TextScalar('3')]);
    }

    #[test]
    fn shortcuts_send_complete_physical_chords_even_on_russian_page() {
        let mut keyboard = Keyboard::default();
        let text = KeyLabel::Text;
        let ch = KeyLabel::Char;
        tap(&mut keyboard, text("EN"));
        let russian = keyboard.layout_revision();
        tap(&mut keyboard, text("Ctrl"));
        tap(&mut keyboard, text("Shift"));
        let events = tap(&mut keyboard, ch('C'));
        let key = |vk, down| InputEvent::Key { vk, down };
        assert_eq!(
            events,
            [
                key(LEFT_CTRL, true),
                key(LEFT_SHIFT, true),
                key(b'C' as u16, true),
                key(b'C' as u16, false),
                key(LEFT_SHIFT, false),
                key(LEFT_CTRL, false),
            ]
        );
        assert!(
            events
                .into_iter()
                .all(|event| validate_event(event).is_ok())
        );
        assert_eq!(keyboard.layout_revision(), russian);
        assert_eq!(tap(&mut keyboard, ch('с')), [InputEvent::TextScalar('с')]);
        tap(&mut keyboard, text("Alt"));
        keyboard.reset_input();
        assert_eq!(keyboard.layout_revision(), russian);
    }
}
