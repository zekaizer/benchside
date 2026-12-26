//! The video in the window. A thread moves the changed rows of the newest
//! frame to the GPU; painting only converts and draws.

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
/// At most one upload is ahead of the window: the thread waits until the last
/// one was converted, so uploads cannot pile up while nothing is painted (a
/// hidden window). Rows that change meanwhile go up with the next upload.
struct Pump {
    stop: Arc<AtomicBool>,
    /// `seq` of the newest frame in the texture.
    uploaded: Arc<AtomicU64>,
    /// When that frame arrived.
    arrived: Arc<Mutex<Instant>>,
    /// `seq` of the frame that was last converted.
    converted: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Pump {
    /// `repaint` runs after every upload.
    fn start(
        queue: wgpu::Queue,
        uploader: Uploader,
        picture: Arc<Picture>,
        repaint: Notify,
    ) -> Pump {
        let stop = Arc::new(AtomicBool::new(false));
        let uploaded = Arc::new(AtomicU64::new(0));
        let arrived = Arc::new(Mutex::new(Instant::now()));
        let converted = Arc::new(AtomicU64::new(0));
        let (st, up, conv) = (stop.clone(), uploaded.clone(), converted.clone());
        let arrival = arrived.clone();
        let thread = thread::Builder::new()
            .name("upload".into())
            .spawn(move || {
                let (mut seen, mut waiting_for) = (0, 0);
                while !st.load(Ordering::Relaxed) {
                    if conv.load(Ordering::Acquire) != waiting_for {
                        // Woken by `converted`.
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
                    uploader.upload(&queue, &frame.data, first, rows);
                    *arrival.lock().unwrap() = frame.done_at;
                    drop(frame);
                    waiting_for = seen;
                    up.store(seen, Ordering::Release);
                    repaint();
                }
            })
            .expect("spawn the upload thread");
        Pump {
            stop,
            uploaded,
            arrived,
            converted,
            thread: Some(thread),
        }
    }

    /// Frame `seq` was converted: the next one may go up.
    fn converted(&self, seq: u64) {
        self.converted.store(seq, Ordering::Release);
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
    /// `seq` of the frame that the newest `prepare` found in the texture.
    prepared: AtomicU64,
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
    let renderer = Renderer::new(&gpu.device, gpu.target_format, picture.size());
    let pump = Pump::start(gpu.queue.clone(), renderer.uploader(), picture, repaint);
    let before = {
        let mut egui = gpu.renderer.write();
        let before = egui.callback_resources.remove::<Resources>();
        egui.callback_resources.insert(Resources {
            renderer,
            pump,
            prepared: AtomicU64::new(0),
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
    /// What is encoded here may be dropped: egui does so if the system then gives
    /// the window nothing to paint on. Only `paint` tells that it is used.
    fn prepare(
        &self,
        _: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get::<Resources>() {
            let uploaded = r.pump.uploaded.load(Ordering::Acquire);
            if uploaded != r.pump.converted.load(Ordering::Relaxed) {
                r.renderer.convert(encoder);
            }
            r.prepared.store(uploaded, Ordering::Relaxed);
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
            let prepared = r.prepared.load(Ordering::Relaxed);
            if prepared != r.pump.converted.load(Ordering::Relaxed) {
                // Before the next upload, which sets another time.
                r.painted.count(*r.pump.arrived.lock().unwrap());
                r.pump.converted(prepared);
            }
            r.renderer.draw(pass);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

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

    #[test]
    fn a_frame_whose_painting_was_dropped_is_painted_the_next_time() {
        let (device, queue) = gpu::device();
        let (mut publisher, picture) = device::picture::channel(2, 2);
        publisher.publish(&mut [235, 128].repeat(4));
        let (tell, uploaded) = mpsc::channel();
        let renderer = Renderer::new(&device, RGB, (2, 2));
        let repaint: Notify = Arc::new(move || {
            let _ = tell.send(());
        });
        let painted = Arc::new(Painted::default());
        let mut resources = CallbackResources::default();
        resources.insert(Resources {
            pump: Pump::start(queue.clone(), renderer.uploader(), picture.clone(), repaint),
            renderer,
            prepared: AtomicU64::new(0),
            painted: painted.clone(),
        });
        let second = Duration::from_secs(1);
        uploaded.recv_timeout(10 * second).expect("an upload");
        let rect = Rect::from_min_size(Default::default(), [2.0, 2.0].into());
        let paint = Paint {
            rect,
            area: picture.whole(),
            visible: [0.0, 0.0, 2.0, 2.0],
            whole: true,
        };
        let screen = ScreenDescriptor {
            size_in_pixels: [2, 2],
            pixels_per_point: 1.0,
        };
        let mut prepare = || {
            let mut encoder = device.create_command_encoder(&Default::default());
            paint.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
            encoder
        };
        // As egui does while the system gives the window nothing to paint on.
        drop(prepare());
        let encoder = prepare();
        let info = PaintCallbackInfo {
            viewport: rect,
            clip_rect: rect,
            pixels_per_point: 1.0,
            screen_size_px: [2, 2],
        };
        let seen = gpu::read(&device, &queue, encoder, (2, 2), |pass| {
            paint.paint(info, pass, &resources);
        });
        assert_eq!(seen, [[255; 4]; 4]);
        assert_eq!(painted.frames.load(Ordering::Relaxed), 1);
        publisher.publish(&mut [16, 128].repeat(4));
        uploaded.recv_timeout(10 * second).expect("the next upload");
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
        let renderer = Renderer::new(&device, RGB, (12, 24));
        renderer.uploader().upload(&queue, &frame, 0, 24);
        let mut resources = CallbackResources::default();
        resources.insert(Resources {
            renderer,
            pump: Pump {
                stop: Arc::default(),
                uploaded: Arc::new(AtomicU64::new(1)),
                arrived: Arc::new(Mutex::new(Instant::now())),
                converted: Arc::default(),
                thread: None,
            },
            prepared: AtomicU64::new(0),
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
