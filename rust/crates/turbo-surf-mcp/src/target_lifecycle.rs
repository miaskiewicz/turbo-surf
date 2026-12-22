//! Actor-owned target discovery, waits and history. No numeric alias creates a new owner.
use super::*;
use crate::target_tools::{Command, Popup};

fn native_id(prefix: &str, id: &str) -> Result<u64, String> {
    let raw = id.strip_prefix(prefix).ok_or("Unknown retained Page ID")?;
    let native = raw.parse::<u64>().map_err(|_| "Unknown retained Page ID")?;
    if native.to_string() != raw {
        return Err("Unknown retained Page ID".into());
    }
    Ok(native)
}
fn bounded_event(mut event: Value, prefix: &str) -> Value {
    for key in ["target", "sourcePage", "openerPage"] {
        if let Some(id) = event[key].as_str() {
            event[key] = format!("{prefix}{id}").into();
        }
    }
    for key in ["url", "previousUrl"] {
        if let Some(text) = event[key].as_str().filter(|text| text.len() > 512) {
            let mut end = 512;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            let (short, bytes) = (text[..end].to_owned(), text.len());
            event[key] = short.into();
            event[format!("{key}OriginalBytes")] = json!(bytes);
        }
    }
    event
}
impl Owner {
    fn lifecycle_budget(&mut self, deadline: Instant) -> Result<(), String> {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("Target command timed out")?;
        self.page
            .set_command_budget_ms(remaining.as_millis().max(1) as u64)
    }
    fn known_target(&self, id: &str) -> Result<u64, String> {
        let native = native_id(&self.prefix, id)?;
        self.page
            .auxiliary_event_log()
            .info(&native.to_string())
            .ok_or("Unknown retained Page ID")?;
        Ok(native)
    }
    fn lifecycle_state(&mut self, drain: bool) -> Result<Value, String> {
        let log = self.page.auxiliary_event_log();
        let events = if drain {
            log.take()
                .into_iter()
                .map(|event| {
                    bounded_event(
                        serde_json::to_value(event).expect("native lifecycle event serializes"),
                        &self.prefix,
                    )
                })
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        let targets = self.targets()?;
        let result = json!({"revision":log.revision().to_string(),"capability":log.capability(),"root":log.root().map(|id|format!("{}{id}",self.prefix)),"targets":targets["targets"],"events":events,"overflowed":log.overflowed(),"closed":log.is_closed()});
        if result.to_string().len() > MAX_HTML {
            return Err("Lifecycle metadata exceeds 16 MiB".into());
        }
        Ok(result)
    }
    pub(super) async fn target_command(
        &mut self,
        address: Address,
        command: Command,
        deadline: Instant,
    ) -> Result<Value, String> {
        self.lifecycle_budget(deadline)?;
        match command {
            Command::State { drain } => {
                self.observe_targets(deadline).await?;
                self.lifecycle_state(drain)
            }
            Command::Wait { revision } => self.wait_lifecycle(revision, deadline).await,
            Command::Popup(filter) => self.wait_popup(filter, deadline).await,
            Command::Adopt => {
                let document = self.document(&address)?;
                let document = self.progress(document, false, deadline).await?;
                self.document_snapshot(&document)
            }
            Command::Configure {
                context_wide,
                source,
            } => {
                let target = if context_wide {
                    None
                } else {
                    Some(self.document(&address)?.page_id())
                };
                self.page
                    .configure_guest_target_bootstrap(target, &source)?;
                Ok(
                    json!({"configured":true,"context_wide":context_wide,"future_documents_only":true,"bytes":source.len()}),
                )
            }
            Command::History => self.target_history(address, deadline).await,
        }
    }
    async fn wait_lifecycle(&mut self, revision: u64, deadline: Instant) -> Result<Value, String> {
        if revision > self.page.auxiliary_event_log().revision() {
            return Err("Lifecycle revision is from the future".into());
        }
        loop {
            self.lifecycle_budget(deadline)?;
            self.observe_targets(deadline).await?;
            let log = self.page.auxiliary_event_log();
            if log.revision() != revision || log.is_closed() {
                return self.lifecycle_state(false);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    async fn wait_popup(&mut self, filter: Popup, deadline: Instant) -> Result<Value, String> {
        let opener = filter
            .opener
            .as_deref()
            .map(|id| self.known_target(id))
            .transpose()?;
        let excluded = filter
            .exclude
            .iter()
            .map(|id| self.known_target(id))
            .collect::<Result<Vec<_>, _>>()?;
        loop {
            self.lifecycle_budget(deadline)?;
            self.observe_targets(deadline).await?;
            let log = self.page.auxiliary_event_log();
            let matches = log
                .pages()
                .into_iter()
                .filter(|page| {
                    popup_matches(page, self.root, opener, &excluded, filter.url.as_deref())
                })
                .collect::<Vec<_>>();
            match matches.as_slice() {
                [page] => {
                    return Ok(
                        json!({"target":format!("{}{}",self.prefix,page.target),"url":page.url,"revision":log.revision().to_string(),"selected":false}),
                    )
                }
                [] => {}
                _ => {
                    return Err(
                        "More than one live popup matches; narrow opener, url or exclude".into(),
                    )
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    async fn target_history(
        &mut self,
        address: Address,
        deadline: Instant,
    ) -> Result<Value, String> {
        let follow = address.frame.is_none() && address.document_generation.is_none();
        let mut document = self.document(&address)?;
        loop {
            self.lifecycle_budget(deadline)?;
            document = self.progress(document, follow, deadline).await?;
            match self.page.document_history_metadata(&document) {
                Ok(history) => {
                    let result = json!({"scope":{"target":self.id(document.page_id()),"frame":self.frame_id(document.token()),"document_generation":document.generation()},"history":history});
                    if result.to_string().len() > MAX_HTML {
                        return Err("History metadata exceeds 16 MiB".into());
                    }
                    return Ok(result);
                }
                Err(error)
                    if error == "Native history mutation is awaiting private acknowledgement" => {}
                Err(error) => return Err(error),
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}
fn popup_matches(
    page: &turbo_surf_render::AuxiliaryPageInfo,
    root: u64,
    opener: Option<u64>,
    excluded: &[u64],
    url: Option<&str>,
) -> bool {
    let Ok(id) = page.target.parse::<u64>() else {
        return false;
    };
    !page.closed
        && id != root
        && !excluded.contains(&id)
        && opener
            .is_none_or(|opener| page.opener_page.as_deref() == Some(opener.to_string().as_str()))
        && url.is_none_or(|url| page.url == url)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_ids_and_bounded_events_preserve_scope_and_report_truncation() {
        assert_eq!(native_id("page-2-", "page-2-7").unwrap(), 7);
        for bad in ["page-1-7", "page-2-07", "page-2-", "page-2-x"] {
            assert!(native_id("page-2-", bad).is_err());
        }
        let unchanged = json!({"kind":"closed","target":"7"});
        assert_eq!(
            bounded_event(unchanged, "p-"),
            json!({"kind":"closed","target":"p-7"})
        );
        let value = bounded_event(
            json!({"target":"7","sourcePage":"8","openerPage":"9","url":"é".repeat(300),"previousUrl":"short"}),
            "p-",
        );
        assert_eq!(value["urlOriginalBytes"], 600);
        assert_eq!(value["url"].as_str().unwrap().len(), 512);
        assert_eq!(value["previousUrl"], "short");
        assert_eq!(value["sourcePage"], "p-8");
        assert_eq!(value["openerPage"], "p-9");
        let value = bounded_event(json!({"url":format!("x{}","é".repeat(300))}), "p-");
        assert_eq!(value["url"].as_str().unwrap().len(), 511);
    }
    #[test]
    fn popup_predicates_are_explicit_for_root_closed_opener_exclusion_and_url() {
        let mut page = turbo_surf_render::AuxiliaryPageInfo {
            target: "2".into(),
            source: None,
            source_page: Some("1".into()),
            opener_page: Some("1".into()),
            url: "about:blank".into(),
            closed: false,
        };
        assert!(popup_matches(&page, 1, None, &[], None));
        assert!(popup_matches(&page, 1, Some(1), &[], Some("about:blank")));
        assert!(!popup_matches(&page, 2, None, &[], None));
        assert!(!popup_matches(&page, 1, Some(9), &[], None));
        assert!(!popup_matches(&page, 1, None, &[2], None));
        assert!(!popup_matches(&page, 1, None, &[], Some("other")));
        page.closed = true;
        assert!(!popup_matches(&page, 1, None, &[], None));
        page.closed = false;
        page.target = "invalid".into();
        assert!(!popup_matches(&page, 1, None, &[], None));
    }
}
