use super::*;
fn membership() -> host::NativeTopLayerMembership {
    host::NativeTopLayerMembership {
        modal_dialogs: vec![],
        popovers: vec![],
        fullscreen: vec![],
        tracked_order: None,
        truncated: false,
        membership_complete: false,
        cross_kind_order_available: false,
        backdrop_evidence_available: false,
        paint_order_available: false,
    }
}
#[test]
fn layer_capture_hit_policy_preserves_explicit_native_capability_boundaries() {
    let mut value = membership();
    assert!(layer_membership_hit_policy(&value).is_ok());
    value.modal_dialogs.push(Handle::from_raw(3));
    assert!(layer_membership_hit_policy(&value).is_ok());
    value.popovers.push(Handle::from_raw(4));
    assert!(layer_membership_hit_policy(&value)
        .unwrap_err()
        .contains("not certified"));
    value.popovers.clear();
    value.fullscreen.push(Handle::from_raw(5));
    assert!(layer_membership_hit_policy(&value).is_err());
    value.paint_order_available = true;
    assert!(layer_membership_hit_policy(&value).is_ok());
    value.truncated = true;
    assert!(layer_membership_hit_policy(&value)
        .unwrap_err()
        .contains("bound"));
}
