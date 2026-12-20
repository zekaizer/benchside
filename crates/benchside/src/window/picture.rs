//! How the device changes the picture.

use std::ops::RangeInclusive;

use device::{Handle, PictureSettings};
use eframe::egui::emath::Numeric;
use eframe::egui::{Align, DragValue, Layout, Ui};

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
        ui.horizontal(|ui| {
            ui.label(name).on_hover_text(about);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(DragValue::new(value).range(range.clone()));
            });
        });
        let width = ui.available_width();
        slider(ui, value, range, width);
    });
}
