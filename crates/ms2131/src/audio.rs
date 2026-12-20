//! The sound stream: 48 kHz stereo over the isochronous endpoint of the
//! chip's USB Audio Class 1.0 interface.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nusb::descriptors::TransferType;
use nusb::transfer::Direction;
use nusb::{MaybeFuture, Speed};
use usb::iso::{IsoIn, Packet, Queue};

use crate::conceal::Concealer;

/// Frames a second.
pub const RATE: u32 = 48_000;
/// Left and right.
pub type Frame = [i16; 2];

const CLASS_AUDIO: u8 = 0x01;
const SUBCLASS_STREAMING: u8 = 0x02;
/// Service intervals of 1 ms per transfer, and transfers queued: 64 ms, so a
/// loaded computer does not leave the endpoint without a transfer.
const PACKETS: usize = 8;
const TRANSFERS: usize = 8;

#[derive(Debug)]
pub enum Error {
    /// The OS or another program holds the audio interface.
    Claim(nusb::Error),
    /// The device does not describe the sound of an MS2131.
    Unexpected(String),
    /// Starting the stream failed.
    Start(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Claim(e) => write!(f, "cannot take the audio interface: {e}"),
            Error::Unexpected(what) => write!(f, "not the sound of an MS2131: {what}"),
            Error::Start(e) => write!(f, "cannot start the sound: {e}"),
        }
    }
}

impl std::error::Error for Error {}

/// A running stream. Dropping it stops the stream and joins its thread.
pub struct Audio {
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    counters: Counters,
}

/// The stream's counters, readable from any thread.
#[derive(Clone)]
pub struct Counters {
    description: Arc<str>,
    stats: Arc<Mutex<Stats>>,
}

/// Start the sound of `device`. Both callbacks run on the stream's own
/// thread. `on_frames` gets every 8 ms what arrived, with lost packets filled
/// in, and has to return before the queued 64 ms are over. `on_end` runs once,
/// with the reason unless the stream was stopped by dropping it.
pub fn start(
    device: &nusb::Device,
    mut on_frames: impl FnMut(&[Frame]) + Send + 'static,
    on_end: impl FnOnce(Option<String>) + Send + 'static,
) -> Result<Audio, Error> {
    let streaming = streaming_interface(device)?;
    let interface = device
        .detach_and_claim_interface(streaming.interface)
        .wait()
        .map_err(Error::Claim)?;
    interface
        .set_alt_setting(streaming.alternate)
        .wait()
        .map_err(|e| Error::Start(e.to_string()))?;
    let queue = Queue {
        packet_len: streaming.packet_len,
        packets: PACKETS,
        transfers: TRANSFERS,
    };
    let mut transfers = IsoIn::start(&interface, streaming.endpoint, queue)
        .map_err(|e| Error::Start(e.to_string()))?;

    let stop = Arc::new(AtomicBool::new(false));
    let counters = Counters {
        description: format!(
            "{RATE} Hz stereo (interface {}, alternate setting {}), {} frames a packet",
            streaming.interface, streaming.alternate, streaming.packet_frames
        )
        .into(),
        stats: Arc::default(),
    };
    let (stopped, stats) = (stop.clone(), counters.stats.clone());
    let reader = thread::Builder::new()
        .name("audio".into())
        .spawn(move || {
            let mut receiver = Receiver::new(streaming.packet_frames);
            let mut error = None;
            while !stopped.load(Ordering::Relaxed) {
                let got = transfers.next(Duration::from_millis(100), |p| receiver.packet(p));
                match got {
                    Ok(true) => {
                        on_frames(&receiver.transfer());
                        receiver.stats.restarts = transfers.failures();
                        *stats.lock().unwrap() = receiver.stats;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        error = Some(format!("the sound stream broke: {e}"));
                        break;
                    }
                }
            }
            drop(transfers);
            // Alternate setting 0 has no endpoint, which stops the stream.
            // Fails when the device is gone.
            let _ = interface.set_alt_setting(0).wait();
            // Released before `on_end`, which may lead to a new start.
            drop(interface);
            on_end(error);
        })
        .expect("spawn the audio thread");
    Ok(Audio {
        stop,
        reader: Some(reader),
        counters,
    })
}

