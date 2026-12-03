//! Common worker APIs own their identity, clock and timeline records.
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

async fn worker_result(source: &str, url: &str) -> Value {
    let mut page = PageSession::open("<!doctype html>", url, "", "", 5000)
        .await
        .unwrap();
    let program = format!(
        r#"globalThis.platformDone=new Promise(resolve=>{{
          const source={};
          const worker=new Worker(URL.createObjectURL(new Blob([source],{{type:'text/javascript'}})));
          worker.onmessage=({{data}})=>{{worker.terminate();resolve(data)}};
          worker.onerror=event=>{{worker.terminate();resolve({{error:event.message}})}};
        }});"#,
        serde_json::to_string(source).unwrap()
    );
    page.eval(&program).await.unwrap();
    let value =
        serde_json::from_str(&page.eval_json_expression("platformDone").await.unwrap()).unwrap();
    page.close();
    value
}

#[tokio::test(flavor = "current_thread")]
async fn worker_navigator_owns_identity_and_no_window_only_fields() {
    let value = worker_result(r#"
      (async()=>{
        const high=await navigator.userAgentData.getHighEntropyValues(['architecture','bitness','model','platformVersion','uaFullVersion','fullVersionList','wow64','formFactors']);
        const own=value=>value.constructor.constructor('return typeof document')()==='undefined';
        let illegal=false;try{new WorkerNavigator()}catch(e){illegal=e instanceof TypeError}
        postMessage({brand:Object.prototype.toString.call(navigator),illegal,
          identity:navigator.appCodeName==='Mozilla'&&navigator.appName==='Netscape'&&navigator.product==='Gecko',
          ua:navigator.appVersion===navigator.userAgent.replace(/^Mozilla\//,''),
          language:navigator.language===navigator.languages[0],frozen:Object.isFrozen(navigator.languages),
          online:navigator.onLine,threads:navigator.hardwareConcurrency>0,memory:navigator.deviceMemory>0,
          hidden:[typeof window,typeof document,typeof navigator.webdriver,typeof navigator.plugins],
          realms:[own(navigator),own(navigator.languages),own(navigator.userAgentData),own(high),own(high.brands),own(high.fullVersionList)],
          high:typeof high.architecture==='string'&&typeof high.bitness==='string'&&typeof high.wow64==='boolean'&&Array.isArray(high.formFactors)});
      })().catch(error=>postMessage({error:error.message}));
    "#, "https://workers.example.test/").await;
    assert_eq!(
        value,
        json!({"brand":"[object WorkerNavigator]","illegal":true,"identity":true,"ua":true,"language":true,"frozen":true,"online":true,"threads":true,"memory":true,"hidden":["undefined","undefined","undefined","undefined"],"realms":[true,true,true,true,true,true],"high":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_performance_records_and_observers_stay_in_worker_realm() {
    let value = worker_result(r#"
      (async()=>{
        const before=performance.now();
        const delivered=new Promise(resolve=>{
          const observer=new PerformanceObserver(list=>{observer.disconnect();resolve(list.getEntries().map(entry=>[entry.entryType,entry.name,entry.duration,entry.constructor.constructor('return typeof document')()]))});
          observer.observe({entryTypes:['measure']});
        });
        const detail={answer:42};const mark=performance.mark('start',{startTime:2,detail});detail.answer=0;
        const measure=performance.measure('span',{start:'start',end:5,detail:{kind:'work'}});
        const entries=await delivered;
        await new Promise(resolve=>setTimeout(resolve,1));
        const result={brand:Object.prototype.toString.call(performance),forward:performance.now()>=before,
          epoch:Math.abs(performance.timeOrigin+performance.now()-Date.now())<1000,
          detail:mark.detail.answer,duration:measure.duration,entries,
          own:[performance,mark,mark.detail,measure,performance.getEntries()].every(value=>value.constructor.constructor('return typeof document')()==='undefined')};
        performance.clearMarks();performance.clearMeasures();result.empty=performance.getEntries().length===0;
        postMessage(result);
      })().catch(error=>postMessage({error:error.message}));
    "#, "https://workers.example.test/").await;
    assert_eq!(
        value,
        json!({"brand":"[object Performance]","forward":true,"epoch":true,"detail":42,"duration":3,"entries":[["measure","span",3,"undefined"]],"own":true,"empty":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_common_platform_matches_exact_chrome_control() {
    let mut page = PageSession::open(
        "<!doctype html>",
        "https://workers.example.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let probe = include_str!("../../../../harness/detection/worker-platform-probe.js");
    let control: Value = serde_json::from_str(include_str!(
        "../../../../harness/detection/worker-platform-chrome156.json"
    ))
    .unwrap();
    let result: Value = serde_json::from_str(
        &page
            .eval_json_expression(probe.trim_end().trim_end_matches(';'))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(result["behavior"], control["result"]["behavior"]);
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn worker_navigator_enforces_brand_and_secure_context_exposure() {
    let insecure = worker_result(
        r#"
      postMessage({secure:isSecureContext,ua:typeof navigator.userAgent,
        hints:typeof navigator.userAgentData,memory:typeof navigator.deviceMemory,
        constructor:typeof NavigatorUAData});
    "#,
        "http://workers.example.test/",
    )
    .await;
    assert_eq!(
        insecure,
        json!({"secure":false,"ua":"string","hints":"undefined","memory":"undefined","constructor":"undefined"})
    );
    let secure = worker_result(r#"
      (async()=>{
        let errors=0;
        for(const prototype of [WorkerNavigator.prototype,NavigatorUAData.prototype]){
          for(const key of Object.getOwnPropertyNames(prototype)){
            const descriptor=Object.getOwnPropertyDescriptor(prototype,key);
            if(descriptor.get)try{descriptor.get.call(Object.create(prototype))}catch(e){if(e instanceof TypeError)errors++}
          }
        }
        for(const action of [()=>new NavigatorUAData(),()=>NavigatorUAData.prototype.toJSON.call({}),()=>navigator.userAgentData.getHighEntropyValues(),()=>NavigatorUAData.prototype.getHighEntropyValues.call({},[]),()=>navigator.userAgentData.getHighEntropyValues("architecture"),()=>navigator.userAgentData.getHighEntropyValues([Symbol()])]){
          try{await action()}catch(e){if(e instanceof TypeError)errors++}
        }
        const low=navigator.userAgentData.toJSON();
        low.brands[0].brand='changed';
        const empty=await navigator.userAgentData.getHighEntropyValues(['unknown']);
        postMessage({errors,own:low.constructor.constructor('return typeof document')(),unchanged:navigator.userAgentData.brands[0].brand!=='changed',keys:Object.keys(empty).sort()});
      })().catch(error=>postMessage({error:error.message}));
    "#, "https://workers.example.test/").await;
    assert_eq!(
        secure,
        json!({"errors":21,"own":"undefined","unchanged":true,"keys":["brands","mobile","platform"]})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_platform_objects_reject_clone_and_keep_native_brands() {
    let value = worker_result(r#"
      (async()=>{
        const rejects=value=>{try{structuredClone(value);return false}catch(error){return error instanceof DOMException&&error.name==='DataCloneError'&&error.constructor.constructor('return typeof document')()==='undefined'}};
        let observer;
        const entryList=new Promise(resolve=>{observer=new PerformanceObserver(list=>{observer.disconnect();resolve(rejects(list))});observer.observe({entryTypes:['measure']})});
        const made=new PerformanceMark('made',{startTime:1,detail:{answer:42}});
        const mark=performance.mark('start',{startTime:2});
        const measure=performance.measure('span',{start:'start',end:5});
        const values=[navigator,navigator.userAgentData,performance,made,mark,measure,observer];
        postMessage({rejected:values.every(rejects),entryList:await entryList,
          constructor:made.constructor===PerformanceMark&&mark.constructor===PerformanceMark&&observer.constructor===PerformanceObserver,
          own:made instanceof PerformanceMark&&made.detail.answer===42,
          hidden:['WorkerNavigator','NavigatorUAData','Performance','PerformanceMark','PerformanceObserver'].every(name=>!Object.getOwnPropertyDescriptor(globalThis,name).enumerable)});
      })().catch(error=>postMessage({error:error.message}));
    "#, "https://workers.example.test/").await;
    assert_eq!(
        value,
        json!({"rejected":true,"entryList":true,"constructor":true,"own":true,"hidden":true})
    );
}
