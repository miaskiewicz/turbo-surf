//! Owner-scoped WebTransport resources. Reads pull from QUIC; no unbounded queues.
use super::window_origin;
use deno_core::{op2, v8, OpState, ToJsBuffer};
use deno_error::JsErrorBox;
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use tokio::sync::{watch, Mutex};
use web_transport_quinn::{RecvStream, SendStream, Session, SessionError, WebTransportError};
#[path = "web_transport_client.rs"]
mod client;

const MAX_SESSIONS: usize = 32;
const MAX_STREAMS: usize = 256;
const CHUNK_SIZE: usize = 65536;
type State = Rc<RefCell<OpState>>;
type ReadSlot = Rc<Stream<RecvStream>>;
type WriteSlot = Rc<Stream<SendStream>>;

struct Stream<T> {
    value: Mutex<T>,
    stop: watch::Sender<Option<u32>>,
}
impl<T> Stream<T> {
    fn new(value: T) -> Rc<Self> {
        Rc::new(Self {
            value: Mutex::new(value),
            stop: watch::channel(None).0,
        })
    }
}
struct Transport {
    owner: v8::Weak<v8::Context>,
    options: client::ConnectOptions,
    network: turbo_surf_core::network_conditions::NetworkConditions,
    origin: String,
    connection: RefCell<Option<Session>>,
    local_close: RefCell<Option<CloseInfo>>,
    cancelled: watch::Sender<bool>,
    reads: RefCell<HashMap<u32, ReadSlot>>,
    writes: RefCell<HashMap<u32, WriteSlot>>,
    next: RefCell<u32>,
}
impl Transport {
    fn connection(&self) -> Result<Session, JsErrorBox> {
        self.connection.borrow().clone().ok_or_else(gone)
    }
    fn cancel(&self) {
        self.cancelled.send_replace(true);
        if let Some(session) = self.connection.borrow().as_ref() {
            session.close(0, b"");
        }
        self.reads.borrow_mut().clear();
        self.writes.borrow_mut().clear();
    }
    fn add(&self, send: Option<SendStream>, recv: Option<RecvStream>) -> Result<u32, JsErrorBox> {
        if *self.cancelled.borrow() {
            return Err(gone());
        }
        if self.reads.borrow().len()
            + self.writes.borrow().len()
            + usize::from(send.is_some())
            + usize::from(recv.is_some())
            > MAX_STREAMS
        {
            return Err(JsErrorBox::generic("WebTransport stream limit reached"));
        }
        let mut next = self.next.borrow_mut();
        *next = next.checked_add(1).ok_or_else(gone)?;
        if let Some(send) = send {
            self.writes.borrow_mut().insert(*next, Stream::new(send));
        }
        if let Some(recv) = recv {
            self.reads.borrow_mut().insert(*next, Stream::new(recv));
        }
        Ok(*next)
    }
}
impl Drop for Transport {
    fn drop(&mut self) {
        self.cancel();
    }
}
#[derive(Default)]
struct Transports {
    next: u32,
    entries: HashMap<u32, Rc<Transport>>,
}
fn table(state: &mut OpState) -> &mut Transports {
    if !state.has::<Transports>() {
        state.put(Transports::default());
    }
    state.borrow_mut::<Transports>()
}
fn gone() -> JsErrorBox {
    JsErrorBox::generic("WebTransport session is closed")
}
fn error(error: impl std::fmt::Display) -> JsErrorBox {
    JsErrorBox::generic(error.to_string())
}
fn get(state: &State, id: u32) -> Result<Rc<Transport>, JsErrorBox> {
    table(&mut state.borrow_mut())
        .entries
        .get(&id)
        .cloned()
        .ok_or_else(gone)
}
pub(super) fn retire_context(scope: &mut v8::PinScope, context: v8::Local<v8::Context>) {
    let state = deno_core::JsRuntime::op_state_from(scope);
    let mut state = state.borrow_mut();
    let Some(table) = state.try_borrow_mut::<Transports>() else {
        return;
    };
    table.entries.retain(|_, entry| {
        let keep = entry.owner.to_local(scope) != Some(context);
        if !keep {
            entry.cancel();
        }
        keep
    });
}
#[op2(reentrant)]
pub(super) fn op_wt_start<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    state: &mut OpState,
    document: v8::Local<'s, v8::Object>,
    #[serde] options: client::ConnectOptions,
) -> Result<u32, JsErrorBox> {
    let context = document.get_creation_context(scope).ok_or_else(gone)?;
    let origin = window_origin(scope, context);
    let network = state
        .borrow::<turbo_surf_core::request_context::ClientHints>()
        .network_conditions();
    turbo_surf_core::network_policy::check_with_access(&options.url, Some(&network.access()))
        .map_err(error)?;
    let table = table(state);
    if table.entries.len() >= MAX_SESSIONS {
        return Err(JsErrorBox::generic("WebTransport session limit reached"));
    }
    table.next = table.next.checked_add(1).ok_or_else(gone)?;
    table.entries.insert(
        table.next,
        Rc::new(Transport {
            owner: v8::Weak::new(scope, context),
            options,
            network,
            origin,
            connection: RefCell::new(None),
            local_close: RefCell::new(None),
            cancelled: watch::channel(false).0,
            reads: RefCell::new(HashMap::new()),
            writes: RefCell::new(HashMap::new()),
            next: RefCell::new(0),
        }),
    );
    Ok(table.next)
}
#[derive(serde::Serialize)]
pub(super) struct Ready {
    protocol: String,
    maximum: usize,
}
#[op2]
#[serde]
pub(super) async fn op_wt_ready(state: Rc<RefCell<OpState>>, id: u32) -> Result<Ready, JsErrorBox> {
    let transport = get(&state, id)?;
    let mut cancel = transport.cancelled.subscribe();
    if *cancel.borrow() {
        table(&mut state.borrow_mut()).entries.remove(&id);
        return Err(gone());
    }
    if let Err(denied) = turbo_surf_core::network_policy::check_with_access(
        &transport.options.url,
        Some(&transport.network.access()),
    )
    .and_then(|_| transport.network.check().map_err(str::to_owned))
    {
        table(&mut state.borrow_mut()).entries.remove(&id);
        return Err(error(denied));
    }
    let result = tokio::select! { biased;
        _ = cancel.changed() => Err(gone()),
        result = tokio::time::timeout(std::time::Duration::from_secs(10), client::connect(&transport.options, &transport.origin)) => result.map_err(error).and_then(|result| result.map_err(error)),
    };
    let session = match result {
        Ok(session) => session,
        Err(error) => {
            table(&mut state.borrow_mut()).entries.remove(&id);
            return Err(error);
        }
    };
    let ready = Ready {
        protocol: session.protocol().unwrap_or_default().into(),
        maximum: session.max_datagram_size(),
    };
    *transport.connection.borrow_mut() = Some(session);
    Ok(ready)
}
#[derive(Clone, serde::Serialize)]
pub(super) struct CloseInfo {
    code: u32,
    reason: String,
}
#[op2]
#[serde]
pub(super) async fn op_wt_closed(
    state: Rc<RefCell<OpState>>,
    id: u32,
) -> Result<CloseInfo, JsErrorBox> {
    let transport = get(&state, id)?;
    let result = transport.connection()?.closed().await;
    table(&mut state.borrow_mut()).entries.remove(&id);
    match result {
        SessionError::WebTransportError(WebTransportError::Closed(code, reason)) => {
            Ok(CloseInfo { code, reason })
        }
        SessionError::ConnectionError(
            web_transport_quinn::quinn::ConnectionError::LocallyClosed,
        ) => transport.local_close.borrow().clone().ok_or_else(gone),
        error_value => Err(error(error_value)),
    }
}
#[op2(fast)]
pub(super) fn op_wt_close(state: &mut OpState, id: u32, code: u32, #[string] reason: &str) {
    if let Some(transport) = table(state).entries.get(&id) {
        if let Some(session) = transport.connection.borrow().as_ref() {
            if session.close_reason().is_none() {
                let mut local = transport.local_close.borrow_mut();
                let close = local.get_or_insert_with(|| CloseInfo {
                    code,
                    reason: reason.into(),
                });
                session.close(close.code, close.reason.as_bytes());
            }
        } else {
            transport.cancel();
        }
    }
}
#[op2]
pub(super) async fn op_wt_stream(
    state: Rc<RefCell<OpState>>,
    id: u32,
    kind: u32,
) -> Result<u32, JsErrorBox> {
    let transport = get(&state, id)?;
    let session = transport.connection()?;
    let (send, recv) = match kind {
        0 => {
            let (send, recv) = session.open_bi().await.map_err(error)?;
            (Some(send), Some(recv))
        }
        1 => (Some(session.open_uni().await.map_err(error)?), None),
        2 => {
            let (send, recv) = session.accept_bi().await.map_err(error)?;
            (Some(send), Some(recv))
        }
        3 => (None, Some(session.accept_uni().await.map_err(error)?)),
        _ => {
            return Err(JsErrorBox::type_error(
                "Invalid WebTransport stream operation",
            ))
        }
    };
    transport.add(send, recv)
}
#[derive(serde::Serialize)]
pub(super) struct ReadResult {
    bytes: Option<ToJsBuffer>,
    code: Option<u32>,
}
#[op2]
#[serde]
pub(super) async fn op_wt_read(
    state: Rc<RefCell<OpState>>,
    id: u32,
    stream: u32,
) -> Result<ReadResult, JsErrorBox> {
    let transport = get(&state, id)?;
    let slot = transport
        .reads
        .borrow()
        .get(&stream)
        .cloned()
        .ok_or_else(gone)?;
    let mut stop = slot.stop.subscribe();
    let mut recv = slot.value.lock().await;
    let mut bytes = vec![0; CHUNK_SIZE];
    let result = tokio::select! { biased;
        code = async { stop.wait_for(|code| code.is_some()).await.map(|code| (*code).unwrap_or(0)).unwrap_or(0) } => { let _ = recv.stop(code); return Ok(ReadResult { bytes: None, code: None }); },
        result = recv.read(&mut bytes) => result,
    };
    match result {
        Ok(Some(length)) => {
            bytes.truncate(length);
            Ok(ReadResult {
                bytes: Some(bytes.into()),
                code: None,
            })
        }
        Ok(None) => {
            transport.reads.borrow_mut().remove(&stream);
            Ok(ReadResult {
                bytes: None,
                code: None,
            })
        }
        Err(web_transport_quinn::ReadError::Reset(code)) => {
            transport.reads.borrow_mut().remove(&stream);
            Ok(ReadResult {
                bytes: None,
                code: Some(code),
            })
        }
        Err(error_value) => {
            transport.reads.borrow_mut().remove(&stream);
            Err(error(error_value))
        }
    }
}
#[derive(serde::Serialize)]
pub(super) struct WriteResult {
    code: Option<u32>,
}
#[op2]
#[serde]
pub(super) async fn op_wt_write(
    state: Rc<RefCell<OpState>>,
    id: u32,
    stream: u32,
    #[buffer(copy)] bytes: Vec<u8>,
) -> Result<WriteResult, JsErrorBox> {
    if bytes.len() > CHUNK_SIZE {
        return Err(JsErrorBox::range_error(
            "WebTransport write chunk exceeds 65536 bytes",
        ));
    }
    let transport = get(&state, id)?;
    let slot = transport
        .writes
        .borrow()
        .get(&stream)
        .cloned()
        .ok_or_else(gone)?;
    let mut stop = slot.stop.subscribe();
    let mut send = slot.value.lock().await;
    let result = tokio::select! { biased;
        code = async { stop.wait_for(|code| code.is_some()).await.map(|code| (*code).unwrap_or(0)).unwrap_or(0) } => { let _ = send.reset(code); return Err(gone()); },
        result = send.write_all(&bytes) => result,
    };
    match result {
        Ok(()) => Ok(WriteResult { code: None }),
        Err(web_transport_quinn::WriteError::Stopped(code)) => {
            transport.writes.borrow_mut().remove(&stream);
            Ok(WriteResult { code: Some(code) })
        }
        Err(error_value) => {
            transport.writes.borrow_mut().remove(&stream);
            Err(error(error_value))
        }
    }
}
#[op2]
pub(super) async fn op_wt_finish(
    state: Rc<RefCell<OpState>>,
    id: u32,
    stream: u32,
) -> Result<(), JsErrorBox> {
    let transport = get(&state, id)?;
    let slot = transport
        .writes
        .borrow_mut()
        .remove(&stream)
        .ok_or_else(gone)?;
    let result = slot.value.lock().await.finish().map_err(error);
    result
}
#[op2(fast)]
pub(super) fn op_wt_stop(state: &mut OpState, id: u32, stream: u32, write: bool, code: u32) {
    let Some(transport) = table(state).entries.get(&id) else {
        return;
    };
    if write {
        if let Some(slot) = transport.writes.borrow_mut().remove(&stream) {
            slot.stop.send_replace(Some(code));
            if let Ok(mut send) = slot.value.try_lock() {
                let _ = send.reset(code);
            };
        }
    } else if let Some(slot) = transport.reads.borrow_mut().remove(&stream) {
        slot.stop.send_replace(Some(code));
        if let Ok(mut recv) = slot.value.try_lock() {
            let _ = recv.stop(code);
        };
    }
}
#[op2]
#[buffer]
pub(super) async fn op_wt_datagram_read(
    state: Rc<RefCell<OpState>>,
    id: u32,
) -> Result<Vec<u8>, JsErrorBox> {
    let session = get(&state, id)?.connection()?;
    Ok(session.read_datagram().await.map_err(error)?.to_vec())
}
#[op2(fast)]
pub(super) fn op_wt_datagram_write(
    state: &mut OpState,
    id: u32,
    #[buffer] bytes: &[u8],
) -> Result<(), JsErrorBox> {
    let transport = table(state).entries.get(&id).ok_or_else(gone)?;
    transport
        .connection()?
        .send_datagram(bytes.to_vec().into())
        .map_err(error)
}

#[cfg(test)]
#[path = "web_transport_native_tests.rs"]
mod tests;
