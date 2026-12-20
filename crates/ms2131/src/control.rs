//! The signal of the target and the picture settings of the chip, over its
//! HID interface. `docs/ms2131-hid.md` describes the requests and registers.

use std::fmt;
use std::ops::RangeInclusive;
use std::time::Duration;

use nusb::transfer::{ControlIn, ControlOut, ControlType, Recipient};
use nusb::{MaybeFuture, Speed};

use crate::Model;

const CLASS_HID: u8 = 0x03;
const SET_REPORT: u8 = 0x09;
const GET_REPORT: u8 = 0x01;
/// A feature report (3); its ID, if it has one, is the low byte.
const FEATURE_REPORT: u16 = 0x0300;
/// Without its ID.
const REPORT_LEN: usize = 8;
/// The report of a Pro that takes commands.
const PRO_REPORT: u8 = 1;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(1);

const READ: u8 = 0xB5;
const WRITE: u8 = 0xB6;

const SIGNAL_STATE: u16 = 0xE180;
const SIGNAL_PRESENT: u8 = 0x07;
/// Active and blank pixels of a line.
const PIXELS: u16 = 0xE184;
/// Active and blank lines.
const LINES: u16 = 0xE18C;
/// From the smallest to the largest format of CTA-861.
const PICTURE_PIXELS: RangeInclusive<u16> = 640..=10240;
const PICTURE_LINES: RangeInclusive<u16> = 240..=4320;

const SCALING: u16 = 0xF601;
/// The bits of [`SCALING`] that fit all of the source into the mode. The chip
/// sets the others itself.
const SCALE_TO_MODE: u8 = 0b11;

const SHARPENING: u16 = 0xF6B0;
const SHARPNESS: u16 = 0xF6B4;
const COLOUR_PROCESSING: u16 = 0xF6B6;
const BRIGHTNESS: u16 = 0xF6C0;
const CONTRAST: u16 = 0xF6C1;
const SATURATION: u16 = 0xF6C2;
const HUE: u16 = 0xF6C3;

/// What the target sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    /// Active pixels of a line.
    pub width: u32,
    /// Active lines.
    pub height: u32,
}

/// How the chip changes the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureSettings {
    /// Added to the luma.
    pub brightness: i8,
    /// 128 changes nothing.
    pub contrast: u8,
    /// 128 changes nothing, 0 is grey.
    pub saturation: u8,
    /// 256ths of a turn.
    pub hue: u8,
    /// `None` is off. 64 changes nothing, less is softer.
    pub sharpness: Option<u8>,
    /// Off, the edges of colours are softer.
    pub colour_processing: bool,
}

/// What the chip has when its first stream runs.
impl Default for PictureSettings {
    fn default() -> PictureSettings {
        PictureSettings {
            brightness: 0,
            contrast: 0x80,
            saturation: 0x80,
            hue: 0,
            sharpness: Some(0x7A),
            colour_processing: true,
        }
    }
}

impl PictureSettings {
    /// The picture as the source sends it, as near as the chip can.
    pub const UNCHANGED: PictureSettings = PictureSettings {
        brightness: 0,
        contrast: 0x80,
        saturation: 0x80,
        hue: 0,
        sharpness: None,
        colour_processing: false,
    };

    /// The registers and their values, in the order to write them: the
    /// strength of the sharpening before the switch, so that a failure between
    /// them does not switch on another strength. `None` is a value that does
    /// not matter.
    fn registers(&self) -> [(u16, Option<u8>); 7] {
        [
            (SHARPNESS, self.sharpness),
            (SHARPENING, Some(self.sharpness.is_some().into())),
            (COLOUR_PROCESSING, Some(self.colour_processing.into())),
            (BRIGHTNESS, Some(self.brightness.cast_unsigned())),
            (CONTRAST, Some(self.contrast)),
            (SATURATION, Some(self.saturation)),
            (HUE, Some(self.hue)),
        ]
    }
}

