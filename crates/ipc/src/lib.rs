//! Requests to the process that owns a NanoKVM-USB (ADR 0003): JSON-RPC 2.0,
//! one message per line. [`serve`] and [`Client`] work over any stream;
//! [`local`] has those between the processes of one user.

pub mod local;
mod rpc;

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

pub use rpc::{Client, Error, serve};

/// Both ends must have the same one.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A stream with another process at its other end.
pub trait Connection: Read + Write {
    /// Whether the other end is closed, such as by a process that was killed.
    fn gone(&self) -> bool;
}

/// Whether nobody waits for the result of a request any more.
pub type Gone<'a> = &'a dyn Fn() -> bool;

/// The process that has the device. The errors are for the person who asked.
pub trait Owner: Send + Sync {
    fn about(&self) -> About;
    /// `shrink` times smaller, at least 1.
    fn screenshot(&self, region: Option<Region>, shrink: u32) -> Result<Screenshot, String>;
    /// Returns once the target's keyboard chip took all of it. No other input
    /// comes between the steps. Then waits if asked to; nothing is sent if that
    /// cannot be done. What is left is not sent once the caller is `gone`.
    /// [`Step::ReleaseAll`] alone also ends the input that others are sending.
    fn input(&self, steps: Vec<Step>, then: Option<Wait>, gone: Gone) -> Result<Acted, String>;
    /// Like [`Owner::input`].
    fn type_text(&self, text: &str, then: Option<Wait>, gone: Gone) -> Result<Acted, String>;
    /// Use the target's keyboard chip again.
    fn connect(&self) -> Result<(), String>;
    /// Let go of every key, and leave the keyboard chip to other programs.
    fn disconnect(&self) -> Result<(), String>;
    fn modes(&self) -> Result<Modes, String>;
    /// Capture in the mode nearest to `wanted`. Returns it once the stream
    /// runs in it.
    fn use_mode(&self, wanted: WantedMode) -> Result<Mode, String>;
    /// Change the picture settings, which are kept for the next owner of this
    /// device. An empty change only asks. Returns what is set then.
    fn picture(&self, change: PictureChange) -> Result<Picture, String>;
    /// Let the input of the person at the window through to the target, or
    /// not. Once it is off, nothing is down because of the window.
    fn window_input(&self, on: bool) -> Result<(), String>;
    /// An error once the caller is `gone`.
    fn wait(&self, wait: Wait, gone: Gone) -> Result<Waited, String>;
    /// For the diagnostic values: the caller read the text in the picture.
    fn reading(&self, reading: Reading) -> Result<(), String>;
    /// Diagnostic values by name (ADR 0002).
    fn state(&self) -> Result<serde_json::Value, String>;
}

/// A step of reading the text in the picture (ADR 0006). Neither what was read nor what
/// is looked for, as both can be secret and the values are saved in reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reading {
    /// The models are ready.
    Opened {
        /// To wait for a text, or only to print what is there.
        wait: bool,
        korean: bool,
        ms: u64,
    },
    /// A picture was read.
    Looked {
        /// All of it, not only what changed.
        first: bool,
        ms: u64,
        lines_read: u64,
        lines_kept: u64,
        /// Bytes that the reading process used at most, if its system tells.
        peak: Option<u64>,
    },
    Waited {
        found: bool,
        ms: u64,
        pictures: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    pub version: String,
    pub pid: u32,
    /// The device in use, if there is one.
    pub device: Option<DeviceName>,
    /// The device that it wants to use, while it has none in use.
    pub wanted: Option<WantedDevice>,
    /// In words.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceName {
    pub serial: Option<String>,
    /// USB bus and ports.
    pub place: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WantedDevice {
    pub serial: Option<String>,
    /// USB bus and ports, if it is certain that it is the one there: two can have one
    /// serial number.
    pub place: Option<String>,
}

/// Pixels, from the top left corner of what it is a part of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    /// Where the target's picture is in the captured frame.
    pub picture: Region,
    /// The picture, or the region of it that was asked for.
    #[serde(with = "base64_text")]
    pub png: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// A usage of the HID keyboard page.
    Key {
        usage: u8,
        down: bool,
    },
    Button {
        button: Button,
        down: bool,
    },
    /// To a pixel of the target's picture.
    MoveTo {
        x: u32,
        y: u32,
    },
    MoveBy {
        dx: i32,
        dy: i32,
    },
    /// Notches; positive is up.
    Wheel(i8),
    ReleaseAll,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acted {
    /// Where the target's picture was in the captured frame, if a step was to
    /// a pixel of it.
    pub picture: Option<Region>,
    /// How the wait after it ended, if there was one.
    pub waited: Option<Waited>,
    /// The target did not see the keyboard and mouse when the input was sent, as far as
    /// the owner knows. One that sleeps may still wake from it.
    #[serde(default)]
    pub unseen: bool,
}

/// A capture mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Modes {
    pub current: Mode,
    /// All that the device has.
    pub modes: Vec<Mode>,
}

