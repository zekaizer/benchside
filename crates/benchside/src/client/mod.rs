//! The commands that send a request to a running owner (ADR 0003).

pub mod keys;
mod reading;

use std::cell::RefCell;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use ipc::local::Stream;
use ipc::{
    About, Acted, Client, Condition, Ended, Keep, Mode, Modes, Picture, Reading, Region, Sharpness,
    Step, Wait, Waited, WantedDevice, WantedMode, Watched,
};
use ocr::{Script, Wanted};
use serde_json::json;

use crate::args::{Button, Command, Look, Mouse, Parts, Switch, Then, WaitFor};
use crate::owner::UNSEEN;

pub use keys::{Chord, names as key_names};

/// The longest wait for the first sign of what an input does.
const REACTS: Duration = Duration::from_secs(3);

/// Those of other users are not seen.
const NONE_RUNNING: &str =
    "no Benchside of this user is running: open it, or start `benchside serve`";

/// How a command ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    Yes,
    /// `wait`: the time ran out.
    TimedOut,
}

/// A console shows the end of a line that was typed up to this much after the target has
/// it. A wait for a new text begins later, or it would find that line.
const ECHO: Duration = Duration::from_millis(500);

/// Carry out `command` at the owner of the device with the `wanted` serial
/// number, or at the only one.
pub fn run(command: Command, wanted: Option<&str>) -> Result<Done, String> {
    if let Command::Devices { json } = command {
        return devices(json).map(|()| Done::Yes);
    }
    let mut owner = find(wanted)?;
    let failed = |e: ipc::Error| e.to_string();
    let mut act = |steps, then| owner.input(steps, then).map_err(failed);
    match command {
        Command::Serve | Command::Devices { .. } | Command::Ocr { .. } => {
            unreachable!("not a request")
        }
        #[cfg(windows)]
        Command::Driver { .. } => unreachable!("not a request"),
        Command::Screenshot {
            file,
            region,
            shrink,
            json,
        } => {
            let shot = owner.screenshot(region, shrink).map_err(failed)?;
            save(&file, &shot.png)?;
            if json {
                tell_beside(&file, &json!({"picture": shot.picture}).to_string())?;
            }
        }
        Command::Text { region, json } => {
            let begun = Instant::now();
            let models = reading::open(Script::Any)?;
            let opened = begun.elapsed();
            let shot = owner.screenshot(region, 1).map_err(failed)?;
            let page = reading::Pages::read(&models, &shot.png, region)?;
            tell(&mut owner, opened_in(opened, false, true));
            tell(&mut owner, page.told(true));
            if json {
                print_line(&page.json())?;
            } else {
                print(page.text().as_bytes())?;
                eprintln!("read from the picture: letters that look alike may be wrong");
            }
        }
        Command::Wait {
            until:
                WaitFor::Text {
                    text,
                    new,
                    parts: more,
                },
            parts,
            look,
        } => {
            let begun = Instant::now();
            let models = reading::open(match text.korean() {
                true => Script::Korean,
                false => Script::Latin,
            })?;
            tell(&mut owner, opened_in(begun.elapsed(), true, text.korean()));
            let keep = kept(&look, false)?;
            let owner = RefCell::new(owner);
            let see = |wait| owner.borrow_mut().wait(wait).map_err(failed);
            let tell = |reading| tell(&mut owner.borrow_mut(), reading);
            let first = wait_of(Condition::Stable(0), [parts, more], &look, Keep::Picture);
            if new {
                thread::sleep(ECHO.saturating_sub(begun.elapsed()));
            }
            let seen = reading::until(&models, &text, new, first, see, tell)?;
            return read_until(&seen, &text, &look, keep);
        }
        Command::Key {
            chords,
            hold,
            release,
            then,
        } => {
            let acted = act(keys(&chords, hold, release), settled(&then)?)?;
            return acted_on(&acted, &then);
        }
        Command::Type { text, then } => {
            let text = match text.as_str() {
                "-" => {
                    let read = io::read_to_string(io::stdin());
                    read.map_err(|e| format!("cannot read the text: {e}"))?
                }
                _ => text,
            };
            let typed = owner.type_text(&text, settled(&then)?).map_err(failed)?;
            return acted_on(&typed, &then);
        }
        Command::Mouse { action } => {
            let (steps, then) = mouse(&action);
            return acted_on(&act(steps, settled(then)?)?, then);
        }
        Command::Release => {
            act(vec![Step::ReleaseAll], None)?;
        }
        Command::Connect => owner.connect().map_err(failed)?,
        Command::Disconnect => owner.disconnect().map_err(failed)?,
        Command::Mode { mode: None, json } => {
            let modes = owner.modes().map_err(failed)?;
            print_line(&if json {
                json!(modes).to_string()
            } else {
                list(&modes)
            })?;
        }
        Command::Mode {
            mode: Some(wanted), ..
        } => {
            owner.use_mode(wanted).map_err(failed)?;
        }
        Command::Picture { change, json } => {
            let picture = owner.picture(change.into()).map_err(failed)?;
            print_line(&if json {
                json!(picture).to_string()
            } else {
                settings(&picture)
            })?;
        }
        Command::WindowInput { state } => {
            owner.window_input(state == Switch::On).map_err(failed)?;
        }
        Command::Wait { until, parts, look } => {
            let unmet = unmet(&until);
            let waited = owner.wait(wait(until, parts, &look)?).map_err(failed)?;
            let why = why_not(&waited, unmet.as_deref());
            return ended(&waited, look.save.as_deref(), why);
        }
        Command::State { json } => {
            let state = owner.state().map_err(failed)?;
            print_line(&if json {
                state.to_string()
            } else {
                lines(&state)
            })?;
        }
    }
    Ok(Done::Yes)
}

