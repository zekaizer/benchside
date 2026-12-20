//! Every diagnostic value of this process, for `benchside state` and for the
//! window (ADR 0002).

use std::time::Instant;

use device::{Handle, State};
use diag::{Sample, Snapshot};

use crate::gate::Gate;
use crate::readings::Readings;
use crate::{BUILD, process};

pub struct Values {
    started: Instant,
    device: Handle,
    /// Of the window, if there is one.
    gate: Option<Gate>,
    /// What only a window has.
    more: Vec<Box<dyn Sample + Send + Sync>>,
    pub readings: Readings,
}

impl Values {
    pub fn new(
        device: Handle,
        gate: Option<Gate>,
        more: Vec<Box<dyn Sample + Send + Sync>>,
    ) -> Values {
        Values {
            started: Instant::now(),
            device,
            gate,
            more,
            readings: Readings::default(),
        }
    }
}

impl Sample for Values {
    fn sample(&self, out: &mut Snapshot) {
        out.text("build", BUILD);
        out.gauge("uptime_s", self.started.elapsed().as_secs_f64());
        let state = self.device.state();
        out.text("state", state.to_string());
        if let Some(gate) = &self.gate {
            out.flag("window_input", gate.is_open());
        }
        if let Some(usage) = process::usage() {
            out.with("process", |o| usage.sample(o));
        }
        out.with("reading", |o| self.readings.sample(o));
        if let State::Live(live) = state {
            live.sample(out);
        }
        for part in &self.more {
            part.sample(out);
        }
    }
}
