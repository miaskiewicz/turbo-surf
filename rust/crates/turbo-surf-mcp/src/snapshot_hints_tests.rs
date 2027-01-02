use super::*;
use crate::snapshot_views::{Options, Scope, SnapshotStore};
use serde_json::json;

fn control(key: &str, name: &str, hint: Option<&str>) -> Control {
    Control {
        key: key.into(),
        name: name.into(),
        role: "button".into(),
        value: None,
        checked: None,
        disabled: false,
        form: None,
        hint: hint.map(str::to_owned),
    }
}

fn entry(key: &str, name: &str, hint: Option<&str>) -> Entry {
    Entry {
        scope: None,
        reference: key.into(),
        control: control(key, name, hint),
    }
}

fn hint(html: &str) -> Option<String> {
    let tree = Tree::parse(html);
    Collector::new(&tree).hint(tree.query_selector("button,input,img").unwrap())
}

#[test]
fn static_hints_use_icon_image_stable_attribute_and_nearest_context() {
    assert_eq!(hint("<article>Far<ul><li>Near<button data-icon=cart data-testid=buy id=fallback><img src='/img/cart%20small.png?secret=x#ignored'></button></li></ul></article>").as_deref(), Some("icon:cart; img:cart small.png; data-testid:buy; in:Near"));
    assert_eq!(
        hint("<button><svg><use href='/sprite.svg#trash'></use></svg></button>").as_deref(),
        Some("icon:trash")
    );
    assert_eq!(
        hint("<button><svg><use xlink:href='#edit'></use></svg></button>").as_deref(),
        Some("icon:edit")
    );
    assert_eq!(
        hint("<button data-icon='  '><i data-icon='heart'></i></button>").as_deref(),
        Some("icon:heart")
    );
    assert_eq!(
        hint("<button class='fas fa-solid fa-heart' name='favorite'></button>").as_deref(),
        Some("icon:fa-heart; name:favorite")
    );
    assert_eq!(
        hint("<button><i class='wrapper icon-edit'></i></button>").as_deref(),
        Some("icon:icon-edit")
    );
    assert_eq!(
        hint(
            "<table><tr><td>Order 7</td><td><button id='delete-order'></button></td></tr></table>"
        )
        .as_deref(),
        Some("id:delete-order; in:Order 7")
    );
    assert_eq!(
        hint("<article>Story<button></button></article>").as_deref(),
        Some("in:Story")
    );
    assert_eq!(
        hint("<input type=image src='https://cdn.test/a.png?token=secret'>").as_deref(),
        Some("img:a.png")
    );
    assert_eq!(hint("<img src='/a/b.svg'>").as_deref(), Some("img:b.svg"));
    assert_eq!(hint("<button></button>"), None);
}

#[test]
fn signal_precedence_and_stability_reject_common_generated_identifiers() {
    assert_eq!(
        icon(&Signals {
            data_icon: " direct ".into(),
            sprite: "#sprite".into(),
            classes: "fa-heart".into(),
            ..Default::default()
        }),
        "direct"
    );
    assert_eq!(
        icon(&Signals {
            sprite: "#".into(),
            classes: "fa-solid bi-heart".into(),
            ..Default::default()
        }),
        "bi-heart"
    );
    assert_eq!(
        icon(&Signals {
            classes: "plain fa- fa-solid fa-regular fa-brands fa-light fa-duotone".into(),
            ..Default::default()
        }),
        ""
    );
    assert_eq!(
        hint("<button data-testid=':r1:' name='cart' id='other'></button>").as_deref(),
        Some("name:cart")
    );
    assert_eq!(
        hint("<button data-testid='radix-12' name='1234' id='cart'></button>").as_deref(),
        Some("id:cart")
    );
    for generated in [
        "",
        ":r1:",
        "Radix-9",
        "headlessui-menu-1",
        "mui-7",
        "react-select-1",
        "«r1»",
        "_r_1_",
        "css-abcdef",
        "ember42",
        "12345",
        "2f1e8345-01ab-4123-a567-76543210abcd",
        "abcdefabcdefabcd",
    ] {
        assert!(!stable(generated), "{generated}");
    }
    assert!(!stable(&"x".repeat(129)));
    for authored in [
        "save",
        "account123",
        "商品",
        "menu-item",
        "deadbeef",
        "abcdefghijklmnop",
    ] {
        assert!(stable(authored), "{authored}");
    }
    assert_eq!(
        hint("<button data-testid=' :r1: ' name='1234' id='css-abcd'></button>"),
        None
    );
    assert_eq!(
        hint(&format!("<button id='{}'></button>", "x".repeat(129))),
        None
    );
}

