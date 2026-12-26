//! Named pipes whose access list names only their user.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;
use std::sync::Mutex;

use windows_sys::Win32::Foundation::{
    ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    CopySid, EqualSid, GetLengthSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID,
    SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe, WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::Connection;

pub type Stream = File;

impl Connection for File {
    fn gone(&self) -> bool {
        let pipe = self.as_raw_handle() as HANDLE;
        let nothing = ptr::null_mut;
        // Fails once the other end is closed, and reads nothing.
        unsafe { PeekNamedPipe(pipe, ptr::null_mut(), 0, nothing(), nothing(), nothing()) == 0 }
    }
}

const PIPES: &str = r"\\.\pipe\";
const BUFFER: u32 = 64 << 10;
/// The longest wait for an owner that is busy with another connection.
const BUSY_MS: u32 = 2000;

/// Where the owners of one user are found.
pub struct Place {
    /// What the names of their pipes start with.
    prefix: String,
    user: User,
}

impl Place {
    pub fn of_user() -> io::Result<Place> {
        Ok(Place {
            prefix: "benchside-".into(),
            user: User::current()?,
        })
    }

    #[cfg(test)]
    pub fn for_test(name: &str) -> Place {
        Place {
            prefix: format!("benchside-test-{name}-"),
            user: User::current().unwrap(),
        }
    }

    pub fn listen(&self) -> io::Result<Listener> {
        let path = format!("{PIPES}{}{}", self.prefix, std::process::id());
        let security = Security::only(&self.user)?;
        // First: nobody else has a pipe of this name.
        let first = instance(&path, &security, FILE_FLAG_FIRST_PIPE_INSTANCE)?;
        Ok(Listener {
            path,
            user: self.user.clone(),
            security,
            free: Mutex::new(first),
        })
    }

    /// Also those of other users: they cannot be opened.
    pub fn owners(&self) -> io::Result<Vec<Address>> {
        let mut owners = Vec::new();
        for entry in std::fs::read_dir(PIPES)? {
            let name = entry?.file_name().to_string_lossy().into_owned();
            let number = name.strip_prefix(&self.prefix);
            if let Some(process) = number.and_then(|n| n.parse().ok()) {
                owners.push(Address {
                    process,
                    path: format!("{PIPES}{name}"),
                    user: self.user.clone(),
                });
            }
        }
        Ok(owners)
    }
}

/// Where the owner with this process listens.
pub struct Address {
    pub process: u32,
    path: String,
    user: User,
}

impl Address {
    /// `TimedOut` if the owner is there and takes nobody.
    pub fn connect(&self) -> io::Result<Stream> {
        connect(&self.path, &self.user)
    }
}

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain([0]).collect()
}

/// Open the pipe at `path` if it belongs to `user`: anyone can make a pipe
/// that pretends to be an owner.
fn connect(path: &str, user: &User) -> io::Result<Stream> {
    let open = || {
        OpenOptions::new()
            .read(true)
            .write(true)
            // The other end may ask who this is, not act as them.
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(path)
    };
    let busy = |e: &io::Error| e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32);
    let pipe = match open() {
        Err(e) if busy(&e) => {
            unsafe { WaitNamedPipeW(wide(path).as_ptr(), BUSY_MS) };
            open().map_err(|e| match busy(&e) {
                true => io::ErrorKind::TimedOut.into(),
                false => e,
            })?
        }
        opened => opened?,
    };
    if user.owns(&pipe)? {
        Ok(pipe)
    } else {
        Err(io::ErrorKind::PermissionDenied.into())
    }
}

/// A new end of the pipe at `path`, for one client.
fn instance(path: &str, security: &Security, flags: u32) -> io::Result<OwnedHandle> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    let handle = unsafe {
        CreateNamedPipeW(
            wide(path).as_ptr(),
            PIPE_ACCESS_DUPLEX | flags,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            &attributes,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

pub struct Listener {
    path: String,
    user: User,
    security: Security,
    /// The end that the next client gets. There is always one, or clients
    /// would not find the pipe.
    free: Mutex<OwnedHandle>,
}

impl Listener {
    pub fn accept(&self) -> io::Result<Stream> {
        let mut free = self.free.lock().unwrap();
        let connected =
            unsafe { ConnectNamedPipe(free.as_raw_handle() as HANDLE, ptr::null_mut()) };
        if connected == 0 {
            let e = io::Error::last_os_error();
            // A client was faster than this call, and may have left already.
            let came = [ERROR_PIPE_CONNECTED, ERROR_NO_DATA].map(|code| Some(code as i32));
            if !came.contains(&e.raw_os_error()) {
                return Err(e);
            }
        }
        let next = instance(&self.path, &self.security, 0)?;
        Ok(File::from(std::mem::replace(&mut *free, next)))
    }

    pub fn connect(&self) -> io::Result<Stream> {
        connect(&self.path, &self.user)
    }
}

/// A user's security identifier, with the buffer it lies in.
#[derive(Clone)]
struct User(Vec<u64>);

impl User {
    fn current() -> io::Result<User> {
        let mut token = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut buffer = vec![0u64; 32];
        let mut length = 0;
        let ok = unsafe {
            GetTokenInformation(
                token.as_raw_handle() as HANDLE,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut length,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // Points into `buffer`.
        let sid = unsafe { (*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid };
        let length = unsafe { GetLengthSid(sid) };
        let mut copy = vec![0u64; length.div_ceil(8) as usize];
        if unsafe { CopySid(length, copy.as_mut_ptr().cast(), sid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(User(copy))
    }

    fn sid(&self) -> PSID {
        self.0.as_ptr() as PSID
    }

    fn owns(&self, pipe: &File) -> io::Result<bool> {
        let (mut owner, mut descriptor) = (ptr::null_mut(), ptr::null_mut());
        let error = unsafe {
            GetSecurityInfo(
                pipe.as_raw_handle() as HANDLE,
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let _descriptor = Security(descriptor);
        Ok(unsafe { EqualSid(owner, self.sid()) } != 0)
    }
}

/// A security descriptor that the system allocated.
struct Security(*mut c_void);

// Only read after it was made.
unsafe impl Send for Security {}
unsafe impl Sync for Security {}

impl Security {
    /// Belongs to `user`, who alone has access, and inherits nothing.
    fn only(user: &User) -> io::Result<Security> {
        let mut text = ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let length = (0..).take_while(|&i| unsafe { *text.add(i) } != 0).count();
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, length) });
        unsafe { LocalFree(text.cast()) };
        let rules = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let mut descriptor = ptr::null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                ptr::null_mut(),
            )
        };
        match ok {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(Security(descriptor)),
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_left_at_once_does_not_end_the_listening() {
        let place = Place::for_test("left");
        let listener = place.listen().unwrap();
        drop(listener.connect().unwrap());
        assert!(listener.accept().is_ok());
        let _next = listener.connect().unwrap();
        assert!(listener.accept().is_ok());
    }

    #[test]
    fn the_pipe_belongs_to_the_user_who_made_it() {
        let place = Place::for_test("owner");
        let listener = place.listen().unwrap();
        let pipe = listener.connect().unwrap();
        assert!(place.user.owns(&pipe).unwrap());
        // Everyone, S-1-1-0.
        let everyone = User(vec![u64::from_le_bytes([1, 1, 0, 0, 0, 0, 0, 1]), 0]);
        assert!(!everyone.owns(&pipe).unwrap());
    }
}
