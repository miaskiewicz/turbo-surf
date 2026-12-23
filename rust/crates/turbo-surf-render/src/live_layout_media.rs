//! Typed viewport media evaluation. Hardware/preferences require real host data;
//! a missing capability never silently makes a media condition true.
use cssparser::{Parser, ParserInput};
use lightningcss::media_query::{
    MediaCondition, MediaFeature, MediaFeatureComparison as Compare, MediaFeatureId as Feature,
    MediaFeatureName, MediaFeatureValue, MediaList, MediaType, Operator, Qualifier, QueryFeature,
};
use lightningcss::stylesheet::ParserOptions;
use lightningcss::values::length::{Length, LengthValue};
use lightningcss::values::resolution::Resolution;

/// A CSS `<resolution>` in dots-per-px (`resolution`/`device-pixel-ratio` are
/// compared in dppx, where 1dppx == 96dpi).
fn resolution_dppx(resolution: &Resolution) -> f64 {
    match resolution {
        Resolution::Dpi(dpi) => f64::from(*dpi) / 96.0,
        Resolution::Dpcm(dpcm) => f64::from(*dpcm) * 2.54 / 96.0,
        Resolution::Dppx(dppx) => f64::from(*dppx),
    }
}

/// Log an unmodeled standard media feature once per distinct feature, then let it
/// evaluate as unknown. Keeps a page full of the same retina query to one line.
fn log_unsupported_media_feature(feature: &str) {
    thread_local! {
        static WARNED: std::cell::RefCell<std::collections::HashSet<String>> =
            std::cell::RefCell::new(std::collections::HashSet::new());
    }
    let first_time = WARNED.with(|warned| warned.borrow_mut().insert(feature.to_string()));
    if first_time {
        eprintln!(
            "turbo-surf live layout: unmodeled media feature evaluates as no-match ({feature})"
        );
    }
}

