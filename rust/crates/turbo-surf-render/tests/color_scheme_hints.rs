//! Negotiated hints and native media use the same context preference.
use std::io::{Read, Write};
use turbo_surf_core::request_context::ClientHints;
use turbo_surf_render::{BrowserStorage, PageSession};

const HTML: &str = "<!doctype html><style>#box{width:20px;height:20px}@media(prefers-color-scheme:dark){#box{width:40px}}</style><div id=box>box</div>";

#[tokio::test(flavor = "current_thread")]
async fn negotiated_color_scheme_tracks_context_updates_without_leaking_before_opt_in() {
    #[cfg(target_os = "macos")]
    let appearance = macos::Appearance::new();
    #[cfg(target_os = "macos")]
    appearance.set("Light");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for _ in 0..(8 + if cfg!(target_os = "macos") { 4 } else { 0 }) {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let mut chunk = [0; 4096];
                let count = socket.read(&mut chunk).unwrap();
                assert_ne!(count, 0);
                request.extend_from_slice(&chunk[..count]);
            }
            let request = String::from_utf8(request).unwrap();
            let scheme = request
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("sec-ch-prefers-color-scheme"))
                .map(|(_, value)| value.trim());
            let body = serde_json::to_string(&scheme).unwrap();
            let opt_in = if request.starts_with("GET /opt-in ") {
                "Accept-CH: Sec-CH-Prefers-Color-Scheme\r\n"
            } else {
                ""
            };
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n{opt_in}\r\n{body}", body.len()).unwrap();
        }
    });
    let profile = BrowserStorage::default();
    let first = profile.new_tab().unwrap();
    let second = profile.new_tab().unwrap();
    first
        .configure_emulation(r#"{"colorScheme":"light"}"#)
        .unwrap();
    second
        .configure_emulation(r#"{"colorScheme":"dark"}"#)
        .unwrap();
    let hints = ClientHints::default();
    let mut page = PageSession::open_with_browsing_state(
        HTML,
        &base,
        "",
        "",
        60_000,
        "",
        hints.clone(),
        &[],
        first.clone(),
    )
    .await
    .unwrap();
    for path in ["before", "opt-in"] {
        assert_eq!(
            page.eval_json_expression(&format!("fetch('/{path}').then(r=>r.json())"))
                .await
                .unwrap(),
            "null"
        );
    }
    check(&mut page, "light").await;
    for (scheme, expected) in [
        ("dark", "dark"),
        ("no-preference", "light"),
        ("light", "light"),
    ] {
        first
            .configure_emulation(&format!(r#"{{"colorScheme":"{scheme}"}}"#))
            .unwrap();
        check(&mut page, expected).await;
    }
    first.configure_emulation("{}").unwrap();
    check(&mut page, turbo_surf_core::host_preferences::color_scheme()).await;
    let mut other =
        PageSession::open_with_browsing_state(HTML, &base, "", "", 60_000, "", hints, &[], second)
            .await
            .unwrap();
    check(&mut other, "dark").await;
    #[cfg(target_os = "macos")]
    for watched in [&mut page, &mut other] {
        watched.eval_json_expression("(()=>{globalThis.colors=[];globalThis.resizes=0;matchMedia('(prefers-color-scheme:dark)').addEventListener('change',event=>colors.push(event.matches));addEventListener('resize',()=>resizes++);return true})()")
            .await.unwrap();
    }
    #[cfg(target_os = "macos")]
    for (native, expected, events) in [
        ("Dark", "dark", serde_json::json!([true])),
        ("Light", "light", serde_json::json!([true, false])),
    ] {
        appearance.set(native);
        assert_eq!(turbo_surf_core::host_preferences::color_scheme(), expected);
        check(&mut page, expected).await;
        check(&mut other, "dark").await;
        for _ in 0..2 {
            let actual = page
                .eval_json_expression(
                    "new Promise(resolve=>requestAnimationFrame(()=>resolve([colors,resizes])))",
                )
                .await
                .unwrap();
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&actual).unwrap(),
                serde_json::json!([events, 0])
            );
            assert_eq!(
                other
                    .eval_json_expression("new Promise(resolve=>requestAnimationFrame(()=>resolve([colors,resizes])))")
                    .await
                    .unwrap(),
                "[[],0]"
            );
        }
    }
    let retired = page.eval_json_expression(r#"(async()=>{
      const frame=document.createElement('iframe');frame.srcdoc='<!doctype html><p>frame</p>';
      const loaded=new Promise(resolve=>frame.onload=resolve);document.body.append(frame);await loaded;
      const query=matchMedia.call(frame.contentWindow,'(min-width:1px)'),events=[];
      query.addEventListener('change',event=>events.push(event.matches));
      await new Promise(resolve=>requestAnimationFrame(resolve));frame.remove();
      await new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)));
      return [query.matches,events];
    })()"#).await.unwrap();
    assert_eq!(retired, "[false,[]]");
    page.close();
    other.close();
    server.join().unwrap();
}