fn print(bytes: &[u8]) -> Result<(), String> {
    let mut out = io::stdout().lock();
    let written = out.write_all(bytes).and_then(|()| out.flush());
    written.map_err(|e| format!("cannot write the output: {e}"))
}

fn print_line(text: &str) -> Result<(), String> {
    print(format!("{text}\n").as_bytes())
}

/// A line about the picture in `file`, to the standard error if the picture goes to
/// the standard output.
fn tell_beside(file: &Path, text: &str) -> Result<(), String> {
    if file.as_os_str() == "-" {
        eprintln!("{text}");
        return Ok(());
    }
    print_line(text)
}

/// A line for each, as [`tell_beside`] does. In one write, and after the picture is
/// saved: who wants only the first line closes the output behind it and goes on.
fn tell_places<'a>(
    file: Option<&Path>,
    places: impl Iterator<Item = &'a Region>,
) -> Result<(), String> {
    let lines: Vec<_> = places.map(numbers).collect();
    match lines.is_empty() {
        true => Ok(()),
        false => tell_beside(file.unwrap_or(Path::new("")), &lines.join("\n")),
    }
}

/// `key value` per line.
fn lines(state: &serde_json::Value) -> String {
    let values = state.as_object().into_iter().flatten();
    let line = |(key, value): (&String, &serde_json::Value)| match value.as_str() {
        Some(text) => format!("{key} {text}"),
        None => format!("{key} {value}"),
    };
    values.map(line).collect::<Vec<_>>().join("\n")
}

