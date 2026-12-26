//! The video in the window. A thread moves the changed rows of the newest
//! frame to the GPU and converts it; painting only draws.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use device::Notify;
use device::bars::Area;
use device::picture::{BAND_ROWS, Picture};
use diag::{Sample, Snapshot};
use eframe::egui::epaint::ViewportInPixels;
use eframe::egui::{PaintCallbackInfo, Painter, Rect};
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};

use super::gpu::{Renderer, Uploader};

/// How long the upload thread sleeps between checks of `stop`.
const POLL: Duration = Duration::from_millis(100);

/// Frames that became part of what the window shows. One that is like the frame
/// before it does not count.
#[derive(Default)]
pub struct Painted {
    frames: AtomicU64,
    /// Sum, each from the arrival of the frame to its first painting. The GPU
    /// and the screen come after that.
    latency_us: AtomicU64,
    hidden: Mutex<Option<Instant>>,
}

impl Painted {
    /// The window is hidden now. A frame from before waits until it is seen
    /// again, which says nothing about the latency, so it does not count.
    pub fn hidden(&self) {
        *self.hidden.lock().unwrap() = Some(Instant::now());
    }

    fn count(&self, arrived: Instant) {
        if self.hidden.lock().unwrap().is_some_and(|h| arrived <= h) {
            return;
        }
        let latency = arrived.elapsed().as_micros() as u64;
        self.frames.fetch_add(1, Ordering::Relaxed);
        self.latency_us.fetch_add(latency, Ordering::Relaxed);
    }
}

impl Sample for Painted {
    fn sample(&self, out: &mut Snapshot) {
        out.with("picture", |o| {
            o.counter("painted", self.frames.load(Ordering::Relaxed));
            o.counter("latency_us", self.latency_us.load(Ordering::Relaxed));
            o.ratio("latency_ms", "latency_us", "painted", 1e-3);
        });
    }
}

/// Uploads the frames of one stream. Dropping it stops and joins its thread.
///
/// At most two uploads are ahead of the window, so they cannot pile up while
/// nothing is painted (a hidden window). With one, a frame that arrives while
/// the window waits for the screen would show one change of the screen later.
/// Rows that change meanwhile go up with the next upload.
struct Pump {
    stop: Arc<AtomicBool>,
    uploaded: Arc<Mutex<Uploaded>>,
    /// `seq` of the frame that was last painted.
    painted: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

/// The newest frame that a paint shows.
#[derive(Clone, Copy)]
struct Uploaded {
    seq: u64,
    arrived: Instant,
}

impl Pump {
    /// `repaint` runs after every upload.
    fn start(
        queue: wgpu::Queue,
        mut uploader: Uploader,
        picture: Arc<Picture>,
        repaint: Notify,
    ) -> Pump {
        let stop = Arc::new(AtomicBool::new(false));
        let uploaded = Arc::new(Mutex::new(Uploaded {
            seq: 0,
            arrived: Instant::now(),
        }));
        let painted = Arc::new(AtomicU64::new(0));
        let (st, up, shown) = (stop.clone(), uploaded.clone(), painted.clone());
        let thread = thread::Builder::new()
            .name("upload".into())
            .spawn(move || {
                // `seq` of the newest frame, and of the last two that went up.
                let (mut seen, mut before, mut last) = (0, 0, 0);
                while !st.load(Ordering::Relaxed) {
                    if shown.load(Ordering::Acquire) < before {
                        // Woken by `painted`.
                        thread::park_timeout(POLL);
                        continue;
                    }
                    let Some(mut frame) = picture.wait_newer(seen, POLL) else {
                        continue;
                    };
                    seen = frame.seq;
                    let Some((first, rows)) = span(&frame.take_dirty(), uploader.height()) else {
                        continue;
                    };
                    let arrived = frame.done_at;
                    let written = uploader.write(&frame.data, first, rows);
                    // The session needs it to close, see `Uploader::submit`.
                    drop(frame);
                    let Some(written) = written else {
                        continue;
                    };
                    uploader.submit(&queue, written);
                    (before, last) = (last, seen);
                    *up.lock().unwrap() = Uploaded { seq: seen, arrived };
                    repaint();
                }
            })
            .expect("spawn the upload thread");
        Pump {
            stop,
            uploaded,
            painted,
            thread: Some(thread),
        }
    }

