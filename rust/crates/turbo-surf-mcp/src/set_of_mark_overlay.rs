//! set_of_mark_screenshot (#561): draw the numbered boxes onto the base
//! synthetic screenshot. Pure pixel work, no layout/paint engine: decode the
//! screenshot PNG the raster tier already produced, stroke each mark's border,
//! paint a numbered chip, and re-encode. The boxes come from the live-layout
//! geometry `scan_affordances` returns, so nothing here invents a coordinate.
//!
//! Digits are drawn with a built-in 3x5 bitmap font (scaled) so the overlay is
//! deterministic and self-contained — the goal is a legible mark number, not
//! typographic quality, and the legend carries the exact identity.
use turbo_dom_layout::image::{decode_png_rgba, Rgba8Image};

/// One numbered box to draw, in the screenshot's CSS-pixel coordinate space
/// (origin = top-left of the captured surface).
#[derive(Clone, Copy, Debug)]
pub struct MarkBox {
    pub number: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

// Opaque straight-alpha colors. Red border + chip, white digits: a high-contrast
// pair that reads over typical page content.
const BORDER: [u8; 3] = [0xff, 0x24, 0x24];
const CHIP: [u8; 3] = [0xff, 0x24, 0x24];
const LABEL: [u8; 3] = [0xff, 0xff, 0xff];
const BORDER_PX: i64 = 2;
// Pixels per glyph cell; a 3x5 glyph becomes 6x10 at scale 2.
const GLYPH_SCALE: i64 = 2;

// 3x5 glyph bitmaps for '0'..='9'. Each row's low three bits are the columns
// (left = 0b100). Row order is top to bottom.
const GLYPHS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b010, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

/// Decode `base_png`, draw every mark, and return a re-encoded PNG of the same
/// dimensions. Marks are painted in slice order (later marks win on overlap).
pub fn overlay_marks(base_png: &[u8], marks: &[MarkBox]) -> Result<Vec<u8>, String> {
    let mut image =
        decode_png_rgba(base_png).ok_or("set_of_mark: base screenshot is not a decodable PNG")?;
    for mark in marks {
        draw_mark(&mut image, mark);
    }
    encode_png(&image)
}

// Paint one mark: its border rectangle, then the numbered chip at the top-left
// corner. A zero- or negative-area box contributes nothing.
fn draw_mark(image: &mut Rgba8Image, mark: &MarkBox) {
    let x0 = mark.x.round() as i64;
    let y0 = mark.y.round() as i64;
    let x1 = (mark.x + mark.width).round() as i64;
    let y1 = (mark.y + mark.height).round() as i64;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    draw_border(image, x0, y0, x1, y1);
    draw_label(image, x0, y0, mark.number);
}

// Four border strips of `BORDER_PX` inside the box edges.
fn draw_border(image: &mut Rgba8Image, x0: i64, y0: i64, x1: i64, y1: i64) {
    let t = BORDER_PX.min(x1 - x0).min(y1 - y0);
    fill_solid(image, x0, y0, x1, y0 + t, BORDER); // top
    fill_solid(image, x0, y1 - t, x1, y1, BORDER); // bottom
    fill_solid(image, x0, y0, x0 + t, y1, BORDER); // left
    fill_solid(image, x1 - t, y0, x1, y1, BORDER); // right
}

// Draw the chip background and the decimal digits of `number` at (x, y).
fn draw_label(image: &mut Rgba8Image, x: i64, y: i64, number: u32) {
    let digits = digits_of(number);
    let gw = 3 * GLYPH_SCALE;
    let gh = 5 * GLYPH_SCALE;
    let gap = GLYPH_SCALE;
    let pad = GLYPH_SCALE;
    let count = digits.len() as i64;
    let chip_w = 2 * pad + count * gw + (count - 1) * gap;
    let chip_h = 2 * pad + gh;
    fill_solid(image, x, y, x + chip_w, y + chip_h, CHIP);
    let mut gx = x + pad;
    for digit in digits {
        draw_digit(image, gx, y + pad, digit);
        gx += gw + gap;
    }
}

// Decimal digits of `number`, most significant first (0 -> [0]).
fn digits_of(number: u32) -> Vec<usize> {
    if number == 0 {
        return vec![0];
    }
    let mut out = Vec::new();
    let mut n = number;
    while n > 0 {
        out.push((n % 10) as usize);
        n /= 10;
    }
    out.reverse();
    out
}

// Paint one 3x5 glyph scaled by `GLYPH_SCALE` at (x, y).
fn draw_digit(image: &mut Rgba8Image, x: i64, y: i64, digit: usize) {
    let glyph = GLYPHS[digit];
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..3i64 {
            if bits & (0b100 >> col) != 0 {
                let px = x + col * GLYPH_SCALE;
                let py = y + row as i64 * GLYPH_SCALE;
                fill_solid(image, px, py, px + GLYPH_SCALE, py + GLYPH_SCALE, LABEL);
            }
        }
    }
}

// Fill the half-open rectangle [x0,x1) x [y0,y1), clamped to the image, with an
// opaque color. Out-of-range rectangles clamp to nothing.
fn fill_solid(image: &mut Rgba8Image, x0: i64, y0: i64, x1: i64, y1: i64, color: [u8; 3]) {
    let w = image.width as i64;
    let h = image.height as i64;
    let lo_x = x0.clamp(0, w);
    let hi_x = x1.clamp(0, w);
    let lo_y = y0.clamp(0, h);
    let hi_y = y1.clamp(0, h);
    for py in lo_y..hi_y {
        for px in lo_x..hi_x {
            let idx = ((py * w + px) * 4) as usize;
            image.rgba[idx] = color[0];
            image.rgba[idx + 1] = color[1];
            image.rgba[idx + 2] = color[2];
            image.rgba[idx + 3] = 0xff;
        }
    }
}

// Encode a straight-alpha RGBA image back to PNG.
fn encode_png(image: &Rgba8Image) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let encoder = png::Encoder::new(&mut out, image.width, image.height);
    write_png(encoder, &image.rgba).map_err(|error| format!("set_of_mark: PNG encode: {error}"))?;
    Ok(out)
}

// The fallible png-crate calls, kept together so the error mapping is one arm.
fn write_png(
    mut encoder: png::Encoder<&mut Vec<u8>>,
    rgba: &[u8],
) -> Result<(), png::EncodingError> {
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()
}

#[cfg(test)]
#[path = "set_of_mark_overlay_tests.rs"]
mod tests;
