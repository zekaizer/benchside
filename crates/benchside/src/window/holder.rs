//! Tells which other Benchside has the device that this one cannot use.

use std::process;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use device::{Notify, State};
use ipc::{About, DeviceName, Error};

use crate::owner::name_of;

/// How often to look for it while the device cannot be used.
const EVERY: Duration = Duration::from_secs(10);

pub struct Holder {
    /// That cannot be used.
    device: Option<DeviceName>,
    advice: Arc<Mutex<Option<String>>>,
    /// The search ends when this is dropped.
    _on: Sender<()>,
    repaint: Notify,
}

impl Holder {
    pub fn new(repaint: Notify) -> Holder {
        Holder {
            device: None,
            advice: Arc::default(),
            _on: mpsc::channel().0,
            repaint,
        }
    }

    /// Look for it as long as `state` is the failure of a device. On another
    /// thread: an owner can take seconds to answer.
    pub fn follow(&mut self, state: &State) {
        let device = match state {
            State::Failed { unit, .. } => unit.as_ref().map(name_of),
            _ => None,
        };
        if device == self.device {
            return;
        }
        let (on, end) = mpsc::channel();
        *self = Holder {
            device: device.clone(),
            _on: on,
            ..Holder::new(self.repaint.clone())
        };
        let Some(device) = device else {
            return;
        };
        let (advice, repaint) = (self.advice.clone(), self.repaint.clone());
        thread::spawn(move || {
            while let Ok(owners) = ipc::local::owners(|_| false) {
                let (mut found, mut hangs) = (None, false);
                for owner in owners {
                    match owner {
                        Ok(owner) => found = found.or(advice_on(owner.about(), &device)),
                        Err(e) => hangs |= matches!(e, Error::Silent { .. }),
                    }
                }
                *advice.lock().unwrap() = found;
                repaint();
                // Every look leaves a thread and a connection at one that hangs.
                if hangs || end.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
    }

    /// What to do about it, once it is found.
    pub fn advice(&self) -> Option<String> {
        self.advice.lock().unwrap().clone()
    }
}

/// Nothing if `owner` does not have the device, or is this process.
fn advice_on(owner: &About, device: &DeviceName) -> Option<String> {
    let has_it = owner.device.as_ref() == Some(device) && owner.pid != process::id();
    has_it.then(|| {
        format!(
            "Another Benchside has it (process {}).\nClose it, or end `benchside serve`.",
            owner.pid
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_benchside_is_named_if_it_has_the_device() {
        let device = |serial: &str, place: &str| DeviceName {
            serial: Some(serial.into()),
            place: place.into(),
        };
        let owner = |pid, device| About {
            version: String::new(),
            pid,
            device,
            wanted: None,
            state: String::new(),
        };
        let wanted = device("12345678", "01-2");
        let (this, other) = (process::id(), process::id() + 1);
        assert_eq!(
            advice_on(&owner(other, Some(wanted.clone())), &wanted),
            Some(format!(
                "Another Benchside has it (process {other}).\nClose it, or end `benchside serve`."
            ))
        );
        for (pid, has) in [
            (this, Some(wanted.clone())),
            (other, Some(device("87654321", "01-2"))),
            // Two devices can have one serial number.
            (other, Some(device("12345678", "01-3"))),
            (other, None),
        ] {
            assert_eq!(
                advice_on(&owner(pid, has.clone()), &wanted),
                None,
                "{pid} {has:?}"
            );
        }
    }
}
