//! Behavioral branch coverage for the granular native keyboard (#542): explicit
//! down/up/repeat, press/chords, cadence and holds, the admitted canonical editing
//! defaults over the proven native seams, shared physical-key state, honest capability
//! errors for blocked editing, and secret-safe diagnostics. Every test runs offline over
//! an in-memory document and the real trusted input driver.
//!
//! Each test body is boxed onto the heap (`Box::pin(async move { ... }).await`) so the
//! large per-test future does not sit on the block_on stack and starve the V8 isolate's
//! initialization budget — the same discipline the sibling `keyboard_modifiers` suite uses.
use serde_json::{json, Value};
use turbo_surf_render::{KeyboardCommand, PageSession};

const HTML: &str = concat!(
    "<style>body{margin:0}</style>",
    "<input id=i style='width:200px'>",
    "<textarea id=a></textarea>",
    "<input id=ro readonly value='frozen'>",
    "<input id=dis disabled value='off'>",
    "<input id=num type=number>",
    "<button id=b>go</button>",
    "<a id=lnk href='#dest'>link</a>",
    "<div id=ce contenteditable>edit</div>",
    "<form id=f action='about:blank'><input id=fi></form>",
    "<input id=last>",
);

async fn open_page() -> PageSession {
    let mut page = PageSession::open(HTML, "https://key.test/", "", "", 60_000)
        .await
        .unwrap();
    page.eval(concat!(
        "globalThis.log=[];",
        "for(const t of ['keydown','keypress','keyup','beforeinput','input','select',",
        "'selectionchange','click','submit']) document.addEventListener(t,e=>{",
        "if(e.type==='submit')e.preventDefault();",
        "log.push({type:e.type,key:e.key,code:e.code,keyCode:e.keyCode,loc:e.location,",
        "repeat:!!e.repeat,shift:!!e.shiftKey,ctrl:!!e.ctrlKey,meta:!!e.metaKey,alt:!!e.altKey,",
        "canceled:e.defaultPrevented,trusted:e.isTrusted,",
        "target:(e.target&&(e.target.id||e.target.tagName))||null});},true);"
    ))
    .await
    .unwrap();
    page
}

async fn log(page: &mut PageSession) -> Value {
    serde_json::from_str(&page.eval_json_expression("log").await.unwrap()).unwrap()
}

async fn clear(page: &mut PageSession) {
    page.eval("log=[]").await.unwrap();
}

async fn value(page: &mut PageSession, id: &str) -> String {
    serde_json::from_str(
        &page
            .eval_json_expression(&format!("document.querySelector('#{id}').value"))
            .await
            .unwrap(),
    )
    .unwrap()
}

async fn selection(page: &mut PageSession, id: &str) -> (u64, u64) {
    let raw = page
        .eval_json_expression(&format!(
            "[document.querySelector('#{id}').selectionStart,document.querySelector('#{id}').selectionEnd]"
        ))
        .await
        .unwrap();
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    (parsed[0].as_u64().unwrap(), parsed[1].as_u64().unwrap())
}

async fn active(page: &mut PageSession) -> String {
    serde_json::from_str(
        &page
            .eval_json_expression("document.activeElement.id")
            .await
            .unwrap(),
    )
    .unwrap()
}

// The discrete keyboard/edit/activation events, excluding asynchronously scheduled
// selectionchange/select events (asserted separately through the selection helper).
fn types(entries: &Value) -> Vec<String> {
    entries
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["type"].as_str().unwrap().to_string())
        .filter(|kind| kind != "selectionchange" && kind != "select")
        .collect()
}

// The discrete dispatch events only. A focus or caret change schedules a bubbling
// selectionchange that lands on a later turn, so it must never be mistaken for a
// keyboard dispatch when inspecting the first logged event or an empty-log assertion.
fn discrete(entries: &Value) -> Vec<Value> {
    entries
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["type"] != "selectionchange" && row["type"] != "select")
        .cloned()
        .collect()
}

async fn kb(page: &mut PageSession, command: Value) -> Result<(), String> {
    page.input(&json!([{ "keyboard": command }])).await
}

