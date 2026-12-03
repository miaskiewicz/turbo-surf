//! Passive values authenticate their realm without reopening retired resource owners.
use super::*;

#[test]
fn passive_value_owner_preserves_retired_realms_and_rejects_foreign_contexts() {
    const NAME: &str = "runtime::platform_value_context_tests::passive_value_owner_preserves_retired_realms_and_rejects_foreign_contexts";
    if !std::env::args().any(|argument| argument == NAME) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    ensure_platform();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(check_owners());
}

async fn check_owners() {
    let mut page = PageSession::open(
        "<body><iframe id='child' srcdoc='<body>child</body>'></iframe></body>",
        "https://value-owner.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let _activation = page.rt.activation_key().enter();
    let prototype=private_infrastructure::execute(&mut page.rt,"globalThis.savedPrototype=document.querySelector('#child').contentWindow.DOMRect.prototype").unwrap();
    {
        deno_core::scope!(scope, page.rt);
        let prototype =
            v8::Local::<v8::Object>::try_from(v8::Local::new(scope, &prototype)).unwrap();
        let owner = platform_value_context(scope, prototype).unwrap();
        assert!(owner.get_slot::<FrameRetired>().is_none());
        assert_eq!(platform_object_context(scope, prototype).unwrap(), owner);
    }
    private_infrastructure::execute(&mut page.rt, "document.querySelector('#child').remove()")
        .unwrap();
    {
        deno_core::scope!(scope, page.rt);
        let prototype =
            v8::Local::<v8::Object>::try_from(v8::Local::new(scope, &prototype)).unwrap();
        let owner = platform_value_context(scope, prototype).unwrap();
        assert!(owner.get_slot::<FrameRetired>().is_some());
        assert_eq!(
            platform_object_context(scope, prototype)
                .unwrap_err()
                .to_string(),
            "Native platform owner is closed or invalid"
        );
        let unowned = v8::Context::new(scope, Default::default());
        let value = {
            let scope = &mut v8::ContextScope::new(scope, unowned);
            v8::Object::new(scope)
        };
        assert_eq!(
            platform_value_context(scope, value)
                .unwrap_err()
                .to_string(),
            "Native platform owner is closed or invalid"
        );
        unowned.set_slot(owner.get_slot::<CspHandle>().unwrap());
        assert_eq!(
            platform_value_context(scope, value)
                .unwrap_err()
                .to_string(),
            "Native platform owner belongs to another actor"
        );
    }
    drop(prototype);
    drop(_activation);
    page.close();
}
