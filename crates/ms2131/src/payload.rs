//! Frame assembly from UVC payloads (one bulk transfer = one payload: a 2..12
//! byte header, then data).

/// Header bit 0: frame id, toggles between frames.
const FID: u8 = 0x01;
/// Header bit 1: end of frame.
const EOF: u8 = 0x02;
/// Header bit 2: a 4-byte presentation time stamp follows the two fixed bytes.
const PTS: u8 = 0x04;
/// Header bit 3: a 6-byte source clock reference (32-bit STC, 11-bit SOF) follows.
const SCR: u8 = 0x08;
/// Header bit 6: the device flagged an error in this frame.
const ERR: u8 = 0x40;
/// Header bit 7: end of header; always set in a payload header.
const EOH: u8 = 0x80;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub payloads: u64,
    pub frames: u64,
    pub bad_headers: u64,
    /// Frames dropped for a size mismatch or the error bit.
    pub dropped: u64,
    /// Sum of PTS steps between consecutive frames that carried one, in
    /// device clock ticks; `pts_steps` counts the steps.
    pub pts_ticks: u64,
    pub pts_steps: u64,
    /// Sums of the SCR STC and SOF steps between those frames: STC in device
    /// clock ticks, SOF in bus frame numbers (11 bits).
    pub stc_ticks: u64,
    pub sof_steps: u64,
}

/// How many bytes a complete frame has.
#[derive(Clone, Copy, Debug)]
pub enum Length {
    Exactly(usize),
    UpTo(usize),
}

pub struct Assembler {
    length: Length,
    /// What came of the current frame.
    frame: Vec<u8>,
    overflow: bool,
    err: bool,
    fid: Option<u8>,
    /// PTS and SCR (STC, SOF) of the first payload of the current frame
    /// that carried them, then of the last closed frame.
    frame_pts: Option<u32>,
    frame_scr: Option<(u32, u16)>,
    last_pts: Option<u32>,
    last_scr: Option<(u32, u16)>,
    pub stats: Stats,
}

impl Assembler {
    pub fn new(length: Length) -> Self {
        Assembler {
            length,
            frame: Vec::new(),
            overflow: false,
            err: false,
            fid: None,
            frame_pts: None,
            frame_scr: None,
            last_pts: None,
            last_scr: None,
            stats: Stats::default(),
        }
    }

    /// Feed one payload. `on_frame` gets each complete frame; it may swap the
    /// buffer for any other.
    pub fn feed(&mut self, payload: &[u8], on_frame: &mut impl FnMut(&mut Vec<u8>)) {
        self.stats.payloads += 1;
        let hl = payload.first().map_or(0, |&b| usize::from(b));
        if payload.len() < 2
            || !(2..=12).contains(&hl)
            || hl > payload.len()
            || payload[1] & EOH == 0
        {
            self.stats.bad_headers += 1;
            return;
        }
        let info = payload[1];
        let fid = info & FID;
        if self.fid.is_some_and(|prev| prev != fid) {
            self.close(on_frame);
        }
        self.fid = Some(fid);
        self.err |= info & ERR != 0;
        self.read_clocks(info, &payload[2..hl]);

        let data = &payload[hl..];
        let (Length::Exactly(most) | Length::UpTo(most)) = self.length;
        if self.frame.len() + data.len() > most {
            self.overflow = true;
        } else {
            self.frame.extend_from_slice(data);
        }
        if info & EOF != 0 {
            self.close(on_frame);
        }
    }

    /// Feed one bulk transfer holding consecutive payloads. Every payload but
    /// the last in a transfer is exactly `payload_size` bytes: a shorter one ends
    /// with a short packet, which ends the transfer.
    pub fn feed_transfer(
        &mut self,
        data: &[u8],
        payload_size: usize,
        on_frame: &mut impl FnMut(&mut Vec<u8>),
    ) {
        for payload in data.chunks(payload_size.max(1)) {
            self.feed(payload, on_frame);
        }
    }

