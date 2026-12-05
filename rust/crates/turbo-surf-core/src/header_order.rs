/*
 * rapidhash - Very fast, high quality, platform-independent hashing algorithm.
 * Copyright (C) 2024 Nicolas De Carli
 *
 * Based on 'wyhash', by Wang Yi <godspeed_china@yeah.net>
 *
 * BSD 2-Clause License (https://www.opensource.org/licenses/bsd-license.php)
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions are
 * met:
 *
 *    * Redistributions of source code must retain the above copyright
 *      notice, this list of conditions and the following disclaimer.
 *    * Redistributions in binary form must reproduce the above
 *      copyright notice, this list of conditions and the following disclaimer
 *      in the documentation and/or other materials provided with the
 *      distribution.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
 * "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
 * LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
 * A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
 * OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
 * SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
 * LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
 * DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
 * THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
 * (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
 * OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
 *
 * You can contact the author at:
 *   - rapidhash source repository: https://github.com/Nicoshev/rapidhash
 */
//! Chrome's Blink header-map iteration, before the network stack's fixed fields.
//!
//! Header names are ASCII tokens. Blink folds them and hashes UTF-16 code units
//! using rapidhash, then iterates its quadratic-probe table by bucket number.

const SECRET: [u64; 3] = [0x2d358dccaa6c78a5, 0x8bb84b93962eacc9, 0x4b33a62ed433d4a3];

fn mix(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    product as u64 ^ (product >> 64) as u64
}

fn read(bytes: &[u8], offset: usize, count: usize) -> u64 {
    let mut word = [0; 8];
    word[..count].copy_from_slice(&bytes[offset..offset + count]);
    u64::from_le_bytes(word)
}

fn short_words(bytes: &[u8]) -> (u64, u64) {
    let len = bytes.len();
    if len >= 4 {
        let delta = (len & 24) >> (len >> 3);
        (
            read(bytes, 0, 4) << 32 | read(bytes, len - 4, 4),
            read(bytes, delta, 4) << 32 | read(bytes, len - 4 - delta, 4),
        )
    } else {
        (read(bytes, 0, len), 0)
    }
}

fn long_words(bytes: &[u8], seed: &mut u64) -> (u64, u64) {
    let mut offset = 0;
    let mut remaining = bytes.len();
    if remaining > 48 {
        let mut parallel = [*seed; 2];
        loop {
            *seed = mix(
                read(bytes, offset, 8) ^ SECRET[0],
                read(bytes, offset + 8, 8) ^ *seed,
            );
            parallel[0] = mix(
                read(bytes, offset + 16, 8) ^ SECRET[1],
                read(bytes, offset + 24, 8) ^ parallel[0],
            );
            parallel[1] = mix(
                read(bytes, offset + 32, 8) ^ SECRET[2],
                read(bytes, offset + 40, 8) ^ parallel[1],
            );
            offset += 48;
            remaining -= 48;
            if remaining < 48 {
                break;
            }
        }
        *seed ^= parallel[0] ^ parallel[1];
    }
    if remaining > 16 {
        *seed = mix(
            read(bytes, offset, 8) ^ SECRET[2],
            read(bytes, offset + 8, 8) ^ *seed ^ SECRET[1],
        );
        if remaining > 32 {
            *seed = mix(
                read(bytes, offset + 16, 8) ^ SECRET[2],
                read(bytes, offset + 24, 8) ^ *seed,
            );
        }
    }
    (
        read(bytes, bytes.len() - 16, 8),
        read(bytes, bytes.len() - 8, 8),
    )
}

fn hash(name: &str) -> u32 {
    let bytes: Vec<_> = name
        .bytes()
        .flat_map(|byte| [byte.to_ascii_lowercase(), 0])
        .collect();
    let mut seed = 0xbdd89aa982704029;
    seed ^= mix(seed ^ SECRET[0], SECRET[1]) ^ bytes.len() as u64;
    let (a, b) = if bytes.len() <= 16 {
        short_words(&bytes)
    } else {
        long_words(&bytes, &mut seed)
    };
    let product = u128::from(a ^ SECRET[1]) * u128::from(b ^ seed);
    let value = mix(
        product as u64 ^ SECRET[0] ^ bytes.len() as u64,
        (product >> 64) as u64 ^ SECRET[1],
    ) as u32
        & 0x00ff_ffff;
    value | (u32::from(value == 0) << 23)
}

