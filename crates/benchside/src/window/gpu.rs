//! YUY2 frames on the GPU: converted to RGB when they go up, then scaled into
//! the window on every paint.

use device::bars::Area;
use eframe::egui_wgpu::wgpu;
use eframe::egui_wgpu::wgpu::util::StagingBelt;

/// Shows the picture of one stream.
pub struct Renderer {
    scale: Step,
    params: wgpu::Buffer,
}

/// A shader that fills its target, with what it reads.
struct Step {
    pipeline: wgpu::RenderPipeline,
    bindings: wgpu::BindGroup,
}

/// Takes the packed YUY2 frames that a [`Renderer`] shows, from any thread.
pub struct Uploader {
    device: wgpu::Device,
    yuy2: wgpu::Texture,
    rgb: wgpu::TextureView,
    convert: Step,
    /// `Queue::write_texture` takes new memory each time, which costs more than
    /// the copy on macOS.
    buffers: StagingBelt,
}

/// As in `scale.wgsl`: left and top, width and height of what shows, the first
/// and the last pixel to use, the scale across and down, whether to repeat
/// pixels, padding.
type Params = [f32; 12];

pub const RGB: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl Renderer {
    /// For frames of `width` x `height`; draws into passes of format `target`.
    pub fn new(
        device: &wgpu::Device,
        target: wgpu::TextureFormat,
        (width, height): (u32, u32),
    ) -> (Renderer, Uploader) {
        use wgpu::TextureUsages as Usage;
        let texture = |label, width, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | Usage::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let yuy2 = texture(
            "yuy2",
            width / 2,
            wgpu::TextureFormat::Rgba8Uint,
            Usage::COPY_DST,
        );
        let rgb =
            texture("rgb", width, RGB, Usage::RENDER_ATTACHMENT).create_view(&Default::default());
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scale"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let yuy2_view = yuy2.create_view(&Default::default());
        let convert = Step::new(
            device,
            "convert",
            include_str!("convert.wgsl"),
            "to_rgb",
            RGB,
            &[wgpu::BindingResource::TextureView(&yuy2_view)],
        );
        let scale = Step::new(
            device,
            "scale",
            include_str!("scale.wgsl"),
            "resample",
            target,
            &[
                wgpu::BindingResource::TextureView(&rgb),
                params.as_entire_binding(),
                wgpu::BindingResource::Sampler(&linear),
            ],
        );
        let whole = padded(&yuy2) * height;
        let uploader = Uploader {
            device: device.clone(),
            yuy2,
            rgb,
            convert,
            buffers: StagingBelt::new(device.clone(), whole.into()),
        };
        (Renderer { scale, params }, uploader)
    }

    /// What [`Renderer::draw`] shows: `visible` in pixels of the frame (left,
    /// top, width, height), filtered with pixels of `area` only, in a viewport
    /// of `size` pixels. `repeat`: not filtered.
    pub fn show(
        &self,
        queue: &wgpu::Queue,
        area: Area,
        visible: [f32; 4],
        size: [f32; 2],
        repeat: bool,
    ) {
        let [x, y, w, h] = [area.x, area.y, area.width, area.height].map(|v| v as f32);
        let [left, top, width, height] = visible;
        let params: Params = [
            left,
            top,
            width,
            height,
            x,
            y,
            x + w - 1.0,
            y + h - 1.0,
            (size[0] / width).min(1.0),
            (size[1] / height).min(1.0),
            f32::from(repeat),
            0.0,
        ];
        queue.write_buffer(&self.params, 0, bytemuck::cast_slice(&params));
    }

    /// Draw into the viewport of `pass`.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        self.scale.draw(pass);
    }
}

impl Uploader {
    pub fn height(&self) -> u32 {
        self.yuy2.height()
    }

