//! Scoped automation handles over the actual native document, never HTML indexes.
use super::*;
use std::collections::{BTreeSet, VecDeque};
use std::time::Instant;

struct Budget {
    deadline: Instant,
    canceled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Budget {
    fn check(&self) -> Result<(), String> {
        if self.canceled.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Native locator command canceled".into());
        }
        if Instant::now() >= self.deadline {
            return Err("Native locator command timed out".into());
        }
        Ok(())
    }
}
use turbo_dom_browser_env::host_internals as host;
use turbo_dom_parser::rtdom::{tree::Handle, Tree};

struct Leases(RefCell<VecDeque<Vec<u32>>>);

fn namespace_call<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    name: &str,
    args: &[v8::Local<'s, v8::Value>],
) -> Result<v8::Local<'s, v8::Value>, String> {
    let namespace = crate::browser_env::engine_namespace(scope)
        .ok_or("Native locator namespace unavailable")?;
    let name = v8::String::new(scope, name).ok_or("Native locator name allocation failed")?;
    let function = namespace
        .get(scope, name.into())
        .and_then(|value| v8::Local::<v8::Function>::try_from(value).ok())
        .ok_or("Native locator handle service unavailable")?;
    function
        .call(scope, namespace.into(), args)
        .ok_or_else(|| "Native locator node is disposed, foreign, or unavailable".into())
}

fn validate_records(tree: &Tree, records: &[(u32, serde_json::Value)]) -> Result<(), String> {
    if records.len() > 256 {
        return Err("Native locator exceeds 256 nodes".into());
    }
    let mut bytes = 0;
    for (raw, row) in records {
        let node = Handle::from_raw(*raw);
        if !tree.is_live(node) || tree.node_type_id(node) != 1 || !host::is_connected(tree, node) {
            return Err("Native locator callback returned an unavailable element".into());
        }
        if !row.is_object() {
            return Err("Native locator metadata must be an object".into());
        }
        bytes += row.to_string().len();
        if bytes > 65536 {
            return Err("Native locator metadata exceeds 65536 bytes".into());
        }
    }
    Ok(())
}

fn retain_records<'s, A>(
    scope: &mut v8::PinScope<'s, '_>,
    context: v8::Local<'s, v8::Context>,
    records: Vec<(u32, serde_json::Value)>,
    budget: &Budget,
    admit: A,
    protected: Option<&BTreeSet<u32>>,
) -> Result<serde_json::Value, String>
where
    A: FnOnce(&serde_json::Value) -> Result<(), String>,
{
    let owner = context.global(scope);
    let mut ids = Vec::new();
    let mut rows = Vec::new();
    for (raw, mut row) in records {
        let retained = budget
            .check()
            .and_then(|_| {
                let node = host::wrap(scope, Handle::from_raw(raw));
                namespace_call(scope, "remoteHandleRetain", &[owner.into(), node.into()])
            })
            .and_then(|value| {
                value
                    .uint32_value(scope)
                    .ok_or("Invalid native locator handle".into())
            });
        let id = match retained {
            Ok(id) => id,
            Err(error) => {
                for id in ids {
                    crate::remote_handles::dispose(scope, id);
                }
                return Err(error);
            }
        };
        ids.push(id);
        row["key"] = serde_json::json!(id.to_string());
        rows.push(row);
    }
    let result = serde_json::json!(rows);
    if let Err(error) = admit(&result).and_then(|_| budget.check()) {
        for id in ids {
            crate::remote_handles::dispose(scope, id);
        }
        return Err(error);
    }
    let leases = context.get_slot::<Leases>().unwrap_or_else(|| {
        let leases = Rc::new(Leases(Default::default()));
        context.set_slot(leases.clone());
        leases
    });
    let mut leases = leases.0.borrow_mut();
    if let Some(protected) = protected {
        leases.retain(|lease| {
            if lease.iter().any(|id| protected.contains(id)) {
                return true;
            }
            for id in lease {
                crate::remote_handles::dispose(scope, *id);
            }
            false
        });
    }
    leases.push_back(ids);
    if protected.is_none() && leases.len() > 8 {
        for id in leases.pop_front().unwrap() {
            crate::remote_handles::dispose(scope, id);
        }
    }
    Ok(result)
}

