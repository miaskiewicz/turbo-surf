//! Plan bounded image JSON before allocating base64 payloads.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct ImageSource<'a> {
    pub aliases: [&'a str; 3],
    pub bytes: &'a [u8],
    pub mime: &'a str,
}

#[derive(Serialize)]
struct Snapshot<'a> {
    generation: Option<&'a str>,
    images: BTreeMap<&'a str, &'a str>,
}

fn select<'q>(sources: &[ImageSource<'_>], refs: &[&'q str]) -> BTreeMap<&'q str, usize> {
    let wanted: BTreeSet<_> = refs.iter().copied().collect();
    let mut selected = BTreeMap::new();
    // Native residents are oldest-first. Last live match keeps the current generation.
    for (index, source) in sources.iter().enumerate() {
        for reference in &wanted {
            if source.aliases.contains(reference) {
                selected.insert(*reference, index);
            }
        }
    }
    selected
}

fn base64_len(bytes: usize) -> Result<usize, String> {
    bytes
        .div_ceil(3)
        .checked_mul(4)
        .ok_or_else(|| "Screenshot image encoded size overflow".into())
}

fn key_len(key: &str) -> usize {
    key.bytes().fold(2usize, |length, byte| {
        length.saturating_add(match byte {
            b'"' | b'\\' | b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
    })
}

fn charge(total: &mut usize, bytes: usize, max_bytes: Option<usize>) -> Result<(), String> {
    *total = total
        .checked_add(bytes)
        .ok_or("Screenshot image output size overflow")?;
    if max_bytes.is_some_and(|limit| *total > limit) {
        return Err("Screenshot image response exceeds maxBytes before base64 encoding".into());
    }
    Ok(())
}

fn preflight(
    generation: Option<&str>,
    sources: &[ImageSource<'_>],
    selected: &BTreeMap<&str, usize>,
    max_bytes: Option<usize>,
) -> Result<usize, String> {
    preflight_lengths(generation, selected, max_bytes, |index| {
        sources[index].bytes.len()
    })
}

fn preflight_lengths(
    generation: Option<&str>,
    selected: &BTreeMap<&str, usize>,
    max_bytes: Option<usize>,
    length: impl Fn(usize) -> usize,
) -> Result<usize, String> {
    let empty = Snapshot {
        generation,
        images: BTreeMap::new(),
    };
    let metadata = serde_json::to_string(&empty).map_err(|error| error.to_string())?;
    let mut total = 0;
    charge(&mut total, metadata.len(), max_bytes)?;
    for (index, (key, source)) in selected.iter().enumerate() {
        charge(&mut total, key_len(key), max_bytes)?;
        // Colon, value quotes, then a comma between entries.
        charge(&mut total, 3 + usize::from(index != 0), max_bytes)?;
        charge(&mut total, base64_len(length(*source))?, max_bytes)?;
    }
    Ok(total)
}

pub(super) fn serialize_decoded(
    generation: Option<&str>,
    sources: &[ImageSource<'_>],
    refs: &[&str],
    max_bytes: Option<usize>,
) -> Result<String, String> {
    use super::super::canvas_image;
    let max_bytes = Some(max_bytes.unwrap_or(16 * 1024 * 1024).min(16 * 1024 * 1024));
    let selected = select(sources, refs);
    let unique: BTreeSet<_> = selected.values().copied().collect();
    let bounds = unique
        .iter()
        .map(|index| {
            let source = &sources[*index];
            canvas_image::png_bound(source.bytes, source.mime)
                .map(|bound| (*index, bound))
                .ok_or_else(|| {
                    "Decoded image has invalid headers or exceeds the 4 MiB RGBA limit".to_owned()
                })
        })
        .collect::<Result<BTreeMap<_, _>, String>>()?;
    preflight_lengths(generation, &selected, max_bytes, |index| bounds[&index])?;
    let encoded = unique
        .into_iter()
        .map(|index| {
            let source = &sources[index];
            let png = canvas_image::decode_png(source.bytes, source.mime)
                .ok_or("Resident image cannot be decoded into real RGBA pixels")?;
            if png.len() > bounds[&index] {
                return Err("Decoded image PNG exceeds its preflight envelope");
            }
            Ok((index, STANDARD.encode(png)))
        })
        .collect::<Result<BTreeMap<_, _>, &str>>()?;
    let images = selected
        .iter()
        .map(|(key, index)| (*key, encoded[index].as_str()))
        .collect();
    serde_json::to_string(&Snapshot { generation, images }).map_err(|error| error.to_string())
}

pub(super) fn serialize(
    generation: Option<&str>,
    sources: &[ImageSource<'_>],
    refs: &[&str],
    max_bytes: Option<usize>,
) -> Result<String, String> {
    serialize_with(generation, sources, refs, max_bytes, |bytes| {
        STANDARD.encode(bytes)
    })
}

fn serialize_with(
    generation: Option<&str>,
    sources: &[ImageSource<'_>],
    refs: &[&str],
    max_bytes: Option<usize>,
    mut encode: impl FnMut(&[u8]) -> String,
) -> Result<String, String> {
    let selected = select(sources, refs);
    preflight(generation, sources, &selected, max_bytes)?;
    let unique: BTreeSet<_> = selected.values().copied().collect();
    let encoded: BTreeMap<_, _> = unique
        .into_iter()
        .map(|index| (index, encode(sources[index].bytes)))
        .collect();
    let images = selected
        .iter()
        .map(|(key, index)| (*key, encoded[index].as_str()))
        .collect();
    serde_json::to_string(&Snapshot { generation, images }).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn decoded_assets_are_real_pngs_and_preflight_precedes_the_decoder() {
        const PNG: &str="iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=";
        let png = STANDARD.decode(PNG).unwrap();
        let sources = [ImageSource {
            aliases: ["a", "redirect", "final"],
            bytes: &png,
            mime: "image/png",
        }];
        let result =
            serialize_decoded(Some("id:decoded-png"), &sources, &["a", "a", "final"], None)
                .unwrap();
        let result: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(result["images"].as_object().unwrap().len(), 2);
        assert_eq!(result["images"]["a"], result["images"]["final"]);
        let bytes = STANDARD
            .decode(result["images"]["a"].as_str().unwrap())
            .unwrap();
        let decoded = turbo_dom_raster::decode_image(&bytes).unwrap();
        assert_eq!((decoded.width, decoded.height), (3, 2));
        assert_eq!(&decoded.rgba[..4], &[255, 0, 0, 255]);
        // Complete PNG framing with valid chunk CRCs, but an invalid zlib header.
        // A truncated IHDR-only file fails read_info before budget admission.
        let broken_bytes = STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVQAnGP4z8DwH4YZkDkAm34L9fAUONEAAAAASUVORK5CYII=").unwrap();
        assert!(super::super::super::canvas_image::png_bound(&broken_bytes, "image/png").is_some());
        assert!(
            super::super::super::canvas_image::decode_png(&broken_bytes, "image/png").is_none()
        );
        let broken = [ImageSource {
            aliases: ["a", "", ""],
            bytes: &broken_bytes,
            mime: "image/png",
        }];
        assert!(serialize_decoded(None, &broken, &["a"], Some(0))
            .unwrap_err()
            .contains("maxBytes"));
        assert!(serialize_decoded(None, &broken, &["a"], None)
            .unwrap_err()
            .contains("cannot be decoded"));
        let invalid = [ImageSource {
            aliases: ["a", "", ""],
            bytes: b"bad",
            mime: "image/png",
        }];
        assert!(serialize_decoded(None, &invalid, &["a"], None)
            .unwrap_err()
            .contains("invalid headers"));
        let newest = [
            ImageSource {
                aliases: ["a", "", ""],
                bytes: b"old bad",
                mime: "image/png",
            },
            ImageSource {
                aliases: ["a", "", ""],
                bytes: &png,
                mime: "image/png",
            },
        ];
        assert!(serialize_decoded(None, &newest, &["a", "a"], None).is_ok());
        let bound = super::super::super::canvas_image::png_bound(&png, "image/png").unwrap();
        let selected = select(&sources, &["a"]);
        let budget = preflight_lengths(None, &selected, None, |_| bound).unwrap();
        assert!(serialize_decoded(None, &sources, &["a", "a"], Some(budget)).is_ok());
        assert!(
            serialize_decoded(None, &sources, &["a", "final"], Some(budget))
                .unwrap_err()
                .contains("maxBytes")
        );
        let newest_bad = [
            ImageSource {
                aliases: ["a", "", ""],
                bytes: &png,
                mime: "image/png",
            },
            ImageSource {
                aliases: ["a", "", ""],
                bytes: b"new bad",
                mime: "image/png",
            },
        ];
        assert!(serialize_decoded(None, &newest_bad, &["a"], None).is_err());
        assert_eq!(
            serialize_decoded(None, &invalid, &["missing"], None).unwrap(),
            r#"{"generation":null,"images":{}}"#
        );
    }

    #[test]
    fn escaping_and_base64_sizes_match_the_actual_json_serializer() {
        let key = format!(
            "quote\" slash\\ {} euro€ emoji🦀",
            (0u8..32).map(char::from).collect::<String>()
        );
        assert_eq!(key_len(&key), serde_json::to_string(&key).unwrap().len());
        let sources = [ImageSource {
            aliases: [&key, "other", ""],
            bytes: b"abcde",
            mime: "image/png",
        }];
        let refs = [key.as_str(), "other"];
        let selected = select(&sources, &refs);
        let expected = preflight(Some("quote\"\\\n"), &sources, &selected, None).unwrap();
        let actual = serialize(Some("quote\"\\\n"), &sources, &refs, None).unwrap();
        assert_eq!(actual.len(), expected);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&actual).unwrap()["images"][&key],
            STANDARD.encode(b"abcde")
        );
        for (raw, encoded) in [(0, 0), (1, 4), (2, 4), (3, 4), (4, 8), (5, 8), (6, 8)] {
            assert_eq!(base64_len(raw).unwrap(), encoded);
        }
        assert!(base64_len(usize::MAX).is_err());
    }

    #[test]
    fn preflight_counts_metadata_keys_aliases_and_exact_boundaries_before_encoding() {
        let sources = [ImageSource {
            aliases: ["a", "b", "c"],
            bytes: b"data",
            mime: "image/png",
        }];
        let refs = ["a", "b"];
        let selected = select(&sources, &refs);
        let needed = preflight(Some("id:1"), &sources, &selected, None).unwrap();
        let calls = Cell::new(0);
        let encoded = serialize_with(Some("id:1"), &sources, &refs, Some(needed), |bytes| {
            calls.set(calls.get() + 1);
            STANDARD.encode(bytes)
        })
        .unwrap();
        assert_eq!(encoded.len(), needed);
        assert_eq!(calls.get(), 1);
        calls.set(0);
        let failure = serialize_with(Some("id:1"), &sources, &refs, Some(needed - 1), |bytes| {
            calls.set(calls.get() + 1);
            STANDARD.encode(bytes)
        })
        .unwrap_err();
        assert!(failure.contains("before base64"));
        assert_eq!(calls.get(), 0);
        let metadata = preflight(None, &[], &BTreeMap::new(), None).unwrap();
        assert!(serialize(None, &[], &[], Some(metadata)).is_ok());
        assert!(serialize(None, &[], &[], Some(metadata - 1)).is_err());
        assert!(serialize(None, &sources, &["a"], Some(metadata + 1)).is_err());
        assert!(serialize(None, &sources, &["a"], Some(metadata + key_len("a"))).is_err());
        assert!(serialize(None, &sources, &["a"], None).is_ok());
        let mut size = usize::MAX;
        assert!(charge(&mut size, 1, None).is_err());
    }

    #[test]
    fn duplicate_refs_encode_once_and_newest_matching_resident_wins() {
        let sources = [
            ImageSource {
                aliases: ["same", "old", "final"],
                bytes: b"old",
                mime: "image/png",
            },
            ImageSource {
                aliases: ["same", "new", "final"],
                bytes: b"new",
                mime: "image/png",
            },
        ];
        let refs = ["same", "same", "old", "new", "final", "missing"];
        let selected = select(&sources, &refs);
        assert_eq!(
            selected,
            BTreeMap::from([("final", 1), ("new", 1), ("old", 0), ("same", 1)])
        );
        let calls = Cell::new(0);
        let actual = serialize_with(None, &sources, &refs, None, |bytes| {
            calls.set(calls.get() + 1);
            STANDARD.encode(bytes)
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        let value: serde_json::Value = serde_json::from_str(&actual).unwrap();
        assert_eq!(value["images"]["old"], STANDARD.encode(b"old"));
        for key in ["same", "new", "final"] {
            assert_eq!(value["images"][key], STANDARD.encode(b"new"));
        }
        assert!(value["images"].get("missing").is_none());
        let old = vec![0; 1024];
        let replaced = [
            ImageSource {
                aliases: ["same", "", ""],
                bytes: &old,
                mime: "image/png",
            },
            ImageSource {
                aliases: ["same", "", ""],
                bytes: b"x",
                mime: "image/png",
            },
        ];
        let one = serialize(None, &replaced, &["same"], None).unwrap();
        let expected =
            serde_json::json!({"generation":null,"images":{"same":STANDARD.encode(b"x")}})
                .to_string();
        assert_eq!(one, expected);
        assert!(serialize(None, &replaced, &["same"], Some(expected.len())).is_ok());
        assert_eq!(
            serialize(None, &[], &["missing"], None).unwrap(),
            "{\"generation\":null,\"images\":{}}"
        );
    }

    #[test]
    fn real_png_envelope_covers_tall_wide_and_incompressible_pixel_rows() {
        let seed=STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=").unwrap();
        for (width, height) in [(1, 1), (1, 257), (257, 1), (127, 131)] {
            let mut image = turbo_dom_raster::decode_image(&seed).unwrap();
            image.width = width;
            image.height = height;
            let mut state = 0x12345678u32;
            image.rgba = (0..width * height * 4)
                .map(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 24) as u8
                })
                .collect();
            let png = image.to_png().unwrap();
            let bound = super::super::super::canvas_image::png_bound(&png, "image/png").unwrap();
            let sources = [ImageSource {
                aliases: ["pixels", "", ""],
                bytes: &png,
                mime: "image/png",
            }];
            let encoded = serialize_decoded(None, &sources, &["pixels"], None).unwrap();
            let encoded: serde_json::Value = serde_json::from_str(&encoded).unwrap();
            let exported = STANDARD
                .decode(encoded["images"]["pixels"].as_str().unwrap())
                .unwrap();
            assert!(exported.len() <= bound);
            let decoded = turbo_dom_raster::decode_image(&exported).unwrap();
            assert_eq!((decoded.width, decoded.height), (width, height));
            assert_eq!(decoded.rgba, image.rgba);
        }
    }
}
