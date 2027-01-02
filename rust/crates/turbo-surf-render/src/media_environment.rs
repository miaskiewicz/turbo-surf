//! Effective native preferences. Unknown forced-color capability is never inactivity.
use cssparser::{Parser, ParserInput};
use lightningcss::media_query::MediaList;
use lightningcss::rules::CssRule;
use lightningcss::stylesheet::{ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::traits::ToCss;
use turbo_dom_layout::{ColorScheme, MediaEnvironment};
// Canonical AST serialization handles escaped identifiers and comments, including
// raw HTML media attributes which the producer static evaluator otherwise splits.
fn normalized_media(query: &str) -> Result<String, String> {
    let mut input = ParserInput::new(query);
    let mut parser = Parser::new(&mut input);
    let Ok(list) = MediaList::parse(&mut parser, &ParserOptions::default()) else {
        return Ok("not all".into());
    };
    if parser.expect_exhausted().is_err() {
        return Ok("not all".into());
    }
    // An absent/empty HTML media attribute is unrestricted, unlike an invalid query.
    if list.media_queries.is_empty() {
        return Ok("all".into());
    }
    list.to_css_string(PrinterOptions::default())
        .map_err(|_| "Screenshot media query serialization failed".into())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectiveMediaEnvironment {
    pub color_scheme: ColorScheme,
    pub forced_colors: Option<bool>,
}
impl EffectiveMediaEnvironment {
    pub fn require_forced_colors(self) -> Result<MediaEnvironment, String> {
        Ok(MediaEnvironment{color_scheme:self.color_scheme,forced_colors:self.forced_colors.ok_or("Forced-colors requires an available host capability or explicit forcedColors emulation")?})
    }
    /// Resolve one parsed static-cascade media condition. Unknown is harmless only
    /// when both possible forced-color states select the same branch.
    pub fn for_media_query(
        self,
        query: &str,
        width: f32,
        height: f32,
    ) -> Result<MediaEnvironment, String> {
        if self.forced_colors.is_some() {
            return self.require_forced_colors();
        }
        let query = normalized_media(query)?;
        let inactive = MediaEnvironment {
            color_scheme: self.color_scheme,
            forced_colors: false,
        };
        let active = MediaEnvironment {
            forced_colors: true,
            ..inactive
        };
        if turbo_dom_layout::style::screenshot_media_matches(&query, width, height, inactive)
            != turbo_dom_layout::style::screenshot_media_matches(&query, width, height, active)
        {
            return self.require_forced_colors();
        }
        Ok(inactive)
    }
}
impl EffectiveMediaEnvironment {
    pub fn for_sources(
        self,
        html: &str,
        css: &str,
        width: u32,
        height: u32,
    ) -> Result<MediaEnvironment, String> {
        if self.forced_colors.is_some() {
            return self.require_forced_colors();
        }
        let scan = SourceMedia {
            environment: self,
            width: width as f32,
            height: height as f32,
        };
        let tree = turbo_dom_parser::rtdom::Tree::parse(html);
        for style in tree.query_selector_all("style").iter().copied() {
            let outer = scan.media(tree.get_attribute(style, "media").unwrap_or(""))?;
            scan.css(&tree.text_content(style), outer)?;
        }
        if !css.trim().is_empty() {
            for link in tree.query_selector_all("link").iter().copied() {
                if tree.get_attribute(link, "rel").is_some_and(|rel| {
                    rel.split_ascii_whitespace()
                        .any(|value| value.eq_ignore_ascii_case("stylesheet"))
                }) {
                    let values = scan.media(tree.get_attribute(link, "media").unwrap_or(""))?;
                    scan.require_if_different(values)?;
                }
            }
            scan.css(css, [true, true])?;
        }
        Ok(MediaEnvironment {
            color_scheme: self.color_scheme,
            forced_colors: false,
        })
    }
}
struct SourceMedia {
    environment: EffectiveMediaEnvironment,
    width: f32,
    height: f32,
}
impl SourceMedia {
    fn media(&self, query: &str) -> Result<[bool; 2], String> {
        let query = normalized_media(query)?;
        let base = MediaEnvironment {
            color_scheme: self.environment.color_scheme,
            forced_colors: false,
        };
        Ok([
            turbo_dom_layout::style::screenshot_media_matches(
                &query,
                self.width,
                self.height,
                base,
            ),
            turbo_dom_layout::style::screenshot_media_matches(
                &query,
                self.width,
                self.height,
                MediaEnvironment {
                    forced_colors: true,
                    ..base
                },
            ),
        ])
    }
    fn require_if_different(&self, values: [bool; 2]) -> Result<(), String> {
        if values[0] != values[1] {
            self.environment.require_forced_colors()?;
        }
        Ok(())
    }
    fn css(&self, source: &str, outer: [bool; 2]) -> Result<(), String> {
        if !outer[0] && !outer[1] {
            return Ok(());
        }
        let parsed = StyleSheet::parse(
            source,
            ParserOptions {
                error_recovery: true,
                ..Default::default()
            },
        )
        .map_err(|_| "Screenshot media CSS parse failed")?;
        let mut pending = parsed
            .rules
            .0
            .iter()
            .map(|rule| (rule, outer))
            .collect::<Vec<_>>();
        while let Some((rule, parent)) = pending.pop() {
            let active = self.rule_active(rule, parent)?;
            if !active[0] && !active[1] {
                continue;
            }
            let children = rule_children(rule);
            if rule_has_effect(rule) {
                self.require_if_different(active)?;
            }
            if let Some(children) = children {
                pending.extend(children.iter().map(|rule| (rule, active)));
            }
        }
        Ok(())
    }
    fn rule_active(&self, rule: &CssRule<'_>, parent: [bool; 2]) -> Result<[bool; 2], String> {
        let values = match rule {
            CssRule::Media(rule) => self.media(
                &rule
                    .query
                    .to_css_string(PrinterOptions::default())
                    .map_err(|_| "Screenshot media query serialization failed")?,
            )?,
            CssRule::Import(rule) => self.media(
                &rule
                    .media
                    .to_css_string(PrinterOptions::default())
                    .map_err(|_| "Screenshot import media serialization failed")?,
            )?,
            CssRule::Supports(rule) => {
                let text = rule
                    .condition
                    .to_css_string(PrinterOptions::default())
                    .map_err(|_| "Screenshot supports serialization failed")?;
                let active = turbo_dom_layout::style::screenshot_supports_matches(&text);
                [active, active]
            }
            _ => [true, true],
        };
        Ok([parent[0] && values[0], parent[1] && values[1]])
    }
}
fn rule_children<'a, 'i>(rule: &'a CssRule<'i>) -> Option<&'a [CssRule<'i>]> {
    match rule {
        CssRule::Style(rule) => Some(&rule.rules.0),
        CssRule::Media(rule) => Some(&rule.rules.0),
        CssRule::Supports(rule) => Some(&rule.rules.0),
        CssRule::Container(rule) => Some(&rule.rules.0),
        CssRule::LayerBlock(rule) => Some(&rule.rules.0),
        CssRule::Scope(rule) => Some(&rule.rules.0),
        CssRule::StartingStyle(rule) => Some(&rule.rules.0),
        CssRule::MozDocument(rule) => Some(&rule.rules.0),
        CssRule::Nesting(rule) => Some(&rule.style.rules.0),
        _ => None,
    }
}
fn rule_has_effect(rule: &CssRule<'_>) -> bool {
    match rule {
        CssRule::Style(rule) => {
            !rule.declarations.declarations.is_empty()
                || !rule.declarations.important_declarations.is_empty()
        }
        CssRule::Media(_)
        | CssRule::Supports(_)
        | CssRule::Container(_)
        | CssRule::LayerBlock(_)
        | CssRule::Scope(_)
        | CssRule::StartingStyle(_)
        | CssRule::MozDocument(_)
        | CssRule::Nesting(_) => false,
        _ => true,
    }
}

impl crate::BrowserStorage {
    pub fn effective_media_environment(&self) -> EffectiveMediaEnvironment {
        self.with_emulation(|options| {
            crate::live_layout_media::HostMedia::capture(true)
                .emulated(options)
                .effective_environment()
        })
    }
    pub fn screenshot_media_for_sources(
        &self,
        html: &str,
        css: &str,
        width: u32,
        height: u32,
    ) -> Result<MediaEnvironment, String> {
        self.effective_media_environment()
            .for_sources(html, css, width, height)
    }
    pub fn screenshot_media_environment(&self) -> Result<MediaEnvironment, String> {
        self.effective_media_environment().require_forced_colors()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_stays_unknown_and_only_sensitive_queries_require_capability() {
        let unknown = EffectiveMediaEnvironment {
            color_scheme: ColorScheme::Dark,
            forced_colors: None,
        };
        assert!(unknown.require_forced_colors().is_err());
        for query in [
            "",
            "screen",
            "(min-width:1px)",
            "(made-up:yes)",
            "not (made-up:yes)",
            "(forced-colors:invalid)",
            "print and (forced-colors:active)",
            "(forced-colors:active), screen",
        ] {
            assert!(
                !unknown
                    .for_media_query(query, 400.0, 220.0)
                    .unwrap()
                    .forced_colors,
                "{query}"
            );
        }
        for query in [
            "(forced-colors:active)",
            "(forced-colors:none)",
            "(forced-colors)",
            "not (forced-colors:active)",
            r"(forced\2d colors:active)",
            "(FORCED-COLORS:/**/ACTIVE)",
        ] {
            assert!(
                unknown.for_media_query(query, 400.0, 220.0).is_err(),
                "{query}"
            );
        }
        for forced in [false, true] {
            let known = EffectiveMediaEnvironment {
                forced_colors: Some(forced),
                ..unknown
            };
            assert_eq!(known.require_forced_colors().unwrap().forced_colors, forced);
            assert_eq!(
                known
                    .for_media_query("(forced-colors:active)", 400.0, 220.0)
                    .unwrap()
                    .forced_colors,
                forced
            );
        }
    }
    #[test]
    fn public_storage_environment_uses_actual_emulation_and_reset() {
        let storage = crate::BrowserStorage::default();
        for (value, expected) in [("active", true), ("none", false)] {
            storage
                .configure_emulation(&format!(
                    r#"{{"colorScheme":"dark","forcedColors":"{value}"}}"#
                ))
                .unwrap();
            let effective = storage.effective_media_environment();
            assert_eq!(effective.color_scheme, ColorScheme::Dark);
            assert_eq!(effective.forced_colors, Some(expected));
            assert_eq!(
                storage
                    .screenshot_media_environment()
                    .unwrap()
                    .forced_colors,
                expected
            );
        }
        storage.configure_emulation("{}").unwrap();
        assert_eq!(
            storage.effective_media_environment(),
            crate::live_layout_media::HostMedia::capture(true).effective_environment()
        );
    }
    #[test]
    fn unknown_source_admission_parses_rules_not_text_and_respects_inactive_ancestors() {
        let unknown = EffectiveMediaEnvironment {
            color_scheme: ColorScheme::Light,
            forced_colors: None,
        };
        let scan = SourceMedia {
            environment: unknown,
            width: 400.0,
            height: 220.0,
        };
        assert_eq!(scan.media(""), Ok([true, true]));
        assert_eq!(scan.media("/**/"), Ok([true, true]));
        for (html, css) in [
            ("<p>normal</p>", ""),
            (
                "<script>let text='forced-colors';</script>",
                "button{content:'@media(forced-colors:active)'}",
            ),
            (
                "<style media=print>@media(forced-colors:active){b{color:red}}</style>",
                "",
            ),
            (
                "",
                "@media print{@media(forced-colors:active){b{color:red}}}",
            ),
            ("", "@media(forced-colors:invalid){b{color:red}}"),
            ("", "@media(forced-colors:active),screen{b{color:red}}"),
            (
                "<link rel=icon media='(forced-colors:active)'>",
                "b{color:red}",
            ),
            ("<link rel=stylesheet media='(forced-colors:active)'>", ""),
        ] {
            assert!(
                unknown.for_sources(html, css, 400, 220).is_ok(),
                "{html} {css}"
            );
        }
        for (html, css) in [
            (
                "<style>@media(forced-colors:active){b{color:red}}</style>",
                "",
            ),
            (
                "<style media='(forced-colors:none)'>b{color:red}</style>",
                "",
            ),
            (
                r"<style media='(forced\2d colors:active)'>b{color:red}</style>",
                "",
            ),
            (
                r"<link rel=stylesheet media='(forced\2d colors:active)'>",
                "b{color:red}",
            ),
            ("", "@layer a{@media(forced-colors:active){b{color:red}}}"),
            ("", "@import url('a.css') (forced-colors:active);"),
            (
                "<link rel=stylesheet media='(forced-colors:active)'>",
                "b{color:red}",
            ),
            (
                "",
                "@media(forced-colors:active){@media(min-width:1px){b{color:red}}}",
            ),
        ] {
            assert!(
                unknown.for_sources(html, css, 400, 220).is_err(),
                "{html} {css}"
            );
        }
        for value in [false, true] {
            let known = EffectiveMediaEnvironment {
                forced_colors: Some(value),
                ..unknown
            };
            assert_eq!(
                known
                    .for_sources(
                        "<style>@media(forced-colors:active){b{color:red}}</style>",
                        "",
                        400,
                        220
                    )
                    .unwrap()
                    .forced_colors,
                value
            );
        }
    }
    #[test]
    fn invalid_outer_media_and_non_screen_resources_do_not_require_host_capability() {
        let unknown = EffectiveMediaEnvironment {
            color_scheme: ColorScheme::Light,
            forced_colors: None,
        };
        for media in ["123", ",screen", "print"] {
            let html = format!(
                "<style media='{media}'>@media(forced-colors:active){{b{{color:red}}}}</style>"
            );
            assert!(unknown.for_sources(&html, "", 400, 220).is_ok(), "{media}");
        }
        for css in [
            "@import url('print.css') print;",
            "@font-face{font-family:fixture;src:url('fixture.woff2')}",
            "@layer fixture;",
            "@media screen{b{color:red!important}}",
            "@media(forced-colors:active){b{}}",
        ] {
            assert!(unknown.for_sources("", css, 400, 220).is_ok(), "{css}");
        }
    }
    #[test]
    fn supports_conditions_preserve_sensitive_and_inactive_ancestor_admission() {
        let unknown = EffectiveMediaEnvironment {
            color_scheme: ColorScheme::Light,
            forced_colors: None,
        };
        for css in [
            "@supports not (display:grid){@media(forced-colors:active){b{color:red}}}",
            "@supports (display:grid){@media print{@media(forced-colors:active){b{color:red}}}}",
            "@supports (display:grid){b{color:red}}",
        ] {
            assert!(unknown.for_sources("", css, 400, 220).is_ok(), "{css}");
        }
        for css in [
            "@supports (display:grid){@media(forced-colors:active){b{color:red}}}",
            "@media(forced-colors:none){@supports (display:grid){b{color:red!important}}}",
        ] {
            let error = unknown.for_sources("", css, 400, 220).unwrap_err();
            assert!(
                error.contains("available host capability"),
                "{css}: {error}"
            );
        }
    }
    #[test]
    fn nested_rule_groups_keep_forced_color_dependencies_and_empty_styles_inert() {
        let unknown = EffectiveMediaEnvironment {
            color_scheme: ColorScheme::Light,
            forced_colors: None,
        };
        for css in [
            "@container (min-width:1px){@media(forced-colors:active){b{color:red}}}",
            "@scope (.fixture){@media(forced-colors:active){b{color:red}}}",
            "@starting-style{@media(forced-colors:active){b{color:red}}}",
            "@-moz-document url-prefix(){@media(forced-colors:active){b{color:red}}}",
            "b{@nest & strong{@media(forced-colors:active){color:red}}}",
            "b{@media(forced-colors:active){color:red!important}}",
        ] {
            let error = unknown.for_sources("", css, 400, 220).unwrap_err();
            assert!(
                error.contains("available host capability"),
                "{css}: {error}"
            );
        }
        for css in [
            "b{@nest & strong{}}",
            "@supports (display:grid){b{}}",
            "@media(forced-colors:active){b{& strong{}}}",
        ] {
            assert!(unknown.for_sources("", css, 400, 220).is_ok(), "{css}");
        }
    }
}
