//! Setting the device up on Windows, where its drivers come first.

use std::sync::{Arc, Mutex};

use device::Handle;
use device::driver::Effect;
use eframe::egui::{Button, RichText, Ui};

use super::bar::menu_button;
use super::theme::Palette;
use crate::driver::{self, Change};

#[derive(Default)]
pub struct Setup {
    /// Of the last change, until the next one starts.
    result: Arc<Mutex<Option<Result<Effect, String>>>>,
}

impl Setup {
    /// What to do with a device that the drivers of Windows have.
    pub fn offer(&self, ui: &mut Ui, device: &Handle) {
        ui.label(
            "Windows uses it as a camera and a serial port. Benchside needs it for itself, \
             with the WinUSB driver that is part of Windows. You do this once on a computer. \
             Other programs cannot use the device until you give it back.",
        );
        ui.add_space(8.0);
        let p = Palette::of(ui);
        let text = RichText::new("Set up").color(p.on_accent);
        let set_up = ui.add(Button::new(text).fill(p.accent));
        if set_up
            .on_hover_text("Windows asks for your permission")
            .clicked()
        {
            self.start(device, Change::SetUp);
        }
    }

    /// What the person still has to do after the last change, or why it failed.
    pub fn note(&self) -> Option<Result<String, String>> {
        match self.result.lock().unwrap().as_ref()? {
            Ok(Effect::Now) => None,
            Ok(Effect::AfterRestart) => Some(Ok("Restart Windows to finish.".into())),
            Err(why) => Some(Err(why.clone())),
        }
    }

    /// For a device in use.
    pub fn tools(&self, ui: &mut Ui, device: &Handle) {
        let give_back = menu_button(ui, "Give the device back to Windows");
        if give_back
            .on_hover_text("Other programs can use it again, Benchside no longer can")
            .clicked()
        {
            self.start(device, Change::GiveBack);
        }
        let again = menu_button(ui, "Set the device up again");
        if again
            .on_hover_text("If the keyboard, the mouse or the sound is missing")
            .clicked()
        {
            self.start(device, Change::SetUp);
        }
    }

    fn start(&self, device: &Handle, change: Change) {
        let result = self.result.clone();
        *result.lock().unwrap() = None;
        device.lend(move |unit| {
            let changed = driver::change(unit, change);
            match &changed {
                Ok(effect) => tracing::info!(target: "driver", ?change, ?effect, "changed"),
                Err(e) => tracing::warn!(target: "driver", ?change, error = %e, "not changed"),
            }
            *result.lock().unwrap() = Some(changed);
        });
    }
}
