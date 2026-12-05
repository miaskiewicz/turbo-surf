//! Send-only control over actual context preferences, independent of a Page alias.
use crate::browser_emulation::BrowserEmulation;
use std::sync::{Arc, RwLock};

/// Keeps context-wide preferences reachable while an auxiliary Page outlives its
/// opener. This handle owns neither a V8 realm nor a tab's storage namespace.
#[derive(Clone)]
pub struct ContextEmulationHandle(Arc<RwLock<BrowserEmulation>>);

impl ContextEmulationHandle {
    pub(crate) fn new(preferences: Arc<RwLock<BrowserEmulation>>) -> Self {
        Self(preferences)
    }

    /// Replace request header defaults without resetting any other context preference.
    pub fn set_extra_http_headers(
        &self,
        headers: std::collections::BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.0
            .write()
            .map_err(|_| "Context preferences unavailable")?
            .extra_http_headers = headers;
        Ok(())
    }

    /// Apply only context-wide location/permission settings. Per-page media and
    /// other existing preferences must survive updates after the opener closes.
    pub fn configure_geolocation(&self, json: &str) -> Result<(), String> {
        let options: BrowserEmulation =
            serde_json::from_str(json).map_err(|error| error.to_string())?;
        options.validate()?;
        let changed = {
            let mut current = self
                .0
                .write()
                .map_err(|_| "Context preferences unavailable")?;
            current.geolocation = options.geolocation;
            current.permissions = options.permissions;
            current.changed.clone()
        };
        changed.notify_waiters();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::BrowserStorage;

    #[test]
    fn retained_control_updates_actual_preferences_without_replacing_media_or_headers() {
        let storage = BrowserStorage::default();
        storage.configure_emulation(r#"{"colorScheme":"dark","reducedMotion":"reduce","locale":"fr-FR","extraHTTPHeaders":{"X-Probe":"retained"}}"#).unwrap();
        let control = storage.context_emulation_handle();
        let reader = storage.clone();
        drop(storage);
        control.configure_geolocation(r#"{"colorScheme":"light","reducedMotion":"no-preference","locale":"en-US","permissions":[{"permissions":["geolocation"]}],"geolocation":{"latitude":41,"longitude":-73,"accuracy":7}}"#).unwrap();
        reader.with_emulation(|options| {
            assert_eq!(options.color_scheme.as_deref(), Some("dark"));
            assert_eq!(options.reduced_motion.as_deref(), Some("reduce"));
            assert_eq!(options.locale.as_deref(), Some("fr-FR"));
            assert_eq!(
                options
                    .extra_http_headers
                    .get("X-Probe")
                    .map(String::as_str),
                Some("retained")
            );
            assert_eq!(options.geolocation.as_ref().unwrap().latitude, 41.0);
            assert!(crate::geolocation_config::granted(
                &options.permissions,
                "http://localhost",
                "geolocation"
            ));
        });
        assert!(control
            .configure_geolocation(r#"{"geolocation":{"latitude":100,"longitude":0}}"#)
            .is_err());
        assert_eq!(
            reader.with_emulation(|options| options.geolocation.as_ref().unwrap().latitude),
            41.0
        );
        control.configure_geolocation("{}").unwrap();
        assert!(reader.with_emulation(
            |options| options.geolocation.is_none() && options.permissions.is_empty()
        ));
    }

    #[test]
    fn extra_headers_replace_only_headers_on_the_retained_native_context() {
        let storage = BrowserStorage::default();
        storage.configure_emulation(r#"{"colorScheme":"dark","locale":"fr-FR","geolocation":{"latitude":41,"longitude":-73},"extraHTTPHeaders":{"X-Old":"old"}}"#).unwrap();
        let control = storage.context_emulation_handle();
        let reader = storage.clone();
        let mut expected = reader.with_emulation(|options| serde_json::to_value(options).unwrap());
        drop(storage);
        let headers = std::collections::BTreeMap::from([("X-Probe".into(), "fresh".into())]);
        control.set_extra_http_headers(headers.clone()).unwrap();
        expected["extraHTTPHeaders"] = serde_json::to_value(headers).unwrap();
        assert_eq!(
            reader.with_emulation(|options| serde_json::to_value(options).unwrap()),
            expected
        );
        control.set_extra_http_headers(Default::default()).unwrap();
        expected["extraHTTPHeaders"] = serde_json::json!({});
        assert_eq!(
            reader.with_emulation(|options| serde_json::to_value(options).unwrap()),
            expected
        );
    }

    #[test]
    fn unavailable_context_rejects_header_updates() {
        let storage = BrowserStorage::default();
        let control = storage.context_emulation_handle();
        let poisoned = control.0.clone();
        assert!(std::panic::catch_unwind(move || {
            let _guard = poisoned.write().unwrap();
            panic!("native context writer failed");
        })
        .is_err());
        let hints = storage.client_hints(turbo_surf_core::request_context::ClientHints::default());
        let url = "https://scheme.test/";
        hints.observe(url, Some("Sec-CH-Prefers-Color-Scheme"), false);
        assert_eq!(
            hints.headers(
                url,
                &Default::default(),
                &turbo_surf_core::fingerprint::default_profile()
            )["sec-ch-prefers-color-scheme"],
            turbo_surf_core::host_preferences::color_scheme()
        );
        assert_eq!(
            control
                .set_extra_http_headers(Default::default())
                .unwrap_err(),
            "Context preferences unavailable"
        );
    }
}
