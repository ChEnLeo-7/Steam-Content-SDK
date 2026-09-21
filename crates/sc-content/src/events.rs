//! Structured progress for the content data plane.

use sc_download::DownloadOutcome;
use sc_runtime::EventBus;

/// One stage of the content data plane.
///
/// Every field is a count, an identity or a flag: no path, token, key or payload byte appears in an event,
/// which is what makes a bus carrying them safe to hand to a graphical shell. The variants mirror the stages
/// this crate actually performs - a manifest arrives, it parses, a bounded batch of chunks is fetched, that
/// batch is verified, a range is served - so a frontend renders progress from facts rather than from
/// telemetry it would have to interpret.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContentEvent {
    /// A manifest container arrived for one depot.
    ManifestFetched {
        /// The application the manifest belongs to.
        app_id: u32,
        /// The depot the manifest belongs to.
        depot_id: u32,
        /// How many bytes arrived.
        bytes: u64,
    },
    /// A manifest parsed, with the counts its structural preflight established.
    ManifestParsed {
        /// Files the manifest declares.
        files: u32,
        /// Chunks the manifest declares.
        chunks: u32,
        /// Length of the signature section, which is recorded and never verified.
        signature_bytes: u64,
        /// Whether the validated model still holds encrypted names.
        filenames_encrypted: bool,
    },
    /// A bounded batch of chunks was fetched.
    ChunksFetched {
        /// Chunks whose payloads arrived.
        downloaded: u32,
        /// Retries that batch cost.
        retried: u32,
        /// Bytes those payloads held.
        bytes: u64,
    },
    /// The checksum outcome that batch produced.
    ChunksVerified {
        /// Payloads that matched the manifest's checksum.
        matched: u32,
        /// Payloads that did not.
        mismatched: u32,
        /// Payloads whose checksum the manifest does not state.
        absent: u32,
        /// Payloads the batch did not fetch.
        missing: u32,
    },
    /// A composed download run reached a terminal state.
    ///
    /// The counts are the engine's own durable tallies: `checkpoint_count` is how much recovery state the run
    /// wrote and `cache_hits`/`cache_misses` are what its staging reuse observed, so a shell reports recovery
    /// and cache reuse from the run that actually happened rather than from a guess.
    DownloadFinished {
        /// Terminal outcome the engine reported.
        outcome: DownloadOutcome,
        /// Bytes the transport returned for chunk payloads.
        network_bytes: u64,
        /// Bytes written into published files.
        written_bytes: u64,
        /// Retries the run spent on transient failures.
        retry_count: u64,
        /// Durable checkpoints the run wrote.
        checkpoint_count: u64,
        /// Staging or cache hits the run observed.
        cache_hits: u64,
        /// Staging or cache misses the run observed.
        cache_misses: u64,
    },
    /// A bounded range was served by the streaming reader.
    StreamServed {
        /// Bytes the reader returned.
        bytes: u64,
        /// Cache hits the read observed.
        cache_hits: u64,
        /// Cache misses the read observed.
        cache_misses: u64,
    },
}

/// Publishes one content event when a bus is present.
///
/// A progress event is advisory: when a subscriber has fallen behind, the bus reports the overflow to that
/// subscriber, and the work itself continues rather than failing because a shell was slow.
pub(crate) fn publish(events: Option<&EventBus<ContentEvent>>, event: ContentEvent) {
    if let Some(bus) = events {
        let _ = bus.publish(event);
    }
}