impl PageSession {
    /// A trusted callback matches the selected native tree; its nodes stay in that realm.
    pub fn capture_locator_nodes<F>(
        &mut self,
        handle: &DocumentHandle,
        deadline: Instant,
        locate: F,
    ) -> Result<serde_json::Value, String>
    where
        F: FnOnce(&Tree) -> Result<Vec<(u32, serde_json::Value)>, String>,
    {
        self.capture_locator_nodes_admitted(handle, deadline, locate, |_| Ok(()))
    }

    /// Admit the complete response before committing or pruning any handle lease.
    pub fn capture_locator_nodes_admitted<F, A>(
        &mut self,
        handle: &DocumentHandle,
        deadline: Instant,
        locate: F,
        admit: A,
    ) -> Result<serde_json::Value, String>
    where
        F: FnOnce(&Tree) -> Result<Vec<(u32, serde_json::Value)>, String>,
        A: FnOnce(&serde_json::Value) -> Result<(), String>,
    {
        self.capture_locator_nodes_transaction(handle, deadline, locate, admit, None)
    }

    /// Keep the caller's admitted refs until its next request acknowledges delivery.
    pub fn capture_locator_nodes_protected<F, A>(
        &mut self,
        handle: &DocumentHandle,
        deadline: Instant,
        protected: &BTreeSet<u32>,
        locate: F,
        admit: A,
    ) -> Result<serde_json::Value, String>
    where
        F: FnOnce(&Tree) -> Result<Vec<(u32, serde_json::Value)>, String>,
        A: FnOnce(&serde_json::Value) -> Result<(), String>,
    {
        if protected.len() > 2048 {
            return Err("Native locator protects at most 2048 handles".into());
        }
        self.capture_locator_nodes_transaction(handle, deadline, locate, admit, Some(protected))
    }

    fn capture_locator_nodes_transaction<F, A>(
        &mut self,
        handle: &DocumentHandle,
        deadline: Instant,
        locate: F,
        admit: A,
        protected: Option<&BTreeSet<u32>>,
    ) -> Result<serde_json::Value, String>
    where
        F: FnOnce(&Tree) -> Result<Vec<(u32, serde_json::Value)>, String>,
        A: FnOnce(&serde_json::Value) -> Result<(), String>,
    {
        let budget = Budget {
            deadline,
            canceled: input_runs::command_cancel_flag(&self.rt.op_state().borrow()),
        };
        budget.check()?;
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        v8::tc_scope!(let scope,scope);
        if let (Some(protected), Some(leases)) = (protected, context.get_slot::<Leases>()) {
            let count = leases
                .0
                .borrow()
                .iter()
                .filter(|lease| lease.iter().any(|id| protected.contains(id)))
                .count();
            if count > 8 {
                return Err("Native locator protects at most 8 admitted batches".into());
            }
        }

        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Native locator document unavailable")?;
        let _document = host::enter_document_of(scope, document);
        let records = host::with_tree(|tree| {
            let records = locate(tree)?;
            budget.check()?;
            validate_records(tree, &records)?;
            Ok::<_, String>(records)
        })
        .ok_or("Native locator document retired")??;
        budget.check()?;
        retain_records(scope, context, records, &budget, admit, protected)
    }

