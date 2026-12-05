//! Native transport admission after actual document-owned cancellation.
use super::*;
use crate::runtime::{private_infrastructure, ActiveDocument, PageSession};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn registered_job(page: &mut PageSession) -> (u32, Arc<Job>) {
    let _activation = page.rt.activation_key().enter();
    let page_id = page.auxiliary_root_id().unwrap().to_string();
    let context = private_infrastructure::context(&mut page.rt).unwrap();
    let state = page.rt.op_state();
    deno_core::scope!(scope, page.rt);
    let context = v8::Local::new(scope, context);
    let document = context
        .get_slot::<ActiveDocument>()
        .unwrap()
        .0
        .to_local(scope)
        .unwrap();
    let id = prepare(scope, &mut state.borrow_mut(), document, None).unwrap();
    let retained = job(&state.borrow(), id).unwrap();
    assert_eq!(retained.frame.page_id.as_deref(), Some(page_id.as_str()));
    assert_eq!(
        state
            .borrow()
            .borrow::<Jobs>()
            .owners
            .get(&id)
            .unwrap()
            .to_local(scope),
        Some(context),
        "the registered job must belong to the actual selected Root document"
    );
    (id, retained)
}

async fn headers(socket: &mut tokio::net::TcpStream) -> String {
    let mut bytes = Vec::new();
    while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
        let mut chunk = [0; 1024];
        let length = socket.read(&mut chunk).await.unwrap();
        assert!(length > 0, "request headers must complete");
        bytes.extend_from_slice(&chunk[..length]);
        assert!(bytes.len() <= 8192);
    }
    String::from_utf8(bytes)
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .to_string()
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_document_job_refuses_late_transport_while_live_job_accepts_real_bytes() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (closed, closure) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut denied, _) = listener.accept().await.unwrap();
        assert_eq!(headers(&mut denied).await, "/cancelled");
        denied.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Length: 4\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut byte = [0];
        let count = tokio::time::timeout(std::time::Duration::from_secs(3), denied.read(&mut byte))
            .await
            .expect("rejected transport must close without receiving a body")
            .unwrap();
        assert_eq!(count, 0);
        closed.send(()).unwrap();
        let (mut accepted, _) = listener.accept().await.unwrap();
        assert_eq!(headers(&mut accepted).await, "/accepted");
        accepted.write_all(b"HTTP/1.1 200 OK\r\nCache-Control: no-store\r\nContent-Length: 4\r\nConnection: close\r\n\r\ngood").await.unwrap();
    });
    let mut page = PageSession::open("<body>healthy", &base, "", "", 5000)
        .await
        .unwrap();
    let (cancelled_id, cancelled) = registered_job(&mut page);
    let late = turbo_surf_core::net::fetch_stream(&format!("{base}/cancelled"), Default::default())
        .await
        .unwrap();
    release_cancel(&mut page.rt.op_state().borrow_mut(), cancelled_id);
    assert!(job(&page.rt.op_state().borrow(), cancelled_id).is_none());
    assert!(*cancelled.cancel.borrow());
    assert!(!install(&cancelled, late.body).await);
    assert!(cancelled.body.lock().await.is_none());
    closure.await.unwrap();

    let (live_id, live) = registered_job(&mut page);
    let received =
        turbo_surf_core::net::fetch_stream(&format!("{base}/accepted"), Default::default())
            .await
            .unwrap();
    assert!(install(&live, received.body).await);
    let mut installed = live.body.lock().await;
    let body = installed.as_mut().unwrap();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next_chunk().await.unwrap() {
        bytes.extend_from_slice(&chunk);
    }
    assert_eq!(bytes, b"good");
    drop(installed);
    release_cancel(&mut page.rt.op_state().borrow_mut(), live_id);
    assert!(job(&page.rt.op_state().borrow(), live_id).is_none());
    assert_eq!(
        page.eval_expression("document.body.textContent")
            .await
            .unwrap(),
        "healthy"
    );
    server.await.unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_registry_bounds_real_jobs_and_releases_finished_leases() {
    let mut page = PageSession::open("<body>registry", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    let state = page.rt.op_state();
    assert!(preflight_owner(&mut state.borrow_mut(), u32::MAX).is_none());
    let (id, _) = registered_job(&mut page);
    let owner = preflight_owner(&mut state.borrow_mut(), id).unwrap();
    assert!(preflight_owner(&mut state.borrow_mut(), u32::MAX).is_none());
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        sweep_state(scope, &mut state.borrow_mut());
        assert_eq!(state.borrow().borrow::<Jobs>().preflights.len(), 1);
    }
    drop(owner);
    release(&mut state.borrow_mut(), id);
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        sweep_state(scope, &mut state.borrow_mut());
        assert!(state.borrow().borrow::<Jobs>().preflights.is_empty());
    }
    let mut owners = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..256 {
        let (id, _) = registered_job(&mut page);
        ids.push(id);
        owners.push(preflight_owner(&mut state.borrow_mut(), id).unwrap());
    }
    assert!(preflight_owner(&mut state.borrow_mut(), ids[0]).is_none());
    assert_eq!(state.borrow().borrow::<Jobs>().preflights.len(), 256);
    drop(owners);
    {
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        sweep_state(scope, &mut state.borrow_mut());
        assert!(state.borrow().borrow::<Jobs>().preflights.is_empty());
    }
    for id in ids {
        release(&mut state.borrow_mut(), id);
    }
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn cancelling_actual_request_cancels_its_discarded_preflight_transport() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        assert_eq!(headers(&mut socket).await, "/preflight");
        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 4\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut byte = [0];
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), socket.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    });
    let mut page = PageSession::open("<body>abort", &base, "", "", 5000)
        .await
        .unwrap();
    let (id, job) = registered_job(&mut page);
    let owner = preflight_owner(&mut page.rt.op_state().borrow_mut(), id).unwrap();
    let response = turbo_surf_core::net::fetch_stream(
        &format!("{base}/preflight"),
        turbo_surf_core::net::FetchOptions {
            allow_non_html: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    owner.discard(response.body);
    let pending = owner.pending.clone();
    assert_eq!(pending.load(std::sync::atomic::Ordering::Acquire), 1);
    drop(owner);
    {
        let state = page.rt.op_state();
        let _activation = page.rt.activation_key().enter();
        deno_core::scope!(scope, page.rt);
        sweep_state(scope, &mut state.borrow_mut());
        assert_eq!(state.borrow().borrow::<Jobs>().preflights.len(), 1);
    }
    release_cancel(&mut page.rt.op_state().borrow_mut(), id);
    assert!(*job.cancel.borrow());
    server.await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while pending.load(std::sync::atomic::Ordering::Acquire) != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    page.close();
}

#[tokio::test(flavor = "current_thread")]
async fn preflight_retirement_selects_its_document_after_main_job_release() {
    let mut page = PageSession::open("<body>owner", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    let (id, _) = registered_job(&mut page);
    let state = page.rt.op_state();
    let owner = preflight_owner(&mut state.borrow_mut(), id).unwrap();
    release(&mut state.borrow_mut(), id);
    let _activation = page.rt.activation_key().enter();
    let context = private_infrastructure::context(&mut page.rt).unwrap();
    deno_core::scope!(scope, page.rt);
    let foreign = v8::Context::new(scope, Default::default());
    retire_context(scope, foreign);
    assert!(
        !*owner.cancel.borrow(),
        "another realm must not cancel this document"
    );
    assert_eq!(state.borrow().borrow::<Jobs>().preflights.len(), 1);
    let context = v8::Local::new(scope, context);
    retire_context(scope, context);
    assert!(
        *owner.cancel.borrow(),
        "native owner retirement must cancel the hidden request"
    );
    assert!(state.borrow().borrow::<Jobs>().preflights.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn collected_realm_cancels_native_preflight_watch_without_retaining_context() {
    let mut page = PageSession::open("<body>gc", "https://example.test/", "", "", 5000)
        .await
        .unwrap();
    let (cancel, _) = watch::channel(false);
    let owner = Arc::new(PreflightOwner {
        cancel: Arc::new(cancel),
        pending: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    });
    let mut registry = Jobs::default();
    let _activation = page.rt.activation_key().enter();
    {
        deno_core::scope!(scope, page.rt);
        let context = v8::Context::new(scope, Default::default());
        registry
            .preflights
            .push((v8::Weak::new(scope, context), owner.clone()));
    }
    page.rt.v8_isolate().clear_kept_objects();
    page.rt.v8_isolate().low_memory_notification();
    {
        deno_core::scope!(scope, page.rt);
        assert!(
            registry.preflights[0].0.to_local(scope).is_none(),
            "native registry must not retain its realm"
        );
        sweep_preflights(scope, &mut registry);
    }
    assert!(*owner.cancel.borrow());
    assert!(registry.preflights.is_empty());
}
