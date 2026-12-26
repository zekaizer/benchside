//! The console of this process on Windows. It opens one for a program started
//! from Explorer: the program has to be a console program, or shells would not
//! wait for its commands. From Windows 11 24H2 on, its manifest keeps that
//! console away.

use std::sync::OnceLock;
use std::{io, ptr, thread};

use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, FreeConsole, GetConsoleMode, GetConsoleProcessList,
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
    SetStdHandle,
};
use windows_sys::core::BOOL;

static STOP: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Call `stop` when this process is told to end: by Ctrl+C, Ctrl+Break or the
/// closing of the console. After the last one 5 seconds are left. To be called
/// once.
pub fn on_stop(stop: impl Fn() + Send + Sync + 'static) -> io::Result<()> {
    let _ = STOP.set(Box::new(stop));
    match unsafe { SetConsoleCtrlHandler(Some(told), 1) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Windows calls it on a thread of its own.
unsafe extern "system" fn told(event: u32) -> BOOL {
    if let Some(stop) = STOP.get() {
        stop();
    }
    if !matches!(event, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        // Windows ends the process as soon as this returns. It does not wait
        // for it once the process has cleaned up and ends by itself.
        loop {
            thread::park();
        }
    }
    1
}

/// Close the console if it was opened for this process alone. One that a
/// shell shares stays.
pub fn close_own() {
    let mut users = [0; 2];
    if unsafe { GetConsoleProcessList(users.as_mut_ptr(), users.len() as u32) } != 1 {
        return;
    }
    for stream in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let mut mode = 0;
        // A stream that was redirected to a file stays. The others must not
        // keep the number of a closed handle: it can become another object's.
        unsafe {
            if GetConsoleMode(GetStdHandle(stream), &mut mode) != 0 {
                SetStdHandle(stream, ptr::null_mut());
            }
        }
    }
    unsafe { FreeConsole() };
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use windows_sys::Win32::System::Console::CTRL_CLOSE_EVENT;

    use super::*;

    #[test]
    fn a_closed_console_leaves_time_to_clean_up() {
        let (stopped, stops) = mpsc::channel();
        on_stop(move || stopped.send(()).unwrap()).unwrap();
        let (returned, returns) = mpsc::channel();
        for event in [CTRL_C_EVENT, CTRL_CLOSE_EVENT] {
            let returned = returned.clone();
            thread::spawn(move || {
                unsafe { told(event) };
                returned.send(event).unwrap();
            });
        }
        for _ in 0..2 {
            stops.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(
            returns.recv_timeout(Duration::from_secs(5)),
            Ok(CTRL_C_EVENT)
        );
        // Windows would end the process at once.
        assert!(returns.recv_timeout(Duration::from_millis(200)).is_err());
    }
}
