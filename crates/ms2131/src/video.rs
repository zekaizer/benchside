//! The video stream: YUY2 frames over the bulk endpoint of the chip's UVC
//! streaming interface, or MJPEG ones that are decoded to YUY2.

use std::cmp::Reverse;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nusb::MaybeFuture;
use nusb::descriptors::TransferType;
use nusb::transfer::{
    Bulk, ControlIn, ControlOut, ControlType, Direction, In, Recipient, TransferError,
};

use crate::descriptors::{FrameKind, StreamingFrame, parse_frames};
use crate::jpeg::{Decoding, Losses};
use crate::payload::{Assembler, Length, Stats};

const CLASS_VIDEO: u8 = 0x0E;
const SUBCLASS_STREAMING: u8 = 0x02;
const SET_CUR: u8 = 0x01;
const GET_CUR: u8 = 0x81;
const VS_PROBE: u16 = 1;
const VS_COMMIT: u16 = 2;
const PROBE_LEN: usize = 26;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);
/// Used when the chip names no usable payload size (its stock value).
const DEFAULT_PAYLOAD: usize = 0x3C00;
/// Payloads per bulk transfer; a short payload ends its transfer early.
const PAYLOADS_PER_TRANSFER: usize = 16;
const TRANSFERS_IN_FLIGHT: usize = 8;
/// 60 fps in 100 ns units, with room for rounding.
const SHORTEST_INTERVAL: u32 = 166_000;
/// Failed transfers in a row that end the stream.
const MAX_FAILURES: u32 = 100;

/// What the stream delivers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

#[derive(Debug)]
pub enum Error {
    /// The OS or another program holds the video interface.
    Claim(nusb::Error),
    /// The device does not describe the stream of an MS2131.
    Unexpected(String),
    /// A request to the device failed.
    Request(&'static str, String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Claim(e) => write!(f, "cannot take the video interface: {e}"),
            Error::Unexpected(what) => write!(f, "not the video of an MS2131: {what}"),
            Error::Request(name, e) => write!(f, "{name} failed: {e}"),
        }
    }
}

impl std::error::Error for Error {}

type OnFrame = Box<dyn FnMut(&mut Vec<u8>) + Send>;

/// A negotiated stream that does not run yet.
pub struct Ready {
    mode: Mode,
    modes: Vec<Mode>,
    interface: nusb::Interface,
    endpoint: nusb::Endpoint<Bulk, In>,
    payload: usize,
    kind: FrameKind,
    description: String,
    /// The speed, as `nusb` names it.
    bus: String,
}

/// A running stream. Dropping it stops the stream and joins its thread.
pub struct Video {
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    counters: Counters,
}

/// The stream's counters, readable from any thread.
#[derive(Clone)]
pub struct Counters {
    description: Arc<str>,
    bus: Arc<str>,
    stats: Arc<Mutex<Stats>>,
    /// Only of a stream that is decoded.
    losses: Option<Arc<Losses>>,
}

