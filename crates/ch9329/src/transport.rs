//! How bytes get to the chip and back.

use std::io;
use std::time::Duration;

/// A serial line to the chip. After an error it is not used again.
pub trait Transport {
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// Append what arrives to `received`. Returns as soon as something did,
    /// or after `timeout` with nothing appended.
    fn receive(&mut self, received: &mut Vec<u8>, timeout: Duration) -> io::Result<()>;
}
