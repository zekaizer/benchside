//! How the device changes the picture.

use std::ops::RangeInclusive;

use device::{Handle, PictureSettings};
use eframe::egui::emath::Numeric;
use eframe::egui::{Align, DragValue, FocusDirection, Layout, Ui};

use super::theme::{GROUP_GAP, checkbox, slider};

/// 64 changes nothing.
const NEUTRAL_SHARPNESS: u8 = 64;

pub fn settings(ui: &mut Ui, device: &Handle) {
    let before = device.picture_settings();
    let mut new = before;
    let nothing = "128 changes nothing";
    level(
        ui,
        "Brightness",
        "0 changes nothing",
        &mut new.brightness,
        -128..=127,
    );
    level(ui, "Contrast", nothing, &mut new.contrast, 0..=255);
    level(ui, "Saturation", nothing, &mut new.saturation, 0..=255);
    level(ui, "Hue", "256 is a full turn", &mut new.hue, 0..=255);
    ui.add_space(GROUP_GAP - ui.spacing().item_spacing.y);
    let mut sharpen = new.sharpness.is_some();
    checkbox(ui, &mut sharpen, "Change the sharpness");
    let mut strength = new.sharpness.unwrap_or(NEUTRAL_SHARPNESS);
    ui.add_enabled_ui(sharpen, |ui| {
        let about = "64 changes nothing, less is softer";
        level(ui, "Sharpness", about, &mut strength, 0..=255);
    });
    new.sharpness = sharpen.then_some(strength);
    checkbox(
        ui,
        &mut new.colour_processing,
        "Process the edges of colours",
    );
    ui.add_space(GROUP_GAP - ui.spacing().item_spacing.y);
    ui.columns_const(|[left, right]| {
        let preset = |ui: &mut Ui, name, about| {
            let button = ui.vertical_centered_justified(|ui| ui.button(name));
            button.inner.on_hover_text(about).clicked()
        };
        let about = "The device's own values, which sharpen the picture";
        if preset(left, "Device default", about) {
            new = PictureSettings::default();
        }
        if preset(right, "Unprocessed", "Nearest to what the target sends") {
            new = PictureSettings::UNCHANGED;
        }
    });
    if new != before {
        // A failure shows in the picture, and the next change repairs it.
        drop(device.set_picture_settings(new));
    }
}

/// A name and its value, which can be typed, over a slider.
fn level<N: Numeric>(
    ui: &mut Ui,
    name: &str,
    about: &str,
    value: &mut N,
    range: RangeInclusive<N>,
) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let typed = ui.horizontal(|ui| {
            ui.label(name).on_hover_text(about);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(DragValue::new(value).range(range.clone()))
            })
        });
        let typed = typed.inner.inner.id;
        let width = ui.available_width();
        let slider = slider(ui, value, range, width).id;
        if ui.is_enabled() {
            let layer = ui.layer_id();
            // Tab goes to the values only, as the keys on a slider are the target's.
            ui.memory_mut(|m| {
                // Shift+Tab goes to the one that said so last.
                m.interested_in_focus(typed, layer);
                if m.has_focus(slider) {
                    m.surrender_focus(slider);
                    m.move_focus(FocusDirection::Next);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, Event, Key, Modifiers, RawInput, Rect, pos2, vec2};

    /// Three values, one below the other.
    struct Panel {
        ctx: Context,
        values: [u8; 3],
    }

    impl Panel {
        /// Returns whether a text field has the focus, which the keys need to come here.
        fn frame(&mut self, events: Vec<Event>) -> bool {
            let raw = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(280.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut typing = false;
            let mut output = self.ctx.run_ui(raw, |ui| {
                for (name, value) in ["a", "b", "c"].into_iter().zip(&mut self.values) {
                    level(ui, name, "", value, 0..=255);
                }
                typing = ui.ctx().text_edit_focused();
            });
            output.textures_delta.clear();
            typing
        }

        fn tab(&mut self, modifiers: Modifiers) {
            for pressed in [true, false] {
                let typing = self.frame(vec![Event::Key {
                    key: Key::Tab,
                    physical_key: Some(Key::Tab),
                    pressed,
                    repeat: false,
                    modifiers,
                }]);
                assert!(typing);
            }
        }

        fn text(&mut self, text: &str) {
            self.frame(vec![Event::Text(text.into())]);
        }
    }

    #[test]
    fn tab_goes_from_one_value_to_the_next_and_back() {
        let mut panel = Panel {
            ctx: Context::default(),
            values: [1, 2, 3],
        };
        panel.frame(vec![]);
        for (modifiers, text) in [
            (Modifiers::NONE, "120"),
            (Modifiers::NONE, "99"),
            (Modifiers::NONE, "77"),
            (Modifiers::SHIFT, "55"),
            (Modifiers::SHIFT, "44"),
            (Modifiers::NONE, "33"),
        ] {
            panel.tab(modifiers);
            panel.text(text);
        }
        assert_eq!(panel.values, [44, 33, 77]);
    }
}
