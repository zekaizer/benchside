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
        out.text("version", ipc::VERSION);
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

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use device::{Device, Wanted};
    use diag::Value;

    use super::*;

    #[test]
    fn the_values_name_the_version_and_the_build() {
        let nowhere = Wanted::Serial("none".into());
        let device = Device::start(nowhere, (), Arc::new(|| {}));
        let mut now = Snapshot::default();
        Values::new(device.handle(), None, Vec::new()).sample(&mut now);
        for (name, text) in [("version", ipc::VERSION), ("build", BUILD)] {
            let expected = Value::Text(text.into());
            assert_eq!(now.values.get(name), Some(&expected), "{name}");
        }
    }
}
