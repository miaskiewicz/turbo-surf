//! Chrome favicon discovery for top-level documents.

use turbo_dom_parser::rtdom::Tree;
use turbo_surf_core::url::{is_http_url, origin_of, resolve};

/// Icon candidates for a top-level document, in most-recent-first order.
/// The caller must validate image data before choosing a candidate.
pub fn candidates(
    html: &str,
    document_url: &str,
    media_matches: impl Fn(&str) -> bool,
) -> Vec<String> {
    if !is_http_url(document_url) {
        return Vec::new();
    }
    let tree = Tree::parse(html);
    let base = tree
        .query_selector("base[href]")
        .and_then(|element| tree.get_attribute(element, "href"))
        .and_then(|href| resolve(document_url, href))
        .unwrap_or_else(|| document_url.to_owned());
    let mut icons: Vec<(String, Option<u32>)> = Vec::new();
    let mut has_icon = false;
    for &element in tree.query_selector_all("link[rel][href]").iter() {
        // The selector admits only links with a rel attribute.
        let rel = tree.get_attribute(element, "rel").unwrap_or_default();
        if !rel
            .split_ascii_whitespace()
            .any(|token| token.eq_ignore_ascii_case("icon"))
        {
            continue;
        }
        if tree
            .get_attribute(element, "media")
            .is_some_and(|media| !media.trim().is_empty() && !media_matches(media))
        {
            continue;
        }
        has_icon = true;
        // Empty or missing hrefs cannot resolve to an icon.
        let href = tree.get_attribute(element, "href").unwrap_or_default();
        let Some(url) = resolve(&base, href) else {
            continue;
        };
        if is_http_url(&url) || url.starts_with("data:") {
            let size = tree.get_attribute(element, "sizes").and_then(icon_size);
            icons.push((url, size));
        }
    }
    if !has_icon {
        // An admitted HTTP URL always has an origin.
        if let Some(origin) = origin_of(document_url) {
            return vec![format!("{origin}/favicon.ico")];
        }
    } else {
        icons.reverse();
        icons.sort_by_key(|(_, size)| size_score(*size));
    }
    let mut urls = Vec::new();
    for (url, _) in icons {
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls
}

const PREFERRED_ICON_SIZE: u32 = 16 * turbo_surf_core::fingerprint::DEVICE_PIXEL_RATIO as u32;

fn icon_size(sizes: &str) -> Option<u32> {
    sizes
        .split_ascii_whitespace()
        .filter_map(|entry| {
            if entry.eq_ignore_ascii_case("any") {
                return Some(PREFERRED_ICON_SIZE);
            }
            let (width, height) = entry.split_once(['x', 'X'])?;
            let width: u32 = width.parse().ok()?;
            let height: u32 = height.parse().ok()?;
            (width > 0 && width == height).then_some(width)
        })
        .min_by_key(|size| size_score(Some(*size)))
}

fn size_score(size: Option<u32>) -> (u8, u32) {
    match size {
        Some(size) if size >= PREFERRED_ICON_SIZE => (0, size - PREFERRED_ICON_SIZE),
        Some(size) => (1, PREFERRED_ICON_SIZE - size),
        None => (2, 0),
    }
}

use std::collections::BTreeMap;
use tokio::task::JoinHandle;
use turbo_surf_core::cookies::CookieJar;
use turbo_surf_core::fingerprint::Profile;
use turbo_surf_core::http_cache::HttpCache;
use turbo_surf_core::net::{fetch_bytes, FetchOptions};
use turbo_surf_core::request_context::{ClientHints, Destination, RequestContext, RequestMode};

pub struct IconTask(Option<JoinHandle<CookieJar>>);
impl Drop for IconTask {
    fn drop(&mut self) {
        if let Some(task) = &self.0 {
            task.abort();
        }
    }
}
impl IconTask {
    pub fn finished(&self) -> bool {
        self.0.as_ref().is_some_and(JoinHandle::is_finished)
    }
    pub async fn finish(mut self) -> Option<CookieJar> {
        self.0.take()?.await.ok()
    }

    /// Take a completed job without blocking the host's document.
    pub fn try_finish(&mut self) -> Option<CookieJar> {
        use futures_util::FutureExt;
        if !self.finished() {
            return None;
        }
        self.0.take()?.now_or_never()?.ok()
    }
}

pub struct IconRequest {
    pub document: String,
    pub candidates: Vec<(String, Profile)>,
    pub headers: BTreeMap<String, String>,
    pub jar: CookieJar,
    pub hints: ClientHints,
    pub cache: HttpCache,
    pub response_headers: Vec<(String, String)>,
    pub response_effects: std::sync::Arc<turbo_surf_core::net::ResponseSideEffects<'static>>,
}

pub fn start(request: IconRequest) -> IconTask {
    IconTask(Some(tokio::spawn(run(request))))
}

async fn run(mut request: IconRequest) -> CookieJar {
    let site =
        turbo_surf_core::request_context::schemeful_site(&request.document).unwrap_or_default();
    let partition = format!("{site}\n{site}\n0\n0");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    for (url, profile) in request.candidates {
        if url.starts_with("data:") {
            if url.len() > 3 * 1024 * 1024 {
                continue;
            }
            let valid = turbo_dom_layout::image::decode_data_url(&url)
                .filter(|data| data.bytes.len() <= 1024 * 1024)
                .is_some_and(|data| valid_icon(&data.bytes));
            if valid {
                break;
            }
            continue;
        }
        if request.cache.missing_favicon(&partition, &url) {
            continue;
        }
        let generation = request.cache.favicon_generation();
        let mut context =
            RequestContext::resource(&request.document, Destination::Image, RequestMode::NoCors);
        context.favicon = true;
        context.apply_referrer_policy_headers(&request.response_headers);
        let opts = FetchOptions {
            headers: request.headers.clone(),
            context: Some(context),
            response_side_effects: Some(request.response_effects.as_ref()),
            client_hints: Some(&request.hints),
            jar: Some(&mut request.jar),
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs_f64()
                * 1000.0,
            http_cache: Some(&request.cache),
            cache_partition: partition.clone(),
            profile: Some(&profile),
            allow_non_html: true,
            max_bytes: Some(1024 * 1024),
            ..Default::default()
        };
        let response = tokio::time::timeout_at(deadline, fetch_bytes(&url, opts)).await;
        if let Ok(Ok((_, bytes, status))) = response {
            if status == 404 {
                request
                    .cache
                    .remember_missing_favicon(&partition, &url, generation);
            }
            if (200..300).contains(&status) && valid_icon(&bytes) {
                break;
            }
        }
    }
    request.jar
}

fn valid_icon(bytes: &[u8]) -> bool {
    use turbo_dom_layout::image::{decode, probe, sniff, Format};
    let Some(size) = probe(bytes).or_else(|| turbo_dom_layout::svg::probe_svg(bytes)) else {
        return false;
    };
    if u64::from(size.width) * u64::from(size.height) > 16 * 1024 * 1024 {
        return false;
    }
    match sniff(bytes) {
        Some(Format::Png | Format::Jpeg) => decode(bytes).is_some(),
        Some(_) | None => true,
    }
}

#[cfg(test)]
mod tests {
    fn candidates(html: &str, document_url: &str) -> Vec<String> {
        super::candidates(html, document_url, |media| media != "not all")
    }

    #[test]
    fn ignores_icons_with_nonmatching_media() {
        assert_eq!(
            candidates(
                "<link rel=icon href=/excluded media='not all'>",
                "https://example.test/"
            ),
            vec!["https://example.test/favicon.ico"]
        );
        assert_eq!(
            candidates(
                "<link rel=icon href=/included><link rel=icon href=/excluded media='not all'>",
                "https://example.test/"
            ),
            vec!["https://example.test/included"]
        );
    }

    #[test]
    fn rejects_broken_and_unknown_icons() {
        assert!(!super::valid_icon(b"not an image"));
        assert!(!super::valid_icon(b"\x89PNG\r\n\x1a\n"));
        assert!(!super::valid_icon(b"\x00\x00\x01\x00"));
    }

    #[test]
    fn accepts_svg() {
        assert!(super::valid_icon(
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"></svg>"#
        ));
    }

    #[test]
    fn accepts_real_png() {
        assert!(super::valid_icon(include_bytes!("favicon-fixture.png")));
    }

    #[test]
    fn empty_href_and_media_are_handled() {
        assert!(candidates("<link rel=icon href=''>", "https://example.test/").is_empty());
        assert_eq!(
            candidates(
                "<link rel=icon href='/x' media=' '>",
                "https://example.test/"
            ),
            vec!["https://example.test/x"]
        );
    }

    #[test]
    fn oversized_image_header_is_rejected() {
        let mut bytes = include_bytes!("favicon-fixture.png").to_vec();
        bytes[16..20].copy_from_slice(&5000_u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&5000_u32.to_be_bytes());
        bytes[29..33].copy_from_slice(&0x5d9887cb_u32.to_be_bytes());
        assert_eq!(turbo_dom_layout::image::probe(&bytes).unwrap().width, 5000);
        assert!(!super::valid_icon(&bytes));
    }

    fn icon_request(candidates: Vec<String>) -> super::IconRequest {
        super::IconRequest {
            document: "http://127.0.0.1/".into(),
            candidates: candidates
                .into_iter()
                .map(|url| (url, turbo_surf_core::fingerprint::default_profile()))
                .collect(),
            headers: Default::default(),
            jar: super::CookieJar::new(),
            hints: super::ClientHints::default(),
            cache: super::HttpCache::default(),
            response_headers: Vec::new(),
            response_effects: std::sync::Arc::new(|_, _, _| {}),
        }
    }

    #[tokio::test]
    async fn oversized_data_and_unreachable_network_finish_without_panicking() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let oversized = format!("data:image/png;base64,{}", "A".repeat(3 * 1024 * 1024));
        let request = icon_request(vec![oversized, format!("http://{addr}/icon.png")]);
        assert_eq!(super::run(request).await.size(), 0);
    }

    #[tokio::test]
    async fn cached_missing_and_invalid_data_are_skipped_before_valid_data() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/icon.png", listener.local_addr().unwrap());
        let valid = "data:image/svg+xml,%3Csvg%20xmlns%3D%27http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%27%20width%3D%2716%27%20height%3D%2716%27%3E%3C%2Fsvg%3E";
        let decoded = turbo_dom_layout::image::decode_data_url(valid).unwrap();
        assert!(super::valid_icon(&decoded.bytes));
        let request = icon_request(vec![
            url.clone(),
            "data:image/png;base64,AA==".into(),
            valid.into(),
            url.clone(),
        ]);
        let site = turbo_surf_core::request_context::schemeful_site(&request.document).unwrap();
        let partition = format!("{site}\n{site}\n0\n0");
        request.cache.remember_missing_favicon(
            &partition,
            &url,
            request.cache.favicon_generation(),
        );
        assert_eq!(super::run(request).await.size(), 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    // Accept one connection, read the request, and reply with a canned response.
    async fn serve_once(listener: tokio::net::TcpListener, response: Vec<u8>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let _ = socket.write_all(&response).await;
                let _ = socket.flush().await;
            }
        });
    }

    fn http_response(status_line: &str, content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "{status_line}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    #[tokio::test]
    async fn a_valid_icon_response_stops_before_later_candidates() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/icon.png", listener.local_addr().unwrap());
        // A second candidate whose server must never be contacted once the first wins.
        let later = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let later_url = format!("http://{}/later.png", later.local_addr().unwrap());
        let png = include_bytes!("favicon-fixture.png");
        serve_once(listener, http_response("HTTP/1.1 200 OK", "image/png", png)).await;
        let request = icon_request(vec![url, later_url]);
        assert_eq!(super::run(request).await.size(), 0);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), later.accept())
                .await
                .is_err(),
            "the winning icon must stop the candidate loop"
        );
    }

    #[tokio::test]
    async fn a_404_icon_is_remembered_as_missing() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/icon.png", listener.local_addr().unwrap());
        serve_once(
            listener,
            http_response("HTTP/1.1 404 Not Found", "text/plain", b""),
        )
        .await;
        let request = icon_request(vec![url.clone()]);
        let cache = request.cache.clone();
        let site = turbo_surf_core::request_context::schemeful_site(&request.document).unwrap();
        let partition = format!("{site}\n{site}\n0\n0");
        assert_eq!(super::run(request).await.size(), 0);
        assert!(cache.missing_favicon(&partition, &url));
    }

    #[tokio::test]
    async fn a_valid_status_with_a_non_image_body_is_not_remembered() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/icon.png", listener.local_addr().unwrap());
        serve_once(
            listener,
            http_response("HTTP/1.1 200 OK", "image/png", b"not an image"),
        )
        .await;
        let request = icon_request(vec![url.clone()]);
        let cache = request.cache.clone();
        let site = turbo_surf_core::request_context::schemeful_site(&request.document).unwrap();
        let partition = format!("{site}\n{site}\n0\n0");
        assert_eq!(super::run(request).await.size(), 0);
        assert!(!cache.missing_favicon(&partition, &url));
    }

    #[tokio::test]
    async fn favicon_uses_real_cookie_expiry_for_requests_and_response_journals() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let url = format!("{origin}/favicon.ico");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            while !bytes.windows(4).any(|window| window == b"\r\n\r\n") {
                let mut chunk = [0; 1024];
                let read = socket.read(&mut chunk).await.unwrap();
                assert!(read > 0 && bytes.len() + read <= 16384);
                bytes.extend_from_slice(&chunk[..read]);
            }
            let png = include_bytes!("favicon-fixture.png");
            let mut response = format!("HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nSet-Cookie: favicon_earned=yes; Max-Age=60; Path=/\r\nConnection: close\r\n\r\n", png.len()).into_bytes();
            response.extend_from_slice(png);
            socket.write_all(&response).await.unwrap();
            String::from_utf8(bytes).unwrap()
        });
        let epoch = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs_f64()
                * 1000.0
        };
        let before = epoch();
        let mut original = super::CookieJar::new();
        original.set_from_response(
            &origin,
            &["expired=never; Max-Age=1; Path=/".into()],
            before - 5000.0,
        );
        original.set_from_response(&origin, &["live=send; Max-Age=120; Path=/".into()], before);
        let mut request = icon_request(vec![url]);
        request.document = format!("{origin}/");
        request.jar = original.fork_for_request();
        original.set_from_response(&origin, &["concurrent=keep; Path=/".into()], before);
        let returned = super::run(request).await;
        let after = epoch();
        let headers = tokio::time::timeout(std::time::Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(headers.contains("live=send"), "{headers}");
        assert!(!headers.contains("expired=never"), "{headers}");
        let earned = returned
            .all()
            .into_iter()
            .find(|cookie| cookie.name == "favicon_earned")
            .unwrap();
        assert!(
            earned.expires_at >= before + 60000.0,
            "{}",
            earned.expires_at
        );
        assert!(
            earned.expires_at <= after + 60000.0,
            "{}",
            earned.expires_at
        );
        original.merge_request_changes(returned);
        let cookies = original.cookie_header(&origin, after);
        for expected in ["live=send", "favicon_earned=yes", "concurrent=keep"] {
            assert!(cookies.contains(expected), "{cookies}");
        }
        assert!(!cookies.contains("expired=never"), "{cookies}");
    }

    #[tokio::test]
    async fn background_task_reports_pending_and_completed_state() {
        let mut task = super::start(icon_request(vec![]));
        assert!(task.try_finish().is_none());
        tokio::task::yield_now().await;
        assert!(task.finished());
        assert_eq!(task.try_finish().unwrap().size(), 0);
    }

    #[tokio::test]
    async fn finish_awaits_the_completed_jar() {
        let task = super::start(icon_request(vec![]));
        assert_eq!(task.finish().await.unwrap().size(), 0);
    }

    #[tokio::test]
    async fn dropping_a_task_aborts_its_pending_work() {
        // A reachable server that never answers keeps the fetch pending, so the
        // task is still live when it is dropped and the abort path runs.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/icon.png", listener.local_addr().unwrap());
        let task = super::start(icon_request(vec![url]));
        assert!(!task.finished());
        drop(task);
    }

    #[test]
    fn size_parser_handles_any_multiple_and_invalid_sizes() {
        assert_eq!(super::icon_size("any"), Some(32));
        assert_eq!(super::icon_size("16X16 32x32 48x48"), Some(32));
        assert_eq!(super::icon_size("20x20 48x48"), Some(48));
        assert_eq!(super::icon_size("0x0 12x16 bad 1xfoo"), None);
        assert_eq!(super::size_score(None), (2, 0));
        assert_eq!(super::size_score(Some(16)), (1, 16));
    }

    #[test]
    fn chrome_uses_root_fallback_without_a_link_icon() {
        assert_eq!(
            candidates(
                "<link rel='apple-touch-icon' href='/touch.png'>",
                "https://example.test/a/page"
            ),
            vec!["https://example.test/favicon.ico"]
        );
    }

    #[test]
    fn chrome_uses_explicit_icons_in_reverse_document_order() {
        assert_eq!(
            candidates(
                "<link rel='ICON' href='/one.png'><link rel='shortcut icon' href='/two.png'>",
                "https://example.test/page"
            ),
            vec![
                "https://example.test/two.png",
                "https://example.test/one.png"
            ]
        );
    }

    #[test]
    fn chrome_prefers_32px_even_when_16px_is_later() {
        assert_eq!(candidates("<link rel='icon' sizes='32x32' href='/big.png'><link rel='icon' sizes='16x16' href='/small.png'>", "https://example.test/"), vec!["https://example.test/big.png", "https://example.test/small.png"]);
    }

    #[test]
    fn resolves_first_base_and_deduplicates_icons() {
        assert_eq!(candidates("<base href='/assets/'><base href='/ignored/'><link rel='icon' href='a.png'><link rel='icon' href='a.png'>", "https://example.test/page"), vec!["https://example.test/assets/a.png"]);
    }

    #[test]
    fn rejects_non_http_icons_and_non_http_documents() {
        assert!(candidates("", "about:blank").is_empty());
        assert!(candidates(
            "<link rel='icon' href='javascript:alert(1)'>",
            "https://example.test/"
        )
        .is_empty());
        assert_eq!(
            candidates(
                "<link rel='icon' href='data:image/png;base64,AA=='>",
                "https://example.test/"
            ),
            vec!["data:image/png;base64,AA=="]
        );
    }
}
