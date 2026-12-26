//! The owner of a device without a window.

use std::sync::{Arc, mpsc};

#[cfg(unix)]
use ctrlc::set_handler as on_stop;
use device::{Device, State, Wanted};

#[cfg(windows)]
use crate::console::on_stop;
use crate::owner::Owner;
use crate::settings::Keeper;
use crate::values::Values;

enum Event {
    /// Something about the device is different.
    Changed,
    Stop,
}

/// Use the `wanted` device and carry out requests until the process is told
/// to end.
pub fn run(wanted: Wanted) -> Result<(), String> {
    let (events, inbox) = mpsc::channel();
    let stop = events.clone();
    on_stop(move || drop(stop.send(Event::Stop)))
        .map_err(|e| format!("cannot handle signals: {e}"))?;
    let notify = Arc::new(move || drop(events.send(Event::Changed)));
    // Dropped last, so that it writes every change.
    let keeper = Keeper::open();
    // Dropped before: lets go of every key and gives the device back.
    let device = Device::start(wanted, keeper.settings(), notify);
    let values = Arc::new(Values::new(device.handle(), None, Vec::new()));
    let owner = Arc::new(Owner::new(device.handle(), None, values));
    let _server =
        ipc::local::Server::start(owner).map_err(|e| format!("cannot take requests: {e}"))?;
    let mut told = String::new();
    loop {
        let state = device.state();
        if let State::Choose(_) = state {
            return Err(format!("{state}. Name one with --device."));
        }
        let text = state.to_string();
        if text != told {
            tracing::info!(target: "serve", "{text}");
            told = text;
        }
        match inbox.recv() {
            Ok(Event::Changed) => {}
            Ok(Event::Stop) | Err(_) => return Ok(()),
        }
    }
}
