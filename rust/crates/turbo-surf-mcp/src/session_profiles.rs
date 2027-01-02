//! Selected native identity is owned by one Session, never a process global.
pub(super) use turbo_surf_core::request_context::ProfileOverrides;
use turbo_surf_core::request_context::{ClientHints, ProfileSelection};

pub(super) fn selection() -> ProfileSelection {
    #[cfg(feature = "impersonate")]
    {
        ProfileSelection::RegistryDefault
    }
    #[cfg(not(feature = "impersonate"))]
    {
        ProfileSelection::HostSelected
    }
}
impl crate::Session {
    pub(super) fn profile_hints(&self) -> ClientHints {
        self.client_hints
            .clone()
            .with_profile_overrides(self.strategy.profiles.clone(), selection())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sessions_and_named_owners_do_not_share_profile_choices() {
        let mut one = crate::Session::default();
        let two = crate::Session::default();
        one.strategy
            .profiles
            .select_baseline("https://one.test/a")
            .unwrap();
        assert_eq!(
            one.profile_for("https://one.test/b"),
            turbo_surf_core::fingerprint::default_profile()
        );
        assert!(!two.strategy.profiles.contains("https://one.test/"));
        assert_eq!(
            one.profile_for("https://two.test/"),
            selection().profile_for("https://two.test/")
        );
    }
    #[tokio::test]
    async fn retained_work_session_clones_and_commits_only_owned_choices() {
        let mut source = crate::Session::default();
        source
            .strategy
            .profiles
            .select_baseline("https://one.test/")
            .unwrap();
        let mut discarded = crate::auto_crawl::working_session(&mut source)
            .await
            .unwrap();
        discarded
            .session
            .strategy
            .profiles
            .select_baseline("https://discard.test/")
            .unwrap();
        drop(discarded);
        assert!(!source.strategy.profiles.contains("https://discard.test/"));
        let mut work = crate::auto_crawl::working_session(&mut source)
            .await
            .unwrap();
        assert!(work.session.strategy.profiles.contains("https://one.test/"));
        assert!(!work.session.strategy.profile_stage_allowed);
        assert!(source.strategy.profile_stage_allowed);
        work.session
            .strategy
            .profiles
            .select_baseline("https://two.test/")
            .unwrap();
        crate::auto_crawl::finish_work(&mut source, work)
            .await
            .unwrap();
        assert!(source.strategy.profiles.contains("https://two.test/"));
        assert!(source.strategy.profile_stage_allowed);
    }
}
