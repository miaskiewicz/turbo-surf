//! Blob clones carry bytes and metadata, never source-realm wrappers.
use deno_core::v8;

#[derive(Clone)]
pub(crate) struct BlobSnapshot {
    bytes: Vec<u8>,
    mime: String,
    file: Option<(String, f64)>,
}

fn property<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    object: v8::Local<'s, v8::Object>,
    name: &str,
) -> Option<v8::Local<'s, v8::Value>> {
    let key = v8::String::new(scope, name)?;
    if object.has_own_property(scope, key.into()) != Some(true) {
        return None;
    }
    object.get(scope, key.into())
}

impl BlobSnapshot {
    pub(crate) fn capture<'s>(
        scope: &mut v8::PinScope<'s, '_>,
        object: v8::Local<'s, v8::Object>,
    ) -> Option<Self> {
        let record = crate::browser_env::get_interface_record(scope, object)?.to_object(scope)?;
        let runtime = property(scope, record, "runtime")?.to_object(scope)?;
        let blob = property(scope, runtime, "Blob")?.to_object(scope)?;
        let bytes = v8::Local::<v8::Uint8Array>::try_from(property(scope, blob, "bytes")?).ok()?;
        let mut data = vec![0; bytes.byte_length()];
        bytes.copy_contents(&mut data);
        let mime = property(scope, blob, "type")?.to_rust_string_lossy(scope);
        let file = property(scope, runtime, "File")
            .and_then(|value| v8::Local::<v8::Object>::try_from(value).ok())
            .map(|file| {
                let name = property(scope, file, "name")
                    .unwrap()
                    .to_rust_string_lossy(scope);
                let modified = property(scope, file, "lastModified")
                    .unwrap()
                    .number_value(scope)
                    .unwrap();
                (name, modified)
            });
        Some(Self {
            bytes: data,
            mime,
            file,
        })
    }
    pub(crate) fn size_bytes(&self) -> usize {
        self.bytes
            .len()
            .saturating_add(self.mime.len())
            .saturating_add(self.file.as_ref().map_or(0, |(name, _)| name.len()))
    }
    pub(crate) fn restore<'s>(
        &self,
        scope: &mut v8::PinScope<'s, '_>,
    ) -> Option<v8::Local<'s, v8::Object>> {
        let store = v8::ArrayBuffer::new_backing_store_from_boxed_slice(
            self.bytes.clone().into_boxed_slice(),
        )
        .make_shared();
        let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
        let bytes = v8::Uint8Array::new(scope, buffer, 0, self.bytes.len())?;
        let mime = v8::String::new(scope, &self.mime)?;
        let name: v8::Local<v8::Value> = match &self.file {
            Some((name, _)) => v8::String::new(scope, name)?.into(),
            None => v8::null(scope).into(),
        };
        let modified = v8::Number::new(
            scope,
            self.file.as_ref().map_or(0.0, |(_, modified)| *modified),
        );
        let scope = std::pin::pin!(v8::AllowJavascriptExecutionScope::new(scope));
        let scope = &mut scope.init();
        super::call_frame_helper(
            scope,
            "restoreBlob",
            &[bytes.into(), mime.into(), name, modified.into()],
        )?
        .to_object(scope)
    }
}