    /// Keep the first PTS and SCR of the frame from the optional header fields.
    fn read_clocks(&mut self, info: u8, mut fields: &[u8]) {
        if info & PTS != 0 {
            let Some((pts, rest)) = fields.split_first_chunk::<4>() else {
                return;
            };
            self.frame_pts.get_or_insert(u32::from_le_bytes(*pts));
            fields = rest;
        }
        if info & SCR != 0
            && let Some((stc, rest)) = fields.split_first_chunk::<4>()
            && let Some((sof, _)) = rest.split_first_chunk::<2>()
        {
            self.frame_scr
                .get_or_insert((u32::from_le_bytes(*stc), u16::from_le_bytes(*sof) & 0x7FF));
        }
    }

    /// Add the clock steps from the last closed frame to this one.
    fn step_clocks(&mut self) {
        if let Some(pts) = self.frame_pts.take()
            && let Some(last) = self.last_pts.replace(pts)
        {
            self.stats.pts_ticks += u64::from(pts.wrapping_sub(last));
            self.stats.pts_steps += 1;
        }
        if let Some((stc, sof)) = self.frame_scr.take()
            && let Some((last_stc, last_sof)) = self.last_scr.replace((stc, sof))
        {
            self.stats.stc_ticks += u64::from(stc.wrapping_sub(last_stc));
            self.stats.sof_steps += u64::from(sof.wrapping_sub(last_sof) & 0x7FF);
        }
    }

