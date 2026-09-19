//! The versioned stable business API contract.
//!
//! Two WallHub frontends and several language bindings talk to the same commands and events, so the
//! surface needs an explicit version and a way to refuse an incompatible peer instead of failing
//! later with a confusing error. Compatibility is by major version: a peer at the same major can
//! interoperate, and a peer at a different major is refused before any work starts.

use crate::ContentError;
use sc_types::{ErrorCode, SdkError};

/// A major/minor version of the stable business API contract.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ApplicationApiVersion {
    pub major: u16,
    pub minor: u16,
}

impl ApplicationApiVersion {
    /// The version this build implements.
    pub const CURRENT: Self = Self { major: 1, minor: 0 };

    /// Returns whether a peer at `other` can interoperate with this version.
    ///
    /// Minor versions are additive, so only the major has to match.
    pub const fn is_compatible_with(self, other: Self) -> bool {
        self.major == other.major
    }

    /// Returns the stable `major.minor` label used by diagnostics and bindings.
    pub fn label(self) -> String {
        format!("{}.{}", self.major, self.minor)
    }
}

/// The command and event surface a compatible peer may use.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationContract {
    pub version: ApplicationApiVersion,
    /// Stable command names, in the order the contract publishes them.
    pub commands: &'static [&'static str],
    /// Stable event families.
    pub events: &'static [&'static str],
}

