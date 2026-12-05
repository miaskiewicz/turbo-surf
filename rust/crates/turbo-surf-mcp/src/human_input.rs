//! Plan guest-visible motion, then dispatch only through the private input device.
use serde_json::Value;
use tokio::time::Instant;
use turbo_surf_render::PageSession;

pub(super) const TIMEOUT: &str = "Human interaction exceeded timeout_ms";

pub(super) fn timeout_ms(args: &Value, routine: &Value) -> Result<u64, String> {
    match args.get("timeout_ms").or_else(|| routine.get("timeout_ms")) {
        None => Ok(turbo_surf_render::DEFAULT_RENDER_BUDGET_MS),
        Some(value) => value
            .as_u64()
            .filter(|value| (1..=crate::retained::MAX_COMMAND_MS).contains(value))
            .ok_or_else(|| {
                format!(
                    "timeout_ms must be an integer between 1 and {}",
                    crate::retained::MAX_COMMAND_MS
                )
            }),
    }
}

pub(super) fn remaining_ms(deadline: Instant) -> Result<u64, String> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(TIMEOUT.into());
    }
    Ok(left.as_millis().max(1) as u64)
}

pub(super) fn apply_remaining(
    page: &mut PageSession,
    deadline: Option<Instant>,
) -> Result<(), String> {
    if let Some(deadline) = deadline {
        page.set_command_budget_ms(remaining_ms(deadline)?)?;
    }
    Ok(())
}

pub(super) async fn finish_navigation(
    page: &mut PageSession,
    caller: Option<Instant>,
    deadline: Instant,
) -> Result<(), String> {
    apply_remaining(page, caller)?;
    crate::root_navigation::finish(page, deadline).await
}

pub(super) async fn snapshot_indeterminate(
    page: &mut PageSession,
    deadline: Option<Instant>,
) -> Result<Vec<usize>, String> {
    apply_remaining(page, deadline)?;
    let indices = crate::Session::snapshot_indeterminate_inputs(page).await;
    apply_remaining(page, deadline)?;
    Ok(indices)
}

pub(super) fn read_with_remaining<T>(
    page: &mut PageSession,
    deadline: Option<Instant>,
    read: impl FnOnce(&mut PageSession) -> Result<T, String>,
) -> Result<T, String> {
    apply_remaining(page, deadline)?;
    let result = read(page);
    apply_remaining(page, deadline)?;
    result
}

