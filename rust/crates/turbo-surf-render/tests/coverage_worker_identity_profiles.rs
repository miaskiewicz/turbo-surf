//! Worker identity follows the configured browser profile, not a parent object.
use serde_json::{json, Value};
use turbo_surf_render::{set_fingerprint, PageSession};

struct ResetFingerprint;
impl Drop for ResetFingerprint {
    fn drop(&mut self) {
        set_fingerprint("{}");
    }
}

async fn identity(profile: Value) -> Value {
    let _reset = ResetFingerprint;
    set_fingerprint(&profile.to_string());
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.eval(r#"
      globalThis.identityDone=new Promise(resolve=>{
        const source=`(async()=>{
          const high=await navigator.userAgentData.getHighEntropyValues(['architecture','platformVersion','uaFullVersion']);
          postMessage({ua:navigator.userAgent,platform:navigator.platform,language:navigator.language,
            languages:navigator.languages,threads:navigator.hardwareConcurrency,memory:navigator.deviceMemory,
            uaPlatform:navigator.userAgentData.platform,major:navigator.userAgentData.brands.find(x=>x.brand==='Google Chrome').version,high});
        })().catch(error=>postMessage({error:error.message}));`;
        const worker=new Worker(URL.createObjectURL(new Blob([source],{type:'text/javascript'})));
        worker.onmessage=({data})=>{worker.terminate();resolve(data)};
        worker.onerror=event=>{worker.terminate();resolve({error:event.message})};
      });
    "#).await.unwrap();
    let value =
        serde_json::from_str(&page.eval_json_expression("identityDone").await.unwrap()).unwrap();
    page.close();
    value
}

#[tokio::test(flavor = "current_thread")]
async fn worker_profile_overrides_and_non_chrome_ua_fallback_are_coherent() {
    let configured = identity(json!({
        "userAgent":"Mozilla/5.0 Chrome/170.0.0.0", "chromeMajor":171,
        "fullVersion":"171.0.1.2", "platform":"Win32", "uaPlatform":"Windows",
        "architecture":"x86", "platformVersion":"15.0.0", "languages":["pl-PL","en"],
        "hardwareConcurrency":12, "deviceMemory":4
    }))
    .await;
    assert_eq!(configured["ua"], "Mozilla/5.0 Chrome/170.0.0.0");
    assert_eq!(configured["platform"], "Win32");
    assert_eq!(configured["language"], "pl-PL");
    assert_eq!(configured["languages"], json!(["pl-PL", "en"]));
    assert_eq!(configured["threads"], 12);
    assert_eq!(configured["memory"], 4);
    assert_eq!(configured["major"], "171");
    assert_eq!(configured["uaPlatform"], "Windows");
    assert_eq!(configured["high"]["architecture"], "x86");
    assert_eq!(configured["high"]["platformVersion"], "15.0.0");
    assert_eq!(configured["high"]["uaFullVersion"], "171.0.1.2");
    let derived = identity(json!({"userAgent":"Mozilla/5.0 Chrome/170.0.0.0"})).await;
    assert_eq!(derived["major"], "170");
    let fallback = identity(json!({"userAgent":"Mozilla/5.0 Custom", "languages":[]})).await;
    assert_eq!(
        fallback["major"],
        turbo_surf_core::browser::DEFAULT_MAJOR.to_string()
    );
    assert_eq!(fallback["language"], "en-US");
    assert_eq!(fallback["languages"], json!([]));
}
