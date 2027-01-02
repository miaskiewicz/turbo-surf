use turbo_dom_browser_env::test_support;
use turbo_surf_render::PageSession;

async fn assert_control(probe: &str, fixture: &str) {
    let mut page = PageSession::open(
        "<!doctype html><html><head></head><body></body></html>",
        "https://factories.test/",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    let source = format!("JSON.stringify({})", probe.trim().trim_end_matches(';'));
    let actual = page.eval_expression(&source).await.unwrap();
    page.close();
    let actual: serde_json::Value = serde_json::from_str(&actual).unwrap();
    let expected: serde_json::Value = serde_json::from_str(fixture).unwrap();
    assert_eq!(actual, expected["result"]);
}

#[tokio::test(flavor = "current_thread")]
async fn document_factories_match_chrome_with_real_private_inert_runtime_state() {
    assert_control(
        test_support::DOM_IMPLEMENTATION_PROBE_JS,
        test_support::DOM_IMPLEMENTATION_CHROME155_JSON,
    )
    .await;
}

#[tokio::test(flavor = "current_thread")]
async fn xml_local_names_and_namespaces_match_chrome_through_host_factory_ops() {
    assert_control(
        test_support::XML_FACTORY_ELEMENTS_PROBE_JS,
        test_support::XML_FACTORY_ELEMENTS_CHROME155_JSON,
    )
    .await;
}

/// turbo-surf#48: the binding's template-contents owner document is an inert document
/// (one per document, shared by every template): Document accessors answer like Chrome 156
/// (measured on Chrome for Testing 156.0.8078.4 for `<template>` on https://tpl.test/)
/// instead of throwing Illegal invocation.
#[tokio::test(flavor = "current_thread")]
async fn template_contents_document_is_inert_like_chrome156() {
    let mut page = PageSession::open(
        "<!doctype html><body><template id=t><p>x</p></template>",
        "https://tpl.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    let raw = page
        .eval_json_expression(
            "(()=>{const d=document.getElementById('t').content.ownerDocument;\
             return [d===document,d.defaultView,d.URL,d.documentURI,d.readyState,d.contentType,\
             d.location,d.cookie,d.hidden,d.visibilityState,d.referrer,d.currentScript,\
             d===document.createElement('template').content.ownerDocument,\
             Object.getOwnPropertyDescriptor(d,'location').configurable,\
             typeof Object.getOwnPropertyDescriptor(d,'location').set===typeof Object.getOwnPropertyDescriptor(document.implementation.createHTMLDocument(),'location').set]})()",
        )
        .await
        .unwrap();
    assert_eq!(
        raw,
        r#"[false,null,"about:blank","about:blank","complete","text/html",null,"",true,"hidden","",null,true,false,true]"#
    );
}

#[tokio::test(flavor = "current_thread")]
async fn inert_factory_location_and_import_use_the_native_document_contract() {
    let mut page = PageSession::open(
        "<!doctype html><body><button id=source>copied</button>",
        "https://factories.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    let actual = page
        .eval_json_expression(
            r#"(() => {
              'use strict';
              const source = document.querySelector('#source');
              const documents = [document.implementation.createHTMLDocument(''),
                new DOMParser().parseFromString('<p>parsed</p>', 'text/html'),
                Document.parseHTMLUnsafe('<p>unsafe</p>')];
              const factoryLocation = Object.getOwnPropertyDescriptor(documents[0], 'location');
              return documents.map(doc => {
                const descriptor = Object.getOwnPropertyDescriptor(doc, 'location');
                let setterThrows = false, brandThrows = false;
                try { doc.location = 'https://other.test/'; } catch (error) {
                  setterThrows = error instanceof TypeError;
                }
                try { descriptor.get.call({}); } catch (error) {
                  brandThrows = error instanceof TypeError;
                }
                const copy = doc.importNode(source, true);
                doc.body.append(copy);
                return [doc.location, doc.defaultView, descriptor.configurable,
                  descriptor.set === factoryLocation.set, setterThrows, brandThrows,
                  copy.ownerDocument === doc, copy.textContent];
              });
            })()"#,
        )
        .await
        .unwrap();
    page.close();
    let row = serde_json::json!([null, null, false, true, true, true, true, "copied"]);
    let actual: serde_json::Value = serde_json::from_str(&actual).unwrap();
    assert_eq!(actual, serde_json::json!([row, row, row]));
}
