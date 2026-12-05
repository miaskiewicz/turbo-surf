//! Opt-in observer for the published transport's existing trace events.
use serde_json::{json, Map, Value};
use std::{
    fs::File,
    io::{self, Write},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tracing::{field::Visit, span, Event, Subscriber};
use tracing_subscriber::{layer::Context, prelude::*, registry::LookupSpan};

#[derive(Default)]
struct Fields(Map<String, Value>);
impl Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .insert(field.name().to_owned(), json!(format!("{value:?}")));
    }
}
struct Output {
    file: Box<dyn Write + Send>,
    failed: bool,
    closed: bool,
    events: u64,
}
struct SpanFields {
    epoch: u64,
    fields: Fields,
}
#[derive(Clone)]
struct Trace {
    output: Arc<Mutex<Output>>,
    next_span: Arc<AtomicU64>,
}
impl<S: Subscriber + for<'a> LookupSpan<'a>> tracing_subscriber::Layer<S> for Trace {
    fn enabled(&self, metadata: &tracing::Metadata<'_>, _: Context<'_, S>) -> bool {
        metadata.target().starts_with("http2::")
    }
    fn on_new_span(
        &self,
        attributes: &span::Attributes<'_>,
        id: &span::Id,
        context: Context<'_, S>,
    ) {
        let mut fields = Fields::default();
        attributes.record(&mut fields);
        let epoch = self.next_span.fetch_add(1, Ordering::Relaxed);
        context
            .span(id)
            .unwrap()
            .extensions_mut()
            .insert(SpanFields { epoch, fields });
    }
    fn on_record(&self, id: &span::Id, values: &span::Record<'_>, context: Context<'_, S>) {
        let span = context.span(id).unwrap();
        let mut extensions = span.extensions_mut();
        values.record(&mut extensions.get_mut::<SpanFields>().unwrap().fields);
    }
    fn on_event(&self, event: &Event<'_>, context: Context<'_, S>) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        let spans: Vec<Value> = context
            .event_scope(event)
            .into_iter()
            .flat_map(|scope| {
                scope.from_root().map(|span| json!({
                "id":span.extensions().get::<SpanFields>().unwrap().epoch, "name":span.name(),
                "fields":span.extensions().get::<SpanFields>().unwrap().fields.0,
            }))
            })
            .collect();
        let row = json!({"target":event.metadata().target(),"fields":fields.0,"spans":spans});
        let mut output = self.output.lock().unwrap();
        if output.closed {
            return;
        }
        let wrote = serde_json::to_writer(&mut output.file, &row)
            .map_err(io::Error::other)
            .and_then(|_| output.file.write_all(b"\n"));
        output.failed |= wrote.is_err();
        output.events += 1;
    }
}
pub(super) struct Guard(Trace);
impl Guard {
    pub(super) fn finish(self) -> io::Result<()> {
        let mut output = self.0.output.lock().unwrap();
        output.closed = true;
        if output.failed {
            return Err(io::Error::other("HTTP/2 trace output failed"));
        }
        let terminal = json!({"complete":true,"events":output.events});
        serde_json::to_writer(&mut output.file, &terminal).map_err(io::Error::other)?;
        output.file.write_all(b"\n")?;
        output.file.flush()?;
        Ok(())
    }
}
pub(super) fn install() -> Result<Option<Guard>, Box<dyn std::error::Error>> {
    let Some(path) = std::env::var_os("TURBO_SURF_H2_TRACE") else {
        return Ok(None);
    };
    let layer = Trace {
        output: Arc::new(Mutex::new(Output {
            file: Box::new(File::create(path)?),
            failed: false,
            closed: false,
            events: 0,
        })),
        next_span: Arc::new(AtomicU64::new(1)),
    };
    tracing_subscriber::registry()
        .with(layer.clone())
        .try_init()?;
    Ok(Some(Guard(layer)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };
    fn path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "surf-h2-trace-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    fn layer(file: impl Write + Send + 'static) -> Trace {
        Trace {
            output: Arc::new(Mutex::new(Output {
                file: Box::new(file),
                failed: false,
                closed: false,
                events: 0,
            })),
            next_span: Arc::new(AtomicU64::new(1)),
        }
    }
    #[derive(Clone, Copy)]
    enum Fault {
        Newline,
        Flush,
    }
    struct FaultWriter {
        bytes: Arc<Mutex<Vec<u8>>>,
        fault: Fault,
    }
    impl Write for FaultWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if matches!(self.fault, Fault::Newline) && bytes == b"\n" {
                return Err(io::Error::new(
                    io::ErrorKind::StorageFull,
                    "trace sink full",
                ));
            }
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            if matches!(self.fault, Fault::Flush) {
                return Err(io::Error::other("trace flush failed"));
            }
            Ok(())
        }
    }
    fn fault_layer(fault: Fault) -> (Trace, Arc<Mutex<Vec<u8>>>) {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let observer = layer(FaultWriter {
            bytes: bytes.clone(),
            fault,
        });
        (observer, bytes)
    }
    #[test]
    fn event_newline_disk_error_marks_capture_failed() {
        let (observer, bytes) = fault_layer(Fault::Newline);
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || tracing::info!(target: "http2::observer", "event before disk full"),
        );
        let written = bytes.lock().unwrap().clone();
        assert_ne!(written.last(), Some(&b'\n'));
        let row: Value = serde_json::from_slice(&written).unwrap();
        assert_eq!(row["target"], "http2::observer");
        assert!(row.get("complete").is_none());
        let error = Guard(observer.clone()).finish().unwrap_err();
        assert_eq!(error.to_string(), "HTTP/2 trace output failed");
        assert!(observer.output.lock().unwrap().closed);
        assert_eq!(*bytes.lock().unwrap(), written);
    }
    #[test]
    fn terminal_newline_disk_error_is_returned_after_json_write() {
        let (observer, bytes) = fault_layer(Fault::Newline);
        let error = Guard(observer.clone()).finish().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
        let written = bytes.lock().unwrap();
        assert_ne!(written.last(), Some(&b'\n'));
        assert_eq!(
            serde_json::from_slice::<Value>(&written).unwrap(),
            json!({"complete":true,"events":0})
        );
        assert!(observer.output.lock().unwrap().closed);
    }
    #[test]
    fn terminal_flush_error_is_returned_after_complete_line_write() {
        let (observer, bytes) = fault_layer(Fault::Flush);
        let error = Guard(observer.clone()).finish().unwrap_err();
        assert_eq!(error.to_string(), "trace flush failed");
        let written = bytes.lock().unwrap();
        assert_eq!(written.last(), Some(&b'\n'));
        assert_eq!(
            serde_json::from_slice::<Value>(&written).unwrap(),
            json!({"complete":true,"events":0})
        );
        assert!(observer.output.lock().unwrap().closed);
    }
    #[test]
    fn epochs_fields_and_terminal_are_preserved_after_seal() {
        let path = path("epochs");
        let layer = layer(File::create(&path).unwrap());
        let subscriber = tracing_subscriber::registry().with(layer.clone());
        tracing::subscriber::with_default(subscriber, || {
            for _ in 0..2 {
                let span =
                    tracing::info_span!(target: "http2::observer", "Connection", peer = "before");
                span.record("peer", "after");
                let _scope = span.enter();
                tracing::info!(target: "http2::observer", "captured");
                tracing::info!(target: "outside", "filtered");
            }
            Guard(layer.clone()).finish().unwrap();
            tracing::info!(target: "http2::observer", "after seal");
        });
        let rows: Vec<Value> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_ne!(rows[0]["spans"][0]["id"], rows[1]["spans"][0]["id"]);
        assert_eq!(rows[0]["spans"][0]["fields"]["peer"], "\"after\"");
        assert_eq!(rows[2], json!({"complete":true,"events":2}));
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn write_and_terminal_errors_do_not_report_complete() {
        let path = path("readonly");
        fs::write(&path, "").unwrap();
        let observer = layer(File::open(&path).unwrap());
        tracing::subscriber::with_default(
            tracing_subscriber::registry().with(observer.clone()),
            || {
                tracing::info!(target: "http2::observer", "fails to write");
            },
        );
        assert!(Guard(observer).finish().is_err());
        assert!(Guard(layer(File::open(&path).unwrap())).finish().is_err());
        fs::remove_file(path).unwrap();
    }
    #[test]
    fn install_is_opt_in_and_reports_file_or_subscriber_errors() {
        let saved = std::env::var_os("TURBO_SURF_H2_TRACE");
        std::env::remove_var("TURBO_SURF_H2_TRACE");
        assert!(install().unwrap().is_none());
        let invalid = path("missing").join("trace.jsonl");
        std::env::set_var("TURBO_SURF_H2_TRACE", invalid);
        assert!(install().is_err());
        let first = path("install");
        std::env::set_var("TURBO_SURF_H2_TRACE", &first);
        install().unwrap().unwrap().finish().unwrap();
        let second = path("repeat");
        std::env::set_var("TURBO_SURF_H2_TRACE", &second);
        assert!(install().is_err());
        fs::remove_file(first).unwrap();
        fs::remove_file(second).unwrap();
        match saved {
            Some(value) => std::env::set_var("TURBO_SURF_H2_TRACE", value),
            None => std::env::remove_var("TURBO_SURF_H2_TRACE"),
        }
    }
}
