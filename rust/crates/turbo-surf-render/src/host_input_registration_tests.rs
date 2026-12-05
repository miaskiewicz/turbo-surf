//! Driver publication must survive real isolate interruption without partial replacement.
use super::*;

#[test]
fn interrupted_registration_preserves_the_previous_driver_and_can_recover() {
    const NAME: &str = "runtime::host_input_registration_tests::interrupted_registration_preserves_the_previous_driver_and_can_recover";
    if !std::env::args().any(|argument| argument == NAME) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    ensure_platform();
    let mut runtime = JsRuntime::new(Default::default());
    let callbacks = runtime
        .execute_script(
            "callbacks.js",
            "[() => 'input', () => 'cancel', () => 'cursor', () => 'pointer', () => 'reconcile']",
        )
        .unwrap();
    deno_core::scope!(scope, runtime);
    let context = scope.get_current_context();
    let callbacks = v8::Local::<v8::Array>::try_from(v8::Local::new(scope, callbacks)).unwrap();
    let callbacks = std::array::from_fn(|index| {
        v8::Local::<v8::Function>::try_from(callbacks.get_index(scope, index as u32).unwrap())
            .unwrap()
    });
    scope.terminate_execution();
    register_host_input_driver(scope, callbacks);
    assert!(context.get_slot::<HostInputDriver>().is_none());
    scope.cancel_terminate_execution();
    register_host_input_driver(scope, callbacks);
    let original = context.get_slot::<HostInputDriver>().unwrap();
    assert_driver(
        scope,
        &original,
        callbacks,
        ["input", "cancel", "cursor", "pointer", "reconcile"],
    );
    let reversed = [
        callbacks[4],
        callbacks[3],
        callbacks[2],
        callbacks[1],
        callbacks[0],
    ];
    scope.terminate_execution();
    register_host_input_driver(scope, reversed);
    assert!(Rc::ptr_eq(
        &original,
        &context.get_slot::<HostInputDriver>().unwrap()
    ));
    scope.cancel_terminate_execution();
    register_host_input_driver(scope, reversed);
    let replacement = context.get_slot::<HostInputDriver>().unwrap();
    assert!(!Rc::ptr_eq(&original, &replacement));
    assert_driver(
        scope,
        &replacement,
        reversed,
        ["reconcile", "pointer", "cursor", "cancel", "input"],
    );
}

fn assert_driver<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    driver: &HostInputDriver,
    expected: [v8::Local<'s, v8::Function>; 5],
    outputs: [&str; 5],
) {
    let callbacks = [
        &driver.input,
        &driver.cancel,
        &driver.initialize_cursor,
        &driver.pointer,
        &driver.reconcile,
    ];
    for ((callback, expected), output) in callbacks.into_iter().zip(expected).zip(outputs) {
        let callback = callback.to_local(scope).unwrap();
        assert_eq!(callback, expected);
        let receiver = v8::undefined(scope).into();
        let actual = callback.call(scope, receiver, &[]).unwrap();
        assert_eq!(actual.to_rust_string_lossy(scope), output);
    }
}
