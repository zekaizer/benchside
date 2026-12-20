//! The NanoKVM-USBs attached to this computer.

use std::sync::Arc;
use std::time::Duration;

use ch9329::{Ch343, Chip};
use ms2131::control::{self, Control};
use ms2131::{audio, video};
use usb::Location;

use crate::{
    Bus, CaptureChip, Mode, Notify, OnEnd, OpenError, Part, PictureSettings, Signal, Stream, Unit,
    input, picture, sound,
};

pub struct Attached {
    /// For the states of the input and the sound.
    pub notify: Notify,
    pub link: input::Link,
}

fn unit(info: &nusb::DeviceInfo) -> Unit {
    Unit {
        serial: info.serial_number().map(str::to_string),
        location: Location::of(info),
    }
}

fn list(ids: &[(u16, u16)]) -> Result<Vec<nusb::DeviceInfo>, String> {
    usb::list(ids).map_err(|e| format!("cannot list USB devices: {e}"))
}

fn capture_chips() -> Result<Vec<nusb::DeviceInfo>, String> {
    list(&ms2131::USB_IDS)
}

pub(crate) fn units() -> Result<Vec<Unit>, String> {
    Ok(capture_chips()?.iter().map(unit).collect())
}

pub(crate) fn capture_chip(wanted: &Unit) -> Result<nusb::DeviceInfo, String> {
    let mut chips = capture_chips()?.into_iter();
    let found = chips.find(|chip| unit(chip) == *wanted);
    found.ok_or_else(|| "the device was unplugged".into())
}

/// The serial adapter of the device whose capture chip is at `capture`, if it
/// is there.
pub(crate) fn serial_adapter(capture: &Location) -> Result<Option<nusb::DeviceInfo>, String> {
    let places = |devices: &[nusb::DeviceInfo]| -> Vec<Location> {
        devices.iter().map(Location::of).collect()
    };
    let mut adapters = list(&[Ch343::USB_ID])?;
    let found = usb::partner(capture, &places(&capture_chips()?), &places(&adapters));
    Ok(found.map(|i| adapters.swap_remove(i)))
}

/// The keyboard chip of the device whose capture chip is at `capture`.
fn keyboard_chip(capture: &Location) -> Result<Chip<Ch343>, String> {
    let info = serial_adapter(capture)?.ok_or("the serial adapter of this device was not found")?;
    let device = usb::open(&info).map_err(|e| format!("cannot open the serial adapter: {e}"))?;
    let adapter = Ch343::claim(&device)
        .map_err(|e| format!("cannot take the serial adapter: {e}{NEEDED}"))?;
    Ok(Chip::new(adapter))
}

fn parts(capture: &nusb::DeviceInfo) -> Vec<Part> {
    let names = ["video", "sound", "settings"].into_iter();
    let mut parts: Vec<Part> = names
        .zip(ms2131::FUNCTIONS)
        .map(|(name, interface)| Part {
            name,
            about: about(capture, Some(interface)),
        })
        .collect();
    let adapter = serial_adapter(&Location::of(capture));
    parts.push(Part {
        name: "serial_adapter",
        about: match adapter {
            Ok(Some(adapter)) => about(&adapter, None),
            Ok(None) => "not found".into(),
            Err(e) => e,
        },
    });
    parts
}

fn about(info: &nusb::DeviceInfo, interface: Option<u8>) -> String {
    let (vid, pid) = (info.vendor_id(), info.product_id());
    let function = interface.map_or(String::new(), |i| format!(" interface {i}"));
    let place = Location::of(info);
    let text = format!("{vid:04X}:{pid:04X}{function} at {place}");
    #[cfg(windows)]
    let text = format!("{text}, driver {}", crate::driver::name(info, interface));
    text
}

fn refused(error: &nusb::Error, why: String) -> OpenError {
    match error.kind() {
        nusb::ErrorKind::Busy => OpenError::Busy(why),
        _ => OpenError::Other(why),
    }
}

/// What taking an interface from the OS needs.
const NEEDED: &str = if cfg!(windows) {
    ". The device is not set up, or another program has it."
} else if cfg!(target_os = "macos") {
    ". Benchside was not started with sudo, or another program has it."
} else {
    ""
};

