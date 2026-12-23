//! Optional content provenance framing and a bound on the final tool-result JSON.
use serde::Serialize;
use serde_json::Value;
use std::io::{self, Write};
use std::sync::OnceLock;

const DEFAULT_LIMIT: usize = 1024 * 1024;
const MAX_LIMIT: usize = 16 * 1024 * 1024;

pub(crate) enum Origin {
    Known(String),
    Unavailable(String),
    Multiple(Vec<String>),
}
#[derive(Serialize)]
struct OriginMeta {
    origin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origins: Option<Vec<String>>,
}
fn known(value: &str) -> Result<String, String> {
    if value.len() > 1024 {
        return Err("Host origin exceeds 1024 bytes".into());
    }
    let parsed = url::Url::parse(value).map_err(|_| "Invalid host origin")?;
    let canonical = parsed.origin().ascii_serialization();
    if canonical == "null" || canonical != value {
        return Err("Host origin must be a canonical nonopaque origin".into());
    }
    Ok(canonical)
}
impl Origin {
    fn metadata(self) -> Result<OriginMeta, String> {
        match self {
            Self::Known(value) => Ok(OriginMeta {
                origin: Some(known(&value)?),
                reason: None,
                origins: None,
            }),
            Self::Unavailable(reason) => {
                if reason.is_empty() || reason.len() > 256 {
                    return Err("Unavailable origin reason must contain 1 to 256 bytes".into());
                }
                Ok(OriginMeta {
                    origin: None,
                    reason: Some(reason),
                    origins: None,
                })
            }
            Self::Multiple(values) => {
                if !(1..=8).contains(&values.len()) {
                    return Err("Multiple origins must contain 1 to 8 origins".into());
                }
                let mut origins = values
                    .iter()
                    .map(|value| known(value))
                    .collect::<Result<Vec<_>, _>>()?;
                origins.sort();
                origins.dedup();
                Ok(OriginMeta {
                    origin: None,
                    reason: Some("multiple host origins".into()),
                    origins: Some(origins),
                })
            }
        }
    }
}
#[derive(Clone, Copy)]
struct Config {
    boundaries: bool,
    limit: usize,
}
fn config(boundaries: Option<&str>, limit: Option<&str>) -> Result<Config, String> {
    let boundaries = match boundaries
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("0" | "false" | "off") => false,
        Some("1" | "true" | "on") => true,
        _ => return Err("TURBO_SURF_CONTENT_BOUNDARIES must be 0/false/off or 1/true/on".into()),
    };
    let limit = match limit {
        None => DEFAULT_LIMIT,
        Some(value) => {
            if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err("TURBO_SURF_MAX_OUTPUT_BYTES must be a decimal integer".into());
            }
            value
                .parse::<usize>()
                .map_err(|_| "TURBO_SURF_MAX_OUTPUT_BYTES is too large")?
        }
    };
    if !(1024..=MAX_LIMIT).contains(&limit) {
        return Err("TURBO_SURF_MAX_OUTPUT_BYTES must be between 1024 and 16777216".into());
    }
    Ok(Config { boundaries, limit })
}
fn env_value(
    name: &str,
    value: Result<String, std::env::VarError>,
) -> Result<Option<String>, String> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{name} must be valid UTF-8")),
    }
}
fn env(name: &str) -> Result<Option<String>, String> {
    env_value(name, std::env::var(name))
}

