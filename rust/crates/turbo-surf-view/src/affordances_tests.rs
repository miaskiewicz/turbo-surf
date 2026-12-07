//! Branch-exhaustive tests for the affordance taxonomy (#560). All pure over a
//! parsed tree plus hand-built listener/geometry enrichment.
use super::*;

const BASE: &str = "https://x.test/";

fn lis(event: &str, source: ListenerSource) -> Listener {
    Listener {
        event_type: event.into(),
        capture: false,
        passive: false,
        once: false,
        source,
    }
}

fn opts(view: View) -> ScanOptions {
    ScanOptions {
        view,
        include_handlers: false,
        include_geometry: false,
        max_items: 1000,
        max_bytes: 0,
    }
}

fn handle(tree: &Tree, selector: &str) -> Handle {
    tree.query_selector(selector).expect("selector matches")
}

fn els(tree: &Tree) -> Vec<Interactive> {
    interactive_elements(tree, BASE, true)
}

#[test]
fn view_parse_covers_every_value() {
    assert_eq!(View::parse(Some("forms")), View::Forms);
    assert_eq!(View::parse(Some("controls")), View::Controls);
    assert_eq!(View::parse(Some("widgets")), View::Widgets);
    assert_eq!(View::parse(Some("links")), View::Links);
    assert_eq!(View::parse(Some("other")), View::All);
    assert_eq!(View::parse(None), View::All);
}

#[test]
fn in_view_matrix() {
    assert!(Category::Link.in_view(View::All));
    assert!(Category::Link.in_view(View::Links));
    assert!(!Category::Button.in_view(View::Links));
    assert!(Category::AriaWidget.in_view(View::Widgets));
    assert!(!Category::Button.in_view(View::Widgets));
    assert!(Category::FormControl.in_view(View::Forms));
    assert!(Category::Submission.in_view(View::Forms));
    assert!(!Category::Button.in_view(View::Forms));
    assert!(Category::Button.in_view(View::Controls));
    assert!(!Category::Link.in_view(View::Controls));
}

#[test]
fn widget_role_detection() {
    assert!(is_widget_role("tab"));
    assert!(is_widget_role("switch"));
    assert!(!is_widget_role("button"));
}

#[test]
fn submit_detection_covers_tags() {
    let tree = Tree::parse(
        "<form>\
         <input type='submit'><input type='image'><input type='text'>\
         <button type='submit'>a</button><button type='button'>b</button><button>c</button>\
         </form><button>loose</button>",
    );
    let items = els(&tree);
    assert!(is_submit(&tree, &items[0])); // input submit
    assert!(is_submit(&tree, &items[1])); // input image
    assert!(!is_submit(&tree, &items[2])); // input text
    assert!(is_submit(&tree, &items[3])); // button submit
    assert!(!is_submit(&tree, &items[4])); // button type=button
    assert!(is_submit(&tree, &items[5])); // button default inside form
    assert!(!is_submit(&tree, &items[6])); // loose button, no form
                                           // non input/button
    let anchor = Tree::parse("<a href='/x'>a</a>");
    assert!(!is_submit(&anchor, &els(&anchor)[0]));
}

#[test]
fn form_control_detection() {
    let tree = Tree::parse(
        "<select></select><textarea></textarea><input type='text'><input type='submit'>\
         <div role='checkbox' tabindex='0'>x</div><div role='tab' tabindex='0'>t</div>",
    );
    let items = els(&tree);
    assert!(is_form_control(&items[0])); // select
    assert!(is_form_control(&items[1])); // textarea
    assert!(is_form_control(&items[2])); // input text
    assert!(!is_form_control(&items[3])); // input submit
    assert!(is_form_control(&items[4])); // role=checkbox
    assert!(!is_form_control(&items[5])); // role=tab (widget)
}

#[test]
fn checkable_and_load_more() {
    assert!(is_checkable("checkbox"));
    assert!(is_checkable("radio"));
    assert!(is_checkable("switch"));
    assert!(!is_checkable("button"));
    assert!(is_load_more("Load More posts"));
    assert!(!is_load_more("Submit"));
}

