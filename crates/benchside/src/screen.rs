//! The target's picture as an image: cut from a frame, kept as PNG, compared.

use std::io::Cursor;

use device::bars::Area;

/// Codes per channel that two pixels may be apart and still look alike. The
/// dithering of a source moves luma and chroma by up to 2, which is up to 7
/// in RGB.
const ALIKE: u8 = 8;

/// Side of the squares in which changes are gathered.
const CELL: u32 = 16;

#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    /// Three bytes per pixel.
    rgb: Vec<u8>,
}

impl Image {
    /// `area` of a packed YUY2 frame that is `frame_width` pixels wide.
    pub fn cut(frame: &[u8], frame_width: u32, area: Area) -> Image {
        // Two pixels share their chroma: Y0 U Y1 V.
        let pairs = (area.x / 2) as usize..(area.x + area.width).div_ceil(2) as usize;
        let first = (area.x % 2) as usize * 3;
        let columns = first..first + area.width as usize * 3;
        let mut row = vec![0; pairs.len() * 6];
        let mut pixels = Vec::with_capacity(columns.len() * area.height as usize);
        let rows = frame.chunks_exact(frame_width as usize * 2);
        for from in rows.skip(area.y as usize).take(area.height as usize) {
            let from = &from.as_chunks::<4>().0[pairs.clone()];
            for (to, &[left, cb, right, cr]) in row.as_chunks_mut::<6>().0.iter_mut().zip(from) {
                let ([a, b, c], [d, e, f]) = (rgb(left, cb, cr), rgb(right, cb, cr));
                *to = [a, b, c, d, e, f];
            }
            pixels.extend_from_slice(&row[columns.clone()]);
        }
        Image {
            width: area.width,
            height: area.height,
            rgb: pixels,
        }
    }

    pub fn from_png(bytes: &[u8]) -> Result<Image, png::DecodingError> {
        let mut decoder = png::Decoder::new(Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info()?;
        let mut data = vec![0; reader.output_buffer_size().unwrap_or_default()];
        let info = reader.next_frame(&mut data)?;
        data.truncate(info.buffer_size());
        let grey = |g: u8| [g; 3];
        let rgb = match info.color_type {
            png::ColorType::Rgb | png::ColorType::Indexed => data,
            png::ColorType::Rgba => data
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
            png::ColorType::Grayscale => data.iter().copied().flat_map(grey).collect(),
            png::ColorType::GrayscaleAlpha => data
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|p| grey(p[0]))
                .collect(),
        };
        Ok(Image {
            width: info.width,
            height: info.height,
            rgb,
        })
    }

