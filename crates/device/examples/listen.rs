//! Plays the target's sound without a window and prints its rates every
//! second: `listen SECONDS VOLUME [FILE]`. FILE gets what arrived, as raw
//! 16-bit little-endian stereo at 48 kHz.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use device::{Device, State, Wanted, sound};
use diag::{History, Sample, Snapshot};
use playback::Player;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let usage = "listen SECONDS VOLUME [FILE]";
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().ok_or(usage)?.parse()?;
    let volume: f32 = args.next().ok_or(usage)?.parse()?;
    let file = args.next();

    let device = Device::start(Wanted::Any, (), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(10);
    let live = loop {
        match device.state() {
            State::Live(live) => break live,
            _ if Instant::now() > deadline => return Err("no device".into()),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let player = Player::start(sound::RATE, volume, Arc::new(|| {}));
    let _played = live.sound.listen(player.feed());
    let (chunks, recorded) = mpsc::channel();
    let _recorded = live.sound.listen(move |frames| {
        let _ = chunks.send(frames.to_vec());
    });
    while live.sound.state() != sound::State::Running {
        if Instant::now() > deadline {
            return Err(format!("{:?}", live.sound.state()).into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let launched = Instant::now();
    let mut history = History::new(2);
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
        let mut now = Snapshot::default();
        now.with("sound", |out| live.sound.sample(out));
        now.with("player", |out| player.sample(out));
        now.with("video", |out| live.sample(out));
        history.push(launched.elapsed(), now);
        println!("{}", history.derived_line("sound"));
        println!("  {}", history.derived_line("player"));
    }
    if let Some((_, last)) = history.latest() {
        println!("{}\n{}", last.line("sound"), last.line("player"));
        println!("{}", last.line("video.video"));
    }
    if let Some(file) = file {
        let frames = recorded.try_iter().flatten().flatten();
        std::fs::write(file, frames.flat_map(i16::to_le_bytes).collect::<Vec<u8>>())?;
    }
    Ok(())
}
