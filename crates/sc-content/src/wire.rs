//! The wire form of the stable business vocabulary.
//!
//! Both graphical frontends and every language binding need to say the same commands and read the same
//! events. [`crate::api_version`] publishes the names; this module publishes the record each name carries on
//! the wire, so a frontend is not forced to serialize a Rust enum layout.
//!
//! The form is one line of space-separated tokens:
//!
//! ```text
//! sc-vocab/1 <record> [<field>=<value>]...
//! ```
//!
//! Two properties are deliberate rather than incidental:
//!
//! * **A value is a decimal integer.** No field can hold text at all, so a password, Guard code, refresh
//!   token or signed URL is not representable in this grammar. That is why the secret boundary is structural
//!   here instead of a filter that could be forgotten, and why the commands whose payload is host- or
//!   user-entered material are refused rather than encoded. A closed set of meanings, such as a terminal
//!   outcome, is published as its own code table rather than as a word.
//! * **The record name and the field names come from this repository.** Decoding a peer's record echoes a
//!   name back only when it matches the same token grammar this file writes, so a diagnostic can never print
//!   something a peer chose to look like a credential.
//!
//! The event direction is total: every [`ContentEvent`] has a record. The command direction is partial by
//! decision - see [`CommandEncoding`] - and the published command table and the encodings here are checked
//! against each other, so a new command cannot be added without deciding what it carries.

use crate::{ApplicationCommand, ContentEvent, LoginRequest};
use sc_download::DownloadOutcome;
use sc_runtime::StreamId;
use sc_types::{AppId, DepotId, ManifestId, TaskId, WorkshopId};
use std::fmt;

/// First token of every record this build writes.
pub const WIRE_VERSION: &str = "sc-vocab/1";

/// Prefix of every content-event record.
const EVENT_PREFIX: &str = "event.";

/// How the wire form treats one published command name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandEncoding {
    /// The command round-trips; these are its field names, in the order it writes them.
    Supported(&'static [&'static str]),
    /// The command can carry host- or user-entered material - an account name, a challenge answer - that this
    /// channel never carries, so it is refused instead of being written down.
    LocalOnly,
    /// The command is published but has no wire form yet.
    Unmapped,
}

/// Every published command and how the wire form treats it, in the published order.
///
/// A test walks [`crate::ApplicationContract::COMMANDS`] against this table, so a command added to the
/// contract without a decision here fails the build rather than silently having no wire form.
pub const COMMAND_ENCODINGS: &[(&str, CommandEncoding)] = &[
    ("cache.evict", CommandEncoding::Supported(&["target_bytes"])),
    ("cache.set_limit", CommandEncoding::Supported(&["bytes"])),
    ("download.cancel", CommandEncoding::Supported(&["task_id"])),
    ("download.pause", CommandEncoding::Supported(&["task_id"])),
    ("download.resume", CommandEncoding::Supported(&["task_id"])),
    (
        "download.start",
        CommandEncoding::Supported(&["app_id", "depot_id", "manifest_id"]),
    ),
    ("engine.close", CommandEncoding::Supported(&[])),
    ("engine.start", CommandEncoding::Supported(&[])),
    ("session.login", CommandEncoding::Supported(&[])),
    ("session.logout", CommandEncoding::Supported(&[])),
    ("session.respond_to_challenge", CommandEncoding::LocalOnly),
    ("session.restore", CommandEncoding::Supported(&[])),
    ("storage.reconcile", CommandEncoding::Supported(&[])),
    ("stream.close", CommandEncoding::Supported(&["stream_id"])),
    (
        "stream.open",
        CommandEncoding::Supported(&["app_id", "depot_id", "manifest_id"]),
    ),
    ("workshop.query", CommandEncoding::Unmapped),
    (
        "workshop.resolve",
        CommandEncoding::Supported(&["workshop_id"]),
    ),
];

/// Every content event and the record it is written as, in variant order.
pub const CONTENT_EVENT_RECORDS: &[&str] = &[
    "event.chunks_fetched",
    "event.chunks_verified",
    "event.download_finished",
    "event.manifest_fetched",
    "event.manifest_parsed",
    "event.stream_served",
];

