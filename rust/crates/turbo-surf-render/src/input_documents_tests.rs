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
    op_host_pointer_coordinates(scope, document, 5.25, 5.75, to_top)
        .map_err(|error| error.to_string())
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