impl Audio {
    pub fn counters(&self) -> Counters {
        self.counters.clone()
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Stats {
    packets: u64,
    /// Packets that failed.
    bad: u64,
    /// Packets that came without data.
    empty: u64,
    /// Platform status of the last packet that failed.
    last_bad: Option<i32>,
    /// Times the stream broke and was started again.
    restarts: u64,
}

impl diag::Sample for Counters {
    fn sample(&self, out: &mut diag::Snapshot) {
        let s = *self.stats.lock().unwrap();
        out.text("mode", &*self.description);
        out.counter("packets", s.packets);
        out.counter("bad", s.bad);
        out.counter("empty", s.empty);
        out.counter("restarts", s.restarts);
        if let Some(status) = s.last_bad {
            out.text("last_bad_status", format!("{status:#x}"));
        }
        out.rate("packets_per_s", "packets", 1.0);
    }
}

/// Packets lost over transfers that follow each other.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Burst {
    lost: u64,
    transfers: u64,
}

impl Burst {
    /// Count the packets that a transfer lost. Returns the burst that a
    /// transfer without loss ends.
    fn transfer(&mut self, lost: u64) -> Option<Burst> {
        if lost == 0 {
            return Some(std::mem::take(self)).filter(|b| b.transfers > 0);
        }
        self.lost += lost;
        self.transfers += 1;
        None
    }
}

/// Puts packets together to a stream without gaps.
struct Receiver {
    /// Frames that a packet stands for.
    packet_frames: usize,
    concealer: Concealer,
    /// From the packets since the last call of [`Receiver::transfer`].
    frames: Vec<Frame>,
    /// Packets lost since then.
    lost: u64,
    burst: Burst,
    stats: Stats,
}

impl Receiver {
    fn new(packet_frames: usize) -> Receiver {
        Receiver {
            packet_frames,
            concealer: Concealer::default(),
            frames: Vec::new(),
            lost: 0,
            burst: Burst::default(),
            stats: Stats::default(),
        }
    }

    /// A lost packet still took its time: leaving it out would drain the
    /// buffer of whoever plays the stream.
    fn packet(&mut self, packet: Packet<'_>) {
        self.stats.packets += 1;
        match packet {
            Ok([]) => self.stats.empty += 1,
            Ok(data) => {
                let (frames, _) = data.as_chunks::<4>();
                let frames = frames
                    .iter()
                    .map(|&[a, b, c, d]| [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]);
                self.concealer.received(frames, &mut self.frames);
                return;
            }
            Err(status) => {
                self.stats.bad += 1;
                self.stats.last_bad = Some(status);
            }
        }
        self.lost += 1;
        self.concealer.lost(self.packet_frames, &mut self.frames);
    }

