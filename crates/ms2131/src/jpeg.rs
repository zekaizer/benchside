//! JPEG pictures as packed YUY2, for a device that does not send YUY2 itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::options::DecoderOptions;

/// Pictures that came complete and still were not shown.
#[derive(Default)]
pub struct Losses {
    /// Not a whole JPEG picture of the size of the mode.
    pub unreadable: AtomicU64,
    /// Came while another one was still waiting for the decoder.
    pub late: AtomicU64,
}

/// Decodes on a thread of its own, so that the USB transfers do not wait.
/// Dropping it joins the thread.
pub struct Decoding {
    /// `None` only while it is dropped.
    jpegs: Option<SyncSender<Vec<u8>>>,
    /// Buffers to fill again.
    spent: Receiver<Vec<u8>>,
    losses: Arc<Losses>,
    thread: Option<JoinHandle<()>>,
}

impl Decoding {
    /// `on_frame` gets every picture of `width` x `height` as packed YUY2, and
    /// may swap the buffer for another of the same length.
    pub fn start(
        width: usize,
        height: usize,
        losses: Arc<Losses>,
        mut on_frame: impl FnMut(&mut Vec<u8>) + Send + 'static,
    ) -> Decoding {
        let (jpegs, inbox) = mpsc::sync_channel::<Vec<u8>>(1);
        let (give_back, spent) = mpsc::channel();
        let counted = losses.clone();
        let thread = thread::Builder::new()
            .name("jpeg".into())
            .spawn(move || {
                let mut decoder = Decoder::default();
                let mut yuy2 = vec![0; width * height * 2];
                for jpeg in inbox {
                    match decoder.decode(&jpeg, width, height, &mut yuy2) {
                        Ok(()) => on_frame(&mut yuy2),
                        Err(error) => {
                            counted.unreadable.fetch_add(1, Ordering::Relaxed);
                            tracing::debug!(target: "video", error, "unreadable picture");
                        }
                    }
                    let _ = give_back.send(jpeg);
                }
            })
            .expect("spawn the JPEG thread");
        Decoding {
            jpegs: Some(jpegs),
            spent,
            losses,
            thread: Some(thread),
        }
    }

    /// Hand over `jpeg` without waiting; it comes back as another buffer.
    pub fn feed(&mut self, jpeg: &mut Vec<u8>) {
        let next = self.spent.try_recv().unwrap_or_default();
        let full = std::mem::replace(jpeg, next);
        let jpegs = self.jpegs.as_ref().expect("only a drop takes it");
        if let Err(TrySendError::Full(back) | TrySendError::Disconnected(back)) =
            jpegs.try_send(full)
        {
            self.losses.late.fetch_add(1, Ordering::Relaxed);
            *jpeg = back;
        }
    }
}

impl Drop for Decoding {
    fn drop(&mut self) {
        self.jpegs = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Default)]
struct Decoder {
    /// Y, Cb and Cr of the last picture.
    planes: [Vec<u8>; 3],
}