/// Native capabilities captured before guest scripts. Appearance refreshes at
/// media reads. None means unavailable, never an inferred negative answer.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct HostMedia {
    forced_colors: Option<bool>,
    increased_contrast: Option<bool>,
    dark_scheme: Option<bool>,
    follows_host_scheme: bool,
    reduced_motion: Option<bool>,
    reduced_transparency: Option<bool>,
    pointer: Option<bool>,
    hover: Option<bool>,
}
impl HostMedia {
    pub(crate) fn capture(native_pointer: bool) -> Self {
        #[cfg(target_os = "macos")]
        let value = macos::capture();
        #[cfg(not(target_os = "macos"))]
        let value = Self::default();
        // This browserless view implements mouse input and hit testing through
        // its installed native driver, independently of attached OS devices.
        Self {
            dark_scheme: Some(turbo_surf_core::host_preferences::color_scheme() == "dark"),
            follows_host_scheme: true,
            pointer: native_pointer.then_some(true),
            hover: native_pointer.then_some(true),
            ..value
        }
    }
    pub(crate) fn emulated(self, options: &crate::browser_emulation::BrowserEmulation) -> Self {
        self.with_preferences(options, turbo_surf_core::host_preferences::color_scheme)
    }
    fn with_preferences(
        mut self,
        options: &crate::browser_emulation::BrowserEmulation,
        host_scheme: impl FnOnce() -> &'static str,
    ) -> Self {
        if self.follows_host_scheme {
            self.dark_scheme = Some(host_scheme() == "dark");
        }
        if let Some(scheme) = options.color_scheme.as_deref() {
            self.dark_scheme = Some(scheme == "dark");
        }
        if let Some(motion) = options.reduced_motion.as_deref() {
            self.reduced_motion = Some(motion == "reduce");
        }
        if let Some(value) = options.forced_colors {
            self.forced_colors = Some(value == crate::browser_emulation::ForcedColors::Active);
        }
        self
    }
    pub(crate) fn effective_environment(self) -> crate::EffectiveMediaEnvironment {
        crate::EffectiveMediaEnvironment {
            color_scheme: if self.dark_scheme == Some(true) {
                turbo_dom_layout::ColorScheme::Dark
            } else {
                turbo_dom_layout::ColorScheme::Light
            },
            forced_colors: self.forced_colors,
        }
    }
    fn keyword(self, feature: Feature) -> Result<Option<(&'static str, bool)>, String> {
        let (value, positive, negative) = match feature {
            Feature::ForcedColors => (self.forced_colors, "active", "none"),
            Feature::PrefersContrast => (self.increased_contrast, "more", "no-preference"),
            Feature::PrefersColorScheme => (self.dark_scheme, "dark", "light"),
            Feature::PrefersReducedMotion => (self.reduced_motion, "reduce", "no-preference"),
            Feature::PrefersReducedTransparency => {
                (self.reduced_transparency, "reduce", "no-preference")
            }
            Feature::Pointer | Feature::AnyPointer => (self.pointer, "fine", "none"),
            Feature::Hover | Feature::AnyHover => (self.hover, "hover", "none"),
            _ => return Ok(None),
        };
        let Some(value) = value else {
            return Err(format!(
                "native live layout media requires host capability {feature:?}"
            ));
        };
        let boolean = feature == Feature::PrefersColorScheme || value;
        Ok(Some((if value { positive } else { negative }, boolean)))
    }
}
#[cfg(target_os = "macos")]
mod macos {
    use super::HostMedia;
    use std::ffi::{c_char, c_void};
    type Id = *mut c_void;
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {}
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Id;
        fn objc_autoreleasePoolPop(pool: Id);
    }
    struct Pool(Id);
    impl Drop for Pool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) }
        }
    }
    unsafe fn selector(name: &[u8]) -> Id {
        sel_registerName(name.as_ptr().cast())
    }
    unsafe fn object(receiver: Id, name: &[u8]) -> Id {
        let call: unsafe extern "C" fn(Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call(receiver, selector(name))
    }
    unsafe fn flag(receiver: Id, name: &[u8]) -> Option<bool> {
        if receiver.is_null() {
            return None;
        }
        let responds: unsafe extern "C" fn(Id, Id, Id) -> bool =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let method = selector(name);
        if !responds(receiver, selector(b"respondsToSelector:\0"), method) {
            return None;
        }
        let call: unsafe extern "C" fn(Id, Id) -> bool =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        Some(call(receiver, method))
    }
    pub(super) fn capture() -> HostMedia {
        unsafe {
            let _pool = Pool(objc_autoreleasePoolPush());
            let class = objc_getClass(c"NSWorkspace".as_ptr());
            let workspace = if class.is_null() {
                std::ptr::null_mut()
            } else {
                object(class, b"sharedWorkspace\0")
            };
            HostMedia {
                // macOS accessibility contrast changes contrast preference, not
                // the forced palette. The native view has no page-color override.
                forced_colors: Some(false),
                increased_contrast: flag(
                    workspace,
                    b"accessibilityDisplayShouldIncreaseContrast\0",
                ),
                dark_scheme: Some(turbo_surf_core::host_preferences::color_scheme() == "dark"),
                follows_host_scheme: true,
                reduced_motion: flag(workspace, b"accessibilityDisplayShouldReduceMotion\0"),
                reduced_transparency: flag(
                    workspace,
                    b"accessibilityDisplayShouldReduceTransparency\0",
                ),
                ..HostMedia::default()
            }
        }
    }
}

pub(crate) struct ViewportMedia {
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) initial_font_size: f32,
    /// Device pixel ratio, in dppx, for `resolution` / `-webkit-device-pixel-ratio`.
    pub(crate) device_scale: f32,
    pub(crate) host: HostMedia,
}

