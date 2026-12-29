//! Bounded native preparation work before source text is copied by the binding.
use crate::runtime::diagnostic::Seed;
use turbo_dom_browser_env::host_internals::{Handle, Tree};
struct Work {
    bytes: usize,
    nodes: usize,
    byte_limit: usize,
    node_limit: usize,
    error: Option<&'static str>,
}
impl Work {
    fn add_bytes(&mut self, bytes: usize) -> bool {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > self.byte_limit {
            self.error = Some("Diagnostic script preparation work exceeds 4 MiB");
        }
        self.error.is_some()
    }
    fn visit(&mut self) -> bool {
        self.nodes = self.nodes.saturating_add(1);
        if self.nodes > self.node_limit {
            self.error = Some("Diagnostic script preparation exceeds 65536 child visits");
        }
        self.error.is_some()
    }
    fn text(&mut self, text: &str) -> bool {
        // Reject a huge scalar view before scanning its UTF-16 encoding.
        if self.add_bytes(text.len()) {
            return true;
        }
        self.add_bytes(text.encode_utf16().count().saturating_mul(2))
    }
}
pub(super) fn charge(seed: &Seed, tree: &Tree, handle: Handle) -> Result<(), String> {
    seed.budget().check()?;
    let (byte_limit, node_limit) = seed.preparation_remaining();
    let mut work = Work {
        bytes: 0,
        nodes: 0,
        byte_limit,
        node_limit,
        error: None,
    };
    for (name, value) in tree.local_attributes(handle) {
        if work.add_bytes(name.len()) || work.add_bytes(value.len()) {
            break;
        }
    }
    if work.error.is_none() {
        let _ = tree.any_child(handle, |node| {
            if work.visit() {
                return true;
            }
            if matches!(tree.node_type_id(node), 3 | 4) {
                if let Some(text) = tree.character_data(node) {
                    return work.text(&text);
                }
            }
            false
        });
    }
    if let Some(error) = work.error {
        return Err(seed.budget().fail(error));
    }
    seed.charge_preparation_nodes(work.nodes)?;
    seed.charge_preparation(work.bytes)
}
#[cfg(test)]
#[path = "diagnostic_preparation_tests.rs"]
mod tests;