pub(crate) struct Policy {
    limit: usize,
    nonce: Option<String>,
}
impl Policy {
    fn new(
        config: Config,
        fill: impl FnOnce(&mut [u8]) -> Result<(), String>,
    ) -> Result<Self, String> {
        let nonce = if config.boundaries {
            let mut random = [0u8; 32];
            fill(&mut random)?;
            let mut nonce = String::with_capacity(64);
            let hex = b"0123456789abcdef";
            for byte in random {
                nonce.push(hex[(byte >> 4) as usize] as char);
                nonce.push(hex[(byte & 15) as usize] as char);
            }
            Some(nonce)
        } else {
            None
        };
        Ok(Self {
            limit: config.limit,
            nonce,
        })
    }
    pub(crate) fn tool_result(
        &self,
        result: Result<Value, String>,
        origin: Origin,
    ) -> Result<Value, String> {
        // OFF preserves result bytes and does not require origin metadata or entropy.
        let origin = if self.nonce.is_some() {
            Some(origin.metadata()?)
        } else {
            None
        };
        let (data, error) = match result {
            Ok(data) => (data, false),
            Err(message) => (Value::String(message), true),
        };
        if let Ok(encoded) = self.encode(&data, error, origin.as_ref(), None) {
            return Ok(encoded);
        }
        let message = Value::String("Tool output exceeds configured byte limit; operation may already have taken effect. Do not retry automatically.".into());
        let output = Output {
            limit_bytes: self.limit,
            oversized: true,
            operation_may_have_taken_effect: true,
        };
        if let Ok(encoded) = self.encode(&message, true, origin.as_ref(), Some(&output)) {
            return Ok(encoded);
        }
        // Oversized provenance itself cannot defeat the cap. Never fabricate an origin.
        let unavailable = OriginMeta {
            origin: None,
            reason: Some("origin metadata exceeds output budget".into()),
            origins: None,
        };
        self.encode(&message, true, Some(&unavailable), Some(&output))
    }
    fn encode(
        &self,
        data: &Value,
        error: bool,
        origin: Option<&OriginMeta>,
        output: Option<&Output>,
    ) -> Result<Value, String> {
        let text = self.text(data, origin)?;
        let envelope = Envelope {
            content: [TextBlock {
                kind: "text",
                text: &text,
            }],
            error: error.then_some(true),
            output,
        };
        let bytes = bounded_json(&envelope, self.limit)?;
        serde_json::from_slice(&bytes).map_err(|_| "Cannot decode bounded tool result".into())
    }
    fn text(&self, data: &Value, origin: Option<&OriginMeta>) -> Result<String, String> {
        let mut writer = Limited::new(self.limit);
        match (&self.nonce, data) {
            (None, Value::String(text)) => writer
                .write_all(text.as_bytes())
                .map_err(|_| "Output limit exceeded")?,
            (None, _) => {
                serde_json::to_writer(&mut writer, data).map_err(|_| "Output limit exceeded")?
            }
            (Some(nonce), Value::String(text)) => {
                let metadata = bounded_json(&origin, self.limit)?;
                for bytes in [
                    b"BEGIN PAGE_CONTENT ".as_slice(),
                    nonce.as_bytes(),
                    b" ",
                    &metadata,
                    b"\n",
                    text.as_bytes(),
                    b"\nEND PAGE_CONTENT ",
                    nonce.as_bytes(),
                ] {
                    writer
                        .write_all(bytes)
                        .map_err(|_| "Output limit exceeded")?;
                }
            }
            (Some(nonce), _) => {
                let wrapped = Framed {
                    boundary: Boundary {
                        nonce,
                        kind: "page_content",
                        untrusted: true,
                        origin,
                    },
                    data,
                };
                serde_json::to_writer(&mut writer, &wrapped)
                    .map_err(|_| "Output limit exceeded")?;
            }
        }
        String::from_utf8(writer.bytes).map_err(|_| "Invalid output encoding".into())
    }
}
#[derive(Serialize)]
struct Boundary<'a> {
    nonce: &'a str,
    kind: &'static str,
    untrusted: bool,
    #[serde(flatten)]
    origin: Option<&'a OriginMeta>,
}
#[derive(Serialize)]
struct Framed<'a> {
    #[serde(rename = "_boundary")]
    boundary: Boundary<'a>,
    data: &'a Value,
}
#[derive(Serialize)]
struct TextBlock<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    text: &'a str,
}
#[derive(Serialize)]
struct Output {
    limit_bytes: usize,
    oversized: bool,
    operation_may_have_taken_effect: bool,
}
#[derive(Serialize)]
struct Envelope<'a> {
    content: [TextBlock<'a>; 1],
    #[serde(rename = "isError", skip_serializing_if = "Option::is_none")]
    error: Option<bool>,
    #[serde(rename = "_output", skip_serializing_if = "Option::is_none")]
    output: Option<&'a Output>,
}
struct Limited {
    bytes: Vec<u8>,
    limit: usize,
}
impl Limited {
    fn new(limit: usize) -> Self {
        Self {
            bytes: Vec::new(),
            limit,
        }
    }
}
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other("Output limit exceeded"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn bounded_json(value: &impl Serialize, limit: usize) -> Result<Vec<u8>, String> {
    let mut writer = Limited::new(limit);
    serde_json::to_writer(&mut writer, value).map_err(|_| "Output limit exceeded")?;
    Ok(writer.bytes)
}
pub(crate) fn process_policy() -> Result<&'static Policy, String> {
    static POLICY: OnceLock<Result<Policy, String>> = OnceLock::new();
    POLICY
        .get_or_init(|| {
            let boundaries = env("TURBO_SURF_CONTENT_BOUNDARIES")?;
            let limit = env("TURBO_SURF_MAX_OUTPUT_BYTES")?;
            Policy::new(config(boundaries.as_deref(), limit.as_deref())?, |bytes| {
                getrandom::fill(bytes)
                    .map_err(|error| format!("Cannot generate content boundary nonce: {error}"))
            })
        })
        .as_ref()
        .map_err(Clone::clone)
}
pub(crate) fn tool_result(result: Result<Value, String>, origin: Origin) -> Result<Value, String> {
    process_policy()?.tool_result(result, origin)
}
#[cfg(test)]
#[path = "output_policy_tests.rs"]
mod tests;
