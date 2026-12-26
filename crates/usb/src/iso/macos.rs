//! IOKit isochronous IN: `ReadIsochPipeAsync` on consecutive bus frames.
//! Completions arrive on nusb's event thread, which runs the interface's
//! async event source.

use std::ffi::c_void;
use std::io;
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use io_kit_sys::ret::{IOReturn, kIOReturnAborted, kIOReturnSuccess, kIOReturnUnderrun};

use super::{Packet, Queue};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct IsocFrame {
    status: IOReturn,
    req_count: u16,
    act_count: u16,
}

type Callback = extern "C" fn(refcon: *mut c_void, result: IOReturn, arg0: *mut c_void);
type This = *mut c_void;
type Slot = *const c_void;

/// The leading part of `IOUSBInterfaceStruct` (IOUSBLib.h) up to
/// `ReadIsochPipeAsync`; unused entries are opaque.
#[repr(C)]
struct Vtbl {
    _head: [Slot; 19],
    get_num_endpoints: unsafe extern "C" fn(This, *mut u8) -> IOReturn,
    _get_location_id_to_set_alternate_interface: [Slot; 3],
    get_bus_frame_number: unsafe extern "C" fn(This, *mut u64, *mut u64) -> IOReturn,
    _control_request: [Slot; 2],
    get_pipe_properties:
        unsafe extern "C" fn(This, u8, *mut u8, *mut u8, *mut u8, *mut u16, *mut u8) -> IOReturn,
    _get_pipe_status: Slot,
    abort_pipe: unsafe extern "C" fn(This, u8) -> IOReturn,
    _reset_pipe_to_write_pipe_async: [Slot; 6],
    read_isoch_pipe_async: unsafe extern "C" fn(
        This,
        u8,
        *mut c_void,
        u64,
        u32,
        *mut IsocFrame,
        Callback,
        *mut c_void,
    ) -> IOReturn,
}

const DIRECTION_IN: u8 = 1;
const TRANSFER_ISOC: u8 = 1;
/// Frames between "now" and the first scheduled transfer.
const LEAD_FRAMES: u64 = 8;

struct Transfer {
    buf: Vec<u8>,
    frames: Vec<IsocFrame>,
    /// Completion status, set by the callback.
    done: Mutex<Option<IOReturn>>,
    cv: Condvar,
}

pub struct IsoIn {
    intf: *mut *mut Vtbl,
    pipe: u8,
    /// Never resized: the callback gets each transfer's address as refcon.
    transfers: Vec<Transfer>,
    pending: Vec<bool>,
    next: usize,
    next_frame: u64,
    packet_len: usize,
}

// The interface pointer is only used from the thread that owns this value;
// `Transfer` is shared with IOKit's callback through its Mutex.
unsafe impl Send for IsoIn {}

extern "C" fn completed(refcon: *mut c_void, result: IOReturn, _arg0: *mut c_void) {
    let t = unsafe { &*(refcon as *const Transfer) };
    let mut done = t.done.lock().unwrap();
    *done = Some(result);
    // Under the lock: once it is released, a drop may free the transfer.
    t.cv.notify_all();
}

/// Data arrived; a short isochronous IN packet reports underrun.
fn delivered(r: IOReturn) -> bool {
    r == kIOReturnSuccess || r == kIOReturnUnderrun
}

/// First frame for the next transfer, given the end of the queued ones and
/// the current bus frame. Never earlier than the queued transfers: the
/// controller rejects a request before them as too old.
fn schedule_from(queued_end: u64, bus_frame: u64) -> u64 {
    queued_end.max(bus_frame + LEAD_FRAMES)
}

fn check(r: IOReturn, what: &str) -> io::Result<()> {
    if r == kIOReturnSuccess {
        Ok(())
    } else {
        Err(io::Error::other(format!("{what}: IOReturn {r:#x}")))
    }
}