    /// Rows `first..first + rows` of `frame`, for [`Uploader::submit`]. None once
    /// the device is lost.
    pub fn write(&mut self, frame: &[u8], first: u32, rows: u32) -> Option<wgpu::CommandEncoder> {
        let row = self.yuy2.width() * 4;
        let bytes = (first * row) as usize..((first + rows) * row) as usize;
        let padded = padded(&self.yuy2);
        let size = wgpu::BufferSize::new((padded * rows).into()).expect("some rows");
        let align = wgpu::BufferSize::new(wgpu::COPY_BUFFER_ALIGNMENT).unwrap();
        let buffer = self.buffers.allocate(size, align);
        let mut to = buffer.get_mapped_range_mut().ok()?;
        for (i, from) in frame[bytes].chunks_exact(row as usize).enumerate() {
            let at = i * padded as usize;
            to.slice(at..at + from.len()).copy_from_slice(from);
        }
        drop(to);
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: buffer.buffer(),
                layout: wgpu::TexelCopyBufferLayout {
                    offset: buffer.offset(),
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture: &self.yuy2,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: first,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.yuy2.width(),
                height: rows,
                depth_or_array_layers: 1,
            },
        );
        self.buffers.finish();
        Some(encoder)
    }

    /// Every later submit shows what was written, an earlier one nothing of it.
    /// Runs callbacks of the device, also the one that closes the session when it
    /// is lost: hold nothing that the session waits for.
    pub fn submit(&mut self, queue: &wgpu::Queue, mut written: wgpu::CommandEncoder) {
        let mut pass = written.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("convert"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.rgb,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        self.convert.draw(&mut pass);
        drop(pass);
        queue.submit([written.finish()]);
        self.buffers.recall();
    }
}