impl ViewportMedia {
    pub(crate) fn matches(&self, source: &str) -> Result<bool, String> {
        self.matches_with(source, &mut |feature| self.feature(feature))
    }
    pub(crate) fn matches_with(
        &self,
        source: &str,
        evaluate: &mut dyn FnMut(&MediaFeature) -> Result<Option<bool>, String>,
    ) -> Result<bool, String> {
        if ![self.width, self.height]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
            || !self.initial_font_size.is_finite()
            || self.initial_font_size <= 0.0
        {
            return Err(
                "native media viewport must be finite and non-negative; font size must be positive"
                    .into(),
            );
        }
        let mut input = ParserInput::new(source);
        let mut parser = Parser::new(&mut input);
        let Ok(list) = MediaList::parse(&mut parser, &ParserOptions::default()) else {
            return Ok(false);
        };
        if parser.expect_exhausted().is_err() {
            return Ok(false);
        }
        if list.media_queries.is_empty() {
            return Ok(true);
        }
        let mut unavailable = None;
        for query in &list.media_queries {
            let media = matches!(query.media_type, MediaType::Screen | MediaType::All);
            let condition = if media {
                query
                    .condition
                    .as_ref()
                    .map_or(Ok(Some(true)), |c| Self::condition_with(c, evaluate))
            } else {
                Ok(Some(false))
            };
            match condition {
                // An unknown result never matches, negated or not.
                Ok(Some(value)) => {
                    if value != (query.qualifier == Some(Qualifier::Not)) {
                        return Ok(true);
                    }
                }
                Ok(None) => {}
                Err(error) => {
                    unavailable.get_or_insert(error);
                }
            }
        }
        unavailable.map_or(Ok(false), Err)
    }

    /// Media Queries 4 three-valued evaluation: `None` is "unknown" (an unknown
    /// feature name or an invalid value); `not` keeps it unknown and `and`/`or`
    /// follow Kleene logic. `Err` is a feature the native host cannot evaluate.
    fn condition_with(
        condition: &MediaCondition,
        evaluate: &mut dyn FnMut(&MediaFeature) -> Result<Option<bool>, String>,
    ) -> Result<Option<bool>, String> {
        match condition {
            MediaCondition::Feature(feature) => evaluate(feature),
            MediaCondition::Not(inner) => {
                Ok(Self::condition_with(inner, evaluate)?.map(|value| !value))
            }
            MediaCondition::Operation {
                operator,
                conditions,
            } => {
                let and = *operator == Operator::And;
                let mut unknown = false;
                let mut unavailable = None;
                for condition in conditions {
                    match Self::condition_with(condition, evaluate) {
                        Ok(Some(value)) if value != and => return Ok(Some(value)),
                        Ok(Some(_)) => {}
                        Ok(None) => unknown = true,
                        Err(error) => {
                            unavailable.get_or_insert(error);
                        }
                    }
                }
                unavailable.map_or(Ok((!unknown).then_some(and)), Err)
            }
            MediaCondition::Unknown(_) => Ok(None),
        }
    }