/// A mode per line, as [`mode`] reads it.
fn list(modes: &Modes) -> String {
    let line = |m: &Mode| {
        let Mode { width, height, fps } = *m;
        let fps = (fps * 100.0).round() / 100.0;
        let used = if *m == modes.current { " (in use)" } else { "" };
        format!("{width}x{height}@{fps}{used}")
    };
    modes.modes.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// `name value` per line, each value as its option of `picture` takes it.
fn settings(picture: &Picture) -> String {
    let Picture {
        brightness,
        contrast,
        saturation,
        hue,
        sharpness,
        colour_processing,
    } = picture;
    let sharpness = match sharpness {
        Sharpness::Off => "off".into(),
        Sharpness::Strength(n) => n.to_string(),
    };
    let processing = if *colour_processing { "on" } else { "off" };
    format!(
        "brightness {brightness}\ncontrast {contrast}\nsaturation {saturation}\nhue {hue}\n\
         sharpness {sharpness}\ncolour-processing {processing}"
    )
}

/// The running owners of this version, and what is wrong with the others. Once one
/// that has the `wanted` device has answered, the others have less time to.
fn owners(wanted: Option<&str>) -> Result<(Vec<Client<Stream>>, Vec<ipc::Error>), String> {
    let has = |a: &About| wanted.is_some() && serial(a) == wanted;
    let answers = ipc::local::owners(has).map_err(|e| format!("cannot look for Benchside: {e}"))?;
    let (mut clients, mut errors) = (Vec::new(), Vec::new());
    for answer in answers {
        match answer {
            Ok(client) => clients.push(client),
            Err(e) => errors.push(e),
        }
    }
    clients.sort_by_key(|c| c.about().pid);
    Ok((clients, errors))
}

fn find(wanted: Option<&str>) -> Result<Client<Stream>, String> {
    let (mut clients, errors) = owners(wanted)?;
    let abouts: Vec<&About> = clients.iter().map(Client::about).collect();
    let chosen = choose(&abouts, &errors, wanted)?;
    Ok(clients.swap_remove(chosen))
}

/// Which of the `running` owners to use. Never one of several by itself, also
/// if the `others` cannot be used. One that wants the device that another has
/// does not count: they are for the same target.
fn choose(
    running: &[&About],
    others: &[ipc::Error],
    wanted: Option<&str>,
) -> Result<usize, String> {
    // At the same place too, as two can have one serial number.
    let has = |owner: &About, wanted: &WantedDevice| match &owner.device {
        Some(d) => d.serial == wanted.serial && Some(&d.place) == wanted.place.as_ref(),
        None => false,
    };
    let taken = |a: &About| match &a.wanted {
        Some(wanted) => running.iter().any(|o| has(o, wanted)),
        None => false,
    };
    let those = |fit: &dyn Fn(&About) -> bool| -> Vec<usize> {
        (0..running.len()).filter(|&i| fit(running[i])).collect()
    };
    let found = match wanted {
        None => those(&|a| !taken(a)),
        Some(_) => {
            let having = those(&|a| serial(a) == wanted);
            // One of the `others` may have it.
            match having.is_empty() && others.is_empty() {
                true => those(&|a| wants(a) == wanted),
                false => having,
            }
        }
    };
    match (&found[..], others, wanted) {
        ([one], [], _) | ([one], _, Some(_)) => Ok(*one),
        ([], [first, ..], _) => Err(first.to_string()),
        ([], [], Some(serial)) => Err(format!("no running Benchside uses {serial}")),
        ([], [], None) => Err(NONE_RUNNING.into()),
        (several, _, Some(serial)) => {
            let processes = several.iter().map(|&i| running[i].pid);
            let processes: Vec<String> = processes.map(|p| format!("process {p}")).collect();
            let processes = processes.join(", ");
            Err(format!(
                "several are running for {serial}: {processes}. Close all but one."
            ))
        }
        (several, others, None) => {
            let names = several.iter().map(|&i| name(running[i]));
            let names: Vec<String> = names.chain(others.iter().map(of_no_use)).collect();
            let names = names.join(", ");
            Err(format!(
                "several are running: {names}. Name one with --device."
            ))
        }
    }
}

/// In a list of owners.
fn of_no_use(owner: &ipc::Error) -> String {
    match owner {
        ipc::Error::Version { process, version } => {
            format!("process {process} (version {version})")
        }
        ipc::Error::Silent { process } => format!("process {process} (does not answer)"),
        ipc::Error::Failed(_) | ipc::Error::Connection(_) => format!("one that failed ({owner})"),
    }
}

fn serial(owner: &About) -> Option<&str> {
    owner.device.as_ref()?.serial.as_deref()
}

fn wants(owner: &About) -> Option<&str> {
    owner.wanted.as_ref()?.serial.as_deref()
}

/// Its device in words.
fn name(owner: &About) -> String {
    match &owner.device {
        None => "no device".into(),
        Some(d) => {
            let serial = d.serial.as_deref().unwrap_or("no serial number");
            format!("{serial} (USB {})", d.place)
        }
    }
}

/// Lines about what the list of the `running` owners does not have. An error if only
/// the `others` run: the empty list would say that none does.
fn missing(running: &[&About], others: &[ipc::Error]) -> Result<Vec<String>, String> {
    match (running, others) {
        ([], []) => Ok(vec![NONE_RUNNING.into()]),
        ([], [first, ..]) => Err(first.to_string()),
        _ => Ok(others.iter().map(|e| format!("benchside: {e}")).collect()),
    }
}

fn devices(json: bool) -> Result<(), String> {
    let (clients, errors) = owners(None)?;
    let abouts: Vec<&About> = clients.iter().map(Client::about).collect();
    for line in missing(&abouts, &errors)? {
        eprintln!("{line}");
    }
    if json {
        return print_line(&json!(abouts).to_string());
    }
    // In one write: who has found a line closes the output behind it.
    let line = |a: &About| format!("{}: {} (process {})\n", name(a), a.state, a.pid);
    let lines: String = abouts.into_iter().map(line).collect();
    print(lines.as_bytes())
}

/// Each chord in turn: pressed together and let go of in reverse, or only one
/// of both.
fn keys(chords: &[Chord], hold: bool, release: bool) -> Vec<Step> {
    let steps = |usages: &Chord| {
        let down = usages
            .0
            .iter()
            .map(|&usage| Step::Key { usage, down: true });
        let up = usages.0.iter().rev();
        let up = up.map(|&usage| Step::Key { usage, down: false });
        let down = down.filter(|_| !release);
        down.chain(up.filter(|_| !hold)).collect::<Vec<_>>()
    };
    chords.iter().flat_map(steps).collect()
}

/// What to do, and what to wait for.
fn mouse(action: &Mouse) -> (Vec<Step>, &Then) {
    let press = |button: Button, down| Step::Button {
        button: button.into(),
        down,
    };
    match *action {
        Mouse::Move { x, y, ref then } => (vec![Step::MoveTo { x, y }], then),
        Mouse::By { dx, dy, ref then } => (vec![Step::MoveBy { dx, dy }], then),
        Mouse::Click {
            ref at,
            button,
            count,
            ref then,
        } => {
            let place = match at[..] {
                [x, y] => Some(Step::MoveTo { x, y }),
                _ => None,
            };
            let click = [true, false].map(|down| press(button, down));
            let clicks = click.repeat(count.into());
            (place.into_iter().chain(clicks).collect(), then)
        }
        Mouse::Press { button, ref then } => (vec![press(button, true)], then),
        Mouse::Release { button, ref then } => (vec![press(button, false)], then),
        Mouse::Wheel { notches, ref then } => (vec![Step::Wheel(notches)], then),
    }
}

/// The wait behind an input, if there is one.
fn settled(then: &Then) -> Result<Option<Wait>, String> {
    let Some(time) = then.wait else {
        return Ok(None);
    };
    let condition = Condition::Settled {
        still_ms: ms(time),
        within_ms: Some(ms(REACTS)),
    };
    let Parts { regions, ignore } = &then.parts;
    let keep = kept(&then.look, then.crop.crop)?;
    Ok(Some(wait_for(
        condition,
        regions,
        ignore.clone(),
        &then.look,
        keep,
    )))
}

/// What to keep of the picture.
fn kept(look: &Look, crop: bool) -> Result<Keep, String> {
    if look.save.is_none() {
        return match crop || look.save_region.is_some() || look.shrink.is_some() {
            true => Err("--crop, --save-region and --shrink go with --save".into()),
            false => Ok(Keep::Nothing),
        };
    }
    match (look.save_region, crop) {
        (Some(_), true) => Err("--save-region and --crop name two different parts".into()),
        (Some(region), false) => Ok(Keep::Part(region)),
        (None, true) => Ok(Keep::Changed),
        (None, false) => Ok(Keep::Picture),
    }
}

fn acted_on(acted: &Acted, then: &Then) -> Result<Done, String> {
    let told = told(acted);
    if let Some(waited) = &acted.waited {
        return ended(waited, then.look.save.as_deref(), told);
    }
    if let Some(told) = told {
        eprintln!("{told}");
    }
    Ok(Done::Yes)
}

/// For the person or program that sent an input; nothing if there is nothing to add.
fn told(acted: &Acted) -> Option<String> {
    let why = acted.waited.as_ref().and_then(|w| why_not(w, None));
    match (why, acted.unseen) {
        (None, false) => None,
        (None, true) => Some(UNSEEN.into()),
        (Some(why), true) => Some(format!("{why}; {UNSEEN}")),
        (Some(why), false) => Some(format!("{why}; the target has the input")),
    }
}

/// What the picture is like if the time of this wait is over.
fn unmet(until: &WaitFor) -> Option<String> {
    let (how, png) = match until {
        WaitFor::Match { png, .. } => ("does not look like", png),
        WaitFor::Differ { png, .. } => ("still looks like", png),
        _ => return None,
    };
    let png = match png.as_os_str() == "-" {
        true => "the PNG".into(),
        false => png.display().to_string(),
    };
    Some(format!("the picture {how} {png}"))
}

/// For the person or program that asked; nothing if there is nothing to add.
/// `unmet`: from [`unmet`].
fn why_not(waited: &Waited, unmet: Option<&str>) -> Option<String> {
    Some(match &waited.ended {
        Ended::Met => return None,
        Ended::Unchanged => "nothing changed".to_owned(),
        Ended::Over { moved } if moved.is_empty() => match unmet {
            Some(unmet) if waited.changed.is_empty() => format!("the time is over: {unmet}"),
            // It does differ from the PNG, but not for long enough.
            _ => "the time is over".to_owned(),
        },
        Ended::Over { moved } => format!(
            "the picture was not at rest for long enough: it last changed at {}. \
             --ignore leaves out what always moves, --region names what to look at",
            moved.iter().map(numbers).collect::<Vec<_>>().join(" ")
        ),
    })
}

fn ms(time: Duration) -> u64 {
    time.as_millis() as u64
}

fn wait_for(
    condition: Condition,
    regions: &[Part],
    ignored: Vec<Region>,
    look: &Look,
    keep: Keep,
) -> Wait {
    Wait {
        condition,
        regions: regions.iter().map(|p| p.or(look.tolerance)).collect(),
        ignored,
        tolerance: look.tolerance / 100.0,
        timeout_ms: ms(look.timeout),
        keep,
        shrink: look.shrink.unwrap_or(1),
    }
}

fn wait(until: WaitFor, before: Parts, look: &Look) -> Result<Wait, String> {
    let read = |file: &Path| {
        let mut bytes = Vec::new();
        let read = match file.as_os_str() == "-" {
            true => io::stdin().read_to_end(&mut bytes).map(|_| bytes),
            false => fs::read(file),
        };
        read.map_err(|e| format!("cannot read {}: {e}", file.display()))
    };
    let mut cropped = false;
    let (condition, parts) = match until {
        WaitFor::Match { png, parts } => (Condition::Matches(read(&png)?), parts),
        WaitFor::Differ {
            png,
            still,
            crop,
            parts,
        } => {
            cropped = crop.crop;
            let still_ms = still.map_or(0, ms);
            let png = read(&png)?;
            let whole = false;
            (
                Condition::Differs {
                    png,
                    still_ms,
                    whole,
                },
                parts,
            )
        }
        WaitFor::Change { time, crop, parts } => {
            cropped = crop.crop;
            let condition = Condition::Settled {
                still_ms: ms(time),
                within_ms: None,
            };
            (condition, parts)
        }
        WaitFor::Stable { time, parts } => (Condition::Stable(ms(time)), parts),
        WaitFor::Text { .. } => unreachable!("the owner does not read"),
    };
    let keep = kept(look, cropped)?;
    Ok(wait_of(condition, [before, parts], look, keep))
}

/// `parts`: those before the kind of wait, and those behind it.
fn wait_of(condition: Condition, parts: [Parts; 2], look: &Look, keep: Keep) -> Wait {
    let [before, behind] = parts;
    let regions = [before.regions, behind.regions].concat();
    let ignored = [before.ignore, behind.ignore].concat();
    wait_for(condition, &regions, ignored, look, keep)
}

fn opened_in(time: Duration, wait: bool, korean: bool) -> Reading {
    Reading::Opened {
        wait,
        korean,
        ms: ms(time),
    }
}

/// For the diagnostic values of the owner. What the command is for does not depend on it:
/// an owner of an older build does not know the request, and a lost one is found by the
/// next.
fn tell(owner: &mut Client<Stream>, reading: Reading) {
    let _ = owner.reading(reading);
}

/// The line around what was found, and how that was read if not letter by letter.
fn read_as(found: &reading::Found, wanted: &Wanted) -> String {
    let line = format!("in the line: {}", found.line);
    match wanted.exactly(&found.text) {
        true => line,
        false => format!("read as {} {line}", found.text),
    }
}

/// Why a wait for a text ended without it.
fn not_read(seen: &reading::Seen) -> String {
    if !seen.before.is_empty() {
        let places: Vec<_> = seen.before.iter().map(|f| numbers(&f.region)).collect();
        let places = places.join(" ");
        return format!("it is only where it was when the wait began: {places}");
    }
    match &seen.nearest {
        Some(line) => format!("it is not there. The line most like it: {line}"),
        None if seen.png.is_none() => "there was no picture to read".into(),
        None => "it is not there: `benchside text` prints what is read".into(),
    }
}

/// Print where the text is, and save the picture.
fn read_until(
    seen: &reading::Seen,
    wanted: &Wanted,
    look: &Look,
    keep: Keep,
) -> Result<Done, String> {
    let file = look.save.as_deref();
    let part = match keep {
        Keep::Part(region) => Some(region),
        _ => None,
    };
    match (file, &seen.png) {
        (Some(file), Some(png)) => {
            save(file, &reading::cut(png, part, look.shrink.unwrap_or(1))?)?;
        }
        (Some(file), None) => eprintln!("{} not written: there was no picture", file.display()),
        (None, _) => {}
    }
    if seen.found.is_empty() {
        eprintln!("{}", not_read(seen));
        return Ok(Done::TimedOut);
    }
    tell_places(file, seen.found.iter().map(|found| &found.region))?;
    for found in &seen.found {
        eprintln!("{}", read_as(found, wanted));
    }
    Ok(Done::Yes)
}

/// `file`: for the last picture. `told`: for the person or program that asked.
fn ended(waited: &Waited, file: Option<&Path>, told: Option<String>) -> Result<Done, String> {
    if let Some(told) = told {
        eprintln!("{told}");
    }
    match (file, &waited.last) {
        (Some(file), Some(last)) => save(file, &last.png)?,
        (Some(file), None) => eprintln!("{} not written: nothing to compare", file.display()),
        (None, _) => {}
    }
    tell_places(file, waited.changed.iter())?;
    Ok(match waited.ended {
        Ended::Met => Done::Yes,
        Ended::Unchanged | Ended::Over { .. } => Done::TimedOut,
    })
}

/// To the standard output if `file` is `-`.
fn save(file: &Path, png: &[u8]) -> Result<(), String> {
    match file.as_os_str() == "-" {
        true => print(png),
        false => fs::write(file, png).map_err(|e| format!("cannot write {}: {e}", file.display())),
    }
}

/// As [`region`] reads it.
fn numbers(r: &Region) -> String {
    format!("{},{},{},{}", r.x, r.y, r.width, r.height)
}

/// `X,Y,WIDTH,HEIGHT`.
pub fn region(text: &str) -> Result<Region, String> {
    let numbers: Result<Vec<u32>, _> = text.split(',').map(|n| n.trim().parse()).collect();
    match numbers.as_deref() {
        Ok([x, y, width @ (1..), height @ (1..)]) => Ok(Region {
            x: *x,
            y: *y,
            width: *width,
            height: *height,
        }),
        _ => Err("write it as X,Y,WIDTH,HEIGHT in pixels".into()),
    }
}

/// A part of the picture to compare.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    pub region: Region,
    /// Of this part, if it has its own.
    pub percent: Option<f64>,
}