#[test]
fn category_each_branch() {
    let tree = Tree::parse(
        "<button>Show more</button>\
         <div role='tab' tabindex='0'>t</div>\
         <a href='/p'>link</a>\
         <form><input type='submit'></form>\
         <input type='text'>\
         <select></select>\
         <button type='button'>plain</button>",
    );
    let items = els(&tree);
    assert_eq!(category(&tree, &items[0]), Category::LoadMore);
    assert_eq!(category(&tree, &items[1]), Category::AriaWidget);
    assert_eq!(category(&tree, &items[2]), Category::Link);
    assert_eq!(category(&tree, &items[3]), Category::Submission);
    assert_eq!(category(&tree, &items[4]), Category::FormControl);
    // A native <select> is a combobox by role but classifies as a form control.
    assert_eq!(category(&tree, &items[5]), Category::FormControl);
    assert_eq!(category(&tree, &items[6]), Category::Button);
}

#[test]
fn invoke_verbs() {
    let tree = Tree::parse(
        "<a href='/p'>l</a>\
         <form><input type='submit'></form>\
         <button>Load more</button>\
         <select></select><textarea></textarea>\
         <input type='checkbox'><input type='text'>\
         <div role='radio' tabindex='0'>r</div>\
         <div role='menuitem' aria-expanded='false' tabindex='0'>m</div>\
         <div role='switch' tabindex='0'>s</div>\
         <div role='tab' tabindex='0'>t</div>\
         <button type='button'>b</button>",
    );
    let items = els(&tree);
    assert_eq!(invoke(&tree, &items[0], Category::Link), "navigate");
    assert_eq!(invoke(&tree, &items[1], Category::Submission), "submit");
    assert_eq!(invoke(&tree, &items[2], Category::LoadMore), "click");
    assert_eq!(invoke(&tree, &items[3], Category::FormControl), "select");
    assert_eq!(invoke(&tree, &items[4], Category::FormControl), "fill");
    assert_eq!(invoke(&tree, &items[5], Category::FormControl), "check");
    assert_eq!(invoke(&tree, &items[6], Category::FormControl), "fill");
    assert_eq!(invoke(&tree, &items[7], Category::FormControl), "check"); // role=radio div
    assert_eq!(invoke(&tree, &items[8], Category::AriaWidget), "expand");
    assert_eq!(invoke(&tree, &items[9], Category::AriaWidget), "check");
    assert_eq!(invoke(&tree, &items[10], Category::AriaWidget), "click");
    assert_eq!(invoke(&tree, &items[11], Category::Button), "click");
    // non-checkable form control div falls to fill
    let div = Tree::parse("<div contenteditable tabindex='0'>x</div>");
    let only = els(&div);
    assert_eq!(invoke(&div, &only[0], Category::FormControl), "fill");
}

#[test]
fn refs_unique_id_vs_positional() {
    let tree = Tree::parse(
        "<div><button id='go'>a</button><button id='dup'>b</button><span></span><button id='dup'>c</button></div>",
    );
    let ids = id_counts(&tree);
    assert_eq!(element_ref(&tree, handle(&tree, "#go"), &ids), "id:go");
    // duplicate id → positional; element with no id → positional
    let dup = tree.query_selector_all("#dup");
    let positional_ref = element_ref(&tree, dup.iter().next().copied().unwrap(), &ids);
    assert!(positional_ref.contains("nth-child"));
}

#[test]
fn owning_form_variants() {
    let attached = Tree::parse("<form id='f'></form><input form='f'><input form='missing'><p id='np'></p><input form='np'>");
    assert!(owning_form(&attached, handle(&attached, "input[form='f']")).is_some());
    assert!(owning_form(&attached, handle(&attached, "input[form='missing']")).is_none());
    assert!(owning_form(&attached, handle(&attached, "input[form='np']")).is_none());
    let nested = Tree::parse("<form><div><input></div></form><input id='loose'>");
    assert!(owning_form(&nested, handle(&nested, "form input")).is_some());
    assert!(owning_form(&nested, handle(&nested, "#loose")).is_none());
}

