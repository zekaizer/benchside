//! UVC 1.x video-streaming descriptors (class-specific, `CS_INTERFACE`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Yuy2,
    Mjpeg,
    /// An uncompressed format other than YUY2.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamingFrame {
    pub kind: FrameKind,
    pub format_index: u8,
    pub frame_index: u8,
    pub width: u16,
    pub height: u16,
    /// 100 ns units.
    pub default_interval: u32,
    /// Discrete intervals, or `[min, max]` for a continuous range; 100 ns units.
    pub intervals: Vec<u32>,
}

/// Frames described by the class-specific descriptors that follow a
/// video-streaming interface descriptor. Frames belong to the format
/// descriptor before them.
pub fn parse_frames(descriptors: &[u8]) -> Vec<StreamingFrame> {
    const CS_INTERFACE: u8 = 0x24;
    const FORMAT_UNCOMPRESSED: u8 = 0x04;
    const FRAME_UNCOMPRESSED: u8 = 0x05;
    const FORMAT_MJPEG: u8 = 0x06;
    const FRAME_MJPEG: u8 = 0x07;

    let u16le = |d: &[u8], i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
    let u32le = |d: &[u8], i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);

    let mut frames = Vec::new();
    let mut format: Option<(FrameKind, u8)> = None;
    let mut rest = descriptors;
    while rest.len() >= 2 {
        let len = usize::from(rest[0]);
        if len < 2 || len > rest.len() {
            break;
        }
        let (d, next) = rest.split_at(len);
        rest = next;
        if d[1] != CS_INTERFACE || len < 4 {
            continue;
        }
        match d[2] {
            FORMAT_UNCOMPRESSED if len >= 21 => {
                let kind = if &d[5..9] == b"YUY2" {
                    FrameKind::Yuy2
                } else {
                    FrameKind::Other
                };
                format = Some((kind, d[3]));
            }
            FORMAT_MJPEG => format = Some((FrameKind::Mjpeg, d[3])),
            FRAME_UNCOMPRESSED | FRAME_MJPEG if len >= 26 => {
                let Some((kind, format_index)) = format else {
                    continue;
                };
                let n = usize::from(d[25]);
                let count = if n == 0 { 2 } else { n };
                if len < 26 + 4 * count {
                    continue;
                }
                frames.push(StreamingFrame {
                    kind,
                    format_index,
                    frame_index: d[3],
                    width: u16le(d, 5),
                    height: u16le(d, 7),
                    default_interval: u32le(d, 21),
                    intervals: (0..count).map(|i| u32le(d, 26 + 4 * i)).collect(),
                });
            }
            _ => {}
        }
    }
    frames
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const YUY2_GUID: [u8; 16] = [
        0x59, 0x55, 0x59, 0x32, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B,
        0x71,
    ];

    fn format_uncompressed(index: u8, guid: [u8; 16], frames: u8) -> Vec<u8> {
        let mut d = vec![27, 0x24, 0x04, index, frames];
        d.extend_from_slice(&guid);
        d.extend_from_slice(&[16, 1, 0, 0, 0, 0]);
        d
    }

    fn format_mjpeg(index: u8, frames: u8) -> Vec<u8> {
        vec![11, 0x24, 0x06, index, frames, 0, 1, 0, 0, 0, 0]
    }

    pub(crate) fn frame(subtype: u8, index: u8, w: u16, h: u16, intervals: &[u32]) -> Vec<u8> {
        let mut d = vec![0, 0x24, subtype, index, 0];
        d.extend_from_slice(&w.to_le_bytes());
        d.extend_from_slice(&h.to_le_bytes());
        d.extend_from_slice(&[0; 12]); // min/max bit rate, max frame buffer size
        d.extend_from_slice(&intervals[0].to_le_bytes());
        d.push(intervals.len() as u8);
        for i in intervals {
            d.extend_from_slice(&i.to_le_bytes());
        }
        d[0] = d.len() as u8;
        d
    }

    /// The MS2131 SuperSpeed layout: YUY2 (index 2) described before MJPEG (index 1).
    pub(crate) fn ms2131_like() -> Vec<u8> {
        let mut d = vec![14, 0x24, 0x01, 2, 0, 0, 0x83, 0, 1, 0, 0, 0, 1, 0]; // VS_INPUT_HEADER
        d.extend(format_uncompressed(2, YUY2_GUID, 2));
        d.extend(frame(0x05, 1, 1920, 1080, &[166_666, 200_000, 333_333]));
        d.extend(frame(0x05, 2, 1280, 720, &[166_666]));
        d.extend(format_mjpeg(1, 1));
        d.extend(frame(0x07, 1, 1920, 1080, &[166_666, 333_333]));
        d.extend([6, 0x24, 0x0D, 1, 1, 4]); // VS_COLORFORMAT
        d
    }

    #[test]
    fn frames_follow_their_format() {
        let f = parse_frames(&ms2131_like());
        assert_eq!(f.len(), 3);
        assert_eq!(
            f[0],
            StreamingFrame {
                kind: FrameKind::Yuy2,
                format_index: 2,
                frame_index: 1,
                width: 1920,
                height: 1080,
                default_interval: 166_666,
                intervals: vec![166_666, 200_000, 333_333],
            }
        );
        assert_eq!(
            (f[1].kind, f[1].frame_index, f[1].width, f[1].height),
            (FrameKind::Yuy2, 2, 1280, 720)
        );
        assert_eq!(
            (f[2].kind, f[2].format_index, f[2].frame_index),
            (FrameKind::Mjpeg, 1, 1)
        );
    }

    #[test]
    fn other_uncompressed_formats_are_not_yuy2() {
        let mut guid = YUY2_GUID;
        guid[..4].copy_from_slice(b"NV12");
        let mut d = format_uncompressed(1, guid, 1);
        d.extend(frame(0x05, 1, 640, 480, &[333_333]));
        assert_eq!(parse_frames(&d)[0].kind, FrameKind::Other);
    }

    #[test]
    fn continuous_intervals_keep_min_and_max() {
        let mut d = format_mjpeg(1, 1);
        let mut f = frame(0x07, 1, 640, 480, &[166_666]);
        f[25] = 0; // bFrameIntervalType 0: dwMin, dwMax, dwStep follow
        f.truncate(26);
        for v in [166_666u32, 1_000_000, 166_666] {
            f.extend_from_slice(&v.to_le_bytes());
        }
        f[0] = f.len() as u8;
        d.extend(f);
        assert_eq!(parse_frames(&d)[0].intervals, vec![166_666, 1_000_000]);
    }

    #[test]
    fn truncated_descriptors_end_parsing() {
        let mut d = ms2131_like();
        d.truncate(d.len() - 20);
        let f = parse_frames(&d);
        assert_eq!(f.len(), 2);
    }
}