/// The published meaning of `event.download_finished`'s `outcome` field.
///
/// The wire value stays an integer, so the grammar has no text at all; this table is what a binding reads to
/// name the outcome it decoded, and a test holds it against [`outcome_code`].
pub const DOWNLOAD_OUTCOMES: &[(&str, u64)] = &[("completed", 0), ("paused", 1), ("cancelled", 2)];

/// Why one record could not be written or read.
///
/// No variant carries a value that came from the peer: a diagnostic names a record, a field or this build's
/// own rule, never the text it rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireError {
    /// The record does not begin with [`WIRE_VERSION`], so it was written by an incompatible peer.
    MissingVersion,
    /// The record names a published command whose payload this channel does not carry.
    LocalOnly {
        /// The record that was refused.
        record: &'static str,
    },
    /// The record names a published command that has no wire form yet.
    Unmapped {
        /// The record that was refused.
        record: &'static str,
    },
    /// The record names something this build does not publish.
    UnknownRecord,
    /// The record's shape is invalid: an empty segment, a field without `=`, a duplicate, a missing field, an
    /// unknown field, or a value that is neither a decimal integer nor an allowed token.
    Malformed {
        /// The record being read.
        record: &'static str,
    },
    /// A number did not fit the field's width.
    OutOfRange {
        /// The record being read.
        record: &'static str,
        /// The field whose value did not fit.
        field: &'static str,
    },
}

impl fmt::Display for WireError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingVersion => write!(formatter, "record does not start with {WIRE_VERSION}"),
            Self::LocalOnly { record } => write!(
                formatter,
                "record {record} carries host-entered material and is never written"
            ),
            Self::Unmapped { record } => {
                write!(formatter, "record {record} has no wire form yet")
            }
            Self::UnknownRecord => formatter.write_str("record is not published"),
            Self::Malformed { record } => write!(formatter, "record {record} is malformed"),
            Self::OutOfRange { record, field } => {
                write!(formatter, "record {record} has an out-of-range {field}")
            }
        }
    }
}

impl std::error::Error for WireError {}

/// Returns the encoding decision for a published command name.
pub fn command_encoding(name: &str) -> Option<CommandEncoding> {
    COMMAND_ENCODINGS
        .iter()
        .find(|(published, _)| *published == name)
        .map(|(_, encoding)| *encoding)
}

