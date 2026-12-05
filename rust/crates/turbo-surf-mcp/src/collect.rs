//! Resumable MCP collection (#550): harvest items from paginated or virtualized
//! lists over a retained Page.
//!
//! The tool reads items matching a caller selector, dedups them by a
//! caller-selected key, then advances the live document one step at a time —
//! either by the native scroll from #535 (a trusted wheel over the retained
//! Page from #523) or by clicking an explicit pagination control — until an
//! items / steps / time limit is hit, the list stops making progress, or the
//! pagination control is exhausted. It returns the new items, the stop reason
//! and, when more may remain, an opaque continuation cursor scoped to the live
//! Page so a later call resumes without re-emitting what it already returned.
//!
//! Every read and advance routes through [`LiveCommand`] on the retained owner;
//! there is no static tier (the no-JS path cannot scroll or run handlers), so
//! `retained_tools` rejects the tool until `create_page` opens a Page.
use crate::retained::LiveCommand;
use crate::Session;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::Instant;

/// Cursor wire version. A cursor from another version is rejected rather than
/// silently reinterpreted.
const CURSOR_VERSION: u8 = 1;
/// Per-item text cap so one huge row cannot blow the payload.
const TEXT_CAP: usize = 2048;

const MAX_ITEMS_DEFAULT: u64 = 200;
const MAX_ITEMS_CAP: u64 = 5_000;
const MAX_STEPS_DEFAULT: u64 = 50;
const MAX_STEPS_CAP: u64 = 1_000;
const MAX_MS_DEFAULT: u64 = 10_000;
const MAX_MS_CAP: u64 = 60_000;
const DEFAULT_SCROLL_DELTA: f64 = 600.0;
/// Milliseconds to let the page settle after an advance so deferred scroll
/// handlers and microtask work (virtualized re-renders, async page loads) run
/// before the next read.
const SETTLE_MS: u64 = 32;

/// Which element value identifies an item for deduplication.
enum KeySource {
    /// Trimmed `textContent` (the default).
    Text,
    /// Raw `innerHTML`.
    Html,
    /// A named attribute, falling back to trimmed text when the element lacks it.
    Attr(String),
}

/// How the tool reveals more items between reads.
enum Advance {
    /// Native wheel scroll (#535) by a fixed vertical delta.
    Scroll { delta_y: f64 },
    /// Click an explicit next/more control; absence or a disabled control ends
    /// the collection.
    Paginate { selector: String },
}

struct Config {
    item_selector: String,
    key: KeySource,
    advance: Advance,
    max_items: usize,
    max_steps: u64,
    max_ms: u128,
}

/// Why the collection loop stopped.
#[derive(Clone, Copy)]
enum StopReason {
    MaxItems,
    MaxSteps,
    MaxTime,
    NoProgress,
    Exhausted,
}

impl StopReason {
    fn as_str(self) -> &'static str {
        match self {
            StopReason::MaxItems => "max_items",
            StopReason::MaxSteps => "max_steps",
            StopReason::MaxTime => "max_time",
            StopReason::NoProgress => "no_progress",
            StopReason::Exhausted => "exhausted",
        }
    }

    /// Only mid-collection stops (a limit) leave work to resume; an exhausted
    /// control or a stalled list is terminal.
    fn resumable(self) -> bool {
        matches!(
            self,
            StopReason::MaxItems | StopReason::MaxSteps | StopReason::MaxTime
        )
    }
}

/// The opaque continuation cursor: the Page scope plus every key already seen
/// and the running step count, so a resume dedups and keeps its budget.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    v: u8,
    scope: String,
    seen: Vec<String>,
    steps: u64,
}

impl Cursor {
    fn decode(value: &Value) -> Result<Cursor, String> {
        let text = value.as_str().ok_or("cursor must be a string")?;
        let cursor: Cursor =
            serde_json::from_str(text).map_err(|error| format!("invalid cursor: {error}"))?;
        if cursor.v != CURSOR_VERSION {
            return Err(format!("unsupported cursor version {}", cursor.v));
        }
        Ok(cursor)
    }

    fn encode(scope: &str, seen: &[String], steps: u64) -> Value {
        // Serializing a String/Vec<String> record never fails.
        json!(serde_json::to_string(&Cursor {
            v: CURSOR_VERSION,
            scope: scope.to_owned(),
            seen: seen.to_owned(),
            steps,
        })
        .expect("cursor serializes"))
    }
}

