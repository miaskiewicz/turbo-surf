//! One owned normal document load with private diagnostic observations.
use super::*;
use crate::diagnostic_request::DiagnosticRequestSnapshot;
use crate::runtime::diagnostic::Seed;

pub struct DocumentProbeContext {
    pub context: ProbeContext,
    pub requests: DiagnosticRequestSnapshot,
}
struct DocumentCancellation(Seed);
impl Drop for DocumentCancellation {
    fn drop(&mut self) {
        self.0.budget().cancel("Diagnostic document owner canceled");
    }
}
fn validate_document(context: &ProbeContext) -> Result<(), String> {
    if !context.program.is_empty() {
        return Err("Document diagnostic requires an empty classic program".into());
    }
    validate_common(context)?;
    let tree =
        turbo_dom_parser::rtdom::tree::Tree::parse_with_processing_instructions(&context.html);
    let mut pending = vec![tree.root()];
    while let Some(node) = pending.pop() {
        if tree.local_name(node) == Some("noscript")
            && tree.namespace_uri(node) == Some("http://www.w3.org/1999/xhtml")
        {
            return Err(
                "Native scripting-enabled noscript parsing is unavailable in turbo-dom 0.8.11"
                    .into(),
            );
        }
        pending.extend(tree.children(node));
    }
    Ok(())
}
fn install_document() -> String {
    super::super::PROBE_INSTALL.replace(
        "const log = (globalThis.__probe = []);\n  const rec = (target, prop, kind, defined) => {\n    try { log.push({ target, prop: String(prop), kind, defined }); } catch (e) {}\n  };",
        "__tsNs.diagnosticReads.begin(); const rec = __tsNs.diagnosticReads.record;",
    )
}
fn summarize(mut value: serde_json::Value) -> Result<serde_json::Value, String> {
    let records = value["reads"]["records"].clone();
    let records: Vec<RawAccess> = serde_json::from_value(records)
        .map_err(|error| format!("Diagnostic native inventory: {error}"))?;
    let summary = aggregate(records);
    value["accesses"] =
        serde_json::to_value(summary.accesses).map_err(|error| error.to_string())?;
    value["shim_needed"] =
        serde_json::to_value(summary.shim_needed).map_err(|error| error.to_string())?;
    if serde_json::to_vec(&value)
        .map_err(|error| error.to_string())?
        .len()
        > 4 * 1024 * 1024
    {
        return Err("Diagnostic document output exceeds 4 MiB".into());
    }
    Ok(value)
}
/// Runs the original HTML once through normal native document policy and loaders.
/// HTML noscript elements are unavailable until native root parsing accepts scripting mode.
pub async fn probe_document_with_context(
    input: DocumentProbeContext,
) -> Result<serde_json::Value, String> {
    validate_document(&input.context)?;
    let permit = admit(input.context.deadline, owners()).await?;
    let seed = Seed::with_deadline(input.requests, input.context.deadline);
    let _cancel = DocumentCancellation(seed.clone());
    let (sent, received) = tokio::sync::oneshot::channel();
    let worker_seed = seed.clone();
    let worker = std::thread::Builder::new()
        .name("surf-document-diagnostic".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let _permit = permit;
            let result = crate::runtime::diagnostic::run_document(
                input.context,
                &install_document(),
                worker_seed,
            );
            let _ = sent.send(result);
        })
        .map_err(|error| format!("Diagnostic owner: {error}"))?;
    let result = received
        .await
        .map_err(|_| "Diagnostic document owner failed");
    tokio::task::spawn_blocking(move || worker.join())
        .await
        .map_err(|_| "Diagnostic owner join failed")?
        .map_err(|_| "Diagnostic document owner failed")?;
    seed.check_deadline()?;
    let result = summarize(result??)?;
    seed.check_deadline()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn document_bootstrap_uses_private_native_collector_only() {
        let source = install_document();
        assert!(source.contains("__tsNs.diagnosticReads.begin();"));
        assert!(source.contains("const rec = __tsNs.diagnosticReads.record;"));
        assert!(!source.contains("globalThis.__probe"));
        assert!(!source.contains("log.push"));
    }
    #[test]
    fn document_rejects_program_instead_of_dropping_or_repeating_it() {
        let mut context = super::super::tests::context();
        context.program = " ".into();
        assert!(validate_document(&context)
            .unwrap_err()
            .contains("empty classic program"));
        context.program.clear();
        context
            .response_headers
            .push(("Content-Security-Policy".into(), "script-src 'none'".into()));
        assert!(validate_document(&context).is_ok());
        context.url = "data:,x".into();
        assert!(validate_document(&context).is_err());
    }
    #[test]
    fn summary_keeps_native_source_nesting_and_reports_errors() {
        assert!(summarize(serde_json::json!({"reads":{"records":[{}]}})).is_err());
        let value = summarize(serde_json::json!({"reads":{"records":[{"target":"navigator","prop":"x","kind":"get","defined":false}],"sources":[{"id":1}]},"sources":[]})).unwrap();
        assert_eq!(value["shim_needed"], serde_json::json!(["navigator.x"]));
        assert_eq!(value["reads"]["sources"][0]["id"], 1);
        assert_eq!(value["sources"], serde_json::json!([]));
        let huge =
            serde_json::json!({"reads":{"records":[],"sources":[]},"pad":"x".repeat(4*1024*1024)});
        assert!(summarize(huge).unwrap_err().contains("output exceeds"));
    }
}

#[cfg(test)]
mod noscript_validation_tests {
    use super::*;
    #[test]
    fn actual_html_namespace_noscript_rejects_before_owner_admission() {
        for html in [
            "<body><noscript>text</noscript></body>",
            "<body><NoScRiPt><script>blocked()</script></NoScRiPt></body>",
            "<head><noscript><link href='/a'></noscript></head>",
            "<template><noscript>unsupported cloned content</noscript></template>",
            "<svg><foreignObject><noscript>HTML integration point</noscript></foreignObject></svg>",
        ] {
            let mut context = super::super::tests::context();
            context.html = html.into();
            let error = validate_document(&context).unwrap_err();
            assert!(
                error.contains("Native scripting-enabled noscript parsing is unavailable"),
                "{html}: {error}"
            );
        }
    }
    #[test]
    fn comments_raw_scripts_svg_and_supported_templates_are_not_string_matched() {
        for html in [
            "<body><script>navigator.vendor;</script></body>",
            "<template><script>blocked()</script></template>",
            "<body><!-- <noscript>not an element</noscript> --></body>",
            "<script>const text='<noscript>not markup</noscript>';</script>",
            "<script>document.createElement('noscript');</script>",
            "<svg><noscript><text>SVG namespace</text></noscript></svg>",
            "<div data-mark='<noscript>'>attribute</div>",
            "<?pi <noscript>?>",
        ] {
            let mut context = super::super::tests::context();
            context.html = html.into();
            assert!(validate_document(&context).is_ok(), "{html}");
        }
    }
    #[test]
    fn shared_bounds_precede_native_parse_and_legacy_classic_is_unchanged() {
        let mut context = super::super::tests::context();
        context.html = format!("<noscript>{}</noscript>", "x".repeat(4 * 1024 * 1024));
        assert!(validate_document(&context)
            .unwrap_err()
            .contains("context exceeds"));
        context.html = "<noscript><script>not a supplied program</script></noscript>".into();
        assert!(super::super::validate(&context).is_ok());
    }
}
