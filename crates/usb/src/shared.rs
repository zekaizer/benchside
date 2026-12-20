//! One open [`nusb::Device`] per physical device in this process.
//!
//! Every function of a device (video, audio, HID) must claim its interfaces
//! through the same `Device`: on macOS nusb (patched) captures the device
//! from the OS drivers per `Device`, and a second capture resets the device
//! under the first. Devices are matched by VID, PID and location, not by
//! nusb's device ID, because macOS gives a captured device a new registry ID.

use std::sync::Mutex;
use std::time::Duration;

use nusb::{MaybeFuture, WeakDevice};

use crate::Location;

type Key = (u16, u16, Location);

static OPEN: Mutex<Vec<(Key, WeakDevice)>> = Mutex::new(Vec::new());

/// Open `info`, or return the `Device` this process already has open for it,
/// unless that one lost its device (unplugged, re-enumerated).
pub fn open(info: &nusb::DeviceInfo) -> Result<nusb::Device, nusb::Error> {
    let key = (info.vendor_id(), info.product_id(), Location::of(info));
    // Held across the open: two concurrent first opens would capture twice.
    let mut open = OPEN.lock().unwrap();
    reuse_or_open(
        &mut open,
        key,
        WeakDevice::upgrade,
        nusb::Device::downgrade,
        attached,
        || info.open().wait(),
    )
}

/// Whether `d` still reaches its device: after an unplug a `Device` that is
/// still held fails its requests.
fn attached(d: &nusb::Device) -> bool {
    const DESCRIPTOR_TYPE_DEVICE: u8 = 0x01;
    d.get_descriptor(DESCRIPTOR_TYPE_DEVICE, 0, 0, Duration::from_millis(500))
        .wait()
        .is_ok()
}

/// Reuse the live, still `attached` entry for `key`, or `create` one.
fn reuse_or_open<K: PartialEq, D, W, E>(
    open: &mut Vec<(K, W)>,
    key: K,
    upgrade: impl Fn(&W) -> Option<D>,
    downgrade: impl Fn(&D) -> W,
    attached: impl Fn(&D) -> bool,
    create: impl FnOnce() -> Result<D, E>,
) -> Result<D, E> {
    open.retain(|(k, w)| upgrade(w).is_some_and(|d| *k != key || attached(&d)));
    if let Some(d) = open
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, w)| upgrade(w))
    {
        return Ok(d);
    }
    let d = create()?;
    open.push((key, downgrade(&d)));
    Ok(d)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::{Arc, Weak};

    use super::reuse_or_open;

    fn get(open: &mut Vec<(u8, Weak<u8>)>, key: u8, created: &Cell<u32>) -> Result<Arc<u8>, ()> {
        reuse_or_open(
            open,
            key,
            Weak::upgrade,
            Arc::downgrade,
            |_| true,
            || {
                created.set(created.get() + 1);
                Ok(Arc::new(key))
            },
        )
    }

    #[test]
    fn a_live_device_that_was_unplugged_is_opened_again() {
        let (mut open, created) = (Vec::new(), Cell::new(0));
        // Still held (e.g. by the HID thread) after the device went away.
        let stale = get(&mut open, 1, &created).unwrap();
        let fresh = reuse_or_open(
            &mut open,
            1,
            Weak::upgrade,
            Arc::downgrade,
            |d| !Arc::ptr_eq(d, &stale),
            || {
                created.set(created.get() + 1);
                Ok::<_, ()>(Arc::new(1))
            },
        )
        .unwrap();
        assert!(!Arc::ptr_eq(&fresh, &stale));
        assert_eq!(created.get(), 2);
        let again = get(&mut open, 1, &created).unwrap();
        assert!(
            Arc::ptr_eq(&again, &fresh),
            "the fresh device replaces the stale one"
        );
    }

    #[test]
    fn a_live_device_is_reused() {
        let (mut open, created) = (Vec::new(), Cell::new(0));
        let a = get(&mut open, 1, &created).unwrap();
        let b = get(&mut open, 1, &created).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(created.get(), 1);
    }

    #[test]
    fn a_device_is_opened_again_after_its_last_user_drops_it() {
        let (mut open, created) = (Vec::new(), Cell::new(0));
        drop(get(&mut open, 1, &created).unwrap());
        let _again = get(&mut open, 1, &created).unwrap();
        assert_eq!(created.get(), 2);
        assert_eq!(open.len(), 1, "the dead entry is pruned");
    }

    #[test]
    fn other_devices_are_opened_separately() {
        let (mut open, created) = (Vec::new(), Cell::new(0));
        let a = get(&mut open, 1, &created).unwrap();
        let b = get(&mut open, 2, &created).unwrap();
        assert!(!Arc::ptr_eq(&a, &b));
        assert_eq!(created.get(), 2);
    }

    #[test]
    fn a_failed_open_is_not_remembered() {
        let mut open: Vec<(u8, Weak<u8>)> = Vec::new();
        let r: Result<Arc<u8>, ()> = reuse_or_open(
            &mut open,
            1,
            Weak::upgrade,
            Arc::downgrade,
            |_| true,
            || Err(()),
        );
        assert!(r.is_err());
        assert!(open.is_empty());
    }
}