    /// Frame `seq` was painted: the next one may go up.
    fn painted(&self, seq: u64) {
        self.painted.store(seq, Ordering::Release);
        if let Some(t) = &self.thread {
            t.thread().unpark();
        }
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// First row and number of rows from the first to the last changed band.
fn span(dirty: &[bool], height: u32) -> Option<(u32, u32)> {
    let first = dirty.iter().position(|d| *d)? as u32 * BAND_ROWS;
    let end = (dirty.iter().rposition(|d| *d)? as u32 + 1) * BAND_ROWS;
    Some((first, end.min(height) - first))
}

struct Resources {
    renderer: Renderer,
    pump: Pump,
    painted: Arc<Painted>,
}

/// Show `picture` from now on, in place of the stream before it. Goes on
/// counting in `painted`.
pub fn attach(
    gpu: &egui_wgpu::RenderState,
    picture: Arc<Picture>,
    painted: Arc<Painted>,
    repaint: Notify,
) {
    let (renderer, uploader) = Renderer::new(&gpu.device, gpu.target_format, picture.size());
    let pump = Pump::start(gpu.queue.clone(), uploader, picture, repaint);
    let before = {
        let mut egui = gpu.renderer.write();
        let before = egui.callback_resources.remove::<Resources>();
        egui.callback_resources.insert(Resources {
            renderer,
            pump,
            painted,
        });
        before
    };
    // Joins its thread, so not under the lock.
    drop(before);
}

/// Stop uploading and free the GPU memory.
pub fn detach(gpu: &egui_wgpu::RenderState) {
    let before = gpu
        .renderer
        .write()
        .callback_resources
        .remove::<Resources>();
    drop(before);
}

/// Paint the `visible` part of the attached picture, from [`super::view`], into
/// `rect`. Nothing outside `area` is used. `whole`: pixels cover whole pixels of
/// the screen, so they are only repeated.
pub fn paint(painter: &Painter, rect: Rect, area: Area, visible: [f32; 4], whole: bool) {
    let paint = Paint {
        rect,
        area,
        visible,
        whole,
    };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, paint));
}

struct Paint {
    rect: Rect,
    area: Area,
    visible: [f32; 4],
    whole: bool,
}

impl CallbackTrait for Paint {
    /// egui does not go on to `paint` if the system then gives the window nothing
    /// to paint on.
    fn prepare(
        &self,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get::<Resources>() {
            let (scale, window) = (screen.pixels_per_point, screen.size_in_pixels);
            let viewport = ViewportInPixels::from_points(&self.rect, scale, window);
            let size = [viewport.width_px as f32, viewport.height_px as f32];
            r.renderer
                .show(queue, self.area, self.visible, size, self.whole);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _: PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        if let Some(r) = resources.get::<Resources>() {
            let uploaded = *r.pump.uploaded.lock().unwrap();
            if uploaded.seq != r.pump.painted.load(Ordering::Relaxed) {
                r.painted.count(uploaded.arrived);
                r.pump.painted(uploaded.seq);
            }
            r.renderer.draw(pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use device::picture::Publisher;
    use diag::Value;

    use super::super::gpu::{RGB, tests as gpu};
    use super::*;

    #[test]
    fn painting_counts_the_time_since_the_frame_arrived() {
        let painted = Painted::default();
        let ago = Duration::from_millis(5);
        painted.count(Instant::now() - ago);
        painted.count(Instant::now() - ago);
        let mut s = Snapshot::default();
        painted.sample(&mut s);
        assert_eq!(s.get("picture.painted"), Some(&Value::Counter(2)));
        let Some(Value::Counter(latency)) = s.get("picture.latency_us") else {
            panic!("no latency");
        };
        assert!((10_000..1_000_000).contains(latency), "{latency}");
    }

    #[test]
    fn a_frame_that_waited_for_a_hidden_window_does_not_count() {
        let painted = Painted::default();
        let before = Instant::now();
        painted.hidden();
        painted.count(before);
        painted.count(Instant::now());
        let mut s = Snapshot::default();
        painted.sample(&mut s);
        assert_eq!(s.get("picture.painted"), Some(&Value::Counter(1)));
    }

    /// A window of 2 x 2 pixels that shows frames of one grey.
    struct Window {
        device: wgpu::Device,
        queue: wgpu::Queue,
        publisher: Arc<Mutex<Publisher>>,
        uploads: mpsc::Receiver<()>,
        painted: Arc<Painted>,
        resources: CallbackResources,
        paint: Paint,
    }

    const WHITE: u8 = 235;
    const BLACK: u8 = 16;

    impl Window {
        fn new() -> Window {
            let (device, queue) = gpu::device();
            let (publisher, picture) = device::picture::channel(2, 2);
            let (tell, uploads) = mpsc::channel();
            let repaint: Notify = Arc::new(move || {
                let _ = tell.send(());
            });
            let (renderer, uploader) = Renderer::new(&device, RGB, (2, 2));
            let painted = Arc::new(Painted::default());
            let mut resources = CallbackResources::default();
            resources.insert(Resources {
                pump: Pump::start(queue.clone(), uploader, picture.clone(), repaint),
                renderer,
                painted: painted.clone(),
            });
            let paint = Paint {
                rect: Rect::from_min_size(Default::default(), [2.0, 2.0].into()),
                area: picture.whole(),
                visible: [0.0, 0.0, 2.0, 2.0],
                whole: true,
            };
            Window {
                device,
                queue,
                publisher: Arc::new(Mutex::new(publisher)),
                uploads,
                painted,
                resources,
                paint,
            }
        }

        fn publish(&self, luma: u8) {
            publish(&self.publisher, luma);
        }

        fn uploads_within(&self, time: Duration) -> bool {
            self.uploads.recv_timeout(time).is_ok()
        }

        fn prepare(&mut self) -> wgpu::CommandEncoder {
            let screen = ScreenDescriptor {
                size_in_pixels: [2, 2],
                pixels_per_point: 1.0,
            };
            let mut encoder = self.device.create_command_encoder(&Default::default());
            let (device, queue) = (&self.device, &self.queue);
            let resources = &mut self.resources;
            self.paint
                .prepare(device, queue, &screen, &mut encoder, resources);
            encoder
        }

        /// The grey that shows after `prepared`.
        fn paint(&self, prepared: wgpu::CommandEncoder) -> u8 {
            let info = PaintCallbackInfo {
                viewport: self.paint.rect,
                clip_rect: self.paint.rect,
                pixels_per_point: 1.0,
                screen_size_px: [2, 2],
            };
            let seen = gpu::read(&self.device, &self.queue, prepared, (2, 2), |pass| {
                self.paint.paint(info, pass, &self.resources);
            });
            assert_eq!(seen, [seen[0]; 4]);
            seen[0][0]
        }

        fn painted(&self) -> u64 {
            self.painted.frames.load(Ordering::Relaxed)
        }
    }

    fn publish(publisher: &Mutex<Publisher>, luma: u8) {
        let mut frame = [luma, 128].repeat(4);
        publisher.lock().unwrap().publish(&mut frame);
    }

    const LONG: Duration = Duration::from_secs(5);

    #[test]
    fn a_frame_whose_painting_was_dropped_is_painted_the_next_time() {
        let mut window = Window::new();
        window.publish(WHITE);
        assert!(window.uploads_within(LONG));
        // As egui does while the system gives the window nothing to paint on.
        drop(window.prepare());
        let prepared = window.prepare();
        assert_eq!(window.paint(prepared), 255);
        assert_eq!(window.painted(), 1);
        window.publish(BLACK);
        assert!(window.uploads_within(LONG));
    }

    #[test]
    fn a_frame_that_comes_while_the_window_waits_for_the_screen_is_shown() {
        let mut window = Window::new();
        window.publish(WHITE);
        assert!(window.uploads_within(LONG));
        let prepared = window.prepare();
        window.publish(BLACK);
        assert!(window.uploads_within(LONG));
        assert_eq!(window.paint(prepared), 0);
        assert_eq!(window.painted(), 1);
    }

    #[test]
    fn the_video_goes_on_while_an_upload_runs_callbacks() {
        let window = Window::new();
        let publisher = window.publisher.clone();
        let (tell, ended) = mpsc::channel();
        // Runs on the thread that submits next, like the one for a lost device.
        window.queue.submit([]);
        window.queue.on_submitted_work_done(move || {
            let video = thread::spawn(move || publish(&publisher, BLACK));
            let started = Instant::now();
            while !video.is_finished() && started.elapsed() < LONG {
                thread::sleep(Duration::from_millis(1));
            }
            let _ = tell.send(video.is_finished());
        });
        window.publish(WHITE);
        assert_eq!(ended.recv_timeout(2 * LONG), Ok(true));
    }

    #[test]
    fn uploads_stop_while_nothing_is_painted() {
        let mut window = Window::new();
        for luma in [WHITE, BLACK] {
            window.publish(luma);
            assert!(window.uploads_within(LONG));
        }
        let grey = 126;
        window.publish(grey);
        assert!(!window.uploads_within(Duration::from_millis(300)));
        let prepared = window.prepare();
        // The third may go up between the paint and its submit.
        assert!([0, 128].contains(&window.paint(prepared)));
        assert!(window.uploads_within(LONG));
    }

    #[test]
    fn a_picture_is_made_smaller_for_the_pixels_of_the_screen() {
        let (device, queue) = gpu::device();
        let area = Area {
            x: 0,
            y: 0,
            width: 12,
            height: 24,
        };
        let frame: Vec<u8> = (0..12 * 24)
            .flat_map(|i| [if i % 5 == 0 { 235 } else { 16 }, 128])
            .collect();
        let (renderer, mut uploader) = Renderer::new(&device, RGB, (12, 24));
        gpu::upload(&mut uploader, &queue, &frame, 0, 24);
        let mut resources = CallbackResources::default();
        resources.insert(Resources {
            renderer,
            pump: Pump {
                stop: Arc::default(),
                uploaded: Arc::new(Mutex::new(Uploaded {
                    seq: 1,
                    arrived: Instant::now(),
                })),
                painted: Arc::default(),
                thread: None,
            },
            painted: Arc::default(),
        });
        // 8 x 8 pixels.
        let rect = Rect::from_min_size(Default::default(), [4.0, 4.0].into());
        let paint = Paint {
            rect,
            area,
            visible: [0.0, 0.0, 12.0, 24.0],
            whole: false,
        };
        let screen = ScreenDescriptor {
            size_in_pixels: [8, 8],
            pixels_per_point: 2.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        paint.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
        let info = PaintCallbackInfo {
            viewport: rect,
            clip_rect: rect,
            pixels_per_point: 2.0,
            screen_size_px: [8, 8],
        };
        let seen = gpu::read(&device, &queue, encoder, (8, 8), |pass| {
            paint.paint(info, pass, &resources);
        });
        assert_eq!(seen, gpu::render(&frame, (12, 24), area, (8, 8)));
    }

    #[test]
    fn the_span_runs_from_the_first_to_the_last_changed_band() {
        assert_eq!(span(&[false, false], 32), None);
        assert_eq!(span(&[false, true, false, true], 64), Some((16, 48)));
        // The last band is cut off at the height of the frame.
        assert_eq!(span(&[true, true], 20), Some((0, 20)));
    }
}