#[derive(Debug)]
pub enum Error {
    /// The device has no HID interface.
    Missing,
    /// The OS or another program holds the HID interface.
    Claim(nusb::Error),
    /// A request to the device failed.
    Request(&'static str, String),
    /// The answer is not the one to a read of the register `address`.
    Answer { address: u16, answer: Vec<u8> },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Missing => write!(f, "the device has no HID interface"),
            Error::Claim(e) => write!(f, "cannot take the HID interface: {e}"),
            Error::Request(name, e) => write!(f, "{name} failed: {e}"),
            Error::Answer { address, answer } => {
                write!(f, "wrong answer to a read of {address:04X}: {answer:02X?}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The chip's HID interface.
pub struct Control {
    model: Model,
    registers: Registers<Hid>,
}

impl Control {
    /// Claims the HID interface of `device`.
    pub fn open(device: &nusb::Device) -> Result<Control, Error> {
        let model = Model::of(device.device_descriptor().product_id());
        let configuration = device.active_configuration().ok();
        let mut interfaces = configuration
            .iter()
            .flat_map(|c| c.interface_alt_settings());
        let number = interfaces
            .find(|i| i.class() == CLASS_HID)
            .ok_or(Error::Missing)?
            .interface_number();
        let interface = device
            .detach_and_claim_interface(number)
            .wait()
            .map_err(Error::Claim)?;
        Ok(Control {
            model,
            registers: Registers(Hid {
                interface,
                number,
                report_id: report_id(model, device.speed()),
            }),
        })
    }

    /// Whether the registers that the other methods write are known for this
    /// model. If not, only [`Control::signal`] may be called.
    pub fn can_write(&self) -> bool {
        self.model == Model::Standard
    }

    /// What the target sends; `None` without a signal, or while it changes.
    /// Takes about 33 ms with a signal and breaks 20 to 40 packets of a
    /// running sound stream.
    pub fn signal(&mut self) -> Result<Option<Signal>, Error> {
        match self.model {
            Model::Standard => self.registers.signal(),
            Model::Pro => self.registers.signal_of_pro(),
        }
    }

    /// Write all of `picture`, whatever the chip has now. After an error, the
    /// chip has a part of it.
    ///
    /// A stream in another mode than the one before switches sharpening on
    /// and resets brightness, contrast, saturation and hue before its first
    /// frame arrives. What is written before that may be lost.
    pub fn set_picture(&mut self, picture: &PictureSettings) -> Result<(), Error> {
        self.registers.set_picture(picture)
    }

    /// Write only what differs between `old`, which the chip has, and `new`.
    /// After an error, the chip has a part of the change.
    pub fn change_picture(
        &mut self,
        old: &PictureSettings,
        new: &PictureSettings,
    ) -> Result<(), Error> {
        self.registers.change_picture(old, new)
    }

    /// Make the next stream show all of the source in every mode. Counts for
    /// streams that start afterwards.
    pub fn scale_to_mode(&mut self) -> Result<(), Error> {
        self.registers.scale_to_mode()
    }
}

/// The two requests of the HID interface.
trait Reports {
    fn set(&mut self, report: &[u8; REPORT_LEN]) -> Result<(), Error>;
    fn get(&mut self) -> Result<Vec<u8>, Error>;
}

struct Hid {
    interface: nusb::Interface,
    number: u8,
    report_id: Option<u8>,
}

impl Hid {
    fn value(&self) -> u16 {
        FEATURE_REPORT | u16::from(self.report_id.unwrap_or(0))
    }
}

impl Reports for Hid {
    fn set(&mut self, report: &[u8; REPORT_LEN]) -> Result<(), Error> {
        let request = ControlOut {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: SET_REPORT,
            value: self.value(),
            index: u16::from(self.number),
            data: &framed(self.report_id, report),
        };
        let sent = self.interface.control_out(request, CONTROL_TIMEOUT).wait();
        sent.map_err(|e| Error::Request("sending a HID report", e.to_string()))
    }

    fn get(&mut self) -> Result<Vec<u8>, Error> {
        let request = ControlIn {
            control_type: ControlType::Class,
            recipient: Recipient::Interface,
            request: GET_REPORT,
            value: self.value(),
            index: u16::from(self.number),
            length: (REPORT_LEN + usize::from(self.report_id.is_some())) as u16,
        };
        let answer = self.interface.control_in(request, CONTROL_TIMEOUT).wait();
        let answer = answer.map(|a| unframed(self.report_id, a));
        answer.map_err(|e| Error::Request("reading a HID report", e.to_string()))
    }
}

/// `report` as it goes over USB: behind its ID if it has one.
fn framed(id: Option<u8>, report: &[u8; REPORT_LEN]) -> Vec<u8> {
    id.into_iter().chain(*report).collect()
}

/// The report in `answer`, without its ID. One with another ID stays as it is.
fn unframed(id: Option<u8>, mut answer: Vec<u8>) -> Vec<u8> {
    if id.is_some() && answer.first().copied() == id {
        answer.remove(0);
    }
    answer
}

/// The ID of the report that takes commands.
fn report_id(model: Model, speed: Option<Speed>) -> Option<u8> {
    match (model, speed) {
        (Model::Standard, _) | (Model::Pro, Some(Speed::Low | Speed::Full)) => None,
        (Model::Pro, _) => Some(PRO_REPORT),
    }
}

/// What the chip measures of the signal. The blanks only serve to notice a
/// change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Timing {
    pixels: u16,
    blank_pixels: u16,
    lines: u16,
    blank_lines: u16,
}

/// The registers of the chip: bytes with a 16-bit address.
struct Registers<R>(R);

impl<R: Reports> Registers<R> {
    /// A size counts only if it is the same before and after the chip says
    /// that there is a signal - while the signal changes, single readings are
    /// wrong.
    fn signal(&mut self) -> Result<Option<Signal>, Error> {
        let Some(before) = self.timing()? else {
            return Ok(None);
        };
        let [state, ..] = self.read(SIGNAL_STATE)?;
        if state != SIGNAL_PRESENT || self.timing()? != Some(before) {
            return Ok(None);
        }
        Ok(Some(Signal {
            width: before.pixels.into(),
            height: before.lines.into(),
        }))
    }

    /// As [`Registers::signal`], for a Pro: what its register of the state
    /// holds is not known. With two pixels a clock, which is how 4K at 50 and
    /// 60 Hz can come, it counts half the width.
    fn signal_of_pro(&mut self) -> Result<Option<Signal>, Error> {
        let Some(before) = self.timing()? else {
            return Ok(None);
        };
        if self.timing()? != Some(before) {
            return Ok(None);
        }
        let halved = matches!((before.pixels, before.lines), (1920 | 2048, 2160));
        Ok(Some(Signal {
            width: u32::from(before.pixels) * if halved { 2 } else { 1 },
            height: before.lines.into(),
        }))
    }

    /// One reading of the timing; `None` if it cannot be that of a picture.
    fn timing(&mut self) -> Result<Option<Timing>, Error> {
        let [pixels, blank_pixels] = self.read_words(PIXELS)?;
        if !PICTURE_PIXELS.contains(&pixels) {
            return Ok(None);
        }
        let [lines, blank_lines] = self.read_words(LINES)?;
        Ok(PICTURE_LINES.contains(&lines).then_some(Timing {
            pixels,
            blank_pixels,
            lines,
            blank_lines,
        }))
    }

    fn set_picture(&mut self, picture: &PictureSettings) -> Result<(), Error> {
        for (address, value) in picture.registers() {
            if let Some(value) = value {
                self.write(address, value)?;
            }
        }
        Ok(())
    }

    fn change_picture(
        &mut self,
        old: &PictureSettings,
        new: &PictureSettings,
    ) -> Result<(), Error> {
        for ((_, old), (address, new)) in old.registers().into_iter().zip(new.registers()) {
            if let Some(value) = new
                && old != new
            {
                self.write(address, value)?;
            }
        }
        Ok(())
    }

    fn scale_to_mode(&mut self) -> Result<(), Error> {
        let [scaling, ..] = self.read(SCALING)?;
        if scaling & SCALE_TO_MODE == SCALE_TO_MODE {
            return Ok(());
        }
        self.write(SCALING, scaling | SCALE_TO_MODE)
    }

    fn read_words(&mut self, address: u16) -> Result<[u16; 2], Error> {
        let [a, b, c, d] = self.read(address)?;
        Ok([u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])])
    }

    /// The four registers from `address` on.
    fn read(&mut self, address: u16) -> Result<[u8; 4], Error> {
        let [high, low] = address.to_be_bytes();
        self.0.set(&[READ, high, low, 0, 0, 0, 0, 0])?;
        let answer = self.0.get()?;
        match answer[..] {
            [READ, h, l, a, b, c, d, _] if [h, l] == [high, low] => Ok([a, b, c, d]),
            _ => Err(Error::Answer { address, answer }),
        }
    }

    fn write(&mut self, address: u16, value: u8) -> Result<(), Error> {
        let [high, low] = address.to_be_bytes();
        self.0.set(&[WRITE, high, low, value, 0, 0, 0, 0])
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    const FULL_HD: Signal = Signal {
        width: 1920,
        height: 1080,
    };

    /// Registers behind the requests that the description names.
    #[derive(Default)]
    struct FakeChip {
        registers: HashMap<u16, u8>,
        /// The answer to the next GET_REPORT.
        answer: Option<Vec<u8>>,
        reads: usize,
        writes: Vec<(u16, u8)>,
        /// Registers that change before the read with this number, from 0.
        changes: Vec<(usize, u16, u8)>,
        /// The write with this number, from 0, and all after it fail.
        failing_write: Option<usize>,
        /// GET_REPORT fails in the read with this number, from 0.
        failing_read: Option<usize>,
        /// Makes an answer wrong.
        spoil: Option<fn(&mut Vec<u8>)>,
    }

    impl Reports for FakeChip {
        fn set(&mut self, report: &[u8; REPORT_LEN]) -> Result<(), Error> {
            assert_eq!(self.answer, None, "a request inside a read");
            match *report {
                [0xB5, hi, lo, 0, 0, 0, 0, 0] => {
                    for &(read, address, value) in &self.changes {
                        if read == self.reads {
                            self.registers.insert(address, value);
                        }
                    }
                    self.reads += 1;
                    let address = u16::from_be_bytes([hi, lo]);
                    let values = (address..address + 4).map(|a| self.register(a));
                    let mut answer: Vec<u8> = [0xB5, hi, lo].into_iter().chain(values).collect();
                    answer.push(0);
                    if let Some(spoil) = self.spoil {
                        spoil(&mut answer);
                    }
                    self.answer = Some(answer);
                }
                [0xB6, hi, lo, value, 0, 0, 0, 0] => {
                    if self.failing_write.is_some_and(|n| self.writes.len() >= n) {
                        return Err(Error::Request("a write", "stall".into()));
                    }
                    let address = u16::from_be_bytes([hi, lo]);
                    self.writes.push((address, value));
                    self.registers.insert(address, value);
                }
                _ => panic!("unknown report {report:02X?}"),
            }
            Ok(())
        }

        fn get(&mut self) -> Result<Vec<u8>, Error> {
            let answer = self.answer.take().expect("GET_REPORT without a read");
            if self.failing_read == Some(self.reads - 1) {
                return Err(Error::Request("a read", "stall".into()));
            }
            Ok(answer)
        }
    }

    impl FakeChip {
        fn register(&self, address: u16) -> u8 {
            self.registers.get(&address).copied().unwrap_or(0)
        }

        fn set_word(&mut self, address: u16, value: u16) {
            self.registers.extend(word(address, value));
        }
    }

    /// The two bytes of a little-endian register.
    fn word(address: u16, value: u16) -> [(u16, u8); 2] {
        let [low, high] = value.to_le_bytes();
        [(address, low), (address + 1, high)]
    }

    fn chip_with_signal(width: u16, height: u16) -> Registers<FakeChip> {
        let mut chip = FakeChip::default();
        chip.registers.insert(0xE180, 0x07);
        chip.set_word(0xE184, width);
        chip.set_word(0xE186, 280);
        chip.set_word(0xE18C, height);
        chip.set_word(0xE18E, 45);
        Registers(chip)
    }

    /// As after power on, with the first stream running.
    fn chip_with_stream() -> Registers<FakeChip> {
        let registers = [
            (0xF6B0, 0x01),
            (0xF6B4, 0x7A),
            (0xF6B6, 0x01),
            (0xF6C0, 0x00),
            (0xF6C1, 0x80),
            (0xF6C2, 0x80),
            (0xF6C3, 0x00),
        ];
        Registers(FakeChip {
            registers: registers.into(),
            ..FakeChip::default()
        })
    }

    #[test]
    fn the_signal_is_its_active_pixels_and_lines() {
        let mut r = chip_with_signal(1920, 1080);
        assert_eq!(r.signal().unwrap(), Some(FULL_HD));
        assert_eq!(r.0.reads, 5);
        assert_eq!(r.0.writes, []);
    }

    #[test]
    fn no_signal_takes_one_read() {
        let mut r = chip_with_signal(0, 0);
        r.0.registers.insert(0xE180, 0x00);
        r.0.set_word(0xE18E, 0xFFFF);
        assert_eq!(r.signal().unwrap(), None);
        assert_eq!(r.0.reads, 1);
    }

    #[test]
    fn sizes_without_a_present_signal_are_none() {
        for state in [0x00, 0x01, 0x02] {
            let mut r = chip_with_signal(1920, 1080);
            r.0.registers.insert(0xE180, state);
            assert_eq!(r.signal().unwrap(), None, "{state:02X}");
        }
    }

    #[test]
    fn sizes_that_are_no_picture_are_none() {
        let seen = |width, height| {
            let signal = chip_with_signal(width, height).signal().unwrap();
            signal.map(|s| (s.width, s.height))
        };
        assert_eq!(seen(640, 240), Some((640, 240)));
        assert_eq!(seen(10240, 4320), Some((10240, 4320)));
        for (width, height) in [
            (0, 1080),
            (1920, 0),
            (639, 1080),
            (1920, 239),
            (10241, 1080),
            (1920, 4321),
            (0xFFFF, 0xFFFF),
        ] {
            assert_eq!(seen(width, height), None, "{width}x{height}");
        }
    }

    /// Read 2 is the one of the signal's state, between the two of the sizes.
    #[test]
    fn a_size_is_one_that_the_chip_had_before_and_after_the_state() {
        for (width_at, lines_at) in (0..=5).flat_map(|w| (0..=5).map(move |l| (w, l))) {
            let mut r = chip_with_signal(1920, 1080);
            let width = word(0xE184, 1280).map(|(a, v)| (width_at, a, v));
            let lines = word(0xE18C, 720).map(|(a, v)| (lines_at, a, v));
            r.0.changes = [width, lines].concat();
            let at_state = Signal {
                width: if width_at <= 2 { 1280 } else { 1920 },
                height: if lines_at <= 2 { 720 } else { 1080 },
            };
            let seen = r.signal().unwrap();
            let between = [width_at, lines_at].iter().any(|at| (2..=3).contains(at));
            let at = format!("width before read {width_at}, lines before read {lines_at}");
            assert!(
                seen.is_none_or(|s| !between && s == at_state),
                "{at}: {seen:?}"
            );
        }
    }

    #[test]
    fn a_value_that_is_wrong_for_one_read_gives_none() {
        // (read that sees it, register, wrong, right)
        for (read, address, wrong, right) in [
            (0, 0xE184, 1918, 1920),
            (1, 0xE18C, 1079, 1080),
            (1, 0xE18E, 46, 45),
            (3, 0xE186, 0, 280),
            (3, 0xE184, 0, 1920),
            (4, 0xE18C, 1081, 1080),
        ] {
            let mut r = chip_with_signal(1920, 1080);
            let appears = word(address, wrong).map(|(a, v)| (read, a, v));
            let goes = word(address, right).map(|(a, v)| (read + 1, a, v));
            r.0.changes = [appears, goes].concat();
            assert_eq!(r.signal().unwrap(), None, "read {read}, {address:04X}");
        }
    }

    #[test]
    fn an_answer_to_another_request_is_an_error() {
        let spoils: [fn(&mut Vec<u8>); 5] = [
            |a| a[0] = 0xB6,
            |a| a[1] ^= 1,
            |a| a[2] ^= 1,
            |a| a.truncate(7),
            |a| a.clear(),
        ];
        for spoil in spoils {
            let mut r = chip_with_signal(1920, 1080);
            r.0.spoil = Some(spoil);
            let result = r.signal();
            assert!(
                matches!(
                    result,
                    Err(Error::Answer {
                        address: 0xE184,
                        ..
                    })
                ),
                "{result:?}"
            );
        }
    }

    #[test]
    fn a_failed_read_is_an_error() {
        for failing in 0..5 {
            let mut r = chip_with_signal(1920, 1080);
            r.0.failing_read = Some(failing);
            let result = r.signal();
            assert!(matches!(result, Err(Error::Request(..))), "{result:?}");
            assert_eq!(r.0.reads, failing + 1);
        }
    }

    /// What [`FakeChip`] has no register for, as the state of a Pro is not known.
    #[test]
    fn the_signal_of_a_pro_is_a_size_that_stays() {
        let seen = |width, height| {
            let mut r = chip_with_signal(width, height);
            r.0.registers.insert(0xE180, 0x55);
            let signal = r.signal_of_pro().unwrap();
            assert_eq!(r.0.writes, []);
            signal.map(|s| (s.width, s.height))
        };
        assert_eq!(seen(1920, 1080), Some((1920, 1080)));
        assert_eq!(seen(2560, 1440), Some((2560, 1440)));
        assert_eq!(seen(0, 0), None);
        // Two pixels a clock.
        assert_eq!(seen(1920, 2160), Some((3840, 2160)));
        assert_eq!(seen(2048, 2160), Some((4096, 2160)));
        assert_eq!(seen(3840, 2160), Some((3840, 2160)));
    }

    #[test]
    fn a_size_of_a_pro_that_changes_is_none() {
        for (read, address, value) in [(1, 0xE18C, 720), (2, 0xE184, 1280), (3, 0xE18C, 720)] {
            let mut r = chip_with_signal(1920, 1080);
            r.0.changes = word(address, value).map(|(a, v)| (read, a, v)).to_vec();
            let seen = r.signal_of_pro().unwrap();
            // Before the second reading of a register, it was the first one's.
            let before = read == 1;
            assert_eq!(seen.is_some(), before, "read {read}, {address:04X}");
        }
    }

    #[test]
    fn only_a_pro_names_its_report_and_not_at_full_speed() {
        use Speed::{Full, High, Super, SuperPlus};
        for speed in [Some(High), Some(Super), Some(SuperPlus), None] {
            assert_eq!(report_id(Model::Pro, speed), Some(1), "{speed:?}");
            assert_eq!(report_id(Model::Standard, speed), None, "{speed:?}");
        }
        assert_eq!(report_id(Model::Pro, Some(Full)), None);
        assert_eq!(report_id(Model::Standard, Some(Full)), None);
    }

    #[test]
    fn a_report_goes_behind_its_id() {
        let report = [0xB5, 0xF0, 0x1F, 0, 0, 0, 0, 0];
        assert_eq!(framed(None, &report), report);
        let with_id = [0x01, 0xB5, 0xF0, 0x1F, 0, 0, 0, 0, 0];
        assert_eq!(framed(Some(1), &report), with_id);
        assert_eq!(unframed(Some(1), with_id.to_vec()), report);
        assert_eq!(unframed(None, report.to_vec()), report);
        // Another one than asked for is left to be refused.
        let other = [&[0x02], &report[..]].concat();
        assert_eq!(unframed(Some(1), other.clone()), other);
        assert!(unframed(Some(1), vec![]).is_empty());
    }

    #[test]
    fn every_setting_is_written_to_its_register() {
        let mut r = chip_with_stream();
        r.set_picture(&PictureSettings {
            brightness: -1,
            contrast: 0x90,
            saturation: 0x00,
            hue: 0xFF,
            sharpness: Some(0x40),
            colour_processing: false,
        })
        .unwrap();
        let expected = [
            (0xF6B0, 0x01),
            (0xF6B4, 0x40),
            (0xF6B6, 0x00),
            (0xF6C0, 0xFF),
            (0xF6C1, 0x90),
            (0xF6C2, 0x00),
            (0xF6C3, 0xFF),
        ];
        assert_eq!(r.0.registers, expected.into());
        assert_eq!((r.0.writes.len(), r.0.reads), (7, 0));
    }

    #[test]
    fn no_sharpness_switches_it_off() {
        let mut r = chip_with_stream();
        let picture = PictureSettings {
            sharpness: None,
            ..PictureSettings::default()
        };
        r.set_picture(&picture).unwrap();
        assert_eq!(r.0.register(0xF6B0), 0x00);
    }

    #[test]
    fn the_default_is_what_the_chip_has() {
        let mut r = chip_with_stream();
        let before = r.0.registers.clone();
        r.set_picture(&PictureSettings::default()).unwrap();
        assert_eq!(r.0.registers, before);
        // Also when the chip has something else.
        let mut r = Registers(FakeChip::default());
        r.set_picture(&PictureSettings::default()).unwrap();
        assert_eq!(r.0.registers, before);
    }

    #[test]
    fn a_failed_write_never_leaves_sharpening_on_with_an_old_strength() {
        let picture = PictureSettings {
            sharpness: Some(0x50),
            ..PictureSettings::default()
        };
        for failing in 0..7 {
            let mut r = chip_with_stream();
            r.0.registers.insert(0xF6B0, 0x00);
            r.0.failing_write = Some(failing);
            let result = r.set_picture(&picture);
            assert!(matches!(result, Err(Error::Request(..))), "{result:?}");
            assert_eq!(r.0.writes.len(), failing);
            let sharpening = (r.0.register(0xF6B0), r.0.register(0xF6B4));
            assert_ne!(sharpening, (0x01, 0x7A), "write {failing} failed");
        }
    }

    /// What `change_picture` writes to a chip that has `old`.
    fn change(old: PictureSettings, new: PictureSettings) -> Vec<(u16, u8)> {
        let mut r = Registers(FakeChip::default());
        r.change_picture(&old, &new).unwrap();
        assert_eq!(r.0.reads, 0);
        r.0.writes
    }

    #[test]
    fn a_change_writes_only_what_differs() {
        let old = PictureSettings::default();
        let brightness = PictureSettings {
            brightness: -2,
            ..old
        };
        let contrast = PictureSettings {
            contrast: 0x81,
            ..old
        };
        let saturation = PictureSettings {
            saturation: 0,
            ..old
        };
        let hue = PictureSettings { hue: 1, ..old };
        let colours = PictureSettings {
            colour_processing: !old.colour_processing,
            ..old
        };
        assert_eq!(change(old, old), []);
        assert_eq!(change(old, brightness), [(0xF6C0, 0xFE)]);
        assert_eq!(change(old, contrast), [(0xF6C1, 0x81)]);
        assert_eq!(change(old, saturation), [(0xF6C2, 0x00)]);
        assert_eq!(change(old, hue), [(0xF6C3, 0x01)]);
        assert_eq!(change(old, colours), [(0xF6B6, 0x00)]);
        assert_eq!(change(hue, contrast).len(), 2);
    }

    #[test]
    fn a_change_of_sharpness_writes_what_it_needs() {
        let sharpness = |sharpness| PictureSettings {
            sharpness,
            ..PictureSettings::default()
        };
        let (off, soft, sharp) = (sharpness(None), sharpness(Some(0)), sharpness(Some(0x7A)));
        assert_eq!(change(off, off), []);
        assert_eq!(change(soft, sharp), [(0xF6B4, 0x7A)]);
        assert_eq!(change(sharp, off), [(0xF6B0, 0x00)]);
        // The strength comes first: the chip may have any while it is off.
        assert_eq!(change(off, sharp), [(0xF6B4, 0x7A), (0xF6B0, 0x01)]);
        assert_eq!(change(off, soft), [(0xF6B4, 0x00), (0xF6B0, 0x01)]);
    }

    #[test]
    fn a_failed_change_ends_there() {
        let new = PictureSettings::default();
        let old = PictureSettings {
            sharpness: None,
            ..new
        };
        let mut r = Registers(FakeChip {
            failing_write: Some(1),
            ..FakeChip::default()
        });
        let result = r.change_picture(&old, &new);
        assert!(matches!(result, Err(Error::Request(..))), "{result:?}");
        assert_eq!(r.0.writes, [(0xF6B4, 0x7A)]);
    }

    /// What `scale_to_mode` writes to a chip that has `scaling` in F601.
    fn scale(scaling: u8) -> Vec<(u16, u8)> {
        let mut r = Registers(FakeChip {
            registers: [(0xF601, scaling), (0xF602, 0xFF)].into(),
            ..FakeChip::default()
        });
        r.scale_to_mode().unwrap();
        assert_eq!(r.0.reads, 1, "{scaling:02X}");
        r.0.writes
    }

    #[test]
    fn scaling_is_switched_on_and_the_other_bits_stay() {
        for (before, after) in [
            (0x00, 0x03),
            (0x50, 0x53),
            (0x45, 0x47),
            (0x46, 0x47),
            (0xFC, 0xFF),
        ] {
            assert_eq!(scale(before), [(0xF601, after)], "{before:02X}");
        }
    }

    #[test]
    fn scaling_that_is_on_is_not_written() {
        for on in [0x03, 0x47, 0x53, 0xFF] {
            assert_eq!(scale(on), [], "{on:02X}");
        }
    }

    #[test]
    fn a_failed_read_of_the_scaling_writes_nothing() {
        let mut r = Registers(FakeChip {
            failing_read: Some(0),
            ..FakeChip::default()
        });
        let result = r.scale_to_mode();
        assert!(matches!(result, Err(Error::Request(..))), "{result:?}");
        assert_eq!(r.0.writes, []);
    }

    #[test]
    fn a_failed_write_of_the_scaling_is_an_error() {
        let mut r = Registers(FakeChip {
            failing_write: Some(0),
            ..FakeChip::default()
        });
        let result = r.scale_to_mode();
        assert!(matches!(result, Err(Error::Request(..))), "{result:?}");
    }
}