#[test]
fn image_hints_drop_queries_origins_and_nonfilename_schemes() {
    for (source, expected) in [
        ("https://example.test/p/a%20b.png?token=secret#x", "a b.png"),
        ("//example.test/a.svg", "a.svg"),
        ("../img/cart.svg#x", "cart.svg"),
        ("file:///tmp/icon.png", "icon.png"),
        ("https://example.test", ""),
        ("https://example.test/", ""),
        ("data:image/png;base64,abc", ""),
        ("blob:https://example.test/id", ""),
        ("javascript:alert(1)", ""),
        ("", ""),
    ] {
        assert_eq!(image_filename(source), expected, "{source}");
    }
}

#[test]
fn output_bounds_preserve_utf8_and_clean_whitespace() {
    assert_eq!(prefix("a😀b", 2), "a😀");
    assert_eq!(clean(" \n a\t  b \r"), "a b");
    assert_eq!(clean(&"x".repeat(1000)).chars().count(), 96);
    let signals = Signals {
        data_icon: "😀".repeat(512),
        image: format!("/{}.png", "😀".repeat(512)),
        test_id: "good".into(),
        context: "😀".repeat(512),
        ..Default::default()
    };
    let derived = derive(&signals).unwrap();
    assert!(derived.len() <= MAX_HINT_BYTES);
    assert!(derived.is_char_boundary(derived.len()));
    assert!(derived.starts_with("icon:"));
    let ascii = derive(&Signals {
        data_icon: "x".repeat(96),
        image: format!("/{}", "y".repeat(96)),
        test_id: "z".repeat(96),
        context: "c".repeat(96),
        ..Default::default()
    })
    .unwrap();
    assert!(ascii.len() < MAX_HINT_BYTES);
    let html = format!("<button data-icon='{}'></button>", "x".repeat(600));
    assert_eq!(hint(&html).unwrap(), format!("icon:{}", "x".repeat(96)));
}

#[test]
fn class_scans_and_context_text_are_bounded_without_foreign_nodes() {
    let classes = (0..20)
        .map(|n| format!("<i class='other-{n}'></i>"))
        .collect::<String>();
    assert_eq!(
        hint(&format!(
            "<button>{classes}<i class='fa-heart'></i></button>"
        )),
        None
    );
    let html = format!(
        "<button><i class='{}'></i><i class='fa-heart'></i></button>",
        "x".repeat(600)
    );
    assert_eq!(hint(&html), None);
    assert_eq!(
        hint("<div data-icon='foreign'></div><button></button>"),
        None
    );
    let tree = Tree::parse("<button data-icon='own'><span data-icon='child'></span></button>");
    let node = tree.query_selector("button").unwrap();
    assert_eq!(data_icon(&tree, node), "own");
    assert_eq!(sprite(&tree, node), "");
    assert_eq!(Collector::new(&tree).context(node), "");
    let scoped = Tree::parse("<article>Shared<button></button><button></button></article>");
    let mut collector = Collector::new(&scoped);
    for &button in scoped.query_selector_all("button").iter() {
        assert_eq!(collector.context(button), "Shared");
    }
    assert_eq!(collector.contexts.len(), 1);
    assert_eq!(attribute(&tree, node, "missing"), "");
    assert_eq!(descendant_attribute(&tree, node, "img", "src"), "");
    let context_html = format!("<article>{}<button></button></article>", "a".repeat(600));
    assert_eq!(
        hint(&context_html).unwrap(),
        format!("in:{}", "a".repeat(96))
    );
}

