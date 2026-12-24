//! Host dialog controls stay usable while guest JavaScript is paused.
use crate::Session;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use turbo_surf_render::{AuxiliaryPageEventLog, DialogBroker, DialogReply};

#[derive(Clone)]
pub struct DialogControl {
    broker: DialogBroker,
    pages: AuxiliaryPageEventLog,
    prefix: String,
    selected: String,
    addresses: crate::target_address::AddressState,
}

impl DialogControl {
    pub(crate) fn new(
        broker: DialogBroker,
        pages: AuxiliaryPageEventLog,
        prefix: String,
        selected: String,
    ) -> Self {
        Self {
            broker,
            pages,
            prefix,
            selected,
            addresses: Default::default(),
        }
    }

    fn with_addresses(mut self, addresses: crate::target_address::AddressState) -> Self {
        self.addresses = addresses;
        self
    }

    fn owner(&self, args: &Value) -> Result<String, String> {
        if args.get("frame").is_some() || args.get("document_generation").is_some() {
            return Err("Dialog controls address a Page, not a document or child frame".into());
        }
        let target = optional_string(args, "target")?.unwrap_or(&self.selected);
        let target = self.addresses.resolve_id(target)?;
        let native = target
            .strip_prefix(&self.prefix)
            .ok_or("Unknown retained Page ID")?;
        let id = native
            .parse::<u64>()
            .map_err(|_| "Unknown retained Page ID")?;
        if id.to_string() != native {
            return Err("Unknown retained Page ID".into());
        }
        let page = self.pages.info(native).ok_or("Unknown retained Page ID")?;
        if page.closed {
            return Err("Dialog target closed".into());
        }
        Ok(native.into())
    }

    pub fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        let owner = self.owner(args)?;
        match name {
            "dialog_configure" => {
                let enabled = boolean(args, "enabled", None)?;
                if boolean(args, "context_wide", Some(false))? {
                    self.broker.configure_context(enabled)?;
                } else {
                    self.broker.configure(&owner, enabled)?;
                }
                Ok(json!({"configured":true}))
            }
            "dialog_respond" => {
                let id = dialog_id(args)?;
                let accepted = boolean(args, "accepted", None)?;
                let prompt_text =
                    optional_string(args, "prompt_text")?.map(|text| text.encode_utf16().collect());
                self.broker.respond(
                    &owner,
                    id,
                    DialogReply {
                        accepted,
                        prompt_text,
                    },
                )?;
                Ok(json!({"responded":true}))
            }
            "dialog_cancel" => {
                self.broker.cancel_owner(&owner);
                Ok(json!({"canceled":true}))
            }
            "dialog_pending" => self.pending(&owner, boolean(args, "context_wide", Some(false))?),
            _ => Err("Unknown dialog tool".into()),
        }
    }

    fn pending(&self, owner: &str, context_wide: bool) -> Result<Value, String> {
        let requests = self.broker.pending_requests()?;
        let mut dialogs = Vec::new();
        for request in requests {
            if !context_wide && request.owner != owner {
                continue;
            }
            let kind = match request.kind {
                turbo_surf_render::DialogKind::Alert => "alert",
                turbo_surf_render::DialogKind::Confirm => "confirm",
                turbo_surf_render::DialogKind::Prompt => "prompt",
                turbo_surf_render::DialogKind::BeforeUnload => "beforeunload",
            };
            dialogs.push(json!({
                "id":request.id.to_string(),"target":format!("{}{}",self.prefix,request.owner),
                "type":kind,"messageUnits":request.message,"defaultValueUnits":request.default_value
            }));
        }
        Ok(json!({"dialogs":dialogs}))
    }
}

fn boolean(args: &Value, key: &str, default: Option<bool>) -> Result<bool, String> {
    match args.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
        None => default.ok_or_else(|| format!("Missing boolean argument '{key}'")),
    }
}

fn optional_string<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    let Some(value) = args.get(key) else {
        return Ok(None);
    };
    let value = value
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    if value.len() > 1024 * 1024 {
        return Err(format!("{key} exceeds 1 MiB"));
    }
    Ok(Some(value))
}

