//! Immutable producer capabilities captured before any page script runs.
use lightningcss::media_query::{
    MediaFeature, MediaFeatureComparison as Compare, MediaFeatureId as Feature, MediaFeatureName,
    MediaFeatureValue, QueryFeature,
};

const KEYWORDS: &[(Feature, &str, &[&str])] = &[
    (
        Feature::PrefersReducedData,
        "prefers-reduced-data",
        &["reduce", "no-preference"],
    ),
    (
        Feature::InvertedColors,
        "inverted-colors",
        &["inverted", "none"],
    ),
    (
        Feature::DisplayMode,
        "display-mode",
        &[
            "browser",
            "fullscreen",
            "standalone",
            "minimal-ui",
            "picture-in-picture",
            "window-controls-overlay",
        ],
    ),
    (
        Feature::Scripting,
        "scripting",
        &["none", "initial-only", "enabled"],
    ),
    (Feature::Update, "update", &["none", "slow", "fast"]),
    (
        Feature::OverflowBlock,
        "overflow-block",
        &["none", "scroll", "optional-paged", "paged"],
    ),
    (
        Feature::OverflowInline,
        "overflow-inline",
        &["none", "scroll"],
    ),
    (
        Feature::ColorGamut,
        "color-gamut",
        &["srgb", "p3", "rec2020"],
    ),
    (
        Feature::DynamicRange,
        "dynamic-range",
        &["standard", "high"],
    ),
    (
        Feature::VideoDynamicRange,
        "video-dynamic-range",
        &["standard", "high"],
    ),
];
const NUMBERS: &[(Feature, &str)] = &[
    (Feature::Color, "color"),
    (Feature::ColorIndex, "color-index"),
    (Feature::Monochrome, "monochrome"),
    (Feature::Grid, "grid"),
];
const PROBES: &[u8] = &[0, 1, 2, 4, 8, 10, 12, 16, 24, 30, 32, 48, 64];
enum Value {
    Keyword(&'static str, bool, &'static [&'static str]),
    Number(f64),
}
pub(crate) struct CapturedMedia(Vec<(Feature, Value)>);
impl CapturedMedia {
    pub(crate) fn capture(
        mut read: impl FnMut(&str) -> Result<bool, String>,
    ) -> Result<Self, String> {
        let mut values = Vec::with_capacity(KEYWORDS.len() + NUMBERS.len());
        for &(feature, name, choices) in KEYWORDS {
            for &choice in choices {
                if read(&format!("({name}:{choice})"))? {
                    values.push((
                        feature,
                        Value::Keyword(choice, read(&format!("({name})"))?, choices),
                    ));
                    break;
                }
            }
        }
        for &(feature, name) in NUMBERS {
            for &number in PROBES {
                if read(&format!("({name}:{number})"))? {
                    values.push((feature, Value::Number(f64::from(number))));
                    break;
                }
            }
        }
        Ok(Self(values))
    }
    pub(crate) fn feature(&self, feature: &MediaFeature) -> Option<bool> {
        match feature {
            QueryFeature::Boolean { name } => self.value(name).map(|value| match value {
                Value::Keyword(_, boolean, _) => *boolean,
                Value::Number(number) => *number != 0.0,
            }),
            QueryFeature::Plain { name, value } => self.compare(name, value, Compare::Equal, false),
            QueryFeature::Range {
                name,
                operator,
                value,
            } => self.compare(name, value, *operator, false),
            QueryFeature::Interval {
                name,
                start,
                start_operator,
                end,
                end_operator,
            } => {
                match (
                    self.compare(name, start, *start_operator, true),
                    self.compare(name, end, *end_operator, false),
                ) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                }
            }
        }
    }
    fn value(&self, name: &MediaFeatureName<Feature>) -> Option<&Value> {
        let MediaFeatureName::Standard(name) = name else {
            return None;
        };
        self.0
            .iter()
            .find(|(feature, _)| feature == name)
            .map(|(_, value)| value)
    }
    fn compare(
        &self,
        name: &MediaFeatureName<Feature>,
        requested: &MediaFeatureValue,
        operator: Compare,
        reverse: bool,
    ) -> Option<bool> {
        match (self.value(name)?, requested) {
            (Value::Keyword(actual, _, choices), MediaFeatureValue::Ident(requested))
                if operator == Compare::Equal =>
            {
                choices
                    .iter()
                    .any(|choice| choice.eq_ignore_ascii_case(requested.0.as_ref()))
                    .then(|| actual.eq_ignore_ascii_case(requested.0.as_ref()))
            }
            (Value::Number(actual), MediaFeatureValue::Integer(requested)) => {
                Some(super::live_layout_media::ordered_compare(
                    *actual,
                    f64::from(*requested),
                    operator,
                    reverse,
                ))
            }
            (Value::Number(actual), MediaFeatureValue::Number(requested)) => {
                Some(super::live_layout_media::ordered_compare(
                    *actual,
                    f64::from(*requested),
                    operator,
                    reverse,
                ))
            }
            (Value::Number(actual), MediaFeatureValue::Boolean(requested)) => {
                Some(super::live_layout_media::ordered_compare(
                    *actual,
                    if *requested { 1.0 } else { 0.0 },
                    operator,
                    reverse,
                ))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "media_defaults_tests.rs"]
mod tests;
