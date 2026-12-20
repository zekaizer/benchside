//! Sets a device up on Windows, or gives it back to the drivers of Windows.
//! That takes an administrator, so this program starts itself once more as one
//! and gets the result as the exit code.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use clap::ValueEnum;
use device::Unit;
use device::driver::{self, Effect};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_GEN_FAILURE, ERROR_NO_SUCH_DEVICE, ERROR_SUCCESS,
    ERROR_SUCCESS_REBOOT_REQUIRED, HANDLE,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, INFINITE, OpenProcessToken, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Change {
    SetUp,
    GiveBack,
}

/// Change the driver of `unit`, which no process may have open. Windows asks
/// the person first unless this process is elevated.
pub fn change(unit: &Unit, change: Change) -> Result<Effect, String> {
    let place = unit.location.to_string();
    let code = if is_elevated() {
        Ok(carry_out(change, &place))
    } else {
        let name = change.to_possible_value().expect("none is skipped");
        run_elevated(&["driver", name.get_name(), &place])
    };
    result(code)
}

/// The elevated part of [`change`]. Returns an error code of Windows.
pub fn carry_out(change: Change, place: &str) -> u32 {
    // Finds only a NanoKVM-USB: whoever starts this with the rights of an
    // administrator cannot change another device.
    let done = driver::unit_at(place).and_then(|unit| match change {
        Change::SetUp => driver::set_up(&unit),
        Change::GiveBack => driver::give_back(&unit),
    });
    match done {
        Ok(Effect::Now) => ERROR_SUCCESS,
        Ok(Effect::AfterRestart) => ERROR_SUCCESS_REBOOT_REQUIRED,
        Err(e) => match e.raw_os_error() {
            Some(code) => code as u32,
            None if e.kind() == io::ErrorKind::NotFound => ERROR_NO_SUCH_DEVICE,
            None => ERROR_GEN_FAILURE,
        },
    }
}

/// What the code of [`carry_out`] says, or why it did not run.
fn result(code: io::Result<u32>) -> Result<Effect, String> {
    let failure = match code {
        Ok(ERROR_SUCCESS) => return Ok(Effect::Now),
        Ok(ERROR_SUCCESS_REBOOT_REQUIRED) => return Ok(Effect::AfterRestart),
        Ok(code) => io::Error::from_raw_os_error(code as i32),
        Err(e) => e,
    };
    Err(match failure.raw_os_error() {
        Some(code) if code as u32 == ERROR_CANCELLED => {
            "Nothing was changed: Windows did not get your permission.".into()
        }
        _ => format!("Windows could not change the driver: {failure}"),
    })
}

fn is_elevated() -> bool {
    let mut token: HANDLE = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut len = 0;
    let known = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    unsafe { CloseHandle(token) };
    known != 0 && elevation.TokenIsElevated != 0
}

/// Start this program as an administrator and wait for its exit code.
/// `ERROR_CANCELLED` is the person's no. No argument may hold a quote.
fn run_elevated(args: &[&str]) -> io::Result<u32> {
    let wide = |s: &OsStr| -> Vec<u16> { s.encode_wide().chain(Some(0)).collect() };
    let program = wide(std::env::current_exe()?.as_os_str());
    let args: Vec<String> = args.iter().map(|a| format!("\"{a}\"")).collect();
    let args = wide(args.join(" ").as_ref());
    let verb = wide("runas".as_ref());
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: program.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_HIDE,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut code = 0;
    let known = unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code)
    };
    let failed = io::Error::last_os_error();
    unsafe { CloseHandle(info.hProcess) };
    if known == 0 { Err(failed) } else { Ok(code) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_code_tells_the_result() {
        assert_eq!(result(Ok(0)), Ok(Effect::Now));
        assert_eq!(result(Ok(3010)), Ok(Effect::AfterRestart));
        let refused = result(Err(io::Error::from_raw_os_error(1223)));
        assert!(refused.unwrap_err().contains("permission"));
        assert!(result(Ok(5)).unwrap_err().contains("os error 5"));
    }

    #[test]
    fn only_a_nanokvm_can_be_changed() {
        let missing = carry_out(Change::GiveBack, "no such place");
        assert_eq!(missing, ERROR_NO_SUCH_DEVICE);
    }
}
