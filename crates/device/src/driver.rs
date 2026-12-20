//! The Windows drivers of a NanoKVM-USB (ADR 0001). Everything that Benchside
//! takes has to belong to WinUSB.

use std::io;

use usb::winusb;

use crate::Unit;
use crate::nanokvm::{capture_chip, serial_adapter, units};

pub use usb::winusb::Effect;

/// The attached unit whose location reads `place`.
pub fn unit_at(place: &str) -> io::Result<Unit> {
    let units = units().map_err(io::Error::other)?;
    let found = units.into_iter().find(|u| u.location.to_string() == place);
    found.ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Whether WinUSB has every part of `unit`.
pub(crate) fn is_set_up(unit: &Unit) -> io::Result<bool> {
    for part in parts(unit)? {
        if !winusb::is_winusb(&part)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Give every part of `unit` to WinUSB. Needs an elevated process, and no
/// process may have the device open. Repairs one that was set up already.
pub fn set_up(unit: &Unit) -> io::Result<Effect> {
    each_part(unit, winusb::use_winusb)
}

/// Give every part of `unit` back to the drivers of Windows, under the same
/// conditions.
pub fn give_back(unit: &Unit) -> io::Result<Effect> {
    each_part(unit, |part| match winusb::is_winusb(part)? {
        true => winusb::use_default(part),
        false => Ok(Effect::Now),
    })
}

/// Tries every part even if one fails; the error is the first one.
fn each_part(unit: &Unit, change: impl Fn(&str) -> io::Result<Effect>) -> io::Result<Effect> {
    let results: Vec<_> = parts(unit)?.iter().map(|part| change(part)).collect();
    let effects = results.into_iter().collect::<io::Result<Vec<_>>>()?;
    let later = effects.contains(&Effect::AfterRestart);
    Ok(if later {
        Effect::AfterRestart
    } else {
        Effect::Now
    })
}

/// The driver of `info`, or of its function that begins with `interface`.
pub(crate) fn name(info: &nusb::DeviceInfo, interface: Option<u8>) -> String {
    let device = info.instance_id().to_string_lossy();
    let find = || match interface {
        None => winusb::driver(&device),
        Some(i) => {
            let functions = winusb::functions(&device)?;
            let function = functions.iter().find(|(first, _)| *first == i);
            function.map_or(Ok(None), |(_, instance)| winusb::driver(instance))
        }
    };
    match find() {
        Ok(name) => name.unwrap_or("none".into()),
        Err(e) => format!("unknown: {e}"),
    }
}

/// The instance IDs of what Benchside takes. Without the serial adapter if it
/// is not there.
fn parts(unit: &Unit) -> io::Result<Vec<String>> {
    let id = |info: &nusb::DeviceInfo| info.instance_id().to_string_lossy().into_owned();
    let chip = capture_chip(unit).map_err(io::Error::other)?;
    let functions = winusb::functions(&id(&chip))?
        .into_iter()
        .filter(|(interface, _)| ms2131::FUNCTIONS.contains(interface))
        .map(|(_, function)| function);
    let adapter = serial_adapter(&unit.location).map_err(io::Error::other)?;
    Ok(functions.chain(adapter.as_ref().map(id)).collect())
}