impl IsoIn {
    pub fn start(interface: &nusb::Interface, endpoint: u8, queue: Queue) -> io::Result<IsoIn> {
        let Queue {
            packet_len,
            packets,
            transfers,
        } = queue;
        let intf = interface.iokit_interface() as *mut *mut Vtbl;
        let this = intf as This;
        let vt = unsafe { &**intf };
        let mut n = 0u8;
        check(
            unsafe { (vt.get_num_endpoints)(this, &mut n) },
            "GetNumEndpoints",
        )?;
        let pipe = (1..=n)
            .find(|&p| {
                let (mut dir, mut num, mut kind, mut mps, mut interval) = (0, 0, 0, 0u16, 0);
                let r = unsafe {
                    (vt.get_pipe_properties)(
                        this,
                        p,
                        &mut dir,
                        &mut num,
                        &mut kind,
                        &mut mps,
                        &mut interval,
                    )
                };
                r == kIOReturnSuccess
                    && dir == DIRECTION_IN
                    && num == endpoint & 0x0F
                    && kind == TRANSFER_ISOC
            })
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "isochronous IN pipe not found")
            })?;
        let mut s = IsoIn {
            intf,
            pipe,
            transfers: (0..transfers)
                .map(|_| Transfer {
                    buf: vec![0; packet_len * packets],
                    frames: vec![IsocFrame::default(); packets],
                    done: Mutex::new(None),
                    cv: Condvar::new(),
                })
                .collect(),
            pending: vec![false; transfers],
            next: 0,
            next_frame: 0,
            packet_len,
        };
        s.resync()?;
        for i in 0..transfers {
            s.submit(i)?;
        }
        Ok(s)
    }

    /// Move the schedule past the bus if it has fallen behind.
    fn resync(&mut self) -> io::Result<()> {
        let (mut frame, mut time) = (0u64, 0u64);
        let vt = unsafe { &**self.intf };
        check(
            unsafe { (vt.get_bus_frame_number)(self.intf as This, &mut frame, &mut time) },
            "GetBusFrameNumber",
        )?;
        self.next_frame = schedule_from(self.next_frame, frame);
        Ok(())
    }

    fn submit(&mut self, i: usize) -> io::Result<()> {
        let packet_len = self.packet_len as u16;
        let t = &mut self.transfers[i];
        t.frames.fill(IsocFrame {
            status: 0,
            req_count: packet_len,
            act_count: 0,
        });
        *t.done.lock().unwrap() = None;
        let vt = unsafe { &**self.intf };
        let refcon = t as *mut Transfer as *mut c_void;
        let r = unsafe {
            (vt.read_isoch_pipe_async)(
                self.intf as This,
                self.pipe,
                t.buf.as_mut_ptr().cast(),
                self.next_frame,
                t.frames.len() as u32,
                t.frames.as_mut_ptr(),
                completed,
                refcon,
            )
        };
        if r != kIOReturnSuccess {
            let (mut now, mut time) = (0u64, 0u64);
            unsafe { (vt.get_bus_frame_number)(self.intf as This, &mut now, &mut time) };
            return Err(io::Error::other(format!(
                "ReadIsochPipeAsync at frame {} (bus frame {now}): IOReturn {r:#x}",
                self.next_frame
            )));
        }
        self.next_frame += t.frames.len() as u64;
        self.pending[i] = true;
        Ok(())
    }

    pub fn failures(&self) -> u64 {
        0
    }

    pub fn next(&mut self, timeout: Duration, mut f: impl FnMut(Packet<'_>)) -> io::Result<bool> {
        let i = self.next;
        let status = {
            let t = &self.transfers[i];
            let done = t.done.lock().unwrap();
            let (done, _) =
                t.cv.wait_timeout_while(done, timeout, |d| d.is_none())
                    .unwrap();
            match *done {
                Some(s) => s,
                None => return Ok(false),
            }
        };
        self.pending[i] = false;
        let t = &self.transfers[i];
        for (k, fr) in t.frames.iter().enumerate() {
            let start = k * self.packet_len;
            if status != kIOReturnAborted && delivered(fr.status) {
                f(Ok(&t.buf[start..start + usize::from(fr.act_count)]));
            } else {
                f(Err(if delivered(fr.status) {
                    status
                } else {
                    fr.status
                }));
            }
        }
        if !delivered(status) {
            // Late or failed: the frame schedule is stale.
            self.resync()?;
        }
        if let Err(e) = self.submit(i) {
            // Scheduled behind the bus: catch up once.
            self.resync()?;
            self.submit(i)
                .map_err(|again| io::Error::other(format!("{e}; after resync: {again}")))?;
        }
        self.next = (i + 1) % self.transfers.len();
        Ok(true)
    }
}

impl Drop for IsoIn {
    fn drop(&mut self) {
        let vt = unsafe { &**self.intf };
        unsafe { (vt.abort_pipe)(self.intf as This, self.pipe) };
        let finished = |t: &Transfer| {
            let done = t.done.lock().unwrap();
            let wait = Duration::from_secs(1);
            let (done, _) =
                t.cv.wait_timeout_while(done, wait, |d| d.is_none())
                    .unwrap();
            done.is_some()
        };
        let pending = self.transfers.iter().zip(&self.pending);
        if !pending.filter(|(_, p)| **p).all(|(t, _)| finished(t)) {
            // IOKit still writes to them: leaked rather than freed.
            std::mem::forget(std::mem::take(&mut self.transfers));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LEAD_FRAMES, schedule_from};

    #[test]
    fn the_schedule_follows_queued_transfers() {
        assert_eq!(schedule_from(1_040, 1_000), 1_040);
    }

    #[test]
    fn a_schedule_behind_the_bus_moves_ahead_of_it() {
        assert_eq!(schedule_from(990, 1_000), 1_000 + LEAD_FRAMES);
        assert_eq!(
            schedule_from(1_000 + LEAD_FRAMES - 1, 1_000),
            1_000 + LEAD_FRAMES
        );
    }

    #[test]
    fn the_first_transfer_starts_ahead_of_the_bus() {
        assert_eq!(schedule_from(0, 1_000), 1_000 + LEAD_FRAMES);
    }
}
