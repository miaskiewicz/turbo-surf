//! Inputs and result contracts for the existing tools in retained mode.
use serde_json::{json, Value};

pub(super) fn extend(list: &mut [Value]) {
    for (names, properties, result) in contracts() {
        for tool in list
            .iter_mut()
            .filter(|tool| names.split('|').any(|name| tool["name"] == name))
        {
            tool["inputSchema"]["properties"]
                .as_object_mut()
                .expect("tool properties")
                .extend(properties.as_object().expect("contract properties").clone());
            let description = tool["description"].as_str().expect("tool description");
            tool["description"] = json!(format!("{description} Returns {result}"));
        }
    }
    for (names, constraints) in [
        ("set_cookie",json!({"required":["name"]})),
        ("set_extra_headers",json!({"required":["headers"]})),
        ("goto",json!({"required":["url"]})),
        ("eval_js|evaluate|inject_js",json!({"required":["script"]})),
        ("close_target|select_target",json!({"required":["id"]})),
        ("fill|fill_selector|select_option",json!({"required":["value"]})),
        ("click|click_selector|fill|fill_selector|check|uncheck|select_option",json!({"anyOf":[{"required":["selector"]},{"required":["ref"]},{"required":["handle"]}]})),
        ("fill_many",json!({"required":["values"]})),
        ("human_interact",json!({"anyOf":[{"required":["steps"]},{"required":["routine"]}]})),
        ("text_content|inner_html|input_value|is_checked|is_focused|is_enabled|is_visible|is_editable|is_empty|count|aria_role|accessible_name|accessible_description|query",json!({"required":["selector"]})),
        ("get_attribute",json!({"required":["selector","name"]})),
        ("get_by",json!({"anyOf":[{"required":["role"]},{"required":["text"]},{"required":["label"]}]})),
        ("find_text",json!({"required":["text"]})),
        ("extract",json!({"required":["schema"]})),
        ("snapshot_diff",json!({"required":["baseline","current"]})),
        ("snapshot_compare",json!({"required":["before","after"]})),
        ("set_viewport",json!({"required":["width","height"]})),
    ] {
        for tool in list.iter_mut().filter(|tool| names.split('|').any(|name| tool["name"]==name)) {
            tool["inputSchema"].as_object_mut().expect("tool schema").extend(constraints.as_object().expect("input constraints").clone());
        }
    }
}

