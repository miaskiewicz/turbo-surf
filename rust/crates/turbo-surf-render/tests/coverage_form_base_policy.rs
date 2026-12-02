//! Relative form requests retain the document's base-uri admission policy.
#[path = "support/popup_contract.rs"]
pub mod fixture;
use serde_json::{json, Value};
use turbo_surf_render::PageSession;

#[tokio::test(flavor = "current_thread")]
async fn srcdoc_relative_base_uses_the_parents_accepted_base_without_guest_getters() {
    let server = fixture::Server::start().await;
    let mut page = PageSession::open(
        "<!doctype html><base href='/parent-base/'><iframe srcdoc=\"<base href='child/'><form action='next' target='_top'><input name='q' value='owned'></form>\"></iframe>",
        &server.url("/owner/index"), "", "", 5000,
    ).await.unwrap();
    let base: Value = serde_json::from_str(
        &page
            .eval_json_expression("document.querySelector('iframe').contentDocument.baseURI")
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(base, server.url("/parent-base/child/"));
    page.eval("document.querySelector('base').href='/later-parent/';const child=document.querySelector('iframe').contentWindow;Object.defineProperty(document,'baseURI',{get(){throw Error('parent getter')}});Object.defineProperty(child.document,'baseURI',{get(){throw Error('child getter')}});child.document.querySelector('form').submit();")
        .await.unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].target, "/parent-base/child/next?q=owned");
    assert_eq!(requests[0].method, "GET");
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn relative_form_post_uses_only_a_policy_admitted_base_and_installs_its_response() {
    for (policy, expected_path) in [
        ("base-uri 'none'", "/source/destination"),
        ("base-uri 'self'", "/chosen/destination"),
    ] {
        let server = fixture::Server::start().await;
        let mut page = PageSession::open_with_response_headers(
            "<!doctype html><head><base href='/chosen/'></head><body><form method='post' action='destination'><input name='q' value='owned & retained'></form>",
            &server.url("/source/start"),
            "", "", 5000, "", Default::default(),
            &[("Content-Security-Policy".into(), policy.into())],
        ).await.unwrap();
        page.eval("globalThis.beforeSubmission={};document.querySelector('form').submit()")
            .await
            .unwrap();
        let requests = server.requests();
        assert_eq!(
            requests.len(),
            1,
            "{policy}: unexpected requests {requests:?}"
        );
        assert_eq!(requests[0].method, "POST", "{policy}");
        assert_eq!(requests[0].target, expected_path, "{policy}");
        assert_eq!(requests[0].body, b"q=owned+%26+retained", "{policy}");
        assert_eq!(
            requests[0].headers["content-type"], "application/x-www-form-urlencoded",
            "{policy}"
        );
        let observed: Value = serde_json::from_str(
            &page.eval_json_expression("({href:location.href,title:document.title,text:document.getElementById('content').textContent,old:typeof beforeSubmission})")
                .await.unwrap(),
        ).unwrap();
        assert_eq!(
            observed,
            json!({
                "href":server.url(expected_path),
                "title":expected_path.trim_start_matches('/'),
                "text":expected_path.trim_start_matches('/'),
                "old":"undefined"
            }),
            "{policy}"
        );
        assert_eq!(page.eval_expression("6 * 7").await.unwrap(), "42");
        assert_eq!(
            server.requests().len(),
            1,
            "{policy}: healthy read fetched again"
        );
        page.close();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn fetched_child_base_uses_its_own_document_url_and_refreezes_on_href_write() {
    let server = fixture::Server::start().await;
    let mut page = PageSession::open(
        "<!doctype html><base href='/parent-base/'><iframe src='/child/index'></iframe>",
        &server.url("/owner/index"),
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let observe = "document.querySelector('iframe').contentDocument.baseURI";
    assert_eq!(
        page.eval_json_expression(observe).await.unwrap(),
        json!(server.url("/child/index")).to_string()
    );
    page.eval("const child=document.querySelector('iframe').contentDocument;child.head.innerHTML='<base href=relative/>';child.body.innerHTML='<form action=next target=_top><input name=q value=child></form>';").await.unwrap();
    assert_eq!(
        page.eval_json_expression(observe).await.unwrap(),
        json!(server.url("/child/relative/")).to_string()
    );
    page.eval("child.querySelector('base').href='leaf/';document.querySelector('base').href='/later-parent/';").await.unwrap();
    assert_eq!(
        page.eval_json_expression(observe).await.unwrap(),
        json!(server.url("/child/leaf/")).to_string()
    );
    page.eval("child.querySelector('form').submit()")
        .await
        .unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].target, "/child/index");
    assert_eq!(requests[1].target, "/child/leaf/next?q=child");
    assert_eq!(requests[1].method, "GET");
    page.close();
}
