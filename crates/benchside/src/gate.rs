//! Lets the input of the window through to the target, or not: a script can
//! turn it off.

use std::sync::{Arc, Mutex};

use device::Notify;
use device::input::{Action, Error, Input, Reply};

/// Clones are the same gate.
#[derive(Clone)]
pub struct Gate {
    inner: Arc<Mutex<Inner>>,
    /// Runs when the gate was opened or closed.
    notify: Notify,
}

struct Inner {
    open: bool,
    /// Lets go of what is down on the target because of the window, and ends its
    /// text.
    releases: Vec<Action>,
}

impl Gate {
    pub fn new(notify: Notify) -> Gate {
        let inner = Inner {
            open: true,
            releases: Vec::new(),
        };
        Gate {
            inner: Arc::new(Mutex::new(inner)),
            notify,
        }
    }

    pub fn is_open(&self) -> bool {
        self.inner.lock().unwrap().open
    }

    /// Send input of the window. `None`: the gate is closed, or there is none.
    pub fn send(&self, input: &Input, actions: Vec<Action>) -> Option<Reply> {
        // Sent under the lock: nothing follows once the gate was closed.
        let mut inner = self.inner.lock().unwrap();
        if !inner.open || actions.is_empty() {
            return None;
        }
        for action in &actions {
            inner.note(*action);
        }
        // Where nobody waits for it: the window shows the state of the input,
        // and a single failure is in the counters.
        Some(input.send(actions))
    }

    pub fn open(&self) {
        self.inner.lock().unwrap().open = true;
        (self.notify)();
    }

    /// Nothing of the window follows, and what is down because of it is let
    /// go of. The error is that the latter may have failed.
    pub fn close(&self, input: Option<&Input>) -> Result<(), Error> {
        let mut inner = self.inner.lock().unwrap();
        inner.open = false;
        let releases = std::mem::take(&mut inner.releases);
        let released = input
            .filter(|_| !releases.is_empty())
            .map(|i| i.send(releases));
        drop(inner);
        (self.notify)();
        match released.map(Reply::wait) {
            // Disconnecting let go of everything.
            None | Some(Err(Error::Disconnected)) => Ok(()),
            Some(result) => result,
        }
    }
}

impl Inner {
    fn note(&mut self, action: Action) {
        let release = match action {
            Action::Key { usage, .. } => Action::Key { usage, down: false },
            Action::Button { button, .. } => Action::Button {
                button,
                down: false,
            },
            Action::CapsLockOff | Action::CapsLockBack => Action::CapsLockBack,
            Action::ReleaseAll => return self.releases.retain(|r| *r == Action::CapsLockBack),
            _ => return,
        };
        self.releases.retain(|r| *r != release);
        if action != release {
            self.releases.push(release);
        }
    }
}

#[cfg(test)]
mod tests {
    use device::input::{Ch343, Chip};

    use super::*;

    fn key(usage: u8, down: bool) -> Action {
        Action::Key { usage, down }
    }

    fn gate() -> (Gate, Input) {
        let no_chip = || Err::<Chip<Ch343>, String>("none".into());
        let (_, input) = device::input::start(no_chip, Default::default(), Arc::new(|| {}));
        (Gate::new(Arc::new(|| {})), input)
    }

    fn releases(gate: &Gate) -> Vec<Action> {
        gate.inner.lock().unwrap().releases.clone()
    }

    #[test]
    fn it_knows_what_the_window_holds() {
        let (gate, input) = gate();
        let typed = [key(4, true), key(4, false), key(5, true), key(5, true)];
        gate.send(&input, typed.to_vec());
        gate.send(&input, vec![Action::MoveTo { x: 1, y: 1 }, key(6, true)]);
        assert_eq!(releases(&gate), [key(5, false), key(6, false)]);
        gate.send(&input, vec![Action::ReleaseAll]);
        assert_eq!(releases(&gate), []);
    }

    #[test]
    fn it_ends_a_text_of_the_window() {
        let (gate, input) = gate();
        let strokes = device::text::strokes("ab").unwrap();
        gate.send(&input, strokes[0].clone());
        assert_eq!(releases(&gate), [Action::CapsLockBack]);
        gate.send(&input, vec![Action::ReleaseAll]);
        assert_eq!(releases(&gate), [Action::CapsLockBack]);
        gate.send(&input, strokes[1].clone());
        assert_eq!(releases(&gate), []);
    }

    #[test]
    fn nothing_goes_through_once_it_is_closed() {
        let (gate, input) = gate();
        assert_eq!(gate.close(Some(&input)), Ok(()), "nothing to let go of");
        gate.send(&input, vec![key(4, true)]);
        assert_eq!(releases(&gate), []);
        assert!(!gate.is_open());
        gate.open();
        gate.send(&input, vec![key(4, true)]);
        assert_eq!(releases(&gate), [key(4, false)]);
    }

    #[test]
    fn a_key_that_could_not_be_let_go_of_is_an_error() {
        let (gate, input) = gate();
        gate.send(&input, vec![key(4, true)]);
        assert!(gate.close(Some(&input)).is_err());
        assert!(!gate.is_open());
    }

    #[test]
    fn a_disconnected_keyboard_holds_nothing() {
        let no_chip = || Err::<Chip<Ch343>, String>("none".into());
        let (_running, input) = device::input::start(no_chip, Default::default(), Arc::new(|| {}));
        let gate = Gate::new(Arc::new(|| {}));
        gate.send(&input, vec![key(4, true)]);
        assert_eq!(input.disconnect().wait(), Ok(()));
        assert_eq!(gate.close(Some(&input)), Ok(()));
    }
}