/// Claim the video interface of `device` and negotiate the `wanted` mode, or
/// the first of [`Ready::modes`] if there is none or the device does not have
/// it.
pub fn open(device: &nusb::Device, wanted: Option<Mode>) -> Result<Ready, Error> {
    let vs = streaming_interface(device)?;
    let offers = offers(&vs.frames);
    let offer = offers.iter().find(|o| Some(o.mode) == wanted);
    let Offer {
        mode,
        kind,
        format_index,
        frame_index,
        interval,
    } = *offer
        .or(offers.first())
        .ok_or_else(|| Error::Unexpected("neither YUY2 nor MJPEG modes".into()))?;
    let interface = device
        .detach_and_claim_interface(vs.number)
        .wait()
        .map_err(Error::Claim)?;

    let mut probe = [0u8; PROBE_LEN];
    probe[0] = 1; // bmHint: dwFrameInterval is fixed
    probe[2] = format_index;
    probe[3] = frame_index;
    probe[4..8].copy_from_slice(&interval.to_le_bytes());
    let set = |name: &'static str, selector: u16, data: &[u8]| {
        interface
            .control_out(
                ControlOut {
                    control_type: ControlType::Class,
                    recipient: Recipient::Interface,
                    request: SET_CUR,
                    value: selector << 8,
                    index: u16::from(vs.number),
                    data,
                },
                CONTROL_TIMEOUT,
            )
            .wait()
            .map_err(|e| Error::Request(name, e.to_string()))
    };
    set("proposing the video mode", VS_PROBE, &probe)?;
    let answer = interface
        .control_in(
            ControlIn {
                control_type: ControlType::Class,
                recipient: Recipient::Interface,
                request: GET_CUR,
                value: VS_PROBE << 8,
                index: u16::from(vs.number),
                length: PROBE_LEN as u16,
            },
            CONTROL_TIMEOUT,
        )
        .wait()
        .map_err(|e| Error::Request("reading the video mode", e.to_string()))?;
    let complete = answer.len() == PROBE_LEN;
    set(
        "setting the video mode",
        VS_COMMIT,
        if complete { &answer } else { &probe },
    )?;
    let payload = if complete {
        payload_size(&answer)
    } else {
        DEFAULT_PAYLOAD
    };

    let mut endpoint = interface
        .endpoint::<Bulk, In>(vs.endpoint)
        .map_err(|e| Error::Request("opening the video endpoint", e.to_string()))?;
    // After Windows moves the video function from its camera driver to WinUSB
    // without a device reset, the chip sends nothing until the halt is cleared.
    endpoint
        .clear_halt()
        .wait()
        .map_err(|e| Error::Request("resetting the video endpoint", e.to_string()))?;
    // Transfers are split at `payload` bytes, so it must fill whole packets.
    let packet = endpoint.max_packet_size().max(1);
    if payload % packet != 0 {
        return Err(Error::Unexpected(format!(
            "payload size {payload} is not a multiple of the packet size {packet}"
        )));
    }

    let format = match kind {
        FrameKind::Mjpeg => "MJPEG",
        _ => "YUY2",
    };
    let description = format!(
        "{}x{} {format} @{:.2} fps (format {format_index}, frame {frame_index}, interval {interval}), payload {payload} B",
        mode.width, mode.height, mode.fps,
    );
    let bus = device.speed();
    let bus = bus.map_or("unknown".into(), |s| format!("{s:?}"));
    Ok(Ready {
        mode,
        modes: offers.iter().map(|o| o.mode).collect(),
        interface,
        endpoint,
        payload,
        kind,
        description,
        bus,
    })
}

impl Ready {
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Every mode of the device. The first is the usual one: 1920x1080, else
    /// the largest size, at the highest rate up to 60 fps.
    pub fn modes(&self) -> &[Mode] {
        &self.modes
    }

    /// Start streaming. Both callbacks run on threads of the stream, the last
    /// call of `on_frame` before `on_end`.
    /// `on_frame` gets every complete frame (packed YUY2) and may swap the
    /// buffer for another of the same length. `on_end` runs once, with the
    /// reason unless the stream was stopped by dropping it.
    pub fn start(
        self,
        on_frame: impl FnMut(&mut Vec<u8>) + Send + 'static,
        on_end: impl FnOnce(Option<String>) + Send + 'static,
    ) -> Video {
        let stop = Arc::new(AtomicBool::new(false));
        let counters = Counters {
            description: self.description.into(),
            bus: self.bus.into(),
            stats: Arc::default(),
            losses: (self.kind == FrameKind::Mjpeg).then(Arc::default),
        };
        let (stopped, stats) = (stop.clone(), counters.stats.clone());
        let (interface, mut endpoint, payload) = (self.interface, self.endpoint, self.payload);
        let (width, height) = (self.mode.width as usize, self.mode.height as usize);
        let yuy2_bytes = width * height * 2;
        let (length, mut on_frame): (Length, OnFrame) = match counters.losses.clone() {
            None => (Length::Exactly(yuy2_bytes), Box::new(on_frame)),
            Some(losses) => {
                let mut decoding = Decoding::start(width, height, losses, on_frame);
                let feed = move |jpeg: &mut Vec<u8>| decoding.feed(jpeg);
                (Length::UpTo(yuy2_bytes), Box::new(feed))
            }
        };
        let reader = thread::Builder::new()
            .name("video".into())
            .spawn(move || {
                for _ in 0..TRANSFERS_IN_FLIGHT {
                    let buffer = endpoint.allocate(payload * PAYLOADS_PER_TRANSFER);
                    endpoint.submit(buffer);
                }
                let mut assembler = Assembler::new(length);
                let mut failures = 0;
                let mut error = None;
                while !stopped.load(Ordering::Relaxed) {
                    let Some(done) = endpoint.wait_next_complete(Duration::from_millis(500)) else {
                        continue;
                    };
                    match done.status {
                        Ok(()) => {
                            failures = 0;
                            let data = &done.buffer[..done.actual_len];
                            assembler.feed_transfer(data, payload, &mut on_frame);
                            *stats.lock().unwrap() = assembler.stats;
                        }
                        Err(TransferError::Disconnected) => {
                            error = Some("the device was unplugged".into());
                            break;
                        }
                        Err(e) => {
                            failures += 1;
                            if failures == MAX_FAILURES {
                                error = Some(format!("video transfers keep failing: {e}"));
                                break;
                            }
                        }
                    }
                    let mut buffer = done.buffer;
                    buffer.clear();
                    endpoint.submit(buffer);
                }
                endpoint.cancel_all();
                while endpoint.pending() > 0
                    && endpoint
                        .wait_next_complete(Duration::from_secs(1))
                        .is_some()
                {}
                // Selecting alternate setting 0 again stops a bulk stream
                // (UVC 1.1, 4.3.1.1.1). Fails when the device is gone.
                let _ = interface.set_alt_setting(0).wait();
                // Released before `on_end`, which may lead to a new open.
                drop((endpoint, interface, on_frame));
                on_end(error);
            })
            .expect("spawn the video thread");
        Video {
            stop,
            reader: Some(reader),
            counters,
        }
    }
}

