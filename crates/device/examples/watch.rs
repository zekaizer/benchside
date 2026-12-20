//! Uses the attached NanoKVM-USB without a window and prints its rates every
//! second: `watch SECONDS [SERIAL]`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use device::{Device, State, Wanted};
use diag::{History, Sample, Snapshot};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args.next().ok_or("watch SECONDS [SERIAL]")?.parse()?;
    let wanted = args.next().map_or(Wanted::Any, Wanted::Serial);
    let launched = Instant::now();
    let device = Device::start(wanted, (), Arc::new(|| {}));
    let mut history = History::new(2);
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
        match device.state() {
            State::Live(live) => {
                let mut now = Snapshot::default();
                now.with("live", |out| live.sample(out));
                history.push(launched.elapsed(), now);
                println!("{}", history.derived_line("live"));
            }
            State::Waiting(wanted) => println!("waiting for {wanted:?}"),
            State::Choose(units) => println!("several are attached: {units:?}"),
            State::Opening(unit) => println!("opening {unit}"),
            State::Failed { why, .. } => println!("failed: {why}"),
            state @ (State::NotSetUp(_) | State::Lent(_)) => println!("{state}"),
        }
    }
    if let Some((_, last)) = history.latest() {
        println!("{}", last.line("live"));
    }
    Ok(())
}