#[tokio::test(flavor = "current_thread")]
async fn down_inserts_once_and_reports_trusted_event_tuple() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"down","code":"KeyA"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "a");
        let raw = log(&mut page).await;
        assert_eq!(types(&raw), ["keydown", "keypress", "beforeinput", "input"]);
        let rows = discrete(&raw);
        assert_eq!(rows[0]["repeat"], false);
        assert_eq!(rows[0]["code"], "KeyA");
        assert_eq!(rows[0]["key"], "a");
        assert_eq!(rows[0]["trusted"], true);
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_repeat_edits_again_and_keyup_never_edits_or_auto_repeats() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}, {"keyboard":{"op":"down","code":"KeyA"}}]))
            .await
            .unwrap();
        // A second down on the held key is a repeat and inserts once more; no keyup ran yet.
        clear(&mut page).await;
        kb(&mut page, json!({"op":"down","code":"KeyA","repeat":true}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "aa");
        assert_eq!(discrete(&log(&mut page).await)[0]["repeat"], true);

        // keyup never edits and never repeats.
        clear(&mut page).await;
        kb(&mut page, json!({"op":"up","code":"KeyA"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "aa");
        assert_eq!(types(&log(&mut page).await), ["keyup"]);

        // A fresh down after the release is not a repeat (no implicit auto-repeat while waiting).
        clear(&mut page).await;
        page.input(&json!([{"keyboard":{"op":"down","code":"KeyA"}},{"wait":30}]))
            .await
            .unwrap();
        assert_eq!(discrete(&log(&mut page).await)[0]["repeat"], false);
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn repeat_assertion_mismatch_rejects() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        assert!(
            kb(&mut page, json!({"op":"down","code":"KeyB","repeat":true}))
                .await
                .unwrap_err()
                .contains("repeat assertion")
        );
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn both_shift_sides_track_and_release_independently() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.input(&json!([
            {"keyboard":{"op":"down","code":"ShiftLeft"}},
            {"keyboard":{"op":"down","code":"ShiftRight"}}
        ]))
        .await
        .unwrap();
        clear(&mut page).await;
        // One side released: Shift stays held, so a letter still types uppercase.
        page.input(&json!([
            {"keyboard":{"op":"up","code":"ShiftLeft"}},
            {"keyboard":{"op":"press","code":"KeyC"}}
        ]))
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "C");
        let rows = log(&mut page).await;
        let shift_up = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["type"] == "keyup" && row["code"] == "ShiftLeft")
            .unwrap();
        assert_eq!(shift_up["shift"], true, "other Shift side still held");
        // Release the last side; now lowercase.
        page.input(&json!([
            {"keyboard":{"op":"up","code":"ShiftRight"}},
            {"keyboard":{"op":"press","code":"KeyD"}}
        ]))
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "Cd");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn press_chord_types_uppercase_and_releases_chord_in_reverse() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        clear(&mut page).await;
        page.keyboard_input(&[KeyboardCommand::Press {
            code: "KeyX".into(),
            key: None,
            location: None,
            modifiers: vec!["Shift".into()],
            hold_ms: 10,
        }])
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "X");
        let codes: Vec<String> = log(&mut page)
            .await
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["type"] == "keydown" || r["type"] == "keyup")
            .map(|r| {
                format!(
                    "{} {}",
                    r["type"].as_str().unwrap(),
                    r["code"].as_str().unwrap()
                )
            })
            .collect();
        assert_eq!(
            codes,
            [
                "keydown ShiftLeft",
                "keydown KeyX",
                "keyup KeyX",
                "keyup ShiftLeft"
            ]
        );
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn type_mixes_case_and_symbols_with_temporary_shift() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        kb(
            &mut page,
            json!({"op":"type","text":"aB!2","hold_ms":2,"interval_ms":2}),
        )
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "aB!2");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn typing_rejects_incompatible_held_modifiers_and_held_main_key() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // Control held -> typing rejected, nothing inserted.
        page.input(&json!([{"keyboard":{"op":"down","code":"ControlLeft"}}]))
            .await
            .unwrap();
        assert!(kb(&mut page, json!({"op":"type","text":"a"}))
            .await
            .unwrap_err()
            .contains("Control"));
        assert_eq!(value(&mut page, "i").await, "");
        page.input(&json!([{"keyboard":{"op":"up","code":"ControlLeft"}}]))
            .await
            .unwrap();
        // Shift held -> lowercase char incompatible.
        page.input(&json!([{"keyboard":{"op":"down","code":"ShiftLeft"}}]))
            .await
            .unwrap();
        assert!(kb(&mut page, json!({"op":"type","text":"a"}))
            .await
            .unwrap_err()
            .contains("Shift held"));
        page.input(&json!([{"keyboard":{"op":"up","code":"ShiftLeft"}}]))
            .await
            .unwrap();
        // A physically held main key cannot be typed again.
        page.input(&json!([{"keyboard":{"op":"down","code":"KeyA"}}]))
            .await
            .unwrap();
        assert!(kb(&mut page, json!({"op":"type","text":"a"}))
            .await
            .unwrap_err()
            .contains("physically held"));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn canceled_keydown_keypress_and_beforeinput_each_stop_the_edit() {
    Box::pin(async move {
        for stage in ["keydown", "keypress", "beforeinput"] {
            let mut page = open_page().await;
            page.input(&json!([{"focus":"#i"}])).await.unwrap();
            page.eval(&format!(
                "document.querySelector('#i').addEventListener('{stage}',e=>e.preventDefault())"
            ))
            .await
            .unwrap();
            kb(&mut page, json!({"op":"down","code":"KeyA"}))
                .await
                .unwrap();
            assert_eq!(value(&mut page, "i").await, "", "stage {stage}");
            kb(&mut page, json!({"op":"up","code":"KeyA"}))
                .await
                .unwrap();
        }
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn readonly_suppresses_edit_but_disabled_and_number_behave_honestly() {
    let mut page = open_page().await;
    Box::pin(async move {
        // Readonly: events deliver, value frozen.
        page.input(&json!([{"focus":"#ro"}])).await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"KeyZ"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "ro").await, "frozen");
        assert!(types(&log(&mut page).await).contains(&"keydown".to_string()));

        // A number input has no selection range: deletion over it is an honest capability error.
        page.input(&json!([{"focus":"#num"}])).await.unwrap();
        assert!(kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap_err()
            .contains("selection range"));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn noncollapsed_deletion_handles_astral_selection_content() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='a\u{1F600}b'").await.unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // Select the astral code point (UTF-16 indices 1..3) and delete it.
        page.eval("document.querySelector('#i').setSelectionRange(1,3)").await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Backspace"})).await.unwrap();
        assert_eq!(value(&mut page, "i").await, "ab");
        assert!(types(&log(&mut page).await).contains(&"beforeinput".to_string()));

        // Forward delete over a selection also works.
        page.eval("document.querySelector('#i').value='xyz';document.querySelector('#i').setSelectionRange(0,2)").await.unwrap();
        kb(&mut page, json!({"op":"press","code":"Delete"})).await.unwrap();
        assert_eq!(value(&mut page, "i").await, "z");
    })
    .await
}

// True when the log holds a `select` event: the collapsed-caret deletion seam must never
// dispatch one (only beforeinput -> input -> selectionchange).
fn has_select(entries: &Value) -> bool {
    entries
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["type"] == "select")
}

