//! What of the window stays from one run to the next.

use device::{Live, Unit};
use eframe::egui::{Context, Theme, ViewportInfo};
use serde::{Deserialize, Serialize};

use super::App;
use super::controls::Mode;
use super::grip::Grip;
use super::view::{Ratio, Size};
use crate::settings::{Scope, Settings, lenient};

/// How a device is shown and driven.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Look {
    #[serde(deserialize_with = "lenient")]
    size: Size,
    #[serde(deserialize_with = "lenient")]
    ratio: Ratio,
    /// Those at the edges of the target's picture are shown.
    #[serde(deserialize_with = "lenient")]
    black_bars: bool,
    #[serde(deserialize_with = "lenient")]
    mouse_by_steps: bool,
    #[serde(deserialize_with = "lenient")]
    hide_bar: bool,
    #[serde(deserialize_with = "lenient")]
    handle: Place,
}

/// The same for every device.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Taste {
    #[serde(deserialize_with = "lenient")]
    pub dark: bool,
    #[serde(deserialize_with = "lenient")]
    pub volume: Volume,
}

/// Where the window was.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placing {
    #[serde(deserialize_with = "lenient")]
    pub window: Spot,
}

/// Where the window is, or was before it filled the screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Spot {
    /// The corner with the edges of the system, in pixels of the whole desktop.
    /// `None` before the first start, and where the system does not tell.
    pub at: Option<(i32, i32)>,
    /// Without the edges, in points.
    pub size: (u16, u16),
    pub maximized: bool,
}

impl Default for Spot {
    fn default() -> Spot {
        Spot {
            at: None,
            size: (1280, 780),
            maximized: false,
        }
    }
}

impl Spot {
    /// What becomes of it with the window as it is now.
    fn seen(&self, window: &ViewportInfo, pixels_per_point: f32) -> Spot {
        if window.minimized == Some(true) || window.fullscreen == Some(true) {
            return self.clone();
        }
        let maximized = window.maximized == Some(true);
        let Some(inner) = window.inner_rect.filter(|_| !maximized) else {
            return Spot {
                maximized,
                ..self.clone()
            };
        };
        let corner = window.outer_rect.map(|r| r.min * pixels_per_point);
        Spot {
            at: corner.map(|c| (c.x.round() as i32, c.y.round() as i32)),
            size: (inner.width().round() as u16, inner.height().round() as u16),
            maximized,
        }
    }
}

/// Of the handle of a hidden bar, in percent of its way from the left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
struct Place(u8);

impl Default for Place {
    fn default() -> Place {
        Place(50)
    }
}

/// In percent. It says nothing about whether the sound is on.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Volume(u8);

impl Default for Volume {
    fn default() -> Volume {
        Volume(100)
    }
}

impl Volume {
    /// `part`: 0 to 1.
    pub fn of(part: f32) -> Volume {
        Volume((part * 100.0).round() as u8)
    }

    /// 0 to 1.
    pub fn part(self) -> f32 {
        f32::from(self.0.min(100)) / 100.0
    }
}

/// What the person calls a device.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Named {
    #[serde(deserialize_with = "lenient")]
    name: String,
}

/// The name of the device with this serial number as it was typed, or nothing.
pub fn typed_name(settings: &Settings, serial: &str) -> String {
    settings.get::<Named>(Scope::Device(serial)).name
}

pub fn set_name(settings: &Settings, serial: &str, name: String) {
    settings.set(Scope::Device(serial), &Named { name });
}

