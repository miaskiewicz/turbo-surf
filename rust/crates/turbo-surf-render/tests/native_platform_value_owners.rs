//! Platform values keep the real frontend's native owner when queued by page code.
use serde_json::json;
use turbo_surf_render::PageSession;

async fn check_value(kind: &str, borrowed: bool) {
    let mut page = PageSession::open(
        "<body><iframe id='child' srcdoc='<body>child</body>'></iframe></body>",
        "https://platform-owner.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let config = json!({"kind":kind,"borrowed":borrowed});
    let body = r#"
      const {kind,borrowed}=config;
      const realm=borrowed?document.querySelector('#child').contentWindow:globalThis;
      const value=kind==='AudioBuffer'
        ?new realm.AudioBuffer({length:8,numberOfChannels:1,sampleRate:48000})
        :new realm[kind](1,2,3,4);
      const stream=new ReadableStream({start(controller){controller.enqueue(value);controller.close();}});
      const read=await stream.getReader().read();
      return {same:read.value===value,
        prototype:Object.getPrototypeOf(value)===realm[kind].prototype,
        functionOwner:value.constructor.constructor('return globalThis')()===realm};
    "#;
    let expression = format!("(async()=>{{const config={config};{body}}})()");
    let actual = page.eval_json_expression(&expression).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
        json!({"same":true,"prototype":true,"functionOwner":true})
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dom_rect_keeps_native_guest_owner_and_queue_identity() {
    check_value("DOMRect", false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn borrowed_dom_rect_keeps_native_owner_and_queue_identity() {
    check_value("DOMRect", true).await;
}
#[tokio::test(flavor = "current_thread")]
async fn dom_point_keeps_native_guest_owner_and_queue_identity() {
    check_value("DOMPoint", false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn borrowed_dom_point_keeps_native_owner_and_queue_identity() {
    check_value("DOMPoint", true).await;
}
#[tokio::test(flavor = "current_thread")]
async fn audio_buffer_keeps_native_guest_owner_and_queue_identity() {
    check_value("AudioBuffer", false).await;
}
#[tokio::test(flavor = "current_thread")]
async fn borrowed_audio_buffer_keeps_native_owner_and_queue_identity() {
    check_value("AudioBuffer", true).await;
}

#[tokio::test(flavor = "current_thread")]
async fn retired_geometry_reads_and_constructors_keep_the_retained_realm() {
    let mut page = PageSession::open(
        "<body><iframe id='child' srcdoc='<body><div>child</div></body>'></iframe></body>",
        "https://platform-owner.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let actual=page.eval_json_expression(r#"(()=>{
      const frame=document.querySelector('#child'),realm=frame.contentWindow,doc=frame.contentDocument;
      const node=doc.querySelector('div'),Rect=realm.DOMRect,ReadOnly=realm.DOMRectReadOnly;
      const range=doc.createRange();range.selectNode(node);frame.remove();
      const box=node.getBoundingClientRect(),rangeBox=range.getBoundingClientRect();
      const rect=new Rect(1,2,3,4),readOnly=ReadOnly.fromRect({x:5,y:6,width:7,height:8});
      const own=value=>value.constructor.constructor===realm.Function;
      const numbers=value=>[value.x,value.y,value.width,value.height];
      const fresh=doc.createElement('span');fresh.textContent='still usable';doc.body.append(fresh);
      return {box:numbers(box),range:numbers(rangeBox),rect:numbers(rect),readOnly:numbers(readOnly),
        prototypes:[Object.getPrototypeOf(box)===Rect.prototype,Object.getPrototypeOf(rangeBox)===Rect.prototype,Object.getPrototypeOf(rect)===Rect.prototype,Object.getPrototypeOf(readOnly)===ReadOnly.prototype],
        owners:[own(box),own(rangeBox),own(rect),own(readOnly)],retainedDocument:node.ownerDocument===doc,
        mutation:[fresh.textContent,...numbers(fresh.getBoundingClientRect())]};
    })()"#).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
        json!({"box":[0,0,0,0],"range":[0,0,0,0],"rect":[1,2,3,4],"readOnly":[5,6,7,8],"prototypes":[true,true,true,true],"owners":[true,true,true,true],"retainedDocument":true,"mutation":["still usable",0,0,0,0]})
    );
    page.close();
}