fn insert<'a>(table: &mut [Option<&'a str>], name: &'a str) -> bool {
    let mask = table.len() - 1;
    let mut index = hash(name) as usize & mask;
    let mut step = 0;
    while let Some(previous) = table[index] {
        if previous.eq_ignore_ascii_case(name) {
            return false;
        }
        step += 1;
        index = (index + step) & mask;
    }
    table[index] = Some(name);
    true
}

/// Iterate a fresh Blink map after inserting names in the supplied order.
/// Names must be valid HTTP tokens, as enforced by the transport header parser.
pub(crate) fn blink_order<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut table = vec![None; 8];
    let mut count = 0;
    for name in names {
        count += usize::from(insert(&mut table, name));
        if count * 2 >= table.len() {
            let mut expanded = vec![None; table.len() * 2];
            for previous in table.into_iter().flatten() {
                insert(&mut expanded, previous);
            }
            table = expanded;
        }
    }
    table.into_iter().flatten().collect()
}

// FrameFetchContext::AddClientHintsIfNecessary, Chrome 156. The selected browser
// profile leaves automatic Accept-Language to the network stack.
const GENERATED: &[&str] = &[
    "device-memory",
    "sec-ch-device-memory",
    "rtt",
    "downlink",
    "ect",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "sec-ch-ua-arch",
    "sec-ch-ua-platform",
    "sec-ch-ua-platform-version",
    "sec-ch-ua-model",
    "sec-ch-ua-full-version",
    "sec-ch-ua-full-version-list",
    "sec-ch-ua-bitness",
    "sec-ch-ua-wow64",
    "sec-ch-ua-form-factors",
    "save-data",
    "sec-ch-prefers-reduced-transparency",
    "sec-ch-prefers-reduced-motion",
    "sec-ch-prefers-color-scheme",
    "dpr",
    "sec-ch-dpr",
    "viewport-width",
    "sec-ch-viewport-width",
    "sec-ch-viewport-height",
    "width",
    "sec-ch-width",
    "user-agent",
];

fn network_field(name: &str) -> bool {
    matches!(
        name,
        "origin" | "content-length" | "cookie" | "host" | "connection"
    )
}

fn spelling(name: &str, template: &[&str]) -> String {
    template
        .iter()
        .copied()
        .find(|field| field.eq_ignore_ascii_case(name))
        .unwrap_or(name)
        .to_owned()
}