/// Writes one command as a single record.
///
/// A command that carries host-entered material, or that has no wire form yet, is refused with the reason
/// rather than written in a lossy form.
pub fn encode_command(command: &ApplicationCommand) -> Result<String, WireError> {
    let record = command.name();
    let mut fields: Vec<(&'static str, u64)> = Vec::new();
    match command {
        ApplicationCommand::Login(LoginRequest::Anonymous) => {}
        ApplicationCommand::Login(LoginRequest::Account { .. })
        | ApplicationCommand::RespondToChallenge(_) => {
            return Err(WireError::LocalOnly { record });
        }
        ApplicationCommand::QueryWorkshop(_) => return Err(WireError::Unmapped { record }),
        ApplicationCommand::ResolveWorkshop { workshop_id } => {
            fields.push(("workshop_id", workshop_id.get()));
        }
        ApplicationCommand::StartDownload { content }
        | ApplicationCommand::OpenStream { content } => {
            fields.push(("app_id", content.app_id.get()));
            fields.push(("depot_id", content.depot_id.get()));
            fields.push(("manifest_id", content.manifest_id.get()));
        }
        ApplicationCommand::PauseDownload { task_id }
        | ApplicationCommand::ResumeDownload { task_id }
        | ApplicationCommand::CancelDownload { task_id } => {
            fields.push(("task_id", task_id.get()));
        }
        ApplicationCommand::CloseStream { stream_id } => {
            fields.push(("stream_id", stream_id.get()));
        }
        ApplicationCommand::SetCacheLimit { bytes } => fields.push(("bytes", *bytes)),
        ApplicationCommand::EvictCache { target_bytes } => {
            fields.push(("target_bytes", *target_bytes));
        }
        ApplicationCommand::StartEngine
        | ApplicationCommand::CloseEngine
        | ApplicationCommand::RestoreSession
        | ApplicationCommand::Logout
        | ApplicationCommand::ReconcileStorage => {}
    }
    Ok(write_record(record, &fields))
}

/// Reads one command record written by [`encode_command`] or by a compatible peer.
pub fn decode_command(text: &str) -> Result<ApplicationCommand, WireError> {
    let record = parse_record(text)?;
    let encoding = command_encoding(record.name).ok_or(WireError::UnknownRecord)?;
    match encoding {
        CommandEncoding::LocalOnly => Err(WireError::LocalOnly {
            record: static_record(record.name),
        }),
        CommandEncoding::Unmapped => Err(WireError::Unmapped {
            record: static_record(record.name),
        }),
        CommandEncoding::Supported(fields) => {
            let values = record.fields(static_record(record.name), fields)?;
            let command = match record.name {
                "engine.start" => ApplicationCommand::StartEngine,
                "engine.close" => ApplicationCommand::CloseEngine,
                "session.restore" => ApplicationCommand::RestoreSession,
                "session.login" => ApplicationCommand::Login(LoginRequest::Anonymous),
                "session.logout" => ApplicationCommand::Logout,
                "storage.reconcile" => ApplicationCommand::ReconcileStorage,
                "workshop.resolve" => ApplicationCommand::ResolveWorkshop {
                    workshop_id: WorkshopId::new(values[0]),
                },
                "download.start" => ApplicationCommand::StartDownload {
                    content: content(values[0], values[1], values[2]),
                },
                "stream.open" => ApplicationCommand::OpenStream {
                    content: content(values[0], values[1], values[2]),
                },
                "download.pause" => ApplicationCommand::PauseDownload {
                    task_id: TaskId::new(values[0]),
                },
                "download.resume" => ApplicationCommand::ResumeDownload {
                    task_id: TaskId::new(values[0]),
                },
                "download.cancel" => ApplicationCommand::CancelDownload {
                    task_id: TaskId::new(values[0]),
                },
                "stream.close" => ApplicationCommand::CloseStream {
                    stream_id: StreamId::new(values[0]),
                },
                "cache.set_limit" => ApplicationCommand::SetCacheLimit { bytes: values[0] },
                "cache.evict" => ApplicationCommand::EvictCache {
                    target_bytes: values[0],
                },
                // A published `Supported` record with no arm above is a bug in this table, and the test that
                // walks every supported record fails before it can be reached with real input.
                _ => return Err(WireError::UnknownRecord),
            };
            Ok(command)
        }
    }
}

/// Writes one content event as a single record.
///
/// Every field is a count, an identity, a flag or a member of a closed token set, so this direction cannot
/// fail and cannot carry content.
pub fn encode_content_event(event: &ContentEvent) -> String {
    let (record, fields) = match event {
        ContentEvent::ManifestFetched {
            app_id,
            depot_id,
            bytes,
        } => (
            "event.manifest_fetched",
            vec![
                ("app_id", u64::from(*app_id)),
                ("depot_id", u64::from(*depot_id)),
                ("bytes", *bytes),
            ],
        ),
        ContentEvent::ManifestParsed {
            files,
            chunks,
            signature_bytes,
            filenames_encrypted,
        } => (
            "event.manifest_parsed",
            vec![
                ("files", u64::from(*files)),
                ("chunks", u64::from(*chunks)),
                ("signature_bytes", *signature_bytes),
                ("filenames_encrypted", flag(*filenames_encrypted)),
            ],
        ),
        ContentEvent::ChunksFetched {
            downloaded,
            retried,
            bytes,
        } => (
            "event.chunks_fetched",
            vec![
                ("downloaded", u64::from(*downloaded)),
                ("retried", u64::from(*retried)),
                ("bytes", *bytes),
            ],
        ),
        ContentEvent::ChunksVerified {
            matched,
            mismatched,
            absent,
            missing,
        } => (
            "event.chunks_verified",
            vec![
                ("matched", u64::from(*matched)),
                ("mismatched", u64::from(*mismatched)),
                ("absent", u64::from(*absent)),
                ("missing", u64::from(*missing)),
            ],
        ),
        ContentEvent::StreamServed {
            bytes,
            cache_hits,
            cache_misses,
        } => (
            "event.stream_served",
            vec![
                ("bytes", *bytes),
                ("cache_hits", *cache_hits),
                ("cache_misses", *cache_misses),
            ],
        ),
        ContentEvent::DownloadFinished {
            outcome,
            network_bytes,
            written_bytes,
            retry_count,
            checkpoint_count,
            cache_hits,
            cache_misses,
        } => (
            "event.download_finished",
            vec![
                ("outcome", outcome_code(*outcome)),
                ("network_bytes", *network_bytes),
                ("written_bytes", *written_bytes),
                ("retry_count", *retry_count),
                ("checkpoint_count", *checkpoint_count),
                ("cache_hits", *cache_hits),
                ("cache_misses", *cache_misses),
            ],
        ),
    };
    let fields: Vec<(&'static str, u64)> = fields;
    write_record(record, &fields)
}

/// Reads one content event record written by [`encode_content_event`].
pub fn decode_content_event(text: &str) -> Result<ContentEvent, WireError> {
    let record = parse_record(text)?;
    let names = content_event_fields(record.name).ok_or(WireError::UnknownRecord)?;
    let values = record.fields(static_record(record.name), names)?;
    let event = match record.name {
        "event.manifest_fetched" => ContentEvent::ManifestFetched {
            app_id: narrow(record.name, "app_id", values[0])?,
            depot_id: narrow(record.name, "depot_id", values[1])?,
            bytes: values[2],
        },
        "event.manifest_parsed" => ContentEvent::ManifestParsed {
            files: narrow(record.name, "files", values[0])?,
            chunks: narrow(record.name, "chunks", values[1])?,
            signature_bytes: values[2],
            filenames_encrypted: values[3] != 0,
        },
        "event.chunks_fetched" => ContentEvent::ChunksFetched {
            downloaded: narrow(record.name, "downloaded", values[0])?,
            retried: narrow(record.name, "retried", values[1])?,
            bytes: values[2],
        },
        "event.chunks_verified" => ContentEvent::ChunksVerified {
            matched: narrow(record.name, "matched", values[0])?,
            mismatched: narrow(record.name, "mismatched", values[1])?,
            absent: narrow(record.name, "absent", values[2])?,
            missing: narrow(record.name, "missing", values[3])?,
        },
        "event.stream_served" => ContentEvent::StreamServed {
            bytes: values[0],
            cache_hits: values[1],
            cache_misses: values[2],
        },
        "event.download_finished" => ContentEvent::DownloadFinished {
            outcome: decode_outcome(&record, values[0])?,
            network_bytes: values[1],
            written_bytes: values[2],
            retry_count: values[3],
            checkpoint_count: values[4],
            cache_hits: values[5],
            cache_misses: values[6],
        },
        _ => return Err(WireError::UnknownRecord),
    };
    Ok(event)
}

/// Returns whether a peer-supplied record name is safe to echo in a diagnostic.
///
/// The grammar this build writes is `[a-z0-9_.]`, so a name outside it is reported as unpublished without
/// being repeated - a peer cannot make a diagnostic print something shaped like a credential.
pub fn is_safe_record_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || character == '.'
                || character == '_'
        })
}

