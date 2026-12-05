//! Keep real host timer queues visible to Deno's module deadlock detection.
use deno_core::{op2, v8, ExternalOpsTracker, JsRuntime};
use std::{cell::Cell, rc::Rc};

struct TimerTasks {
    tracker: ExternalOpsTracker,
    pending: Cell<bool>,
}

impl TimerTasks {
    fn set(&self, pending: bool) {
        if self.pending.replace(pending) == pending {
            return;
        }
        if pending {
            self.tracker.ref_op();
        } else {
            self.tracker.unref_op();
        }
    }
}

impl Drop for TimerTasks {
    fn drop(&mut self) {
        self.set(false);
    }
}

pub(crate) fn retire(context: v8::Local<v8::Context>) {
    context.remove_slot::<TimerTasks>();
}

#[op2(fast)]
pub(crate) fn op_timer_queue_pending(
    scope: &mut v8::PinScope,
    document: v8::Local<v8::Object>,
    pending: bool,
) {
    let context = document.get_creation_context(scope).unwrap();
    if crate::runtime::native_frame_is_retired(context)
        || context
            .get_slot::<crate::runtime::private_boundary::Infrastructure>()
            .is_some()
    {
        return;
    }
    let tasks = context.get_slot::<TimerTasks>().unwrap_or_else(|| {
        let tasks = Rc::new(TimerTasks {
            tracker: JsRuntime::op_state_from(scope)
                .borrow()
                .external_ops_tracker
                .clone(),
            pending: Cell::new(false),
        });
        context.set_slot(tasks.clone());
        tasks
    });
    tasks.set(pending);
}
