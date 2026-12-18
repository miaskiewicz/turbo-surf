//! Bounded real image pixels for the private canvas source publisher.
#[derive(serde::Serialize)]
pub(super) struct Pixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}
const MAX_RGBA_BYTES: usize = 4 * 1024 * 1024;
fn rgba_length(width: u32, height: u32) -> Option<usize> {
    let bytes = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    (bytes > 0 && bytes <= MAX_RGBA_BYTES).then_some(bytes)
}
pub(super) fn decode(bytes: &[u8], mime: &str) -> Option<Pixels> {
    let decoded = decoded(bytes, mime)?;
    let oriented = decoded.oriented(decoded.intrinsic.orientation);
    Some(Pixels {
        width: oriented.width,
        height: oriented.height,
        rgba: oriented.rgba.clone(),
    })
}

fn decoded(bytes: &[u8], mime: &str) -> Option<turbo_dom_raster::PaintImage> {
    // Prove the header size before the pixel decoder allocates.
    let (width, height, _) = super::natural_image_size(bytes, mime)?;
    rgba_length(width, height)?;
    let decoded = turbo_dom_raster::decode_image(bytes)?;
    let expected = rgba_length(decoded.width, decoded.height)?;
    if decoded.placeholder || decoded.rgba.len() != expected {
        return None;
    }
    Some(decoded)
}

/// Conservative PNG/zlib envelope, including one filter byte per oriented row.
/// The supported PNG encoder emits less than twice the filtered byte length.
pub(super) fn png_bound(bytes: &[u8], mime: &str) -> Option<usize> {
    let (width, height, _) = super::natural_image_size(bytes, mime)?;
    rgba_length(width, height)?
        .checked_add(width.max(height) as usize)?
        .checked_mul(2)?
        .checked_add(65536)
}

pub(super) fn decode_png(bytes: &[u8], mime: &str) -> Option<Vec<u8>> {
    let decoded = decoded(bytes, mime)?;
    let oriented = decoded.oriented(decoded.intrinsic.orientation);
    oriented.to_png()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    #[test]
    fn byte_budget_rejects_empty_and_oversized_pixels() {
        assert_eq!(rgba_length(0, 1), None);
        assert_eq!(rgba_length(1, 0), None);
        assert_eq!(rgba_length(1024, 1024), Some(MAX_RGBA_BYTES));
        assert_eq!(rgba_length(1025, 1024), None);
        assert_eq!(rgba_length(u32::MAX, u32::MAX), None);
    }
    #[test]
    fn decodes_real_png_pixels_and_rejects_bad_data() {
        let bytes = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=").unwrap();
        let pixels = decode(&bytes, "image/png").unwrap();
        assert_eq!((pixels.width, pixels.height), (3, 2));
        assert_eq!(&pixels.rgba[..4], &[255, 0, 0, 255]);
        assert!(decode(b"not an image", "image/png").is_none());
        assert!(decode(&bytes, "image/svg+xml").is_none());
        assert!(decode_png(b"not an image", "image/png").is_none());
        assert!(png_bound(b"not an image", "image/png").is_none());
        let encoded = decode_png(&bytes, "image/png").unwrap();
        assert!(encoded.len() <= png_bound(&bytes, "image/png").unwrap());
        assert_eq!(
            turbo_dom_raster::decode_image(&encoded).unwrap().rgba,
            pixels.rgba
        );
        let oriented = with_orientation(&bytes);
        let encoded = decode_png(&oriented, "image/png").unwrap();
        let pixels = turbo_dom_raster::decode_image(&encoded).unwrap();
        assert_eq!((pixels.width, pixels.height), (2, 3));
    }

    fn with_orientation(png: &[u8]) -> Vec<u8> {
        let tiff = [
            73, 73, 42, 0, 8, 0, 0, 0, 1, 0, 18, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0,
        ];
        let mut chunk = b"eXIf".to_vec();
        chunk.extend(tiff);
        let mut crc = !0u32;
        for byte in &chunk {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        let mut result = png[..33].to_vec();
        result.extend((tiff.len() as u32).to_be_bytes());
        result.extend(chunk);
        result.extend((!crc).to_be_bytes());
        result.extend(&png[33..]);
        result
    }
}