    pub(crate) fn host_feature(
        &self,
        feature: &MediaFeature,
    ) -> Option<Result<Option<bool>, String>> {
        let name = match feature {
            QueryFeature::Plain { name, .. }
            | QueryFeature::Boolean { name }
            | QueryFeature::Range { name, .. }
            | QueryFeature::Interval { name, .. } => name,
        };
        match name {
            MediaFeatureName::Custom(_) | MediaFeatureName::Unknown(_) => {
                Some(self.feature(feature))
            }
            MediaFeatureName::Standard(
                Feature::ForcedColors
                | Feature::PrefersContrast
                | Feature::PrefersColorScheme
                | Feature::PrefersReducedMotion
                | Feature::PrefersReducedTransparency
                | Feature::Pointer
                | Feature::AnyPointer
                | Feature::Hover
                | Feature::AnyHover
                | Feature::Width
                | Feature::Height
                | Feature::AspectRatio
                | Feature::Orientation
                | Feature::Resolution
                | Feature::WebKitDevicePixelRatio
                | Feature::DeviceWidth
                | Feature::DeviceHeight
                | Feature::DeviceAspectRatio,
            ) => Some(self.feature(feature)),
            _ => None,
        }
    }
    fn feature(&self, feature: &MediaFeature) -> Result<Option<bool>, String> {
        match feature {
            QueryFeature::Plain { name, value } => self.compare(name, value, Compare::Equal, false),
            QueryFeature::Boolean { name } => {
                if let MediaFeatureName::Standard(Feature::AspectRatio) = name {
                    return Ok(Some(true));
                }
                if let MediaFeatureName::Standard(feature) = name {
                    if let Some((_, value)) = self.host.keyword(*feature)? {
                        return Ok(Some(value));
                    }
                }
                Ok(self.actual(name)?.map(|value| value != 0.0))
            }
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
                let start = self.compare(name, start, *start_operator, true)?;
                let end = self.compare(name, end, *end_operator, false)?;
                Ok(match (start, end) {
                    (Some(false), _) | (_, Some(false)) => Some(false),
                    (Some(true), Some(true)) => Some(true),
                    _ => None,
                })
            }
        }
    }

    fn compare(
        &self,
        name: &MediaFeatureName<Feature>,
        value: &MediaFeatureValue,
        operator: Compare,
        reverse: bool,
    ) -> Result<Option<bool>, String> {
        if matches!(name, MediaFeatureName::Standard(Feature::AspectRatio)) {
            let MediaFeatureValue::Ratio(value) = value else {
                return Ok(Some(false));
            };
            // Compare ratios as products: zero-sized CSS viewports are valid,
            // and dividing either ratio would discard their defined ordering.
            let actual = f64::from(self.width) * f64::from(value.1);
            // Blink 155 media_query_exp.cc canonicalizes authored 0/0 to 1/0.
            let numerator = if value.0 == 0.0 && value.1 == 0.0 {
                1.0
            } else {
                value.0
            };
            let requested = f64::from(self.height) * f64::from(numerator);
            return Ok(Some(ordered_compare(actual, requested, operator, reverse)));
        }
        if let MediaFeatureName::Standard(feature) = name {
            if let Some(choices) = host_keywords(*feature) {
                return self.compare_host(*feature, value, operator, choices);
            }
        }
        let Some(actual) = self.actual(name)? else {
            return Ok(None);
        };
        if matches!(name, MediaFeatureName::Standard(Feature::Orientation)) {
            return Ok(match value {
                MediaFeatureValue::Ident(value) => match value.0.as_ref() {
                    "portrait" => Some(self.height >= self.width),
                    "landscape" => Some(self.width > self.height),
                    _ => None,
                },
                _ => None,
            });
        }
        Ok(self
            .value(value)?
            .map(|value| ordered_compare(actual, value, operator, reverse)))
    }

    fn compare_host(
        &self,
        feature: Feature,
        value: &MediaFeatureValue,
        operator: Compare,
        choices: &[&str],
    ) -> Result<Option<bool>, String> {
        let (MediaFeatureValue::Ident(requested), Compare::Equal) = (value, operator) else {
            return Ok(None);
        };
        if !choices
            .iter()
            .any(|choice| choice.eq_ignore_ascii_case(requested.0.as_ref()))
        {
            return Ok(None);
        }
        Ok(self
            .host
            .keyword(feature)?
            .map(|(actual, _)| actual.eq_ignore_ascii_case(requested.0.as_ref())))
    }

    fn actual(&self, name: &MediaFeatureName<Feature>) -> Result<Option<f64>, String> {
        match name {
            MediaFeatureName::Standard(Feature::Width) => Ok(Some(f64::from(self.width))),
            MediaFeatureName::Standard(Feature::Height) => Ok(Some(f64::from(self.height))),
            MediaFeatureName::Standard(Feature::Orientation) => Ok(Some(1.0)),
            // resolution / -webkit-device-pixel-ratio resolve to the device pixel
            // ratio in dppx (parity with the browser-env matchMedia binding).
            MediaFeatureName::Standard(Feature::Resolution | Feature::WebKitDevicePixelRatio) => {
                Ok(Some(f64::from(self.device_scale)))
            }
            // Any other standard numeric feature we do not model (e.g. color-gamut)
            // evaluates as unknown — never matching, like an unknown author feature —
            // and is logged once. It must not abort layout: a single such query
            // otherwise zeroed the whole document's geometry.
            MediaFeatureName::Standard(feature) => {
                log_unsupported_media_feature(&format!("{feature:?}"));
                Ok(None)
            }
            // Unknown author-defined feature names evaluate as unknown (never a
            // match, including under `not`); they differ from known host features.
            MediaFeatureName::Custom(_) | MediaFeatureName::Unknown(_) => Ok(None),
        }
    }

    /// A length for the viewport's width/height features; any other value type is
    /// invalid there and evaluates as unknown.
    fn value(&self, value: &MediaFeatureValue) -> Result<Option<f64>, String> {
        match value {
            MediaFeatureValue::Length(Length::Value(LengthValue::Em(v) | LengthValue::Rem(v))) => {
                Ok(Some(f64::from(*v) * f64::from(self.initial_font_size)))
            }
            MediaFeatureValue::Length(length) => length
                .to_px()
                .map(|value| Some(f64::from(value)))
                .ok_or("native media length requires unresolved font/viewport/calc units".into()),
            // resolution values (2dppx, 192dpi) and the unitless -webkit-device-
            // pixel-ratio number both compare in dppx.
            MediaFeatureValue::Resolution(resolution) => Ok(Some(resolution_dppx(resolution))),
            MediaFeatureValue::Number(number) => Ok(Some(f64::from(*number))),
            MediaFeatureValue::Integer(number) => Ok(Some(f64::from(*number))),
            _ => Ok(None),
        }
    }
}

