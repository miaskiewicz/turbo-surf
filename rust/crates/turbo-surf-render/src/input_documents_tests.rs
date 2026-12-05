//! Real retired documents cannot supply native pointer coordinates.
use super::*;

#[test]
fn retained_pointer_document_rejects_coordinates_after_real_frame_retirement() {
    const CASE: &str = "runtime::input_documents::tests::retained_pointer_document_rejects_coordinates_after_real_frame_retirement";
    if std::env::args().any(|argument| argument == CASE) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(retired_coordinates());
        return;
    }
    // Keep V8 platform initialization out of the parent lib-test process.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(&format!("test {CASE} ... ok")), "{stdout}");
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{stdout}"
    );
    assert!(
        output.status.success(),
        "{}\n{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn coordinates(
    page: &mut PageSession,
    document: &v8::Global<v8::Object>,
    to_top: bool,
) -> Result<Vec<f64>, String> {
    let _activation = page.rt.activation_key().enter();
    deno_core::scope!(scope, page.rt);
    let document = v8::Local::new(scope, document);
    host_pointer_coordinates(scope, document, 5.25, 5.75, to_top).map_err(|error| error.to_string())
}

async fn retired_coordinates() {
    for to_top in [false, true] {
        let mut page = PageSession::open(
            "<style>iframe{position:absolute;left:40px;top:60px;border:0}</style><iframe srcdoc='<button id=q>child</button>'></iframe>",
            "https://same.test/",
            "",
            "",
            60000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let frame = page.documents(root).unwrap().remove(1);
        let document = {
            let _activation = page.rt.activation_key().enter();
            let context = resolve(&mut page.rt, &frame).unwrap();
            deno_core::scope!(scope, page.rt);
            let context = v8::Local::new(scope, context);
            let document = context
                .get_slot::<ActiveDocument>()
                .unwrap()
                .0
                .to_local(scope)
                .unwrap();
            v8::Global::new(scope, document)
        };
        assert_eq!(
            coordinates(&mut page, &document, to_top).unwrap(),
            if to_top {
                vec![45.25, 65.75]
            } else {
                vec![-34.75, -54.25]
            }
        );
        page.eval_expression("document.querySelector('iframe').remove();void 0")
            .await
            .unwrap();
        let error = coordinates(&mut page, &document, to_top).unwrap_err();
        assert!(error.contains("Pointer frame is retired"), "{error}");
        assert_eq!(page.documents(root).unwrap().len(), 1);
        assert!(page
            .input_in_document(&frame, &serde_json::json!([]))
            .await
            .is_err());
    }
}

// #577: `describe` carries each frame's own metadata (url/origin/host box) from
// host-set state, so the retained frame tree is cross-origin-capable while the
// frame DOM stays unreadable.
#[test]
fn document_handles_carry_frame_tree_metadata() {
    const CASE: &str =
        "runtime::input_documents::tests::document_handles_carry_frame_tree_metadata";
    if std::env::args().any(|argument| argument == CASE) {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(frame_tree_metadata());
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CASE, "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(&format!("test {CASE} ... ok")), "{stdout}");
    assert!(
        stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{stdout}"
    );
    assert!(
        output.status.success(),
        "{}\n{}",
        stdout,
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn frame_tree_metadata() {
    // A same-origin srcdoc child (inherits the parent origin, has a layout box) and a
    // sandboxed srcdoc child (opaque origin) under one https main frame.
    let mut page = PageSession::open(
        "<style>iframe{position:absolute;left:40px;top:60px;width:120px;height:90px;border:0}</style>\
         <iframe id=vis srcdoc='<button id=q>child</button>'></iframe>\
         <iframe id=sbx sandbox srcdoc='<p>sandboxed</p>'></iframe>",
        "https://same.test/",
        "",
        "",
        60000,
    )
    .await
    .unwrap();
    let root = page.auxiliary_root_id().unwrap();
    let documents = page.documents(root).unwrap();

    let main = documents
        .iter()
        .find(|document| document.is_main_frame())
        .unwrap();
    // Main frame: no parent edge, real url + origin, no host box.
    assert_eq!(main.parent_token(), None);
    assert_eq!(main.url(), Some("https://same.test/"));
    assert_eq!(main.origin(), Some("https://same.test"));
    assert_eq!(main.host_box(), None);

    let children = documents
        .iter()
        .filter(|document| !document.is_main_frame())
        .collect::<Vec<_>>();
    assert_eq!(children.len(), 2);
    // The tree reconstructs: every child points at the main frame.
    for child in &children {
        assert_eq!(child.parent_token(), Some(main.token()));
        assert_eq!(child.url(), Some("about:srcdoc"));
    }

    // Same-origin srcdoc child: inherited origin present, host rect in the parent.
    let same_origin = children
        .iter()
        .find(|child| child.origin().is_some())
        .unwrap();
    assert_eq!(same_origin.origin(), Some("https://same.test"));
    assert_eq!(same_origin.host_box(), Some([40.0, 60.0, 120.0, 90.0]));

    // Sandboxed child: opaque origin surfaces as absent, host rect still present.
    let sandboxed = children
        .iter()
        .find(|child| child.origin().is_none())
        .unwrap();
    assert_eq!(sandboxed.origin(), None);
    assert_eq!(sandboxed.host_box(), Some([40.0, 60.0, 120.0, 90.0]));
}
