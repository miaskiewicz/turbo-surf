//! The host clock delivers genuine producer canvas frames to media sinks.
use turbo_surf_render::PageSession;

async fn evaluate(script: &str) -> serde_json::Value {
    let mut page = PageSession::open("<body></body>", "https://canvas-host.test/", "", "", 5000)
        .await
        .unwrap();
    serde_json::from_str(&page.eval(script).await.unwrap()).unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_manual_red_blue_pixels_and_fanout() {
    let value = evaluate(r#"(async()=>{
      const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
      const context=canvas.getContext('2d');context.fillStyle='red';context.fillRect(0,0,1,1);
      const stream=canvas.captureStream(0),track=stream.getVideoTracks()[0];
      const first=document.createElement('video'),second=document.createElement('video');
      const next=video=>new Promise(resolve=>video.requestVideoFrameCallback(resolve));
      const one=next(first),two=next(second);first.srcObject=stream;second.srcObject=stream;
      const playOne=first.play(),playTwo=second.play();await Promise.all([one,two,playOne,playTwo]);
      const pixels=async video=>{const bitmap=await createImageBitmap(video),frame=new VideoFrame(bitmap,{timestamp:0}),data=new Uint8Array(4);await frame.copyTo(data,{format:'RGBA'});frame.close();bitmap.close();return Array.from(data);};
      const red=await pixels(first);
      const blueOne=next(first),blueTwo=next(second);context.fillStyle='blue';context.fillRect(0,0,1,1);track.requestFrame();
      await Promise.all([blueOne,blueTwo]);first.pause();second.pause();
      const blue=[await pixels(first),await pixels(second)];track.stop();
      globalThis.__RESULT=JSON.stringify({red,blue,ended:track.readyState});
    })()"#).await;
    assert_eq!(value["red"], serde_json::json!([255, 0, 0, 255]));
    assert_eq!(
        value["blue"],
        serde_json::json!([[0, 0, 255, 255], [0, 0, 255, 255]])
    );
    assert_eq!(value["ended"], "ended");
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_placeholder_transfer_and_atomic_rejection() {
    let value = evaluate(r#"(async()=>{
      const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
      const source=canvas.transferControlToOffscreen();
      const buffer=new ArrayBuffer(4);let rejected='';
      try{structuredClone(source,{transfer:[source,buffer]});}catch(error){rejected=error.name;}
      const moved=structuredClone(source,{transfer:[source]});
      const context=moved.getContext('2d');context.fillStyle='blue';context.fillRect(0,0,1,1);
      const frame=new VideoFrame(canvas,{timestamp:0}),data=new Uint8Array(4);await frame.copyTo(data,{format:'RGBA'});frame.close();
      globalThis.__RESULT=JSON.stringify({rejected,attached:buffer.byteLength,moved:[source.width,moved.width],pixels:Array.from(data)});
    })()"#).await;
    assert_eq!(value["rejected"], "DataCloneError");
    assert_eq!(value["attached"], 4);
    assert_eq!(value["moved"], serde_json::json!([0, 1]));
    assert_eq!(value["pixels"], serde_json::json!([0, 0, 255, 255]));
}