async fn check(page: &mut PageSession, expected: &str) {
    let value = page.eval_json_expression("fetch('/after').then(r=>r.json()).then(scheme=>[scheme,matchMedia('(prefers-color-scheme: dark)').matches,matchMedia('(prefers-color-scheme: light)').matches,document.getElementById('box').getBoundingClientRect().width])")
        .await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&value).unwrap(),
        serde_json::json!([
            expected,
            expected == "dark",
            expected == "light",
            if expected == "dark" { 40 } else { 20 }
        ])
    );
}

// A volatile argument domain changes only this test process, never OS settings.
#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{c_char, c_void, CString};
    type Id = *mut c_void;
    #[link(name = "objc")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
        fn objc_autoreleasePoolPush() -> Id;
        fn objc_autoreleasePoolPop(pool: Id);
    }
    unsafe fn selector(value: &[u8]) -> Id {
        sel_registerName(value.as_ptr().cast())
    }
    unsafe fn object(receiver: Id, method: &[u8]) -> Id {
        let send: unsafe extern "C" fn(Id, Id) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        send(receiver, selector(method))
    }
    unsafe fn string(value: &str) -> Id {
        let value = CString::new(value).unwrap();
        let send: unsafe extern "C" fn(Id, Id, *const c_char) -> Id =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        send(
            objc_getClass(c"NSString".as_ptr()),
            selector(b"stringWithUTF8String:\0"),
            value.as_ptr(),
        )
    }
    pub(super) struct Appearance {
        pool: Id,
        defaults: Id,
        previous: Id,
    }
    impl Appearance {
        pub(super) fn new() -> Self {
            unsafe {
                let pool = objc_autoreleasePoolPush();
                let defaults = object(
                    objc_getClass(c"NSUserDefaults".as_ptr()),
                    b"standardUserDefaults\0",
                );
                let send: unsafe extern "C" fn(Id, Id, Id) -> Id =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                let previous = object(
                    send(
                        defaults,
                        selector(b"volatileDomainForName:\0"),
                        string("NSArgumentDomain"),
                    ),
                    b"copy\0",
                );
                Self {
                    pool,
                    defaults,
                    previous,
                }
            }
        }
        pub(super) fn set(&self, scheme: &str) {
            unsafe {
                let domain = object(self.previous, b"mutableCopy\0");
                let send: unsafe extern "C" fn(Id, Id, Id, Id) =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                send(
                    domain,
                    selector(b"setObject:forKey:\0"),
                    string(scheme),
                    string("AppleInterfaceStyle"),
                );
                send(
                    self.defaults,
                    selector(b"setVolatileDomain:forName:\0"),
                    domain,
                    string("NSArgumentDomain"),
                );
                object(domain, b"release\0");
            }
        }
    }
    impl Drop for Appearance {
        fn drop(&mut self) {
            unsafe {
                let send: unsafe extern "C" fn(Id, Id, Id, Id) =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                send(
                    self.defaults,
                    selector(b"setVolatileDomain:forName:\0"),
                    self.previous,
                    string("NSArgumentDomain"),
                );
                object(self.previous, b"release\0");
                objc_autoreleasePoolPop(self.pool);
            }
        }
    }
}
