use super::*;

#[test]
fn static_capture_reads_real_forms_and_omits_hidden_controls() {
    let tree = Tree::parse(
        r#"<form id="signup"><label for="email">Email</label><input id="email" value="a@x.test"><input id="yes" type="checkbox" checked><fieldset disabled><input id="disabled"></fieldset><textarea id="note">Hello</textarea><select id="plan"><option value="free">Free</option><option value="paid" selected>Paid</option></select><button id="save">Save</button></form><a id="home" href="/">Home</a><button style="display:none">Hidden</button><input id="outside" form="signup">"#,
    );
    let records = controls(&tree, "https://example.test/");
    let find = |key| records.iter().find(|record| record.key == key).unwrap();
    assert_eq!(find("id:email").name, "Email");
    assert_eq!(find("id:email").value.as_deref(), Some("a@x.test"));
    assert_eq!(find("id:email").form.as_deref(), Some("signup"));
    assert_eq!(find("id:yes").checked, Some(true));
    assert!(find("id:disabled").disabled);
    assert_eq!(find("id:note").value.as_deref(), Some("Hello"));
    assert_eq!(find("id:plan").value.as_deref(), Some("paid"));
    assert_eq!(find("id:home").form, None);
    assert_eq!(find("id:outside").form.as_deref(), Some("signup"));
    assert!(!records.iter().any(|record| record.name == "Hidden"));
}

#[test]
fn duplicate_ids_use_distinct_paths_and_refs_resolve_the_same_element() {
    let tree = Tree::parse("text<button id=dup>A</button><!-- gap --><button id=dup>B</button><button>C</button><button id=unique>D</button>");
    let records = controls(&tree, "https://example.test/");
    assert_ne!(records[0].key, records[1].key);
    for record in records {
        let selector = resolve_selector(&tree, &record.key).unwrap();
        let node = tree.query_selector(&selector).unwrap();
        assert_eq!(tree.text_content(node), record.name);
    }
    assert!(resolve_selector(&tree, "id:dup").is_err());
    assert!(resolve_selector(&tree, "id:missing").is_err());
}

#[test]
fn static_select_values_follow_selectedness_and_default_rules() {
    let cases = [
        (
            "<select><option disabled>A</option><option> B   C </option></select>",
            "B C",
        ),
        (
            "<select><option selected>A</option><option selected>B</option></select>",
            "B",
        ),
        (
            "<select multiple><option selected>A</option><option selected>B</option></select>",
            "A",
        ),
        ("<select multiple><option>A</option></select>", ""),
        ("<select size=2><option>A</option></select>", ""),
        ("<select size=oops><option>A</option></select>", "A"),
        ("<select></select>", ""),
        ("<textarea value=changed>initial</textarea>", "changed"),
    ];
    for (html, expected) in cases {
        let tree = Tree::parse(html);
        let record = controls(&tree, "https://example.test/").remove(0);
        assert_eq!(record.value.as_deref(), Some(expected), "{html}");
        assert_eq!(record.form.as_deref(), Some(""));
    }
}

#[test]
fn invalid_explicit_form_owner_does_not_fall_back_to_ancestor() {
    let tree = Tree::parse("<form id=real><input id=missing form=missing><input id=wrong form=notform><input id=valid form=real></form><div id=notform></div>");
    let records = controls(&tree, "https://example.test/");
    assert_eq!(records[0].form.as_deref(), Some(""));
    assert_eq!(records[1].form.as_deref(), Some(""));
    assert_eq!(records[2].form.as_deref(), Some("real"));
}

#[test]
fn checked_state_belongs_to_checkable_roles_not_arbitrary_type_attributes() {
    let tree = Tree::parse("<button type=checkbox>Save</button><div role=checkbox aria-checked=true>Choice</div><div role=switch tabindex=0 aria-checked=false>Switch</div>");
    let records = controls(&tree, "https://example.test/");
    assert_eq!(records[0].checked, None);
    assert_eq!(records[1].checked, Some(true));
    assert_eq!(records[2].checked, Some(false));
}