/// The name to show for the device with this serial number, if it has one.
pub fn name_of(settings: &Settings, serial: &str) -> Option<String> {
    let name = typed_name(settings, serial);
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

impl App {
    /// Show `live` as it was shown the last time, once.
    pub(super) fn recall(&mut self, ctx: &Context, live: Option<&Live>) {
        let Some(unit) = live
            .map(|l| &l.unit)
            .filter(|u| self.look_of.as_ref() != Some(*u))
        else {
            return;
        };
        self.look_of = Some(unit.clone());
        let Some(serial) = &unit.serial else {
            return;
        };
        let look: Look = self.settings.get(Scope::Device(serial));
        self.size = look.size;
        self.ratio = look.ratio;
        self.crop_bars = !look.black_bars;
        self.controls.set_relative(ctx, look.mouse_by_steps);
        self.hide_bar = look.hide_bar;
        self.grip = Grip::at(f32::from(look.handle.0.min(100)) / 100.0);
    }

    /// To be called after everything that may change it.
    pub(super) fn keep(&self, ctx: &Context) {
        let taste = Taste {
            dark: ctx.theme() == Theme::Dark,
            volume: Volume::of(self.speaker.level()),
        };
        self.settings.set(Scope::App, &taste);
        let before: Placing = self.settings.get(Scope::App);
        let points = ctx.pixels_per_point();
        let window = ctx.input(|i| before.window.seen(i.viewport(), points));
        self.settings.set(Scope::App, &Placing { window });
        if let Some(Unit {
            serial: Some(serial),
            ..
        }) = &self.look_of
        {
            let look = Look {
                size: self.size,
                ratio: self.ratio,
                black_bars: !self.crop_bars,
                mouse_by_steps: self.controls.mode() != Mode::Absolute,
                hide_bar: self.hide_bar,
                handle: Place((self.grip.part() * 100.0).round() as u8),
            };
            self.settings.set(Scope::Device(serial), &look);
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Rect, pos2, vec2};
    use serde_json::{from_value, json, to_value};

    use super::*;
    use crate::settings::Keeper;

    /// Other words would lose what older versions saved.
    #[test]
    fn the_words_in_the_file_stay() {
        let look = json!({
            "size": "half",
            "ratio": "captured",
            "black_bars": true,
            "mouse_by_steps": true,
            "hide_bar": true,
            "handle": 20,
        });
        let expected = Look {
            size: Size::Half,
            ratio: Ratio::Captured,
            black_bars: true,
            mouse_by_steps: true,
            hide_bar: true,
            handle: Place(20),
        };
        assert_eq!(to_value(&expected).unwrap(), look);
        assert_eq!(from_value::<Look>(look).unwrap(), expected);
        let sizes = [Size::Fit, Size::Fill, Size::Same, Size::Double].map(|s| to_value(s).unwrap());
        assert_eq!(sizes, ["fit", "fill", "same", "double"]);
        assert_eq!(to_value(Ratio::Target).unwrap(), "target");
        let taste = Taste {
            dark: true,
            volume: Volume::of(0.304),
        };
        assert_eq!(
            to_value(taste).unwrap(),
            json!({"dark": true, "volume": 30})
        );
    }

    #[test]
    fn the_place_of_the_window_is_the_one_before_it_filled_the_screen() {
        let rect = |x, y, w, h| Some(Rect::from_min_size(pos2(x, y), vec2(w, h)));
        let window = |maximized| ViewportInfo {
            outer_rect: rect(-8.0, 16.0, 1016.0, 639.2),
            inner_rect: rect(0.0, 47.2, 1000.0, 600.0),
            maximized: Some(maximized),
            minimized: Some(false),
            fullscreen: Some(false),
            ..Default::default()
        };
        let first = Spot::default();
        let moved = first.seen(&window(false), 1.25);
        let expected = Spot {
            at: Some((-10, 20)),
            size: (1000, 600),
            maximized: false,
        };
        assert_eq!(moved, expected);
        let full = first.seen(&window(true), 1.25);
        let maximized = true;
        assert_eq!(full, Spot { maximized, ..first });
        for hidden in [
            ViewportInfo {
                minimized: Some(true),
                ..window(false)
            },
            ViewportInfo {
                fullscreen: Some(true),
                ..window(false)
            },
        ] {
            assert_eq!(full.seen(&hidden, 1.25), full);
        }
        let placing = Placing { window: moved };
        let file = json!({"window": {"at": [-10, 20], "size": [1000, 600], "maximized": false}});
        assert_eq!(to_value(&placing).unwrap(), file);
        assert_eq!(from_value::<Placing>(file).unwrap(), placing);
    }

    #[test]
    fn a_device_has_the_name_that_was_typed_for_it() {
        let keeper = Keeper::at(None);
        let settings = keeper.settings();
        assert_eq!(name_of(&settings, "A1"), None);
        set_name(&settings, "A1", "  Mac mini ".into());
        assert_eq!(name_of(&settings, "A1").as_deref(), Some("Mac mini"));
        assert_eq!(typed_name(&settings, "A1"), "  Mac mini ", "while typing");
        assert_eq!(name_of(&settings, "B2"), None);
        settings.set(Scope::Device("A1"), &Look::default());
        assert_eq!(name_of(&settings, "A1").as_deref(), Some("Mac mini"));
        set_name(&settings, "A1", "  ".into());
        assert_eq!(name_of(&settings, "A1"), None);
        let named = Named { name: "x".into() };
        assert_eq!(to_value(named).unwrap(), json!({"name": "x"}));
    }

    #[test]
    fn a_volume_that_makes_no_sense_is_full() {
        let volume = |v| from_value::<Taste>(json!({ "volume": v })).unwrap().volume;
        assert_eq!(volume(json!(30)).part(), 0.3);
        assert_eq!(volume(json!(0)).part(), 0.0);
        assert_eq!(volume(json!(200)).part(), 1.0);
        assert_eq!(volume(json!(-5)).part(), 1.0);
        assert_eq!(volume(json!("loud")).part(), 1.0);
        assert_eq!(Taste::default().volume.part(), 1.0);
    }
}
