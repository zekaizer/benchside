//! The HID reports the chip sends to the target.

/// Absolute positions span `0..=POSITION_MAX` on both axes.
pub const POSITION_MAX: u16 = 4095;

/// One keyboard or mouse report. The state of every key and button is in it,
/// so a later report makes up for a lost one; motion and wheel are steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    Keyboard(Keyboard),
    /// The pointer at a place on the target's screen.
    Absolute {
        buttons: Buttons,
        x: u16,
        y: u16,
        wheel: i8,
    },
    /// The pointer moved by a step.
    Relative {
        buttons: Buttons,
        dx: i8,
        dy: i8,
        wheel: i8,
    },
}

impl Report {
    /// The chip's command and its data.
    pub(crate) fn command(self) -> (u8, Vec<u8>) {
        match self {
            Report::Keyboard(k) => {
                let [a, b, c, d, e, f] = k.keys;
                (0x02, vec![k.modifiers, 0, a, b, c, d, e, f])
            }
            Report::Absolute {
                buttons,
                x,
                y,
                wheel,
            } => {
                let [x0, x1] = x.min(POSITION_MAX).to_le_bytes();
                let [y0, y1] = y.min(POSITION_MAX).to_le_bytes();
                (0x04, vec![0x02, buttons.0, x0, x1, y0, y1, wheel as u8])
            }
            Report::Relative {
                buttons,
                dx,
                dy,
                wheel,
            } => (0x05, vec![0x01, buttons.0, dx as u8, dy as u8, wheel as u8]),
        }
    }
}

/// The keys that are down: the modifiers and up to six others.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Keyboard {
    modifiers: u8,
    /// Usages of the keys that are down, then zeros.
    keys: [u8; 6],
}

/// Six other keys are already down.
#[derive(Debug, PartialEq, Eq)]
pub struct Full;

impl Keyboard {
    /// `usage` is of the HID keyboard page. Whether it was up before.
    pub fn press(&mut self, usage: u8) -> Result<bool, Full> {
        if let Some(bit) = modifier(usage) {
            let before = self.modifiers;
            self.modifiers |= bit;
            return Ok(self.modifiers != before);
        }
        if self.keys.contains(&usage) {
            return Ok(false);
        }
        *self.keys.iter_mut().find(|k| **k == 0).ok_or(Full)? = usage;
        Ok(true)
    }

    /// Whether `usage` was down before.
    pub fn release(&mut self, usage: u8) -> bool {
        if let Some(bit) = modifier(usage) {
            let before = self.modifiers;
            self.modifiers &= !bit;
            return self.modifiers != before;
        }
        let Some(at) = self.keys.iter().position(|k| *k == usage) else {
            return false;
        };
        self.keys.copy_within(at + 1.., at);
        self.keys[5] = 0;
        true
    }
}

/// The bit of a modifier key; usages 0xE0 to 0xE7 are modifiers.
fn modifier(usage: u8) -> Option<u8> {
    (0xE0..=0xE7).contains(&usage).then(|| 1 << (usage - 0xE0))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

/// The mouse buttons that are down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Buttons(u8);

impl Buttons {
    pub const NONE: Buttons = Buttons(0);

    /// Whether that changed anything.
    pub fn set(&mut self, button: Button, down: bool) -> bool {
        let bit = 1 << button as u8;
        let before = self.0;
        if down {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
        self.0 != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_have_a_byte_of_their_own() {
        let mut k = Keyboard::default();
        for usage in [0xE1, 0xE6, 0x04] {
            assert_eq!(k.press(usage), Ok(true));
        }
        let (command, data) = Report::Keyboard(k).command();
        assert_eq!((command, data), (0x02, vec![0x42, 0, 4, 0, 0, 0, 0, 0]));
        assert!(k.release(0xE1));
        assert!(!k.release(0xE1));
        assert_eq!(Report::Keyboard(k).command().1[0], 0x40);
    }

    #[test]
    fn six_keys_can_be_down() {
        let mut k = Keyboard::default();
        for usage in 0x04..0x0A {
            assert_eq!(k.press(usage), Ok(true));
        }
        assert_eq!(k.press(0x0A), Err(Full));
        assert_eq!(k.press(0x04), Ok(false), "it is down already");
        assert!(k.release(0x05));
        assert_eq!(
            Report::Keyboard(k).command().1,
            [0, 0, 4, 6, 7, 8, 9, 0],
            "the others move up"
        );
        assert!(!k.release(0x05));
    }

    #[test]
    fn mouse_reports() {
        let mut buttons = Buttons::NONE;
        assert!(buttons.set(Button::Left, true));
        assert!(!buttons.set(Button::Left, true));
        let absolute = Report::Absolute {
            buttons,
            x: 0x0123,
            y: 5000,
            wheel: -1,
        };
        assert_eq!(
            absolute.command(),
            (0x04, vec![2, 1, 0x23, 0x01, 0xFF, 0x0F, 0xFF])
        );
        assert!(buttons.set(Button::Left, false));
        assert!(buttons.set(Button::Right, true));
        let relative = Report::Relative {
            buttons,
            dx: -3,
            dy: 4,
            wheel: 1,
        };
        assert_eq!(relative.command(), (0x05, vec![1, 2, 0xFD, 4, 1]));
    }
}
