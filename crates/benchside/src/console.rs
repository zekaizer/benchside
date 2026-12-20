//! The console that Windows opens for a program started from Explorer. The
//! program has to be a console program, or shells would not wait for its
//! commands. From Windows 11 24H2 on, its manifest keeps the console away.

use std::ptr;

use windows_sys::Win32::System::Console::{
    FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, STD_ERROR_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};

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
