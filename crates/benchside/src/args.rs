//! The command line. Names, options and exit codes are a contract (ADR 0003).

use std::path::PathBuf;
use std::time::Duration;

use clap::{Arg, Args, Parser, Subcommand, ValueEnum};
use device::Wanted;
use ipc::{PictureChange, Region, Sharpness, WantedMode};

use crate::client::{
    Chord, Part, duration, key_names, mode, part, percentage, region, sharpness, wanted,
};
use crate::models::addresses;

/// Shows the target connected through a NanoKVM-USB and sends it keyboard and
/// mouse input.
///
/// Without a command it opens the window. The commands except `serve` and `ocr`
/// are carried out by the Benchside that runs already. They end with 0 when they
/// are done and with 2 on an error; `wait` and `--wait` end with 1 when the time
/// is over.
#[derive(Debug, Parser)]
#[command(
    name = "benchside",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("BENCHSIDE_BUILD"), ")")
)]
pub struct Cli {
    /// The device to use; needed when there are several
    #[arg(long, value_name = "SERIAL", global = true)]
    pub device: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Use the device without a window, for the other commands
    Serve,
    /// List the devices in use by a running Benchside
    Devices {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Save the target's picture as a PNG
    Screenshot {
        /// The file to write; `-` writes to the standard output
        file: PathBuf,
        /// Only this part of the picture, in pixels
        #[arg(long, value_name = "X,Y,WIDTH,HEIGHT", value_parser = region)]
        region: Option<Region>,
        /// Make it this many times smaller, 1 to 8
        ///
        /// `2` still shows usual text. For `mouse`, multiply a place in it by the
        /// same number, then add the corner of --region. It is of no use to `wait`,
        /// which compares with pictures in full size.
        #[arg(long, value_name = "N", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=8))]
        shrink: u32,
        /// Print where the picture was in the captured frame as JSON, to the
        /// standard error if the picture goes to the standard output
        #[arg(long)]
        json: bool,
    },
    /// Print the text in the target's picture
    ///
    /// Reads Latin letters and Korean, with the models that `ocr install` installs. It
    /// is a guess: 0 and O, or 1, l and I, are easily mixed up. A part of the picture
    /// takes less time than all of it.
    Text {
        /// Only this part of the picture, in pixels
        #[arg(long, value_name = "X,Y,WIDTH,HEIGHT", value_parser = region)]
        region: Option<Region>,
        /// Print the pieces of text with their places, and how sure each is, as JSON
        #[arg(long)]
        json: bool,
    },
    /// Press keys, such as `enter` or `ctrl+alt+del`, one after the other
    #[command(after_long_help = key_names())]
    Key {
        #[arg(required = true, value_name = "KEYS")]
        chords: Vec<Chord>,
        /// Press only; the keys stay down
        #[arg(long, conflicts_with = "release")]
        hold: bool,
        /// Let go only
        #[arg(long)]
        release: bool,
        #[command(flatten)]
        then: Then,
    },
    /// Type text on a US keyboard layout
    ///
    /// A line break is Enter. The target has to be set to a US layout and to
    /// English, or it writes something else.
    /// If its Caps Lock is on, it is turned off for the text and then on again.
    Type {
        /// `-` reads it from the standard input
        text: String,
        #[command(flatten)]
        then: Then,
    },
    /// Move, click or turn the wheel
    Mouse {
        #[command(subcommand)]
        action: Mouse,
    },
    /// Let go of every key and button at once, also while another command types
    ///
    /// That command then ends with an error. One that is stopped itself, as with
    /// Ctrl+C, also sends no more.
    Release,
    /// Use the target's keyboard and mouse again after `disconnect`
    Connect,
    /// Let go of every key, and leave the keyboard and mouse to other programs
    Disconnect,
    /// List the capture modes, or capture in another one
    ///
    /// The device scales the target's screen to the size of the mode, also if
    /// that changes its proportions. The mode stays in use until Benchside
    /// ends. Changing it starts the device anew, which lets go of every key.
    Mode {
        /// The mode to use, such as `1280x720` or `1920x1080@30`
        #[arg(value_name = "WIDTHxHEIGHT[@FPS]", value_parser = mode)]
        mode: Option<WantedMode>,
        /// Print the list as JSON
        #[arg(long, conflicts_with = "mode")]
        json: bool,
    },
    /// Show how the device changes the picture, or set it
    ///
    /// The device can change the picture before Benchside gets it, such as sharpen
    /// it. Benchside starts with the picture nearest to what the target sends. A
    /// value set here is kept for this device, also for the next start and for the
    /// window; --reset undoes all of them.
    Picture {
        #[command(flatten)]
        change: Adjust,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Keep the person at the window from controlling the target, or let them
    ///
    /// It stays off until it is turned on, here or with the button that the
    /// window then shows. The other commands work meanwhile.
    WindowInput { state: Switch },
    /// Wait until the target's picture is as asked
    ///
    /// While the target sends no picture, as during a restart, it is not: the wait
    /// goes on, and ends with an error if there is none when the time is over.
    Wait {
        #[command(subcommand)]
        until: WaitFor,
        #[command(flatten)]
        parts: Parts,
        #[command(flatten)]
        look: Look,
    },
    /// Install or remove the models that the text on the screen is read with
    Ocr {
        #[command(subcommand)]
        change: Ocr,
    },
    /// Change the driver of the device at this place; the window starts it as
    /// an administrator
    #[cfg(windows)]
    #[command(hide = true)]
    Driver {
        change: crate::driver::Change,
        place: String,
    },
    /// Print the diagnostic values
    State {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum Ocr {
    /// Download the models from Hugging Face, or take them from files
    ///
    /// Nothing else downloads anything. What is installed already stays.
    #[command(after_long_help = addresses())]
    Install {
        /// Take them from this file or folder, for a computer without a network
        ///
        /// Their names do not matter: they are known by their content. The folder of
        /// the models on another computer will do.
        #[arg(long, value_name = "PATH")]
        from: Option<PathBuf>,
    },
    /// Delete the models
    Remove,
}

#[derive(Debug, Subcommand)]
pub enum Mouse {
    /// To a pixel of the picture that `screenshot` saves
    Move {
        x: u32,
        y: u32,
        #[command(flatten)]
        then: Then,
    },
    /// By a step, for a target that ignores places
    #[command(allow_negative_numbers = true)]
    By {
        dx: i32,
        dy: i32,
        #[command(flatten)]
        then: Then,
    },
    /// Press and let go of a button
    Click {
        /// Move to this pixel first
        #[arg(num_args = 2, value_names = ["X", "Y"])]
        at: Vec<u32>,
        #[arg(long, value_enum, default_value_t)]
        button: Button,
        /// 2 is a double click
        #[arg(long, default_value_t = 1)]
        count: u8,
        #[command(flatten)]
        then: Then,
    },
    /// Press a button, which stays down
    Press {
        #[arg(long, value_enum, default_value_t)]
        button: Button,
        #[command(flatten)]
        then: Then,
    },
    /// Let go of a button
    Release {
        #[arg(long, value_enum, default_value_t)]
        button: Button,
        #[command(flatten)]
        then: Then,
    },
    /// Turn the wheel; more than 0 is up
    #[command(allow_negative_numbers = true)]
    Wheel {
        notches: i8,
        #[command(flatten)]
        then: Then,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[derive(Debug, Default, Clone, Copy, ValueEnum)]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl From<Button> for ipc::Button {
    fn from(button: Button) -> ipc::Button {
        match button {
            Button::Left => ipc::Button::Left,
            Button::Right => ipc::Button::Right,
            Button::Middle => ipc::Button::Middle,
            Button::Back => ipc::Button::Back,
            Button::Forward => ipc::Button::Forward,
        }
    }
}

/// What is not named stays as it is.
#[derive(Debug, Args)]
pub struct Adjust {
    /// Start from the picture as the target sends it
    #[arg(long)]
    pub reset: bool,
    /// Added to the brightness of every pixel, -128 to 127
    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    pub brightness: Option<i8>,
    /// 0 to 255; 128 changes nothing
    #[arg(long, value_name = "N")]
    pub contrast: Option<u8>,
    /// 0 to 255; 128 changes nothing, 0 is grey
    #[arg(long, value_name = "N")]
    pub saturation: Option<u8>,
    /// Turns the colours, 0 to 255 for a full turn
    #[arg(long, value_name = "N")]
    pub hue: Option<u8>,
    /// `off`, or 0 to 255; 64 changes nothing, less is softer
    #[arg(long, value_name = "N", value_parser = sharpness)]
    pub sharpness: Option<Sharpness>,
    /// The device's processing of the edges of colours
    #[arg(long)]
    pub colour_processing: Option<Switch>,
}

impl From<Adjust> for PictureChange {
    fn from(adjust: Adjust) -> PictureChange {
        PictureChange {
            reset: adjust.reset,
            brightness: adjust.brightness,
            contrast: adjust.contrast,
            saturation: adjust.saturation,
            hue: adjust.hue,
            sharpness: adjust.sharpness,
            colour_processing: adjust.colour_processing.map(|s| s == Switch::On),
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum WaitFor {
    /// The picture looks like this PNG
    Match {
        /// `-` reads it from the standard input
        png: PathBuf,
        #[command(flatten)]
        parts: Parts,
    },
    /// The picture no longer looks like this PNG; prints where, as --wait does
    Differ {
        /// `-` reads it from the standard input
        png: PathBuf,
        /// And has stayed the same for this time, such as `300ms`, so that nothing is
        /// still appearing
        #[arg(long, value_name = "TIME", value_parser = duration)]
        still: Option<Duration>,
        #[command(flatten)]
        crop: Crop,
        #[command(flatten)]
        parts: Parts,
    },
    /// The picture has changed since the wait began, and then stayed the same for
    /// this time
    ///
    /// Prints where, as --wait does. It is for what comes by itself, such as the
    /// window of a program that starts slowly. Behind an input without --wait it ends
    /// with what the input itself does. What always moves, such as a clock, has to be
    /// left out with --ignore.
    Change {
        #[arg(default_value = "300ms", value_parser = duration)]
        time: Duration,
        #[command(flatten)]
        crop: Crop,
        #[command(flatten)]
        parts: Parts,
    },
    /// This text is in the picture, in one line; prints where, as --wait does
    ///
    /// A part of a word or a number is enough: `ok` is found in `Looking`, and 7 in 17. So
    /// wait for more of the line, such as `status: ok`. A single letter or digit is often
    /// found where it is not.
    ///
    /// What was there before the wait began counts too, such as the text of a command that
    /// was typed, unless --new is there. The line around it, as it was read, goes to the
    /// standard error; so does the line most like it if the time is over.
    ///
    /// It is read with the models that `ocr install` installs. Spaces do not count, nor
    /// do upper and lower case and what is easily mixed up, such as 0 and O or 1, l and
    /// I. But the end of one word and the beginning of the next are not one word: `ok` is
    /// not found in `to keep`. Nor are letters within a word taken for a number, unless
    /// they could well be one: 100 is not found in `Looking`.
    /// A label that goes over two lines is not found: wait for one of its lines.
    ///
    /// A text that comes and goes while a picture is being read is missed: reading takes
    /// up to some seconds, and then goes on with the picture of that moment. --region
    /// makes it faster, as only what changes there is read again.
    /// --tolerance does not count, as a text is few of the pixels.
    Text {
        #[arg(value_parser = wanted)]
        text: ocr::Wanted,
        /// Only if it was not there when the wait began, also if it has scrolled since
        ///
        /// Nor is it new if something covered it for a while; if it was erased, it is.
        /// What comes in the first half second counts as there before, as a line that
        /// was typed may take that long to show. If the time is over, the standard
        /// error tells where such a text is.
        #[arg(long)]
        new: bool,
        #[command(flatten)]
        parts: Parts,
    },
    /// The picture has not changed for this time, such as `2s`
    Stable {
        #[arg(value_parser = duration)]
        time: Duration,
        #[command(flatten)]
        parts: Parts,
    },
}

/// What to wait for after an input.
#[derive(Debug, Args)]
#[command(mut_args(only_with_wait))]
pub struct Then {
    /// Then wait until the picture has changed, and has stayed the same for this
    /// time, such as `300ms`, and print where it changed
    ///
    /// Up to eight parts as X,Y,WIDTH,HEIGHT, the largest first, as --region takes
    /// them; to the standard error if --save writes to the standard output.
    /// Nothing is printed if the picture is as before.
    ///
    /// Without it the command ends when the keyboard chip has the input, about 0.1 s
    /// before the picture shows what came of it. 300ms is longer than that and
    /// shorter than the blinking of a cursor; on a Linux text console use 150ms.
    /// --region, --ignore, --tolerance, --timeout, --save, --save-region and --shrink
    /// go with it, as `benchside wait --help` explains.
    ///
    /// The command ends with 1 after 3 s in which nothing changed, and tells so. A
    /// slow program may show its window only after the first change: wait for that
    /// with a `wait change` behind this command.
    #[arg(long, value_name = "TIME", value_parser = duration)]
    pub wait: Option<Duration>,
    #[command(flatten)]
    pub crop: Crop,
    #[command(flatten)]
    pub parts: Parts,
    #[command(flatten)]
    pub look: Look,
}

/// The options of [`Parts`] and [`Look`] mean nothing without `--wait`, and are
/// explained with `wait`.
fn only_with_wait(arg: Arg) -> Arg {
    match arg.get_id().as_str() {
        "regions" | "ignore" | "timeout" | "save" | "save_region" | "shrink" | "tolerance" => {
            arg.requires("wait").hide(true)
        }
        "crop" => arg.requires("wait"),
        _ => arg,
    }
}

/// Not `global`: clap would drop those before `match`, `differ` or `stable`
/// where there are more behind it.
#[derive(Debug, Args)]
pub struct Parts {
    /// Only this part of the picture, in pixels; give it again for more parts
    ///
    /// Each part is judged by itself: `match` and `stable` need all of them,
    /// `differ` one. PERCENT is the tolerance of this part.
    #[arg(long = "region", value_name = "X,Y,WIDTH,HEIGHT[:PERCENT]", value_parser = part)]
    pub regions: Vec<Part>,
    /// Do not compare this part, such as a clock; give it again for more parts
    #[arg(long, value_name = "X,Y,WIDTH,HEIGHT", value_parser = region)]
    pub ignore: Vec<Region>,
}

#[derive(Debug, Args)]
pub struct Crop {
    /// With --save: only the part that is printed first, or all of the picture if none is
    #[arg(long)]
    pub crop: bool,
}

#[derive(Debug, Args)]
pub struct Look {
    /// The longest time to wait, such as `500ms`, `10s` or `2m`
    ///
    /// A time that the picture has to stay the same for has to be shorter.
    #[arg(long, global = true, value_name = "TIME", default_value = "30s", value_parser = duration)]
    pub timeout: Duration,
    /// Save the picture that ended the wait as a PNG, or the last one when the
    /// time is over; `-` writes to the standard output
    ///
    /// It is all of the picture, also with --region: --save-region and --crop save a
    /// part, --shrink a smaller one.
    #[arg(long, global = true, value_name = "FILE")]
    pub save: Option<PathBuf>,
    /// With --save: only this part of the picture
    #[arg(long, global = true, value_name = "X,Y,WIDTH,HEIGHT", value_parser = region)]
    pub save_region: Option<Region>,
    /// With --save: make it this many times smaller, 1 to 8, as `screenshot` does
    #[arg(long, global = true, value_name = "N", value_parser = clap::value_parser!(u32).range(1..=8))]
    pub shrink: Option<u32>,
    /// Percentage of the pixels compared that may differ without counting
    #[arg(long, global = true, value_name = "PERCENT", default_value = "0", value_parser = percentage)]
    pub tolerance: f64,
}

impl Cli {
    pub fn wanted(&self) -> Wanted {
        self.device.clone().map_or(Wanted::Any, Wanted::Serial)
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    fn parse(line: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(line.split_whitespace())
    }

    #[test]
    fn the_definition_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn without_a_command_the_window_opens() {
        let cli = parse("benchside").unwrap();
        assert!(cli.command.is_none());
        assert_eq!(cli.wanted(), Wanted::Any);
    }

    #[test]
    fn a_device_is_named_before_or_after_the_command() {
        let named = Wanted::Serial("12345678".into());
        for line in [
            "benchside --device 12345678",
            "benchside --device 12345678 serve",
            "benchside serve --device 12345678",
            "benchside wait stable 1s --device 12345678",
        ] {
            assert_eq!(parse(line).unwrap().wanted(), named, "{line}");
        }
    }

    #[test]
    fn the_version_and_the_build_are_told() {
        let expected = format!("benchside {} ({})\n", ipc::VERSION, crate::BUILD);
        for line in ["benchside --version", "benchside -V"] {
            let told = parse(line).unwrap_err();
            assert_eq!(
                (told.exit_code(), told.to_string()),
                (0, expected.clone()),
                "{line}"
            );
        }
    }

    #[test]
    fn what_the_contract_names_is_there() {
        for line in [
            "devices --json",
            "screenshot a.png --region 1,2,3,4",
            "screenshot - --json",
            "screenshot a.png --shrink 2 --region 1,2,3,4",
            "key ctrl+alt+del enter",
            "key --hold shift",
            "key win+r --wait 300ms",
            "key win+r --wait 300ms --save a.png --crop",
            "key win+r --wait 300ms --save a.png --crop --shrink 2",
            "key win+r --wait 300ms --save a.png --save-region 1,2,3,4",
            "wait match a.png --save b.png --save-region 1,2,3,4 --shrink 2",
            "wait change --save b.png --crop",
            "wait differ a.png --save b.png --crop",
            "type hi --wait 300ms --timeout 5s --region 1,2,3,4:2 --region 5,6,7,8",
            "mouse click 10 20 --wait 300ms --ignore 1,2,3,4 --save a.png --tolerance 1",
            "mouse move 10 20 --wait 300ms",
            "mouse by -10 20 --wait 300ms",
            "mouse press --wait 300ms",
            "mouse release --wait 300ms",
            "mouse wheel -3 --wait 1s",
            "key --release shift",
            "type hello",
            "mouse move 10 20",
            "mouse by -10 20",
            "mouse click",
            "mouse click 10 20 --button right --count 2",
            "mouse press",
            "mouse release --button middle",
            "mouse wheel -3",
            "release",
            "connect",
            "disconnect",
            "mode",
            "mode --json",
            "mode 1280x720",
            "mode 1920x1080@59.94",
            "picture",
            "picture --json",
            "picture --reset --brightness -10 --contrast 130 --saturation 0 --hue 255",
            "picture --sharpness off --colour-processing off",
            "picture --sharpness 64",
            "window-input on",
            "window-input off",
            "wait match a.png",
            "wait differ a.png --region 1,2,3,4 --tolerance 0.5",
            "wait differ a.png --region 1,2,3,4:0.5 --region 5,6,7,8 --ignore 1,2,1,1",
            "wait stable 2s --timeout 1m",
            "wait differ a.png --save b.png",
            "wait differ a.png --still 300ms",
            "wait change",
            "wait change 1s --timeout 1m --ignore 1,2,3,4",
            "wait --timeout 1m --ignore 1,2,3,4 stable 2s",
            "state --json",
            "ocr install",
            "text",
            "text --json --region 1,2,3,4",
            "wait text login:",
            "wait text login: --new --timeout 1m",
            "wait text login: --region 1,2,3,4 --ignore 1,2,1,1 --timeout 1m --save a.png",
            "ocr install --from a",
            "ocr remove",
        ] {
            if let Err(e) = parse(&format!("benchside {line}")) {
                panic!("{line}: {e}");
            }
        }
    }

    fn help(command: &str) -> String {
        let mut cli = Cli::command();
        // Hands the global options down.
        cli.build();
        let found = command
            .split(' ')
            .fold(&mut cli, |of, name| of.find_subcommand_mut(name).unwrap());
        let text = found.render_long_help().to_string();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_options_of_a_wait_are_explained_in_one_place() {
        for command in ["key", "type", "mouse click", "mouse wheel"] {
            let help = help(command);
            assert!(help.contains("`benchside wait --help`"), "{help}");
            assert!(help.contains("300ms is longer than"), "{help}");
            assert!(!help.contains("Do not compare this part"), "{help}");
        }
        assert!(help("wait").contains("Do not compare this part"));
        assert!(help("wait").contains("all of the picture, also with --region"));
        assert!(help("wait differ").contains("`-` reads it from the standard input"));
        assert!(help("type").contains("A line break is Enter"));
    }

    #[test]
    fn the_help_of_key_names_the_keys() {
        let mut cli = Cli::command();
        let key = cli.find_subcommand_mut("key").unwrap();
        let help = key.render_long_help().to_string();
        for name in [
            "esc", "pageup", "win", "cmd", "hangul", "f24", "rightalt", "shift+=",
        ] {
            assert!(help.contains(name), "{name}: {help}");
        }
    }

    #[test]
    fn bad_usage_ends_with_the_error_code() {
        for line in [
            "--device",
            "--devise 1",
            "--device 1 --device 2",
            "reboot",
            "key",
            "key kontrol",
            "key a --hold --release",
            "key a --wait",
            "key a --timeout 5s",
            "type a --region 1,2,3,4",
            "mouse click --ignore 1,2,3,4",
            "mouse wheel 1 --save a.png",
            "mouse move 1 2 --tolerance 1",
            "release --wait 1s",
            "mouse click 10",
            "mouse move -1 5",
            "mode 1080",
            "mode 1280x720 --json",
            "picture --brightness 128",
            "picture --contrast -1",
            "picture --sharpness on",
            "picture --sharpness 256",
            "window-input",
            "wait",
            "wait stable 5",
            "wait stable 1s --still 1s",
            "wait change 5",
            "wait stable 1s --tolerance 101",
            "wait stable 1s --region 1,2,3,4:101",
            "wait stable 1s --ignore 1,2,3,4:1",
            "screenshot a.png --region 1,2,3,4:1",
            "screenshot a.png --region 1,2,3,4 --region 5,6,7,8",
            "screenshot",
            "screenshot a.png --shrink 0",
            "screenshot a.png --shrink 1.5",
            "screenshot a.png --shrink 9",
            "ocr",
            "wait text",
            "wait text 漢字",
            "wait text a --crop",
            "text --region 1,2,3",
            "ocr remove --from a",
        ] {
            let error = parse(&format!("benchside {line}")).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{line}");
        }
    }
}
