//! Isochronous IN transfers on an interface claimed through nusb, which has
//! none: WinUSB's isochronous buffers on Windows, IOKit's `ReadIsochPipeAsync`
//! on macOS. Other platforms are not supported.

use std::io;
use std::time::Duration;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;

    pub enum IsoIn {}

    impl IsoIn {
        pub fn start(_: &nusb::Interface, _: u8, _: Queue) -> io::Result<IsoIn> {
            let why = "isochronous transfers are not implemented on this platform";
            Err(io::Error::new(io::ErrorKind::Unsupported, why))
        }

        pub fn next(&mut self, _: Duration, _: impl FnMut(Packet<'_>)) -> io::Result<bool> {
            match *self {}
        }

        pub fn failures(&self) -> u64 {
            match *self {}
        }
    }
}

/// What a packet brought, or the platform's status for one that failed (USBD
/// status on Windows, IOReturn on macOS).
pub type Packet<'a> = Result<&'a [u8], i32>;

/// How much is queued on an endpoint.
#[derive(Debug, Clone, Copy)]
pub struct Queue {
    /// Bytes per service interval: wMaxPacketSize times the transactions per
    /// microframe.
    pub packet_len: usize,
    /// Service intervals per transfer.
    pub packets: usize,
    pub transfers: usize,
}

/// Isochronous IN transfers kept running on one endpoint. Dropping it ends
/// them.
pub struct IsoIn {
    running: platform::IsoIn,
    /// Owns the platform handle that `running` uses; dropped after it.
    _interface: nusb::Interface,
}

impl IsoIn {
    /// Start reading `endpoint` of `interface`, whose alternate setting must
    /// have it already. From then on [`next`](IsoIn::next) has to be called in
    /// time: packets are lost once the whole queue is used up.
    pub fn start(interface: &nusb::Interface, endpoint: u8, queue: Queue) -> io::Result<IsoIn> {
        Ok(IsoIn {
            running: platform::IsoIn::start(interface, endpoint, queue)?,
            _interface: interface.clone(),
        })
    }

    /// Wait for the oldest transfer, pass its packets to `each` in order, and
    /// queue it again. False if none completed within `timeout`.
    pub fn next(&mut self, timeout: Duration, each: impl FnMut(Packet<'_>)) -> io::Result<bool> {
        self.running.next(timeout, each)
    }

    /// Transfers that brought nothing and broke the stream, which was started
    /// again (Windows; 0 elsewhere).
    pub fn failures(&self) -> u64 {
        self.running.failures()
    }
}
