//! Trusted document-scoped performance observations, without event-loop work.
use super::*;

impl PageSession {
    /// Read bounded host observations, unaffected by public performance prototypes.
    pub fn performance_in_document(
        &mut self,
        document: &DocumentHandle,
        max_resources: usize,
    ) -> Result<serde_json::Value, String> {
        if max_resources > 256 {
            return Err("max_resources must be at most 256".into());
        }
        let encoded = self.read_in_document(
            document,
            &format!("return __tsNs.performanceSnapshot({max_resources});"),
        )?;
        let text: String = serde_json::from_str(&encoded)
            .map_err(|error| format!("Invalid performance snapshot envelope: {error}"))?;
        if text.len() > 2_200_000 {
            return Err("Performance snapshot exceeds its byte budget".into());
        }
        serde_json::from_str(&text)
            .map_err(|error| format!("Invalid performance snapshot: {error}"))
    }
}

#[cfg(test)]
#[path = "performance_snapshot_tests.rs"]
mod tests;
