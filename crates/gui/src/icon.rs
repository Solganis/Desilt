//! The icon of the program, drawn into pixels by code: a D whose stem is the handle of a broom.

use eframe::egui::{Color32, ColorImage, IconData};

use crate::theme::Palette;

const SIDE: u32 = 64;
/// Each pixel is asked at this many places a side, so that curves are smooth.
const SAMPLES: u32 = 4;
/// The icon is drawn on a grid of this many points a side.
const GRID: f64 = 256.0;
/// The mark alone, as the title bar shows it, is the square of the grid from here, this wide.
const MARK_FROM: f64 = 40.0;
const MARK_SIDE: f64 = 176.0;
/// The share of the side of the icon between its edge and the mark: 40 of 256.
pub const MARK_INSET: f32 = 0.156_25;
/// The bristles as corners on the grid: a band with the tufts under it.
const FIVE_TUFTS: [(f64, f64); 16] = [
    (60.0, 168.0),
    (100.0, 168.0),
    (120.0, 208.0),
    (108.0, 208.0),
    (104.0, 176.0),
    (100.0, 208.0),
    (92.0, 208.0),
    (88.0, 176.0),
    (84.0, 208.0),
    (76.0, 208.0),
    (72.0, 176.0),
    (68.0, 208.0),
    (60.0, 208.0),
    (56.0, 176.0),
    (52.0, 208.0),
    (40.0, 208.0),
];
const FOUR_TUFTS: [(f64, f64); 13] = [
    (60.0, 168.0),
    (100.0, 168.0),
    (120.0, 208.0),
    (105.0, 208.0),
    (100.0, 180.0),
    (95.0, 208.0),
    (85.0, 208.0),
    (80.0, 180.0),
    (75.0, 208.0),
    (65.0, 208.0),
    (60.0, 180.0),
    (55.0, 208.0),
    (40.0, 208.0),
];
const THREE_TUFTS: [(f64, f64); 10] = [
    (60.0, 168.0),
    (100.0, 168.0),
    (120.0, 208.0),
    (101.3, 208.0),
    (93.3, 180.0),
    (85.3, 208.0),
    (74.7, 208.0),
    (66.7, 180.0),
    (58.7, 208.0),
    (40.0, 208.0),
];

/// How many tufts the broom has: fewer and wider where the icon is small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brush {
    Three,
    Four,
    Five,
}

impl Brush {
    /// Three up to 24 pixels, four below 48, five from there.
    fn for_side(side: u32) -> Self {
        match side {
            ..=24 => Self::Three,
            25..48 => Self::Four,
            _ => Self::Five,
        }
    }

    fn corners(self) -> &'static [(f64, f64)] {
        match self {
            Self::Three => &THREE_TUFTS,
            Self::Four => &FOUR_TUFTS,
            Self::Five => &FIVE_TUFTS,
        }
    }
}

pub fn icon() -> IconData {
    drawn(SIDE, Brush::for_side(SIDE))
}

/// The tray shows the icon at 16 to 32 pixels, where three tufts read best.
pub fn tray_icon() -> IconData {
    drawn(32, Brush::Three)
}

fn drawn(side: u32, brush: Brush) -> IconData {
    IconData {
        rgba: pixels(side, brush),
        width: side,
        height: side,
    }
}

/// The mark alone in white, its edges in alpha, for whoever draws it to tint.
pub fn mark(side: u32) -> ColorImage {
    let brush = Brush::for_side(side);
    let on_the_grid = |at: f64| MARK_FROM + at * MARK_SIDE;
    let is_on = |across, down| is_on_the_mark(on_the_grid(across), on_the_grid(down), brush);
    let places = (0..side).flat_map(|y| (0..side).map(move |x| (x, y)));
    let pixels = places.map(|(x, y)| {
        let alpha = 255 * hits(x, y, side, is_on) / (SAMPLES * SAMPLES);
        Color32::from_white_alpha(u8::try_from(alpha).unwrap_or(u8::MAX))
    });
    let side = usize::try_from(side).unwrap_or_default();
    ColorImage::new([side, side], pixels.collect())
}

/// Rows of `side` pixels from the top, each pixel as red, green, blue and alpha.
fn pixels(side: u32, brush: Brush) -> Vec<u8> {
    let pixels = (0..side).flat_map(|y| (0..side).map(move |x| pixel(x, y, side, brush)));
    pixels.flatten().collect()
}

/// White where the mark is, the accent on the rest of a square with round corners, nothing outside it.
fn pixel(x: u32, y: u32, side: u32, brush: Brush) -> [u8; 4] {
    let accent = Palette::LIGHT.accent;
    let square = (0.0, 0.0, GRID, GRID);
    let on_the_ground = |across: f64, down: f64| {
        is_on_a_rounded_rect(across * GRID, down * GRID, square, GRID * 9.0 / 40.0)
    };
    let ground = hits(x, y, side, on_the_ground);
    let marks = hits(x, y, side, |across, down| {
        is_on_the_mark(across * GRID, down * GRID, brush)
    });
    let mix = |of_ground: u8| {
        let lit = u32::from(of_ground) * (ground - marks) + 255 * marks;
        u8::try_from(lit / ground.max(1)).unwrap_or(u8::MAX)
    };
    let alpha = u8::try_from(255 * ground / (SAMPLES * SAMPLES)).unwrap_or(u8::MAX);
    [mix(accent.r()), mix(accent.g()), mix(accent.b()), alpha]
}

