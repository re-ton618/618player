//! Meadow's field: a photo of barley in the wind (by Markus Winkler, on
//! Unsplash, under the Unsplash License) and what its program reads off
//! it, as living-ascii reads its image. Its program draws through one
//! picture, the photo at the left and its map at the right: which way its
//! strands run at each point (red and green, a doubled angle, so that
//! opposite ways agree, as long as the way is clear) from the slopes of
//! its light (a structure tensor), and its big hills of light (blue), a
//! heavy blur of it. Read once, the first time it is drawn.

use std::f32::consts::{FRAC_PI_2, PI};
use std::sync::OnceLock;

use image::imageops::{self, FilterType};
use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use nsh_core::element::ImageSrc;

const PHOTO: &[u8] = include_bytes!("meadow.jpg");
/// The width the photo is read at.
const READ_WIDTH: u32 = 320;
/// The map beside the photo is this much narrower.
const MAP_NARROWER: u32 = 3;
/// The blurs, in pixels of what is read: of its hills; of its strands
/// before their slopes are taken; of the slopes, over which they agree.
const HILLS: f32 = 7.0;
const STRANDS: f32 = 0.5;
const AGREEMENT: f32 = 2.0;

struct Field {
    width: u32,
    height: u32,
    /// The picture, RGBA.
    pixels: Vec<u8>,
    /// The share of its width the photo takes.
    photo_share: f32,
    /// The photo's width over its height.
    aspect: f32,
    /// Which way its strands run, mostly, in radians up from the right,
    /// of the two ways the leftward: where their tips point, the wind
    /// blowing from the right.
    wind: f32,
    /// Its mean color, in linear light, its brightest channel 1.
    tint: [f32; 3],
    /// Its median light, in linear light: what its program exposes it by.
    median: f32,
}

fn field() -> Option<&'static Field> {
    static FIELD: OnceLock<Option<Field>> = OnceLock::new();
    FIELD
        .get_or_init(|| {
            read(PHOTO)
                .inspect_err(|error| eprintln!("Meadow's photo did not read: {error}"))
                .ok()
        })
        .as_ref()
}

/// The picture Meadow's program draws through.
pub(super) fn picture() -> Option<ImageSrc> {
    field().map(|field| ImageSrc::rgba(field.width, field.height, field.pixels.as_slice()))
}

/// Which way the strands' tips point, in radians up from the right.
pub(super) fn wind() -> f32 {
    field().map_or(0.0, |field| field.wind)
}

/// What Meadow's program knows of the picture; nothing without one, so
/// that it does not compile and the CPU draws instead.
pub(super) fn wgsl() -> String {
    let Some(field) = field() else {
        return String::new();
    };
    let [r, g, b] = field.tint;
    format!(
        "const PHOTO_SHARE: f32 = {:?};\nconst PHOTO_ASPECT: f32 = {:?};\n\
         const PHOTO_WIND: f32 = {:?};\nconst PHOTO_TINT: vec3f = vec3f({r:?}, {g:?}, {b:?});\n\
         const PHOTO_MEDIAN: f32 = {:?};\n",
        field.photo_share, field.aspect, field.wind, field.median,
    )
}