fn host_keywords(feature: Feature) -> Option<&'static [&'static str]> {
    match feature {
        Feature::ForcedColors => Some(&["active", "none"]),
        Feature::PrefersContrast => Some(&["more", "less", "custom", "no-preference"]),
        Feature::PrefersColorScheme => Some(&["dark", "light"]),
        Feature::PrefersReducedMotion | Feature::PrefersReducedTransparency => {
            Some(&["reduce", "no-preference"])
        }
        Feature::Pointer | Feature::AnyPointer => Some(&["none", "fine", "coarse"]),
        Feature::Hover | Feature::AnyHover => Some(&["none", "hover"]),
        _ => None,
    }
}

pub(crate) fn ordered_compare(left: f64, right: f64, operator: Compare, reverse: bool) -> bool {
    let (left, right) = if reverse {
        (right, left)
    } else {
        (left, right)
    };
    compare(left, right, operator)
}

fn compare(left: f64, right: f64, operator: Compare) -> bool {
    match operator {
        Compare::Equal => left == right,
        Compare::GreaterThan => left > right,
        Compare::GreaterThanEqual => left >= right,
        Compare::LessThan => left < right,
        Compare::LessThanEqual => left <= right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_preference_values_stay_unknown_under_negation_without_host_reads() {
        for feature in [
            "forced-colors",
            "prefers-contrast",
            "prefers-color-scheme",
            "prefers-reduced-motion",
            "prefers-reduced-transparency",
            "pointer",
            "any-pointer",
            "hover",
            "any-hover",
        ] {
            for query in [
                format!("({feature}:made-up)"),
                format!("not ({feature}:made-up)"),
                format!("not ({feature}:1px)"),
            ] {
                assert_eq!(viewport().matches(&query), Ok(false), "{query}");
            }
        }
    }

    #[test]
    fn appearance_refreshes_on_existing_media_and_explicit_preferences_win() {
        let host = HostMedia::capture(true);
        assert!(host.follows_host_scheme);
        assert_eq!(
            host.emulated(&Default::default())
                .keyword(Feature::PrefersColorScheme)
                .unwrap(),
            Some((turbo_surf_core::host_preferences::color_scheme(), true))
        );
        let captured = HostMedia {
            dark_scheme: Some(false),
            follows_host_scheme: true,
            ..Default::default()
        };
        for host in ["dark", "light", "dark"] {
            let current = captured.with_preferences(&Default::default(), || host);
            assert_eq!(
                current.keyword(Feature::PrefersColorScheme).unwrap(),
                Some((host, true))
            );
            for explicit in ["dark", "light", "no-preference"] {
                let options = crate::browser_emulation::BrowserEmulation {
                    color_scheme: Some(explicit.into()),
                    ..Default::default()
                };
                let expected = if explicit == "dark" { "dark" } else { "light" };
                assert_eq!(
                    captured
                        .with_preferences(&options, || host)
                        .keyword(Feature::PrefersColorScheme)
                        .unwrap(),
                    Some((expected, true))
                );
            }
        }
        let unavailable = HostMedia::default().with_preferences(&Default::default(), || {
            panic!("unsupported hosts have no reader")
        });
        assert!(unavailable.keyword(Feature::PrefersColorScheme).is_err());
    }
    #[test]
    fn emulation_overrides_native_media_preferences_without_changing_defaults() {
        let base = HostMedia {
            dark_scheme: Some(false),
            reduced_motion: Some(false),
            ..Default::default()
        };
        let options = crate::browser_emulation::BrowserEmulation {
            color_scheme: Some("dark".into()),
            reduced_motion: Some("reduce".into()),
            ..Default::default()
        };
        let emulated = base.emulated(&options);
        assert_eq!(
            emulated.keyword(Feature::PrefersColorScheme).unwrap(),
            Some(("dark", true))
        );
        assert_eq!(
            emulated.keyword(Feature::PrefersReducedMotion).unwrap(),
            Some(("reduce", true))
        );
        assert!(base.emulated(&Default::default()) == base);
    }
    fn viewport() -> ViewportMedia {
        ViewportMedia {
            width: 800.0,
            height: 600.0,
            initial_font_size: 16.0,
            device_scale: 1.0,
            host: HostMedia::default(),
        }
    }
    /// Chrome 156 (156.0.8078.4, headless) `matchMedia(query).matches` in an
    /// 800x600 iframe on a localhost page.
    #[test]
    fn boolean_ratio_orientation_and_unknown_conditions_match_chrome() {
        for (query, chrome) in [
            ("(width)", true),
            ("(height)", true),
            ("(aspect-ratio)", true),
            ("(aspect-ratio: 4)", false),
            ("(orientation: 1px)", false),
            ("(orientation: diagonal)", false),
            ("(orientation)", true),
            ("(width: 1/2)", false),
            ("(width: red)", false),
            ("(min-width: 799.5px) and (max-width: 800.5px)", true),
            ("not ((width: 1px) or (unknown-x: 1))", false),
            ("(width: 800px) or (height: 1px)", true),
            ("((width: 1px) and (height: 600px))", false),
            ("not all and (width: 800px)", false),
            ("screen and (not (width: 1px))", true),
            ("(width >= 50em)", true),
            ("(400px <= width <= 800px)", true),
            // Unknown features and invalid values are "unknown": `not` keeps them
            // unknown and an unknown query does not match.
            ("not (unknown-feature: invalid)", false),
            ("not screen and (unknown-x)", false),
            ("not (orientation: 1px)", false),
            ("not (aspect-ratio: 4)", true),
            ("not (foo bar)", false),
            ("(foo bar)", false),
            ("not (width: red)", false),
            ("not (width: 1/2)", false),
            ("(width: 800px) and (not (unknown-x))", false),
            ("not ((width: 800px) or (unknown-x))", false),
            ("(width: 800px) or (unknown-x: 1)", true),
            ("not ((width: 800px) and (unknown-x: 1))", false),
            ("not (orientation: diagonal)", false),
        ] {
            assert_eq!(viewport().matches(query), Ok(chrome), "{query}");
        }
    }
    #[test]
    fn viewport_features_use_actual_dimensions_ranges_negation_and_initial_font_units() {
        for query in [
            "",
            "screen",
            "not print",
            "(width: 800px)",
            "(min-width: 50em)",
            "(max-height: 37.5rem)",
            "(600px < width <= 800px)",
            "(aspect-ratio: 4 / 3)",
            "(orientation: landscape)",
            "print, screen and (width > 700px)",
        ] {
            assert!(viewport().matches(query).unwrap(), "{query}");
        }
        for query in [
            "print",
            "not screen",
            "(width < 800px)",
            "(min-width: 51em)",
            "(orientation: portrait)",
            "(unknown-feature: invalid)",
            "???",
        ] {
            assert!(!viewport().matches(query).unwrap(), "{query}");
        }
        let square = ViewportMedia {
            width: 600.0,
            height: 600.0,
            initial_font_size: 16.0,
            device_scale: 1.0,
            host: HostMedia::default(),
        };
        assert!(square.matches("(orientation: portrait)").unwrap());
    }
    #[test]
    fn missing_known_host_features_and_invalid_viewports_are_explicit() {
        assert!(viewport()
            .matches("(hover: hover)")
            .unwrap_err()
            .contains("host capability"));
        assert!(viewport()
            .matches("(prefers-color-scheme: light)")
            .unwrap_err()
            .contains("host capability"));
        assert!(viewport()
            .matches("(width: 10ch)")
            .unwrap_err()
            .contains("unresolved"));
        for invalid in [-1.0, f32::NAN, f32::INFINITY] {
            assert!(ViewportMedia {
                width: invalid,
                ..viewport()
            }
            .matches("screen")
            .is_err());
            assert!(ViewportMedia {
                height: invalid,
                ..viewport()
            }
            .matches("screen")
            .is_err());
        }
        for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(ViewportMedia {
                initial_font_size: invalid,
                ..viewport()
            }
            .matches("screen")
            .is_err());
        }
    }
    #[test]
    fn zero_sized_viewport_media_matches_independent_chrome_ratio_controls() {
        use sha2::{Digest, Sha256};
        let source = include_str!("../../../../harness/detection/native-iframe-layout-probe.js");
        let control: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../harness/detection/fixtures/native-iframe-layout-chrome155.json"
        ))
        .unwrap();
        assert_eq!(
            control["probeSha256"],
            format!("{:x}", Sha256::digest(source))
        );
        assert_eq!(control["errors"], serde_json::json!([]));
        for case in control["result"].as_array().unwrap() {
            let Some(media) = case["media"].as_object() else {
                continue;
            };
            let view = ViewportMedia {
                width: case["viewport"][0].as_f64().unwrap() as f32,
                height: case["viewport"][1].as_f64().unwrap() as f32,
                ..viewport()
            };
            for (query, expected) in media {
                assert_eq!(
                    view.matches(query).unwrap(),
                    expected.as_bool().unwrap(),
                    "{} {query}",
                    case["name"]
                );
            }
        }
    }
    #[test]
    fn logically_decisive_viewport_conditions_do_not_require_unrelated_host_features() {
        let view = viewport();
        assert!(view.matches("(prefers-color-scheme:dark), screen").unwrap());
        assert!(!view
            .matches("(prefers-color-scheme:dark) and (width:1px)")
            .unwrap());
        assert!(view
            .matches("(prefers-color-scheme:dark) or (width:800px)")
            .unwrap());
        assert!(view
            .matches("not ((prefers-color-scheme:dark) and (width:1px))")
            .unwrap());
        assert!(view
            .matches("(prefers-color-scheme:dark) and (width:800px)")
            .is_err());
    }
    #[test]
    fn media_queries_reject_trailing_tokens_and_unmodeled_features_are_no_match() {
        let view = viewport();
        assert!(!view.matches("screen trailing-token").unwrap());
        assert!(!view.matches("(width:800px) trailing-token").unwrap());
        assert!(view.matches("(width:800px)").unwrap());
        // A standard numeric feature we still do not model (color-gamut) evaluates
        // as unknown — no match — never aborting layout.
        assert!(!view.matches("(color-gamut:srgb)").unwrap());
        assert!(!view.matches("(1px < unknown-feature < 1000px)").unwrap());
        assert!(view.matches("(1px < width < 1000px)").unwrap());
        assert!(view.matches("screen, (resolution:1dppx)").unwrap());
    }

    #[test]
    fn resolution_and_device_pixel_ratio_resolve_against_the_device_scale() {
        // At DPR 1 the viewport is exactly 1dppx.
        let standard = viewport();
        assert!(standard.matches("(resolution:1dppx)").unwrap());
        assert!(standard.matches("(max-resolution:1dppx)").unwrap());
        assert!(!standard.matches("(min-resolution:1.5dppx)").unwrap());
        assert!(!standard
            .matches("(-webkit-min-device-pixel-ratio:1.5)")
            .unwrap());
        // A retina viewport (DPR 2) matches high-resolution and webkit DPR queries,
        // and resolves dpi/dpcm units (192dpi == 2dppx).
        let retina = ViewportMedia {
            device_scale: 2.0,
            ..viewport()
        };
        assert!(retina.matches("(min-resolution:1.5dppx)").unwrap());
        assert!(retina.matches("(resolution:192dpi)").unwrap());
        assert!(retina
            .matches("(-webkit-min-device-pixel-ratio:1.5)")
            .unwrap());
        assert!(retina.matches("(-webkit-device-pixel-ratio:2)").unwrap());
        assert!(!retina.matches("(max-resolution:1dppx)").unwrap());
    }

    #[test]
    fn resolution_dppx_converts_every_unit() {
        // CSSNumber is f32, so compare with an f32-scale tolerance.
        assert!((resolution_dppx(&Resolution::Dppx(2.0)) - 2.0).abs() < 1e-6);
        assert!((resolution_dppx(&Resolution::Dpi(192.0)) - 2.0).abs() < 1e-6);
        assert!((resolution_dppx(&Resolution::Dpcm(96.0 / 2.54)) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn unmodeled_media_feature_logs_once_then_evaluates_no_match() {
        // Exercises the dedup logger: repeated unmodeled features never match and
        // never abort, and logging a second identical feature is a no-op.
        let view = viewport();
        assert!(!view.matches("(color-gamut:p3)").unwrap());
        assert!(!view.matches("(color-gamut:p3)").unwrap());
        log_unsupported_media_feature("TestFeature");
        log_unsupported_media_feature("TestFeature");
    }

    #[test]
    fn captured_host_modes_use_real_keyword_and_boolean_semantics() {
        let host = HostMedia {
            forced_colors: Some(true),
            increased_contrast: Some(true),
            dark_scheme: Some(true),
            follows_host_scheme: false,
            reduced_motion: Some(true),
            reduced_transparency: Some(true),
            pointer: Some(true),
            hover: Some(true),
        };
        let active = ViewportMedia { host, ..viewport() };
        for query in [
            "(forced-colors)",
            "(forced-colors: active)",
            "(prefers-contrast)",
            "(prefers-contrast: more)",
            "(prefers-color-scheme)",
            "(prefers-color-scheme: dark)",
            "(prefers-reduced-motion: reduce)",
            "(prefers-reduced-transparency: reduce)",
            "(pointer: fine)",
            "(any-pointer: fine)",
            "(hover: hover)",
            "(any-hover: hover)",
        ] {
            assert!(active.matches(query).unwrap(), "{query}");
        }
        for query in [
            "(forced-colors: none)",
            "(forced-colors: invalid)",
            "(prefers-contrast: no-preference)",
            "(prefers-contrast: less)",
            "(prefers-contrast: custom)",
            "(prefers-color-scheme: light)",
            "(prefers-reduced-motion: no-preference)",
            "(prefers-reduced-transparency: no-preference)",
            "(pointer: coarse)",
            "(hover: none)",
        ] {
            assert!(!active.matches(query).unwrap(), "{query}");
        }
        let inactive = ViewportMedia {
            host: HostMedia {
                forced_colors: Some(false),
                increased_contrast: Some(false),
                dark_scheme: Some(false),
                follows_host_scheme: false,
                reduced_motion: Some(false),
                reduced_transparency: Some(false),
                pointer: Some(false),
                hover: Some(false),
            },
            ..viewport()
        };
        for query in [
            "(forced-colors: none)",
            "(prefers-contrast: no-preference)",
            "(prefers-color-scheme)",
            "(prefers-color-scheme: light)",
            "(prefers-reduced-motion: no-preference)",
            "(prefers-reduced-transparency: no-preference)",
            "(pointer: none)",
            "(hover: none)",
        ] {
            assert!(inactive.matches(query).unwrap(), "{query}");
        }
        for query in [
            "(forced-colors)",
            "(prefers-contrast)",
            "(prefers-reduced-motion)",
            "(prefers-reduced-transparency)",
            "(pointer)",
            "(hover)",
        ] {
            assert!(!inactive.matches(query).unwrap(), "{query}");
        }
        assert!(viewport()
            .matches("(forced-colors: none)")
            .unwrap_err()
            .contains("host capability"));
        assert!(viewport()
            .matches("(prefers-contrast: no-preference)")
            .unwrap_err()
            .contains("host capability"));
    }
}
