//! Setting the device up on Windows, where its drivers come first.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use device::driver::Effect;
use device::{Handle, Unit};
use eframe::egui::{Button, RichText, Ui};

use super::bar::menu_button;
use super::theme::Palette;
use crate::driver::{self, Change};

/// How long the bar tells why a change failed.
const SHOWN: Duration = Duration::from_secs(6);

#[derive(Default)]
pub struct Setup {
    changes: Arc<Mutex<Changes>>,
}

/// Since the program started.
#[derive(Default)]
struct Changes {
    /// Those that worked, the newest at the end.
    worked: Vec<(Unit, Change, Effect)>,
    /// The last one, if it failed.
    failed: Option<Failure>,
}

struct Failure {
    unit: Unit,
    why: String,
    came: Instant,
}

impl Changes {
    fn add(&mut self, unit: &Unit, change: Change, result: Result<Effect, String>) {
        let unit = unit.clone();
        match result {
            Ok(effect) => self.worked.push((unit, change, effect)),
            Err(why) => {
                self.failed = Some(Failure {
                    unit,
                    why,
                    came: Instant::now(),
                });
            }
        }
    }
}

/// Whether `changed` is `unit`, perhaps at another place. One that is still
/// `attached` is another device with the same serial number.
fn is(changed: &Unit, unit: &Unit, attached: &[Unit]) -> bool {
    let moved = changed.serial.is_some() && changed.serial == unit.serial;
    changed == unit || moved && !attached.contains(changed)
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

    /// What the person still has to do for `unit`. `attached`: from
    /// [`Handle::attached`].
    pub fn rest(&self, unit: &Unit, attached: &[Unit]) -> Option<String> {
        let changes = self.changes.lock().unwrap();
        let newest = changes.worked.iter().rev();
        let mut newest = newest.filter(|(of, ..)| is(of, unit, attached)).peekable();
        let last = newest.peek()?.1;
        // The same change once more finds it done, and then asks for no restart.
        let restart = newest
            .take_while(|(_, change, _)| *change == last)
            .any(|(.., effect)| *effect == Effect::AfterRestart);
        restart.then(|| "Restart Windows to finish.".into())
    }

    /// Why the last change failed, if it was for `unit`.
    pub fn failure(&self, unit: &Unit, attached: &[Unit]) -> Option<String> {
        let changes = self.changes.lock().unwrap();
        let failed = changes.failed.as_ref();
        let failed = failed.filter(|f| is(&f.unit, unit, attached));
        failed.map(|f| f.why.clone())
    }

    /// As [`Setup::failure`], for a `unit` in use: it works all the same, so this
    /// is told for a few seconds and then forgotten.
    pub fn news(&self, unit: &Unit, attached: &[Unit], now: Instant) -> Option<String> {
        self.changes
            .lock()
            .unwrap()
            .failed
            .take_if(|f| is(&f.unit, unit, attached) && now.duration_since(f.came) >= SHOWN);
        self.failure(unit, attached)
    }

    /// For a device that is set up, in use or not.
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
        let changes = self.changes.clone();
        changes.lock().unwrap().failed = None;
        device.lend(move |unit| {
            let changed = driver::change(unit, change);
            match &changed {
                Ok(effect) => tracing::info!(target: "driver", ?change, ?effect, "changed"),
                Err(e) => tracing::warn!(target: "driver", ?change, error = %e, "not changed"),
            }
            changes.lock().unwrap().add(unit, change, changed);
        });
    }
}

#[cfg(test)]
mod tests {
    use device::Location;

    use super::Change::{GiveBack, SetUp};
    use super::*;

    fn unit(serial: Option<&str>, port: u8) -> Unit {
        Unit {
            serial: serial.map(str::to_string),
            location: Location {
                bus: "01".into(),
                ports: vec![port],
            },
        }
    }

    /// Returns when.
    fn ended(setup: &Setup, unit: &Unit, change: Change, result: Result<Effect, &str>) -> Instant {
        let result = result.map_err(str::to_string);
        setup.changes.lock().unwrap().add(unit, change, result);
        Instant::now()
    }

    #[test]
    fn a_failure_is_told_for_the_device_that_was_to_be_changed() {
        let both = [unit(Some("A"), 1), unit(Some("B"), 2)];
        let [a, b] = &both;
        let setup = Setup::default();
        let came = ended(&setup, a, SetUp, Err("refused"));
        assert_eq!(setup.failure(a, &both).as_deref(), Some("refused"));
        assert_eq!(setup.failure(b, &both), None);
        assert_eq!(setup.news(b, &both, came + SHOWN), None);
        let still = setup.failure(a, &both);
        assert_eq!(still.as_deref(), Some("refused"), "the other is in use");
    }

    #[test]
    fn a_failure_ends_a_few_seconds_after_it_came_once_the_device_is_in_use() {
        let a = unit(Some("A"), 1);
        let attached = std::slice::from_ref(&a);
        let setup = Setup::default();
        let came = ended(&setup, &a, GiveBack, Err("refused"));
        let news = |after| setup.news(&a, attached, came + after);
        assert_eq!(news(Duration::ZERO).as_deref(), Some("refused"));
        assert_eq!(news(Duration::from_secs(5)).as_deref(), Some("refused"));
        assert_eq!(news(SHOWN), None);
        assert_eq!(setup.failure(&a, attached), None, "also when it is gone");
    }

    #[test]
    fn a_restart_is_left_until_the_other_change_works_at_once() {
        let both = [unit(Some("A"), 1), unit(Some("B"), 2)];
        let [a, b] = &both;
        let setup = Setup::default();
        let left = |unit| setup.rest(unit, &both).is_some();
        assert!(!left(a));
        ended(&setup, a, SetUp, Ok(Effect::AfterRestart));
        assert!(left(a) && !left(b));
        ended(&setup, b, SetUp, Ok(Effect::Now));
        assert!(left(a), "another device was changed");
        ended(&setup, a, SetUp, Err("refused"));
        assert!(left(a), "nothing was changed");
        ended(&setup, a, SetUp, Ok(Effect::Now));
        assert!(left(a), "it was done already");
        ended(&setup, a, GiveBack, Ok(Effect::Now));
        assert!(!left(a));
    }

    #[test]
    fn a_device_is_known_at_another_place_by_its_serial_number() {
        let (a, moved) = (unit(Some("A"), 1), unit(Some("A"), 7));
        let setup = Setup::default();
        ended(&setup, &a, SetUp, Ok(Effect::AfterRestart));
        ended(&setup, &a, SetUp, Err("refused"));
        let told = |unit: &Unit, attached: &[Unit]| {
            let failure = setup.failure(unit, attached).is_some();
            (failure, setup.rest(unit, attached).is_some())
        };
        assert_eq!(told(&moved, std::slice::from_ref(&moved)), (true, true));
        let twins = [a.clone(), moved.clone()];
        assert_eq!(told(&moved, &twins), (false, false), "it is another one");
        assert_eq!(told(&a, &twins), (true, true));

        let (c, other) = (unit(None, 1), unit(None, 2));
        ended(&setup, &c, SetUp, Ok(Effect::AfterRestart));
        ended(&setup, &c, SetUp, Err("refused"));
        assert_eq!(told(&c, std::slice::from_ref(&c)), (true, true));
        assert_eq!(told(&other, std::slice::from_ref(&other)), (false, false));
    }
}
