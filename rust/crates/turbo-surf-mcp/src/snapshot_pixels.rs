//! Bounded comparison of synthetic PNG artifacts, never a browser-pixel claim.
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct PixelDiff {
    pub kind: &'static str,
    pub before_width: u32,
    pub before_height: u32,
    pub after_width: u32,
    pub after_height: u32,
    pub changed_pixels: u64,
    pub equal: bool,
}

pub fn compare_png(before: &[u8], after: &[u8]) -> Result<PixelDiff, String> {
    let before = decode_bounded(before)?;
    let after = decode_bounded(after)?;
    let width = before.width.min(after.width) as usize;
    let height = before.height.min(after.height) as usize;
    let before_area = u64::from(before.width) * u64::from(before.height);
    let after_area = u64::from(after.width) * u64::from(after.height);
    let mut changed = before_area + after_area - 2 * (width * height) as u64;
    for y in 0..height {
        let left = y * before.width as usize * 4;
        let right = y * after.width as usize * 4;
        changed += before.rgba[left..left + width * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(
                after.rgba[right..right + width * 4]
                    .as_chunks::<4>()
                    .0
                    .iter(),
            )
            .filter(|(left, right)| left != right)
            .count() as u64;
    }
    Ok(PixelDiff {
        kind: "synthetic-pixels",
        before_width: before.width,
        before_height: before.height,
        after_width: after.width,
        after_height: after.height,
        changed_pixels: changed,
        equal: changed == 0,
    })
}

fn decode_bounded(bytes: &[u8]) -> Result<turbo_dom_layout::image::Rgba8Image, String> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("synthetic PNG exceeds 16 MiB encoded limit".into());
    }
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return Err("artifact is not a PNG image".into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || pixels > 16 * 1024 * 1024 {
        return Err("synthetic PNG dimensions exceed the 16 megapixel limit".into());
    }
    turbo_dom_layout::image::decode_png_rgba(bytes)
        .ok_or_else(|| "invalid synthetic PNG image".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    const RED: &[u8] = include_bytes!("fixtures/snapshot-red.png");
    const RED_METADATA: &[u8] = include_bytes!("fixtures/snapshot-red-metadata.png");
    const BLUE: &[u8] = include_bytes!("fixtures/snapshot-blue.png");
    const WIDE: &[u8] = include_bytes!("fixtures/snapshot-wide.png");
    const TALL: &[u8] = include_bytes!("fixtures/snapshot-tall.png");

    #[test]
    fn comparison_uses_decoded_pixels_not_encoded_png_bytes() {
        assert_ne!(RED, RED_METADATA);
        let same = compare_png(RED, RED_METADATA).unwrap();
        assert!(same.equal);
        assert_eq!(same.changed_pixels, 0);
        assert_eq!(same.kind, "synthetic-pixels");
        let changed = compare_png(RED, BLUE).unwrap();
        assert!(!changed.equal);
        assert_eq!(changed.changed_pixels, 1);
        assert_eq!(changed.before_width, 1);
        assert_eq!(changed.after_height, 1);
    }

    #[test]
    fn comparison_counts_extent_changes_without_inventing_corner_pixels() {
        let wide = compare_png(RED, WIDE).unwrap();
        assert_eq!(wide.changed_pixels, 1);
        assert_eq!(wide.after_width, 2);
        let cross = compare_png(WIDE, TALL).unwrap();
        assert_eq!(cross.changed_pixels, 2);
        assert_eq!(cross.before_height, 1);
        assert_eq!(cross.after_height, 2);
    }

    #[test]
    fn malformed_or_oversized_images_are_rejected_before_decode() {
        for bytes in [&b""[..], &b"not a PNG"[..]] {
            assert!(compare_png(bytes, RED).is_err());
            assert!(compare_png(RED, bytes).is_err());
        }
        let mut signature = RED.to_vec();
        signature[0] = 0;
        assert_eq!(
            compare_png(&signature, RED).unwrap_err(),
            "artifact is not a PNG image"
        );
        let mut chunk = RED.to_vec();
        chunk[12..16].copy_from_slice(b"IDAT");
        assert_eq!(
            compare_png(&chunk, RED).unwrap_err(),
            "artifact is not a PNG image"
        );
        let mut malformed = RED.to_vec();
        malformed[40] ^= 0xff;
        assert!(compare_png(&malformed, RED).is_err());
        let mut huge = RED.to_vec();
        huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(compare_png(&huge, RED).is_err());
        let mut zero = RED.to_vec();
        zero[20..24].fill(0);
        assert!(compare_png(&zero, RED).is_err());
        let oversized = vec![0; 16 * 1024 * 1024 + 1];
        assert!(compare_png(&oversized, RED).is_err());
    }
}
