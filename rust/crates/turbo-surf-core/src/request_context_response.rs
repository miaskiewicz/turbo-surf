//! One response parser shared by native ingestion and successful staged commits.
use super::{ClientHints, RequestContext};

fn clears_client_hints(value: &str) -> bool {
    value
        .split(',')
        .any(|item| matches!(item.trim(), "\"clientHints\"" | "\"cache\"" | "\"*\""))
}
impl ClientHints {
    /// Observe actual response fields without replacing this owner's shared opt-in store.
    /// Accept-CH is independent of credentials; clearing follows Fetch credential admission.
    pub fn observe_response_headers<'a>(
        &self,
        context: Option<&RequestContext>,
        target: &str,
        headers: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        let sends_credentials = context.is_none_or(|context| context.sends_credentials(target));
        let mut accept = Vec::new();
        let mut clear = false;
        for (name, value) in headers {
            if name.eq_ignore_ascii_case("accept-ch") {
                accept.push(value);
            } else if sends_credentials && name.eq_ignore_ascii_case("clear-site-data") {
                clear |= clears_client_hints(value);
            }
        }
        let accept = (!accept.is_empty()).then(|| accept.join(", "));
        self.observe(target, accept.as_deref(), clear);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request_context::{Credentials, Destination, RequestMode};
    use std::collections::BTreeSet;

    fn names(hints: &ClientHints, origin: &str) -> Option<BTreeSet<String>> {
        hints.0.origins.lock().unwrap().get(origin).cloned()
    }
    fn context(credentials: Credentials) -> RequestContext {
        RequestContext {
            credentials,
            ..RequestContext::resource(
                "https://one.test/doc",
                Destination::Empty,
                RequestMode::Cors,
            )
        }
    }
    #[test]
    fn repeated_case_insensitive_accept_fields_share_native_parsing() {
        let hints = ClientHints::default();
        let shared = hints.clone();
        hints.observe_response_headers(
            None,
            "https://one.test/path",
            [
                ("aCcEpT-cH", "Sec-CH-UA-Arch"),
                ("ACCEPT-CH", "SEC-CH-UA-Bitness, Device-Memory"),
                ("other", "ignored"),
            ],
        );
        assert_eq!(
            names(&shared, "https://one.test"),
            Some(BTreeSet::from([
                "sec-ch-ua-arch".into(),
                "sec-ch-ua-bitness".into(),
                "device-memory".into()
            ]))
        );
        assert!(names(&shared, "https://two.test").is_none());
    }
    #[test]
    fn clearing_and_accept_replacement_follow_exact_existing_order() {
        let hints = ClientHints::default();
        for token in ["\"clientHints\"", "\"cache\"", "\"*\""] {
            hints.observe("https://one.test/", Some("Old"), false);
            hints.observe_response_headers(None, "https://one.test/", [("Clear-Site-Data", token)]);
            assert!(names(&hints, "https://one.test").is_none());
        }
        hints.observe("https://one.test/", Some("Old"), false);
        hints.observe_response_headers(
            None,
            "https://one.test/",
            [
                ("Clear-Site-Data", "\"cookies\", \"storage\""),
                ("clear-site-data", "\"clienthints\""),
            ],
        );
        assert_eq!(
            names(&hints, "https://one.test"),
            Some(BTreeSet::from(["old".into()]))
        );
        hints.observe_response_headers(
            None,
            "https://one.test/",
            [
                ("clear-site-data", "\"*\""),
                ("accept-ch", "New"),
                ("accept-ch", ""),
            ],
        );
        assert_eq!(
            names(&hints, "https://one.test"),
            Some(BTreeSet::from(["new".into(), "".into()]))
        );
        hints.observe_response_headers(None, "https://one.test/", std::iter::empty());
        assert_eq!(names(&hints, "https://one.test").unwrap().len(), 2);
    }
    #[test]
    fn credentialless_response_can_set_but_cannot_clear_opt_ins() {
        let hints = ClientHints::default();
        let omit = context(Credentials::Omit);
        hints.observe("https://one.test/", Some("Old"), false);
        hints.observe_response_headers(
            Some(&omit),
            "https://one.test/",
            [("clear-site-data", "\"*\"")],
        );
        assert_eq!(
            names(&hints, "https://one.test").unwrap(),
            BTreeSet::from(["old".into()])
        );
        hints.observe_response_headers(
            Some(&omit),
            "https://one.test/",
            [("clear-site-data", "\"*\""), ("accept-ch", "New")],
        );
        assert_eq!(
            names(&hints, "https://one.test").unwrap(),
            BTreeSet::from(["new".into()])
        );
        let include = context(Credentials::Include);
        hints.observe_response_headers(
            Some(&include),
            "https://one.test/",
            [("clear-site-data", "\"*\"")],
        );
        assert!(names(&hints, "https://one.test").is_none());
    }
    #[test]
    fn untrustworthy_and_invalid_origins_never_change_opt_ins() {
        let hints = ClientHints::default();
        for url in ["http://outside.test/", "invalid", "data:text/html,test"] {
            hints.observe_response_headers(
                None,
                url,
                [
                    ("accept-ch", "Sec-CH-UA-Arch"),
                    ("clear-site-data", "\"*\""),
                ],
            );
        }
        assert!(hints.0.origins.lock().unwrap().is_empty());
        hints.observe_response_headers(
            None,
            "http://127.0.0.1/",
            [("accept-ch", "Sec-CH-UA-Arch")],
        );
        assert!(names(&hints, "http://127.0.0.1").is_some());
    }
}
