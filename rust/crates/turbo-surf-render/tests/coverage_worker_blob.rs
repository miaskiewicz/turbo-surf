//! Real worker Blob/File values, bytes, clone ownership, and scoped object URLs.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use turbo_surf_render::PageSession;
const PROBE: &str = include_str!("../../../../harness/detection/worker-blob-probe.js");
const CONTROL: &str = include_str!("../../../../harness/detection/worker-blob-chrome-control.mjs");
const FIXTURE: &str =
    include_str!("../../../../harness/detection/fixtures/worker-blob-chrome156.json");

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_file_matches_exact_chrome_control() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(fixture["browser"], "Chrome/156.0.8078.47");
    assert_eq!(
        fixture["probeSha256"],
        format!("{:x}", Sha256::digest(PROBE.as_bytes()))
    );
    assert_eq!(
        fixture["collectorSha256"],
        format!("{:x}", Sha256::digest(CONTROL.as_bytes()))
    );
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let source=format!("Promise.resolve({PROBE}).then(value=>postMessage({{value}}),error=>postMessage({{error:String(error)}}));");
    let script=format!("new Promise((resolve,reject)=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=({{data}})=>{{worker.terminate();data.error?reject(new Error(data.error)):resolve(data.value)}};worker.onerror=event=>reject(new Error(event.message));}})",json!(source));
    let actual: Value =
        serde_json::from_str(&page.eval_json_expression(&script).await.unwrap()).unwrap();
    assert_eq!(actual, fixture["result"]);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_clones_cross_realms_without_source_prototypes_or_mutable_bytes() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let actual=page.eval_json_expression(r#"new Promise((resolve,reject)=>{
 const source=`onmessage=async({data})=>{
   const first=await data.file.bytes();first.fill(9);
   const original=await data.file.bytes();
   const CloneBlob=Blob,CloneFile=File;globalThis.Blob=class{};globalThis.File=class{};
   const clone=structuredClone(data);
   postMessage({file:clone.file,blob:clone.blob,again:clone.blob,worker:{file:clone.file instanceof CloneFile,blob:clone.blob instanceof CloneBlob,alias:clone.file===clone.again,own:clone.file.constructor.constructor===Function,bytes:Array.from(original),dom:typeof document}});
 };`;
 const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
 worker.onerror=event=>reject(Error(event.message));
 worker.onmessage=async({data})=>{worker.terminate();resolve({worker:data.worker,parent:{file:data.file instanceof File,blob:data.blob instanceof Blob,alias:data.blob===data.again,name:data.file.name,lastModified:data.file.lastModified,bytes:Array.from(await data.file.bytes()),own:data.file.constructor.constructor===Function}})};
 const file=new File([new Uint8Array([0,255,42])],'sample.bin',{type:'application/octet-stream',lastModified:123});
 worker.postMessage({file,again:file,blob:new Blob(['ok'])});
 })"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&actual).unwrap(),
        json!({"worker":{"file":true,"blob":true,"alias":true,"own":true,"bytes":[0,255,42],"dom":"undefined"},"parent":{"file":true,"blob":true,"alias":true,"name":"sample.bin","lastModified":123,"bytes":[0,255,42],"own":true}})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_object_urls_retire_without_revoking_creator_urls() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let actual=page.eval_json_expression(r#"(async()=>{
 const parentURL=URL.createObjectURL(new Blob(['parent']));
 const worker=new Worker(URL.createObjectURL(new Blob([`postMessage(URL.createObjectURL(new Blob(['worker'],{type:'text/plain'})));`],{type:'text/javascript'})));
 const workerURL=await new Promise((resolve,reject)=>{worker.onmessage=event=>resolve(event.data);worker.onerror=event=>reject(Error(event.message))});
 const before=await(await fetch(workerURL)).text();worker.terminate();
 let revoked=false;try{await fetch(workerURL)}catch{revoked=true}
 const parent=await(await fetch(parentURL)).text();URL.revokeObjectURL(parentURL);
 return {before,revoked,parent};
 })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&actual).unwrap(),
        json!({"before":"worker","revoked":true,"parent":"parent"})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_boundaries_copy_data_and_preserve_intrinsics() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let source = r#"(async()=>{
 const errors=[];const fail=fn=>{try{fn();errors.push('accepted')}catch(error){errors.push(error.name)}};
 const empty=new Blob(),file=new File([], 'empty');
 const first=await empty.stream().getReader().read();
 const buffer=new Uint8Array([1,2,3]).buffer;
 const blob=new Blob([buffer],null);new Uint8Array(buffer).fill(8);
 const slice=blob.slice();const blank=blob.slice(NaN,-Infinity);
 await new File([], 'null',null).arrayBuffer();
 const props={empty:empty.size,emptyEnd:first.done,defaultTime:Math.abs(Date.now()-file.lastModified)<10000,defaultName:file.name,defaultDate:file.lastModifiedDate.getTime()===file.lastModified,type:new Blob([],{type:null}).type};
 const modified=[NaN,Infinity,-Infinity,-1.9,18446744073709551616].map(lastModified=>new File([], 'x',{lastModified}).lastModified);
 fail(()=>new Blob({}));fail(()=>new Blob([],{type:Symbol()}));fail(()=>new File([],Symbol()));fail(()=>new File([],'x',{lastModified:1n}));fail(()=>Blob.prototype.stream.call({}));fail(()=>Object.getOwnPropertyDescriptor(File.prototype,'name').get.call({}));fail(()=>blob.slice(1n));fail(()=>URL.createObjectURL());fail(()=>URL.createObjectURL({}));fail(()=>URL.revokeObjectURL());fail(()=>URL.revokeObjectURL(Symbol()));
 try{await Blob.prototype.bytes.call({});errors.push('accepted')}catch(error){errors.push(error.name)}
 const BlobType=Blob,FileType=File,Bytes=Uint8Array;
 globalThis.Blob=class{};globalThis.File=class{};globalThis.Uint8Array=class{constructor(){throw Error('replaced')}};globalThis.TextEncoder=class{constructor(){throw Error('replaced')}};
 const fresh=new BlobType(['ok',new Bytes([255])]);
 const own=(await fresh.bytes()).constructor===Bytes;
 const cloned=structuredClone(new FileType([fresh],'safe',{lastModified:2}));
 postMessage({props,modified,errors,bytes:Array.from(await slice.bytes()),blank:blank.size,fresh:Array.from(await cloned.bytes()),own,name:cloned.name});
 })().catch(error=>postMessage({error:String(error)}));"#;
    let expression=format!("new Promise((resolve,reject)=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=({{data}})=>{{worker.terminate();resolve(data)}};worker.onerror=event=>reject(Error(event.message));}})",json!(source));
    let actual: Value =
        serde_json::from_str(&page.eval_json_expression(&expression).await.unwrap()).unwrap();
    assert_eq!(
        actual,
        json!({"props":{"empty":0,"emptyEnd":true,"defaultTime":true,"defaultName":"empty","defaultDate":true,"type":"null"},"modified":[0,0,0,-1,0],"errors":vec!["TypeError";12],"bytes":[1,2,3],"blank":0,"fresh":[111,107,255],"own":true,"name":"safe"})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_uses_input_iterator_once_without_exposing_private_parts() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let source = r#"(async()=>{
 const original=new Blob([new Uint8Array([1,2])]);let iteratorReads=0,endingsReads=0;
 const input={get [Symbol.iterator](){iteratorReads++;return function*(){yield original}}};
 const options={get endings(){endingsReads++;return 'transparent'}};
 const saved=Array.prototype[Symbol.iterator];let copy;
 Array.prototype[Symbol.iterator]=function(){if(this[0] instanceof Uint8Array)this[0][0]=77;return saved.call(this)};
 try{copy=new Blob(input,options)}finally{Array.prototype[Symbol.iterator]=saved}
 postMessage({iteratorReads,endingsReads,original:Array.from(await original.bytes()),copy:Array.from(await copy.bytes())});
 })().catch(error=>postMessage({error:String(error)}));"#;
    let expression=format!("new Promise(resolve=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=({{data}})=>{{worker.terminate();resolve(data)}};}})",json!(source));
    let actual: Value =
        serde_json::from_str(&page.eval_json_expression(&expression).await.unwrap()).unwrap();
    assert_eq!(
        actual,
        json!({"iteratorReads":1,"endingsReads":1,"original":[1,2],"copy":[1,2]})
    );
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_upload_and_response_blob_use_real_bytes_and_mime() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(socket.read_u8().await.unwrap());
            assert!(head.len() < 16384)
        }
        let headers = String::from_utf8(head).unwrap();
        assert!(headers.starts_with("POST /upload HTTP/1.1"));
        assert!(headers
            .to_ascii_lowercase()
            .contains("content-type: application/octet-stream"));
        let length = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut bytes = vec![0; length];
        socket.read_exact(&mut bytes).await.unwrap();
        assert_eq!(bytes, [0, 255, 42]);
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok").await.unwrap();
    });
    let mut page = PageSession::open("<!doctype html>", &base, "", "", 10000)
        .await
        .unwrap();
    let source = format!(
        r#"(async()=>{{
 const body=new Blob([new Uint8Array([0,255,42])],{{type:'application/octet-stream'}});
 const inferred=new Response(body),explicit=new Response(body,{{headers:{{'content-type':'custom/type'}}}}),empty=new Response(new Blob());
 const inferredType=inferred.headers.get('content-type'),explicitType=explicit.headers.get('content-type'),emptyType=empty.headers.get('content-type');
 const response=await fetch({url},{{method:'POST',headers:{{'content-type':body.type}},body}});
 const BlobType=Blob;globalThis.Blob=class{{}};
 const result=await response.blob();const clone=await inferred.blob();const absent=await new Response(null).blob();
 postMessage({{inferredType,explicitType,emptyType,type:result.type,text:await result.text(),own:result instanceof BlobType,body:Array.from(await clone.bytes()),used:response.bodyUsed,absent:absent.size}});
 }})().catch(error=>postMessage({{error:String(error)}}));"#,
        url = json!(format!("{base}upload"))
    );
    let expression=format!("new Promise(resolve=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=({{data}})=>{{worker.terminate();resolve(data)}};}})",json!(source));
    let actual: Value =
        serde_json::from_str(&page.eval_json_expression(&expression).await.unwrap()).unwrap();
    assert_eq!(
        actual,
        json!({"inferredType":"application/octet-stream","explicitType":"custom/type","emptyType":null,"type":"text/plain","text":"ok","own":true,"body":[0,255,42],"used":true,"absent":0})
    );
    page.close();
    peer.await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_blob_ignores_shadowed_view_properties_and_keeps_private_bytes_hidden() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        10000,
    )
    .await
    .unwrap();
    let source = r#"(async()=>{
 const Bytes=Uint8Array,original=new Blob([new Bytes([3,4])]),part=new Bytes([1,2,3]);let shadows=0,leaked;
 Object.defineProperty(part,'buffer',{get(){shadows++;return new Bytes([9,9,9]).buffer}});
 const supplied=new Blob([part]);
 const length=Object.getOwnPropertyDescriptor(Object.getPrototypeOf(Bytes.prototype),'length').get;
 Object.defineProperty(Bytes.prototype,'length',{configurable:true,get(){leaked=this;return Reflect.apply(length,this,[])}});
 let size;try{size=original.size;if(leaked)leaked[0]=77}finally{delete Bytes.prototype.length}
 postMessage({shadows,leaked:!!leaked,size,original:Array.from(await original.bytes()),supplied:Array.from(await supplied.bytes())});
 })().catch(error=>postMessage({error:String(error)}));"#;
    let expression=format!("new Promise(resolve=>{{const worker=new Worker(URL.createObjectURL(new Blob([{}],{{type:'text/javascript'}})));worker.onmessage=({{data}})=>{{worker.terminate();resolve(data)}};}})",json!(source));
    let actual: Value =
        serde_json::from_str(&page.eval_json_expression(&expression).await.unwrap()).unwrap();
    assert_eq!(
        actual,
        json!({"shadows":0,"leaked":false,"size":2,"original":[3,4],"supplied":[1,2,3]})
    );
    page.close();
}