impl Part {
    /// With the tolerance `percent` if it has none of its own.
    fn or(&self, percent: f64) -> Watched {
        Watched {
            region: self.region,
            tolerance: self.percent.unwrap_or(percent) / 100.0,
        }
    }
}

/// `X,Y,WIDTH,HEIGHT` or `X,Y,WIDTH,HEIGHT:PERCENT`.
pub fn part(text: &str) -> Result<Part, String> {
    let (area, percent) = match text.split_once(':') {
        Some((area, percent)) => (area, Some(percentage(percent)?)),
        None => (text, None),
    };
    Ok(Part {
        region: region(area)?,
        percent,
    })
}

pub fn percentage(text: &str) -> Result<f64, String> {
    match text.parse() {
        Ok(n @ 0.0..=100.0) => Ok(n),
        _ => Err("write a number from 0 to 100".into()),
    }
}

/// `off` or a number from 0 to 255.
pub fn sharpness(text: &str) -> Result<Sharpness, String> {
    if text == "off" {
        return Ok(Sharpness::Off);
    }
    let strength = text.parse().map(Sharpness::Strength);
    strength.map_err(|_| "write `off` or a number from 0 to 255".into())
}

/// `WIDTHxHEIGHT` or `WIDTHxHEIGHT@FPS`.
pub fn mode(text: &str) -> Result<WantedMode, String> {
    let (size, fps) = match text.split_once('@') {
        Some((size, fps)) => (size, Some(fps)),
        None => (text, None),
    };
    let parsed = || {
        let (width, height) = size.split_once('x')?;
        Some(WantedMode {
            width: width.parse().ok()?,
            height: height.parse().ok()?,
            fps: match fps {
                Some(fps) => Some(fps.parse().ok().filter(|f: &f64| f.is_finite())?),
                None => None,
            },
        })
    };
    parsed().ok_or_else(|| "write it as 1920x1080 or 1920x1080@60".into())
}