fn contracts() -> Vec<(&'static str, Value, &'static str)> {
    vec![
        ("set_cookie", json!({"name":{"type":"string"},"value":{"type":"string"},"domain":{"type":"string"},"path":{"type":"string"},"expires":{"type":"number"}}), "{ok:true}; updates the actual retained context cookie jar without replacing its Pages."),
        ("set_extra_headers", json!({"headers":{"type":"object","additionalProperties":{"type":"string"}}}), "{ok:true}; updates future requests in this session and its retained native Pages."),
        ("close_target|select_target", json!({"id":{"type":"string","description":"Opaque Page ID from list_targets. The Page must still be live."}}), "the closed Page ID or selected Page snapshot; never closes an opener's surviving popups."),
        ("list_targets", json!({}), "{targets:[{id,url,closed,opener,frames:[{id,main,document_generation}],document_generation}]}. Frame IDs name physical native documents and retire on replacement."),
        ("goto", json!({"url":{"type":"string","description":"Navigation destination, resolved by the selected native Page."}}), "a retained document snapshot with target, frame, document_generation, url, html and targets; static mode keeps its legacy result."),
        ("reload|go_back|go_forward", json!({}), "the selected Page's committed document snapshot; accepted native history responses are not replayed."),
        ("eval_js|evaluate|inject_js|render", json!({"script":{"type":"string","maxLength":1048576,"description":"Authored JavaScript evaluated in the selected document. render permits omission for a snapshot."}}), "the JSON-serializable script result in retained mode (undefined becomes null); render without script returns a document snapshot. Errors and deadlines reject."),
        ("click|click_selector|fill|fill_selector|check|uncheck|select_option", json!({"selector":{"type":"string","description":"CSS selector in the addressed native document."},"ref":{"type":"string","description":"Opaque scoped interactive snapshot ref; rejected after replacement or control change."},"handle":{"type":"integer","minimum":1,"maximum":4294967295u64,"description":"Native retained control token. Prefer the public snapshot ref."}}), "the post-action live document snapshot. Native actionability and canceled input errors are reported; scripts are not replayed."),
        ("fill|fill_selector|select_option", json!({"value":{"type":"string"}}), "the post-action snapshot; fill uses live value and beforeinput cancellation, select_option matches value or label."),
        ("fill_many", json!({"values":{"type":"object","additionalProperties":{"type":"string"},"description":"Map of selectors to text values; at most 256 native steps."}}), "the post-action live snapshot."),
        ("submit", json!({"selector":{"type":"string","default":"form"}}), "the native post-action snapshot; original accepted POST response is retained exactly once."),
        ("human_interact", json!({"steps":{"type":"array","maxItems":256,"items":{"type":"object"},"description":"Native input sequence, e.g. {move:{selector}}, {click:selector}, {focus:selector}, {type:text}, {press:key}, {blur:true}, {wait:milliseconds}."},"routine":{"type":"string"},"params":{"type":"object"}}), "the post-action snapshot after bounded native input. Retained mode uses the shared Page input device, not script-dispatched legacy events."),
        ("text_content|inner_html|input_value|is_checked|is_focused|is_enabled|is_visible|is_editable|is_empty|count|aria_role|accessible_name|accessible_description|get_attribute|query", json!({"selector":{"type":"string","description":"Selector evaluated inside the addressed document."}}), "the requested scalar or query collection; missing elements return null or false as defined by the existing accessor."),
        ("get_attribute", json!({"name":{"type":"string"}}), "the requested attribute string, or null when absent."),
        ("query", json!({"type":{"type":"string","enum":["css","xpath","auto"],"default":"auto"}}), "a collection of matching node records from the current native document projection."),
        ("get_by", json!({"role":{"type":"string"},"name":{"type":"string"},"text":{"type":"string"},"label":{"type":"string"}}), "matching accessible node records in the addressed document."),
        ("find_text", json!({"text":{"type":"string"}}), "matching text node records."),
        ("set_viewport", json!({"width":{"type":"integer","minimum":1},"height":{"type":"integer","minimum":1}}), "{width,height} after resizing the selected Page. Existing cursor position is preserved; explicit initial positions must be inside the initial viewport."),
        ("create_page|wait_for_selector|wait_for_url|wait_for_load_state|keyboard_press", json!({}), "a live document snapshot {target,frame,document_generation,url,html,network,targets}. IDs are opaque and deadlines include queued time."),
        // ===== wait_for (#567) =====
        ("wait_for_text|wait_for_element_stable", json!({}), "a live document snapshot {target,frame,document_generation,url,html,network,targets}. IDs are opaque and deadlines include queued time."),
        // ===== end wait_for (#567) =====
        ("snapshot", json!({"view":{"type":"string","enum":["interactive","forms"]},"max_controls":{"type":"integer","minimum":1,"maximum":256,"default":100},"max_bytes":{"type":"integer","minimum":512,"maximum":65536,"default":32768}}), "the legacy page snapshot when view is omitted, or a bounded scoped semantic snapshot with opaque ID, controls, refs, total and truncation metadata."),
        ("snapshot_diff", json!({"baseline":{"type":"string"},"current":{"type":"string"},"max_bytes":{"type":"integer","minimum":512,"maximum":65536,"default":32768}}), "{baseline,current,changed,added,removed,complete}; incomplete captures never claim absent controls were removed."),
        ("snapshot_compare", json!({"before":{"type":"string"},"after":{"type":"string"}}), "decoded image dimensions and changed_pixels for two retained PNG artifacts."),
        ("extract", json!({"schema":{"type":"object","additionalProperties":{"type":"object","properties":{"selector":{"type":"string"},"attr":{"type":"string"},"type":{"enum":["string","number","boolean"]},"list":{"type":"boolean"},"fields":{"type":"object"}}}}}), "a JSON object extracted from the current addressed document using the field schema."),
        ("screenshot", json!({"format":{"type":"string","enum":["png","svg"],"default":"png"},"snapshot":{"type":"integer","minimum":0},"width":{"type":"integer","minimum":1,"maximum":16384},"height":{"type":"integer","minimum":1,"maximum":16384},"full_page":{"type":"boolean"},"external_css":{"type":"boolean"},"images":{"type":"boolean"},"fonts":{"type":"boolean"}}), "{format,mimeType,width,height,base64} for PNG or {format,mimeType,width,height,svg} for SVG. Current live canvas and form state stays native; history snapshots retain owned pixels."),
        ("close_session", json!({}), "{closed:true} after releasing the retained owner and its Pages."),
        ("clear_dom_history", json!({}), "{cleared:true}; the live native owner remains alive."),
    ]
}