#[test]
fn own_and_delegated_activation() {
    assert!(own_activation(&[lis("click", ListenerSource::AddEventListener)]).is_some());
    assert!(own_activation(&[lis("scroll", ListenerSource::AddEventListener)]).is_none());
    let tree = Tree::parse("<ul id='list'><li><button id='leaf'>x</button></li></ul>");
    let ids = id_counts(&tree);
    let mut map: ListenerMap = HashMap::new();
    map.insert(
        handle(&tree, "#list"),
        vec![lis("click", ListenerSource::AddEventListener)],
    );
    let delegated = delegated_activation(&tree, handle(&tree, "#leaf"), &map, &ids).unwrap();
    assert_eq!(delegated["ancestor_ref"], json!("id:list"));
    assert_eq!(delegated["event_type"], json!("click"));
    // no ancestor listener
    let empty: ListenerMap = HashMap::new();
    assert!(delegated_activation(&tree, handle(&tree, "#leaf"), &empty, &ids).is_none());
}

#[test]
fn native_effect_cases() {
    let tree = Tree::parse("<a href='/p'>l</a><a tabindex='0'>noref</a>");
    let items = els(&tree);
    assert_eq!(
        native_effect(&items[0], Category::Link),
        Some("native navigation")
    );
    assert_eq!(native_effect(&items[1], Category::Link), None);
    let form = Tree::parse("<form><input type='submit'><input type='text'></form>");
    let fitems = els(&form);
    assert_eq!(
        native_effect(&fitems[0], Category::Submission),
        Some("native form submission")
    );
    assert_eq!(
        native_effect(&fitems[1], Category::FormControl),
        Some("native form control")
    );
    assert_eq!(native_effect(&fitems[0], Category::Button), None);
}

#[test]
fn effect_classification_all_paths() {
    let tree = Tree::parse(
        "<a href='/p'>nav</a>\
         <button id='real'>r</button>\
         <ul id='list'><li><button id='leaf'>x</button></li></ul>\
         <button onclick='x()'>attr</button>\
         <button id='bare'>b</button>",
    );
    let ids = id_counts(&tree);
    let items = els(&tree);
    // native nav
    assert_eq!(
        effect(&tree, &items[0], Category::Link, None, &ids).tag,
        "exact"
    );
    // own listener (property source → reason mentions property)
    let mut map: ListenerMap = HashMap::new();
    map.insert(
        handle(&tree, "#real"),
        vec![lis("click", ListenerSource::Property)],
    );
    map.insert(
        handle(&tree, "#list"),
        vec![lis("click", ListenerSource::AddEventListener)],
    );
    let real = items
        .iter()
        .find(|e| tree.get_attribute(e.node, "id") == Some("real"))
        .unwrap();
    let own = effect(&tree, real, Category::Button, Some(&map), &ids);
    assert_eq!(own.tag, "exact");
    assert!(own.reason.contains("property"));
    // delegated
    let leaf = items
        .iter()
        .find(|e| tree.get_attribute(e.node, "id") == Some("leaf"))
        .unwrap();
    let delegated = effect(&tree, leaf, Category::Button, Some(&map), &ids);
    assert_eq!(delegated.tag, "exact");
    assert!(delegated.delegated.is_some());
    assert!(delegated.reason.contains("delegated"));
    // onclick heuristic (listeners present but none for this node)
    let attr = items
        .iter()
        .find(|e| tree.get_attribute(e.node, "onclick").is_some())
        .unwrap();
    let heur = effect(&tree, attr, Category::Button, Some(&map), &ids);
    assert_eq!(heur.tag, "heuristic");
    assert!(heur.reason.contains("onclick"));
    // no handler
    let bare = items
        .iter()
        .find(|e| tree.get_attribute(e.node, "id") == Some("bare"))
        .unwrap();
    assert_eq!(
        effect(&tree, bare, Category::Button, Some(&map), &ids).tag,
        "heuristic"
    );
    // static tier (listeners None) with onclick → heuristic
    assert_eq!(
        effect(&tree, attr, Category::Button, None, &ids).reason,
        "onclick attribute (no live listener)"
    );
}