    /// Take the frames of the transfer whose packets were all passed in.
    fn transfer(&mut self) -> Vec<Frame> {
        if let Some(burst) = self.burst.transfer(std::mem::take(&mut self.lost)) {
            let Burst { lost, transfers } = burst;
            tracing::info!(target: "audio", lost, transfers, "packets lost");
        }
        std::mem::take(&mut self.frames)
    }
}

struct Streaming {
    interface: u8,
    alternate: u8,
    endpoint: u8,
    packet_len: usize,
    packet_frames: usize,
}

/// The alternate setting that streams [`Frame`]s at [`RATE`].
fn streaming_interface(device: &nusb::Device) -> Result<Streaming, Error> {
    let config = device
        .active_configuration()
        .map_err(|e| Error::Unexpected(format!("no active configuration: {e}")))?;
    let full_speed = matches!(device.speed(), Some(Speed::Low | Speed::Full));
    config
        .interface_alt_settings()
        .filter(|a| (a.class(), a.subclass()) == (CLASS_AUDIO, SUBCLASS_STREAMING))
        .filter(|a| a.descriptors().any(|d| describes_frames(&d)))
        .find_map(|a| {
            let endpoint = a.endpoints().find(|e| {
                e.direction() == Direction::In && e.transfer_type() == TransferType::Isochronous
            })?;
            Some(Streaming {
                interface: a.interface_number(),
                alternate: a.alternate_setting(),
                endpoint: endpoint.address(),
                packet_len: endpoint.max_packet_size()
                    * usize::from(endpoint.packets_per_microframe()),
                packet_frames: packet_frames(full_speed, endpoint.interval()),
            })
        })
        .ok_or_else(|| Error::Unexpected(format!("no 16-bit stereo at {RATE} Hz")))
}

/// Whether a descriptor is the FORMAT_TYPE of 16-bit stereo PCM with
/// [`RATE`] among its rates.
fn describes_frames(descriptor: &[u8]) -> bool {
    const CS_INTERFACE: u8 = 0x24;
    const FORMAT_TYPE: u8 = 0x02;
    const TYPE_I: u8 = 0x01;
    let [
        _,
        CS_INTERFACE,
        FORMAT_TYPE,
        TYPE_I,
        2,
        2,
        16,
        count,
        rates @ ..,
    ] = descriptor
    else {
        return false;
    };
    let mut rates = rates.as_chunks::<3>().0.iter().take(usize::from(*count));
    rates.any(|&[a, b, c]| u32::from_le_bytes([a, b, c, 0]) == RATE)
}

/// Frames in one service interval, which is 2^(bInterval - 1) frames of 1 ms
/// at full speed and as many microframes of 125 us above it.
fn packet_frames(full_speed: bool, b_interval: u8) -> usize {
    let unit = if full_speed { 1000 } else { 125 };
    let micros = unit << (b_interval.clamp(1, 16) - 1);
    (u64::from(RATE) * micros / 1_000_000) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_format_of_the_chip_is_recognized() {
        let chip = [11, 0x24, 2, 1, 2, 2, 16, 1, 0x80, 0xBB, 0x00];
        assert!(describes_frames(&chip));
        let also_44_1 = [14, 0x24, 2, 1, 2, 2, 16, 2, 0x44, 0xAC, 0, 0x80, 0xBB, 0];
        assert!(describes_frames(&also_44_1));
        let cut = &chip[..10];
        let mono = [11, 0x24, 2, 1, 1, 2, 16, 1, 0x80, 0xBB, 0x00];
        let general = [7, 0x24, 1, 1, 1, 1, 0];
        for other in [cut, &mono, &general] {
            assert!(!describes_frames(other), "{other:?}");
        }
    }

    #[test]
    fn a_packet_of_the_chip_stands_for_one_millisecond() {
        assert_eq!(packet_frames(false, 4), 48);
        assert_eq!(packet_frames(false, 1), 6);
        assert_eq!(packet_frames(true, 1), 48);
    }

    /// The packets of one transfer, and the frames it gives.
    fn transfer(receiver: &mut Receiver, packets: &[Packet<'_>]) -> Vec<Frame> {
        packets.iter().for_each(|p| receiver.packet(*p));
        receiver.transfer()
    }

    #[test]
    fn packets_become_frames_in_order() {
        let mut r = Receiver::new(1);
        let packets: [Packet; 2] = [Ok(&[1, 0, 0xFF, 0xFF]), Ok(&[2, 1, 3, 0, 4, 0, 5, 0])];
        assert_eq!(transfer(&mut r, &packets), [[1, -1], [0x102, 3], [4, 5]]);
        assert_eq!(transfer(&mut r, &[Ok(&[7, 0, 8, 0])]), [[7, 8]]);
    }

    #[test]
    fn losses_in_a_row_are_one_burst() {
        let mut burst = Burst::default();
        assert_eq!(burst.transfer(0), None);
        assert_eq!((burst.transfer(2), burst.transfer(3)), (None, None));
        let both = Burst {
            lost: 5,
            transfers: 2,
        };
        assert_eq!(burst.transfer(0), Some(both));
        assert_eq!(burst.transfer(0), None);
    }

    #[test]
    fn lost_packets_are_counted_and_keep_their_time() {
        let mut r = Receiver::new(3);
        let packets: [Packet; 3] = [Ok(&[]), Err(-5), Ok(&[0; 12])];
        assert_eq!(transfer(&mut r, &packets).len(), 9);
        let stats = Stats {
            packets: 3,
            bad: 1,
            empty: 1,
            last_bad: Some(-5),
            restarts: 0,
        };
        assert_eq!(r.stats, stats);
    }
}
