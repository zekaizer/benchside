//! The icons of the bar: code points of Tabler Icons. `docs/design.md` says
//! how to add one.

use eframe::egui::{FontFamily, RichText};

pub const FAMILY: &str = "symbols";
pub const SIZE: f32 = 18.0;

pub const KEYBOARD: &str = "\u{ebd6}";
pub const KEYBOARD_OFF: &str = "\u{eea0}";
pub const MOUSE: &str = "\u{eaf9}";
pub const MOUSE_OFF: &str = "\u{f163}";
/// The mouse moves the target's pointer by steps.
pub const STEPS: &str = "\u{f22f}";
pub const LOCKED: &str = "\u{eae2}";
pub const SOUND: &str = "\u{eb51}";
pub const SOUND_LOW: &str = "\u{eb4f}";
pub const SOUND_OFF: &str = "\u{f1c3}";
pub const VIEW: &str = "\u{ed30}";
pub const FILL: &str = "\u{ea27}";
pub const HALF: &str = "\u{ef41}";
pub const SAME: &str = "\u{ef43}";
pub const DOUBLE: &str = "\u{ef44}";
pub const COPY: &str = "\u{ea6f}";
pub const SAVE: &str = "\u{ea54}";
pub const MORE: &str = "\u{ea95}";
pub const FULLSCREEN: &str = "\u{eaea}";
pub const EXIT_FULLSCREEN: &str = "\u{eaf1}";
pub const OPENS_MENU: &str = "\u{ea5f}";
pub const CLOSE: &str = "\u{eb55}";
pub const PANEL: &str = "\u{ead9}";

pub fn symbol(code: &str) -> RichText {
    RichText::new(code)
        .family(FontFamily::Name(FAMILY.into()))
        .size(SIZE)
}
