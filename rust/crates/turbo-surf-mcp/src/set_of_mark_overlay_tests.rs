use super::*;
use turbo_dom_layout::image::decode_png_rgba;

// A solid white base PNG (also exercises the encode_png success path).
fn white_png(width: u32, height: u32) -> Vec<u8> {
    let image = Rgba8Image {
        width,
        height,
        rgba: vec![0xff; (width * height * 4) as usize],
    };
    encode_png(&image).unwrap()
}

fn pixel(image: &Rgba8Image, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * image.width + x) * 4) as usize;
    image.rgba[idx..idx + 4].try_into().unwrap()
}

#[test]
fn draws_border_chip_and_keeps_dimensions() {
    let base = white_png(40, 24);
    let mark = MarkBox {
        number: 1,
        x: 2.0,
        y: 2.0,
        width: 20.0,
        height: 16.0,
    };
    let out = overlay_marks(&base, &[mark]).unwrap();
    let image = decode_png_rgba(&out).unwrap();
    assert_eq!((image.width, image.height), (40, 24));
    // Top-left corner is on the border.
    assert_eq!(pixel(&image, 2, 2), [BORDER[0], BORDER[1], BORDER[2], 0xff]);
    // The chip paints red near the label origin.
    assert_eq!(pixel(&image, 3, 3), [CHIP[0], CHIP[1], CHIP[2], 0xff]);
    // Interior, away from border and chip, is untouched white.
    assert_eq!(pixel(&image, 17, 10), [0xff, 0xff, 0xff, 0xff]);
    // A digit stroke paints white over the chip.
    let digit_white = (2..12).any(|x| (4..14).any(|y| pixel(&image, x, y) == [0xff; 4]));
    assert!(digit_white, "expected a white digit stroke over the chip");
}

#[test]
fn invalid_base_png_is_rejected() {
    assert!(overlay_marks(b"not a png", &[]).is_err());
}

#[test]
fn zero_area_mark_leaves_pixels_unchanged() {
    let base = white_png(16, 16);
    let mark = MarkBox {
        number: 1,
        x: 2.0,
        y: 2.0,
        width: 0.0,
        height: 10.0,
    };
    let out = overlay_marks(&base, &[mark]).unwrap();
    assert_eq!(
        decode_png_rgba(&out).unwrap(),
        decode_png_rgba(&base).unwrap()
    );
}

#[test]
fn out_of_bounds_and_negative_marks_are_clamped() {
    let base = white_png(20, 20);
    let marks = [
        MarkBox {
            number: 9,
            x: 1000.0,
            y: 1000.0,
            width: 10.0,
            height: 10.0,
        },
        MarkBox {
            number: 1,
            x: -5.0,
            y: -5.0,
            width: 10.0,
            height: 10.0,
        },
    ];
    let out = overlay_marks(&base, &marks).unwrap();
    let image = decode_png_rgba(&out).unwrap();
    assert_eq!((image.width, image.height), (20, 20));
    // The negative-origin box spans [-5,5): its right/bottom border lands on-screen
    // at x,y in [3,5); the far corner (4,4) is painted, (0,0) stays interior white.
    assert_eq!(pixel(&image, 4, 4), [BORDER[0], BORDER[1], BORDER[2], 0xff]);
    assert_eq!(pixel(&image, 0, 0), [0xff, 0xff, 0xff, 0xff]);
}

#[test]
fn thin_box_clamps_border_thickness() {
    let base = white_png(8, 8);
    let mark = MarkBox {
        number: 7,
        x: 1.0,
        y: 1.0,
        width: 1.0,
        height: 1.0,
    };
    let out = overlay_marks(&base, &[mark]).unwrap();
    let image = decode_png_rgba(&out).unwrap();
    assert_eq!(pixel(&image, 1, 1), [BORDER[0], BORDER[1], BORDER[2], 0xff]);
}

#[test]
fn multi_digit_number_paints() {
    let base = white_png(60, 30);
    let mark = MarkBox {
        number: 120,
        x: 1.0,
        y: 1.0,
        width: 50.0,
        height: 24.0,
    };
    let out = overlay_marks(&base, &[mark]).unwrap();
    assert!(decode_png_rgba(&out).is_some());
}

#[test]
fn digits_of_covers_zero_and_multi_digit() {
    assert_eq!(digits_of(0), vec![0]);
    assert_eq!(digits_of(7), vec![7]);
    assert_eq!(digits_of(10), vec![1, 0]);
    assert_eq!(digits_of(203), vec![2, 0, 3]);
}

#[test]
fn encode_png_reports_a_malformed_buffer() {
    let malformed = Rgba8Image {
        width: 2,
        height: 2,
        rgba: vec![0; 3],
    };
    assert!(encode_png(&malformed).is_err());
}