    /// Check both the owning realm and current physical document before using a ref.
    pub fn locator_node_is_connected(
        &mut self,
        handle: &DocumentHandle,
        id: u32,
    ) -> Result<bool, String> {
        let _activation = self.rt.activation_key().enter();
        let selected = input_documents::resolve(&mut self.rt, handle)?;
        deno_core::scope!(scope, self.rt);
        let context = v8::Local::new(scope, selected);
        let scope = &mut v8::ContextScope::new(scope, context);
        v8::tc_scope!(let scope,scope);
        let owner = context.global(scope);
        let id = v8::Integer::new_from_unsigned(scope, id);
        let node = namespace_call(scope, "remoteHandleGet", &[id.into(), owner.into()])?;
        let node =
            v8::Local::<v8::Object>::try_from(node).map_err(|_| "Native locator is not a node")?;
        let document = context
            .get_slot::<ActiveDocument>()
            .and_then(|active| active.0.to_local(scope))
            .ok_or("Native locator document unavailable")?;
        let native = host::handle_of(scope, node).ok_or("Native locator is not a node")?;
        if host::document_id_of(scope, node) != host::document_id_of(scope, document) {
            return Ok(false);
        }
        let _document = host::enter_document_of(scope, document);
        host::with_tree(|tree| host::is_connected(tree, native))
            .ok_or("Native locator document retired".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(5)
    }

    #[test]
    fn callback_validation_checks_count_metadata_and_native_node_bounds() {
        let tree = Tree::parse("<button>Go</button>");
        let raw = tree.query_selector("button").unwrap().raw();
        assert!(validate_records(&tree, &[]).is_ok());
        assert!(validate_records(&tree, &[(raw, json!({}))]).is_ok());
        assert!(validate_records(&tree, &vec![(raw, json!({})); 257]).is_err());
        assert!(validate_records(&tree, &[(u32::MAX, json!({}))]).is_err());
        assert!(validate_records(&tree, &[(tree.root().raw(), json!({}))]).is_err());
        assert!(validate_records(&tree, &[(raw, json!(null))]).is_err());
        assert!(validate_records(&tree, &[(raw, json!({"x":"x".repeat(65536)}))]).is_err());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_service_failure_releases_partial_retains_and_wrong_values_reject() {
        let mut page = PageSession::open(
            "<button>A</button><button>B</button>",
            "https://locator.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let document = page.documents(root).unwrap().remove(0);
        let count = page
            .read_in_document(&document, "return __tsNs.remoteHandleCount();")
            .unwrap();
        page.read_in_document(&document,"__tsNs.savedRetain=__tsNs.remoteHandleRetain;__tsNs.retains=0;__tsNs.remoteHandleRetain=(owner,value)=>{if(++__tsNs.retains===2)throw Error('retain failure');return __tsNs.savedRetain(owner,value)};return true;").unwrap();
        let error = page
            .capture_locator_nodes(&document, deadline(), |tree| {
                Ok(tree
                    .query_selector_all("button")
                    .iter()
                    .map(|node| (node.raw(), json!({})))
                    .collect())
            })
            .unwrap_err();
        assert!(error.contains("unavailable"));
        assert_eq!(
            page.read_in_document(
                &document,
                "__tsNs.remoteHandleRetain=__tsNs.savedRetain;return __tsNs.remoteHandleCount();"
            )
            .unwrap(),
            count
        );
        page.read_in_document(
            &document,
            "__tsNs.savedGet=__tsNs.remoteHandleGet;__tsNs.remoteHandleGet=()=>42;return true;",
        )
        .unwrap();
        assert!(page
            .locator_node_is_connected(&document, 1)
            .unwrap_err()
            .contains("not a node"));
        page.read_in_document(&document, "__tsNs.remoteHandleGet=()=>({});return true;")
            .unwrap();
        assert!(page
            .locator_node_is_connected(&document, 1)
            .unwrap_err()
            .contains("not a node"));
        page.read_in_document(
            &document,
            "__tsNs.remoteHandleGet=__tsNs.savedGet;__tsNs.remoteHandleRetain=null;return true;",
        )
        .unwrap();
        assert!(page
            .capture_locator_nodes(&document, deadline(), |tree| Ok(vec![(
                tree.query_selector("button").unwrap().raw(),
                json!({})
            )]))
            .unwrap_err()
            .contains("service unavailable"));
        page.read_in_document(
            &document,
            "__tsNs.remoteHandleRetain=__tsNs.savedRetain;return true;",
        )
        .unwrap();
        assert!(page
            .capture_locator_nodes(&document, deadline(), |tree| Ok(vec![(
                tree.query_selector("button").unwrap().raw(),
                json!({})
            )]))
            .is_ok());
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn canceled_delivery_preserves_admitted_refs_until_acknowledged_replacement() {
        let mut page = PageSession::open(
            "<button style='width:30px'>Keep</button>",
            "https://locator.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let document = page
            .documents(root)
            .unwrap()
            .into_iter()
            .find(|doc| doc.is_main_frame())
            .unwrap();
        let locate = |tree: &Tree| {
            Ok(vec![(
                tree.query_selector("button").unwrap().raw(),
                json!({}),
            )])
        };
        let mut protected = BTreeSet::new();
        let mut admitted = VecDeque::new();
        for _ in 0..8 {
            let response = page
                .capture_locator_nodes_protected(&document, deadline(), &protected, locate, |_| {
                    Ok(())
                })
                .unwrap();
            let id = response[0]["key"].as_str().unwrap().parse::<u32>().unwrap();
            admitted.push_back(id);
            protected.insert(id);
        }
        let oldest = admitted[0];
        let canceled = page
            .capture_locator_nodes_protected(&document, deadline(), &protected, locate, |_| Ok(()))
            .unwrap();
        let orphan = canceled[0]["key"].as_str().unwrap().parse::<u32>().unwrap();
        let (delivery, receiver) = tokio::sync::oneshot::channel();
        drop(receiver);
        assert!(delivery.send(canceled).is_err());
        assert!(page.locator_node_is_connected(&document, oldest).unwrap());
        assert_eq!(
            page.read_in_document(
                &document,
                &format!(
                    "return __tsNs.remoteHandleGet({oldest},window).getBoundingClientRect().width;"
                )
            )
            .unwrap(),
            "30"
        );
        let bounded = page
            .read_in_document(&document, "return __tsNs.remoteHandleCount();")
            .unwrap();
        let accepted = page
            .capture_locator_nodes_protected(&document, deadline(), &protected, locate, |_| Ok(()))
            .unwrap();
        assert!(page.locator_node_is_connected(&document, orphan).is_err());
        assert_eq!(
            page.read_in_document(&document, "return __tsNs.remoteHandleCount();")
                .unwrap(),
            bounded
        );
        protected.remove(&admitted.pop_front().unwrap());
        protected.insert(accepted[0]["key"].as_str().unwrap().parse().unwrap());
        let acknowledged = page
            .capture_locator_nodes_protected(&document, deadline(), &protected, locate, |_| Ok(()))
            .unwrap();
        assert!(page.locator_node_is_connected(&document, oldest).is_err());
        assert!(page
            .locator_node_is_connected(&document, admitted[0])
            .unwrap());
        let last = acknowledged[0]["key"].as_str().unwrap().parse().unwrap();
        let mut overprotected = protected.clone();
        overprotected.insert(last);
        assert!(page
            .capture_locator_nodes_protected(&document, deadline(), &overprotected, locate, |_| Ok(
                ()
            ))
            .unwrap_err()
            .contains("8 admitted batches"));
        assert!(page
            .capture_locator_nodes_protected(
                &document,
                deadline(),
                &(0..2049).collect(),
                locate,
                |_| Ok(())
            )
            .unwrap_err()
            .contains("2048 handles"));
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn failed_admission_keeps_native_leases_and_disposes_provisional_handles() {
        let mut page = PageSession::open(
            "<button>Keep</button>",
            "https://locator.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let document = page
            .documents(root)
            .unwrap()
            .into_iter()
            .find(|doc| doc.is_main_frame())
            .unwrap();
        let locate = |tree: &Tree| {
            Ok(vec![(
                tree.query_selector("button").unwrap().raw(),
                json!({}),
            )])
        };
        let first = page
            .capture_locator_nodes(&document, deadline(), locate)
            .unwrap();
        let id = first[0]["key"].as_str().unwrap().parse().unwrap();
        for _ in 1..8 {
            page.capture_locator_nodes(&document, deadline(), locate)
                .unwrap();
        }
        let count = page
            .read_in_document(&document, "return __tsNs.remoteHandleCount();")
            .unwrap();
        let error = page
            .capture_locator_nodes_admitted(&document, deadline(), locate, |_| {
                Err("response rejected".into())
            })
            .unwrap_err();
        assert_eq!(error, "response rejected");
        assert!(page.locator_node_is_connected(&document, id).unwrap());
        assert_eq!(
            page.read_in_document(&document, "return __tsNs.remoteHandleCount();")
                .unwrap(),
            count
        );
        let error = page
            .capture_locator_nodes_admitted(
                &document,
                Instant::now() + std::time::Duration::from_millis(100),
                locate,
                |_| {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(error.contains("timed out"));
        assert!(page.locator_node_is_connected(&document, id).unwrap());
        assert_eq!(
            page.read_in_document(&document, "return __tsNs.remoteHandleCount();")
                .unwrap(),
            count
        );
        let canceled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        page.set_command_cancel_flag(canceled.clone());
        let error = page
            .capture_locator_nodes_admitted(&document, deadline(), locate, |_| {
                canceled.store(true, std::sync::atomic::Ordering::Release);
                Ok(())
            })
            .unwrap_err();
        canceled.store(false, std::sync::atomic::Ordering::Release);
        assert!(error.contains("canceled"));
        assert!(page.locator_node_is_connected(&document, id).unwrap());
        assert_eq!(
            page.read_in_document(&document, "return __tsNs.remoteHandleCount();")
                .unwrap(),
            count
        );
        page.capture_locator_nodes(&document, deadline(), locate)
            .unwrap();
        assert!(page.locator_node_is_connected(&document, id).is_err());
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn native_handles_bind_real_identity_and_survive_unrelated_reads_until_eviction() {
        let mut page=PageSession::open("<button id=a>Original</button><button id=b>Peer</button><iframe srcdoc='<button>Child</button>'></iframe>","https://locator.test/","","",5000).await.unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let documents = page.documents(root).unwrap();
        let main = documents.iter().find(|doc| doc.is_main_frame()).unwrap();
        let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
        let captured = page
            .capture_locator_nodes(main, deadline(), |tree| {
                Ok(vec![(
                    tree.query_selector("#a").unwrap().raw(),
                    json!({"text":"Original"}),
                )])
            })
            .unwrap();
        let id = captured[0]["key"].as_str().unwrap().parse().unwrap();
        assert!(page.locator_node_is_connected(main, id).unwrap());
        assert!(page.locator_node_is_connected(child, id).is_err());
        page.read_in_document(main, "return document.body.textContent;")
            .unwrap();
        assert!(page.locator_node_is_connected(main, id).unwrap());
        assert!(page
            .capture_locator_nodes(main, deadline(), |_| Err("callback rejected".into()))
            .is_err());
        page.eval_in_document(main, "document.querySelector('#a').remove();true")
            .await
            .unwrap();
        assert!(!page.locator_node_is_connected(main, id).unwrap());
        for _ in 0..8 {
            page.capture_locator_nodes(main, deadline(), |_| Ok(vec![]))
                .unwrap();
        }
        assert!(page.locator_node_is_connected(main, id).is_err());
        assert!(page.locator_node_is_connected(main, u32::MAX).is_err());
        let current = page
            .capture_locator_nodes(main, deadline(), |tree| {
                Ok(vec![(tree.query_selector("#b").unwrap().raw(), json!({}))])
            })
            .unwrap();
        let current_id = current[0]["key"].as_str().unwrap().parse().unwrap();
        assert!(page.locator_node_is_connected(main, current_id).unwrap());
        assert!(!page.close_target(root).unwrap());
        assert!(page
            .capture_locator_nodes(main, deadline(), |_| Ok(vec![]))
            .is_err());
        assert!(page.locator_node_is_connected(main, current_id).is_err());
        page.close();
    }
}

#[cfg(test)]
mod budget_and_adoption_tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(5)
    }

    #[test]
    fn budgets_distinguish_expiry_and_cancellation() {
        let canceled = Arc::new(AtomicBool::new(false));
        assert!(Budget {
            deadline: deadline(),
            canceled: canceled.clone()
        }
        .check()
        .is_ok());
        assert!(Budget {
            deadline: Instant::now(),
            canceled: canceled.clone()
        }
        .check()
        .unwrap_err()
        .contains("timed out"));
        canceled.store(true, Ordering::Release);
        assert!(Budget {
            deadline: deadline(),
            canceled
        }
        .check()
        .unwrap_err()
        .contains("canceled"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn adoption_cannot_retarget_a_ref_to_a_foreign_document_handle() {
        let mut page = PageSession::open(
            "<button id=root>Root</button><iframe srcdoc='<button id=move>Move</button>'></iframe>",
            "https://locator.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let documents = page.documents(root).unwrap();
        let main = documents.iter().find(|doc| doc.is_main_frame()).unwrap();
        let child = documents.iter().find(|doc| !doc.is_main_frame()).unwrap();
        let captured = page
            .capture_locator_nodes(child, deadline(), |tree| {
                Ok(vec![(
                    tree.query_selector("button").unwrap().raw(),
                    json!({}),
                )])
            })
            .unwrap();
        let id = captured[0]["key"].as_str().unwrap().parse().unwrap();
        assert!(page.locator_node_is_connected(child, id).unwrap());
        page.eval_in_document(main,"const moved=document.querySelector('iframe').contentDocument.querySelector('#move');document.body.appendChild(document.adoptNode(moved));true").await.unwrap();
        assert!(!page.locator_node_is_connected(child, id).unwrap());
        assert!(page.locator_node_is_connected(main, id).is_err());
        page.close();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_or_canceled_matching_adds_no_native_handles() {
        let mut page = PageSession::open(
            "<button>Match</button>",
            "https://locator.test/",
            "",
            "",
            5000,
        )
        .await
        .unwrap();
        let root = page.auxiliary_root_id().unwrap();
        let document = page.documents(root).unwrap().remove(0);
        let count = page
            .read_in_document(&document, "return __tsNs.remoteHandleCount();")
            .unwrap();
        let error = page
            .capture_locator_nodes(
                &document,
                Instant::now() + std::time::Duration::from_millis(2),
                |tree| {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                    Ok(vec![(
                        tree.query_selector("button").unwrap().raw(),
                        json!({}),
                    )])
                },
            )
            .unwrap_err();
        assert!(error.contains("timed out"));
        let flag = Arc::new(AtomicBool::new(false));
        page.set_command_cancel_flag(flag.clone());
        assert!(page
            .capture_locator_nodes(&document, deadline(), |tree| {
                flag.store(true, Ordering::Release);
                Ok(vec![(
                    tree.query_selector("button").unwrap().raw(),
                    json!({}),
                )])
            })
            .unwrap_err()
            .contains("canceled"));
        assert_eq!(
            page.read_in_document(&document, "return __tsNs.remoteHandleCount();")
                .unwrap(),
            count
        );
        flag.store(false, Ordering::Release);
        page.read_in_document(&document,"__tsNs.savedRetain=__tsNs.remoteHandleRetain;__tsNs.remoteHandleRetain=(owner,value)=>{const end=Date.now()+5;while(Date.now()<end){};return __tsNs.savedRetain(owner,value)};return true;").unwrap();
        assert!(page
            .capture_locator_nodes(
                &document,
                Instant::now() + std::time::Duration::from_millis(2),
                |tree| Ok(vec![(
                    tree.query_selector("button").unwrap().raw(),
                    json!({})
                )])
            )
            .unwrap_err()
            .contains("timed out"));
        assert_eq!(
            page.read_in_document(
                &document,
                "__tsNs.remoteHandleRetain=__tsNs.savedRetain;return __tsNs.remoteHandleCount();"
            )
            .unwrap(),
            count
        );
        page.close();
    }
}