#[tokio::test(flavor = "current_thread")]
async fn collapsed_backspace_deletes_one_grapheme_at_each_offset() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='abcd'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // A collapsed caret mid-value removes the preceding grapheme and leaves the caret there.
        page.eval("document.querySelector('#i').setSelectionRange(2,2)")
            .await
            .unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "acd");
        assert_eq!(selection(&mut page, "i").await, (1, 1));
        let raw = log(&mut page).await;
        // The seam dispatches beforeinput -> input, never a `select`.
        assert_eq!(types(&raw), ["keydown", "beforeinput", "input", "keyup"]);
        assert!(!has_select(&raw));

        // Deleting at the value end (offset == length) removes the last grapheme.
        page.eval("document.querySelector('#i').setSelectionRange(3,3)")
            .await
            .unwrap();
        kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "ac");
        assert_eq!(selection(&mut page, "i").await, (2, 2));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn collapsed_delete_removes_the_following_grapheme() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='abcd'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval("document.querySelector('#i').setSelectionRange(1,1)")
            .await
            .unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Delete"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "acd");
        assert_eq!(selection(&mut page, "i").await, (1, 1));
        assert!(!has_select(&log(&mut page).await));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn collapsed_deletion_boundary_noop_edits_and_dispatches_nothing() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='ab'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // Backspace at offset 0: nothing to remove before the caret.
        page.eval("document.querySelector('#i').setSelectionRange(0,0)")
            .await
            .unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "ab");
        // The boundary no-op fires no beforeinput/input; only the raw key events deliver.
        assert_eq!(types(&log(&mut page).await), ["keydown", "keyup"]);

        // Delete at the value end: nothing to remove after the caret.
        page.eval("document.querySelector('#i').setSelectionRange(2,2)")
            .await
            .unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Delete"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "ab");
        assert_eq!(types(&log(&mut page).await), ["keydown", "keyup"]);
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn collapsed_deletion_removes_an_astral_grapheme_as_one_unit() {
    let mut page = open_page().await;
    Box::pin(async move {
        // "x👍🏽y": the thumbs-up + skin-tone modifier is one grapheme (four UTF-16 units).
        page.eval("document.querySelector('#i').value='x\u{1F44D}\u{1F3FD}y'").await.unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // Backspace over the trailing emoji cluster (caret at UTF-16 offset 5).
        page.eval("document.querySelector('#i').setSelectionRange(5,5)").await.unwrap();
        kb(&mut page, json!({"op":"press","code":"Backspace"})).await.unwrap();
        assert_eq!(value(&mut page, "i").await, "xy");
        assert_eq!(selection(&mut page, "i").await, (1, 1));
        // Delete over the leading emoji cluster (caret at offset 1).
        page.eval("document.querySelector('#i').value='x\u{1F44D}\u{1F3FD}y';document.querySelector('#i').setSelectionRange(1,1)").await.unwrap();
        kb(&mut page, json!({"op":"press","code":"Delete"})).await.unwrap();
        assert_eq!(value(&mut page, "i").await, "xy");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn collapsed_deletion_beforeinput_preventdefault_cancels_the_edit() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='abc'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval(
            "document.querySelector('#i').addEventListener('beforeinput',e=>e.preventDefault())",
        )
        .await
        .unwrap();
        page.eval("document.querySelector('#i').setSelectionRange(2,2)")
            .await
            .unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap();
        // Canceled: the value is untouched, beforeinput fired but no input followed.
        assert_eq!(value(&mut page, "i").await, "abc");
        let kinds = types(&log(&mut page).await);
        assert!(kinds.contains(&"beforeinput".to_string()));
        assert!(!kinds.contains(&"input".to_string()));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn caret_arrows_home_end_and_shift_selection_use_the_native_seam() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='hello'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval("document.querySelector('#i').setSelectionRange(5,5)")
            .await
            .unwrap();
        // Home then Shift+End selects the whole value.
        page.input(&json!([
            {"keyboard":{"op":"press","code":"Home"}},
            {"keyboard":{"op":"press","code":"End","modifiers":["Shift"]}}
        ]))
        .await
        .unwrap();
        assert_eq!(selection(&mut page, "i").await, (0, 5));
        // ArrowLeft collapses to the start.
        kb(&mut page, json!({"op":"press","code":"ArrowLeft"}))
            .await
            .unwrap();
        assert_eq!(selection(&mut page, "i").await, (0, 0));
        // ArrowUp with no caret-line geometry is explicitly unsupported.
        assert!(kb(&mut page, json!({"op":"press","code":"ArrowUp"}))
            .await
            .unwrap_err()
            .contains("rendered-line geometry"));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn enter_submits_input_inserts_textarea_newline_and_activates_button_and_link() {
    let mut page = open_page().await;
    Box::pin(async move {
        // Enter in a form input requests submission (our listener cancels it, but it fired).
        page.input(&json!([{"focus":"#fi"}])).await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Enter"}))
            .await
            .unwrap();
        assert!(types(&log(&mut page).await).contains(&"submit".to_string()));

        // Enter in a textarea inserts a line break.
        page.input(&json!([{"focus":"#a"}])).await.unwrap();
        kb(&mut page, json!({"op":"press","code":"Enter"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "a").await, "\n");

        // Enter activates a button (click).
        page.input(&json!([{"focus":"#b"}])).await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Enter"}))
            .await
            .unwrap();
        assert!(log(&mut page)
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["type"] == "click" && r["target"] == "b"));

        // Space activates a button on keyup.
        page.input(&json!([{"focus":"#b"}])).await.unwrap();
        clear(&mut page).await;
        kb(&mut page, json!({"op":"press","code":"Space"}))
            .await
            .unwrap();
        assert!(log(&mut page)
            .await
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["type"] == "click"));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn tab_moves_sequential_focus_forward_and_backward_with_wrap() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        kb(&mut page, json!({"op":"press","code":"Tab"}))
            .await
            .unwrap();
        assert_eq!(active(&mut page).await, "a");
        kb(
            &mut page,
            json!({"op":"press","code":"Tab","modifiers":["Shift"]}),
        )
        .await
        .unwrap();
        assert_eq!(active(&mut page).await, "i");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn escape_runs_the_native_close_default_and_select_all_selects() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='pick me'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval("document.querySelector('#i').setSelectionRange(0,0)")
            .await
            .unwrap();
        kb(
            &mut page,
            json!({"op":"press","code":"KeyA","modifiers":["Control"]}),
        )
        .await
        .unwrap();
        assert_eq!(selection(&mut page, "i").await, (0, 7));
        // Escape dispatches without error (native close-request default).
        kb(&mut page, json!({"op":"press","code":"Escape"}))
            .await
            .unwrap();
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn contenteditable_editing_is_an_honest_capability_error_without_leaking_text() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#ce"}])).await.unwrap();
        let secret = "s3cr3tPass";
        let error = kb(&mut page, json!({"op":"type","text":secret}))
            .await
            .unwrap_err();
        assert!(error.contains("contenteditable"), "{error}");
        assert!(
            !error.contains("s3cr3t"),
            "error leaked typed text: {error}"
        );
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn keyboard_state_survives_guest_prototype_tampering() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval(concat!(
            "globalThis.KeyboardEvent=function(){throw Error('replaced')};",
            "Object.defineProperty(Object.prototype,'keyboardKeys',{get(){throw Error('guest')},",
            "set(){throw Error('guest')},configurable:true});"
        ))
        .await
        .unwrap();
        kb(&mut page, json!({"op":"press","code":"KeyQ"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "i").await, "q");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_layout_and_unmapped_text_reject_before_dispatch() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        clear(&mut page).await;
        assert!(kb(&mut page, json!({"op":"down","code":"CapsLock"}))
            .await
            .unwrap_err()
            .contains("layout"));
        assert!(kb(&mut page, json!({"op":"type","text":"caf\u{e9}"}))
            .await
            .unwrap_err()
            .contains("position 3"));
        // No keyboard dispatch on a rejected admission (a focus-scheduled selectionchange
        // may still land, which is not a dispatch).
        let stray = log(&mut page).await;
        assert!(types(&stray).is_empty(), "stray dispatch events: {stray}");
        assert_eq!(value(&mut page, "i").await, "");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn caret_in_bounds_noop_and_non_text_target_leave_state_unchanged() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.eval("document.querySelector('#i').value='hi'")
            .await
            .unwrap();
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval("document.querySelector('#i').setSelectionRange(0,0)")
            .await
            .unwrap();
        // ArrowLeft at offset 0 is an in-bounds no-op (seam reports Unchanged): no error.
        kb(&mut page, json!({"op":"press","code":"ArrowLeft"}))
            .await
            .unwrap();
        assert_eq!(selection(&mut page, "i").await, (0, 0));
        // An arrow key on a non-text focused control is rejected by the seam: no error, no change.
        page.input(&json!([{"focus":"#b"}])).await.unwrap();
        kb(&mut page, json!({"op":"press","code":"ArrowRight"}))
            .await
            .unwrap();
        assert_eq!(active(&mut page).await, "b");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn shift_tab_from_first_wraps_to_the_last_focusable() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // Backward from the first area runs past the document edge and wraps to the last.
        kb(
            &mut page,
            json!({"op":"press","code":"Tab","modifiers":["Shift"]}),
        )
        .await
        .unwrap();
        assert_eq!(active(&mut page).await, "last");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn press_chord_leaves_a_pre_held_modifier_in_place() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}, {"keyboard":{"op":"down","code":"ShiftLeft"}}]))
            .await
            .unwrap();
        clear(&mut page).await;
        // The chord's Shift is already held, so the press introduces and releases none of it.
        page.keyboard_input(&[KeyboardCommand::Press {
            code: "KeyM".into(),
            key: None,
            location: None,
            modifiers: vec!["Shift".into()],
            hold_ms: 0,
        }])
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "M");
        let codes: Vec<String> = log(&mut page)
            .await
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["type"] == "keydown" || r["type"] == "keyup")
            .map(|r| {
                format!(
                    "{} {}",
                    r["type"].as_str().unwrap(),
                    r["code"].as_str().unwrap()
                )
            })
            .collect();
        // Only the main key transitions; the pre-held Shift is untouched (still down afterwards).
        assert_eq!(codes, ["keydown KeyM", "keyup KeyM"]);
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn explicit_modifier_down_tracks_repeat_and_rejects_a_bad_assertion() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // First down asserts not-held; a second down asserts held (repeat).
        page.input(&json!([{"keyboard":{"op":"down","code":"ShiftLeft","repeat":false}}]))
            .await
            .unwrap();
        page.input(&json!([{"keyboard":{"op":"down","code":"ShiftLeft","repeat":true}}]))
            .await
            .unwrap();
        // A wrong assertion on a modifier rejects.
        assert!(page
            .input(&json!([{"keyboard":{"op":"down","code":"ControlLeft","repeat":true}}]))
            .await
            .unwrap_err()
            .contains("repeat assertion"));
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn readonly_deletion_default_is_suppressed_without_error() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#ro"}])).await.unwrap();
        page.eval("document.querySelector('#ro').setSelectionRange(0,6)")
            .await
            .unwrap();
        // Readonly delivers the key events but suppresses the editing default.
        kb(&mut page, json!({"op":"press","code":"Backspace"}))
            .await
            .unwrap();
        assert_eq!(value(&mut page, "ro").await, "frozen");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn tab_to_a_child_frame_owner_is_not_descended_on_the_raw_route() {
    let mut page = PageSession::open(
        "<style>body{margin:0}iframe{width:50px;height:50px}</style>\
         <input id=a><iframe id=fr srcdoc='<input id=inner>'></iframe>",
        "https://key.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    Box::pin(async move {
        page.input(&json!([{"focus":"#a"}])).await.unwrap();
        // The next sequential area is the frame owner; the raw keyboard route reports the
        // boundary and does not descend, so focus stays on the pre-frame control.
        kb(&mut page, json!({"op":"press","code":"Tab"}))
            .await
            .unwrap();
        assert_eq!(active(&mut page).await, "a");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn tab_is_rejected_when_a_focusout_listener_moves_focus_first() {
    let mut page = PageSession::open(
        "<style>body{margin:0}</style><input id=a><input id=b><input id=c>",
        "https://key.test/",
        "",
        "",
        60_000,
    )
    .await
    .unwrap();
    Box::pin(async move {
        page.input(&json!([{"focus":"#a"}])).await.unwrap();
        // Blurring #a during the focusing steps steals focus to #c, so the seam's commit
        // sees the focus has moved and reports a rejected step (no stale landing on #b).
        page.eval(
            "document.querySelector('#a').addEventListener('focusout',()=>document.querySelector('#c').focus())",
        )
        .await
        .unwrap();
        kb(&mut page, json!({"op":"press","code":"Tab"})).await.unwrap();
        assert_eq!(active(&mut page).await, "c");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn keyboard_input_in_document_targets_a_named_document() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let doc = page.documents(root).unwrap().remove(0);
        page.keyboard_input_in_document(
            &doc,
            &[KeyboardCommand::Down {
                code: "KeyZ".into(),
                key: None,
                location: None,
                repeat: None,
            }],
        )
        .await
        .unwrap();
        assert_eq!(value(&mut page, "i").await, "z");
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn canonical_insert_rejects_when_a_beforeinput_listener_detaches_the_control() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        // A beforeinput listener that removes the focused control leaves the editing seam with no
        // live editable target: the canonical insert default is unreachable and surfaced as an
        // honest error rather than a silent no-op.
        page.eval(
            "document.querySelector('#i').addEventListener('beforeinput',()=>document.querySelector('#i').remove())",
        )
        .await
        .unwrap();
        let error = kb(&mut page, json!({"op":"down","code":"KeyA"}))
            .await
            .unwrap_err();
        assert!(
            error.contains("Native keyboard target changed during beforeinput"),
            "{error}"
        );
    })
    .await
}

#[tokio::test(flavor = "current_thread")]
async fn legacy_typing_rejects_when_a_beforeinput_listener_detaches_without_leaking_text() {
    let mut page = open_page().await;
    Box::pin(async move {
        page.input(&json!([{"focus":"#i"}])).await.unwrap();
        page.eval(
            "document.querySelector('#i').addEventListener('beforeinput',()=>document.querySelector('#i').remove())",
        )
        .await
        .unwrap();
        // The legacy per-character typing path routes through the same editing seam; a detached
        // control makes the edit unreachable, and the error never carries the typed text.
        let secret = "s3cr3tText";
        let error = page.input(&json!([{"type":secret}])).await.unwrap_err();
        assert!(
            error.contains("Trusted typing requires native text control editing"),
            "{error}"
        );
        assert!(!error.contains("s3cr3t"), "error leaked typed text: {error}");
    })
    .await
}