impl Decoder {
    /// Fill `yuy2` with the picture `jpeg`, which has to be `width` x `height`.
    /// The levels stay as they are: the chip encodes those of its YUY2, not the
    /// wider ones of JFIF. After an error, `yuy2` is as before.
    fn decode(
        &mut self,
        jpeg: &[u8],
        width: usize,
        height: usize,
        yuy2: &mut [u8],
    ) -> Result<(), String> {
        // Not strict, it fills up a picture that lost data on the way.
        let options = DecoderOptions::default().set_strict_mode(true);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
        decoder.decode_headers().map_err(|e| e.to_string())?;
        let mut raw = decoder.raw_output();
        let layout = raw.layout().ok_or("no picture in it")?;
        let [luma, cb, cr, _] = layout;
        if raw.num_components() != Some(3) || (luma.width, luma.height) != (width, height) {
            return Err(format!("{}x{} of another kind", luma.width, luma.height));
        }
        // As wide as the luma or half of it; as high or half of it.
        let across = width.div_ceil(cb.width);
        let down = height.div_ceil(cb.height);
        if (cb.width, cb.height) != (cr.width, cr.height) || across > 2 || down > 2 {
            return Err(format!("chroma of {}x{}", cb.width, cb.height));
        }
        for (plane, info) in self.planes.iter_mut().zip(&layout) {
            plane.resize(info.byte_size, 0);
        }
        let mut planes = self.planes.each_mut().map(Vec::as_mut_slice);
        raw.decode_into_planes(&mut planes)
            .map_err(|e| e.to_string())?;

        let [y, u, v] = &self.planes;
        for (row, out) in yuy2.chunks_exact_mut(width * 2).enumerate() {
            let y = &y[row * luma.stride..][..width];
            let u = &u[row / down * cb.stride..][..cb.width];
            let v = &v[row / down * cr.stride..][..cr.width];
            let y = y.as_chunks::<2>().0;
            match across {
                1 => {
                    // The chroma of the first pixel of every pair.
                    let first = |c: &[u8; 2]| c[0];
                    let u = u.as_chunks::<2>().0.iter().map(first);
                    pack(out, y, u, v.as_chunks::<2>().0.iter().map(first));
                }
                _ => pack(out, y, u.iter().copied(), v.iter().copied()),
            }
        }
        Ok(())
    }
}

