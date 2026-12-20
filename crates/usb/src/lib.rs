//! USB devices by identity: which are attached, where each one sits, which
//! belong together ([`partner`]), one open handle per device in a process
//! ([`open`]), and isochronous transfers ([`iso`]).

pub mod iso;
mod shared;
#[cfg(windows)]
pub mod winusb;

use nusb::MaybeFuture;

pub use shared::open;

/// Bus (host controller) and port chain from the root hub. Stays the same
/// while a device is re-enumerated; its address and OS id do not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Location {
    pub bus: String,
    pub ports: Vec<u8>,
}

impl Location {
    pub fn of(d: &nusb::DeviceInfo) -> Location {
        Location {
            bus: d.bus_id().to_string(),
            ports: d.port_chain().to_vec(),
        }
    }
}

/// `bus-port.port...`, as Linux names its USB devices.
impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ports: Vec<String> = self.ports.iter().map(u8::to_string).collect();
        write!(f, "{}-{}", self.bus, ports.join("."))
    }
}

/// The attached devices with one of `ids`, which are vendor and product. Opens
/// none of them.
pub fn list(ids: &[(u16, u16)]) -> Result<Vec<nusb::DeviceInfo>, nusb::Error> {
    Ok(nusb::list_devices()
        .wait()?
        .filter(|d| ids.contains(&(d.vendor_id(), d.product_id())))
        .collect())
}

/// Which of `candidates` is built into the same unit as `device`. `devices`
/// are all attached devices of its kind, `device` among them.
///
/// The two chips of a NanoKVM-USB share no serial number. The capture chip is
/// on the SuperSpeed side of a port, the serial adapter behind an internal hub
/// on its High-Speed side, so they share the bus and as much of the port chain
/// as the split between the two sides allows. `None` when that does not single
/// one out, or when the one found fits another of `devices` better.
pub fn partner(device: &Location, devices: &[Location], candidates: &[Location]) -> Option<usize> {
    let found = closest(device, candidates)?;
    let back = closest(&candidates[found], devices)?;
    (devices[back] == *device).then_some(found)
}

/// The one of `candidates` on the bus of `to` that shares the most ports with
/// it, from the root on or else below the root port; `None` on a tie.
fn closest(to: &Location, candidates: &[Location]) -> Option<usize> {
    let shared = |a: &[u8], b: &[u8]| a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let below_root = |l: &Location| l.ports.get(1..).unwrap_or_default().to_vec();
    let closeness = |l: &Location| {
        let hub = shared(&below_root(to), &below_root(l));
        (shared(&to.ports, &l.ports), hub)
    };
    let on_bus = || (0..).zip(candidates).filter(|(_, l)| l.bus == to.bus);
    let best = on_bus().map(|(_, l)| closeness(l)).max()?;
    let mut found = on_bus().filter(|(_, l)| closeness(l) == best);
    match (found.next(), found.next()) {
        (Some((i, _)), None) => Some(i),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;

    use super::{Location, partner};

    fn at(bus: &str, ports: &[u8]) -> Location {
        Location {
            bus: bus.into(),
            ports: ports.to_vec(),
        }
    }

    #[test]
    fn a_location_reads_as_bus_and_ports() {
        assert_eq!(at("01", &[2]).to_string(), "01-2");
        assert_eq!(at("01", &[1, 4]).to_string(), "01-1.4");
    }

    #[test]
    fn the_partner_is_on_the_same_bus() {
        // Measured on a Mac, where each USB-C port is a bus of its own.
        let chip = at("00", &[2]);
        let adapters = [at("01", &[1, 4]), at("00", &[1, 4])];
        assert_eq!(partner(&chip, from_ref(&chip), &adapters), Some(1));
        assert_eq!(partner(&chip, from_ref(&chip), &adapters[..1]), None);
        assert_eq!(partner(&chip, from_ref(&chip), &[]), None);
    }

    #[test]
    fn two_units_on_one_hub_are_told_apart_by_its_ports() {
        let chips = [at("00", &[3, 1]), at("00", &[3, 2])];
        let adapters = [at("00", &[3, 2, 4]), at("00", &[3, 1, 4])];
        assert_eq!(partner(&chips[0], &chips, &adapters), Some(1));
        assert_eq!(partner(&chips[1], &chips, &adapters), Some(0));
    }

    #[test]
    fn the_two_sides_of_a_usb3_hub_hang_off_different_root_ports() {
        let chips = [at("00", &[5, 1]), at("00", &[5, 2])];
        let adapters = [at("00", &[1, 1, 4]), at("00", &[1, 2, 4])];
        assert_eq!(partner(&chips[0], &chips, &adapters), Some(0));
        assert_eq!(partner(&chips[1], &chips, &adapters), Some(1));
    }

    #[test]
    fn another_units_partner_is_not_taken() {
        // The first unit's adapter has not shown up yet.
        let chips = [at("00", &[3, 1]), at("00", &[3, 2])];
        let adapters = [at("00", &[3, 2, 4])];
        assert_eq!(partner(&chips[0], &chips, &adapters), None);
        assert_eq!(partner(&chips[1], &chips, &adapters), Some(0));
    }

    #[test]
    fn equally_close_candidates_are_undecided() {
        let chip = at("00", &[2]);
        let adapters = [at("00", &[1, 4]), at("00", &[3, 4])];
        assert_eq!(partner(&chip, from_ref(&chip), &adapters), None);
    }
}