#[test]
fn listener_list_aggregates_and_sorts() {
    let tree = Tree::parse("<button id='b'>x</button>");
    let node = handle(&tree, "#b");
    let mut map: ListenerMap = HashMap::new();
    map.insert(
        node,
        vec![
            Listener {
                event_type: "click".into(),
                capture: true,
                passive: false,
                once: false,
                source: ListenerSource::AddEventListener,
            },
            lis("click", ListenerSource::AddEventListener),
            lis("blur", ListenerSource::AddEventListener),
        ],
    );
    let list = listener_list(Some(&map), node);
    assert_eq!(list[0]["event_type"], json!("blur"));
    assert_eq!(list[1]["event_type"], json!("click"));
    assert_eq!(list[1]["count"], json!(2));
    assert_eq!(list[1]["capture"], json!(true));
    // a node that carries no listeners in the map, and the static-tier null
    let other = Tree::parse("<button id='b'>x</button><a id='a' href='/'>a</a>");
    let mut other_map: ListenerMap = HashMap::new();
    other_map.insert(
        handle(&other, "#b"),
        vec![lis("click", ListenerSource::AddEventListener)],
    );
    assert_eq!(
        listener_list(Some(&other_map), handle(&other, "#a")),
        json!([])
    );
    assert_eq!(listener_list(None, node), Value::Null);
}

#[test]
fn geometry_value_cases() {
    let tree = Tree::parse("<button id='b'>x</button><a id='a' href='/'>a</a>");
    let node = handle(&tree, "#b");
    let mut map: GeometryMap = HashMap::new();
    map.insert(
        node,
        Geometry {
            x: 1.0,
            y: 2.0,
            width: 3.0,
            height: 4.0,
            visible: true,
            occluded: Some(false),
        },
    );
    let value = geometry_value(Some(&map), node);
    assert_eq!(value["rect"]["width"], json!(3.0));
    assert_eq!(value["occluded"], json!(false));
    assert_eq!(geometry_value(Some(&map), handle(&tree, "#a")), Value::Null);
    assert_eq!(geometry_value(None, node), Value::Null);
}

#[test]
fn link_kind_and_prefix() {
    assert_eq!(link_kind(None), "none");
    assert_eq!(link_kind(Some("#top")), "anchor");
    assert_eq!(link_kind(Some("MAILTO:a@b.test")), "mailto");
    assert_eq!(link_kind(Some("tel:123")), "tel");
    assert_eq!(link_kind(Some("https://o.test/")), "navigation");
    assert!(!starts_ci("no", "mailto:"));
}

#[test]
fn constraints_options_validity_aria() {
    let tree = Tree::parse(
        "<input id='i' required minlength='2' pattern='x'>\
         <select id='s' required><option value='a'>A</option><option selected>B text</option></select>\
         <textarea id='t' required></textarea>\
         <input id='c' type='checkbox' required>\
         <div id='w' role='tab' aria-expanded='true' aria-controls='p'>w</div>\
         <button id='plain'>p</button>",
    );
    assert_eq!(
        constraints(&tree, handle(&tree, "#i"))["minlength"],
        json!("2")
    );
    assert_eq!(constraints(&tree, handle(&tree, "#plain")), json!({}));
    let options = options_of(&tree, handle(&tree, "#s"));
    assert_eq!(options[0]["value"], json!("a"));
    assert_eq!(options[1]["value"], json!("B text")); // no value attr → text
    assert_eq!(options[1]["selected"], json!(true));
    let items = els(&tree);
    let find = |id: &str| {
        items
            .iter()
            .find(|e| tree.get_attribute(e.node, "id") == Some(id))
            .unwrap()
    };
    assert_eq!(validity(&tree, find("i"))["value_missing"], json!(true)); // input empty required
    assert_eq!(validity(&tree, find("t"))["value_missing"], json!(true)); // textarea empty required
    assert_eq!(validity(&tree, find("c"))["value_missing"], json!(true)); // checkbox unchecked required
    assert_eq!(validity(&tree, find("s"))["value_missing"], json!(false)); // select has a selected option
    let aria = aria_state(&tree, handle(&tree, "#w"));
    assert_eq!(aria["expanded"], json!("true"));
    assert_eq!(aria["controls"], json!("p"));
    assert_eq!(aria_state(&tree, handle(&tree, "#plain")), json!({}));
}