/// The bytes from one row to the next in a buffer that is copied to `yuy2`.
fn padded(yuy2: &wgpu::Texture) -> u32 {
    (yuy2.width() * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

impl Step {
    /// `source` has the vertex shader `corner` and the fragment shader
    /// `fragment`; `resources` are its bindings from 0 on.
    fn new(
        device: &wgpu::Device,
        label: &str,
        source: &str,
        fragment: &str,
        format: wgpu::TextureFormat,
        resources: &[wgpu::BindingResource],
    ) -> Step {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("corner"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, r)| wgpu::BindGroupEntry {
                binding,
                resource: r.clone(),
            })
            .collect();
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        Step { pipeline, bindings }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
pub mod tests {
    use std::sync::LazyLock;

    use super::*;

    /// One for all tests: drivers can crash when they are opened several times
    /// at once.
    pub fn device() -> (wgpu::Device, wgpu::Queue) {
        static DEVICE: LazyLock<(wgpu::Device, wgpu::Queue)> = LazyLock::new(|| {
            let instance = wgpu::Instance::default();
            let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
                .expect("a GPU or a software Vulkan driver");
            pollster::block_on(adapter.request_device(&Default::default())).unwrap()
        });
        DEVICE.clone()
    }

    /// Upload `frame`, show `area` of it at `out` pixels, read RGBA back.
    pub fn render(frame: &[u8], size: (u32, u32), area: Area, out: (u32, u32)) -> Vec<[u8; 4]> {
        let all = [area.x, area.y, area.width, area.height].map(|v| v as f32);
        render_part(frame, size, area, all, false, out)
    }

    pub fn upload(
        uploader: &mut Uploader,
        queue: &wgpu::Queue,
        frame: &[u8],
        first: u32,
        rows: u32,
    ) {
        let written = uploader.write(frame, first, rows).unwrap();
        uploader.submit(queue, written);
    }

    fn render_part(
        frame: &[u8],
        size: (u32, u32),
        area: Area,
        visible: [f32; 4],
        repeat: bool,
        out: (u32, u32),
    ) -> Vec<[u8; 4]> {
        let (device, queue) = device();
        let (r, mut uploader) = Renderer::new(&device, RGB, size);
        upload(&mut uploader, &queue, frame, 0, size.1);
        r.show(&queue, area, visible, [out.0 as f32, out.1 as f32], repeat);
        let encoder = device.create_command_encoder(&Default::default());
        read(&device, &queue, encoder, out, |pass| r.draw(pass))
    }

    /// Submit `encoder` with a pass that `draw` fills, and read its RGBA back.
    pub fn read(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        out: (u32, u32),
        draw: impl FnOnce(&mut wgpu::RenderPass<'static>),
    ) -> Vec<[u8; 4]> {
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: out.0,
                height: out.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: RGB,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let row = (out.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * out.1),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        {
            let view = target.create_view(&Default::default());
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Default::default(),
                })],
                ..Default::default()
            });
            draw(&mut pass.forget_lifetime());
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        queue.submit([encoder.finish()]);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the copy finishes");
        let bytes = buffer.slice(..).get_mapped_range().unwrap();
        (0..out.1)
            .flat_map(|y| {
                let start = (y * row) as usize;
                bytes[start..start + (out.0 * 4) as usize]
                    .as_chunks::<4>()
                    .0
                    .to_vec()
            })
            .collect()
    }

    fn whole(width: u32, height: u32) -> Area {
        Area {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    #[track_caller]
    fn near(got: [u8; 4], want: [u8; 3]) {
        let off = (0..3).map(|i| got[i].abs_diff(want[i])).max().unwrap();
        assert!(off <= 2, "{got:?} is not {want:?}");
    }

    #[test]
    fn rows_that_go_up_later_replace_those_before() {
        let (device, queue) = device();
        // The bytes of a row are padded for the first and not for the second.
        for width in [12, 128] {
            let of = |n: usize| -> Vec<u8> {
                let bytes = 0..width as usize * 20 * 2;
                bytes.map(|i| (i * 7 + n * 90) as u8).collect()
            };
            let row = width as usize * 2;
            let (r, mut uploader) = Renderer::new(&device, RGB, (width, 20));
            let mut all = of(0);
            upload(&mut uploader, &queue, &all, 0, 20);
            for (n, (first, rows)) in [(16, 4), (0, 16), (3, 1), (0, 20), (19, 1)]
                .into_iter()
                .enumerate()
            {
                let newer = of(n + 1);
                let bytes = first * row..(first + rows) * row;
                all[bytes.clone()].copy_from_slice(&newer[bytes]);
                upload(&mut uploader, &queue, &newer, first as u32, rows as u32);
            }
            let (area, visible) = (whole(width, 20), [0.0, 0.0, width as f32, 20.0]);
            r.show(&queue, area, visible, [width as f32, 20.0], true);
            let encoder = device.create_command_encoder(&Default::default());
            let seen = read(&device, &queue, encoder, (width, 20), |pass| r.draw(pass));
            let want = render_part(&all, (width, 20), area, visible, true, (width, 20));
            assert_eq!(seen, want);
        }
    }

    #[test]
    fn colour_bars_come_out_in_their_colours() {
        // 75 % and 100 % bars as BT.601 defines them: Y, Cb, Cr -> RGB.
        let bars: [([u8; 3], [u8; 3]); 6] = [
            ([235, 128, 128], [255, 255, 255]),
            ([16, 128, 128], [0, 0, 0]),
            ([81, 90, 240], [255, 0, 0]),
            ([145, 54, 34], [0, 255, 0]),
            ([41, 240, 110], [0, 0, 255]),
            ([126, 128, 128], [128, 128, 128]),
        ];
        let (w, h) = (bars.len() as u32 * 2, 2);
        let row: Vec<u8> = bars
            .iter()
            .flat_map(|([y, cb, cr], _)| [*y, *cb, *y, *cr])
            .collect();
        let out = render(&row.repeat(h as usize), (w, h), whole(w, h), (w, h));
        for (i, (_, rgb)) in bars.iter().enumerate() {
            near(out[i * 2], *rgb);
            near(out[i * 2 + 1], *rgb);
        }
    }

    /// Grey frame whose pixel at x, y has luma 16 + x + 16 y.
    fn ramp(w: u32, h: u32) -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| [(16 + x + 16 * y) as u8, 128]))
            .collect()
    }

    fn grey(luma: u32) -> [u8; 3] {
        [((luma - 16) as f32 * 255.0 / 219.0).round() as u8; 3]
    }

    #[test]
    fn at_native_size_every_pixel_stays_where_it_was() {
        let out = render(&ramp(8, 4), (8, 4), whole(8, 4), (8, 4));
        for y in 0..4 {
            for x in 0..8 {
                near(out[(y * 8 + x) as usize], grey(16 + x + 16 * y));
            }
        }
    }

    #[test]
    fn repeated_pixels_do_not_blend() {
        let all = [0.0, 0.0, 8.0, 4.0];
        let out = render_part(&ramp(8, 4), (8, 4), whole(8, 4), all, true, (16, 8));
        for y in 0..8 {
            for x in 0..16 {
                near(out[(y * 16 + x) as usize], grey(16 + x / 2 + 16 * (y / 2)));
            }
        }
    }

    #[test]
    fn a_visible_part_looks_as_it_does_in_the_whole() {
        let full = render(&ramp(8, 4), (8, 4), whole(8, 4), (24, 12));
        let visible = [2.0, 1.0, 4.0, 2.0];
        let part = render_part(&ramp(8, 4), (8, 4), whole(8, 4), visible, false, (12, 6));
        for y in 0..6 {
            for x in 0..12 {
                let [r, g, b, _] = full[(y + 3) * 24 + x + 6];
                near(part[y * 12 + x], [r, g, b]);
            }
        }
    }

    #[test]
    fn only_the_shown_area_is_drawn() {
        let area = Area {
            x: 2,
            y: 1,
            width: 4,
            height: 2,
        };
        let out = render(&ramp(8, 4), (8, 4), area, (4, 2));
        near(out[0], grey(16 + 2 + 16));
        near(out[7], grey(16 + 5 + 32));
    }

    /// Grey frame whose pixel at x, y has the luma that `luma` gives.
    fn drawn(w: u32, h: u32, luma: impl Fn(u32, u32) -> u8) -> Vec<u8> {
        let pixels = (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
        pixels.flat_map(|(x, y)| [luma(x, y), 128]).collect()
    }

    #[test]
    fn a_thin_line_is_as_bright_wherever_it_is_in_a_smaller_picture() {
        let (w, h) = (48, 48);
        for out in [32, 24, 16] {
            for at in 0..w {
                let upright = drawn(w, h, |x, _| if x == at { 235 } else { 16 });
                let level = drawn(w, h, |_, y| if y == at { 235 } else { 16 });
                let upright = render(&upright, (w, h), whole(w, h), (out, out));
                let level = render(&level, (w, h), whole(w, h), (out, out));
                let n = out as usize;
                let across: u32 = (0..n).map(|x| u32::from(upright[n * 5 + x][0])).sum();
                let down: u32 = (0..n).map(|y| u32::from(level[n * y + 5][0])).sum();
                // Up to an eighth more: beside the line, less than black is black.
                let whole = 255 * out / w;
                // The pixels at the edges repeat, which counts others less.
                let least = match (4..w - 4).contains(&at) {
                    true => whole,
                    false => whole * 7 / 8,
                };
                for sum in [across, down] {
                    assert!(
                        (least - 2..=whole * 9 / 8 + 2).contains(&sum),
                        "line {at} at {out}: {sum}, not {whole}"
                    );
                }
            }
        }
    }

    #[test]
    fn pixels_too_small_to_see_become_their_mean() {
        let (w, h) = (48, 48);
        let board = drawn(w, h, |x, y| if (x + y) % 2 == 0 { 235 } else { 16 });
        // Beside the edges, whose pixels repeat.
        let visible = [12.0, 12.0, 24.0, 24.0];
        for out in [16, 8] {
            for pixel in render_part(&board, (w, h), whole(w, h), visible, false, (out, out)) {
                near(pixel, [128; 3]);
            }
        }
    }

    #[test]
    fn a_smaller_plain_picture_stays_plain() {
        let plain = drawn(48, 48, |_, _| 126);
        for out in [47, 31, 16, 5] {
            for pixel in render(&plain, (48, 48), whole(48, 48), (out, out)) {
                near(pixel, [128; 3]);
            }
        }
    }

    #[test]
    fn enlarged_pixels_blend_with_their_neighbours_in_the_area() {
        let area = Area {
            x: 2,
            y: 1,
            width: 4,
            height: 2,
        };
        let inside = [[16, 235, 16, 16], [235, 16, 16, 126]];
        // White around the area, which must not come in.
        let frame = drawn(8, 4, |x, y| match (x.checked_sub(2), y.checked_sub(1)) {
            (Some(x @ 0..4), Some(y @ 0..2)) => inside[y as usize][x as usize],
            _ => 235,
        });
        let want = [
            [0, 1, 145, 255, 225, 81, 0, 0, 0, 0],
            [0, 32, 142, 234, 193, 68, 0, 0, 7, 9],
            [128, 128, 135, 133, 93, 28, 0, 24, 59, 69],
            [255, 225, 129, 31, 0, 0, 7, 59, 112, 129],
            [255, 255, 126, 0, 0, 0, 10, 70, 129, 148],
        ];
        let out = render(&frame, (8, 4), area, (10, 5));
        for (got, want) in out.iter().zip(want.as_flattened()) {
            near(*got, [*want; 3]);
        }
    }

    #[test]
    fn a_picture_smaller_in_one_direction_is_as_sharp_in_the_other() {
        let upright = drawn(8, 48, |x, _| if x % 3 == 0 { 235 } else { 16 });
        let level = drawn(48, 8, |_, y| if y % 3 == 0 { 235 } else { 16 });
        let full = render(&upright, (8, 48), whole(8, 48), (16, 48));
        let low = render(&upright, (8, 48), whole(8, 48), (16, 16));
        let narrow = render(&level, (48, 8), whole(48, 8), (16, 16));
        for (i, [r, g, b, _]) in full[..16].iter().enumerate() {
            for k in 0..16 {
                near(low[k * 16 + i], [*r, *g, *b]);
                near(narrow[i * 16 + k], [*r, *g, *b]);
            }
        }
    }
}