    pub fn png(&self) -> Result<Vec<u8>, png::EncodingError> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&self.rgb)?;
        writer.finish()?;
        Ok(bytes)
    }

    pub fn pixels(self) -> ocr::RgbImage {
        let pixels = ocr::RgbImage::from_raw(self.width, self.height, self.rgb);
        pixels.expect("three bytes per pixel")
    }

    /// Four bytes per pixel, the last one for opaque.
    pub fn rgba(&self) -> Vec<u8> {
        let (pixels, _) = self.rgb.as_chunks::<3>();
        pixels
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect()
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// `area` of it, which has to fit.
    pub fn crop(&self, area: Area) -> Image {
        let columns = area.x as usize * 3..(area.x + area.width) as usize * 3;
        let rows = self.rgb.chunks_exact(self.width as usize * 3);
        let rows = rows.skip(area.y as usize).take(area.height as usize);
        Image {
            width: area.width,
            height: area.height,
            rgb: rows
                .flat_map(|row| &row[columns.clone()])
                .copied()
                .collect(),
        }
    }

    /// Every pixel is the mean of `by` x `by`, or of those that are left at the
    /// right and lower edge.
    pub fn shrink(&self, by: u32) -> Image {
        let (width, height) = (self.width.div_ceil(by), self.height.div_ceil(by));
        // Red, green, blue and the number of pixels.
        let mut sums = vec![[0_u32; 4]; (width * height) as usize];
        for (y, row) in (0..).zip(self.rgb.chunks_exact(self.width as usize * 3)) {
            for (x, pixel) in (0..).zip(row.as_chunks::<3>().0) {
                let sum = &mut sums[(y / by * width + x / by) as usize];
                for (sum, value) in sum.iter_mut().zip(pixel.iter().chain(&[1])) {
                    *sum += u32::from(*value);
                }
            }
        }
        let mean = |[r, g, b, n]: [u32; 4]| [r, g, b].map(|sum| ((sum + n / 2) / n) as u8);
        Image {
            width,
            height,
            rgb: sums.into_iter().flat_map(mean).collect(),
        }
    }

    /// Share of the pixels outside `ignored` that do not look alike, 0 to 1; 1
    /// if the sizes differ.
    pub fn difference(&self, other: &Image, ignored: &[Area]) -> f64 {
        if self.size() != other.size() {
            return 1.0;
        }
        let (mut compared, mut apart) = (0_usize, 0_usize);
        self.compare(other, ignored, |_, _, alike| {
            compared += 1;
            apart += usize::from(!alike);
        });
        apart as f64 / compared.max(1) as f64
    }

    /// Boxes around the pixels outside `ignored` that do not look alike in an image
    /// of the same size. What is less than about two [`CELL`]s apart shares one.
    pub fn changes(&self, other: &Image, ignored: &[Area]) -> Vec<Area> {
        let (columns, rows) = (self.width.div_ceil(CELL), self.height.div_ceil(CELL));
        let mut cells: Vec<Option<Area>> = vec![None; (columns * rows) as usize];
        self.compare(other, ignored, |x, y, alike| {
            if !alike {
                let pixel = Area {
                    x,
                    y,
                    width: 1,
                    height: 1,
                };
                let cell = &mut cells[(y / CELL * columns + x / CELL) as usize];
                *cell = Some(cell.map_or(pixel, |c| around(c, pixel)));
            }
        });
        let mut boxes = Vec::new();
        for start in 0..columns * rows {
            let Some(mut found) = cells[start as usize].take() else {
                continue;
            };
            let mut next = vec![start];
            while let Some(at) = next.pop() {
                let near = |at: u32, end: u32| at.saturating_sub(2)..(at + 3).min(end);
                for y in near(at / columns, rows) {
                    for x in near(at % columns, columns) {
                        let i = y * columns + x;
                        if let Some(cell) = cells[i as usize].take() {
                            found = around(found, cell);
                            next.push(i);
                        }
                    }
                }
            }
            boxes.push(found);
        }
        boxes
    }

    /// Gives `each` the place of every pixel outside `ignored`, and whether an
    /// image of the same size looks alike there.
    fn compare(&self, other: &Image, ignored: &[Area], mut each: impl FnMut(u32, u32, bool)) {
        let row = self.width as usize * 3;
        let rows = self.rgb.chunks_exact(row).zip(other.rgb.chunks_exact(row));
        for (y, (ours, theirs)) in (0..).zip(rows) {
            let here = ignored
                .iter()
                .filter(|a| (a.y..a.y + a.height).contains(&y));
            let skipped: Vec<_> = here.map(|a| a.x..a.x + a.width).collect();
            let pixels = ours
                .as_chunks::<3>()
                .0
                .iter()
                .zip(theirs.as_chunks::<3>().0);
            for (x, (a, b)) in (0..).zip(pixels) {
                if skipped.iter().any(|columns| columns.contains(&x)) {
                    continue;
                }
                let alike = a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= ALIKE);
                each(x, y, alike);
            }
        }
    }
}

