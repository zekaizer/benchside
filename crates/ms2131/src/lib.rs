//! The MS2131 HDMI capture chip of a NanoKVM-USB, and its sibling in the Pro,
//! driven over an open [`nusb::Device`] instead of the OS class drivers.

pub mod audio;
mod conceal;
pub mod control;
mod descriptors;
mod jpeg;
mod payload;
pub mod video;

/// The models of the NanoKVM-USB, which have chips of one family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Standard,
    /// The one for 4K at 60 Hz. Nobody has tried Benchside with it.
    Pro,
}

const PRO: u16 = 0x2133;

/// USB vendor and product IDs of both models.
pub const USB_IDS: [(u16, u16); 2] = [(0x345F, 0x2131), (0x345F, PRO)];

impl Model {
    /// By the product ID of one of [`USB_IDS`].
    fn of(product: u16) -> Model {
        match product {
            PRO => Model::Pro,
            _ => Model::Standard,
        }
    }
}

/// The first interfaces of its video, its sound and its settings, which
/// Windows gives a driver each. Not checked on a Pro.
pub const FUNCTIONS: [u8; 3] = [0, 2, 4];
