use super::*;

fn state(session: &Session) -> Value {
    json!({"mode":session.mode,"allowBrowser":session.strategy.allow_browser,
        "probe":session.strategy.probe,"deadlineMs":session.strategy.deadline_ms,
        "last":session.strategy.last,"animations":session.browsing_storage.animation_policy()})
}

#[test]
fn default_and_mode_aliases_keep_the_public_result_and_render_contract() {
    let mut session = Session::default();
    assert_eq!(
        set_mode(&mut session, &json!({})).unwrap(),
        json!({"mode":"no-js"})
    );
    for (mode, renders) in [
        ("no-js", false),
        ("fetch", false),
        ("fast", true),
        ("secure", true),
        ("js", true),
        ("render", true),
        ("auto", false),
    ] {
        assert_eq!(
            set_mode(&mut session, &json!({"mode":mode})).unwrap(),
            json!({"mode":mode})
        );
        assert_eq!(session.render_mode(), renders, "{mode}");
    }
}

#[test]
fn invalid_mode_type_name_or_animation_leaves_every_setting_unchanged() {
    let mut session = Session::default();
    set_mode(&mut session, &json!({"mode":"auto","allowBrowser":true,"probe":false,"deadlineMs":7,"animations":"disabled"})).unwrap();
    session.strategy.last = Some(json!({"proof":"previous"}));
    let before = state(&session);
    for args in [
        json!({"mode":null}),
        json!({"mode":12}),
        json!({"mode":true}),
        json!({"mode":"unknown"}),
        json!({"mode":""}),
        json!({"mode":"fast","animations":null}),
        json!({"mode":"auto","allowBrowser":false,"animations":"unknown"}),
        json!({"mode":"auto","deadlineMs":9,"animations":true}),
    ] {
        assert!(set_mode(&mut session, &args).is_err(), "{args}");
        assert_eq!(state(&session), before, "{args}");
    }
}

#[test]
fn invalid_auto_options_cannot_commit_a_new_animation_or_mode() {
    let mut session = Session::default();
    set_mode(
        &mut session,
        &json!({"mode":"secure","animations":"enabled"}),
    )
    .unwrap();
    let before = state(&session);
    for args in [
        json!({"mode":"auto","animations":"disabled","allowBrowser":"true"}),
        json!({"mode":"auto","animations":"disabled","probe":null}),
        json!({"mode":"auto","animations":"disabled","deadlineMs":0}),
    ] {
        assert!(set_mode(&mut session, &args).is_err(), "{args}");
        assert_eq!(state(&session), before);
    }
}

#[test]
fn auto_configuration_and_animation_are_independent_and_omission_preserves_them() {
    let mut session = Session::default();
    let result = set_mode(&mut session, &json!({"mode":"auto","allowBrowser":true,"probe":false,"deadlineMs":55,"animations":"disabled"})).unwrap();
    assert_eq!(result, json!({"mode":"auto","animations":"disabled"}));
    assert!(session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 55);
    assert_eq!(
        set_mode(
            &mut session,
            &json!({"mode":"fetch","allowBrowser":false,"probe":true,"deadlineMs":1})
        )
        .unwrap(),
        json!({"mode":"fetch"})
    );
    assert!(session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 55);
    assert_eq!(
        session.browsing_storage.animation_policy(),
        turbo_surf_render::AnimationPolicy::Disabled
    );
    assert_eq!(
        set_mode(&mut session, &json!({"mode":"auto","animations":"enabled"})).unwrap(),
        json!({"mode":"auto","animations":"enabled"})
    );
    assert!(session.strategy.allow_browser && !session.strategy.probe);
    assert_eq!(session.strategy.deadline_ms, 55);
    assert_eq!(
        session.browsing_storage.animation_policy(),
        turbo_surf_render::AnimationPolicy::Enabled
    );
}