/// One row of YUY2 from the luma and the chroma of its pairs of pixels.
fn pack(
    out: &mut [u8],
    luma: &[[u8; 2]],
    u: impl Iterator<Item = u8>,
    v: impl Iterator<Item = u8>,
) {
    let pairs = out.as_chunks_mut::<4>().0.iter_mut().zip(luma);
    for ((out, y), (u, v)) in pairs.zip(u.zip(v)) {
        *out = [y[0], u, y[1], v];
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// Flat quarters of 32 x 16: black, white, red, blue.
    const QUARTERS: [(&str, &[u8]); 3] = [
        ("4:4:4", include_bytes!("jpeg/quarters-444.jpg")),
        ("4:2:2", include_bytes!("jpeg/quarters-422.jpg")),
        ("4:2:0", include_bytes!("jpeg/quarters-420.jpg")),
    ];
    const W: usize = 64;
    const H: usize = 32;

    fn decode(jpeg: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
        let mut yuy2 = vec![0; width * height * 2];
        Decoder::default()
            .decode(jpeg, width, height, &mut yuy2)
            .map(|()| yuy2)
    }

    #[test]
    fn the_levels_stay_as_they_are() {
        for (sampling, jpeg) in QUARTERS {
            let yuy2 = decode(jpeg, W, H).unwrap();
            // Y, U and V of each quarter.
            for (x, y, expected) in [
                (0, 0, [0, 128, 128]),
                (32, 0, [255, 128, 128]),
                (0, 16, [76, 85, 255]),
                (32, 16, [29, 255, 107]),
            ] {
                // All of the corners, so that neither rows nor columns are swapped.
                for (dx, dy) in [(0, 0), (30, 0), (0, 15), (30, 15)] {
                    let at = ((y + dy) * W + x + dx) * 2;
                    let [y0, u, y1, v] = yuy2[at..at + 4].try_into().unwrap();
                    for (got, want) in [(y0, 0), (y1, 0), (u, 1), (v, 2)] {
                        let want: u8 = expected[want];
                        assert!(
                            got.abs_diff(want) <= 2,
                            "{sampling} at {},{}: {got} for {want}",
                            x + dx,
                            y + dy
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_picture_of_another_size_is_refused() {
        let jpeg = QUARTERS[1].1;
        for (width, height) in [(W, H / 2), (W / 2, H), (W, H * 2)] {
            assert!(decode(jpeg, width, height).is_err(), "{width}x{height}");
        }
    }

    #[test]
    fn what_is_cut_off_or_no_jpeg_is_refused() {
        let jpeg = QUARTERS[1].1;
        for jpeg in [&jpeg[..jpeg.len() * 3 / 4], &jpeg[..100], &[], &[0; 64]] {
            assert!(decode(jpeg, W, H).is_err(), "{} bytes", jpeg.len());
        }
    }

    #[test]
    fn a_picture_with_a_gap_is_refused() {
        const GAP: usize = 16;
        for (sampling, jpeg) in QUARTERS {
            let header = jpeg.windows(2).position(|m| m == [0xFF, 0xDA]).unwrap();
            // The rest is the scan and EOI.
            for at in header + 14..=jpeg.len() - 2 - GAP {
                let jpeg = [&jpeg[..at], &jpeg[at + GAP..]].concat();
                assert!(decode(&jpeg, W, H).is_err(), "{sampling} without {at}");
            }
        }
    }

    /// A panic would end the stream without a reason.
    #[test]
    fn damaged_pictures_do_not_panic() {
        let rounds = std::env::var("ROUNDS").map_or(2_000, |n| n.parse().unwrap());
        let mut seed = 1u32;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as usize % below
        };
        let mut decoder = Decoder::default();
        let mut yuy2 = vec![0; W * H * 2];
        for round in 0..rounds {
            let mut jpeg = QUARTERS[round % 3].1.to_vec();
            for _ in 0..=random(4) {
                let at = random(jpeg.len());
                jpeg[at] = random(256) as u8;
            }
            let _ = decoder.decode(&jpeg, W, H, &mut yuy2);
        }
    }

    /// Cameras leave out the Huffman tables if they are the usual ones, and fill
    /// up the end.
    #[test]
    fn a_picture_without_huffman_tables_and_with_a_filled_end_is_read() {
        let (_, jpeg) = QUARTERS[1];
        let mut bare = jpeg[..2].to_vec();
        let mut rest = &jpeg[2..];
        while rest[1] != 0xDA {
            let len = 2 + usize::from(u16::from_be_bytes([rest[2], rest[3]]));
            if rest[1] != 0xC4 {
                bare.extend(&rest[..len]);
            }
            rest = &rest[len..];
        }
        bare.extend(rest);
        assert!(bare.len() < jpeg.len());
        bare.extend([0; 100]);
        assert!(decode(&bare, W, H).unwrap() == decode(jpeg, W, H).unwrap());
    }

    #[test]
    fn pictures_are_handed_on_and_bad_ones_counted() {
        let losses = Arc::<Losses>::default();
        let (shown, frames) = mpsc::channel();
        let mut decoding = Decoding::start(W, H, losses.clone(), move |frame| {
            shown.send(frame.clone()).unwrap();
        });
        let (_, good) = QUARTERS[1];
        decoding.feed(&mut good.to_vec());
        let first = frames.recv_timeout(Duration::from_secs(5));
        assert!(first.unwrap() == decode(good, W, H).unwrap());
        decoding.feed(&mut good[..100].to_vec());
        drop(decoding);
        assert!(frames.try_recv().is_err());
        let count = |c: &AtomicU64| c.load(Ordering::Relaxed);
        assert_eq!((count(&losses.unreadable), count(&losses.late)), (1, 0));
    }

    #[test]
    fn feeding_does_not_wait_for_a_slow_consumer() {
        let losses = Arc::<Losses>::default();
        let (go, wait) = mpsc::channel::<()>();
        let (shown, frames) = mpsc::channel();
        let mut decoding = Decoding::start(W, H, losses.clone(), move |_| {
            shown.send(()).unwrap();
            let _ = wait.recv();
        });
        let (_, good) = QUARTERS[1];
        decoding.feed(&mut good.to_vec());
        // The first is being shown, the second waits, the others are late.
        assert!(frames.recv_timeout(Duration::from_secs(5)).is_ok());
        for _ in 0..4 {
            decoding.feed(&mut good.to_vec());
        }
        assert_eq!(losses.late.load(Ordering::Relaxed), 3);
        drop(go);
        drop(decoding);
        assert_eq!(frames.try_iter().count(), 1);
    }
}
