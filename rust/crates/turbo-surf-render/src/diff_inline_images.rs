//! Admit self-contained image bytes before the raster's automatic data-URL decode.
use std::collections::BTreeMap;
use turbo_dom_layout::image::{decode_data_url, probe_natural};
use turbo_dom_parser::rtdom::tree::Tree;
use turbo_dom_raster::ImageAssets;

const MAX_RGBA: u64 = 4 * 1024 * 1024;
const MAX_TOTAL: u64 = 16 * 1024 * 1024;

fn image_bytes(bytes: &[u8], total: &mut u64) -> Result<bool, String> {
    let Some(size) = probe_natural(bytes) else {
        return Ok(false);
    };
    let count = (u64::from(size.width) * u64::from(size.height))
        .checked_mul(4)
        .ok_or("Diff image RGBA dimensions overflow")?;
    if count == 0 || count > MAX_RGBA || total.saturating_add(count) > MAX_TOTAL {
        return Err(
            "Diff image exceeds its 4 MiB source or 16 MiB decoded aggregate budget".into(),
        );
    }
    *total += count;
    Ok(true)
}

// Match the published raster's quote-aware url(...) token boundaries, including
// tokens in raw HTML. It scans that same input when adding automatic data images.
fn url_payload<'a>(source: &'a str, at: &mut usize) -> &'a str {
    let bytes = source.as_bytes();
    while *at < bytes.len() && bytes[*at].is_ascii_whitespace() {
        *at += 1;
    }
    let quote = bytes
        .get(*at)
        .copied()
        .filter(|b| *b == b'\'' || *b == b'"');
    if quote.is_some() {
        *at += 1;
    }
    let start = *at;
    while *at < bytes.len() {
        let end = match quote {
            Some(q) => bytes[*at] == q && bytes.get(at.saturating_sub(1)) != Some(&b'\\'),
            None => bytes[*at] == b')',
        };
        if end {
            break;
        }
        *at += 1;
    }
    &source[start..*at]
}
fn css_urls(source: &str, urls: &mut BTreeMap<String, bool>) {
    let mut at = 0;
    while let Some(relative) = source[at..].find("url(") {
        at += relative + 4;
        let value = url_payload(source, &mut at).trim();
        if value.starts_with("data:") {
            urls.insert(value.to_owned(), true);
        }
    }
}

fn normalize(reference: &str, escaped: bool) -> String {
    if !escaped {
        return reference.to_owned();
    }
    let Some((metadata, payload)) = reference.split_once(',') else {
        return reference.to_owned();
    };
    if metadata
        .split(';')
        .any(|part| part.eq_ignore_ascii_case("base64"))
    {
        return reference.to_owned();
    }
    let mut output = format!("{metadata},");
    let mut chars = payload.chars();
    while let Some(value) = chars.next() {
        match value {
            '\\' => output.extend(chars.next()),
            _ => output.push(value),
        }
    }
    output
}

pub(super) fn admit(html: &str, css: &str, assets: &mut ImageAssets) -> Result<(), String> {
    let mut total = 0;
    for bytes in assets.values() {
        if !image_bytes(bytes, &mut total)? {
            return Err("Unrecognized resident diff image".into());
        }
    }
    let mut urls = BTreeMap::new();
    css_urls(html, &mut urls);
    css_urls(css, &mut urls);
    let tree = Tree::parse(html);
    for &node in tree.query_selector_all("img").iter() {
        if let Some(src) = tree.get_attribute(node, "src") {
            if src
                .get(..5)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("data:"))
            {
                urls.entry(src.to_owned()).or_insert(false);
            }
        }
    }
    if urls.len().saturating_add(assets.len()) > 60 {
        return Err("Diff capture exceeds 60 image sources".into());
    }
    for (reference, escaped) in urls {
        if assets.contains_key(&reference) {
            continue;
        }
        let normalized = normalize(&reference, escaped);
        let decoded = decode_data_url(&normalized).ok_or("Invalid inline diff data image")?;
        if image_bytes(&decoded.bytes, &mut total)? {
            assets.insert(reference, decoded.bytes);
        } else if reference.to_ascii_lowercase().starts_with("data:image/") {
            return Err("Inline diff image has no bounded supported image metadata".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    fn data(bytes: &[u8]) -> String {
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }
    fn png() -> Vec<u8> {
        turbo_dom_raster::DecodedScreenshot::new(1, 1, vec![255, 0, 0, 255])
            .unwrap()
            .png()
            .unwrap()
    }
    #[test]
    fn valid_inline_and_resident_images_share_one_bounded_admission() {
        let source = data(&png());
        let html = format!("<img src='{source}'><img src='{source}'>");
        let css = format!("a{{background:url( \"{source}\")}} b{{mask:url({source})}}");
        let mut assets = ImageAssets::new();
        admit(&html, &css, &mut assets).unwrap();
        assert_eq!(assets.len(), 1);
        admit(&html, &css, &mut assets).unwrap();
        assert_eq!(assets.len(), 1);
        let mut total = 0;
        assert!(!image_bytes(b"not image", &mut total).unwrap());
        assert!(admit("", "", &mut ImageAssets::from([("bad".into(), vec![0])])).is_err());
    }
    #[test]
    fn oversized_headers_reject_before_any_pixel_decode() {
        let mut bytes = png();
        bytes[16..20].copy_from_slice(&4096_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&4096_u32.to_be_bytes());
        assert!(admit(
            &format!("<img src='{}'>", data(&bytes)),
            "",
            &mut ImageAssets::new()
        )
        .is_err());
        bytes[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        bytes[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(admit(
            &format!("<img src='{}'>", data(&bytes)),
            "",
            &mut ImageAssets::new()
        )
        .is_err());
        let mut total = MAX_TOTAL;
        assert!(image_bytes(&png(), &mut total).is_err());
        let mut urls = BTreeMap::new();
        css_urls("url(data:image/png,unterminated", &mut urls);
        assert_eq!(urls.len(), 1);
        assert!(admit(
            "<img src='data:image/png,invalid'>",
            "",
            &mut ImageAssets::new()
        )
        .is_err());
        assert!(admit(
            "<img src='data:image/png;base64,?'>",
            "",
            &mut ImageAssets::new()
        )
        .is_err());
        let many = (0..61)
            .map(|n| format!("url(data:image/png,{n})"))
            .collect::<String>();
        assert!(admit("", &many, &mut ImageAssets::new()).is_err());
        admit(
            "",
            "a{src:url(data:font/ttf,hello)}",
            &mut ImageAssets::new(),
        )
        .unwrap();
    }
    #[test]
    fn css_payload_escaping_matches_raster_and_does_not_change_html_or_base64() {
        let bytes = png();
        let payload = bytes
            .iter()
            .map(|byte| format!("%{byte:02X}"))
            .collect::<String>();
        let escaped = format!("data:image/png,\\{payload}");
        let mut assets = ImageAssets::new();
        admit(
            "",
            &format!("a{{background:url('{escaped}')}}"),
            &mut assets,
        )
        .unwrap();
        assert_eq!(assets[&escaped], bytes);
        assert!(admit(
            &format!("<img src='{escaped}'>"),
            "",
            &mut ImageAssets::new()
        )
        .is_err());
        let encoded = data(&bytes);
        assert_eq!(normalize(&encoded, true), encoded);
        assert_eq!(normalize("data:image/png", true), "data:image/png");
        assert_eq!(
            normalize("data:text/plain,a\\#b\\", true),
            "data:text/plain,a#b"
        );
    }
}