/// Place Blink's dynamic block within the measured network-stack template.
pub(crate) fn compose(
    template: &[&str],
    authored: &[String],
    present: &std::collections::BTreeMap<String, String>,
) -> Vec<String> {
    let names: Vec<_> = authored
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .chain(GENERATED.iter().map(|name| (*name).to_owned()))
        .filter(|name| present.contains_key(name))
        .collect();
    let block: Vec<_> = blink_order(names.iter().map(String::as_str))
        .into_iter()
        .filter(|name| !network_field(name))
        .collect();
    let mut result = Vec::new();
    let mut pending = Some(&block);
    for name in template {
        let lower = name.to_ascii_lowercase();
        if block.contains(&lower.as_str()) {
            if let Some(block) = pending.take() {
                result.extend(block.iter().map(|name| spelling(name, template)));
            }
        } else {
            result.push((*name).to_owned());
        }
    }
    if let Some(block) = pending {
        result.extend(block.iter().map(|name| spelling(name, template)));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn measured_chrome_fetch_and_xhr_buckets() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/author_headers_chrome156.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let input: Vec<_> = case["blink_insertions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect();
            let expected: Vec<_> = case["blink_iteration"]
                .as_array()
                .unwrap()
                .iter()
                .map(|name| name.as_str().unwrap())
                .collect();
            let actual = blink_order(input);
            assert_eq!(actual, expected, "{}", case["id"]);
        }
    }
    #[test]
    fn hash_block_boundaries_and_case_folding() {
        assert_eq!(hash(""), 15452235);
        assert_eq!(hash("a"), 6579038);
        assert_eq!(hash("abcdefgh"), 15569418);
        assert_eq!(hash("abcdefghi"), 11565006);
        assert_eq!(hash("abcdefghijklmnop"), 7556126);
        assert_eq!(hash("abcdefghijklmnopqrstuvwx"), 1472706);
        assert_eq!(hash("abcdefghijklmnopqrstuvwxy"), 13837918);
        assert_eq!(hash("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"), 6388532);
        assert_eq!(
            hash("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            4737987
        );
        assert_eq!(
            hash("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            16737485
        );
        assert_eq!(
            hash("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            12870748
        );
        assert_eq!(
            hash("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"),
            12477486
        );
        assert_eq!(hash("x-zero-1646619"), 8388608);
        assert_eq!(hash("X-BATTERY"), hash("x-battery"));
        assert_eq!(
            blink_order(["X-A", "x-a", "X-B"]),
            blink_order(["X-A", "X-B"])
        );
        assert!(blink_order([]).is_empty());
    }
    #[test]
    fn composed_profile_matches_measured_wire_headers() {
        let template = [
            "host",
            "connection",
            "content-length",
            "sec-ch-ua-platform",
            "user-agent",
            "sec-ch-ua",
            "content-type",
            "sec-ch-ua-mobile",
            "accept",
            "origin",
            "sec-fetch-site",
            "sec-fetch-mode",
            "sec-fetch-dest",
            "referer",
            "accept-encoding",
            "accept-language",
            "priority",
        ];
        for source in [
            include_str!("../tests/fixtures/author_headers_profile156.json"),
            include_str!("../tests/fixtures/author_headers_hinted156.json"),
        ] {
            let fixture: serde_json::Value = serde_json::from_str(source).unwrap();
            for case in fixture["cases"].as_array().unwrap() {
                let id = case["id"].as_str().unwrap();
                let expected: Vec<_> = case["wire_headers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|name| name.as_str().unwrap())
                    .collect();
                let present = expected
                    .iter()
                    .map(|name| ((*name).to_owned(), String::new()))
                    .collect();
                let mut authored: Vec<_> = case["author_headers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|pair| pair[0].as_str().unwrap().to_ascii_lowercase())
                    .collect();
                if id == "post-text" {
                    authored.push("content-type".into());
                }
                if !id.starts_with("xhr") {
                    authored.sort();
                }
                let actual: Vec<_> = compose(&template, &authored, &present)
                    .into_iter()
                    .filter(|name| present.contains_key(name))
                    .collect();
                assert_eq!(actual, expected, "{id}");
            }
        }
    }

    #[test]
    fn missing_template_slots_and_stale_author_names() {
        let present = [("x-only".into(), "1".into())].into_iter().collect();
        assert_eq!(
            compose(&["accept"], &["X-Only".into(), "stale".into()], &present),
            ["accept", "x-only"]
        );
        assert_eq!(compose(&[], &[], &Default::default()), Vec::<String>::new());
    }
    #[test]
    fn dynamic_block_retains_measured_standard_header_spelling() {
        let present = [
            ("user-agent".into(), "ua".into()),
            ("x-probe".into(), "1".into()),
            ("content-type".into(), "text/plain".into()),
        ]
        .into_iter()
        .collect();
        let names = compose(
            &["User-Agent", "Content-Type"],
            &["x-probe".into(), "content-type".into()],
            &present,
        );
        assert!(names.contains(&"User-Agent".to_owned()));
        assert!(names.contains(&"Content-Type".to_owned()));
        assert!(names.contains(&"x-probe".to_owned()));
        assert!(!names.contains(&"user-agent".to_owned()));
    }
}
