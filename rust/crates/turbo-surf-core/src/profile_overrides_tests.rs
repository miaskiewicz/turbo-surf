use super::*;

#[test]
fn exact_origins_keep_ports_scheme_and_host_separate() {
    let mut choices = ProfileOverrides::default();
    choices
        .select_baseline("https://EXAMPLE.test:443/a?q=1#x")
        .unwrap();
    for url in ["https://example.test/", "https://example.test:443/b"] {
        assert!(choices.contains(url));
        assert_eq!(
            choices.profile_for(url, ProfileSelection::HostSelected),
            fingerprint::default_profile()
        );
    }
    for url in [
        "http://example.test/",
        "https://example.test:444/",
        "https://other.test/",
        "invalid",
    ] {
        assert!(!choices.contains(url));
        assert_eq!(
            choices.profile_for(url, ProfileSelection::HostSelected),
            ProfileSelection::HostSelected.profile_for(url)
        );
    }
    choices.select_baseline("http://[::1]:8080/path").unwrap();
    assert!(choices.contains("http://[::1]:8080/"));
}

#[test]
fn invalid_inputs_and_full_capacity_do_not_change_choices() {
    let mut choices = ProfileOverrides::default();
    for url in [
        "",
        "about:blank",
        "ftp://example.test/",
        "https://user@example.test/",
        "https://user:pass@example.test/",
        "https://:pass@example.test/",
        "https://[",
        "https://example.test/\n",
        "https://example.test/\\x",
    ] {
        assert!(choices.select_baseline(url).is_err(), "{url:?}");
    }
    assert!(choices
        .select_baseline(&format!("https://example.test/{}", "x".repeat(16_384)))
        .is_err());
    assert!(choices.snapshot().is_empty());
    for n in 0..MAX_ORIGINS {
        choices
            .select_baseline(&format!("https://h{n}.test/a"))
            .unwrap();
    }
    let before = choices.snapshot();
    assert!(choices.select_baseline("https://overflow.test/").is_err());
    assert_eq!(choices.snapshot(), before);
    choices.select_baseline("https://h0.test/new").unwrap();
    assert_eq!(choices.snapshot(), before);
}

#[test]
fn configured_hints_freeze_choices_without_sharing_mutable_profile_state() {
    let mut choices = ProfileOverrides::default();
    choices.select_baseline("https://one.test/a").unwrap();
    let parent = ClientHints::default();
    parent.observe("https://one.test/", Some("Sec-CH-UA-Arch"), false);
    let child = parent
        .clone()
        .with_profile_overrides(choices.clone(), ProfileSelection::HostSelected);
    choices.select_baseline("https://two.test/").unwrap();
    let arbitrary = fingerprint::profile_at(311);
    assert_eq!(
        parent.selected_profile("https://one.test/", &arbitrary),
        arbitrary
    );
    assert_eq!(
        child.selected_profile("https://one.test/", &arbitrary),
        fingerprint::default_profile()
    );
    assert_eq!(
        child.selected_profile("https://two.test/", &arbitrary),
        fingerprint::select("two.test")
    );
    assert!(Arc::ptr_eq(&parent.0, &child.0));
    let isolated = child.isolated_snapshot().unwrap();
    assert!(!Arc::ptr_eq(&isolated.0, &child.0));
    assert!(Arc::ptr_eq(
        isolated.3.as_ref().unwrap(),
        child.3.as_ref().unwrap()
    ));
    assert_eq!(
        isolated.selected_profile("https://one.test/", &arbitrary),
        fingerprint::default_profile()
    );
    let independent = child.with_independent_network_conditions();
    assert_eq!(
        independent.selected_profile("https://one.test/", &arbitrary),
        fingerprint::default_profile()
    );
}

#[test]
fn registry_fallback_and_owned_snapshot_stay_independent() {
    let mut choices = ProfileOverrides::default();
    let mut snapshot = choices.snapshot();
    snapshot.insert("https://one.test".into(), fingerprint::profile_at(7));
    assert!(!choices.contains("https://one.test/"));
    choices.select_baseline("https://two.test/").unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(
        choices.profile_for("https://other.test/", ProfileSelection::RegistryDefault),
        fingerprint::default_profile()
    );
}

#[test]
fn transport_constructors_keep_profile_selection_opt_in_and_preserve_trust() {
    let fallback = fingerprint::profile_at(311);
    assert_ne!(
        fallback,
        fingerprint::default_profile(),
        "fixture must distinguish implicit default from explicit fallback"
    );
    let target = "https://constructor.test/";
    let factory = ClientHints::with_client_builder(|| Ok(crate::net::client_builder()));
    let trusted = ClientHints::with_trust_anchor(vec![1, 2, 3]);
    assert_eq!(trusted.trust_anchor(), Some([1, 2, 3].as_slice()));
    for hints in [factory, trusted] {
        assert_eq!(hints.selected_profile(target, &fallback), fallback);
        let before = hints.trust_anchor().map(<[u8]>::to_vec);
        let mut profiles = ProfileOverrides::default();
        profiles.select_baseline(target).unwrap();
        let selected = hints.with_profile_overrides(profiles, ProfileSelection::HostSelected);
        assert_eq!(
            selected.selected_profile(target, &fallback),
            fingerprint::default_profile()
        );
        assert_eq!(selected.trust_anchor(), before.as_deref());
        let isolated = selected.isolated_snapshot().unwrap();
        assert_eq!(isolated.trust_anchor(), before.as_deref());
        assert_eq!(
            isolated.selected_profile(target, &fallback),
            fingerprint::default_profile()
        );
    }
}