fn bounded(args: &Value, key: &str, default: u64, min: u64, cap: u64) -> Result<u64, String> {
    match args.get(key) {
        None => Ok(default),
        Some(value) => {
            let number = value
                .as_u64()
                .ok_or_else(|| format!("{key} must be an unsigned integer"))?;
            if number < min || number > cap {
                Err(format!("{key} must be between {min} and {cap}"))
            } else {
                Ok(number)
            }
        }
    }
}

fn parse_key(args: &Value) -> Result<KeySource, String> {
    let Some(key) = args.get("key") else {
        return Ok(KeySource::Text);
    };
    let object = key.as_object().ok_or("key must be an object")?;
    let source = object
        .get("source")
        .and_then(Value::as_str)
        .ok_or("key.source must be a string")?;
    match source {
        "text" => Ok(KeySource::Text),
        "html" => Ok(KeySource::Html),
        "attr" => {
            let name = object
                .get("attr")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty())
                .ok_or("key.attr must be a non-empty string when key.source is \"attr\"")?;
            Ok(KeySource::Attr(name.to_owned()))
        }
        other => Err(format!(
            "key.source must be \"text\", \"html\" or \"attr\", not {other:?}"
        )),
    }
}

fn parse_advance(args: &Value) -> Result<Advance, String> {
    let Some(advance) = args.get("advance") else {
        return Ok(Advance::Scroll {
            delta_y: DEFAULT_SCROLL_DELTA,
        });
    };
    let object = advance.as_object().ok_or("advance must be an object")?;
    let mode = object
        .get("mode")
        .and_then(Value::as_str)
        .ok_or("advance.mode must be a string")?;
    match mode {
        "scroll" => {
            let delta_y = match object.get("delta_y") {
                None => DEFAULT_SCROLL_DELTA,
                Some(value) => {
                    let delta = value.as_f64().ok_or("advance.delta_y must be a number")?;
                    if !(delta.is_finite() && delta > 0.0) {
                        return Err("advance.delta_y must be a positive number".into());
                    }
                    delta
                }
            };
            Ok(Advance::Scroll { delta_y })
        }
        "paginate" => {
            let selector = object
                .get("selector")
                .and_then(Value::as_str)
                .filter(|selector| !selector.is_empty())
                .ok_or("advance.selector is required when advance.mode is \"paginate\"")?;
            Ok(Advance::Paginate {
                selector: selector.to_owned(),
            })
        }
        other => Err(format!(
            "advance.mode must be \"scroll\" or \"paginate\", not {other:?}"
        )),
    }
}

impl Config {
    fn parse(args: &Value) -> Result<Config, String> {
        let item_selector = args
            .get("item_selector")
            .and_then(Value::as_str)
            .filter(|selector| !selector.is_empty())
            .ok_or("item_selector must be a non-empty string")?
            .to_owned();
        Ok(Config {
            item_selector,
            key: parse_key(args)?,
            advance: parse_advance(args)?,
            max_items: bounded(args, "max_items", MAX_ITEMS_DEFAULT, 1, MAX_ITEMS_CAP)? as usize,
            max_steps: bounded(args, "max_steps", MAX_STEPS_DEFAULT, 0, MAX_STEPS_CAP)?,
            max_ms: u128::from(bounded(args, "max_ms", MAX_MS_DEFAULT, 1, MAX_MS_CAP)?),
        })
    }

    /// The expression that reads the current item window: its dedup key, a
    /// capped text preview, plus the live scroll position and URL.
    fn read_script(&self) -> String {
        let selector = json!(self.item_selector);
        let key_expr = match &self.key {
            KeySource::Text => "var k=(el.textContent||'').trim();".to_owned(),
            KeySource::Html => "var k=el.innerHTML;".to_owned(),
            KeySource::Attr(name) => format!(
                "var k=el.getAttribute({name});if(k==null)k=(el.textContent||'').trim();",
                name = json!(name)
            ),
        };
        format!(
            "(function(){{var els=document.querySelectorAll({selector});var out=[];\
             for(var i=0;i<els.length;i++){{var el=els[i];{key_expr}\
             var t=(el.textContent||'').trim();if(t.length>{TEXT_CAP})t=t.slice(0,{TEXT_CAP});\
             out.push({{key:String(k),text:t}});}}\
             return{{items:out,scrollY:Math.round(window.scrollY||0),url:String(location.href)}};}})()"
        )
    }
}