/// How the device changes the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    /// Added to the brightness of every pixel.
    pub brightness: i8,
    /// 128 changes nothing.
    pub contrast: u8,
    /// 128 changes nothing, 0 is grey.
    pub saturation: u8,
    /// 256ths of a turn.
    pub hue: u8,
    pub sharpness: Sharpness,
    /// Off, the edges of colours are softer.
    pub colour_processing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sharpness {
    Off,
    /// 64 changes nothing, less is softer.
    Strength(u8),
}

/// The values of a [`Picture`] to change; the others stay.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureChange {
    /// Start from the picture as the target sends it, as near as the device can.
    pub reset: bool,
    pub brightness: Option<i8>,
    pub contrast: Option<u8>,
    pub saturation: Option<u8>,
    pub hue: Option<u8>,
    pub sharpness: Option<Sharpness>,
    pub colour_processing: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WantedMode {
    pub width: u32,
    pub height: u32,
    /// The usual rate of this size if there is none.
    pub fps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub condition: Condition,
    /// Each is judged by itself; all of the target's picture if there is none.
    pub regions: Vec<Watched>,
    /// Compared in no region.
    pub ignored: Vec<Region>,
    /// That of the picture where there are no regions.
    pub tolerance: f64,
    pub timeout_ms: u64,
    pub keep: Keep,
    /// What is kept is this many times smaller in both directions.
    pub shrink: u32,
}

/// What to return of the last picture that was compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    Nothing,
    Picture,
    Part(Region),
    /// The first of [`Waited::changed`], or all of the picture if there is none.
    Changed,
}

/// How a wait ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Met,
    /// [`Condition::Settled`]: nothing has changed.
    Unchanged,
    /// The time was over. `moved`: where the picture changed last, if it had to
    /// come to rest.
    Over {
        moved: Vec<Region>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waited {
    pub ended: Ended,
    /// What was asked for, if there was one.
    pub last: Option<Screenshot>,
    /// Where the last picture is not as before, for [`Condition::Settled`], or not as
    /// the PNG, for [`Condition::Differs`]: a few boxes, the largest first.
    pub changed: Vec<Region>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Watched {
    pub region: Region,
    /// Share of the pixels compared that may differ without counting, 0 to 1.
    pub tolerance: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Looks like this PNG.
    Matches(#[serde(with = "base64_text")] Vec<u8>),
    /// No longer looks like this PNG, and has not changed for this many
    /// milliseconds.
    Differs {
        #[serde(with = "base64_text")]
        png: Vec<u8>,
        still_ms: u64,
        /// It is all of a picture that the owner gave, which can have another size by now.
        /// Without this, a PNG of a size that no picture has is an error.
        #[serde(default)]
        whole: bool,
    },
    /// Has not changed for this many milliseconds.
    Stable(u64),
    /// Has changed since the start, or since the input that it comes with, and then
    /// not for this many milliseconds.
    Settled {
        still_ms: u64,
        /// The wait is over if nothing at all has changed for so long.
        within_ms: Option<u64>,
    },
}

mod base64_text {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(d)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}
