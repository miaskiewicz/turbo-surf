const WEIGHTS: [(&str, u8); 5] = [
    ("u=0", 255),
    ("u=1", 219),
    ("u=2", 182),
    ("u=3", 146),
    ("i", 146),
];

pub(crate) fn wire_weight(value: &str) -> Option<u8> {
    let token = value
        .split(',')
        .next()
        .expect("split always has a first field")
        .trim();
    for (name, weight) in WEIGHTS {
        if token == name {
            return Some(weight);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_match_every_frozen_chrome156_stream() {
        let control: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/transport_identity_chrome156.json"
        ))
        .unwrap();
        for stream in control["streams"].as_array().unwrap() {
            let value = stream["priority"].as_str().unwrap();
            assert_eq!(
                wire_weight(value).map(u64::from).map(|w| w + 1),
                stream["streamPriority"]["weight"].as_u64(),
                "{stream}"
            );
        }
    }

    #[test]
    fn low_priority_and_unrecognized_values_do_not_impersonate_other_weights() {
        for (value, expected) in [
            ("u=2, i", Some(182)),
            ("u=3", Some(146)),
            (" u=1 , i", Some(219)),
            ("u=7", None),
            ("", None),
        ] {
            assert_eq!(wire_weight(value), expected);
        }
    }
}
