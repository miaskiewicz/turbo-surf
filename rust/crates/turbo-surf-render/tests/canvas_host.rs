//! The host clock delivers genuine producer canvas frames to media sinks.
use turbo_surf_render::PageSession;

async fn evaluate(script: &str) -> serde_json::Value {
    let mut page = PageSession::open("<body></body>", "https://canvas-host.test/", "", "", 5000)
        .await
        .unwrap();
    let wrapped = format!(
        r#"globalThis.__CANVAS_TEST_STAGE='start';
({script}).catch(error=>{{globalThis.__RESULT=JSON.stringify({{__failure:{{stage:globalThis.__CANVAS_TEST_STAGE,name:error?.name,message:error?.message,stack:error?.stack}}}});}})"#
    );
    let result = page.eval(&wrapped).await.unwrap();
    let value: serde_json::Value = serde_json::from_str(&result)
        .unwrap_or_else(|error| panic!("Canvas result missing: {error}; raw={result:?}"));
    assert!(
        value.get("__failure").is_none(),
        "Canvas async failure: {value}"
    );
    value
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_manual_red_blue_pixels_and_fanout() {
    let value = evaluate(r#"(async()=>{
      const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
      const context=canvas.getContext('2d');context.fillStyle='red';context.fillRect(0,0,1,1);
      globalThis.__CANVAS_TEST_STAGE='capture stream';
      const stream=canvas.captureStream(0),track=stream.getVideoTracks()[0];
      const first=document.createElement('video'),second=document.createElement('video');
      const next=video=>new Promise(resolve=>video.requestVideoFrameCallback(resolve));
      globalThis.__CANVAS_TEST_STAGE='attach same-document sinks';
      const one=next(first),two=next(second);first.srcObject=stream;second.srcObject=stream;
      globalThis.__CANVAS_TEST_STAGE='unmuted autoplay control';
      let autoplay='';try{await first.play();}catch(error){autoplay=error.name;}
      first.muted=true;second.muted=true;
      globalThis.__CANVAS_TEST_STAGE='await first play and presentations';
      const playOne=first.play(),playTwo=second.play();await Promise.all([one,two,playOne,playTwo]);
      const pixels=async video=>{const surface=document.createElement('canvas');surface.width=1;surface.height=1;surface.getContext('2d').drawImage(video,0,0);const frame=new VideoFrame(surface,{timestamp:0}),data=new Uint8Array(4);await frame.copyTo(data,{format:'RGBA'});frame.close();return Array.from(data);};
      globalThis.__CANVAS_TEST_STAGE='read red video pixels';
      const red=await pixels(first);
      globalThis.__CANVAS_TEST_STAGE='request blue frame';
      const blueOne=next(first),blueTwo=next(second);context.fillStyle='blue';context.fillRect(0,0,1,1);track.requestFrame();
      await Promise.all([blueOne,blueTwo]);first.pause();second.pause();
      globalThis.__CANVAS_TEST_STAGE='read blue video pixels';
      const blue=[await pixels(first),await pixels(second)];track.stop();
      globalThis.__RESULT=JSON.stringify({red,blue,ended:track.readyState,autoplay});
    })()"#).await;
    assert_eq!(value["autoplay"], "NotAllowedError");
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

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_same_origin_child_and_guest_tampering() {
    let value = evaluate(r#"(async()=>{
      const frame=document.createElement('iframe');const loaded=new Promise(resolve=>frame.onload=resolve);document.body.append(frame);await loaded;
      const canvas=document.createElement('canvas');canvas.width=1;canvas.height=1;
      const context=canvas.getContext('2d');context.fillStyle='red';context.fillRect(0,0,1,1);
      globalThis.__CANVAS_TEST_STAGE='capture stream';
      const stream=canvas.captureStream(0),track=stream.getVideoTracks()[0];
      const video=frame.contentDocument.createElement('video');
      const proto=frame.contentWindow.HTMLMediaElement.prototype;
      const setSource=Object.getOwnPropertyDescriptor(proto,'srcObject').set,setMuted=Object.getOwnPropertyDescriptor(proto,'muted').set,play=proto.play,pause=proto.pause;
      const callback=frame.contentWindow.HTMLVideoElement.prototype.requestVideoFrameCallback;
      Object.defineProperty(video,'paused',{value:true});Object.defineProperty(video,'srcObject',{value:null});
      Object.defineProperty(track,'readyState',{value:'ended'});
      globalThis.__CANVAS_TEST_STAGE='attach child sink';
      const presented=new Promise(resolve=>callback.call(video,resolve));setSource.call(video,stream);
      globalThis.__CANVAS_TEST_STAGE='unmuted child autoplay control';
      let autoplay='';try{await play.call(video);}catch(error){autoplay=error.name;}
      setMuted.call(video,true);
      globalThis.__CANVAS_TEST_STAGE='await child play and presentation';
      await Promise.all([play.call(video),presented]);pause.call(video);
      globalThis.__CANVAS_TEST_STAGE='read child video pixels';
      const surface=document.createElement('canvas');surface.width=1;surface.height=1;surface.getContext('2d').drawImage(video,0,0);const pixels=new Uint8Array(4),vf=new VideoFrame(surface,{timestamp:0});await vf.copyTo(pixels,{format:'RGBA'});vf.close();track.stop();frame.remove();
      globalThis.__RESULT=JSON.stringify({pixels:Array.from(pixels),spoof:video.paused,autoplay});
    })()"#).await;
    assert_eq!(value["pixels"], serde_json::json!([255, 0, 0, 255]));
    assert_eq!(value["spoof"], true);
    assert_eq!(value["autoplay"], "NotAllowedError");
}

