//! This process: what it uses of the computer, and when it is told to end.

#[cfg(unix)]
use std::ptr;
use std::time::Duration;

use diag::{Sample, Snapshot};

pub struct Usage {
    /// Of all cores, since the process started.
    cpu: Duration,
    /// Bytes, as the task manager of the system counts them.
    memory: u64,
    /// The most of it so far.
    pub peak: u64,
}

impl Sample for Usage {
    fn sample(&self, out: &mut Snapshot) {
        out.counter("cpu_us", self.cpu.as_micros() as u64);
        // Of one core.
        out.rate("cpu_percent", "cpu_us", 1e-4);
        out.gauge("memory_mb", self.memory as f64 / f64::from(1 << 20));
    }
}

/// Call `stop` when this process is told to end. A hangup that is ignored, as
/// under `nohup`, stays so. To be called once.
#[cfg(unix)]
pub fn on_stop(stop: impl FnMut() + Send + 'static) -> Result<(), ctrlc::Error> {
    let mut hangup: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(libc::SIGHUP, ptr::null(), &mut hangup) };
    ctrlc::set_handler(stop)?;
    if hangup.sa_sigaction == libc::SIG_IGN {
        unsafe { libc::sigaction(libc::SIGHUP, &hangup, ptr::null_mut()) };
    }
    Ok(())
}

/// `None` if the system does not tell.
#[cfg(unix)]
pub fn usage() -> Option<Usage> {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let time = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    Some(Usage {
        cpu: time(usage.ru_utime) + time(usage.ru_stime),
        memory: memory()?,
        // Apple counts in bytes, the others in KB.
        peak: usage.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 },
    })
}

#[cfg(target_os = "linux")]
fn memory() -> Option<u64> {
    let pages = std::fs::read_to_string("/proc/self/statm").ok()?;
    let resident: u64 = pages.split(' ').nth(1)?.parse().ok()?;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    Some(resident * u64::try_from(page).ok()?)
}

#[cfg(target_os = "macos")]
fn memory() -> Option<u64> {
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let pid = std::process::id() as i32;
    let buffer = (&raw mut info).cast();
    let failed = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, buffer) };
    (failed == 0).then_some(info.ri_phys_footprint)
}

#[cfg(windows)]
pub fn usage() -> Option<Usage> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let process = unsafe { GetCurrentProcess() };
    let [mut created, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let known =
        unsafe { GetProcessTimes(process, &mut created, &mut ended, &mut kernel, &mut user) };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut memory = PROCESS_MEMORY_COUNTERS::default();
    if known == 0 || unsafe { K32GetProcessMemoryInfo(process, &mut memory, size) } == 0 {
        return None;
    }
    // In steps of 100 ns.
    let time = |t: FILETIME| {
        let steps = u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Duration::from_nanos(steps * 100)
    };
    Some(Usage {
        cpu: time(kernel) + time(user),
        memory: memory.WorkingSetSize as u64,
        peak: memory.PeakWorkingSetSize as u64,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_hangup_that_nohup_ignores_stays_ignored() {
        let set = |signal, action| unsafe { libc::signal(signal, action) };
        let before = set(libc::SIGHUP, libc::SIG_IGN);
        let handled = on_stop(|| {});
        // What they do now, and back to what they did.
        let hangup = set(libc::SIGHUP, before);
        let others = [libc::SIGINT, libc::SIGTERM].map(|s| set(s, libc::SIG_DFL));
        handled.unwrap();
        assert_eq!(hangup, libc::SIG_IGN);
        assert!(others.iter().all(|&o| o > libc::SIG_IGN), "{others:?}");
    }

    #[test]
    fn work_costs_time_and_memory() {
        let before = usage().expect("this system tells");
        let started = Instant::now();
        let mut held = vec![1u8; 64 << 20];
        while started.elapsed() < Duration::from_millis(60) {
            held.iter_mut().step_by(4096).for_each(|b| *b ^= 1);
        }
        let after = usage().expect("this system tells");
        let spent = after.cpu - before.cpu;
        assert!(spent >= Duration::from_millis(15), "{spent:?}");
        assert!(after.memory >= 64 << 20, "{}", after.memory);
        drop(held);
        let later = usage().expect("this system tells");
        assert!(later.peak >= 64 << 20, "{}", later.peak);
    }
}
