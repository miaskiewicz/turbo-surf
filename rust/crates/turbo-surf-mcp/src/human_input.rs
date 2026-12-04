//! Plan guest-visible motion, then dispatch only through the private input device.
use serde_json::Value;
use turbo_surf_render::PageSession;

pub(super) async fn run(
    page: &mut PageSession,
    steps: &Value,
    options: &Value,
) -> Result<(), String> {
    let input = serde_json::json!([{"human":{"steps":steps,"options":options}}]);
    Box::pin(page.input(&input)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