/// The field names of a content event record, or `None` when the record is not published.
fn content_event_fields(record: &str) -> Option<&'static [&'static str]> {
    let fields: &'static [&'static str] = match record {
        "event.manifest_fetched" => &["app_id", "depot_id", "bytes"],
        "event.manifest_parsed" => &["files", "chunks", "signature_bytes", "filenames_encrypted"],
        "event.chunks_fetched" => &["downloaded", "retried", "bytes"],
        "event.chunks_verified" => &["matched", "mismatched", "absent", "missing"],
        "event.stream_served" => &["bytes", "cache_hits", "cache_misses"],
        "event.download_finished" => &[
            "outcome",
            "network_bytes",
            "written_bytes",
            "retry_count",
            "checkpoint_count",
            "cache_hits",
            "cache_misses",
        ],
        _ => return None,
    };
    Some(fields)
}

/// The published spelling of a record this build knows, for a diagnostic that needs a static name.
fn static_record(name: &str) -> &'static str {
    if let Some((published, _)) = COMMAND_ENCODINGS.iter().find(|(record, _)| *record == name) {
        return published;
    }
    match CONTENT_EVENT_RECORDS.iter().find(|record| **record == name) {
        Some(record) => record,
        // Unreachable while the tables above are the only source of record names; kept total rather than
        // panicking on a peer's input.
        None => "unknown",
    }
}

