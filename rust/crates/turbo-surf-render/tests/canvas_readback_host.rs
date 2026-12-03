//! Real raster callback boundaries preserve binding pixels when no full frame exists.
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Mutex,
};
use turbo_surf_render::{set_raster_rgba_fn, PageSession};

async fn read(page: &mut PageSession, expression: &str) -> Value {
    serde_json::from_str(&page.eval_json_expression(expression).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn raster_readback_validates_host_frames_and_survives_owner_changes() {
    let mut page = PageSession::open(
        "<!doctype html><canvas width=2 height=1></canvas><iframe srcdoc='<p>peer</p>'></iframe>",
        "https://canvas.test/",
        "",
        "",
        15000,
    )
    .await
    .unwrap();
    page.eval("globalThis.canvas=document.querySelector('canvas');globalThis.ctx=canvas.getContext('2d');ctx.putImageData(new ImageData(new Uint8ClampedArray([10,20,30,255,40,50,60,255]),2),0,0);").await.unwrap();
    let pixels = "Array.from(ctx.getImageData(0,0,2,1).data)";
    let uploaded = json!([10, 20, 30, 255, 40, 50, 60, 255]);
    assert_eq!(read(&mut page, pixels).await, uploaded);

    let mode = Arc::new(AtomicUsize::new(0));
    let calls = Arc::new(Mutex::new(Vec::new()));
    let callback_mode = Arc::clone(&mode);
    let callback_calls = Arc::clone(&calls);
    set_raster_rgba_fn(Box::new(move |width, height, ops| {
        callback_calls
            .lock()
            .unwrap()
            .push((width, height, ops.to_owned()));
        match callback_mode.load(Ordering::SeqCst) {
            0 => None,
            1 => Some(vec![7; 3]),
            _ => Some(vec![90, 80, 70, 255, 1, 2, 3, 255]),
        }
    }));
    assert_eq!(
        read(&mut page, pixels).await,
        uploaded,
        "unavailable host frame retains binding pixels"
    );
    mode.store(1, Ordering::SeqCst);
    assert_eq!(
        read(&mut page, pixels).await,
        uploaded,
        "truncated host frame cannot replace binding pixels"
    );
    mode.store(2, Ordering::SeqCst);
    assert_eq!(
        read(&mut page, pixels).await,
        json!([90, 80, 70, 255, 1, 2, 3, 255])
    );
    assert_eq!(
        read(&mut page, "Array.from(ctx.getImageData(-1,-1,4,3).data)").await,
        json!([
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 90, 80, 70, 255, 1, 2, 3,
            255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]),
        "out-of-bounds pixels remain transparent around the host frame"
    );
    assert_eq!(
        read(&mut page, "(()=>{const original=String.prototype.charCodeAt;try{String.prototype.charCodeAt=()=>{throw Error('authored conversion failure');};return Array.from(ctx.getImageData(0,0,2,1).data);}finally{String.prototype.charCodeAt=original;}})()").await,
        uploaded,
        "an authored decoding failure keeps binding pixels instead of exposing a partial host frame"
    );
    {
        let calls = calls.lock().unwrap();
        assert_eq!(calls.len(), 5);
        for (width, height, ops) in calls.iter() {
            assert_eq!((*width, *height), (2, 1));
            let commands: Value = serde_json::from_str(ops).unwrap();
            assert_eq!(commands[0][0], "putImageData");
            assert_eq!(commands[0][1][0]["data"], uploaded);
        }
    }
    assert_eq!(
        read(&mut page, "(()=>{let conversions=0;const image=ctx.getImageData({valueOf(){conversions++;document.querySelector('iframe').contentDocument.adoptNode(canvas);return 0;}},0,2,1);return {pixels:Array.from(image.data),conversions,adopted:canvas.ownerDocument!==document};})()").await,
        json!({"pixels":uploaded,"conversions":1,"adopted":true}),
        "guest coordinate conversion can change ownership without using a stale host frame"
    );
    assert_eq!(
        calls.lock().unwrap().len(),
        5,
        "foreign owner does not enter the old document raster callback"
    );
    page.close();
}
