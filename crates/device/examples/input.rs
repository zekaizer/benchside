//! Moves the target's pointer over a grid of nine places, by a step, and
//! presses Shift, without a window. Prints each result and how long it took.
//! Clicks nothing and types nothing.

use std::sync::Arc;
use std::time::{Duration, Instant};

use device::input::{self, Action, LEFT_SHIFT, POSITION_MAX};
use device::{Device, State, Wanted};
use diag::{Sample, Snapshot};

/// How long each state is held, to be looked at on the target.
const HOLD: Duration = Duration::from_millis(400);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let wanted = std::env::args().nth(1).map_or(Wanted::Any, Wanted::Serial);
    let device = Device::start(wanted, (), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(10);
    let live = loop {
        if let State::Live(live) = device.state()
            && matches!(live.input.state(), input::State::Ready(_))
        {
            break live;
        }
        if Instant::now() > deadline {
            if let State::Live(live) = device.state() {
                return Err(format!("{:?}", live.input.state()).into());
            }
            return Err("no device".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    println!("{:?}", live.input.state());

    let run = |what: String, action: Action| {
        let started = Instant::now();
        let result = live.input.send([action]).wait();
        println!("{what}: {result:?} in {:.1?}", started.elapsed());
        std::thread::sleep(HOLD);
    };
    let places = [1, 2, 3].map(|n| POSITION_MAX / 4 * n);
    for y in places {
        for x in places {
            run(format!("move to {x} {y}"), Action::MoveTo { x, y });
        }
    }
    run("move by 40 0".into(), Action::MoveBy { dx: 40, dy: 0 });
    for down in [true, false] {
        let usage = LEFT_SHIFT;
        run(format!("shift down {down}"), Action::Key { usage, down });
    }
    let mut counters = Snapshot::default();
    counters.with("input", |out| live.input.sample(out));
    println!("{}", counters.line("input"));
    Ok(())
}
