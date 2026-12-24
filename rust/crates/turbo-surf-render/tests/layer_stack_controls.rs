//! Native layer evidence against independently recorded Chrome 156 controls.
//! These selected comparisons are not a blanket paint or pixel parity claim.
use serde_json::{json, Value};
use std::collections::BTreeSet;
use turbo_surf_render::{DocumentHandle, LayerCaptureOptions, PageSession};

fn controls() -> Value {
    serde_json::from_str(include_str!(
        "../../../../harness/detection/fixtures/layer-stack-0811-controls.json"
    ))
    .unwrap()
}

fn options(point: Option<&Value>) -> LayerCaptureOptions {
    let mut value = json!({
        "detail":"content", "max_items":10000,
        "max_content_units":65536, "max_bytes":16777216
    });
    if let Some(point) = point {
        value["point"] = json!({
            "x":point["x"], "y":point["y"], "coordinate_space":"root_viewport"
        });
    }
    serde_json::from_value(value).unwrap()
}

fn root(page: &mut PageSession) -> DocumentHandle {
    let target = page.auxiliary_root_id().unwrap();
    page.documents(target)
        .unwrap()
        .into_iter()
        .find(DocumentHandle::is_main_frame)
        .unwrap()
}

fn captured_frame(capture: &Value) -> &Value {
    capture["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["frame_id"] == capture["selected_frame_id"])
        .unwrap()
}

fn source_id<'a>(frame: &'a Value, id: &str) -> &'a str {
    let quoted = format!("id=\"{id}\"");
    let single = format!("id='{id}'");
    let source = frame["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| {
            source["dom_id"] == id
                || source["html"]
                    .as_str()
                    .and_then(|html| html.split_once('>'))
                    .is_some_and(|(tag, _)| tag.contains(&quoted) || tag.contains(&single))
        })
        .unwrap_or_else(|| panic!("Missing captured raw source #{id}: {frame}"));
    source["source_id"].as_str().unwrap()
}

fn box_item<'a>(frame: &'a Value, id: &str) -> &'a Value {
    let source = source_id(frame, id);
    frame["layers"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["source_id"] == source && item["kind"] == "border_box")
        .unwrap_or_else(|| panic!("Missing native border box #{id}: {frame}"))
}

fn graph(capture: &Value) {
    assert_eq!(capture["schema_version"], 1);
    assert_eq!(capture["complete"], true);
    assert!(capture["snapshot_id"]
        .as_str()
        .unwrap()
        .parse::<u64>()
        .is_ok());
    for frame in capture["frames"].as_array().unwrap() {
        assert!(frame["frame_id"].as_str().unwrap().parse::<u64>().is_ok());
        if frame["status"] != "captured" {
            continue;
        }
        let items = frame["layers"]["items"].as_array().unwrap();
        let fragments: BTreeSet<_> = items
            .iter()
            .map(|item| item["fragment_id"].clone().to_string())
            .collect();
        assert_eq!(fragments.len(), items.len());
        assert_eq!(frame["layers"]["items_truncated"], false);
        assert_eq!(frame["layers"]["work_budget_exceeded"], false);
        for item in items {
            for key in ["layout_parent", "paint_parent"] {
                if !item[key].is_null() {
                    assert!(
                        fragments.contains(&item[key].to_string()),
                        "Dangling {key}: {item}"
                    );
                }
            }
            assert!(
                fragments.contains(&item["context_id"].to_string()),
                "Dangling context: {item}"
            );
            if let Some(source) = item["source_id"].as_str() {
                assert!(source.parse::<u64>().is_ok());
            } else {
                assert!(item["source_id"].is_null());
            }
        }
    }
}

fn close_rect(actual: &Value, expected: &Value, name: &str, id: &str) {
    let actual = actual.as_array().unwrap();
    for (at, key) in ["x", "y", "width", "height"].iter().enumerate() {
        let gap = (actual[at].as_f64().unwrap() - expected[key].as_f64().unwrap()).abs();
        assert!(gap <= 0.05, "{name} #{id} {key}: {actual:?} vs {expected}");
    }
}