impl Video {
    pub fn counters(&self) -> Counters {
        self.counters.clone()
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(r) = self.reader.take() {
            let _ = r.join();
        }
    }
}

impl diag::Sample for Counters {
    fn sample(&self, out: &mut diag::Snapshot) {
        let s = *self.stats.lock().unwrap();
        out.text("mode", &*self.description);
        out.text("bus", &*self.bus);
        out.counter("payloads", s.payloads);
        out.counter("frames", s.frames);
        let mut dropped = s.dropped;
        if let Some(losses) = &self.losses {
            let [unreadable, late] =
                [&losses.unreadable, &losses.late].map(|c| c.load(Ordering::Relaxed));
            out.counter("unreadable", unreadable);
            out.counter("late", late);
            dropped += unreadable + late;
        }
        out.counter("dropped", dropped);
        out.counter("bad_headers", s.bad_headers);
        out.counter("pts_ticks", s.pts_ticks);
        out.counter("pts_steps", s.pts_steps);
        out.counter("stc_ticks", s.stc_ticks);
        out.counter("sof_steps", s.sof_steps);
        // A SOF step is 1 ms of bus time. The clock rate in the descriptor is
        // not the counter's (125 MHz stated, 125.33 MHz measured).
        out.ratio("source_fps", "pts_steps", "sof_steps", 1000.0);
        out.ratio("device_clock_hz", "stc_ticks", "sof_steps", 1000.0);
    }
}

struct StreamingInterface {
    number: u8,
    endpoint: u8,
    frames: Vec<StreamingFrame>,
}

/// The video-streaming interface with a bulk IN endpoint in alternate setting 0.
fn streaming_interface(device: &nusb::Device) -> Result<StreamingInterface, Error> {
    let config = device
        .active_configuration()
        .map_err(|e| Error::Unexpected(format!("no active configuration: {e}")))?;
    config
        .interface_alt_settings()
        .filter(|a| {
            (a.class(), a.subclass(), a.alternate_setting()) == (CLASS_VIDEO, SUBCLASS_STREAMING, 0)
        })
        .find_map(|a| {
            let endpoint = a.endpoints().find(|e| {
                e.direction() == Direction::In && e.transfer_type() == TransferType::Bulk
            })?;
            Some(StreamingInterface {
                number: a.interface_number(),
                endpoint: endpoint.address(),
                frames: parse_frames(a.descriptors().as_bytes()),
            })
        })
        .ok_or_else(|| Error::Unexpected("no bulk video interface".into()))
}

/// A mode and how the device is asked for it.
struct Offer {
    mode: Mode,
    kind: FrameKind,
    format_index: u8,
    frame_index: u8,
    /// 100 ns units.
    interval: u32,
}

/// The modes of `frames`, in the order of [`Ready::modes`]. In YUY2 where it
/// is offered, as MJPEG loses details.
fn offers(frames: &[StreamingFrame]) -> Vec<Offer> {
    let mut offers = offers_in(frames, FrameKind::Yuy2);
    for offer in offers_in(frames, FrameKind::Mjpeg) {
        if !offers.iter().any(|o| same_mode(&o.mode, &offer.mode)) {
            offers.push(offer);
        }
    }
    offers.sort_by_key(|o| {
        let full_hd = (o.mode.width, o.mode.height) == (1920, 1080);
        let size = o.mode.width * o.mode.height;
        // Up to 60 fps the fastest first, then the slowest of the others.
        let too_fast = o.interval < SHORTEST_INTERVAL;
        let rate = if too_fast { !o.interval } else { o.interval };
        (Reverse(full_hd), Reverse(size), too_fast, rate)
    });
    offers.dedup_by_key(|o| o.mode);
    offers
}

/// Two formats can round the interval of one rate differently.
fn same_mode(a: &Mode, b: &Mode) -> bool {
    (a.width, a.height) == (b.width, b.height) && (a.fps - b.fps).abs() < 0.01
}