pub(super) async fn run(
    page: &mut PageSession,
    steps: &Value,
    options: &Value,
    deadline: Instant,
) -> Result<(), String> {
    page.set_command_budget_ms(remaining_ms(deadline)?)?;
    let root = page.auxiliary_root_id()?;
    let document = page
        .documents(root)?
        .into_iter()
        .find(|document| document.is_main_frame())
        .ok_or("Native input document is unavailable")?;
    let input = serde_json::json!([{"human":{"steps":steps,"options":options}}]);
    match tokio::time::timeout_at(deadline, Box::pin(page.input(&input))).await {
        Ok(result) => result,
        Err(_) => {
            page.cancel_document_input(&document)?;
            Err(TIMEOUT.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_human_timeout_resolver_keeps_defaults_bounds_and_precedence() {
        assert_eq!(timeout_ms(&json!({}), &Value::Null).unwrap(), 10_000);
        assert_eq!(
            timeout_ms(&json!({}), &json!({"timeout_ms":30_000})).unwrap(),
            30_000
        );
        assert_eq!(
            timeout_ms(&json!({"timeout_ms":1}), &json!({"timeout_ms":30_000})).unwrap(),
            1
        );
        assert_eq!(
            timeout_ms(&json!({"timeout_ms":30_000}), &Value::Null).unwrap(),
            30_000
        );
        for value in [
            json!(0),
            json!(30_001),
            json!(-1),
            json!(1.5),
            json!("50"),
            Value::Null,
        ] {
            assert!(
                timeout_ms(&json!({"timeout_ms":value}), &json!({"timeout_ms":30_000})).is_err()
            );
        }
        assert!(remaining_ms(Instant::now() - std::time::Duration::from_millis(1)).is_err());
        let left = remaining_ms(Instant::now() + std::time::Duration::from_secs(1)).unwrap();
        assert!((1..=1_000).contains(&left));
    }

    #[tokio::test]
    async fn native_human_setup_restore_error_keeps_prior_document_and_releases_page() {
        let mut session = crate::Session::new();
        session.load("https://input.test/", "<canvas></canvas><p>prior</p>");
        session.canvases = std::sync::Arc::new(std::collections::HashMap::from([(
            0,
            crate::raster::CanvasContent::Ops("[]".into()),
        )]));
        let args = json!({"steps":[],"startDelay":0,"startJitter":0,"timeout_ms":10_000});
        let error = session.human_interact(&args).await.unwrap_err();
        assert!(error.contains("flattened RGBA"), "{error}");
        assert!(crate::serialize_doc(session.tree().unwrap()).contains("prior"));
        assert_eq!(session.last_render_navigation_count, 0);
        assert_eq!(
            session.human_interact(&args).await.unwrap()["completed"],
            true
        );
    }

    fn plan(steps: Value, options: Value) -> Result<Value, String> {
        let source = format!(
            "(() => {{ {}; {}; return JSON.stringify(createHostHumanInput(document.querySelector.bind(document),el=>el.getBoundingClientRect())({steps},{options})); }})()",
            include_str!("../../turbo-surf-render/src/human_input_plans.js"),
            include_str!("../../turbo-surf-render/src/host_human_input.js")
        );
        let result = turbo_surf_render::run_with_dom(
            "<input id=q style='position:absolute;left:40px;top:50px;width:100px;height:20px'>",
            &source,
        )?;
        serde_json::from_str(&result).map_err(|error| error.to_string())
    }

    #[test]
    fn native_plan_keeps_motion_dwell_pacing_and_every_action() {
        let result = plan(
            json!([
                {"move":{"selector":"#q"}}, {"click":"#q"}, {"focus":"#q"},
                {"type":17}, {"press":"Enter"}, {"blur":true}, {"wait":13}
            ]),
            json!({"startDelay":17,"startJitter":0,"startX":2,"startY":3}),
        )
        .unwrap();
        let steps = result.as_array().unwrap();
        assert_eq!(steps[0], json!({"wait":17}));
        assert_eq!(
            steps[1],
            json!({"mouse":{"kind":"move","x":2,"y":3,"steps":1,"button":"left","click_count":1,"delay_ms":0}})
        );
        assert!(
            steps
                .iter()
                .filter(|step| step.get("mouse").is_some())
                .count()
                > 3
        );
        let down = steps
            .iter()
            .position(|step| step["mouse"]["kind"] == "down")
            .unwrap();
        assert!(steps[down - 1]["wait"].as_f64().unwrap() >= 60.);
        assert!(steps[down + 1]["wait"].as_f64().unwrap() >= 60.);
        assert_eq!(
            steps[down + 2],
            json!({"mouse":{"kind":"up","steps":1,"button":"left","click_count":1,"delay_ms":0}})
        );
        for expected in [
            json!({"focus":"#q"}),
            json!({"inputGuard":{"begin":"17"}}),
            json!({"wait":13}),
        ] {
            assert!(steps.contains(&expected), "{result}");
        }
        let typed = steps
            .iter()
            .find(|step| step.get("type").is_some())
            .unwrap();
        assert_eq!(typed["type"], "17");
        assert_eq!(typed["keyTiming"].as_array().unwrap().len(), 2);
        for timing in typed["keyTiming"].as_array().unwrap() {
            assert!(timing["delay"].as_f64().unwrap() >= 0.);
            assert!((39.9..90.1).contains(&timing["dwell"].as_f64().unwrap()));
        }
        let press = steps
            .iter()
            .find(|step| step.get("press").is_some())
            .unwrap();
        assert_eq!(press["press"], "Enter");
        assert!((39.9..90.1).contains(&press["keyDwell"].as_f64().unwrap()));
        assert_eq!(steps.last(), Some(&json!({"blur":true})));
    }

    #[test]
    fn native_plan_keeps_default_offsets_and_explicit_coordinates() {
        let result = plan(
            json!([
                {"move":{"toX":4,"toY":5}}, {"move":{}},
                {"move":{"toX":6}}, {"move":{"toY":7}},
                {"move":{"selector":"#q","toX":8}},
                {"move":{"selector":"#q","toY":9}},
                {"type":""},{"wait":0},{"wait":-1},{"click":true}
            ]),
            json!({}),
        )
        .unwrap();
        let steps = result.as_array().unwrap();
        let delay = steps[0]["wait"].as_f64().unwrap();
        assert!((300.0..800.0).contains(&delay));
        assert_eq!(
            steps[1],
            json!({"mouse":{"kind":"move","x":0,"y":0,"steps":1,"button":"left","click_count":1,"delay_ms":0}})
        );
        for (x, y) in [(4, 5), (0, 0), (6, 0), (0, 7)] {
            assert!(steps.contains(&json!({"mouse":{"kind":"move","x":x,"y":y,"steps":1,"button":"left","click_count":1,"delay_ms":0}})));
        }
        assert!(steps.iter().all(|step| step
            .get("wait")
            .is_none_or(|value| value.as_f64().unwrap() > 0.)));
    }

    #[test]
    fn native_plan_rejects_unsupported_or_missing_targets() {
        for step in [
            json!({"focus":true}),
            json!({"click":""}),
            json!({"click":"#missing"}),
            json!({"focus":null}),
            json!({"move":{"selector":"#missing"}}),
            json!({"unknown":1}),
        ] {
            assert!(plan(json!([step]), json!({"startDelay":0,"startJitter":0})).is_err());
        }
        let result = plan(json!([]), json!({"startDelay":null,"startJitter":null})).unwrap();
        assert_eq!(
            result.as_array().unwrap().last(),
            Some(&json!({"blur":true}))
        );
    }

    #[tokio::test]
    async fn native_human_input_null_options_and_failed_edit_keep_truthful_results() {
        let mut session = crate::Session::new();
        session.load("https://input.test/", "<input id=q readonly>");
        let result = super::super::call_tool(
            &mut session,
            "human_interact",
            &json!({"steps":[],"startDelay":null,"startJitter":null,"startX":null,"startY":null}),
        )
        .await
        .unwrap();
        assert_eq!(result["completed"], true);
        let error = super::super::call_tool(
            &mut session,
            "human_interact",
            &json!({"steps":[{"focus":"#q"},{"type":"x"}],"startDelay":0,"startJitter":0}),
        )
        .await
        .unwrap_err();
        assert!(error.contains("editable"), "{error}");
    }

    #[tokio::test]
    async fn native_human_shared_render_preserves_script_boundaries_and_errors() {
        let mut session = crate::Session::new();
        let base = "https://input.test/";
        let html = "<body>before</body>";
        session.load(base, html);
        let boundary = turbo_surf_render::SCRIPT_BOUNDARY;
        let source=format!(" {boundary} document.body.setAttribute('data-first','yes'); {boundary} Promise.resolve().then(()=>document.body.setAttribute('data-last','yes'))");
        for await_final in [false, true] {
            let rendered = session
                .render_script_with_completion(html, base, &source, await_final)
                .await
                .unwrap();
            assert!(rendered.contains("data-first=\"yes\""), "{rendered}");
            assert!(rendered.contains("data-last=\"yes\""), "{rendered}");
        }
        let source=format!("throw new Error('script boundary stopped');{boundary}document.body.setAttribute('data-wrong','yes')");
        let error = session
            .render_script_with_completion(html, base, &source, false)
            .await
            .unwrap_err();
        assert!(error.contains("script boundary stopped"), "{error}");
    }
}