fn compare_geometry(frame: &Value, case: &Value) {
    let name = case["name"].as_str().unwrap();
    for node in case["nodes"].as_array().unwrap() {
        let id = node["id"].as_str().unwrap();
        if node["display"] == "none" {
            // Unpainted DOM sources may be omitted from the native source table.
            continue;
        } else if matches!(
            id,
            "under"
                | "over"
                | "clip"
                | "visual-overflow"
                | "overflow-child"
                | "offscreen"
                | "inert"
        ) {
            let item = box_item(frame, id);
            let points = item["viewport_quad"].as_array().unwrap_or_else(|| {
                panic!("Missing supported viewport geometry: {name} #{id}: {item}")
            });
            let xs: Vec<_> = points
                .iter()
                .map(|point| point[0].as_f64().unwrap())
                .collect();
            let ys: Vec<_> = points
                .iter()
                .map(|point| point[1].as_f64().unwrap())
                .collect();
            let left = xs.iter().copied().fold(f64::INFINITY, f64::min);
            let top = ys.iter().copied().fold(f64::INFINITY, f64::min);
            let right = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let bottom = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            close_rect(
                &json!([left, top, right - left, bottom - top]),
                &node["rect"],
                name,
                id,
            );
        }
    }
}

fn compare_paint_pair(frame: &Value, case: &Value) {
    let order = case["paintOrderById"].as_object().unwrap();
    let pair = if order.contains_key("under") && order.contains_key("over") {
        Some(("under", "over"))
    } else if order.contains_key("item") && order.contains_key("sibling") {
        Some(("item", "sibling"))
    } else {
        None
    };
    let Some((first, second)) = pair else {
        return;
    };
    for id in [first, second] {
        if case["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|node| node["id"] == id && node["visibility"] == "hidden")
        {
            assert_eq!(box_item(frame, id)["native_visibility"], "hidden");
            // CDP assigns order zero to this unpainted layout node.
            return;
        }
    }
    if order[first] == order[second] {
        return;
    }
    let ids = [source_id(frame, first), source_id(frame, second)];
    let items = frame["layers"]["items"].as_array().unwrap();
    let positions: Vec<_> = ids
        .iter()
        .map(|source| {
            items
                .iter()
                .position(|item| item["source_id"] == *source && item["kind"] == "border_box")
                .unwrap()
        })
        .collect();
    assert_eq!(
        positions[0] < positions[1],
        order[first].as_u64() < order[second].as_u64(),
        "{} paint order",
        case["name"]
    );
}

fn compare_hit(frame: &Value, case: &Value, point: &Value) {
    let name = case["name"].as_str().unwrap();
    if frame["point"]["status"] == "unavailable" {
        assert!(
            matches!(
                name,
                "scroll-rounded-clip-overflow" | "modal-dialog-backdrop" | "popover-top-layer"
            ) || name.starts_with("context-"),
            "Simple profile must have actual hit evidence: {name}: {}",
            frame["point"]
        );
        assert!(!frame["point"]["reason"].as_str().unwrap().is_empty());
        return;
    }
    assert_eq!(
        frame["point"]["status"], "observed",
        "{name}: {}",
        frame["point"]
    );
    assert_eq!(
        frame["point"]["semantics"],
        "native_readonly_layout_candidates_and_trusted_touch_target"
    );
    let label = point["first"].as_str().unwrap();
    if let Some((_, id)) = label.split_once('#') {
        assert_eq!(
            frame["point"]["trusted_target_source_id"],
            source_id(frame, id),
            "{name} at {point}"
        );
    }
}

async fn install_fixture(page: &mut PageSession, setup: Option<&str>) {
    let script = match setup {
        Some("scroll") => "document.querySelector('#clip').scrollTop=25;void 0",
        Some("dialog") => "document.querySelector('#dialog').showModal();void 0",
        Some("popover") => "document.querySelector('#popover').showPopover();void 0",
        None => "void 0",
        Some(other) => panic!("Unknown recorded fixture setup {other}"),
    };
    page.eval_expression(script).await.unwrap();
    page.eval_expression("globalThis.inputEvents=0;for(const type of ['click','pointerdown','input','keydown'])addEventListener(type,()=>inputEvents++,true);void 0").await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn native_stacking_geometry_and_readonly_hits_match_selected_chrome156_controls() {
    let controls = controls();
    assert_eq!(controls["oracle"]["browser"], "156.0.8078.4");
    assert_eq!(controls["cases"].as_array().unwrap().len(), 22);
    for case in controls["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|case| !case["html"].is_null() && case["name"] != "large-layered-bounds")
    {
        let name = case["name"].as_str().unwrap();
        let mut page = PageSession::open(
            case["html"].as_str().unwrap(),
            "http://127.0.0.1/layers",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        page.set_viewport(800, 600).await.unwrap();
        install_fixture(&mut page, case["setup"].as_str()).await;
        let document = root(&mut page);
        let before = page
            .eval_json_expression("[document.documentElement.outerHTML,inputEvents]")
            .await
            .unwrap();
        for point in case["points"].as_array().unwrap() {
            let captured = page
                .capture_layer_stack(&document, &options(Some(point)))
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            graph(&captured);
            let frame = captured_frame(&captured);
            compare_geometry(frame, case);
            compare_paint_pair(frame, case);
            compare_hit(frame, case, point);
        }
        let after = page
            .eval_json_expression("[document.documentElement.outerHTML,inputEvents]")
            .await
            .unwrap();
        assert_eq!(
            before, after,
            "Read-only capture changed page or sent input: {name}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn large_layered_capture_is_complete_or_errors_before_cutting_the_graph() {
    let controls = controls();
    let case = controls["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "large-layered-bounds")
        .unwrap();
    let mut page = PageSession::open(
        case["html"].as_str().unwrap(),
        "http://127.0.0.1/large",
        "",
        "",
        5000,
    )
    .await
    .unwrap();
    page.set_viewport(800, 600).await.unwrap();
    let document = root(&mut page);
    let options: LayerCaptureOptions = serde_json::from_value(
        json!({"detail":"structural","max_items":10000,"max_bytes":16777216}),
    )
    .unwrap();
    let captured = page.capture_layer_stack(&document, &options).unwrap();
    graph(&captured);
    assert!(
        captured_frame(&captured)["layers"]["items"]
            .as_array()
            .unwrap()
            .len()
            >= 512
    );
    let small: LayerCaptureOptions =
        serde_json::from_value(json!({"detail":"structural","max_items":10})).unwrap();
    assert!(
        page.capture_layer_stack(&document, &small).is_err(),
        "A truncated graph must not claim complete"
    );
}

struct Origin {
    port: u16,
    task: Option<tokio::task::JoinHandle<()>>,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for Origin {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Origin {
    async fn start(templates: Vec<String>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let pages = std::sync::Arc::new(
            templates
                .into_iter()
                .map(|html| html.replace("__PORT__", &port.to_string()))
                .collect::<Vec<_>>(),
        );
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let recorded = hits.clone();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted=listener.accept()=>{
                        let (socket,_)=accepted.unwrap();
                        let pages=pages.clone();let hits=recorded.clone();
                        connections.spawn(async move { serve(socket, pages, hits).await; });
                    }
                    Some(joined)=connections.join_next(),if !connections.is_empty()=>{joined.unwrap();}
                }
            }
        });
        Self {
            port,
            task: Some(task),
            hits,
        }
    }

    async fn finish(mut self) {
        let task = self.task.take().unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
    }
}

async fn serve(
    mut socket: tokio::net::TcpStream,
    pages: std::sync::Arc<Vec<String>>,
    hits: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut header = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while !header.windows(4).any(|part| part == b"\r\n\r\n") {
            let mut part = [0; 1024];
            let length = socket.read(&mut part).await.unwrap();
            assert!(length > 0 && header.len() + length <= 16384);
            header.extend_from_slice(&part[..length]);
        }
    })
    .await
    .unwrap();
    let header = String::from_utf8(header).unwrap();
    let path = header.split_whitespace().nth(1).unwrap();
    hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let url = url::Url::parse(&format!("http://127.0.0.1{path}")).unwrap();
    let body = if url.path() == "/new" {
        "<body><button id=replacement>new</button>".to_owned()
    } else {
        let depth: usize = url
            .query_pairs()
            .find(|(key, _)| key == "depth")
            .unwrap()
            .1
            .parse()
            .unwrap();
        pages[depth].clone()
    };
    let response = format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    socket.write_all(response.as_bytes()).await.unwrap();
}

fn captured_ids(capture: &Value) -> BTreeSet<String> {
    capture["frames"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|frame| frame["status"] == "captured")
        .map(|frame| frame["frame_id"].as_str().unwrap().to_owned())
        .collect()
}

async fn frame_matrix(cross: bool) {
    let controls = controls();
    let key = if cross { "cross" } else { "same" };
    let templates = controls["frames"][key]
        .as_array()
        .unwrap()
        .iter()
        .map(|html| html.as_str().unwrap().to_owned())
        .collect();
    let origin = Origin::start(templates).await;
    let html = controls["frames"][key][0]
        .as_str()
        .unwrap()
        .replace("__PORT__", &origin.port.to_string());
    let url = format!(
        "http://127.0.0.1:{}/frame?depth=0&cross={}",
        origin.port,
        u8::from(cross)
    );
    let mut page = PageSession::open(&html, &url, "", "", 5000).await.unwrap();
    page.set_viewport(800, 600).await.unwrap();
    let target = page.auxiliary_root_id().unwrap();
    let documents = page.documents(target).unwrap();
    assert_eq!(
        documents.len(),
        3,
        "Actual nested frame hydration: {documents:?}"
    );
    assert!(origin.hits.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    let root = documents
        .iter()
        .find(|frame| frame.is_main_frame())
        .unwrap();
    let child = documents
        .iter()
        .find(|frame| frame.parent_token() == Some(root.token()))
        .unwrap();
    let leaf = documents
        .iter()
        .find(|frame| frame.parent_token() == Some(child.token()))
        .unwrap();
    assert_eq!(root.origin() == child.origin(), !cross);
    let captured = page.capture_layer_stack(root, &options(None)).unwrap();
    graph(&captured);
    assert_eq!(captured_ids(&captured).len(), 3);
    let child_id = child.token().to_string();
    let child_frame = captured["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["frame_id"].as_str() == Some(child_id.as_str()))
        .unwrap();
    let recorded = controls["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| {
            case["name"]
                == if cross {
                    "nested-cross-origin"
                } else {
                    "nested-same-origin"
                }
        })
        .unwrap();
    let matrix = child_frame["root_viewport_transform"].as_array().unwrap();
    let sample = &recorded["frameMappedSample"];
    let local = &sample["local"];
    for (axis, terms) in [(0, [0, 2, 4]), (1, [1, 3, 5])] {
        let actual = matrix[terms[0]].as_f64().unwrap() * local[0].as_f64().unwrap()
            + matrix[terms[1]].as_f64().unwrap() * local[1].as_f64().unwrap()
            + matrix[terms[2]].as_f64().unwrap();
        let expected = sample["rootViewport"][axis].as_f64().unwrap();
        assert!(
            (actual - expected).abs() < 0.05,
            "Frame viewport affine map: axis {axis}, {actual} vs {expected}"
        );
    }
    let selected_options: LayerCaptureOptions = serde_json::from_value(json!({"detail":"content","include_descendant_frames":false,"max_content_units":65536,"max_bytes":16777216})).unwrap();
    let selected = page.capture_layer_stack(child, &selected_options).unwrap();
    graph(&selected);
    assert_eq!(
        captured_ids(&selected),
        BTreeSet::from([child.token().to_string()])
    );
    let root_id = root.token().to_string();
    let ancestor = selected["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["frame_id"].as_str() == Some(root_id.as_str()))
        .unwrap();
    assert_eq!(ancestor["status"], "ancestor_metadata");
    let selected_leaf = page.capture_layer_stack(leaf, &selected_options).unwrap();
    graph(&selected_leaf);
    assert_eq!(
        captured_ids(&selected_leaf),
        BTreeSet::from([leaf.token().to_string()])
    );
    assert!(captured_frame(&selected_leaf)["sources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|source| source["text"] == "leaf"));
    let page_access: Value = serde_json::from_str(&page.eval_json_expression("(()=>{try{return !!document.querySelector('iframe').contentWindow.document.body}catch(e){return e.name}})()").await.unwrap()).unwrap();
    assert_eq!(
        page_access,
        if cross {
            json!("SecurityError")
        } else {
            json!(true)
        }
    );
    page.eval_expression(&format!(
        "document.querySelector('iframe').src='http://127.0.0.1:{}/new';void 0",
        origin.port
    ))
    .await
    .unwrap();
    // A src setter starts navigation; the previous document lives until commit.
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            page.poll_document_work(root).await.unwrap();
            if page.documents(target).unwrap().iter().any(|document| {
                document.parent_token() == Some(root.token())
                    && document.url().is_some_and(|url| url.ends_with("/new"))
            }) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("Local frame navigation must commit");
    assert!(
        page.capture_layer_stack(child, &options(None)).is_err(),
        "Committed navigation must retire the old physical child handle"
    );
    assert!(
        page.capture_layer_stack(leaf, &options(None)).is_err(),
        "Navigation must retire old descendants"
    );
    page.eval_expression("document.querySelector('iframe').remove();void 0")
        .await
        .unwrap();
    assert_eq!(page.documents(target).unwrap().len(), 1);
    assert!(page.capture_layer_stack(child, &options(None)).is_err());
    origin.finish().await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_nested_same_origin_layer_scope_and_navigation_match_chrome_control() {
    frame_matrix(false).await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_nested_cross_origin_layer_scope_and_navigation_match_chrome_control() {
    frame_matrix(true).await;
}