fn offers_in(frames: &[StreamingFrame], kind: FrameKind) -> Vec<Offer> {
    let frames = frames.iter().filter(|f| f.kind == kind);
    frames
        .flat_map(|f| {
            let intervals = match f.intervals[..] {
                [] => std::slice::from_ref(&f.default_interval),
                _ => &f.intervals,
            };
            intervals.iter().map(|&interval| Offer {
                mode: Mode {
                    width: u32::from(f.width),
                    height: u32::from(f.height),
                    fps: fps(interval),
                },
                kind: f.kind,
                format_index: f.format_index,
                frame_index: f.frame_index,
                interval,
            })
        })
        .collect()
}

/// dwMaxPayloadTransferSize of a probe answer, if it is plausible.
fn payload_size(answer: &[u8]) -> usize {
    let size = u32::from_le_bytes([answer[22], answer[23], answer[24], answer[25]]) as usize;
    if (512..=0x10_0000).contains(&size) {
        size
    } else {
        DEFAULT_PAYLOAD
    }
}

fn fps(interval: u32) -> f64 {
    1e7 / f64::from(interval.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: FrameKind, width: u16, height: u16, intervals: &[u32]) -> StreamingFrame {
        StreamingFrame {
            kind,
            format_index: 1,
            frame_index: 1,
            width,
            height,
            default_interval: 333_333,
            intervals: intervals.to_vec(),
        }
    }

    /// The modes of `frames` as `(width, height, interval)`.
    fn modes(frames: &[StreamingFrame]) -> Vec<(u32, u32, u32)> {
        let offers = offers(frames).into_iter();
        offers
            .map(|o| (o.mode.width, o.mode.height, o.interval))
            .collect()
    }

    #[test]
    fn full_hd_comes_before_larger_and_smaller_sizes() {
        use FrameKind::Yuy2;
        let frames = [
            frame(Yuy2, 1280, 720, &[166_666]),
            frame(Yuy2, 3840, 2160, &[333_333]),
            frame(Yuy2, 1920, 1080, &[333_333, 166_666, 200_000]),
            frame(Yuy2, 1280, 720, &[166_666]),
        ];
        let expected = [
            (1920, 1080, 166_666),
            (1920, 1080, 200_000),
            (1920, 1080, 333_333),
            (3840, 2160, 333_333),
            (1280, 720, 166_666),
        ];
        assert_eq!(modes(&frames), expected);
    }

    #[test]
    fn rates_above_60_fps_come_last() {
        let f = [frame(
            FrameKind::Yuy2,
            1920,
            1080,
            &[41_666, 83_333, 166_666],
        )];
        let expected = [166_666, 83_333, 41_666].map(|i| (1920, 1080, i));
        assert_eq!(modes(&f), expected);
    }

    /// The modes of `frames` as `(width, interval, kind)`.
    fn kinds(frames: &[StreamingFrame]) -> Vec<(u32, u32, FrameKind)> {
        let offers = offers(frames).into_iter();
        offers.map(|o| (o.mode.width, o.interval, o.kind)).collect()
    }

    #[test]
    fn mjpeg_is_offered_where_there_is_no_yuy2() {
        use FrameKind::{Mjpeg, Yuy2};
        let mjpeg = [
            frame(Mjpeg, 1920, 1080, &[41_666, 166_666]),
            frame(Mjpeg, 3840, 2160, &[166_666]),
        ];
        let all = [
            (1920, 166_666, Mjpeg),
            (1920, 41_666, Mjpeg),
            (3840, 166_666, Mjpeg),
        ];
        assert_eq!(kinds(&mjpeg), all);

        // The same rate can be rounded another way.
        let both = [&mjpeg[..], &[frame(Yuy2, 1920, 1080, &[166_667, 333_333])]].concat();
        let expected = [
            (1920, 166_667, Yuy2),
            (1920, 333_333, Yuy2),
            (1920, 41_666, Mjpeg),
            (3840, 166_666, Mjpeg),
        ];
        assert_eq!(kinds(&both), expected);
    }

    #[test]
    fn other_formats_are_not_offered() {
        let f = [
            frame(FrameKind::Other, 1920, 1080, &[166_666]),
            frame(FrameKind::Yuy2, 640, 480, &[]),
        ];
        assert_eq!(modes(&f), [(640, 480, 333_333)]);
        assert_eq!(modes(&f[..1]), []);
    }

    #[test]
    fn an_implausible_payload_size_falls_back() {
        let mut answer = [0u8; PROBE_LEN];
        assert_eq!(payload_size(&answer), DEFAULT_PAYLOAD);
        answer[22..26].copy_from_slice(&0x3800u32.to_le_bytes());
        assert_eq!(payload_size(&answer), 0x3800);
    }
}