/// One read of the live item window.
struct Reading {
    items: Vec<(String, String)>,
    scroll_y: f64,
    url: String,
}

async fn read_items(
    session: &mut Session,
    args: &Value,
    config: &Config,
) -> Result<Reading, String> {
    let value = session
        .live_command(args, LiveCommand::Eval(config.read_script()))
        .await?;
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    let field = |name| {
                        row.get(name)
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned()
                    };
                    (field("key"), field("text"))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Reading {
        items,
        scroll_y: value.get("scrollY").and_then(Value::as_f64).unwrap_or(0.0),
        url: value
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

/// Whether the pagination control can still be clicked.
async fn next_available(
    session: &mut Session,
    args: &Value,
    selector: &str,
) -> Result<bool, String> {
    let script = format!(
        "(function(){{var e=document.querySelector({selector});if(!e)return false;\
         return!(e.disabled||(e.getAttribute&&e.getAttribute('aria-disabled')==='true'));}})()",
        selector = json!(selector)
    );
    Ok(session
        .live_command(args, LiveCommand::Eval(script))
        .await?
        .as_bool()
        .unwrap_or(false))
}

/// Apply one advance step over the live document, reusing the retained native
/// input primitives.
async fn step(session: &mut Session, args: &Value, config: &Config) -> Result<(), String> {
    let action = match &config.advance {
        Advance::Scroll { delta_y } => {
            json!({ "mouse": { "kind": "wheel", "delta_x": 0.0, "delta_y": *delta_y } })
        }
        Advance::Paginate { selector } => json!({ "click": selector.as_str() }),
    };
    // Follow the advance with a short settle so deferred scroll handlers and
    // async page work run before the next read reflects the new window.
    let steps = json!([action, { "wait": SETTLE_MS }]);
    session
        .live_command(args, LiveCommand::Input(steps))
        .await?;
    Ok(())
}

/// Running dedup state for one collection run: the set guards duplicates while the
/// ordered vector preserves first-seen order for the resume cursor.
struct Collected {
    seen: HashSet<String>,
    seen_order: Vec<String>,
    items: Vec<(String, String)>,
    steps: u64,
}

impl Collected {
    /// Seed from an optional resume cursor, replaying its already-seen keys and step
    /// count so a resumed run never re-emits earlier items.
    fn seed(resume: Option<&Cursor>) -> Self {
        let mut state = Collected {
            seen: HashSet::new(),
            seen_order: Vec::new(),
            items: Vec::new(),
            steps: 0,
        };
        if let Some(cursor) = resume {
            state.steps = cursor.steps;
            for key in &cursor.seen {
                if state.seen.insert(key.clone()) {
                    state.seen_order.push(key.clone());
                }
            }
        }
        state
    }

    /// Fold one read's items in, honoring the item cap. Returns how many were newly
    /// added and whether the cap cut the read short (more items remained).
    fn absorb(&mut self, items: Vec<(String, String)>, max_items: usize) -> (usize, bool) {
        let mut added = 0_usize;
        for (key, text) in items {
            if self.items.len() >= max_items {
                return (added, true);
            }
            if self.seen.insert(key.clone()) {
                self.seen_order.push(key.clone());
                self.items.push((key, text));
                added += 1;
            }
        }
        (added, false)
    }

    /// Build the final reply; a resumable stop embeds a fresh cursor.
    fn into_reply(self, reason: StopReason, url: &str) -> Value {
        let items: Vec<Value> = self
            .items
            .into_iter()
            .map(|(key, text)| json!({ "key": key, "text": text }))
            .collect();
        let cursor = if reason.resumable() {
            Cursor::encode(url, &self.seen_order, self.steps)
        } else {
            Value::Null
        };
        json!({
            "items": items,
            "count": items.len(),
            "stop_reason": reason.as_str(),
            "steps": self.steps,
            "total_collected": self.seen_order.len(),
            "cursor": cursor,
        })
    }
}

/// Reject a resume whose cursor was scoped to a different page than the live one.
/// Only checked on the first read (before any advance), matching the original.
fn check_scope(advanced: bool, resume: Option<&Cursor>, url: &str) -> Result<(), String> {
    if advanced {
        return Ok(());
    }
    if let Some(cursor) = resume {
        if cursor.scope != url {
            return Err(format!(
                "cursor is scoped to {:?}, but the live Page is at {url:?}; \
                 resume against the same page",
                cursor.scope
            ));
        }
    }
    Ok(())
}

/// Whether a scroll advance moved the window since the previous read. Paginate
/// advances never count as scroll movement.
fn scroll_moved(advance: &Advance, prev_scroll: Option<f64>, scroll_y: f64) -> bool {
    match advance {
        Advance::Scroll { .. } => {
            prev_scroll.is_none_or(|previous| (scroll_y - previous).abs() > 0.5)
        }
        Advance::Paginate { .. } => false,
    }
}

/// Per-read signals the synchronous stop decision weighs against the configured caps.
struct StepSignals {
    collected_len: usize,
    added: usize,
    hit_items: bool,
    advanced: bool,
    moved: bool,
    steps: u64,
    elapsed_ms: u128,
}

/// The synchronous stop decision after absorbing a read: everything except the async
/// pagination-exhaustion probe, which the caller runs only when this yields `None`.
fn stop_reason(config: &Config, signals: &StepSignals) -> Option<StopReason> {
    if signals.hit_items || signals.collected_len >= config.max_items {
        return Some(StopReason::MaxItems);
    }
    if signals.advanced && signals.added == 0 && !signals.moved {
        return Some(StopReason::NoProgress);
    }
    if signals.steps >= config.max_steps {
        return Some(StopReason::MaxSteps);
    }
    if signals.elapsed_ms >= config.max_ms {
        return Some(StopReason::MaxTime);
    }
    None
}

pub(super) async fn run(session: &mut Session, args: &Value) -> Result<Value, String> {
    let config = Config::parse(args)?;
    let resume = match args.get("cursor") {
        None | Some(Value::Null) => None,
        Some(value) => Some(Cursor::decode(value)?),
    };

    let mut state = Collected::seed(resume.as_ref());
    let mut advanced = false;
    let mut prev_scroll: Option<f64> = None;
    // Assigned on the first (always-executed) loop iteration before any read.
    let mut url: String;
    let start = Instant::now();

    let reason = loop {
        let reading = read_items(session, args, &config).await?;
        url = reading.url;
        check_scope(advanced, resume.as_ref(), &url)?;

        let (added, hit_items) = state.absorb(reading.items, config.max_items);
        let moved = scroll_moved(&config.advance, prev_scroll, reading.scroll_y);
        let signals = StepSignals {
            collected_len: state.items.len(),
            added,
            hit_items,
            advanced,
            moved,
            steps: state.steps,
            elapsed_ms: start.elapsed().as_millis(),
        };
        if let Some(reason) = stop_reason(&config, &signals) {
            break reason;
        }

        if let Advance::Paginate { selector } = &config.advance {
            if !next_available(session, args, selector).await? {
                break StopReason::Exhausted;
            }
        }
        prev_scroll = Some(reading.scroll_y);
        step(session, args, &config).await?;
        advanced = true;
        state.steps += 1;
    };

    Ok(state.into_reply(reason, &url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::call_tool;

    #[test]
    fn collect_is_listed_with_a_strict_schema() {
        let listing = crate::tools();
        let tool = listing["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == "collect")
            .expect("collect listed");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        assert_eq!(
            tool["inputSchema"]["properties"]["item_selector"]["minLength"],
            1
        );
        // The shared live-routing props survive the per-tool extension.
        assert_eq!(
            tool["inputSchema"]["properties"]["session_name"]["type"],
            "string"
        );
        assert_eq!(
            tool["inputSchema"]["properties"]["cursor"]["type"],
            "string"
        );
    }

    #[test]
    fn config_defaults_and_bounds() {
        let config = Config::parse(&json!({ "item_selector": ".row" })).unwrap();
        assert_eq!(config.item_selector, ".row");
        assert!(matches!(config.key, KeySource::Text));
        assert!(
            matches!(config.advance, Advance::Scroll { delta_y } if delta_y == DEFAULT_SCROLL_DELTA)
        );
        assert_eq!(config.max_items, MAX_ITEMS_DEFAULT as usize);
        assert_eq!(config.max_steps, MAX_STEPS_DEFAULT);
        assert_eq!(config.max_ms, u128::from(MAX_MS_DEFAULT));

        let config = Config::parse(&json!({
            "item_selector": "li",
            "key": { "source": "attr", "attr": "data-id" },
            "advance": { "mode": "scroll", "delta_y": 42.5 },
            "max_items": 5, "max_steps": 3, "max_ms": 7,
        }))
        .unwrap();
        assert!(matches!(config.key, KeySource::Attr(name) if name == "data-id"));
        assert!(matches!(config.advance, Advance::Scroll { delta_y } if delta_y == 42.5));
        assert_eq!(config.max_items, 5);

        let config = Config::parse(&json!({
            "item_selector": "li",
            "key": { "source": "html" },
            "advance": { "mode": "paginate", "selector": ".next" },
        }))
        .unwrap();
        assert!(matches!(config.key, KeySource::Html));
        assert!(matches!(config.advance, Advance::Paginate { selector } if selector == ".next"));
    }

    #[test]
    fn scroll_mode_without_delta_uses_the_default() {
        let config = Config::parse(&json!({
            "item_selector": ".row",
            "advance": { "mode": "scroll" },
        }))
        .unwrap();
        assert!(
            matches!(config.advance, Advance::Scroll { delta_y } if delta_y == DEFAULT_SCROLL_DELTA)
        );
    }

    #[test]
    fn read_script_embeds_each_key_source() {
        let text = Config::parse(&json!({ "item_selector": ".r" }))
            .unwrap()
            .read_script();
        assert!(text.contains("querySelectorAll(\".r\")"));
        assert!(text.contains("k=(el.textContent||'').trim()"));
        assert!(text.contains("window.scrollY"));
        assert!(text.contains("location.href"));

        let html = Config::parse(&json!({ "item_selector": ".r", "key": { "source": "html" } }))
            .unwrap()
            .read_script();
        assert!(html.contains("k=el.innerHTML"));

        let attr = Config::parse(
            &json!({ "item_selector": ".r", "key": { "source": "attr", "attr": "data-x" } }),
        )
        .unwrap()
        .read_script();
        assert!(attr.contains("getAttribute(\"data-x\")"));
    }

    #[test]
    fn config_rejects_bad_inputs() {
        for args in [
            json!({}),
            json!({ "item_selector": "" }),
            json!({ "item_selector": 7 }),
            json!({ "item_selector": ".row", "key": 1 }),
            json!({ "item_selector": ".row", "key": {} }),
            json!({ "item_selector": ".row", "key": { "source": "nope" } }),
            json!({ "item_selector": ".row", "key": { "source": "attr" } }),
            json!({ "item_selector": ".row", "key": { "source": "attr", "attr": "" } }),
            json!({ "item_selector": ".row", "advance": 1 }),
            json!({ "item_selector": ".row", "advance": {} }),
            json!({ "item_selector": ".row", "advance": { "mode": "fly" } }),
            json!({ "item_selector": ".row", "advance": { "mode": "scroll", "delta_y": "x" } }),
            json!({ "item_selector": ".row", "advance": { "mode": "scroll", "delta_y": 0 } }),
            json!({ "item_selector": ".row", "advance": { "mode": "scroll", "delta_y": -1 } }),
            json!({ "item_selector": ".row", "advance": { "mode": "paginate" } }),
            json!({ "item_selector": ".row", "advance": { "mode": "paginate", "selector": "" } }),
            json!({ "item_selector": ".row", "max_items": 0 }),
            json!({ "item_selector": ".row", "max_items": MAX_ITEMS_CAP + 1 }),
            json!({ "item_selector": ".row", "max_items": "x" }),
            json!({ "item_selector": ".row", "max_ms": 0 }),
            json!({ "item_selector": ".row", "max_steps": MAX_STEPS_CAP + 1 }),
        ] {
            assert!(Config::parse(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn cursor_round_trips_and_rejects_bad_shapes() {
        let encoded = Cursor::encode("https://list.test/", &["a".into(), "b".into()], 4);
        let decoded = Cursor::decode(&encoded).unwrap();
        assert_eq!(decoded.scope, "https://list.test/");
        assert_eq!(decoded.seen, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(decoded.steps, 4);

        assert!(Cursor::decode(&json!(7)).is_err());
        assert!(Cursor::decode(&json!("not json")).is_err());
        assert!(
            Cursor::decode(&json!("{\"v\":2,\"scope\":\"x\",\"seen\":[],\"steps\":0}")).is_err()
        );
        assert!(Cursor::decode(&json!(
            "{\"v\":1,\"scope\":\"x\",\"seen\":[],\"steps\":0,\"x\":1}"
        ))
        .is_err());
        assert!(Cursor::encode("x", &[], 0).is_string());
    }

    // A virtualized list: only a window of rows lives in the DOM at once, and the
    // same nodes are recycled as window.scrollY moves. Scrolling past the end
    // stops changing scrollY, so the loop terminates with no_progress.
    const VIRTUAL_LIST: &str = r#"<!doctype html><html><body>
      <div id="rows"></div>
      <div style="height:4000px"></div>
      <script>
        var total=60, perView=10, container=document.getElementById('rows');
        function render(){
          var top=Math.round(window.scrollY||0);
          var start=Math.min(Math.floor(top/40), total-perView);
          container.innerHTML='';
          for(var i=0;i<perView;i++){
            var n=start+i;
            var d=document.createElement('div');
            d.className='row'; d.setAttribute('data-id', 'item-'+n);
            d.textContent='Row '+n;
            container.appendChild(d);
          }
        }
        window.addEventListener('scroll', render);
        render();
      </script></body></html>"#;

    #[tokio::test]
    async fn scroll_collection_dedupes_recycled_rows_until_no_progress() {
        let mut session = Session::new();
        // No retained Page: the tool is rejected (there is no static collection).
        let rejected = call_tool(&mut session, "collect", &json!({ "item_selector": ".row" }))
            .await
            .unwrap_err();
        assert!(rejected.contains("create_page"), "{rejected}");

        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://list.test/", "html": VIRTUAL_LIST }),
        )
        .await
        .unwrap();

        let out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "key": { "source": "attr", "attr": "data-id" },
                "advance": { "mode": "scroll", "delta_y": 200 },
                "max_steps": 500,
            }),
        )
        .await
        .unwrap();

        let keys: Vec<&str> = out["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["key"].as_str().unwrap())
            .collect();
        let unique: HashSet<&&str> = keys.iter().collect();
        assert_eq!(keys.len(), unique.len(), "recycled rows must not duplicate");
        assert!(keys.contains(&"item-0"));
        assert!(keys.contains(&"item-59"), "scroll must reach the tail");
        assert_eq!(out["stop_reason"], "no_progress");
        assert_eq!(out["cursor"], Value::Null, "a stalled list is terminal");
        assert_eq!(out["count"], out["total_collected"]);

        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn item_cap_breaks_within_a_single_read() {
        // The first window already holds more rows than the cap, so the harvest
        // breaks mid-read rather than after exhausting the window.
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://list.test/", "html": VIRTUAL_LIST }),
        )
        .await
        .unwrap();
        let out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "key": { "source": "attr", "attr": "data-id" },
                "max_items": 3,
            }),
        )
        .await
        .unwrap();
        assert_eq!(out["stop_reason"], "max_items");
        assert_eq!(out["count"], 3);
        assert!(out["cursor"].is_string());
        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn item_limit_returns_a_cursor_that_resumes_without_re_emitting() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://list.test/", "html": VIRTUAL_LIST }),
        )
        .await
        .unwrap();

        let args = json!({
            "item_selector": ".row",
            "key": { "source": "attr", "attr": "data-id" },
            "advance": { "mode": "scroll", "delta_y": 200 },
            "max_items": 15,
            "max_steps": 500,
        });
        let first = call_tool(&mut session, "collect", &args).await.unwrap();
        assert_eq!(first["stop_reason"], "max_items");
        assert_eq!(first["count"], 15);
        let cursor = first["cursor"].clone();
        assert!(cursor.is_string());

        let mut resume = args.clone();
        resume["cursor"] = cursor;
        let second = call_tool(&mut session, "collect", &resume).await.unwrap();
        // Resuming never re-emits an already-collected key.
        let first_keys: HashSet<String> = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["key"].as_str().unwrap().to_owned())
            .collect();
        for item in second["items"].as_array().unwrap() {
            assert!(!first_keys.contains(item["key"].as_str().unwrap()));
        }
        assert!(second["steps"].as_u64().unwrap() >= first["steps"].as_u64().unwrap());

        // A hand-built cursor with duplicate seen keys seeds each key once.
        let mut deduped = args.clone();
        deduped["cursor"] =
            Cursor::encode("https://list.test/", &["item-0".into(), "item-0".into()], 0);
        let out = call_tool(&mut session, "collect", &deduped).await.unwrap();
        assert!(out["total_collected"].as_u64().unwrap() >= 1);

        // A cursor scoped to another page is refused.
        let mut wrong = args.clone();
        wrong["cursor"] = Cursor::encode("https://other.test/", &[], 0);
        let error = call_tool(&mut session, "collect", &wrong)
            .await
            .unwrap_err();
        assert!(error.contains("scoped to"), "{error}");

        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn step_and_time_limits_stop_with_a_resumable_cursor() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://list.test/", "html": VIRTUAL_LIST }),
        )
        .await
        .unwrap();

        let steps_out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "key": { "source": "attr", "attr": "data-id" },
                "advance": { "mode": "scroll", "delta_y": 200 },
                "max_steps": 1,
            }),
        )
        .await
        .unwrap();
        assert_eq!(steps_out["stop_reason"], "max_steps");
        assert_eq!(steps_out["steps"], 1);
        assert!(steps_out["cursor"].is_string());

        let time_out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "advance": { "mode": "scroll", "delta_y": 200 },
                "max_steps": 500,
                "max_ms": 1,
            }),
        )
        .await
        .unwrap();
        assert_eq!(time_out["stop_reason"], "max_time");
        assert!(time_out["cursor"].is_string());

        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    // A paginated list: a Next button swaps in the next page; the final page
    // repeats the previous page's items and then disables Next.
    const PAGINATED_LIST: &str = r#"<!doctype html><html><body>
      <ul id="list"></ul>
      <button id="next">Next</button>
      <script>
        var pages=[['a','b','c'],['c','d','e'],['e','f','g']];
        var page=0, list=document.getElementById('list'), next=document.getElementById('next');
        function render(){
          list.innerHTML='';
          pages[page].forEach(function(v){
            var li=document.createElement('li'); li.className='row';
            li.setAttribute('data-id', v); li.textContent=v; list.appendChild(li);
          });
          if(page>=pages.length-1){ next.disabled=true; }
        }
        next.addEventListener('click', function(){
          if(page<pages.length-1){ page++; render(); }
        });
        render();
      </script></body></html>"#;

    #[tokio::test]
    async fn pagination_dedupes_across_pages_and_stops_when_next_is_exhausted() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://pages.test/", "html": PAGINATED_LIST }),
        )
        .await
        .unwrap();

        let out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "key": { "source": "text" },
                "advance": { "mode": "paginate", "selector": "#next" },
                "max_steps": 50,
            }),
        )
        .await
        .unwrap();

        let keys: Vec<&str> = out["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["key"].as_str().unwrap())
            .collect();
        // a..g with the page-boundary duplicates (c, e) collapsed.
        assert_eq!(keys, vec!["a", "b", "c", "d", "e", "f", "g"]);
        assert_eq!(out["stop_reason"], "exhausted");
        assert_eq!(out["cursor"], Value::Null);

        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }

    // A pagination control that never disables but stops yielding new items:
    // the collection ends with no_progress rather than looping forever.
    const STUCK_PAGINATION: &str = r#"<!doctype html><html><body>
      <ul id="list"><li class="row" data-id="only">only</li></ul>
      <button id="next">Next</button>
      <script>/* Next never changes the list and never disables. */</script>
      </body></html>"#;

    #[tokio::test]
    async fn pagination_without_new_items_terminates_on_no_progress() {
        let mut session = Session::new();
        call_tool(
            &mut session,
            "create_page",
            &json!({ "url": "https://stuck.test/", "html": STUCK_PAGINATION }),
        )
        .await
        .unwrap();

        let out = call_tool(
            &mut session,
            "collect",
            &json!({
                "item_selector": ".row",
                "advance": { "mode": "paginate", "selector": "#next" },
                "max_steps": 50,
            }),
        )
        .await
        .unwrap();
        assert_eq!(out["count"], 1);
        assert_eq!(out["stop_reason"], "no_progress");
        assert_eq!(out["cursor"], Value::Null);

        call_tool(&mut session, "close_session", &json!({}))
            .await
            .unwrap();
    }
}
