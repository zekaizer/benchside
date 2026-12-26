//! Benchside: shows the target behind a NanoKVM-USB in a window, and lets
//! scripts see and control it.

mod args;
mod client;
#[cfg(windows)]
mod console;
#[cfg(windows)]
mod driver;
mod files;
mod gate;
mod models;
mod owner;
mod process;
mod readings;
mod screen;
mod serve;
mod settings;
mod values;
mod watch;
mod window;

use std::process::ExitCode;
use std::time::Instant;

use args::{Cli, Command};
use clap::Parser;
use client::Done;
use diag::events::{Log, Recorder, Sink};

/// The build, as `build.rs` names it.
const BUILD: &str = env!("BENCHSIDE_BUILD");
/// Events kept in memory: from the start, and the newest.
const FIRST_EVENTS: usize = 500;
const RECENT_EVENTS: usize = 1000;

// Exit codes (ADR 0003).
const TIMED_OUT: u8 = 1;
const ERROR: u8 = 2;

fn main() -> ExitCode {
    // Ends the process on bad usage, with `ERROR`.
    let cli = Cli::parse();
    let wanted = cli.wanted();
    let result = match cli.command {
        None => {
            #[cfg(windows)]
            console::close_own();
            let (log, sink) = record();
            let closed = window::run(wanted, log, sink);
            closed.map_err(|e| format!("cannot open a window: {e}"))
        }
        Some(Command::Serve) => {
            let (_, _sink) = record();
            serve::run(wanted)
        }
        Some(Command::Ocr { change }) => models::carry_out(change),
        #[cfg(windows)]
        Some(Command::Driver { change, place }) => {
            std::process::exit(driver::carry_out(change, &place) as i32)
        }
        Some(command) => match client::run(command, cli.device.as_deref()) {
            Ok(Done::TimedOut) => return ExitCode::from(TIMED_OUT),
            done => done.map(|_| ()),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("benchside: {e}");
            ExitCode::from(ERROR)
        }
    }
}

/// Keep the events of this process, and print them as long as the sink is there.
fn record() -> (Log, Sink) {
    let sink = Sink::new(std::io::stderr());
    let recorder = Recorder::new(
        Instant::now(),
        tracing::Level::INFO,
        FIRST_EVENTS,
        RECENT_EVENTS,
        Some(&sink),
    );
    let log = recorder.log();
    tracing::subscriber::set_global_default(recorder).expect("set once");
    tracing::info!(target: "app", build = BUILD, "started");
    (log, sink)
}