    /// End the current frame: emit it if it has its length and is unflagged.
    /// A frame with no data since the last close (EOF followed by a FID
    /// toggle) is not a frame.
    fn close(&mut self, on_frame: &mut impl FnMut(&mut Vec<u8>)) {
        if self.frame.is_empty() && !self.overflow && !self.err {
            return;
        }
        self.step_clocks();
        let complete = match self.length {
            Length::Exactly(bytes) => self.frame.len() == bytes,
            Length::UpTo(_) => !self.frame.is_empty(),
        };
        if complete && !self.overflow && !self.err {
            self.stats.frames += 1;
            on_frame(&mut self.frame);
        } else {
            self.stats.dropped += 1;
        }
        self.frame.clear();
        self.overflow = false;
        self.err = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(info: u8, data: &[u8]) -> Vec<u8> {
        let mut p = vec![12, EOH | info, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        p.extend_from_slice(data);
        p
    }

    fn run(frame_bytes: usize, payloads: &[Vec<u8>]) -> (Vec<Vec<u8>>, Stats) {
        let mut a = Assembler::new(Length::Exactly(frame_bytes));
        let mut out = Vec::new();
        for p in payloads {
            a.feed(p, &mut |f: &mut Vec<u8>| out.push(f.clone()));
        }
        (out, a.stats)
    }

    #[test]
    fn fid_toggle_closes_the_previous_frame() {
        let (frames, stats) = run(
            6,
            &[
                payload(0, &[1, 2]),
                payload(0, &[3, 4]),
                payload(0, &[5, 6]),
                payload(FID, &[7]),
            ],
        );
        assert_eq!(frames, vec![vec![1, 2, 3, 4, 5, 6]]);
        assert_eq!((stats.payloads, stats.frames), (4, 1));
    }

    #[test]
    fn eof_closes_the_frame_at_once() {
        let (frames, _) = run(4, &[payload(0, &[1, 2]), payload(EOF, &[3, 4])]);
        assert_eq!(frames, vec![vec![1, 2, 3, 4]]);
    }

    #[test]
    fn eof_then_toggle_does_not_emit_twice() {
        let (frames, stats) = run(2, &[payload(EOF, &[1, 2]), payload(FID | EOF, &[3, 4])]);
        assert_eq!(frames, vec![vec![1, 2], vec![3, 4]]);
        assert_eq!(stats.dropped, 0);
    }

    #[test]
    fn short_long_and_flagged_frames_are_dropped() {
        let (frames, stats) = run(
            4,
            &[
                payload(EOF, &[1, 2, 3]),             // short
                payload(FID | EOF, &[1, 2, 3, 4, 5]), // long
                payload(EOF | ERR, &[1, 2, 3, 4]),    // error bit
                payload(FID | EOF, &[9, 8, 7, 6]),
            ],
        );
        assert_eq!(frames, vec![vec![9, 8, 7, 6]]);
        assert_eq!(stats.dropped, 3);
    }

    #[test]
    fn frames_of_any_length_end_with_their_data() {
        let mut a = Assembler::new(Length::UpTo(4));
        let mut out = Vec::new();
        for p in [
            payload(EOF, &[1, 2]),
            payload(FID, &[3]),
            payload(FID | EOF, &[4, 5, 6]),
            payload(EOF, &[1, 2, 3, 4, 5]),       // long
            payload(FID | EOF | ERR, &[1, 2, 3]), // error bit
            payload(EOF, &[7]),
            payload(FID | EOF, &[]), // nothing in it
        ] {
            // As a consumer that keeps the buffer and gives an older one.
            a.feed(&p, &mut |f: &mut Vec<u8>| {
                out.push(std::mem::replace(f, vec![9; 3]))
            });
        }
        assert_eq!(out, [vec![1, 2], vec![3, 4, 5, 6], vec![7]]);
        assert_eq!((a.stats.frames, a.stats.dropped), (3, 2));
    }

    #[test]
    fn a_transfer_splits_at_the_payload_size() {
        // Payload size 14: 12-byte header + 2 bytes; the last payload is short.
        let mut transfer = payload(0, &[1, 2]);
        transfer.extend(payload(0, &[3, 4]));
        transfer.extend(payload(EOF, &[5]));
        let mut a = Assembler::new(Length::Exactly(5));
        let mut out = Vec::new();
        a.feed_transfer(&transfer, 14, &mut |f: &mut Vec<u8>| out.push(f.clone()));
        assert_eq!(out, vec![vec![1, 2, 3, 4, 5]]);
        assert_eq!(a.stats.payloads, 3);
    }

    /// A payload with PTS and SCR, as the MS2131 sends them.
    fn timed(info: u8, pts: u32, stc: u32, sof: u16, data: &[u8]) -> Vec<u8> {
        let mut p = vec![12, EOH | PTS | SCR | info];
        p.extend(pts.to_le_bytes());
        p.extend(stc.to_le_bytes());
        p.extend(sof.to_le_bytes());
        p.extend_from_slice(data);
        p
    }

    #[test]
    fn pts_steps_are_summed_per_frame() {
        let (_, stats) = run(
            2,
            &[
                timed(0, 1000, 10, 1, &[1]),
                timed(EOF, 1000, 99, 2, &[2]), // later payloads of a frame do not count
                timed(FID | EOF, 3000, 2010, 3, &[3, 4]),
                timed(EOF, 5500, 4510, 5, &[5]), // dropped (short), still a device frame
            ],
        );
        assert_eq!((stats.pts_ticks, stats.pts_steps), (4500, 2));
        assert_eq!((stats.stc_ticks, stats.sof_steps), (4500, 4));
    }

    #[test]
    fn clock_steps_wrap() {
        let (_, stats) = run(
            1,
            &[
                timed(EOF, 0xFFFF_FF00, 0xFFFF_FFF0, 2047, &[1]),
                timed(FID | EOF, 0x100, 0x10, 1, &[2]),
            ],
        );
        assert_eq!(
            (stats.pts_ticks, stats.stc_ticks, stats.sof_steps),
            (0x200, 0x20, 2)
        );
    }

    #[test]
    fn frames_without_timestamps_add_no_steps() {
        let (_, stats) = run(1, &[payload(EOF, &[1]), payload(FID | EOF, &[2])]);
        assert_eq!((stats.pts_steps, stats.sof_steps), (0, 0));
    }

    #[test]
    fn bad_headers_are_skipped() {
        let mut no_eoh = payload(0, &[1, 2]);
        no_eoh[1] &= !EOH;
        let (frames, stats) = run(2, &[vec![], vec![40, EOH], no_eoh, payload(EOF, &[5, 6])]);
        assert_eq!(frames, vec![vec![5, 6]]);
        assert_eq!(stats.bad_headers, 3);
    }
}