#[test]
fn validity_filled_values() {
    let tree =
        Tree::parse("<input id='i' required value='set'><textarea id='t' required>x</textarea>");
    let items = els(&tree);
    let find = |id: &str| {
        items
            .iter()
            .find(|e| tree.get_attribute(e.node, "id") == Some(id))
            .unwrap()
    };
    assert_eq!(validity(&tree, find("i"))["value_missing"], json!(false));
    assert_eq!(validity(&tree, find("t"))["value_missing"], json!(false));
}

#[test]
fn overlay_hint_and_consent() {
    let tree = Tree::parse(
        "<div id='modal' role='dialog' aria-modal='true'>m</div>\
         <div id='alert' role='alertdialog'>a</div>\
         <div id='cookie-banner' class='x'>c</div>\
         <div id='plain'>p</div>",
    );
    assert_eq!(
        overlay_hint(&tree, handle(&tree, "#modal")),
        Some("aria-modal")
    );
    assert_eq!(
        overlay_hint(&tree, handle(&tree, "#alert")),
        Some("role=alertdialog")
    );
    assert_eq!(overlay_hint(&tree, handle(&tree, "#plain")), None);
    let dialog_only = Tree::parse("<div role='dialog'>d</div>");
    assert_eq!(
        overlay_hint(&dialog_only, handle(&dialog_only, "div")),
        Some("role=dialog")
    );
    assert!(consent_hint(&tree, handle(&tree, "#cookie-banner")));
    assert!(!consent_hint(&tree, handle(&tree, "#plain")));
}

#[test]
fn overlays_collects_dialogs_and_consent_dedup() {
    let tree = Tree::parse(
        "<div id='m' role='dialog'>m</div>\
         <div class='cookie-consent'>c</div>\
         <div id='plain'>skip</div>",
    );
    let context = Context {
        tree: &tree,
        opts: opts(View::All),
        listeners: None,
        geometry: None,
        ids: id_counts(&tree),
    };
    let list = overlays(&context);
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|o| o["kind"] == json!("dialog")));
    assert!(list.iter().any(|o| o["kind"] == json!("consent")));
}