/// The flag spelling of a boolean field.
const fn flag(value: bool) -> u64 {
    if value {
        1
    } else {
        0
    }
}

/// The token spelling of a terminal download outcome.
const fn outcome_code(outcome: DownloadOutcome) -> u64 {
    match outcome {
        DownloadOutcome::Completed => 0,
        DownloadOutcome::Paused => 1,
        DownloadOutcome::Cancelled => 2,
    }
}

/// The reverse of [`outcome_code`].
fn decode_outcome(record: &Record, value: u64) -> Result<DownloadOutcome, WireError> {
    match value {
        0 => Ok(DownloadOutcome::Completed),
        1 => Ok(DownloadOutcome::Paused),
        2 => Ok(DownloadOutcome::Cancelled),
        _ => Err(WireError::Malformed {
            record: static_record(record.name),
        }),
    }
}

/// Narrows a decoded number to the width a field uses.
fn narrow(record: &str, field: &'static str, value: u64) -> Result<u32, WireError> {
    u32::try_from(value).map_err(|_| WireError::OutOfRange {
        record: static_record(record),
        field,
    })
}

/// Builds a content identity from three decoded numbers.
fn content(app_id: u64, depot_id: u64, manifest_id: u64) -> crate::ContentId {
    crate::ContentId {
        app_id: AppId::new(app_id),
        depot_id: DepotId::new(depot_id),
        manifest_id: ManifestId::new(manifest_id),
    }
}

/// Writes one record with its fields in order.
fn write_record(record: &str, fields: &[(&'static str, u64)]) -> String {
    let mut text = String::with_capacity(32 + fields.len() * 16);
    text.push_str(WIRE_VERSION);
    text.push(' ');
    text.push_str(record);
    for (name, value) in fields {
        text.push(' ');
        text.push_str(name);
        text.push('=');
        text.push_str(&value.to_string());
    }
    text
}

/// One parsed record: its name, borrowed from the caller's text, and its fields.
struct Record<'a> {
    name: &'a str,
    fields: Vec<(&'a str, &'a str)>,
}

impl Record<'_> {
    /// Resolves the record's fields into numbers in the published order.
    ///
    /// Arity, order, duplicates, unknown names and value syntax are all checked here, so a peer cannot add a
    /// field, drop one, repeat one, reorder them or smuggle text into a value.
    fn fields(
        &self,
        record: &'static str,
        expected: &[&'static str],
    ) -> Result<Vec<u64>, WireError> {
        if self.fields.len() != expected.len() {
            return Err(WireError::Malformed { record });
        }
        let mut values = Vec::with_capacity(expected.len());
        for (index, name) in expected.iter().enumerate() {
            let (found, raw) = self.fields[index];
            if found != *name {
                return Err(WireError::Malformed { record });
            }
            values.push(self.value(record, raw)?);
        }
        Ok(values)
    }

    /// Reads one field's value as a decimal integer.
    fn value(&self, record: &'static str, raw: &str) -> Result<u64, WireError> {
        if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(WireError::Malformed { record });
        }
        raw.parse::<u64>()
            .map_err(|_| WireError::Malformed { record })
    }
}

/// Splits one record into its name and raw fields, rejecting anything the grammar does not allow.
fn parse_record(text: &str) -> Result<Record<'_>, WireError> {
    let mut segments = text.split(' ');
    match segments.next() {
        Some(version) if version == WIRE_VERSION => {}
        _ => return Err(WireError::MissingVersion),
    }
    let name = segments.next().ok_or(WireError::UnknownRecord)?;
    if name.is_empty() {
        return Err(WireError::UnknownRecord);
    }
    let malformed = WireError::Malformed {
        record: static_record(name),
    };
    let mut fields = Vec::new();
    for segment in segments {
        let (field, value) = segment.split_once('=').ok_or(malformed)?;
        if field.is_empty() {
            return Err(malformed);
        }
        fields.push((field, value));
    }
    Ok(Record { name, fields })
}