/// How many of the places asked inside a pixel `is_on` takes, each place as shares of the side.
fn hits(x: u32, y: u32, side: u32, is_on: impl Fn(f64, f64) -> bool) -> u32 {
    let at = |pixel: u32, part: u32| {
        let within = (f64::from(part) + 0.5) / f64::from(SAMPLES);
        (f64::from(pixel) + within) / f64::from(side)
    };
    let places = (0..SAMPLES).flat_map(|row| (0..SAMPLES).map(move |column| (column, row)));
    let taken = places.filter(|&(column, row)| is_on(at(x, column), at(y, row)));
    u32::try_from(taken.count()).unwrap_or(u32::MAX)
}

/// The mark on the grid: the handle as the stem of the D, its binding, the bowl and the bristles.
fn is_on_the_mark(across: f64, down: f64, brush: Brush) -> bool {
    let (sideways, upright) = (across - 80.0, down - down.clamp(56.0, 108.0));
    let is_on_the_handle = sideways * sideways + upright * upright <= 12.0 * 12.0;
    let binding = (58.0, 136.0, 44.0, 16.0);
    let is_on_the_binding = is_on_a_rounded_rect(across, down, binding, 6.0);
    let is_on_the_top = (108.0..=132.0).contains(&across) && (44.0..=68.0).contains(&down);
    let (sideways, upright) = (across - 132.0, down - 120.0);
    let reach = sideways * sideways + upright * upright;
    let is_on_the_bowl = across >= 132.0 && (52.0 * 52.0..=76.0 * 76.0).contains(&reach);
    let is_on_the_parts = is_on_the_handle || is_on_the_binding || is_on_the_top;
    is_on_the_parts || is_on_the_bowl || is_inside(across, down, brush.corners())
}

/// Inside a rectangle of left, top, width and height whose corners are rounded by `radius`.
fn is_on_a_rounded_rect(across: f64, down: f64, rect: (f64, f64, f64, f64), radius: f64) -> bool {
    let (left, top, width, height) = rect;
    let past = |at: f64, start: f64, length: f64| {
        (radius - (at - start).min(start + length - at)).max(0.0)
    };
    let (sideways, upright) = (past(across, left, width), past(down, top, height));
    sideways * sideways + upright * upright <= radius * radius
}