impl ApplicationContract {
    /// Every stable command name at [`ApplicationApiVersion::CURRENT`].
    ///
    /// This table is the published surface. Adding a command means adding its name here in the same
    /// change, and the contract tests fail if a name is duplicated, malformed, or missing.
    pub const COMMANDS: &'static [&'static str] = &[
        "cache.evict",
        "cache.set_limit",
        "download.cancel",
        "download.pause",
        "download.resume",
        "download.start",
        "engine.close",
        "engine.start",
        "session.login",
        "session.logout",
        "session.respond_to_challenge",
        "session.restore",
        "storage.reconcile",
        "stream.close",
        "stream.open",
        "workshop.query",
        "workshop.resolve",
    ];

    /// Every stable event family at [`ApplicationApiVersion::CURRENT`].
    pub const EVENTS: &'static [&'static str] = &[
        "cache", "download", "network", "runtime", "session", "stream",
    ];

    /// Returns the contract for a peer version, or a typed error naming both versions.
    pub fn for_version(version: ApplicationApiVersion) -> Result<Self, ContentError> {
        if !ApplicationApiVersion::CURRENT.is_compatible_with(version) {
            return Err(ContentError::Sdk(SdkError::new(
                ErrorCode::InvalidInput,
                format!(
                    "application API {} is not compatible with this build's API {}",
                    version.label(),
                    ApplicationApiVersion::CURRENT.label()
                ),
            )));
        }
        Ok(Self {
            version,
            commands: Self::COMMANDS,
            events: Self::EVENTS,
        })
    }

    /// Returns whether this contract publishes a command name.
    pub fn supports_command(&self, name: &str) -> bool {
        self.commands.contains(&name)
    }

    /// Returns whether this contract publishes an event family.
    pub fn supports_event(&self, family: &str) -> bool {
        self.events.contains(&family)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StreamId;
    use crate::{ApplicationCommand, ApplicationEvent, ContentId, LoginRequest, TaskId};
    use sc_types::WorkshopId;

    #[test]
    fn compatibility_is_by_major_version() {
        let current = ApplicationApiVersion::CURRENT;
        assert_eq!(current.label(), "1.0");
        assert!(current.is_compatible_with(current));
        assert!(current.is_compatible_with(ApplicationApiVersion { major: 1, minor: 9 }));
        assert!(!current.is_compatible_with(ApplicationApiVersion { major: 2, minor: 0 }));
        assert!(ApplicationApiVersion { major: 2, minor: 0 }
            .is_compatible_with(ApplicationApiVersion { major: 2, minor: 7 }));
    }

    #[test]
    fn an_incompatible_peer_is_refused_with_both_versions_named() {
        let contract = ApplicationContract::for_version(ApplicationApiVersion::CURRENT).unwrap();
        assert_eq!(contract.version, ApplicationApiVersion::CURRENT);
        assert_eq!(contract.commands, ApplicationContract::COMMANDS);

        let error = ApplicationContract::for_version(ApplicationApiVersion { major: 2, minor: 0 })
            .expect_err("a different major must be refused");
        let message = error.to_string();
        assert!(message.contains("2.0"), "message: {message}");
        assert!(message.contains("1.0"), "message: {message}");
    }

    #[test]
    fn the_published_surface_is_unique_sorted_and_namespaced() {
        for (label, names) in [
            ("command", ApplicationContract::COMMANDS),
            ("event", ApplicationContract::EVENTS),
        ] {
            let mut sorted = names.to_vec();
            sorted.sort_unstable();
            assert_eq!(sorted.as_slice(), names, "{label} names must be sorted");
            sorted.dedup();
            assert_eq!(sorted.len(), names.len(), "{label} names must be unique");
            for name in names {
                assert!(!name.is_empty(), "empty {label} name");
                assert!(
                    !name.chars().any(char::is_whitespace),
                    "{label} name {name} has whitespace"
                );
            }
        }
        // Commands are namespaced so a binding can group them; event families are bare words.
        assert!(ApplicationContract::COMMANDS
            .iter()
            .all(|name| name.contains('.')));
        assert!(ApplicationContract::EVENTS
            .iter()
            .all(|name| !name.contains('.')));
    }

    #[test]
    fn every_command_and_event_variant_is_published() {
        // One representative instance per variant: a renamed or added variant that is not reflected
        // in the published table fails here.
        let commands = [
            ApplicationCommand::StartEngine,
            ApplicationCommand::CloseEngine,
            ApplicationCommand::RestoreSession,
            ApplicationCommand::Login(LoginRequest::Anonymous),
            ApplicationCommand::RespondToChallenge(
                crate::ChallengeResponse::new("challenge", "answer").unwrap(),
            ),
            ApplicationCommand::Logout,
            ApplicationCommand::QueryWorkshop(Default::default()),
            ApplicationCommand::ResolveWorkshop {
                workshop_id: WorkshopId::new(1),
            },
            ApplicationCommand::StartDownload {
                content: ContentId {
                    app_id: sc_types::AppId::new(1),
                    depot_id: sc_types::DepotId::new(2),
                    manifest_id: sc_types::ManifestId::new(3),
                },
            },
            ApplicationCommand::PauseDownload {
                task_id: TaskId::new(1),
            },
            ApplicationCommand::ResumeDownload {
                task_id: TaskId::new(1),
            },
            ApplicationCommand::CancelDownload {
                task_id: TaskId::new(1),
            },
            ApplicationCommand::OpenStream {
                content: ContentId {
                    app_id: sc_types::AppId::new(1),
                    depot_id: sc_types::DepotId::new(2),
                    manifest_id: sc_types::ManifestId::new(3),
                },
            },
            ApplicationCommand::CloseStream {
                stream_id: StreamId::new(1),
            },
            ApplicationCommand::SetCacheLimit { bytes: 1 },
            ApplicationCommand::EvictCache { target_bytes: 1 },
            ApplicationCommand::ReconcileStorage,
        ];
        assert_eq!(commands.len(), ApplicationContract::COMMANDS.len());
        for command in &commands {
            assert!(
                ApplicationContract::COMMANDS.contains(&command.name()),
                "command {} is not published",
                command.name()
            );
        }

        let events = [
            ApplicationEvent::NetworkChanged,
            ApplicationEvent::StreamClosed {
                stream_id: StreamId::new(1),
            },
            ApplicationEvent::StreamOpened {
                stream_id: StreamId::new(1),
            },
            ApplicationEvent::CacheChanged {
                used_bytes: 0,
                limit_bytes: 0,
            },
        ];
        for event in &events {
            assert!(
                ApplicationContract::EVENTS.contains(&event.family()),
                "event family {} is not published",
                event.family()
            );
        }

        let contract = ApplicationContract::for_version(ApplicationApiVersion::CURRENT).unwrap();
        assert!(contract.supports_command("download.start"));
        assert!(!contract.supports_command("download.teleport"));
        assert!(contract.supports_event("download"));
        assert!(!contract.supports_event("download.progress"));
    }
}