fn dialog_id(args: &Value) -> Result<u64, String> {
    let source = optional_string(args, "dialog")?.ok_or("Missing dialog ID")?;
    let id = source.parse::<u64>().map_err(|_| "Invalid dialog ID")?;
    if id == 0 || id.to_string() != source {
        return Err("Invalid dialog ID".into());
    }
    Ok(id)
}

pub fn handles(name: &str) -> bool {
    matches!(
        name,
        "dialog_configure" | "dialog_pending" | "dialog_respond" | "dialog_cancel"
    )
}

/// Snapshot this before borrowing Session for a possibly paused guest action.
#[derive(Clone, Default)]
pub struct DialogAccess {
    root: Option<DialogControl>,
    named: BTreeMap<String, Option<DialogControl>>,
}

impl Session {
    pub fn dialog_access(&self) -> DialogAccess {
        DialogAccess {
            root: self.live.as_ref().map(|live| {
                live.dialog_control()
                    .with_addresses(self.target_address.clone())
            }),
            named: self
                .named_sessions
                .iter()
                .map(|(name, session)| {
                    (
                        name.clone(),
                        session.live.as_ref().map(|live| {
                            live.dialog_control()
                                .with_addresses(session.target_address.clone())
                        }),
                    )
                })
                .collect(),
        }
    }
}

impl DialogAccess {
    pub fn call(&self, name: &str, args: &Value) -> Result<Value, String> {
        crate::network_config::validate_tool(name, args)?;
        let selected = match optional_string(args, "session_name")? {
            Some(name) => self.named.get(name).ok_or("unknown session")?,
            None => &self.root,
        };
        selected
            .as_ref()
            .ok_or("No retained Page; call create_page first")?
            .call(name, args)
    }

    /// Only these host controls may bypass a busy mutable session operation.
    pub fn rpc(&self, request: &Value) -> Option<Value> {
        let id = request.get("id")?;
        if request["method"] != "tools/call" {
            return None;
        }
        let name = request["params"]["name"].as_str()?;
        if !handles(name) {
            return None;
        }
        let empty = json!({});
        let args = match request["params"].get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(value @ Value::Object(_)) => value,
            Some(_) => {
                return Some(
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"tools/call: 'arguments' must be an object"}}),
                )
            }
        };
        let result = crate::output_policy::tool_result(
            self.call(name, args),
            crate::output_policy::Origin::Unavailable(
                "Busy control output may include multiple or historical origins".into(),
            ),
        );
        let result = match result {
            Ok(result) => result,
            Err(error) => return Some(crate::err(id.clone(), -32603, &error)),
        };
        Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
    }
}

pub(super) fn schemas(list: &mut Vec<Value>) {
    for (name, description, extra, required) in [
        ("dialog_configure", "Enable or disable manual native dialog handling. Unhandled beforeunload prompts auto-accept; other dialogs auto-dismiss. context_wide applies to future Pages too. beforeunload coverage remains bounded; see BEFOREUNLOAD.md.", json!({"enabled":{"type":"boolean"},"context_wide":{"type":"boolean","default":false}}), json!(["enabled"])),
        ("dialog_pending", "Read pending native dialog IDs without entering the paused isolate. UTF-16 messageUnits/defaultValueUnits preserve exact page text. At most 65536 message/default UTF-16 units per read; larger metadata rejects and dialog_cancel can release it. context_wide includes other retained Pages.", json!({"context_wide":{"type":"boolean","default":false}}), json!([])),
        ("dialog_respond", "Accept or dismiss one pending native dialog exactly once. accepted:false dismisses. Omitted prompt_text preserves the page's prompt default.", json!({"dialog":{"type":"string"},"accepted":{"type":"boolean"},"prompt_text":{"type":"string","maxLength":1048576}}), json!(["dialog","accepted"])),
        ("dialog_cancel", "Abort this Page's pending dialog channel, releasing paused JavaScript with an error. Future dialogs on this Page remain canceled. Use dialog_respond accepted:false for a normal dismissal.", json!({}), json!([])),
    ] {
        let mut properties=json!({"session_name":{"type":"string"},"target":{"type":"string"}});
        properties.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        list.push(json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}}));
    }
}

#[cfg(test)]
#[path = "dialog_tools_tests.rs"]
mod tests;