async fn image_origins() -> (String, String) {
    use base64::Engine;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let first = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let primary = format!("http://{}", first.local_addr().unwrap());
    let other = format!("http://{}", second.local_addr().unwrap());
    for listener in [first, second] {
        let primary = primary.clone();
        let other = other.clone();
        tokio::task::spawn_local(async move {
            let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAEUlEQVR4nGP4z8DwH4YZkDkAm34L9XKwuTwAAAAASUVORK5CYII=").unwrap();
            while let Ok(Ok((mut socket, _))) =
                tokio::time::timeout(std::time::Duration::from_secs(20), listener.accept()).await
            {
                let mut request = [0; 4096];
                let count = socket.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..count]);
                let path = text.split_whitespace().nth(1).unwrap_or("/");
                let redirect = match path {
                    "/via-cross" => Some(format!("{other}/back")),
                    "/back" => Some(format!("{primary}/pixel")),
                    _ => None,
                };
                let reply = if let Some(target) = redirect {
                    format!("HTTP/1.1 302 Found\r\nLocation: {target}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
                } else {
                    let cors = if path == "/nocors" {
                        ""
                    } else {
                        "Access-Control-Allow-Origin: *\r\n"
                    };
                    let mut reply = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n{cors}Content-Length: {}\r\nConnection: close\r\n\r\n", png.len()).into_bytes();
                    reply.extend_from_slice(&png);
                    reply
                };
                let _ = socket.write_all(&reply).await;
            }
        });
    }
    (primary, other)
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_lazy_decoder_origin_redirect_and_stale_generation() {
    tokio::task::LocalSet::new().run_until(async {
        let (primary, other) = image_origins().await;
        let script = r#"(async()=>{
          const primary=$PRIMARY,other=$OTHER;
          const load=async(url,cors)=>{const image=new Image();if(cors!==undefined)image.crossOrigin=cors;image.src=url;await image.decode();return image;};
          const read=async(image)=>{const surface=document.createElement('canvas');surface.width=image.naturalWidth;surface.height=image.naturalHeight;surface.getContext('2d').drawImage(image,0,0);const frame=new VideoFrame(surface,{timestamp:0}),data=new Uint8Array(frame.allocationSize());await frame.copyTo(data,{format:'RGBA'});frame.close();return Array.from(data.slice(0,4));};
          const denied=async(image)=>{try{await read(image);return false;}catch(error){return error.name==='NotSupportedError'||error.name==='SecurityError';}};
          const same=await load(primary+'/pixel'),pixels=await read(same);
          const cross=await load(other+'/pixel'),crossDenied=await denied(cross);
          const redirected=await load(primary+'/via-cross'),redirectDenied=await denied(redirected);
          const cors=await load(other+'/pixel','anonymous'),corsPixels=await read(cors);
          let corsDenied=false;try{await load(other+'/nocors','anonymous');}catch(error){corsDenied=true;}
          const base=document.createElement('base');base.href=other+'/';document.head.append(base);
          const based=await load('pixel'),baseDenied=await denied(based);base.remove();
          same.src='data:image/svg+xml,%3Csvg xmlns="http://www.w3.org/2000/svg" width="2000" height="2000"/%3E';await same.decode();const staleDenied=await denied(same);
          const child=document.createElement('iframe'),loaded=new Promise(resolve=>child.onload=resolve);document.body.append(child);await loaded;
          const inherited=new child.contentWindow.Image();inherited.src=primary+'/pixel';await inherited.decode();const inheritedPixels=await read(inherited);child.remove();
          const sandboxed=document.createElement('iframe');sandboxed.sandbox='allow-scripts';
          const opaqueDone=new Promise(resolve=>{const listener=event=>{if(event.source===sandboxed.contentWindow&&event.data?.kind==='opaque-canvas'){removeEventListener('message',listener);resolve(event.data.denied);}};addEventListener('message',listener);});
          sandboxed.srcdoc=`<script>(async()=>{const image=new Image();image.src="${primary}/pixel";await image.decode();let denied=false;try{const c=document.createElement('canvas');c.width=3;c.height=2;c.getContext('2d').drawImage(image,0,0);new VideoFrame(c,{timestamp:0}).close();}catch(error){denied=error.name==='NotSupportedError'||error.name==='SecurityError';}parent.postMessage({kind:'opaque-canvas',denied},'*');})()<\/script>`;
          document.body.append(sandboxed);const opaqueDenied=await opaqueDone;sandboxed.remove();
          globalThis.__RESULT=JSON.stringify({pixels,crossDenied,redirectDenied,corsPixels,corsDenied,baseDenied,staleDenied,inheritedPixels,opaqueDenied});
        })()"#.replace("$PRIMARY", &serde_json::to_string(&primary).unwrap()).replace("$OTHER", &serde_json::to_string(&other).unwrap());
        let mut page=PageSession::open("<html><head></head><body></body></html>",&format!("{primary}/"),"","",5000).await.unwrap();
        let value:serde_json::Value=serde_json::from_str(&page.eval(&script).await.unwrap()).unwrap();
        for key in ["pixels","corsPixels","inheritedPixels"] { assert_eq!(value[key],serde_json::json!([255,0,0,255]),"{key}: {value}"); }
        for key in ["crossDenied","redirectDenied","corsDenied","baseDenied","staleDenied","opaqueDenied"] { assert_eq!(value[key],true,"{key}: {value}"); }
    }).await;
}