#[test]
fn scan_groups_and_overlays_and_summary() {
    let tree = Tree::parse(
        "<a href='/p'>link</a>\
         <form><input type='text' required><input type='submit'></form>\
         <button onclick='x()'>attr</button>\
         <div role='tab' tabindex='0'>t</div>\
         <div role='dialog' aria-modal='true'>m</div>",
    );
    let report = scan_affordances(&tree, BASE, opts(View::All), None, None);
    assert_eq!(report["view"], json!("all"));
    assert!(report["groups"]["links"].as_array().unwrap().len() == 1);
    assert_eq!(
        report["groups"]["form_controls"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        report["groups"]["form_controls"][0]["controls"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        report["groups"]["submission_points"]
            .as_array()
            .unwrap()
            .len()
            == 1
    );
    assert!(report["groups"]["buttons"].as_array().unwrap().len() == 1);
    assert!(report["groups"]["aria_widgets"].as_array().unwrap().len() == 1);
    assert_eq!(report["overlays"].as_array().unwrap().len(), 1);
    // link + submit + form-control exact; onclick button heuristic
    assert_eq!(report["effect_summary"]["exact"], json!(3));
    assert_eq!(report["effect_summary"]["heuristic"], json!(2)); // onclick button + bare tab
    assert_eq!(report["total"], json!(5));
    assert_eq!(report["truncated"], json!(false));
}

#[test]
fn form_controls_grouped_by_owning_form() {
    let tree = Tree::parse(
        "<form id='f1' action='/x' method='get'><input id='a' name='a' required><button type='submit'>Go</button></form>\
         <form id='f2'><input id='c' name='c'></form>\
         <input id='orphan' name='o'>",
    );
    let report = scan_affordances(&tree, BASE, opts(View::All), None, None);
    let forms = report["groups"]["form_controls"].as_array().unwrap();
    assert_eq!(forms.len(), 3);
    let f1 = forms
        .iter()
        .find(|group| group["form"]["ref"] == json!("id:f1"))
        .unwrap();
    assert_eq!(f1["form"]["action"], json!("/x"));
    assert_eq!(f1["form"]["method"], json!("get"));
    assert_eq!(f1["controls"].as_array().unwrap().len(), 1);
    assert!(forms.iter().any(|group| group["form"] == Value::Null)); // orphan input
    assert_eq!(
        report["groups"]["submission_points"][0]["form"],
        json!("id:f1")
    );
}

#[test]
fn scan_links_view_skips_overlays() {
    let tree = Tree::parse("<a href='/p'>l</a><button>b</button><div role='dialog'>m</div>");
    let report = scan_affordances(&tree, BASE, opts(View::Links), None, None);
    assert_eq!(report["groups"]["links"].as_array().unwrap().len(), 1);
    assert!(report["groups"].get("buttons").is_none());
    assert_eq!(report["overlays"].as_array().unwrap().len(), 0);
    assert_eq!(report["view"], json!("links"));
}

#[test]
fn scan_truncates_by_max_items() {
    let tree = Tree::parse("<button>a</button><button>b</button><button>c</button>");
    let mut options = opts(View::All);
    options.max_items = 2;
    let report = scan_affordances(&tree, BASE, options, None, None);
    assert_eq!(report["total"], json!(3));
    assert_eq!(report["returned"], json!(2));
    assert_eq!(report["truncated"], json!(true));
}

#[test]
fn scan_includes_handlers_and_geometry() {
    let tree = Tree::parse("<button id='b'>x</button>");
    let node = handle(&tree, "#b");
    let mut listeners: ListenerMap = HashMap::new();
    listeners.insert(node, vec![lis("click", ListenerSource::AddEventListener)]);
    let mut geometry: GeometryMap = HashMap::new();
    geometry.insert(
        node,
        Geometry {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 5.0,
            visible: true,
            occluded: Some(false),
        },
    );
    let mut options = opts(View::All);
    options.include_handlers = true;
    options.include_geometry = true;
    let report = scan_affordances(&tree, BASE, options, Some(&listeners), Some(&geometry));
    let button = &report["groups"]["buttons"][0];
    assert_eq!(button["effect"], json!("exact"));
    assert_eq!(button["listeners"][0]["event_type"], json!("click"));
    assert_eq!(button["geometry"]["rect"]["width"], json!(10.0));
    assert_eq!(button["enabled"], json!(true));
}

#[test]
fn entry_delegated_and_link_fields() {
    let tree = Tree::parse("<ul id='list'><li><a id='leaf' href='#frag'>x</a></li></ul>");
    let node = handle(&tree, "#leaf");
    let mut listeners: ListenerMap = HashMap::new();
    listeners.insert(
        handle(&tree, "#list"),
        vec![lis("click", ListenerSource::AddEventListener)],
    );
    let report = scan_affordances(&tree, BASE, opts(View::All), Some(&listeners), None);
    let link = &report["groups"]["links"][0];
    assert_eq!(link["link_kind"], json!("anchor"));
    assert_eq!(link["href"], json!("https://x.test/#frag"));
    // native nav wins over delegated — exact, no delegated attribution needed
    assert_eq!(link["effect"], json!("exact"));
    let _ = node;
}

#[test]
fn byte_budget_trims_entries() {
    let tree = Tree::parse("<a href='/1'>one</a><button>two</button><button>three</button>");
    let mut options = opts(View::All);
    let full = scan_affordances(&tree, BASE, options, None, None)
        .to_string()
        .len();
    options.max_bytes = full - 1;
    let report = scan_affordances(&tree, BASE, options, None, None);
    assert_eq!(report["truncated"], json!(true));
    assert!(report.to_string().len() < full);
    assert!(report["returned"].as_u64().unwrap() < 3);
}

#[test]
fn byte_budget_zero_and_fits_are_noops() {
    let tree = Tree::parse("<button>a</button>");
    let zero = scan_affordances(&tree, BASE, opts(View::All), None, None);
    assert_eq!(zero["returned"], json!(1));
    let mut options = opts(View::All);
    options.max_bytes = 100_000;
    let fits = scan_affordances(&tree, BASE, options, None, None);
    assert_eq!(fits["returned"], json!(1));
}

#[test]
fn byte_budget_cannot_shrink_below_shell() {
    let tree = Tree::parse("<button>a</button><button>b</button>");
    let mut options = opts(View::All);
    options.max_bytes = 1; // impossible → drains groups, still returns the shell
    let report = scan_affordances(&tree, BASE, options, None, None);
    assert_eq!(report["returned"], json!(0));
    assert_eq!(report["groups"]["buttons"].as_array().unwrap().len(), 0);
}

#[test]
fn view_name_all_variants() {
    assert_eq!(view_name(View::All), "all");
    assert_eq!(view_name(View::Forms), "forms");
    assert_eq!(view_name(View::Controls), "controls");
    assert_eq!(view_name(View::Widgets), "widgets");
    assert_eq!(view_name(View::Links), "links");
}

#[test]
fn element_handlers_tiers() {
    let tree = Tree::parse("<button id='b'>x</button>");
    let node = handle(&tree, "#b");
    let mut listeners: ListenerMap = HashMap::new();
    listeners.insert(node, vec![lis("click", ListenerSource::Property)]);
    let live = element_handlers(&tree, node, Some(&listeners));
    assert_eq!(live["ref"], json!("id:b"));
    assert_eq!(live["listeners"][0]["source"], json!("property"));
    let static_tier = element_handlers(&tree, node, None);
    assert_eq!(static_tier["listeners"], Value::Null);
}

#[test]
fn category_keys_cover_every_variant() {
    assert_eq!(Category::FormControl.key(), "form_controls");
    assert_eq!(Category::Submission.key(), "submission_points");
    assert_eq!(Category::Link.key(), "links");
    assert_eq!(Category::Button.key(), "buttons");
    assert_eq!(Category::AriaWidget.key(), "aria_widgets");
    assert_eq!(Category::LoadMore.key(), "load_more");
}

#[test]
fn entry_select_checkbox_and_delegated_in_report() {
    let tree = Tree::parse(
        "<form id='f'><select id='s'><option value='x' selected>X</option></select>\
         <input id='c' type='checkbox'></form>\
         <ul id='menu'><li><button id='leaf'>Leaf</button></li></ul>\
         <button id='more2'>Load more</button>",
    );
    let mut listeners: ListenerMap = HashMap::new();
    listeners.insert(
        handle(&tree, "#menu"),
        vec![lis("click", ListenerSource::AddEventListener)],
    );
    let report = scan_affordances(&tree, BASE, opts(View::All), Some(&listeners), None);
    // Two controls under one form exercises the append branch + select/checkbox fields.
    let controls = report["groups"]["form_controls"][0]["controls"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(controls.len(), 2);
    let select = controls.iter().find(|c| c["ref"] == json!("id:s")).unwrap();
    assert_eq!(select["options"].as_array().unwrap().len(), 1);
    assert_eq!(select["value"], json!(["x"]));
    let checkbox = controls.iter().find(|c| c["ref"] == json!("id:c")).unwrap();
    assert_eq!(checkbox["checked"], json!(false));
    // A delegated-ancestor button carries the attribution; load_more is grouped.
    let leaf = report["groups"]["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["ref"] == json!("id:leaf"))
        .unwrap();
    assert_eq!(leaf["delegated"]["ancestor_ref"], json!("id:menu"));
    assert_eq!(report["groups"]["load_more"].as_array().unwrap().len(), 1);
}

#[test]
fn source_as_str_both() {
    assert_eq!(
        ListenerSource::AddEventListener.as_str(),
        "addEventListener"
    );
    assert_eq!(ListenerSource::Property.as_str(), "property");
}
