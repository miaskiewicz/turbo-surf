use super::*;

#[test]
fn admission_and_schemas_cover_limits_defaults_and_invalid_inputs() {
    for name in [
        "dispatch_event",
        "scroll",
        "scroll_into_view",
        "tap",
        "dblclick",
    ] {
        assert!(handles(name));
    }
    assert!(!handles("input_other"));
    assert!(admitted("other", &json!({})).is_err());
    assert_eq!(locator(&json!({}), false).unwrap(), Value::Null);
    assert_eq!(locator(&json!({"selector":"p"}), true).unwrap(), json!("p"));
    assert_eq!(
        locator(&json!({"handle":1}), true).unwrap(),
        json!({"handle":1})
    );
    for args in [
        json!({}),
        json!({"selector":""}),
        json!({"selector":"x".repeat(8193)}),
        json!({"selector":false}),
        json!({"handle":0}),
        json!({"handle":u64::MAX}),
        json!({"selector":"p","handle":1}),
        json!({"ref":"unresolved"}),
    ] {
        assert!(locator(&args, true).is_err());
    }
    assert_eq!(scroll(&json!({})).unwrap()["y"], 600.0);
    for direction in ["up", "down", "left", "right"] {
        assert!(scroll(&json!({"direction":direction,"px":0})).is_ok());
    }
    for args in [
        json!({"direction":"diagonal"}),
        json!({"direction":1}),
        json!({"px":-1}),
        json!({"px":1000001}),
        json!({"px":null}),
    ] {
        assert!(scroll(&args).is_err());
    }
    for value in [json!(-1), json!(10000001), json!(null), json!("1")] {
        assert!(coordinate(&json!({"x":value}), "x").is_err());
    }
    assert!(admitted("tap", &json!({"x":1,"y":1})).is_ok());
    assert!(admitted("dblclick", &json!({"x":1,"y":1})).is_ok());
    let mut schemas_out = vec![];
    schemas(&mut schemas_out);
    assert_eq!(schemas_out.len(), 5);
}
#[test]
fn raw_event_admission_rejects_forged_trust_and_bad_envelopes() {
    assert_eq!(
        dispatch(&json!({"selector":"p","type":"probe"})).unwrap()["event_class"],
        "Event"
    );
    for args in [
        json!({"selector":"p"}),
        json!({"selector":"p","type":""}),
        json!({"selector":"p","type":"x".repeat(257)}),
        json!({"selector":"p","type":"x","event_class":false}),
        json!({"selector":"p","type":"x","event_class":"eval"}),
        json!({"selector":"p","type":"x","init":null}),
        json!({"selector":"p","type":"x","init":{"isTrusted":true}}),
        json!({"selector":"p","type":"x","init":{"detail":"x".repeat(8193)}}),
    ] {
        assert!(dispatch(&args).is_err());
    }
    for flag in ["bubbles", "cancelable", "composed"] {
        let mut init = json!({});
        init[flag] = json!("yes");
        assert!(dispatch(&json!({"selector":"p","type":"x","init":init})).is_err());
    }
}
#[tokio::test]
async fn input_requires_retained_owner_and_validates_before_dispatch() {
    let mut session = Session::new();
    assert!(run(&mut session, "tap", &json!({"x":1,"y":1}))
        .await
        .unwrap_err()
        .contains("create_page"));
    assert!(run(&mut session, "tap", &json!({"x":-1,"y":1}))
        .await
        .unwrap_err()
        .contains("coordinate"));
}
async fn call(session: &mut Session, name: &str, args: Value) -> Value {
    crate::call_tool(session, name, &args).await.unwrap()
}
async fn eval(session: &mut Session, script: &str) -> Value {
    call(session, "evaluate", json!({"script":script})).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_dispatch_is_untrusted_cancelable_and_immune_to_guest_replacement() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"html":"<button id=q>Tap</button><script>window.rows=[];q.addEventListener('probe',e=>{rows.push([e.isTrusted,e.detail,e.bubbles,e.cancelable,e.composed]);e.preventDefault()})</script>"})).await;
    eval(&mut session,"EventTarget.prototype.dispatchEvent=()=>{throw Error('guest dispatch')};window.CustomEvent=function(){throw Error('guest constructor')};true").await;
    call(&mut session,"dispatch_event",json!({"selector":"#q","type":"probe","event_class":"CustomEvent","init":{"detail":{"answer":42},"bubbles":true,"cancelable":true,"composed":true}})).await;
    assert_eq!(
        eval(&mut session, "navigator.userActivation.hasBeenActive").await,
        json!(false)
    );
    eval(&mut session,"window.synthetic=[];for(const type of ['mousedown','keydown'])q.addEventListener(type,e=>synthetic.push([e.type,e.isTrusted]));true").await;
    for (kind, class) in [("mousedown", "MouseEvent"), ("keydown", "KeyboardEvent")] {
        call(
            &mut session,
            "dispatch_event",
            json!({"selector":"#q","type":kind,"event_class":class,"init":{"bubbles":true}}),
        )
        .await;
    }
    assert_eq!(
        eval(&mut session, "synthetic").await,
        json!([["mousedown", false], ["keydown", false]])
    );
    assert_eq!(
        eval(&mut session, "navigator.userActivation.hasBeenActive").await,
        json!(false)
    );
    assert_eq!(
        eval(&mut session, "window.rows").await,
        json!([[false,{"answer":42},true,true,true]])
    );
    assert!(crate::call_tool(
        &mut session,
        "dispatch_event",
        &json!({"selector":"#missing","type":"probe"})
    )
    .await
    .is_err());
    for args in [
        json!({"target":"foreign","selector":"#q","type":"probe"}),
        json!({"document_generation":u64::MAX,"selector":"#q","type":"probe"}),
    ] {
        assert!(crate::call_tool(&mut session, "dispatch_event", &args)
            .await
            .is_err());
    }
    call(&mut session, "close_session", json!({})).await;
    assert!(crate::call_tool(
        &mut session,
        "dispatch_event",
        &json!({"selector":"#q","type":"probe"})
    )
    .await
    .is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wheel_default_honors_cancellation_and_into_view_accepts_scoped_refs() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"html":"<style>body{margin:0;height:2500px}#box{width:100px;height:60px;overflow:auto}#inside{height:500px}#lower{position:absolute;top:2000px}</style><div id=box><div id=inside>inside</div></div><button id=lower>Lower</button><script>window.block=false;window.wheels=[];box.addEventListener('wheel',e=>{wheels.push(e.isTrusted);if(block)e.preventDefault()},{passive:false})</script>"})).await;
    call(
        &mut session,
        "scroll",
        json!({"selector":"#box","direction":"down","px":40}),
    )
    .await;
    assert!(
        eval(&mut session, "document.querySelector('#box').scrollTop")
            .await
            .as_f64()
            .unwrap()
            > 0.0
    );
    eval(&mut session, "block=true;box.scrollTop=0;true").await;
    call(
        &mut session,
        "scroll",
        json!({"selector":"#box","direction":"down","px":40}),
    )
    .await;
    assert_eq!(
        eval(&mut session, "document.querySelector('#box').scrollTop").await,
        json!(0)
    );
    assert_eq!(eval(&mut session, "wheels").await, json!([true, true]));
    let found = call(&mut session, "get_by", json!({"text":"Lower","exact":true})).await;
    let reference = found[0]["ref"].clone();
    call(&mut session, "scroll_into_view", json!({"ref":reference})).await;
    assert!(eval(&mut session, "scrollY").await.as_f64().unwrap() > 0.0);
    eval(
        &mut session,
        "document.querySelector('#lower').remove();true",
    )
    .await;
    assert!(
        crate::call_tool(&mut session, "scroll_into_view", &json!({"ref":reference}))
            .await
            .is_err()
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_class_tap_and_double_click_are_native_and_recover_after_cancelled_input() {
    let mut session = Session::new();
    call(&mut session,"create_page",json!({"html":"<style>body{margin:0}button{width:100px;height:60px}</style><button id=q>Tap</button><script>window.rows=[];window.block=true;for(const type of ['touchstart','click','dblclick'])q.addEventListener(type,e=>{rows.push([e.type,e.isTrusted,e.detail]);if(block&&e.type==='touchstart')e.preventDefault()},{passive:false})</script>"})).await;
    call(&mut session, "tap", json!({"x":20.25,"y":20.5})).await;
    assert_eq!(
        eval(&mut session, "rows.map(e=>e.slice(0,2))").await,
        json!([["touchstart", true]])
    );
    eval(&mut session, "rows=[];block=false;true").await;
    call(&mut session, "dblclick", json!({"x":20,"y":20})).await;
    assert_eq!(
        eval(&mut session, "rows").await,
        json!([
            ["click", true, 1],
            ["click", true, 2],
            ["dblclick", true, 2]
        ])
    );
    call(&mut session, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn named_input_is_isolated_and_a_timed_out_dispatch_can_be_torn_down() {
    let mut root = Session::new();
    call(&mut root, "session_create", json!({"name":"input"})).await;
    call(&mut root,"create_page",json!({"session_name":"input","html":"<button id=q>Tap</button><script>window.rows=[];q.addEventListener('probe',e=>rows.push(e.isTrusted));q.addEventListener('spin',()=>{while(true){}})</script>"})).await;
    call(
        &mut root,
        "dispatch_event",
        json!({"session_name":"input","selector":"#q","type":"probe"}),
    )
    .await;
    assert_eq!(
        call(
            &mut root,
            "evaluate",
            json!({"session_name":"input","script":"window.rows"})
        )
        .await,
        json!([false])
    );
    assert!(root.live.is_none());
    let error = crate::call_tool(
        &mut root,
        "dispatch_event",
        &json!({"session_name":"input","selector":"#q","type":"spin","timeout_ms":50}),
    )
    .await
    .unwrap_err();
    let error = error.to_ascii_lowercase();
    assert!(
        error.contains("tim") || error.contains("interrupt"),
        "{error}"
    );
    call(&mut root, "close_session", json!({"session_name":"input"})).await;
    call(&mut root, "session_delete", json!({"name":"input"})).await;
    assert!(root.live.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn raw_dispatch_resolves_the_selected_child_document_without_parent_leakage() {
    let mut session = Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://input.test/","html":r#"<button id=q>Root</button><script>window.parentEvents=0;q.addEventListener('probe',()=>parentEvents++)</script><iframe srcdoc="<button id=q>Child</button><script>window.rows=[];q.addEventListener('probe',e=>rows.push(e.isTrusted))</script>"></iframe>"#})).await;
    let frame = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    call(
        &mut session,
        "dispatch_event",
        json!({"frame":frame,"selector":"#q","type":"probe"}),
    )
    .await;
    assert_eq!(
        call(
            &mut session,
            "evaluate",
            json!({"frame":frame,"script":"window.rows"})
        )
        .await,
        json!([false])
    );
    assert_eq!(eval(&mut session, "parentEvents").await, json!(0));
    eval(
        &mut session,
        "document.querySelector('iframe').remove();true",
    )
    .await;
    assert!(crate::call_tool(
        &mut session,
        "dispatch_event",
        &json!({"frame":frame,"selector":"#q","type":"probe"})
    )
    .await
    .is_err());
    call(
        &mut session,
        "dispatch_event",
        json!({"selector":"#q","type":"probe"}),
    )
    .await;
    assert_eq!(eval(&mut session, "parentEvents").await, json!(1));
    call(&mut session, "close_session", json!({})).await;
}

#[test]
fn admitted_fields_match_the_public_schema_without_ignored_options() {
    for name in [
        "dispatch_event",
        "scroll",
        "scroll_into_view",
        "tap",
        "dblclick",
    ] {
        for args in [json!(null), json!([]), json!("input"), json!(false)] {
            assert!(admitted(name, &args).err().unwrap().contains("object"));
        }
        assert!(admitted(name, &json!({"unknown":true}))
            .err()
            .unwrap()
            .contains("Unknown"));
    }
    for (name, args) in [
        (
            "dispatch_event",
            json!({"selector":"p","type":"probe","init":{"customDictionaryMember":true}}),
        ),
        ("scroll", json!({})),
        ("scroll_into_view", json!({"handle":1})),
        ("tap", json!({"x":1,"y":2})),
        ("dblclick", json!({"x":1,"y":2})),
    ] {
        let mut args = args;
        for (key, value) in [
            ("session_name", json!("named")),
            ("target", json!("t")),
            ("frame", json!("f")),
            ("document_generation", json!(1)),
            ("timeout_ms", json!(50)),
        ] {
            args[key] = value;
        }
        assert!(admitted(name, &args).is_ok(), "{name}");
    }
    for (name, args) in [
        ("tap", json!({"x":1,"y":2,"selector":"p"})),
        ("dblclick", json!({"x":1,"y":2,"handle":1})),
        ("scroll", json!({"direction":"down","px":10,"delta_y":10})),
        ("scroll_into_view", json!({"selector":"p","px":10})),
        (
            "dispatch_event",
            json!({"selector":"p","type":"probe","x":1}),
        ),
    ] {
        assert!(admitted(name, &args).err().unwrap().contains("Unknown"));
    }
}