#[tokio::test(flavor = "current_thread")]
async fn canvas_host_stream_track_migrates_to_same_origin_child_source() {
    let value = evaluate(r#"(async()=>{
      globalThis.__CANVAS_TEST_STAGE='prepare child source';
      const child=document.createElement('iframe'),loaded=new Promise(resolve=>child.onload=resolve);document.body.append(child);await loaded;
      const make=(doc,color)=>{const canvas=doc.createElement('canvas');canvas.width=1;canvas.height=1;const ctx=canvas.getContext('2d');ctx.fillStyle=color;ctx.fillRect(0,0,1,1);return canvas;};
      const canvasA=make(document,'red'),canvasC=make(child.contentDocument,'#00ff00');
      const stream=canvasA.captureStream(0),trackA=stream.getVideoTracks()[0],childStream=canvasC.captureStream(0),trackC=childStream.getVideoTracks()[0];
      const video=document.createElement('video');video.muted=true;
      const next=()=>new Promise(resolve=>video.requestVideoFrameCallback(resolve));
      const pixels=async()=>{const surface=document.createElement('canvas');surface.width=1;surface.height=1;surface.getContext('2d').drawImage(video,0,0);const frame=new VideoFrame(surface,{timestamp:0}),data=new Uint8Array(4);await frame.copyTo(data,{format:'RGBA'});frame.close();return Array.from(data);};
      globalThis.__CANVAS_TEST_STAGE='first source presentation';
      const first=next();video.srcObject=stream;await Promise.all([video.play(),first]);const red=await pixels();
      globalThis.__CANVAS_TEST_STAGE='migrate stream track to child source';
      const migrated=next();stream.removeTrack(trackA);stream.addTrack(trackC);trackC.requestFrame();await migrated;
      video.pause();
      globalThis.__CANVAS_TEST_STAGE='read migrated green pixels';
      const green=await pixels();trackA.stop();trackC.stop();child.remove();
      globalThis.__RESULT=JSON.stringify({red,green,sameStream:video.srcObject===stream});
    })()"#).await;
    assert_eq!(value["red"], serde_json::json!([255, 0, 0, 255]));
    assert_eq!(value["green"], serde_json::json!([0, 255, 0, 255]));
    assert_eq!(value["sameStream"], true);
}
