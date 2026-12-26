//! Keys of egui as usages of the HID keyboard page.

use eframe::egui::Key::{self, *};

/// Keys whose usages follow each other, with the first one's.
const ROWS: [(u8, &[Key]); 10] = [
    (
        0x04,
        &[
            A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
        ],
    ),
    (
        0x1E,
        &[
            Num1,
            Num2,
            Num3,
            Num4,
            Num5,
            Num6,
            Num7,
            Num8,
            Num9,
            Num0,
            Enter,
            Escape,
            Backspace,
            Tab,
            Space,
            Minus,
            Equals,
            OpenBracket,
            CloseBracket,
            Backslash,
        ],
    ),
    (
        0x33,
        &[
            Semicolon,
            Quote,
            Backtick,
            Comma,
            Period,
            Slash,
            CapsLock,
            F1,
            F2,
            F3,
            F4,
            F5,
            F6,
            F7,
            F8,
            F9,
            F10,
            F11,
            F12,
            PrintScreen,
            ScrollLock,
            Pause,
            Insert,
            Home,
            PageUp,
            Delete,
            End,
            PageDown,
            ArrowRight,
            ArrowLeft,
            ArrowDown,
            ArrowUp,
            NumLock,
        ],
    ),
    // Of the keypad: its key of the top row would need Shift.
    (0x57, &[Plus]),
    (0x64, &[IntlBackslash, Menu, Power]),
    (
        0x68,
        &[F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24],
    ),
    (0x75, &[Help]),
    (0x7B, &[Cut, Copy, Paste]),
    (0x7F, &[AudioVolumeMute, AudioVolumeUp, AudioVolumeDown]),
    (
        0xE0,
        &[
            ControlLeft,
            ShiftLeft,
            AltLeft,
            SuperLeft,
            ControlRight,
            ShiftRight,
            AltRight,
            SuperRight,
        ],
    ),
];

pub fn usage(key: Key) -> Option<u8> {
    // Characters that share a key of a US keyboard, for events without a
    // physical key.
    let key = match key {
        OpenCurlyBracket => OpenBracket,
        CloseCurlyBracket => CloseBracket,
        Pipe => Backslash,
        Colon => Semicolon,
        Questionmark => Slash,
        key => key,
    };
    ROWS.iter().find_map(|(first, keys)| {
        let i = keys.iter().position(|k| *k == key)?;
        Some(first + i as u8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usages_match_the_hid_tables() {
        for (key, expected) in [
            (A, 0x04),
            (Z, 0x1D),
            (Num1, 0x1E),
            (Num0, 0x27),
            (Enter, 0x28),
            (Space, 0x2C),
            (Backslash, 0x31),
            (Semicolon, 0x33),
            (CapsLock, 0x39),
            (F1, 0x3A),
            (F12, 0x45),
            (Pause, 0x48),
            (Delete, 0x4C),
            (ArrowUp, 0x52),
            (NumLock, 0x53),
            (Menu, 0x65),
            (F24, 0x73),
            (Paste, 0x7D),
            (AudioVolumeDown, 0x81),
            (ShiftLeft, 0xE1),
            (SuperRight, 0xE7),
            (Plus, 0x57),
        ] {
            assert_eq!(usage(key), Some(expected), "{key:?}");
        }
        assert_eq!(usage(BrowserBack), None);
    }
}
