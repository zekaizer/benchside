//! Text as keystrokes on a US keyboard.

use crate::input::{Action, LEFT_SHIFT};

/// [`strokes`] in one.
pub fn keystrokes(text: &str) -> Result<Vec<Action>, char> {
    strokes(text).map(|strokes| strokes.concat())
}

/// The keystrokes that type each character of `text`, or its first character
/// that a US keyboard has no key for. The first ones let go of every key before.
/// If there are letters, Caps Lock is off from the first to the last: who does not
/// send all of them has to send [`Action::CapsLockBack`].
pub fn strokes(text: &str) -> Result<Vec<Vec<Action>>, char> {
    // Both together are one line break of Windows.
    let text = text.replace("\r\n", "\n");
    let press = |usage, down| Action::Key { usage, down };
    let letters = text.contains(|c: char| c.is_ascii_alphabetic());
    let last = text.chars().count().saturating_sub(1);
    let stroke = |(i, c)| {
        let (usage, shift) = key(c).ok_or(c)?;
        let shift = |down| shift.then_some(press(LEFT_SHIFT, down));
        let first = [
            (i == 0).then_some(Action::ReleaseAll),
            (i == 0 && letters).then_some(Action::CapsLockOff),
        ];
        let end = (i == last && letters).then_some(Action::CapsLockBack);
        let typed = [Some(press(usage, true)), Some(press(usage, false))];
        let all = first.into_iter().chain([shift(true)]).chain(typed);
        Ok(all.chain([shift(false), end]).flatten().collect())
    };
    text.chars().enumerate().map(stroke).collect()
}

/// The usage of the key for `c`, and whether Shift has to be down.
pub fn key(c: char) -> Option<(u8, bool)> {
    /// Usages from 0x1E on; 0x32 is no key of a US keyboard.
    const PLAIN: &str = "1234567890\n\u{1b}\u{8}\t -=[]\\\u{0};'`,./";
    const SHIFTED: &str = "!@#$%^&*()\u{0}\u{0}\u{0}\u{0}\u{0}_+{}|\u{0}:\"~<>?";
    let at = |keys: &str| {
        let i = keys.chars().position(|k| k == c && k != '\0')?;
        Some(0x1E + i as u8)
    };
    match c {
        'a'..='z' => Some((0x04 + (c as u8 - b'a'), false)),
        'A'..='Z' => Some((0x04 + (c as u8 - b'A'), true)),
        _ => at(PLAIN)
            .map(|usage| (usage, false))
            .or_else(|| at(SHIFTED).map(|usage| (usage, true))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_a_us_keyboard() {
        for (c, usage, shift) in [
            ('a', 0x04, false),
            ('Z', 0x1D, true),
            ('1', 0x1E, false),
            ('0', 0x27, false),
            ('!', 0x1E, true),
            ('\n', 0x28, false),
            ('\t', 0x2B, false),
            (' ', 0x2C, false),
            ('_', 0x2D, true),
            ('\\', 0x31, false),
            (';', 0x33, false),
            ('"', 0x34, true),
            ('~', 0x35, true),
            ('?', 0x38, true),
        ] {
            assert_eq!(key(c), Some((usage, shift)), "{c:?}");
        }
        assert_eq!(key('\0'), None);
    }

    #[test]
    fn every_key_is_let_go_of_before_the_next() {
        let key = |usage, down| Action::Key { usage, down };
        let expected = [
            Action::ReleaseAll,
            Action::CapsLockOff,
            key(0x04, true),
            key(0x04, false),
            key(LEFT_SHIFT, true),
            key(0x05, true),
            key(0x05, false),
            key(LEFT_SHIFT, false),
            Action::CapsLockBack,
        ];
        assert_eq!(keystrokes("aB").unwrap(), expected);
        let (a, b) = expected.split_at(4);
        assert_eq!(strokes("aB").unwrap(), [a, b], "by character");
    }

    #[test]
    fn caps_lock_does_not_matter_without_letters() {
        let typed = keystrokes("1!").unwrap();
        assert!(!typed.contains(&Action::CapsLockOff));
        assert!(!typed.contains(&Action::CapsLockBack));
    }

    #[test]
    fn a_line_break_of_windows_is_one_enter() {
        assert_eq!(keystrokes("a\r\nb\r\n"), keystrokes("a\nb\n"));
        assert_eq!(keystrokes("a\rb"), Err('\r'));
    }

    #[test]
    fn text_with_a_character_without_a_key_is_not_typed() {
        assert_eq!(keystrokes("aé가"), Err('é'));
    }
}
