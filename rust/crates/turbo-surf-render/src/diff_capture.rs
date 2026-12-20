//! Immutable raster inputs from the selected document's resident native state.
use super::*;
use turbo_dom_browser_env::host_internals as host;
use turbo_dom_raster::{
    CanvasContents, IdlStates, PreparedScreenshot, ScreenshotOptions, ScreenshotRect, Viewport,
};

use base64::Engine as _;
#[path = "diff_inline_images.rs"]
mod inline_images;
fn active_css(
    input: &crate::live_layout_dom::NativeLayoutInput<'_>,
    conditions: &impl crate::live_stylesheets::Conditions,
) -> Result<String, String> {
    if input.tree.composition.as_ref().is_some_and(|graph| {
        graph
            .scopes
            .values()
            .collect::<std::collections::HashSet<_>>()
            .len()
            > 1
    }) {
        return Err("Diff capture of shadow-scoped styles is unavailable".into());
    }
    let rules = crate::live_stylesheets::active_rule_snapshots(&input.sheets, conditions)?;
    if rules.iter().any(|rule| !rule.containers.is_empty()) {
        return Err("Diff capture of container-scoped styles is unavailable".into());
    }
    if rules
        .iter()
        .flat_map(|rule| turbo_dom_raster::image_urls_in_css(&rule.text))
        .any(|reference| url::Url::parse(&reference).is_err())
    {
        return Err("Relative CSS image provenance unavailable for resident diff capture".into());
    }
    let css = rules
        .iter()
        .map(|rule| rule.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if css.len() > 1024 * 1024 {
        return Err("Diff active CSS exceeds 1 MiB".into());
    }
    Ok(css)
}
fn image_refs(html: &str, css: &str) -> Result<Vec<String>, String> {
    let refs = turbo_dom_raster::image_urls(html)
        .into_iter()
        .chain(turbo_dom_raster::image_urls_in_css(css))
        .filter(|reference| !reference.starts_with("data:"))
        .collect::<std::collections::BTreeSet<_>>();
    if refs.len() > 60 {
        return Err("Diff capture exceeds 60 resident image references".into());
    }
    Ok(refs.into_iter().collect())
}
fn images(encoded: &str, refs: &[String]) -> Result<turbo_dom_raster::ImageAssets, String> {
    let snapshot: serde_json::Value =
        serde_json::from_str(encoded).map_err(|e| format!("Invalid resident diff images: {e}"))?;
    let mut assets = turbo_dom_raster::ImageAssets::new();
    for reference in refs {
        let text = snapshot["images"][reference].as_str().ok_or_else(|| {
            format!("Diff image is not resident in the captured document: {reference}")
        })?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(text)
            .map_err(|_| "Invalid resident diff image bytes")?;
        assets.insert(reference.clone(), bytes);
    }
    Ok(assets)
}
impl PageSession {
    /// Paint only already-loaded native styles/fonts/images. Never refetch resources.
    pub fn diff_capture_in_document(
        &mut self,
        handle: &DocumentHandle,
        html: &str,
        canvases: &CanvasContents,
        idl: &IdlStates,
        capture: (Viewport, bool, Option<ScreenshotRect>),
    ) -> Result<Vec<u8>, String> {
        let (viewport, full_page, clip) = capture;
        if html.len() > 16 * 1024 * 1024 {
            return Err("Diff HTML exceeds 16 MiB".into());
        }
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        v8::tc_scope!(let scope,scope);
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Diff document unavailable")?;
        let _document = host::enter_document_of(scope, document);
        let input = crate::live_layout_dom::capture_document(scope, document)?;
        let conditions = crate::live_layout_backend::viewport(scope, context)?;
        let css = active_css(&input, conditions.as_ref())?;
        let refs = image_refs(html, &css)?;
        let query =
            serde_json::json!({"refs":refs,"maxBytes":16*1024*1024,"decoded":true}).to_string();
        let encoded =
            crate::runtime::resident_image_assets::snapshot_in_context(scope, context, &query)?;
        let mut assets = images(&encoded, &refs)?;
        inline_images::admit(html, &css, &mut assets)?;
        let fonts = crate::web_fonts::document_fonts(input.tree.document_id()).1;
        let mut options = ScreenshotOptions::default();
        options.full_page = full_page;
        options.ordered_author_css = Some(&css);
        options.fonts = Some(
            fonts
                .as_deref()
                .unwrap_or_else(|| crate::live_layout_backend::initialize_system_fonts()),
        );
        options.canvases = Some(canvases);
        options.idl_states = Some(idl);
        paint(html, &css, viewport, &assets, &options, clip)
    }
}

fn paint(
    html: &str,
    _css: &str,
    viewport: Viewport,
    assets: &turbo_dom_raster::ImageAssets,
    options: &ScreenshotOptions,
    clip: Option<ScreenshotRect>,
) -> Result<Vec<u8>, String> {
    let prepared = PreparedScreenshot::new(html, "", viewport, assets, options);
    let (width, height) = prepared.pixel_size()?;
    if u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        return Err("Diff capture exceeds 16 megapixels".into());
    }
    let image = match clip {
        Some(rect) => {
            prepared
                .region(rect)?
                .ok_or("Selector lies outside captured area")?
                .image
        }
        None => prepared.rgba()?,
    };
    let png = image.png()?;
    if png.len() > 16 * 1024 * 1024 {
        return Err("Diff PNG exceeds 16 MiB".into());
    }
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_metadata_admission_and_bytes_are_bounded_and_explicit() {
        assert!(image_refs("<img src='data:image/png,x'>", "")
            .unwrap()
            .is_empty());
        assert_eq!(
            image_refs("<img src='/a'><img src='/a'>", "").unwrap(),
            vec!["/a"]
        );
        let many = (0..61)
            .map(|i| format!("<img src='{i}'>"))
            .collect::<String>();
        assert!(image_refs(&many, "").is_err());
        assert!(images("bad", &[]).is_err());
        assert!(images("{}", &["x".into()]).is_err());
        assert!(images(r#"{"images":{"x":"?"}}"#, &["x".into()]).is_err());
        assert_eq!(
            images(r#"{"images":{"x":"AP8="}}"#, &["x".into()]).unwrap()["x"],
            [0, 255]
        );
    }
}