/// Inside the polygon of `corners` by the even-odd rule.
fn is_inside(across: f64, down: f64, corners: &[(f64, f64)]) -> bool {
    let after = corners.iter().cycle().skip(1);
    let crossed = corners.iter().zip(after).filter(|&(&(x0, y0), &(x1, y1))| {
        (y0 > down) != (y1 > down) && across < (x1 - x0) * (down - y0) / (y1 - y0) + x0
    });
    crossed.count() % 2 == 1
}
#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use rstest::rstest;

    use super::*;

    fn at(icon: &IconData, x: usize, y: usize) -> [u8; 4] {
        let start = (y * 64 + x) * 4;
        icon.rgba[start..start + 4].try_into().unwrap()
    }

    /// A picture as an icon file holds a bitmap: the header, the colours from the bottom row up
    /// as blue, green, red and alpha, then a bit for every pixel that shows nothing.
    fn bitmap(side: u32) -> Vec<u8> {
        let drawn = pixels(side, Brush::for_side(side));
        let row = usize::try_from(side).unwrap() * 4;
        let upward = || drawn.chunks(row).rev();
        let as_kept = |pixel: &[u8]| [pixel[2], pixel[1], pixel[0], pixel[3]];
        let colours = upward().flat_map(|row| row.chunks(4).flat_map(as_kept));
        let mask = upward().flat_map(|row| {
            let mut clear = vec![0_u8; row.len().div_ceil(128) * 4];
            for (x, pixel) in row.chunks(4).enumerate() {
                clear[x / 8] |= u8::from(pixel[3] == 0) << (7 - x % 8);
            }
            clear
        });
        let body: Vec<u8> = colours.chain(mask).collect();
        let (planes_and_bits, length) = (1 | 32 << 16, u32::try_from(body.len()).unwrap());
        let header = [40, side, side * 2, planes_and_bits, 0, length, 0, 0, 0, 0];
        let header = header.into_iter().flat_map(u32::to_le_bytes);
        header.chain(body).collect()
    }

    #[test]
    fn icon_of_the_program_file_is_the_icon_of_the_window_at_every_size() {
        let file = include_bytes!("../assets/desilt.ico");
        let sides = [16_u8, 20, 24, 32, 40, 48, 64];
        let bitmaps = sides.map(|side| bitmap(u32::from(side)));
        let after_the_directory = 6 + 16 * 8;
        let after_the_bitmaps = after_the_directory + bitmaps.iter().map(Vec::len).sum::<usize>();
        let packed = &file[after_the_bitmaps..];

        let mut directory = vec![0, 0, 1, 0, 8, 0];
        let mut start = after_the_directory;
        let lengths = bitmaps.iter().map(Vec::len).chain([packed.len()]);
        for (side, length) in sides.into_iter().chain([0]).zip(lengths) {
            directory.extend([side, side, 0, 0, 1, 0, 32, 0]);
            directory.extend(u32::try_from(length).unwrap().to_le_bytes());
            directory.extend(u32::try_from(start).unwrap().to_le_bytes());
            start += length;
        }
        assert_eq!(file[..after_the_directory], directory);
        let mut start = after_the_directory;
        for (side, bitmap) in sides.into_iter().zip(&bitmaps) {
            let held = &file[start..start + bitmap.len()];
            assert!(
                held == bitmap,
                "the bitmap of {side} pixels is not as drawn"
            );
            start += bitmap.len();
        }
        let mut png = png::Decoder::new(Cursor::new(packed)).read_info().unwrap();
        let shape = png.info();
        let shape = (shape.width, shape.height, shape.color_type, shape.bit_depth);
        assert_eq!(
            shape,
            (256, 256, png::ColorType::Rgba, png::BitDepth::Eight)
        );
        let mut rgba = vec![0; png.output_buffer_size().unwrap()];
        png.next_frame(&mut rgba).unwrap();
        assert!(
            rgba == pixels(256, Brush::for_side(256)),
            "the picture of 256 pixels is not as drawn"
        );
        assert!(packed.ends_with(b"IEND\xAE\x42\x60\x82"));
    }

    #[test]
    fn icon_is_a_d_whose_stem_is_a_broom_in_white_on_an_accent_square_with_round_corners() {
        let icon = icon();
        let accent = Palette::LIGHT.accent;
        let ground = [accent.r(), accent.g(), accent.b(), 255];
        let white = [255; 4];

        assert_eq!(
            (icon.width, icon.height, icon.rgba.len()),
            (64, 64, 64 * 64 * 4)
        );
        assert_eq!(at(&icon, 0, 0), [0, 0, 0, 0]);
        assert_eq!(at(&icon, 63, 63)[3], 0);
        let parts = [(20, 20), (30, 14), (47, 30), (20, 36), (20, 42), (23, 48)];
        assert_eq!(parts.map(|(x, y)| at(&icon, x, y)), [white; 6]);
        let between = [(32, 4), (4, 32), (36, 30), (20, 31), (50, 50)];
        assert_eq!(between.map(|(x, y)| at(&icon, x, y)), [ground; 5]);
        let edge = at(&icon, 2, 6)[3];
        assert!(edge > 0 && edge < 255, "{edge}");
    }

    #[rstest]
    #[case::smallest(16, Brush::Three, 3)]
    #[case::small(24, Brush::Three, 3)]
    #[case::past_small(25, Brush::Four, 4)]
    #[case::middle(32, Brush::Four, 4)]
    #[case::below_large(47, Brush::Four, 4)]
    #[case::large(48, Brush::Five, 5)]
    #[case::largest(256, Brush::Five, 5)]
    fn smaller_icons_have_fewer_and_wider_tufts(
        #[case] side: u32,
        #[case] brush: Brush,
        #[case] tufts: usize,
    ) {
        let across_the_tips = (0..1600).map(|tenth| f64::from(tenth) / 10.0);
        let bristle = across_the_tips.map(|across| is_on_the_mark(across, 204.0, brush));
        let bristle: Vec<bool> = bristle.collect();
        let begun = bristle
            .windows(2)
            .filter(|pair| !pair[0] && pair[1])
            .count();

        assert_eq!((Brush::for_side(side), begun), (brush, tufts));
    }

    #[test]
    fn mark_alone_is_white_with_its_edges_in_alpha_and_the_tray_takes_three_tufts() {
        let mark = mark(176);
        let tray = tray_icon();
        let alpha = |x: usize, y: usize| mark.pixels()[y * 176 + x];

        assert_eq!(mark.resolution(), [176, 176]);
        assert_eq!(alpha(40, 40), Color32::WHITE);
        assert_eq!(alpha(0, 0), Color32::TRANSPARENT);
        assert_eq!(alpha(120, 80), Color32::TRANSPARENT);
        assert_eq!(alpha(160, 80), Color32::WHITE);
        let edge = alpha(145, 26).a();
        assert!(edge > 0 && edge < 255, "{edge}");
        let white = |pixel: &Color32| *pixel == Color32::from_white_alpha(pixel.a());
        assert!(mark.pixels().iter().all(white));
        assert_eq!((tray.width, tray.height), (32, 32));
        assert_eq!(tray.rgba, pixels(32, Brush::Three));
    }
}
