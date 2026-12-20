//! Names of keys on the command line.

use std::str::FromStr;

use device::text;

/// Usages of keys that are pressed together, written `ctrl+alt+del`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chord(pub Vec<u8>);

impl FromStr for Chord {
    type Err = String;

    fn from_str(text: &str) -> Result<Chord, String> {
        // The key `+` at the end, not an empty name.
        if text == "+" || text.ends_with("++") {
            return Err(unknown("+"));
        }
        let usage = |name: &str| usage(name).ok_or_else(|| unknown(name));
        text.split('+')
            .map(usage)
            .collect::<Result<_, _>>()
            .map(Chord)
    }
}

/// The usage of the key called `name`, in any case. A character that needs no
/// Shift on a US keyboard is the name of its key.
fn usage(name: &str) -> Option<u8> {
    let name = name.to_lowercase();
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        let visible = !c.is_whitespace() && !c.is_control();
        return text::key(c)
            .filter(|(_, shift)| visible && !shift)
            .map(|(usage, _)| usage);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        return match n {
            1..=12 => Some(0x39 + n),
            13..=24 => Some(0x5B + n),
            _ => None,
        };
    }
    if let Some(digit) = name.strip_prefix("kp")
        && let [digit @ b'0'..=b'9'] = digit.as_bytes()
    {
        return Some(match digit - b'0' {
            0 => 0x62,
            n => 0x58 + n,
        });
    }
    let named = NAMED.iter().find(|(names, _)| names.contains(&&*name));
    named.map(|(_, usage)| *usage)
}

/// Keys with a name of more than one character, except F1 to F24 and the digits of the
/// keypad.
const NAMED: [(&[&str], u8); 37] = [
    (&["enter", "return"], 0x28),
    (&["esc", "escape"], 0x29),
    (&["backspace"], 0x2A),
    (&["tab"], 0x2B),
    (&["space"], 0x2C),
    (&["capslock"], 0x39),
    (&["printscreen"], 0x46),
    (&["scrolllock"], 0x47),
    (&["pause"], 0x48),
    (&["insert", "ins"], 0x49),
    (&["home"], 0x4A),
    (&["pageup"], 0x4B),
    (&["delete", "del"], 0x4C),
    (&["end"], 0x4D),
    (&["pagedown"], 0x4E),
    (&["right"], 0x4F),
    (&["left"], 0x50),
    (&["down"], 0x51),
    (&["up"], 0x52),
    (&["numlock"], 0x53),
    (&["menu"], 0x65),
    (&["ctrl", "control"], 0xE0),
    (&["shift"], 0xE1),
    (&["alt", "option"], 0xE2),
    (&["win", "cmd", "super", "meta"], 0xE3),
    (&["rightctrl"], 0xE4),
    (&["rightshift"], 0xE5),
    (&["rightalt", "altgr"], 0xE6),
    (&["rightwin", "rightcmd"], 0xE7),
    (&["hangul", "lang1"], 0x90),
    (&["hanja", "lang2"], 0x91),
    (&["kpdivide"], 0x54),
    (&["kpmultiply"], 0x55),
    (&["kpsubtract"], 0x56),
    (&["kpadd"], 0x57),
    (&["kpenter"], 0x58),
    (&["kpdecimal"], 0x63),
];

/// What is wrong with `name`, and how to write it if that is clear.
fn unknown(name: &str) -> String {
    let joined = name.replace('-', "+");
    if joined != name && joined.parse::<Chord>().is_ok() {
        return format!("keys are joined with +: `{}`", joined.to_lowercase());
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && let Some((usage, true)) = text::key(c)
        && let Some(plain) = (' '..='~').find(|&p| text::key(p) == Some((usage, false)))
    {
        return format!("{c:?} needs Shift: write `shift+{plain}`");
    }
    format!("no key is called {name:?}; `benchside key --help` lists the names")
}

/// The names of the keys, for the help.
pub fn names() -> String {
    let mut text = String::from(
        "Keys:\n  a to z, 0 to 9 and - = [ ] \\ ; ' ` , . /\n  f1 to f24\n  kp0 to kp9 on the keypad\n",
    );
    let mut line = String::from(" ");
    for (names, _) in NAMED {
        let name = names.join("|");
        if line.len() + name.len() > 76 {
            text += &line;
            text += "\n";
            line = " ".into();
        }
        line = line + " " + &name;
    }
    text += &line;
    text += "\n\nA character that needs Shift is written with it: `shift+=` is a +.";
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_by_their_names() {
        let chord = |text: &str| text.parse::<Chord>().map(|c| c.0);
        assert_eq!(chord("ctrl+alt+del"), Ok(vec![0xE0, 0xE2, 0x4C]));
        assert_eq!(chord("Ctrl+C"), Ok(vec![0xE0, 0x06]));
        assert_eq!(chord("f1"), Ok(vec![0x3A]));
        assert_eq!(chord("f12"), Ok(vec![0x45]));
        assert_eq!(chord("f13"), Ok(vec![0x68]));
        assert_eq!(chord("f24"), Ok(vec![0x73]));
        assert_eq!(chord("f"), Ok(vec![0x09]));
        let keypad = "kp0+kp1+kp9+kpdecimal+kpenter+kpadd+kpsubtract+kpmultiply+kpdivide";
        let usages = vec![0x62, 0x59, 0x61, 0x63, 0x58, 0x57, 0x56, 0x55, 0x54];
        assert_eq!(chord(keypad), Ok(usages));
        assert!(names().contains("kp0 to kp9"));
        assert_eq!(chord("/"), Ok(vec![0x38]));
    }

    #[test]
    fn an_error_says_how_to_write_it() {
        for (wrong, right) in [
            ("ctrl-c", "`ctrl+c`"),
            ("Ctrl-Alt-Del", "`ctrl+alt+del`"),
            ("ctrl++", "`shift+=`"),
            ("+", "`shift+=`"),
            ("?", "`shift+/`"),
            ("ctrl+_", "`shift+-`"),
            ("kontrol", "`benchside key --help`"),
            ("ctrl+", "`benchside key --help`"),
        ] {
            let why = wrong.parse::<Chord>().unwrap_err();
            assert!(why.contains(right), "{wrong}: {why}");
        }
    }

    #[test]
    fn what_is_no_key_is_an_error() {
        for bad in [
            "", "ctrl+", "+", "f0", "f25", "kp10", "kp", "kp00", "?", "kontrol", " ", "\n", "한",
        ] {
            assert!(bad.parse::<Chord>().is_err(), "{bad:?}");
        }
    }
}