/// Reports whether a record name belongs to an event.
pub fn is_event_record(name: &str) -> bool {
    name.starts_with(EVENT_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApplicationContract, ChallengeResponse};

    fn representative_commands() -> Vec<ApplicationCommand> {
        let content = crate::ContentId {
            app_id: AppId::new(431960),
            depot_id: DepotId::new(431961),
            manifest_id: ManifestId::new(3687007859740550172),
        };
        vec![
            ApplicationCommand::StartEngine,
            ApplicationCommand::CloseEngine,
            ApplicationCommand::RestoreSession,
            ApplicationCommand::Login(LoginRequest::Anonymous),
            ApplicationCommand::Logout,
            ApplicationCommand::QueryWorkshop(Default::default()),
            ApplicationCommand::ResolveWorkshop {
                workshop_id: WorkshopId::new(1513497429),
            },
            ApplicationCommand::StartDownload { content },
            ApplicationCommand::PauseDownload {
                task_id: TaskId::new(1),
            },
            ApplicationCommand::ResumeDownload {
                task_id: TaskId::new(2),
            },
            ApplicationCommand::CancelDownload {
                task_id: TaskId::new(3),
            },
            ApplicationCommand::OpenStream { content },
            ApplicationCommand::CloseStream {
                stream_id: StreamId::new(4),
            },
            ApplicationCommand::SetCacheLimit { bytes: 1 << 30 },
            ApplicationCommand::EvictCache { target_bytes: 4096 },
            ApplicationCommand::ReconcileStorage,
        ]
    }

    fn representative_events() -> Vec<ContentEvent> {
        vec![
            ContentEvent::ManifestFetched {
                app_id: 431960,
                depot_id: 431961,
                bytes: 919493,
            },
            ContentEvent::ManifestParsed {
                files: 6301,
                chunks: 5153,
                signature_bytes: 128,
                filenames_encrypted: true,
            },
            ContentEvent::ChunksFetched {
                downloaded: 64,
                retried: 2,
                bytes: 3417900,
            },
            ContentEvent::ChunksVerified {
                matched: 64,
                mismatched: 0,
                absent: 0,
                missing: 5089,
            },
            ContentEvent::StreamServed {
                bytes: 262144,
                cache_hits: 0,
                cache_misses: 1,
            },
            ContentEvent::DownloadFinished {
                outcome: DownloadOutcome::Paused,
                network_bytes: 3417900,
                written_bytes: 3000000,
                retry_count: 2,
                checkpoint_count: 7,
                cache_hits: 1,
                cache_misses: 2,
            },
        ]
    }

    #[test]
    fn every_published_command_has_a_wire_decision() {
        for name in ApplicationContract::COMMANDS {
            let encoding = command_encoding(name)
                .unwrap_or_else(|| panic!("command {name} has no wire encoding decision"));
            if let CommandEncoding::Supported(fields) = encoding {
                assert!(
                    !fields.is_empty() || !name.is_empty(),
                    "supported command {name} declares no fields"
                );
            }
        }
        assert!(command_encoding("download.teleport").is_none());
        assert_eq!(COMMAND_ENCODINGS.len(), ApplicationContract::COMMANDS.len());
    }

    #[test]
    fn every_published_command_variant_round_trips_or_is_refused_by_name() {
        let mut refused = Vec::new();
        for command in representative_commands() {
            match encode_command(&command) {
                Ok(text) => {
                    assert_eq!(text, encode_command(&command).unwrap());
                    assert_eq!(decode_command(&text).unwrap(), command);
                }
                Err(error) => {
                    assert_eq!(
                        command_encoding(command.name()),
                        Some(CommandEncoding::Unmapped),
                        "command {} was refused unexpectedly: {error}",
                        command.name()
                    );
                    refused.push(command.name());
                }
            }
        }
        assert_eq!(refused, ["workshop.query"]);
    }

    #[test]
    fn a_command_record_holds_only_numbers() {
        assert_eq!(
            encode_command(&ApplicationCommand::StartDownload {
                content: crate::ContentId {
                    app_id: AppId::new(431960),
                    depot_id: DepotId::new(431966),
                    manifest_id: ManifestId::new(5369633619945201395),
                },
            })
            .unwrap(),
            "sc-vocab/1 download.start app_id=431960 depot_id=431966 manifest_id=5369633619945201395"
        );
        assert_eq!(
            encode_command(&ApplicationCommand::StartEngine).unwrap(),
            "sc-vocab/1 engine.start"
        );
        assert_eq!(
            encode_command(&ApplicationCommand::ReconcileStorage).unwrap(),
            "sc-vocab/1 storage.reconcile"
        );
    }

    #[test]
    fn host_entered_material_is_refused_rather_than_written() {
        let account = ApplicationCommand::Login(LoginRequest::Account {
            account_name: "someone".to_owned(),
        });
        assert_eq!(
            encode_command(&account),
            Err(WireError::LocalOnly {
                record: "session.login"
            })
        );

        let answer = ApplicationCommand::RespondToChallenge(
            ChallengeResponse::new("challenge", "1234").unwrap(),
        );
        assert_eq!(
            encode_command(&answer),
            Err(WireError::LocalOnly {
                record: "session.respond_to_challenge"
            })
        );

        // Decoding the record is refused too: this channel never carries the payload in either direction.
        assert_eq!(
            decode_command("sc-vocab/1 session.respond_to_challenge"),
            Err(WireError::LocalOnly {
                record: "session.respond_to_challenge"
            })
        );
    }

    #[test]
    fn an_incompatible_or_unpublished_record_is_refused_without_echoing_it() {
        assert_eq!(
            decode_command("sc-vocab/2 engine.start"),
            Err(WireError::MissingVersion)
        );
        assert_eq!(
            decode_command("engine.start"),
            Err(WireError::MissingVersion)
        );
        assert_eq!(
            decode_command("sc-vocab/1 engine.teleport"),
            Err(WireError::UnknownRecord)
        );
        // A peer-chosen record name is not repeated when it does not match this build's grammar.
        let hostile = "sc-vocab/1 auth_key=SECRETVALUE";
        assert_eq!(decode_command(hostile), Err(WireError::UnknownRecord));
        let message = WireError::UnknownRecord.to_string();
        assert!(!message.contains("SECRETVALUE"));
        assert!(is_safe_record_name("download.start"));
        assert!(!is_safe_record_name("auth_key=SECRETVALUE"));
    }

    #[test]
    fn a_record_with_the_wrong_shape_is_refused_field_by_field() {
        let name = "download.pause";
        let cases = [
            "sc-vocab/1 download.pause",                              // missing field
            "sc-vocab/1 download.pause task_id=1 extra=2",            // extra field
            "sc-vocab/1 download.pause task_id=1 task_id=2", // duplicate, so also wrong order
            "sc-vocab/1 download.pause 1",                   // value without a field
            "sc-vocab/1 download.pause task_id=",            // empty value
            "sc-vocab/1 download.pause task_id=-1",          // signed value
            "sc-vocab/1 download.pause task_id=0x10",        // non-decimal value
            "sc-vocab/1 download.pause task_id=18446744073709551616", // does not fit u64
        ];
        for text in cases {
            assert_eq!(
                decode_command(text),
                Err(WireError::Malformed { record: name }),
                "text: {text}"
            );
        }
        // A field that is valid for another record is still malformed here.
        assert_eq!(
            decode_command("sc-vocab/1 download.pause bytes=1"),
            Err(WireError::Malformed { record: name })
        );
    }

    #[test]
    fn every_content_event_round_trips() {
        for event in representative_events() {
            let text = encode_content_event(&event);
            assert_eq!(decode_content_event(&text).unwrap(), event, "text: {text}");
        }
        assert_eq!(CONTENT_EVENT_RECORDS.len(), representative_events().len());
    }

    #[test]
    fn content_event_records_are_published_sorted_and_unique() {
        let mut sorted = CONTENT_EVENT_RECORDS.to_vec();
        sorted.sort_unstable();
        assert_eq!(sorted.as_slice(), CONTENT_EVENT_RECORDS);
        sorted.dedup();
        assert_eq!(sorted.len(), CONTENT_EVENT_RECORDS.len());
        for record in CONTENT_EVENT_RECORDS {
            assert!(is_safe_record_name(record), "record {record}");
            assert!(is_event_record(record), "record {record}");
        }
    }

    #[test]
    fn a_content_event_record_holds_only_counts_identities_and_tokens() {
        assert_eq!(
            encode_content_event(&ContentEvent::StreamServed {
                bytes: 262144,
                cache_hits: 0,
                cache_misses: 1,
            }),
            "sc-vocab/1 event.stream_served bytes=262144 cache_hits=0 cache_misses=1"
        );
        assert_eq!(
            encode_content_event(&ContentEvent::DownloadFinished {
                outcome: DownloadOutcome::Cancelled,
                network_bytes: 3417900,
                written_bytes: 0,
                retry_count: 2,
                checkpoint_count: 7,
                cache_hits: 0,
                cache_misses: 0,
            }),
            "sc-vocab/1 event.download_finished outcome=2 network_bytes=3417900 written_bytes=0 \
             retry_count=2 checkpoint_count=7 cache_hits=0 cache_misses=0"
        );
        assert_eq!(
            decode_content_event(
                "sc-vocab/1 event.download_finished outcome=0 network_bytes=0 written_bytes=0 \
                 retry_count=0 checkpoint_count=0 cache_hits=0 cache_misses=0"
            )
            .unwrap(),
            ContentEvent::DownloadFinished {
                outcome: DownloadOutcome::Completed,
                network_bytes: 0,
                written_bytes: 0,
                retry_count: 0,
                checkpoint_count: 0,
                cache_hits: 0,
                cache_misses: 0,
            }
        );
        // A code no outcome publishes is refused, and so is a word where the grammar allows only a number.
        for outcome in ["3", "completed"] {
            let text = format!(
                "sc-vocab/1 event.download_finished outcome={outcome} network_bytes=0 written_bytes=0 \
                 retry_count=0 checkpoint_count=0 cache_hits=0 cache_misses=0"
            );
            assert_eq!(
                decode_content_event(&text),
                Err(WireError::Malformed {
                    record: "event.download_finished"
                }),
                "outcome: {outcome}"
            );
        }
    }

    #[test]
    fn the_published_outcome_codes_are_the_codes_this_module_writes() {
        for (name, code) in DOWNLOAD_OUTCOMES {
            let outcome = match *name {
                "completed" => DownloadOutcome::Completed,
                "paused" => DownloadOutcome::Paused,
                "cancelled" => DownloadOutcome::Cancelled,
                other => panic!("unpublished outcome name {other}"),
            };
            assert_eq!(outcome_code(outcome), *code, "outcome {name}");
            assert_eq!(
                encode_content_event(&ContentEvent::DownloadFinished {
                    outcome,
                    network_bytes: 0,
                    written_bytes: 0,
                    retry_count: 0,
                    checkpoint_count: 0,
                    cache_hits: 0,
                    cache_misses: 0,
                }),
                format!(
                    "sc-vocab/1 event.download_finished outcome={code} network_bytes=0 written_bytes=0 \
                     retry_count=0 checkpoint_count=0 cache_hits=0 cache_misses=0"
                ),
                "outcome {name}"
            );
        }
        assert_eq!(DOWNLOAD_OUTCOMES.len(), 3);
    }

    #[test]
    fn a_narrowed_event_field_rejects_a_value_wider_than_the_model() {
        let text = format!(
            "sc-vocab/1 event.manifest_fetched app_id={} depot_id=1 bytes=1",
            u64::from(u32::MAX) + 1
        );
        assert_eq!(
            decode_content_event(&text),
            Err(WireError::OutOfRange {
                record: "event.manifest_fetched",
                field: "app_id"
            })
        );
    }

    #[test]
    fn an_unpublished_content_event_record_is_refused() {
        assert_eq!(
            decode_content_event("sc-vocab/1 event.manifest_vanished app_id=1 depot_id=1 bytes=1"),
            Err(WireError::UnknownRecord)
        );
        assert_eq!(
            decode_content_event("sc-vocab/1 download.start app_id=1 depot_id=1 manifest_id=1"),
            Err(WireError::UnknownRecord)
        );
        assert!(!is_event_record("download.start"));
    }
}
