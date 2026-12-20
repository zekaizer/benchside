//! Which of the attached NanoKVM-USBs to use (ADR 0003): the only one, else
//! the one that was named. Never one of several by itself.

use std::fmt;

use usb::Location;

/// One attached NanoKVM-USB, named by its capture chip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub serial: Option<String>,
    pub location: Location,
}

impl fmt::Display for Unit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.serial {
            Some(s) => write!(f, "{s} (USB {})", self.location),
            None => write!(f, "no serial number (USB {})", self.location),
        }
    }
}

/// The device asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// The only one attached.
    Any,
    /// The one with this serial number.
    Serial(String),
    /// This one: the same serial number wherever it is plugged in, or the
    /// same port if it has none.
    Unit(Unit),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    /// Not attached yet.
    Wait,
    One(Unit),
    /// Someone has to say which.
    Several(Vec<Unit>),
}

pub fn choose(attached: &[Unit], wanted: &Wanted) -> Choice {
    // The exact unit first: it decides between two with one serial number.
    if let Wanted::Unit(u) = wanted
        && attached.contains(u)
    {
        return Choice::One(u.clone());
    }
    let fits = |u: &&Unit| match wanted {
        Wanted::Any => true,
        Wanted::Serial(s) => u.serial.as_ref() == Some(s),
        Wanted::Unit(w) => w.serial.is_some() && u.serial == w.serial,
    };
    let mut found: Vec<Unit> = attached.iter().filter(fits).cloned().collect();
    match found.len() {
        0 => Choice::Wait,
        1 => Choice::One(found.remove(0)),
        _ => Choice::Several(found),
    }
}

#[cfg(test)]
mod tests {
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

    #[test]
    fn the_only_device_is_taken() {
        let a = unit(Some("A"), 1);
        assert_eq!(choose(&[], &Wanted::Any), Choice::Wait);
        assert_eq!(
            choose(std::slice::from_ref(&a), &Wanted::Any),
            Choice::One(a)
        );
    }

    #[test]
    fn one_of_several_is_never_picked() {
        let both = [unit(Some("A"), 1), unit(Some("B"), 2)];
        assert_eq!(choose(&both, &Wanted::Any), Choice::Several(both.to_vec()));
    }

    #[test]
    fn a_named_device_is_waited_for_and_taken_among_several() {
        let (a, b) = (unit(Some("A"), 1), unit(Some("B"), 2));
        let want = Wanted::Serial("B".into());
        assert_eq!(choose(std::slice::from_ref(&a), &want), Choice::Wait);
        assert_eq!(choose(&[a, b.clone()], &want), Choice::One(b));
    }

    #[test]
    fn devices_that_share_a_serial_number_are_told_apart_by_port() {
        let twins = [unit(Some("A"), 1), unit(Some("A"), 2)];
        assert_eq!(
            choose(&twins, &Wanted::Serial("A".into())),
            Choice::Several(twins.to_vec())
        );
        assert_eq!(
            choose(&twins, &Wanted::Unit(twins[1].clone())),
            Choice::One(twins[1].clone())
        );
    }

    #[test]
    fn a_device_in_use_is_followed_to_another_port() {
        let want = Wanted::Unit(unit(Some("A"), 1));
        let moved = unit(Some("A"), 7);
        let other = unit(Some("B"), 1);
        assert_eq!(
            choose(&[other.clone(), moved.clone()], &want),
            Choice::One(moved)
        );
        assert_eq!(choose(&[other], &want), Choice::Wait);
    }

    #[test]
    fn a_device_without_a_serial_number_is_known_by_its_port() {
        let want = Wanted::Unit(unit(None, 1));
        assert_eq!(choose(&[unit(None, 2)], &want), Choice::Wait);
        let same = unit(None, 1);
        assert_eq!(
            choose(&[unit(None, 2), same.clone()], &want),
            Choice::One(same)
        );
    }
}