fn read(bytes: &[u8]) -> image::ImageResult<Field> {
    let photo = image::load_from_memory_with_format(bytes, ImageFormat::Jpeg)?.to_rgb8();
    let (width, height) = photo.dimensions();
    let read_height = (READ_WIDTH * height / width).max(3);
    let small = imageops::resize(&photo, READ_WIDTH, read_height, FilterType::Triangle);
    let (w, h) = (READ_WIDTH as usize, read_height as usize);

    let mut tint = [0.0_f32; 3];
    let mut linear = Vec::with_capacity(w * h);
    let light: Vec<f32> = small
        .pixels()
        .map(|pixel| {
            let [r, g, b] = pixel.0.map(|channel| f32::from(channel) / 255.0);
            let [lr, lg, lb] = [r, g, b].map(|channel| channel.powf(2.2));
            for (sum, channel) in tint.iter_mut().zip([lr, lg, lb]) {
                *sum += channel;
            }
            linear.push(0.2126 * lr + 0.7152 * lg + 0.0722 * lb);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        })
        .collect();
    let brightest = tint.iter().copied().fold(1e-6, f32::max);
    let tint = tint.map(|channel| channel / brightest);
    linear.sort_by(f32::total_cmp);
    let median = linear[linear.len() / 2].max(1e-3);

    let hills = normalized(&blur(&light, w, h, HILLS));
    let fine = blur(&light, w, h, STRANDS);
    let mut xx = vec![0.0; w * h];
    let mut yy = vec![0.0; w * h];
    let mut xy = vec![0.0; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            // Up is up: the row above minus the row below.
            let gx = (fine[i + 1] - fine[i - 1]) * 0.5;
            let gy = (fine[i - w] - fine[i + w]) * 0.5;
            xx[i] = gx * gx;
            yy[i] = gy * gy;
            xy[i] = gx * gy;
        }
    }
    let (xx, yy, xy) = (
        blur(&xx, w, h, AGREEMENT),
        blur(&yy, w, h, AGREEMENT),
        blur(&xy, w, h, AGREEMENT),
    );

    let mut map = RgbImage::new(READ_WIDTH, read_height);
    let (mut sum_x, mut sum_y) = (0.0, 0.0);
    for (i, pixel) in map.pixels_mut().enumerate() {
        let trace = xx[i] + yy[i] + 1e-9;
        // Strands run across the slope of their light: its doubled angle
        // turned half a turn.
        let (vx, vy) = (-(xx[i] - yy[i]) / trace, -2.0 * xy[i] / trace);
        sum_x += vx;
        sum_y += vy;
        *pixel = Rgb([byte(0.5 + 0.5 * vx), byte(0.5 + 0.5 * vy), byte(hills[i])]);
    }
    // Leftward; near upright, up.
    let mut wind = 0.5 * f32::atan2(sum_y, sum_x);
    if wind.cos().abs() < 0.2 {
        wind = FRAC_PI_2;
    } else if wind.cos() > 0.0 {
        wind += PI;
    }

    let map_width = (width / MAP_NARROWER).max(1);
    let map = imageops::resize(&map, map_width, height, FilterType::Triangle);
    let picture = RgbaImage::from_fn(width + map_width, height, |x, y| {
        let [r, g, b] = if x < width {
            photo.get_pixel(x, y).0
        } else {
            map.get_pixel(x - width, y).0
        };
        Rgba([r, g, b, 255])
    });
    Ok(Field {
        width: width + map_width,
        height,
        pixels: picture.into_raw(),
        photo_share: width as f32 / (width + map_width) as f32,
        aspect: width as f32 / height as f32,
        wind,
        tint,
        median,
    })
}

/// `values`, `w` by `h`, blurred by a Gaussian of `sigma`, the edges
/// held.
fn blur(values: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let reach = (sigma * 3.0).ceil() as isize;
    let mut kernel: Vec<f32> = (-reach..=reach)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= total);
    let along = |values: &[f32], at: &dyn Fn(usize, isize) -> usize| -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                kernel
                    .iter()
                    .zip(-reach..=reach)
                    .map(|(k, offset)| values[at(i, offset)] * k)
                    .sum()
            })
            .collect()
    };
    let across = along(values, &|i, offset| {
        let (x, y) = (i % w, i / w);
        y * w + (x as isize + offset).clamp(0, w as isize - 1) as usize
    });
    along(&across, &|i, offset| {
        let (x, y) = (i % w, i / w);
        (y as isize + offset).clamp(0, h as isize - 1) as usize * w + x
    })
}

/// `values` stretched so that the darkest and brightest hundredth meet 0
/// and 1.
fn normalized(values: &[f32]) -> Vec<f32> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    let low = sorted[sorted.len() / 100];
    let high = sorted[sorted.len() * 99 / 100];
    let range = (high - low).max(1e-6);
    values
        .iter()
        .map(|value| ((value - low) / range).clamp(0.0, 1.0))
        .collect()
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_photo_reads_with_its_map_beside_it_and_its_strands_one_way() {
        let field = field().expect("the photo reads");
        assert_eq!(
            field.pixels.len(),
            (field.width * field.height * 4) as usize
        );
        assert!(
            (0.7..0.8).contains(&field.photo_share),
            "{}",
            field.photo_share
        );
        // The barley runs down to the right: its tips up to the left.
        let degrees = field.wind.to_degrees();
        assert!((120.0..155.0).contains(&degrees), "{degrees}");
        assert!(field.tint[1] == 1.0, "{:?}", field.tint);
        // Taken in full light: far brighter than strokes read at.
        assert!((0.2..0.35).contains(&field.median), "{}", field.median);
        assert!(wgsl().contains("const PHOTO_WIND"));
        assert!(wgsl().contains("const PHOTO_MEDIAN"));
    }
}