/// A text that can be read.
pub fn wanted(text: &str) -> Result<Wanted, String> {
    Wanted::new(text)
}

/// A number and its unit: `500ms`, `2s`, `1.5m`.
pub fn duration(text: &str) -> Result<Duration, String> {
    let unit = text
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(unit);
    let seconds = match unit {
        "ms" => 0.001,
        "s" => 1.0,
        "m" => 60.0,
        _ => return Err("write it with its unit: 500ms, 2s, 1m".into()),
    };
    let number: f64 = number.parse().map_err(|_| "not a number")?;
    Duration::try_from_secs_f64(number * seconds).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use ipc::DeviceName;

    use super::*;

    fn about(serial: Option<&str>) -> About {
        About {
            version: String::new(),
            pid: 1,
            device: serial.map(|s| DeviceName {
                serial: Some(s.into()),
                place: "01-2".into(),
            }),
            wanted: None,
            state: String::new(),
        }
    }

    /// Has no device in use, and wants the one at the place of [`about`].
    fn wanting(serial: &str) -> About {
        About {
            wanted: Some(WantedDevice {
                serial: Some(serial.into()),
                place: Some("01-2".into()),
            }),
            ..about(None)
        }
    }

    #[test]
    fn the_only_owner_is_used_and_never_one_of_several() {
        let (a, b, waiting) = (about(Some("1")), about(Some("2")), about(None));
        assert_eq!(choose(&[&a], &[], None), Ok(0));
        assert_eq!(choose(&[&waiting], &[], None), Ok(0));
        assert_eq!(choose(&[&a, &b], &[], Some("2")), Ok(1));
        let several = choose(&[&a, &b], &[], None).unwrap_err();
        assert!(several.contains("--device"));
        assert!(choose(&[&a], &[], Some("3")).is_err());
        assert_eq!(
            choose(&[], &[], None).unwrap_err(),
            "no Benchside of this user is running: open it, or start `benchside serve`"
        );
    }

    #[test]
    fn an_owner_that_only_wants_the_device_of_another_does_not_count() {
        let (a, b, unknown) = (about(Some("1")), about(Some("2")), about(None));
        let (wants_a, wants_b) = (wanting("1"), wanting("2"));
        let (mut twin, mut moved) = (wanting("1"), wanting("1"));
        twin.wanted.as_mut().unwrap().place = Some("01-3".into());
        moved.wanted.as_mut().unwrap().place = None;
        let hangs = [ipc::Error::Silent { process: 77 }];
        assert_eq!(choose(&[&wants_a, &a], &[], None), Ok(1));
        assert_eq!(choose(&[&wants_a, &a, &wants_a], &[], None), Ok(1));
        // Each of these may be for another target.
        for (running, others) in [
            (&[&a, &wants_b][..], &[][..]),
            (&[&a, &twin], &[]),
            (&[&a, &moved], &[]),
            (&[&a, &unknown], &[]),
            (&[&wants_a, &wants_b], &[]),
            (&[&a, &b, &wants_a], &[]),
            (&[&a, &wants_a], &hangs),
        ] {
            let several = choose(running, others, None).unwrap_err();
            assert!(several.contains("--device"), "{several}");
        }
    }

    #[test]
    fn a_named_device_is_found_at_the_owner_that_has_or_wants_it() {
        let (a, unknown) = (about(Some("1")), about(None));
        let (wants_a, wants_b) = (wanting("1"), wanting("2"));
        let hangs = [ipc::Error::Silent { process: 77 }];
        assert_eq!(choose(&[&wants_a, &a], &[], Some("1")), Ok(1));
        assert_eq!(choose(&[&wants_a, &a], &hangs, Some("1")), Ok(1));
        // It has just moved, and only one of them knows.
        let mut late = wanting("1");
        late.wanted.as_mut().unwrap().place = Some("01-3".into());
        assert_eq!(choose(&[&late, &a], &[], Some("1")), Ok(1));
        assert_eq!(choose(&[&a, &wants_b, &unknown], &[], Some("2")), Ok(1));
        assert_eq!(
            choose(&[&unknown, &wants_b], &[], Some("1")).unwrap_err(),
            "no running Benchside uses 1"
        );
        // That one may have it.
        let why = choose(&[&wants_a], &hangs, Some("1")).unwrap_err();
        assert_eq!(why, "the Benchside with process 77 does not answer");
        let mut second = wanting("1");
        second.pid = 2;
        assert_eq!(
            choose(&[&wants_a, &second], &[], Some("1")).unwrap_err(),
            "several are running for 1: process 1, process 2. Close all but one."
        );
    }

    #[test]
    fn an_owner_that_cannot_be_used_counts_as_one_of_several() {
        let a = about(Some("1"));
        let others = [
            ipc::Error::Silent { process: 77 },
            ipc::Error::Version {
                process: 78,
                version: "0.0.9".into(),
            },
        ];
        assert_eq!(choose(&[&a], &others, Some("1")), Ok(0));
        assert_eq!(
            choose(&[&a], &others, None).unwrap_err(),
            "several are running: 1 (USB 01-2), process 77 (does not answer), process 78 \
             (version 0.0.9). Name one with --device."
        );
        // Why the only one is of no use.
        for wanted in [None, Some("1")] {
            let why = choose(&[], &others[..1], wanted).unwrap_err();
            assert_eq!(why, "the Benchside with process 77 does not answer");
        }
    }

    #[test]
    fn a_list_without_devices_says_why() {
        let hangs = [ipc::Error::Silent { process: 77 }];
        let why = "the Benchside with process 77 does not answer";
        let line = format!("benchside: {why}");
        assert_eq!(missing(&[&about(None)], &hangs), Ok(vec![line]));
        assert_eq!(missing(&[&about(None)], &[]), Ok(vec![]));
        let none = "no Benchside of this user is running: open it, or start `benchside serve`";
        assert_eq!(missing(&[], &[]), Ok(vec![none.into()]));
        assert_eq!(missing(&[], &hangs), Err(why.into()));
    }

    #[test]
    fn a_time_needs_a_unit() {
        assert_eq!(duration("500ms"), Ok(Duration::from_millis(500)));
        assert_eq!(duration("2s"), Ok(Duration::from_secs(2)));
        assert_eq!(duration("1.5m"), Ok(Duration::from_secs(90)));
        for bad in ["5", "s", "-1s", "2h", "", "1e99m"] {
            assert!(duration(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_region_is_four_numbers() {
        let expected = Region {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        };
        assert_eq!(region("1,2,3,4"), Ok(expected));
        for bad in ["1,2,3", "1,2,0,4", "1,2,3,4,5", "a,2,3,4", "-1,2,3,4"] {
            assert!(region(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_part_can_have_its_own_tolerance() {
        let of = |text| part(text).unwrap().or(1.0);
        let region = region("1,2,3,4").unwrap();
        for (text, tolerance) in [("1,2,3,4", 0.01), ("1,2,3,4:50", 0.5), ("1,2,3,4:0", 0.0)] {
            assert_eq!(of(text), Watched { region, tolerance }, "{text}");
        }
        for bad in ["1,2,3,4:", "1,2,3,4:-1", "1,2,3,4:5%", "1,2,3:4", ":5"] {
            assert!(part(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn every_region_counts_wherever_it_stands() {
        let line = "benchside wait --region 1,1,1,1 --ignore 2,2,2,2 --tolerance 1 stable 1s \
                    --region 3,3,3,3:5 --ignore 4,4,4,4";
        let cli = <crate::args::Cli as clap::Parser>::parse_from(line.split_whitespace());
        let Some(Command::Wait { until, parts, look }) = cli.command else {
            panic!("not a wait");
        };
        let wait = wait(until, parts, &look).unwrap();
        let of = |text| part(text).unwrap().or(0.0);
        assert_eq!(wait.regions, [of("1,1,1,1:1"), of("3,3,3,3:5")]);
        let ignored = ["2,2,2,2", "4,4,4,4"].map(|text| region(text).unwrap());
        assert_eq!(wait.ignored, ignored);
    }

    #[test]
    fn the_last_picture_is_saved_however_the_wait_ended() {
        let file = std::env::temp_dir().join(format!("benchside-wait-{}.png", std::process::id()));
        let picture = region("1,2,3,4").unwrap();
        let over = Ended::Over { moved: vec![] };
        for (how, done) in [(Ended::Met, Done::Yes), (over.clone(), Done::TimedOut)] {
            let png = vec![u8::from(how == over), 5];
            let last = Some(ipc::Screenshot {
                picture,
                png: png.clone(),
            });
            let ended_as = ended(
                &Waited {
                    ended: how,
                    last,
                    changed: vec![],
                },
                Some(&file),
                None,
            );
            let written = fs::read(&file);
            let _ = fs::remove_file(&file);
            assert_eq!((ended_as, written.ok()), (Ok(done), Some(png)));
        }
        let nothing = Waited {
            changed: vec![],
            ended: over,
            last: None,
        };
        assert_eq!(ended(&nothing, Some(&file), None), Ok(Done::TimedOut));
        assert!(!file.exists());
    }

    fn over(moved: &[Region], changed: &[Region]) -> Waited {
        Waited {
            ended: Ended::Over {
                moved: moved.to_vec(),
            },
            last: None,
            changed: changed.to_vec(),
        }
    }

    #[test]
    fn a_wait_that_was_not_met_says_why() {
        let part = region("1,2,3,4").unwrap();
        let unchanged = Waited {
            ended: Ended::Unchanged,
            ..over(&[], &[])
        };
        let moving = over(&[part, part], &[part]);
        let moves = "the picture was not at rest for long enough: it last changed at 1,2,3,4 \
                     1,2,3,4. \
                     --ignore leaves out what always moves, --region names what to look at";
        for (waited, why) in [
            (unchanged, "nothing changed"),
            (moving, moves),
            (over(&[], &[]), "the time is over"),
        ] {
            assert_eq!(why_not(&waited, None).as_deref(), Some(why));
            let expected = format!("{why}; the target has the input");
            assert_eq!(told(&acted(Some(&waited), false)), Some(expected));
            let expected = format!("{why}; {NOT_SEEN}");
            assert_eq!(told(&acted(Some(&waited), true)), Some(expected));
        }
    }

    const NOT_SEEN: &str = "the target did not see the keyboard and mouse: check its USB cable, \
                            unless it was off, asleep or restarting";

    fn acted(waited: Option<&Waited>, unseen: bool) -> Acted {
        Acted {
            picture: None,
            waited: waited.cloned(),
            unseen,
        }
    }

    #[test]
    fn an_input_that_the_target_does_not_see_is_told_also_when_all_went_well() {
        let met = Waited {
            ended: Ended::Met,
            ..over(&[], &[])
        };
        assert_eq!(why_not(&met, None), None);
        for waited in [None, Some(&met)] {
            assert_eq!(told(&acted(waited, false)), None);
            assert_eq!(told(&acted(waited, true)).as_deref(), Some(NOT_SEEN));
        }
    }

    #[test]
    fn a_wait_with_a_png_says_what_the_picture_is_like_at_the_end() {
        let part = region("1,2,3,4").unwrap();
        let why = |line: &str, waited: &Waited| {
            let line = format!("benchside wait {line}");
            let cli = <crate::args::Cli as clap::Parser>::parse_from(line.split(' '));
            let Some(Command::Wait { until, .. }) = cli.command else {
                panic!("not a wait");
            };
            why_not(waited, unmet(&until).as_deref()).unwrap_or_default()
        };
        for (line, picture) in [
            ("match a.png", ": the picture does not look like a.png"),
            ("match -", ": the picture does not look like the PNG"),
            ("differ b/a.png", ": the picture still looks like b/a.png"),
            (
                "differ - --still 1s",
                ": the picture still looks like the PNG",
            ),
            ("stable 1s", ""),
        ] {
            let expected = format!("the time is over{picture}");
            assert_eq!(why(line, &over(&[], &[])), expected, "{line}");
        }
        // It differs, but only since a moment ago.
        let late = why("differ a.png --still 1s", &over(&[], &[part]));
        assert_eq!(late, "the time is over");
        let moving = why("differ a.png --still 1s", &over(&[part], &[part]));
        assert!(moving.contains("not at rest for long enough"), "{moving}");
    }

    #[test]
    fn what_to_save_can_be_a_part_and_smaller() {
        use clap::Parser;
        let kept = |line: &str| {
            let cli = crate::args::Cli::try_parse_from(line.split_whitespace()).unwrap();
            let wait = match cli.command.unwrap() {
                Command::Key { then, .. } => settled(&then)?.unwrap(),
                Command::Wait { until, parts, look } => wait(until, parts, &look)?,
                _ => unreachable!(),
            };
            Ok::<_, String>((wait.keep, wait.shrink))
        };
        let part = Keep::Part(region("1,2,3,4").unwrap());
        for (options, expected) in [
            ("", (Keep::Nothing, 1)),
            ("--save a", (Keep::Picture, 1)),
            ("--save a --crop --shrink 2", (Keep::Changed, 2)),
            ("--shrink 3 --save-region 1,2,3,4 --save a", (part, 3)),
        ] {
            for command in ["key a --wait 1s", "wait change"] {
                let line = format!("benchside {command} {options}");
                assert_eq!(kept(&line), Ok(expected), "{line}");
            }
        }
        let before = "benchside wait --save a --shrink 2 stable 1s";
        assert_eq!(kept(before), Ok((Keep::Picture, 2)));
        for options in [
            "--crop",
            "--shrink 2",
            "--save-region 1,2,3,4",
            "--save a --crop --save-region 1,2,3,4",
        ] {
            assert!(
                kept(&format!("benchside wait change {options}")).is_err(),
                "{options}"
            );
        }
    }

    #[test]
    fn a_listed_mode_can_be_asked_for() {
        let of = |fps| Mode {
            width: 1920,
            height: 1080,
            fps,
        };
        let modes = Modes {
            current: of(60.000_24),
            modes: vec![of(60.000_24), of(59.940_06)],
        };
        assert_eq!(list(&modes), "1920x1080@60 (in use)\n1920x1080@59.94");
        let wanted = |fps| WantedMode {
            width: 1920,
            height: 1080,
            fps,
        };
        assert_eq!(mode("1920x1080@59.94"), Ok(wanted(Some(59.94))));
        assert_eq!(mode("1920x1080"), Ok(wanted(None)));
        for bad in ["1920", "1920x", "x1080", "1920x1080@", "1920x1080@nan", ""] {
            assert!(mode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn picture_settings_are_printed_as_the_options_take_them() {
        let picture = |sharpness| Picture {
            brightness: -3,
            contrast: 128,
            saturation: 0,
            hue: 255,
            sharpness,
            colour_processing: true,
        };
        assert_eq!(
            settings(&picture(Sharpness::Off)),
            "brightness -3\ncontrast 128\nsaturation 0\nhue 255\nsharpness off\n\
             colour-processing on"
        );
        assert!(settings(&picture(Sharpness::Strength(64))).contains("\nsharpness 64\n"));
        assert_eq!(sharpness("off"), Ok(Sharpness::Off));
        assert_eq!(sharpness("64"), Ok(Sharpness::Strength(64)));
        for bad in ["", "on", "256", "-1", "6.4"] {
            assert!(sharpness(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn keys_are_held_or_released_on_their_own() {
        let key = |usage, down| Step::Key { usage, down };
        let chords: [Chord; 2] = ["ctrl+c", "a"].map(|c| c.parse().unwrap());
        let tapped = [
            key(0xE0, true),
            key(0x06, true),
            key(0x06, false),
            key(0xE0, false),
            key(0x04, true),
            key(0x04, false),
        ];
        assert_eq!(keys(&chords, false, false), tapped);
        assert_eq!(keys(&chords[1..], true, false), [key(0x04, true)]);
        assert_eq!(keys(&chords[1..], false, true), [key(0x04, false)]);
    }

    #[test]
    fn a_text_that_was_waited_for_is_told_as_it_was_read() {
        let found = |text: &str| reading::Found {
            region: region("1,2,3,4").unwrap(),
            text: text.into(),
            line: "12 passed, 0 failed".into(),
        };
        let passed = wanted("passed").unwrap();
        assert_eq!(
            read_as(&found("passed"), &passed),
            "in the line: 12 passed, 0 failed"
        );
        assert_eq!(
            read_as(&found("pa55ed"), &passed),
            "read as pa55ed in the line: 12 passed, 0 failed"
        );
        let seen = |before: &[reading::Found], nearest: Option<&str>| {
            not_read(&reading::Seen {
                found: vec![],
                before: before.to_vec(),
                nearest: nearest.map(String::from),
                png: Some(vec![]),
            })
        };
        let nothing = reading::Seen {
            found: vec![],
            before: vec![],
            nearest: None,
            png: None,
        };
        assert_eq!(not_read(&nothing), "there was no picture to read");
        assert_eq!(
            seen(&[found("passed")], Some("12 passed, 0 failed")),
            "it is only where it was when the wait began: 1,2,3,4"
        );
        assert_eq!(
            seen(&[], Some("설치된")),
            "it is not there. The line most like it: 설치된"
        );
        assert_eq!(
            seen(&[], None),
            "it is not there: `benchside text` prints what is read"
        );
    }
}