#[test]
fn only_returned_ambiguous_names_keep_hint_metadata() {
    let mut entries = vec![
        entry("empty", "", Some("icon:cart")),
        entry("first", "Save", Some("id:first")),
        entry("last", "Save", Some("id:last")),
        entry("unique", "Cancel", Some("id:unique")),
        entry("no-signal", "", None),
    ];
    select(&mut entries);
    assert_eq!(entries[0].control.hint.as_deref(), Some("icon:cart"));
    assert_eq!(entries[1].control.hint.as_deref(), Some("id:first"));
    assert_eq!(entries[2].control.hint.as_deref(), Some("id:last"));
    assert_eq!(entries[3].control.hint, None);
    assert_eq!(entries[4].control.hint, None);
    select(&mut []);
    let mut one = vec![entry("one", "Save", Some("id:one"))];
    select(&mut one);
    assert_eq!(one[0].control.name, "Save");
    assert_eq!(one[0].control.hint, None);
}

#[test]
fn native_signal_records_keep_their_own_keys_and_reject_bad_shapes() {
    let make = |key, name, icon| json!({"key":key,"role":"button","name":name,"value":null,"checked":null,"disabled":false,"form":null,"_hint_signals":{"data_icon":icon}});
    let records = from_live(json!([make("27", "", "cart"), make("9", "Save", "edit")])).unwrap();
    assert_eq!(records[0].key, "27");
    assert_eq!(records[0].hint.as_deref(), Some("icon:cart"));
    assert_eq!(records[1].key, "9");
    assert_eq!(records[1].name, "Save");
    assert_eq!(records[1].hint.as_deref(), Some("icon:edit"));
    let records=from_live(json!([{"key":"one","role":"button","name":"","value":null,"checked":null,"disabled":false,"form":null}])).unwrap();
    assert_eq!(records[0].hint, None);
    assert!(from_live(json!({})).is_err());
    assert!(from_live(json!([{"key":3}])).is_err());
    assert!(from_live(json!([{"key":"one","role":"button","name":"","value":null,"checked":null,"disabled":false,"form":null,"_hint_signals":{"id":4}}])).is_err());
}

