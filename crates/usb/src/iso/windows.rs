//! WinUSB isochronous IN: one registered buffer and a queue of transfers
//! chained into one stream with `WinUsb_ReadIsochPipeAsap`. Packets that fail
//! (bus errors) leave the stream running; a transfer that brings no packet
//! broke it, and the stream is restarted.
//!
//! The handle is nusb's, bound to its thread pool's completion port. Every
//! request here passes an event with the low bit set so its completion is not
//! queued there. Do not call WinUSB functions that issue their own overlapped
//! request on it (`WinUsb_GetCurrentFrameNumber` does): the thread pool gets a
//! completion it did not start and calls a null callback.

use std::ffi::c_void;
use std::io;
use std::ptr;
use std::time::Duration;

use windows_sys::Win32::Devices::Usb::{
    USBD_ISO_PACKET_DESCRIPTOR, WinUsb_AbortPipe, WinUsb_GetOverlappedResult,
    WinUsb_ReadIsochPipeAsap, WinUsb_RegisterIsochBuffer, WinUsb_UnregisterIsochBuffer,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GetLastError, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::IO::OVERLAPPED;
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

use super::{Packet, Queue};

struct Transfer {
    /// Boxed: WinUSB keeps its address until completion.
    overlapped: Box<OVERLAPPED>,
    event: HANDLE,
    packets: Vec<USBD_ISO_PACKET_DESCRIPTOR>,
    pending: bool,
    /// Stream this transfer was queued in.
    stream: u64,
}

pub struct IsoIn {
    winusb: *mut c_void,
    endpoint: u8,
    /// Registered with WinUSB; never reallocated.
    buf: Vec<u8>,
    buffer_handle: *mut c_void,
    transfers: Vec<Transfer>,
    next: usize,
    transfer_len: usize,
    /// Transfers that brought no packet.
    failures: u64,
    /// Failed transfers since the last good one.
    consecutive_failures: u32,
    /// The current stream; bumped when one breaks.
    stream: u64,
}

const MAX_CONSECUTIVE_FAILURES: u32 = 100;

// The handles are only used from the thread that owns this value.
unsafe impl Send for IsoIn {}

impl IsoIn {
    pub fn start(interface: &nusb::Interface, endpoint: u8, queue: Queue) -> io::Result<IsoIn> {
        let Queue {
            packet_len,
            packets,
            transfers,
        } = queue;
        let winusb = interface.winusb_handle();
        let transfer_len = packet_len * packets;
        let mut buf = vec![0u8; transfer_len * transfers];
        let mut buffer_handle = ptr::null_mut();
        let ok = unsafe {
            WinUsb_RegisterIsochBuffer(
                winusb,
                endpoint,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut buffer_handle,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut s = IsoIn {
            winusb,
            endpoint,
            buf,
            buffer_handle,
            transfers: Vec::with_capacity(transfers),
            next: 0,
            transfer_len,
            failures: 0,
            consecutive_failures: 0,
            stream: 0,
        };
        for _ in 0..transfers {
            let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
            if event.is_null() {
                return Err(io::Error::last_os_error());
            }
            s.transfers.push(Transfer {
                overlapped: Box::new(unsafe { std::mem::zeroed() }),
                event,
                packets: vec![unsafe { std::mem::zeroed() }; packets],
                pending: false,
                stream: 0,
            });
        }
        for i in 0..transfers {
            s.submit(i, i > 0)?;
        }
        Ok(s)
    }

    /// Queue transfer `i`, chained onto the current stream or (not `chain`)
    /// starting a new one.
    fn submit(&mut self, i: usize, chain: bool) -> io::Result<()> {
        let t = &mut self.transfers[i];
        unsafe { ResetEvent(t.event) };
        *t.overlapped = unsafe { std::mem::zeroed() };
        t.overlapped.hEvent = (t.event as usize | 1) as HANDLE;
        let ok = unsafe {
            WinUsb_ReadIsochPipeAsap(
                self.buffer_handle,
                (i * self.transfer_len) as u32,
                self.transfer_len as u32,
                i32::from(chain),
                t.packets.len() as u32,
                t.packets.as_mut_ptr(),
                &*t.overlapped,
            )
        };
        if ok == 0 && unsafe { GetLastError() } != ERROR_IO_PENDING {
            return Err(io::Error::last_os_error());
        }
        t.pending = true;
        t.stream = self.stream;
        Ok(())
    }

    pub fn failures(&self) -> u64 {
        self.failures
    }

    pub fn next(&mut self, timeout: Duration, mut f: impl FnMut(Packet<'_>)) -> io::Result<bool> {
        let i = self.next;
        let t = &mut self.transfers[i];
        let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        match unsafe { WaitForSingleObject(t.event, ms) } {
            WAIT_OBJECT_0 => {}
            WAIT_TIMEOUT => return Ok(false),
            _ => return Err(io::Error::last_os_error()),
        }
        let mut n = 0u32;
        let ok = unsafe { WinUsb_GetOverlappedResult(self.winusb, &*t.overlapped, &mut n, 0) };
        t.pending = false;
        // FALSE also when only some packets failed; their descriptors then
        // carry USBD statuses and the other packets their data. A failed
        // transfer whose packets carry no status never ran.
        let code = if ok == 0 {
            io::Error::last_os_error().raw_os_error().unwrap_or(-1)
        } else {
            0
        };
        let ran = ok != 0 || t.packets.iter().any(|p| p.Status != 0);
        let base = i * self.transfer_len;
        let mut delivered = false;
        for p in &t.packets {
            if ran && p.Status == 0 {
                delivered = true;
                let start = base + p.Offset as usize;
                f(Ok(&self.buf[start..start + p.Length as usize]));
            } else {
                f(Err(if p.Status != 0 { p.Status } else { code }));
            }
        }
        let from_stream = t.stream;
        if delivered {
            self.consecutive_failures = 0;
        } else {
            self.failures += 1;
            self.consecutive_failures += 1;
            // Every transfer failing: stop rather than spin.
            if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                return Err(io::Error::other(format!(
                    "{} isochronous transfers failed in a row",
                    self.consecutive_failures
                )));
            }
        }
        // A transfer that brought nothing broke the stream: the first such
        // transfer of the current stream starts a new one; the old stream's
        // other transfers, failing after it, chain onto that.
        let new_stream = !delivered && from_stream == self.stream;
        if new_stream {
            self.stream += 1;
        }
        self.submit(i, !new_stream)?;
        self.next = (i + 1) % self.transfers.len();
        Ok(true)
    }
}

impl Drop for IsoIn {
    fn drop(&mut self) {
        unsafe {
            WinUsb_AbortPipe(self.winusb, self.endpoint);
            let mut pending = self.transfers.iter().filter(|t| t.pending);
            if !pending.all(|t| WaitForSingleObject(t.event, 1000) == WAIT_OBJECT_0) {
                // WinUSB still writes to them: leaked rather than freed.
                std::mem::forget(std::mem::take(&mut self.transfers));
                std::mem::forget(std::mem::take(&mut self.buf));
                return;
            }
            for t in &self.transfers {
                CloseHandle(t.event);
            }
            WinUsb_UnregisterIsochBuffer(self.buffer_handle);
        }
    }
}
