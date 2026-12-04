//! PNG readback requires an encoder instead of labeling synthetic bytes as an image.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use turbo_surf_render::{set_raster_fn, PageSession};

const PNG: &[u8] = include_bytes!("../../../../harness/detection/fixtures/pixel.png");

#[tokio::test(flavor = "current_thread")]
async fn png_readback_requires_a_real_encoder_and_keeps_encoded_bytes() {
    let page = PageSession::open(
        "<!doctype html><canvas width=1 height=1></canvas>",
        "https://canvas.test/",
        "",
        "",
        15000,
    )
    .await
    .unwrap();
    check_png_readback(page).await;
}

fn check_png_readback(
    mut page: PageSession,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> {
    Box::pin(async move {
        page.eval("globalThis.canvas=document.querySelector('canvas');")
            .await
            .unwrap();
        for argument in ["undefined", "'image/png'", "'IMAGE/PNG'", "''"] {
            let error = page
                .eval_expression(&format!("canvas.toDataURL({argument})"))
                .await
                .unwrap_err();
            assert!(
                error.contains("Canvas PNG encoding is unavailable"),
                "{error}"
            );
        }
        page.eval("canvas.width=0;").await.unwrap();
        assert_eq!(
            page.eval_expression("canvas.toDataURL()").await.unwrap(),
            "data:,"
        );
        page.eval("canvas.width=1;").await.unwrap();

        set_raster_fn(Box::new(|_, _, _| None));
        let error = page
            .eval_expression("canvas.toDataURL()")
            .await
            .unwrap_err();
        assert!(
            error.contains("Canvas PNG encoding is unavailable"),
            "{error}"
        );

        let calls = Arc::new(Mutex::new(Vec::new()));
        let encoder_calls = Arc::clone(&calls);
        set_raster_fn(Box::new(move |width, height, ops| {
            encoder_calls
                .lock()
                .unwrap()
                .push((width, height, ops.to_owned()));
            Some(PNG.to_vec())
        }));
        for argument in ["undefined", "'image/png'", "'IMAGE/PNG'", "''"] {
            let data = page
                .eval_expression(&format!("canvas.toDataURL({argument})"))
                .await
                .unwrap();
            let bytes = STANDARD
                .decode(data.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap();
            assert_eq!(bytes, PNG, "the real host encoder's output is preserved");
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        }
        page.eval("canvas.getContext('2d').fillRect(0,0,1,1);")
            .await
            .unwrap();
        let painted = page.eval_expression("canvas.toDataURL()").await.unwrap();
        assert_eq!(
            STANDARD
                .decode(painted.strip_prefix("data:image/png;base64,").unwrap())
                .unwrap(),
            PNG
        );
        page.eval("document.implementation.createHTMLDocument('peer').adoptNode(canvas);")
            .await
            .unwrap();
        let moved = page
            .eval_expression("canvas.toDataURL()")
            .await
            .unwrap_err();
        assert!(
            moved.contains("Canvas PNG encoding is unavailable"),
            "{moved}"
        );
        let delegated = page
            .eval_expression("canvas.toDataURL('image/jpeg')")
            .await
            .unwrap();
        assert!(
            delegated.starts_with("data:image/jpeg;base64,"),
            "non-PNG requests keep their existing binding dispatch"
        );
        let calls = calls.lock().unwrap();
        assert_eq!(
            calls.len(),
            5,
            "a foreign document never enters the original owner encoder"
        );
        for (index, (width, height, ops)) in calls.iter().enumerate() {
            assert_eq!((*width, *height), (1, 1));
            let commands = serde_json::from_str::<Value>(ops).unwrap();
            if index < 4 {
                assert_eq!(commands, serde_json::json!([]));
            } else {
                assert_eq!(commands[0][0], "fillRect");
                assert_eq!(commands[0][1], serde_json::json!([0, 0, 1, 1]));
            }
        }
        page.close();
    })
}
