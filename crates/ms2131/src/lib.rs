//! The MS2131 HDMI capture chip of a NanoKVM-USB, driven over an open
//! [`nusb::Device`] instead of the OS class drivers.

pub mod audio;
mod conceal;
pub mod control;
mod descriptors;
mod jpeg;
mod payload;
pub mod video;

/// USB vendor and product ID.
pub const USB_ID: (u16, u16) = (0x345F, 0x2131);

/// The first interfaces of its video, its sound and its settings, which
/// Windows gives a driver each.
pub const FUNCTIONS: [u8; 3] = [0, 2, 4];