/// The box around both.
pub fn around(a: Area, b: Area) -> Area {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Area {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// ITU-R BT.601, limited range, in 1/256.
fn rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let (y, cb, cr) = (
        298 * (i32::from(y) - 16),
        i32::from(cb) - 128,
        i32::from(cr) - 128,
    );
    [409 * cr, -100 * cb - 208 * cr, 516 * cb].map(|c| ((y + c + 128) >> 8).clamp(0, 255) as u8)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// One colour all over.
    pub fn plain(width: u32, height: u32, grey: u8) -> Image {
        Image {
            width,
            height,
            rgb: vec![grey; (width * height * 3) as usize],
        }
    }

    #[test]
    fn a_region_is_cut_out_in_its_colours() {
        // Two rows of four pixels: white, black, then red twice; blue below.
        let frame = [
            [235, 128, 16, 128, 81, 90, 81, 240],
            [41, 240, 41, 110, 41, 240, 41, 110],
        ]
        .concat();
        let area = Area {
            x: 1,
            y: 0,
            width: 2,
            height: 2,
        };
        let expected = Image {
            width: 2,
            height: 2,
            rgb: [[0, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255]].concat(),
        };
        let cut = Image::cut(&frame, 4, area);
        assert_eq!(cut.size(), (2, 2));
        let far = cut
            .rgb
            .iter()
            .zip(&expected.rgb)
            .map(|(a, b)| a.abs_diff(*b));
        assert!(far.max().unwrap() <= 1, "{:?}", cut.rgb);
    }

    #[test]
    fn every_region_has_the_pixels_of_the_frame() {
        let (width, height) = (8, 3);
        let frame: Vec<u8> = (0..width * height * 2).map(|i| (i * 73) as u8).collect();
        let pixel = |x: u32, y: u32| {
            let at = |i: u32| frame[(y * width * 2 + i) as usize];
            rgb(at(x * 2), at(x / 2 * 4 + 1), at(x / 2 * 4 + 3))
        };
        for (x, y) in (0..height).flat_map(|y| (0..width).map(move |x| (x, y))) {
            for (w, h) in (0..=height - y).flat_map(|h| (0..=width - x).map(move |w| (w, h))) {
                let area = Area {
                    x,
                    y,
                    width: w,
                    height: h,
                };
                let cut = Image::cut(&frame, width, area);
                let rows = (y..y + h).flat_map(|y| (x..x + w).flat_map(move |x| pixel(x, y)));
                assert_eq!(cut.size(), (w, h));
                assert_eq!(cut.rgb, rows.collect::<Vec<u8>>(), "{area:?}");
            }
        }
    }

    #[test]
    fn every_pixel_can_have_an_opaque_byte_more() {
        let image = Image {
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
        };
        assert_eq!(image.rgba(), [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn a_png_gives_back_the_image() {
        let mut image = plain(5, 3, 40);
        image.rgb[7] = 200;
        assert!(Image::from_png(&image.png().unwrap()).unwrap() == image);
        assert!(Image::from_png(b"no image").is_err());
    }

    #[test]
    fn a_png_without_colour_or_with_alpha_is_read_too() {
        for (colour, pixel) in [
            (png::ColorType::Grayscale, vec![9]),
            (png::ColorType::GrayscaleAlpha, vec![9, 255]),
            (png::ColorType::Rgba, vec![9, 9, 9, 255]),
        ] {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(colour);
            let mut writer = encoder.write_header().unwrap();
            writer.write_image_data(&pixel.repeat(2)).unwrap();
            writer.finish().unwrap();
            assert!(
                Image::from_png(&bytes).unwrap() == plain(2, 1, 9),
                "{colour:?}"
            );
        }
    }

    #[test]
    fn a_smaller_image_has_the_means() {
        let mut image = plain(5, 3, 10);
        // Pixel 1,0 and the one in the corner, which is alone in its block.
        image.rgb[3..6].copy_from_slice(&[50, 10, 90]);
        image.rgb[(2 * 5 + 4) * 3..].copy_from_slice(&[7, 8, 9]);
        let mut expected = plain(3, 2, 10);
        expected.rgb[..3].copy_from_slice(&[20, 10, 30]);
        expected.rgb[(3 + 2) * 3..].copy_from_slice(&[7, 8, 9]);
        assert!(image.shrink(2) == expected);
        assert!(image.shrink(1) == image);
        assert_eq!(plain(5, 3, 10).shrink(8).size(), (1, 1));
    }

    #[test]
    fn only_visible_differences_count() {
        let a = plain(10, 10, 100);
        assert_eq!(a.difference(&a, &[]), 0.0);
        assert_eq!(a.difference(&plain(10, 10, 100 + ALIKE), &[]), 0.0);
        let mut b = a.clone();
        // Two channels of one pixel.
        b.rgb[30] = 0;
        b.rgb[31] = 0;
        assert_eq!(a.difference(&b, &[]), 0.01);
        assert_eq!(a.difference(&plain(10, 9, 100), &[]), 1.0);
    }

    #[test]
    fn ignored_pixels_neither_differ_nor_count() {
        let a = plain(10, 10, 100);
        let mut b = a.clone();
        // The pixels 3,2 and 0,5.
        b.rgb[(2 * 10 + 3) * 3] = 0;
        b.rgb[5 * 10 * 3] = 0;
        let area = |x, y, width, height| Area {
            x,
            y,
            width,
            height,
        };
        let exact = area(3, 2, 1, 1);
        assert_eq!(a.difference(&b, &[exact]), 1.0 / 99.0);
        assert_eq!(a.difference(&b, &[exact, area(0, 5, 10, 5)]), 0.0);
        let beside = [area(0, 2, 3, 1), area(4, 2, 6, 1), area(3, 0, 1, 2)];
        assert_eq!(a.difference(&b, &beside), 2.0 / 89.0);
        // Twice is as good as once.
        assert_eq!(a.difference(&b, &[exact, exact]), 1.0 / 99.0);
    }

    #[test]
    fn a_part_of_an_image_is_what_is_cut_from_it() {
        let mut image = plain(4, 3, 10);
        image.rgb[(4 + 2) * 3] = 99;
        let area = Area {
            x: 2,
            y: 1,
            width: 2,
            height: 2,
        };
        let mut expected = plain(2, 2, 10);
        expected.rgb[0] = 99;
        assert!(image.crop(area) == expected);
    }
}
