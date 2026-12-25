//! Task controls use owned host handles while a mutable session action waits.
use crate::{background_tasks::Access, json, Value};
use std::collections::BTreeMap;

pub struct TaskAccess {
    pub(super) enabled: bool,
    pub(super) owners: Vec<Access>,
}

fn formatted(result: Result<Value, String>) -> Result<Value, String> {
    crate::output_policy::tool_result(
        result,
        crate::output_policy::Origin::Unavailable(
            "Background host task result has no document source".into(),
        ),
    )
}

impl TaskAccess {
    fn listing(&self, params: &Value) -> Result<Value, String> {
        let cursor = params
            .get("cursor")
            .map(|value| {
                value
                    .as_str()
                    .filter(|value| value.len() <= 256)
                    .ok_or("Invalid task cursor")
            })
            .transpose()?;
        if cursor.is_some_and(|id| {
            id.is_empty() || !self.owners.iter().any(|owner| owner.get(id).is_ok())
        }) {
            return Err("Invalid or expired task cursor".into());
        }
        let mut selected = BTreeMap::new();
        for owner in &self.owners {
            if !owner.is_open() {
                continue;
            }
            let page = owner.list(None)?;
            for task in page["tasks"]
                .as_array()
                .ok_or("Invalid task registry page")?
            {
                let id = task["taskId"].as_str().ok_or("Invalid task registry ID")?;
                if cursor.is_some_and(|cursor| id <= cursor) {
                    continue;
                }
                selected.insert(id.to_owned(), task.clone());
                if selected.len() > 33 {
                    selected.pop_last();
                }
            }
        }
        let more = selected.len() > 32;
        if more {
            selected.pop_last();
        }
        let next = more.then(|| selected.last_key_value().unwrap().0.clone());
        let mut page = json!({"tasks":selected.into_values().collect::<Vec<_>>()});
        if let Some(next) = next {
            page["nextCursor"] = json!(next);
        }
        Ok(page)
    }

    pub async fn rpc(&self, request: &Value) -> Option<Value> {
        let method = request.get("method")?.as_str()?;
        if !["tasks/get", "tasks/list", "tasks/result", "tasks/cancel"].contains(&method) {
            return None;
        }
        let id = request.get("id")?.clone();
        if !self.enabled {
            return Some(crate::err(
                id,
                -32601,
                "MCP task support was not negotiated",
            ));
        }
        let empty = json!({});
        let params = request.get("params").unwrap_or(&empty);
        if !params.is_object() {
            return Some(crate::err(id, -32602, "Task parameters must be an object"));
        }
        if method == "tasks/list" {
            return Some(match self.listing(params) {
                Ok(value) => crate::ok(id, value),
                Err(error) => crate::err(id, -32602, &error),
            });
        }
        let task_id = params.get("taskId").and_then(Value::as_str);
        if let Some(owner) = task_id.and_then(|id| self.owners.iter().find(|owner| owner.owns(id)))
        {
            return owner.rpc(request, formatted).await;
        }
        Some(crate::err(id, -32602, "Task not found or expired"))
    }

    pub async fn busy_rpc(&self, request: &Value) -> Option<Value> {
        // A second waiting result must queue so task cancellation stays readable.
        if request["method"] == "tasks/result" {
            return None;
        }
        self.rpc(request).await
    }
}

#[cfg(test)]
#[path = "task_access_tests.rs"]
mod tests;