/// The longest wait for the first frame.
const FIRST_FRAME: Duration = Duration::from_secs(1);

impl CaptureChip for Control {
    fn adjust(
        &mut self,
        old: Option<&PictureSettings>,
        new: &PictureSettings,
    ) -> Result<(), String> {
        let done = match old {
            Some(old) => self.change_picture(old, new),
            None => self.set_picture(new),
        };
        done.map_err(|e| e.to_string())
    }

    fn signal(&mut self) -> Result<Option<Signal>, String> {
        Control::signal(self).map_err(|e| e.to_string())
    }
}

impl Bus for Attached {
    fn list(&mut self) -> Result<Vec<Unit>, String> {
        units()
    }

    #[cfg(windows)]
    fn is_set_up(&mut self, unit: &Unit) -> Result<bool, String> {
        crate::driver::is_set_up(unit).map_err(|e| format!("cannot tell the driver: {e}"))
    }

    #[cfg(not(windows))]
    fn is_set_up(&mut self, _: &Unit) -> Result<bool, String> {
        Ok(true)
    }

    fn open(
        &mut self,
        wanted: &Unit,
        mode: Option<Mode>,
        settings: PictureSettings,
        on_end: OnEnd,
    ) -> Result<Stream, OpenError> {
        let info = capture_chip(wanted)?;
        let device =
            usb::open(&info).map_err(|e| refused(&e, format!("cannot open the device: {e}")))?;
        let mut chip = Control::open(&device).map_err(|e| match &e {
            control::Error::Claim(cause) => refused(cause, format!("{e}{NEEDED}")),
            e => e.to_string().into(),
        })?;
        let adjustable = chip.can_write();
        // Before the sound starts: reading breaks it.
        let source = match chip.signal() {
            Ok(source) => source,
            // How to read it from this model is not certain, and its picture does
            // not need it.
            Err(error) if !adjustable => {
                tracing::warn!(target: "device", %error, "cannot tell what the target sends");
                None
            }
            Err(e) => return Err(e.to_string().into()),
        };
        // Before the video starts, which takes it over.
        if adjustable {
            chip.scale_to_mode().map_err(|e| e.to_string())?;
        }
        let ready = video::open(&device, mode).map_err(|e| match &e {
            video::Error::Claim(cause) => refused(cause, format!("{e}{NEEDED}")),
            e => e.to_string().into(),
        })?;
        let (mode, modes) = (ready.mode(), ready.modes().into());
        let (mut publisher, picture) = picture::channel(mode.width, mode.height);
        let video = ready.start(
            move |frame| publisher.publish(frame),
            move |error| {
                if let Some(e) = error {
                    on_end(e);
                }
            },
        );
        // Settings written earlier are lost: a new mode sets the chip's own.
        drop(picture.wait_newer(0, FIRST_FRAME));
        let set = match adjustable {
            true => picture.relevel(&settings, || chip.set_picture(&settings)),
            false => picture.relevel(&PictureSettings::default(), || Ok(())),
        };
        set.map_err(|e| e.to_string())?;
        let capture = wanted.location.clone();
        let (keyboard, input) = input::start(
            move || keyboard_chip(&capture),
            self.link.clone(),
            self.notify.clone(),
        );
        let (speaker, sound) = sound::start(
            move |mut feed, on_end| {
                let on_end = |error| {
                    if let Some(e) = error {
                        on_end(e);
                    }
                };
                let audio = audio::start(&device, move |frames| feed(frames), on_end);
                let audio = audio.map_err(|e| match e {
                    audio::Error::Claim(_) => format!("{e}{NEEDED}"),
                    e => e.to_string(),
                })?;
                Ok(sound::Source {
                    counters: Arc::new(audio.counters()),
                    running: Box::new(audio),
                })
            },
            self.notify.clone(),
        );
        Ok(Stream {
            mode,
            modes,
            picture,
            input,
            sound,
            counters: Arc::new(video.counters()),
            parts: parts(&info).into(),
            source,
            adjustable,
            chip: Box::new(chip),
            settings: adjustable.then_some(settings),
            _running: Box::new((keyboard, speaker, video)),
        })
    }
}