#[test]
fn snapshot_selection_preserves_names_refs_and_budget() {
    let scope = Scope {
        target: "page-hints".into(),
        frame: None,
        document_generation: 1,
    };
    let mut store = SnapshotStore::default();
    let controls = vec![
        control("one", "Save", Some("id:one")),
        control("two", "Save", Some("id:two")),
    ];
    let snapshot = store
        .capture(
            scope.clone(),
            "https://example.test/",
            "",
            &controls,
            Options::default(),
        )
        .unwrap();
    assert_eq!(snapshot.controls[0].control.hint.as_deref(), Some("id:one"));
    let mut current = controls.clone();
    current[0].hint = Some("icon:changed".into());
    assert_eq!(
        store
            .resolve(&snapshot.controls[0].reference, &scope, &current)
            .unwrap(),
        "one"
    );
    let single = store
        .capture(
            scope,
            "https://example.test/",
            "",
            &controls,
            Options {
                max_controls: 1,
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(single.controls[0].control.name, "Save");
    assert_eq!(single.controls[0].control.hint, None);
    assert!(single.truncated);
    assert!(serde_json::to_string(&single).unwrap().len() <= 32768);
}

async fn call(
    session: &mut crate::Session,
    name: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    crate::call_tool(session, name, &args).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_live_and_static_snapshots_have_scoped_hints_without_name_changes() {
    let html="<style>button{width:50px;height:20px}</style><ul><li>First<button data-icon=cart data-testid=add></button></li><li>Second<button aria-label=Save id=save-a></button><button aria-label=Save id=save-b></button><button aria-label=Cancel id=cancel></button></li></ul>";
    let mut static_session = crate::Session::new();
    static_session.load("https://example.test/", html);
    let static_snapshot = call(
        &mut static_session,
        "snapshot",
        json!({"view":"interactive"}),
    )
    .await;
    let mut live = crate::Session::new();
    call(
        &mut live,
        "create_page",
        json!({"url":"https://example.test/","html":html}),
    )
    .await;
    let snapshot = call(&mut live, "snapshot", json!({"view":"interactive"})).await;
    for index in 0..4 {
        assert_eq!(
            snapshot["controls"][index]["name"],
            static_snapshot["controls"][index]["name"]
        );
        assert_eq!(
            snapshot["controls"][index]["hint"],
            static_snapshot["controls"][index]["hint"]
        );
    }
    assert_eq!(
        snapshot["controls"][0]["hint"],
        "icon:cart; data-testid:add; in:First"
    );
    assert_eq!(snapshot["controls"][1]["name"], "Save");
    assert!(snapshot["controls"][3].get("hint").is_none());
    let reference = snapshot["controls"][0]["ref"].clone();
    call(&mut live,"evaluate",json!({"script":"document.querySelector('[data-testid=add]').setAttribute('data-icon','trash')"})).await;
    call(&mut live, "click", json!({"ref":reference})).await;
    let changed = call(&mut live, "snapshot", json!({"view":"interactive"})).await;
    assert!(changed["controls"][0]["hint"]
        .as_str()
        .unwrap()
        .starts_with("icon:trash;"));
    call(&mut live, "close_session", json!({})).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn real_frame_hints_remain_in_the_addressed_realm_and_survive_guest_overrides() {
    let mut session = crate::Session::new();
    let opened=call(&mut session,"create_page",json!({"url":"https://example.test/","html":"<button style='width:40px;height:20px'><i class='fa-fw fa-heart'></i></button><iframe srcdoc=\"<button data-icon=child style='width:40px;height:20px'></button>\"></iframe>"})).await;
    let child = opened["targets"][0]["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|frame| frame["main"] == false)
        .unwrap()["id"]
        .clone();
    let snapshot = call(
        &mut session,
        "snapshot",
        json!({"view":"interactive","frame":child}),
    )
    .await;
    assert_eq!(snapshot["scope"]["frame"], child);
    assert_eq!(snapshot["controls"][0]["hint"], "icon:child");
    let root = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    assert_eq!(root["controls"][0]["hint"], "icon:fa-heart");
    call(&mut session,"evaluate",json!({"script":"Element.prototype.getAttribute=Element.prototype.querySelector=Element.prototype.querySelectorAll=()=>{throw Error('guest override')};Object.defineProperty(Node.prototype,'parentNode',{get(){throw Error('guest parent')}});Object.defineProperty(NodeList.prototype,'length',{configurable:true,get(){throw Error('guest list length')}});NodeList.prototype.item=()=>{throw Error('guest list item')};0;"})).await;
    let protected = call(&mut session, "snapshot", json!({"view":"interactive"})).await;
    assert_eq!(protected["controls"][0]["hint"], "icon:fa-heart");
    assert_eq!(protected["controls"][0]["name"], "");
    call(&mut session, "close_session", json!({})).await;
}

#[test]
fn icon_hints_skip_font_awesome_style_utilities_before_the_real_glyph() {
    for utility in [
        "fa-solid",
        "fa-regular",
        "fa-brands",
        "fa-light",
        "fa-duotone",
        "fa-fw",
        "fa-spin",
        "fa-pulse",
        "fa-border",
        "fa-pull-left",
        "fa-pull-right",
        "fa-xs",
        "fa-sm",
        "fa-lg",
        "fa-xl",
        "fa-2xl",
        "fa-rotate-90",
        "fa-rotate-180",
        "fa-rotate-270",
        "fa-flip-horizontal",
        "fa-flip-vertical",
        "fa-flip-both",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain((1..=10).map(|size| format!("fa-{size}x")))
    {
        assert_eq!(
            hint(&format!(
                "<button><i class='{utility} fa-heart'></i></button>"
            ))
            .as_deref(),
            Some("icon:fa-heart"),
            "{utility}"
        );
        assert_eq!(
            hint(&format!("<button class='{utility}'></button>")),
            None,
            "{utility}"
        );
    }
    for glyph in [
        "fa-heart",
        "bi-heart",
        "icon-cart",
        "lucide-trash",
        "ti-edit",
        "mdi-close",
        "fa-11x",
        "fa-256x",
        "fa-foox",
    ] {
        assert_eq!(
            icon(&Signals {
                classes: glyph.into(),
                ..Default::default()
            }),
            glyph
        );
    }
}
