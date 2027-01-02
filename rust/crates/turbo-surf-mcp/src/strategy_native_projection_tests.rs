use super::*;

#[test]
fn native_projection_preserves_real_failure_and_provenance_fields_instead_of_silent_success() {
    let report = json!({
        "accesses":[{"target":"navigator","prop":"userAgent"}],
        "shim_needed":[],"reads":{"records":[{"source":3}],"sources":[3],"unattributedReads":0},
        "sources":[{"id":3,"compiled":true,"evaluated":false}],
        "budget":{"decoded_source_bytes":15,"fatal_reason":null},
        "execution":"native-document","partial":true,
        "unsupported":["module completion is not certified"],"errors":["actual source failure"],
        "completeScriptExecutionVerified":false,
        "context":{"execution":"native-document","cookieEffects":"isolated-discarded","liveStateImported":false}
    });
    let projected = reads(report.clone());
    for key in [
        "reads",
        "sources",
        "budget",
        "execution",
        "partial",
        "unsupported",
        "errors",
        "completeScriptExecutionVerified",
        "context",
    ] {
        assert_eq!(projected[key], report[key], "missing or rewritten {key}");
    }
    let mut session = Session::new();
    session.load("https://projection.test/","<main>Actual selected document has enough useful content for one static observation.</main>");
    let flow = Flow {
        fetched: inspect(&session, 200).unwrap(),
        rendered: None,
        replayed: None,
        steps: Vec::new(),
        env: Some(projected),
    };
    let output = output(&session, flow).unwrap();
    assert_eq!(
        output["environmentReadContext"]["samePageOriginAndFingerprint"],
        true
    );
    assert_eq!(
        output["environmentReadContext"]["completeScriptExecutionVerified"],
        false
    );
    assert_eq!(output["environmentReads"]["errors"], report["errors"]);
    assert_eq!(output["environmentReads"]["partial"], true);
}
