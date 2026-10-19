//! The download-control family on the host-facing ABI frame (ADR 0024, ADR 0026).
//!
//! A start call returns a task handle. The task's typed events are polled from that handle, its status is read
//! as one versioned struct, and cancellation flows through the same handle the engine already owns. Progress,
//! state, and the terminal outcome are the only things a host sees: no Depot Key, no CDN token, no path outside
//! the host's own layout ever crosses this boundary.

use std::sync::{Arc, Mutex};

use sc_content::{ContentError, ContentId, DownloadRequest, DownloadTask, MAX_CHUNK_CONCURRENCY};
use sc_runtime::EventBusError;
use sc_types::{ErrorCode, SdkError, TaskEvent, TaskProgress, TaskState};

use crate::{catch_abi, engines, invalid_handle, lock, next_handle, set_error, tasks, ScStatus};

/// Task event kinds. The first seven are reserved by the runtime lifecycle; these follow, append-only.
pub mod task_event_kind {
    pub const PHASE_CHANGED: u32 = 8;
    pub const MANIFEST_RESOLVED: u32 = 9;
    pub const CHUNK_PROGRESS: u32 = 10;
    pub const CHECKPOINT_COMMITTED: u32 = 11;
    pub const RETRY_SCHEDULED: u32 = 12;
    pub const THROUGHPUT_UPDATED: u32 = 13;
    pub const COMPLETED: u32 = 14;
    pub const FAILED: u32 = 15;
    pub const CANCELLED: u32 = 16;
    pub const PAUSED: u32 = 17;
    pub const RESUMED: u32 = 18;
    pub const PREPARATION_RESOLUTION_STARTED: u32 = 19;
    pub const PREPARATION_MANIFEST_REQUEST_CODE_READY: u32 = 20;
    pub const PREPARATION_CONTENT_SERVERS_READY: u32 = 21;
    pub const PREPARATION_DEPOT_KEY_READY: u32 = 22;
    pub const PREPARATION_CDN_TOKENS_READY: u32 = 23;
    pub const PREPARATION_MANIFEST_FETCHED: u32 = 24;
    pub const PREPARATION_MANIFEST_DECODED: u32 = 25;
    pub const PREPARATION_EXECUTION_ADMITTED: u32 = 26;
    pub const PREPARATION_RESUME_SCAN_COMPLETED: u32 = 27;
    pub const PREPARATION_FIRST_NETWORK_RECEIVED: u32 = 28;
    pub const PREPARATION_FIRST_WRITE_COMPLETED: u32 = 29;
    pub const PREPARATION_FIRST_CHECKPOINT_COMPLETED: u32 = 30;
}

fn preparation_event_kind(stage: u32) -> Option<u32> {
    use sc_content::preparation_stage as stage_kind;
    Some(match stage {
        stage_kind::RESOLUTION_STARTED => task_event_kind::PREPARATION_RESOLUTION_STARTED,
        stage_kind::MANIFEST_REQUEST_CODE_READY => {
            task_event_kind::PREPARATION_MANIFEST_REQUEST_CODE_READY
        }
        stage_kind::CONTENT_SERVERS_READY => task_event_kind::PREPARATION_CONTENT_SERVERS_READY,
        stage_kind::DEPOT_KEY_READY => task_event_kind::PREPARATION_DEPOT_KEY_READY,
        stage_kind::CDN_TOKENS_READY => task_event_kind::PREPARATION_CDN_TOKENS_READY,
        stage_kind::MANIFEST_FETCHED => task_event_kind::PREPARATION_MANIFEST_FETCHED,
        stage_kind::MANIFEST_DECODED => task_event_kind::PREPARATION_MANIFEST_DECODED,
        stage_kind::EXECUTION_ADMITTED => task_event_kind::PREPARATION_EXECUTION_ADMITTED,
        stage_kind::RESUME_SCAN_COMPLETED => task_event_kind::PREPARATION_RESUME_SCAN_COMPLETED,
        stage_kind::FIRST_NETWORK_RECEIVED => task_event_kind::PREPARATION_FIRST_NETWORK_RECEIVED,
        stage_kind::FIRST_WRITE_COMPLETED => task_event_kind::PREPARATION_FIRST_WRITE_COMPLETED,
        stage_kind::FIRST_CHECKPOINT_COMPLETED => {
            task_event_kind::PREPARATION_FIRST_CHECKPOINT_COMPLETED
        }
        _ => return None,
    })
}

/// Stable task failure ordinals, mirroring the session family's rule: a host switches on a number, not text.
pub mod task_failure {
    pub const NONE: u64 = 0;
    pub const CANCELLED: u64 = 1;
    pub const NETWORK: u64 = 2;
    pub const STORAGE: u64 = 3;
    pub const CONTENT_CORRUPTED: u64 = 4;
    pub const AUTHORIZATION: u64 = 5;
    pub const INVALID_INPUT: u64 = 6;
    pub const INTERNAL: u64 = 7;
    /// The source refused the request and will keep refusing it. Appended: the seven above keep their values.
    pub const CDN_REFUSED: u64 = 8;
    /// The task reached no observable progress before its outer liveness deadline.
    pub const NO_PROGRESS: u64 = 9;
    /// An accepted cooperative abort request did not settle within its grace period.
    pub const ABORT_TIMEOUT: u64 = 10;
    /// The session/engine generation that admitted the task was closed or replaced.
    pub const SESSION_GENERATION_LOST: u64 = 11;
    /// The authenticated control plane could not obtain a usable content-server directory.
    pub const CONTENT_DIRECTORY_UNAVAILABLE: u64 = 12;
    /// Every bounded CDN candidate/window failed while transporting the manifest.
    pub const MANIFEST_TRANSPORT_UNAVAILABLE: u64 = 13;
}

/// Task states, mirroring `TaskState`. Appended, never renumbered.
pub mod task_state {
    pub const QUEUED: u32 = 0;
    pub const RESOLVING: u32 = 1;
    pub const AUTHENTICATING: u32 = 2;
    pub const DOWNLOADING: u32 = 3;
    pub const PAUSED: u32 = 4;
    pub const VERIFYING: u32 = 5;
    pub const COMMITTING: u32 = 6;
    pub const COMPLETED: u32 = 7;
    pub const FAILED: u32 = 8;
    pub const CANCELLED: u32 = 9;
}

/// A versioned download request.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScDownloadRequest {
    pub struct_size: u32,
    /// How many chunks one run may keep in flight, or zero for the engine's own serial order.
    ///
    /// This reuses the struct's spare word, so the layout is unchanged and a caller that leaves it zero asks
    /// exactly the run it asked for before. The value is the product's own "chunks in parallel per item"
    /// setting: a non-zero budget runs the plan through the SDK's fair, interleaved schedule, which keeps up
    /// to that many fetches in flight in front of the same serial commit path.
    pub chunk_concurrency: u32,
    pub app_id: u64,
    pub depot_id: u64,
    pub manifest_id: u64,
    /// Optional host-chosen relative destination directory under the engine's storage root, as UTF-8.
    ///
    /// Appended after the first release, so a caller compiled against the earlier layout keeps working: its
    /// smaller `struct_size` means the provider layout names the directory instead. When the host supplies one,
    /// the published files land where its own consumers already read, and an unsafe relative path is rejected
    /// before any network work starts.
    pub destination: *const u8,
    pub destination_length: usize,
}

impl Default for ScDownloadRequest {
    fn default() -> Self {
        Self {
            struct_size: 0,
            chunk_concurrency: 0,
            app_id: 0,
            depot_id: 0,
            manifest_id: 0,
            destination: std::ptr::null(),
            destination_length: 0,
        }
    }
}

/// The first release of the download request, kept so its prefix can be read for every accepted size.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ScDownloadRequestPrefix {
    struct_size: u32,
    chunk_concurrency: u32,
    app_id: u64,
    depot_id: u64,
    manifest_id: u64,
}

/// A versioned task status snapshot.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScTaskStatus {
    pub struct_size: u32,
    pub state: u32,
    pub network_bytes: u64,
    pub decoded_bytes: u64,
    pub written_bytes: u64,
    pub committed_bytes: u64,
    pub cache_bytes: u64,
    pub duplicate_bytes: u64,
    pub total_decoded_bytes: u64,
    pub error_ordinal: u64,
    /// Monotonic identity of this snapshot; unchanged reads preserve it (ADR 0038).
    pub revision: u64,
    /// Latest useful live network-rate sample, in bytes per second.
    pub network_bytes_per_second: u64,
    /// Non-zero after positive network-byte progress has first been observed.
    pub first_content_received: u32,
    pub reserved: u32,
}

/// The status prefix shipped before ADR 0038; every old offset and meaning remains accepted.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct ScTaskStatusPrefix {
    struct_size: u32,
    state: u32,
    network_bytes: u64,
    decoded_bytes: u64,
    written_bytes: u64,
    committed_bytes: u64,
    cache_bytes: u64,
    duplicate_bytes: u64,
    total_decoded_bytes: u64,
    error_ordinal: u64,
}

/// Smallest accepted download request: the first release, without a host destination.
const MIN_REQUEST_SIZE: u32 = std::mem::size_of::<ScDownloadRequestPrefix>() as u32;
const FULL_REQUEST_SIZE: u32 = std::mem::size_of::<ScDownloadRequest>() as u32;
/// Offset of `destination` inside the current request struct.
const DESTINATION_OFFSET: usize = MIN_REQUEST_SIZE as usize;
/// Offset of `destination_length` inside the current request struct.
const DESTINATION_LENGTH_OFFSET: usize = DESTINATION_OFFSET + std::mem::size_of::<*const u8>();
const MIN_STATUS_SIZE: u32 = std::mem::size_of::<ScTaskStatusPrefix>() as u32;
const STATUS_SIZE: u32 = std::mem::size_of::<ScTaskStatus>() as u32;

/// The part of a registry entry that only a download task has.
pub(crate) struct DownloadState {
    /// The request a resume re-runs. A paused run ends at a durable boundary, so resuming is a new run over
    /// the same request and the same journal rather than a continuation of the old one.
    request: DownloadRequest,
    /// The provider run in flight, if any. It is absent between a pause and the next resume.
    task: Option<DownloadTask>,
    /// Shared with the running provider, so a host pause reaches a durable chunk boundary.
    control: sc_content::TaskControl,
    /// True from accepted pause until it is explicitly resumed; unlike phase, this survives event coalescing.
    pause_requested: bool,
    state: u32,
    progress: TaskProgress,
    revision: u64,
    network_bytes_per_second: u64,
    first_content_received: bool,
    error_ordinal: u64,
    error: Option<String>,
    /// Binding-owned terminal fences may not be overwritten by late cooperative provider events.
    forced_terminal: bool,
    /// Mapped events the host has not polled yet, oldest first.
    pending: std::collections::VecDeque<(u32, u64)>,
}

impl DownloadState {
    fn new(request: DownloadRequest, task: DownloadTask, control: sc_content::TaskControl) -> Self {
        // The registry token is separate from the runtime task id, so the ABI keeps its own lifetime rules.
        Self {
            request,
            task: Some(task),
            control,
            pause_requested: false,
            state: task_state::QUEUED,
            progress: TaskProgress::default(),
            revision: 0,
            network_bytes_per_second: 0,
            first_content_received: false,
            error_ordinal: task_failure::NONE,
            error: None,
            forced_terminal: false,
            pending: std::collections::VecDeque::new(),
        }
    }

    /// Requests cancellation on the control shared by every run of this task.
    ///
    /// A resume starts a new runtime task behind the same token, so a cancel that only reached the handle
    /// captured at creation never reached the live run; the control is what outlives the run.
    pub(crate) fn cancel(&self) {
        self.control.cancel();
    }

    /// Fences a task whose owning session generation disappeared while preserving its queryable token.
    pub(crate) fn fail_session_generation_lost(&mut self) {
        self.drain();
        if matches!(
            self.state,
            task_state::COMPLETED | task_state::FAILED | task_state::CANCELLED
        ) {
            return;
        }
        self.control.cancel();
        let error = SdkError::new(
            ErrorCode::SessionGenerationLost,
            "the session generation that admitted this download is no longer available",
        );
        if let Some(mapped) = self.apply(TaskEvent::Failed { error }) {
            self.enqueue(mapped);
        }
        self.forced_terminal = true;
    }

    /// Applies one event to the snapshot. Returns the ABI event to surface, when there is one.
    fn apply(&mut self, event: TaskEvent) -> Option<(u32, u64)> {
        // A binding-owned fence is stronger than the cooperative shutdown it initiates. Ordinary provider
        // terminal events remain accepted because each resumed run intentionally transitions from PAUSED.
        if self.forced_terminal {
            return None;
        }
        let before = (
            self.state,
            self.progress,
            self.network_bytes_per_second,
            self.first_content_received,
            self.error_ordinal,
        );
        let mapped = match event {
            TaskEvent::TaskCreated { .. } => None,
            TaskEvent::PhaseChanged { state } => {
                self.state = state_ordinal(state);
                Some((task_event_kind::PHASE_CHANGED, u64::from(self.state)))
            }
            TaskEvent::AuthenticationRequired => {
                self.state = task_state::AUTHENTICATING;
                Some((
                    task_event_kind::PHASE_CHANGED,
                    u64::from(task_state::AUTHENTICATING),
                ))
            }
            TaskEvent::ManifestResolved { .. } => Some((task_event_kind::MANIFEST_RESOLVED, 0)),
            TaskEvent::ChunkProgress { progress, .. } => {
                let live_network_bytes = self.progress.network_bytes;
                self.progress = bounded_progress(progress);
                self.progress.network_bytes = self.progress.network_bytes.max(live_network_bytes);
                self.first_content_received |= self.progress.network_bytes > 0;
                Some((
                    task_event_kind::CHUNK_PROGRESS,
                    self.progress.committed_bytes,
                ))
            }
            TaskEvent::NetworkProgress { network_bytes } => {
                self.progress.network_bytes = self.progress.network_bytes.max(network_bytes);
                self.first_content_received |= network_bytes > 0;
                None
            }
            TaskEvent::ThroughputUpdated {
                network_bytes_per_second,
            } => {
                self.network_bytes_per_second = network_bytes_per_second;
                Some((
                    task_event_kind::THROUGHPUT_UPDATED,
                    network_bytes_per_second,
                ))
            }
            TaskEvent::RetryScheduled { attempt, .. } => {
                Some((task_event_kind::RETRY_SCHEDULED, u64::from(attempt)))
            }
            TaskEvent::CheckpointCommitted { committed_bytes } => {
                let total = self.progress.total_decoded_bytes;
                self.progress.committed_bytes = total
                    .filter(|total| *total != 0)
                    .map_or(committed_bytes, |total| committed_bytes.min(total));
                Some((
                    task_event_kind::CHECKPOINT_COMMITTED,
                    self.progress.committed_bytes,
                ))
            }
            TaskEvent::CheckpointRecovered { .. } => None,
            TaskEvent::PreparationTiming {
                stage,
                elapsed_micros,
            } => preparation_event_kind(stage).map(|kind| (kind, elapsed_micros)),
            TaskEvent::Paused => {
                self.state = task_state::PAUSED;
                Some((task_event_kind::PAUSED, u64::from(task_state::PAUSED)))
            }
            TaskEvent::Resumed => {
                self.state = task_state::DOWNLOADING;
                Some((task_event_kind::RESUMED, u64::from(task_state::DOWNLOADING)))
            }
            TaskEvent::Completed => {
                self.state = task_state::COMPLETED;
                Some((task_event_kind::COMPLETED, 0))
            }
            TaskEvent::Failed { error } => {
                self.state = task_state::FAILED;
                self.error_ordinal = failure_ordinal(error.code);
                self.error = Some(error.summary.to_string());
                Some((task_event_kind::FAILED, self.error_ordinal))
            }
            TaskEvent::Cancelled => {
                self.state = task_state::CANCELLED;
                self.error_ordinal = task_failure::CANCELLED;
                Some((task_event_kind::CANCELLED, 0))
            }
        };
        let after = (
            self.state,
            self.progress,
            self.network_bytes_per_second,
            self.first_content_received,
            self.error_ordinal,
        );
        if after != before {
            self.revision = self.revision.saturating_add(1);
        }
        mapped
    }

    /// Queues one mapped event, coalescing advisory high-rate samples while preserving every lifecycle event.
    fn enqueue(&mut self, mapped: (u32, u64)) {
        if matches!(
            mapped.0,
            task_event_kind::CHUNK_PROGRESS | task_event_kind::THROUGHPUT_UPDATED
        ) {
            self.pending.retain(|(kind, _)| *kind != mapped.0);
        }
        self.pending.push_back(mapped);
    }

    /// Drains everything the task has published so far into the queue the host polls.
    fn drain(&mut self) {
        let Some(task) = self.task.as_mut() else {
            return;
        };
        let mut drained = Vec::new();
        loop {
            match task.events().try_recv() {
                Ok(event) => drained.push(event),
                // A lag notification advances the broadcast cursor to the oldest retained event. Continue so
                // terminal/phase events still reach the ABI even when advisory progress overflowed before drain.
                Err(EventBusError::Overflow { .. }) => continue,
                Err(EventBusError::Empty | EventBusError::Closed) => break,
            }
        }
        // The task borrow ends with the loop above, so applying each event can borrow the snapshot again.
        for event in drained {
            if let Some(mapped) = self.apply(event) {
                self.enqueue(mapped);
            }
        }
    }
}

fn bounded_progress(mut progress: TaskProgress) -> TaskProgress {
    if let Some(total) = progress.total_decoded_bytes.filter(|total| *total != 0) {
        progress.decoded_bytes = progress.decoded_bytes.min(total);
        progress.written_bytes = progress.written_bytes.min(total);
        progress.committed_bytes = progress.committed_bytes.min(total);
    }
    progress
}

fn state_ordinal(state: TaskState) -> u32 {
    match state {
        TaskState::Queued => task_state::QUEUED,
        TaskState::Resolving => task_state::RESOLVING,
        TaskState::Authenticating => task_state::AUTHENTICATING,
        TaskState::Downloading => task_state::DOWNLOADING,
        TaskState::Paused => task_state::PAUSED,
        TaskState::Verifying => task_state::VERIFYING,
        TaskState::Committing => task_state::COMMITTING,
        TaskState::Completed => task_state::COMPLETED,
        TaskState::Failed => task_state::FAILED,
        TaskState::Cancelled => task_state::CANCELLED,
    }
}

fn failure_ordinal(code: ErrorCode) -> u64 {
    match code {
        ErrorCode::Cancelled => task_failure::CANCELLED,
        // `CdnUnavailable` is the family a source fetch or a CDN-node refusal reports, which is the network
        // family the published ordinal documents; it is not an entitlement answer.
        ErrorCode::CdnUnavailable
        | ErrorCode::NetworkTimeout
        | ErrorCode::NetworkChanged
        | ErrorCode::ProxyFailure => task_failure::NETWORK,
        // Not the network family: nothing about the connection was wrong - the source answered and refused.
        ErrorCode::CdnRefused => task_failure::CDN_REFUSED,
        ErrorCode::StorageFull | ErrorCode::StorageUnavailable | ErrorCode::CheckpointInvalid => {
            task_failure::STORAGE
        }
        ErrorCode::ContentCorrupted | ErrorCode::UnsupportedCompression => {
            task_failure::CONTENT_CORRUPTED
        }
        ErrorCode::AuthenticationRequired
        | ErrorCode::GuardCodeRequired
        | ErrorCode::DeviceConfirmationRequired
        | ErrorCode::SessionExpired
        | ErrorCode::LicenseMissing
        | ErrorCode::WorkshopAccessDenied
        | ErrorCode::DepotAccessDenied
        | ErrorCode::ManifestUnavailable => task_failure::AUTHORIZATION,
        ErrorCode::InvalidInput | ErrorCode::LimitExceeded => task_failure::INVALID_INPUT,
        ErrorCode::NoProgress => task_failure::NO_PROGRESS,
        ErrorCode::AbortTimeout => task_failure::ABORT_TIMEOUT,
        ErrorCode::SessionGenerationLost => task_failure::SESSION_GENERATION_LOST,
        ErrorCode::ContentDirectoryUnavailable => task_failure::CONTENT_DIRECTORY_UNAVAILABLE,
        ErrorCode::ManifestTransportUnavailable => task_failure::MANIFEST_TRANSPORT_UNAVAILABLE,
        _ => task_failure::INTERNAL,
    }
}

/// Starts a provider-backed download and returns a task handle.
///
/// Reports `SC_STATUS_UNSUPPORTED` when the engine has no download provider, so a host negotiates with the
/// engine capability mask instead of assuming a data plane exists.
///
/// # Safety
/// `request` must point to a readable `sc_download_request` of at least its declared size, and `out_task` must be
/// writable.
#[no_mangle]
pub unsafe extern "C" fn sc_download_start(
    engine: u64,
    request: *const ScDownloadRequest,
    out_task: *mut u64,
) -> ScStatus {
    catch_abi(|| {
        if out_task.is_null() {
            set_error("download task output is null");
            return ScStatus::InvalidArgument;
        }
        if request.is_null() {
            set_error("download request is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(request.cast::<u32>()) };
        if declared < MIN_REQUEST_SIZE {
            set_error("download request struct size is below the supported minimum");
            return ScStatus::InvalidStructSize;
        }
        // Only the prefix is read for every accepted size; the appended destination is read when the caller's
        // struct covers it, exactly like every other appended group on this frame.
        let prefix = unsafe { std::ptr::read_unaligned(request.cast::<ScDownloadRequestPrefix>()) };
        if prefix.app_id == 0 || prefix.depot_id == 0 {
            set_error("a download request needs a non-zero app and depot");
            return ScStatus::InvalidArgument;
        }
        let destination = if declared >= FULL_REQUEST_SIZE {
            let base = request.cast::<u8>();
            let pointer: *const u8 = unsafe {
                std::ptr::read_unaligned(base.add(DESTINATION_OFFSET).cast::<*const u8>())
            };
            let length: usize = unsafe {
                std::ptr::read_unaligned(base.add(DESTINATION_LENGTH_OFFSET).cast::<usize>())
            };
            if length == 0 {
                None
            } else {
                if pointer.is_null() {
                    set_error("the download destination is null for a non-zero length");
                    return ScStatus::InvalidArgument;
                }
                let bytes = unsafe { std::slice::from_raw_parts(pointer, length) };
                match std::str::from_utf8(bytes) {
                    Ok(text) => Some(text.to_owned()),
                    Err(_) => {
                        set_error("the download destination is not valid UTF-8");
                        return ScStatus::InvalidArgument;
                    }
                }
            }
        } else {
            None
        };
        let entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&engine).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = entry else {
            return invalid_handle("engine");
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return ScStatus::Closed;
        }
        if prefix.chunk_concurrency > MAX_CHUNK_CONCURRENCY {
            set_error("download chunk concurrency exceeds the supported maximum");
            return ScStatus::InvalidArgument;
        }
        let content = ContentId::new(
            sc_types::AppId::new(prefix.app_id),
            sc_types::DepotId::new(prefix.depot_id),
            sc_types::ManifestId::new(prefix.manifest_id),
        );
        // The control is shared with the provider for this task's whole life, including across a resume.
        let control = sc_content::TaskControl::default();
        let content_request = {
            let request = match destination {
                Some(destination) => DownloadRequest::new(content).with_destination(destination),
                None => DownloadRequest::new(content),
            };
            request
                .with_control(control.clone())
                .with_chunk_concurrency(prefix.chunk_concurrency)
        };
        let task = match start_provider_run(&engine_entry, content_request.clone()) {
            Ok(task) => task,
            Err(status) => return status,
        };
        let token = match next_handle() {
            Ok(value) => value,
            Err(status) => return status,
        };
        let handle = task.task_handle();
        let _gate = match engine_entry.gate.lock() {
            Ok(gate) => gate,
            Err(_) => {
                control.cancel();
                set_error("engine lifecycle gate is poisoned");
                return ScStatus::Internal;
            }
        };
        if engine_entry
            .closed
            .load(std::sync::atomic::Ordering::Acquire)
        {
            control.cancel();
            return ScStatus::Closed;
        }
        let state = Mutex::new(DownloadState::new(content_request, task, control));
        match lock(tasks(), "task") {
            Ok(mut registry) => {
                registry.insert(
                    token,
                    Arc::new(crate::TaskEntry {
                        owner: engine,
                        handle,
                        download: Some(state),
                    }),
                );
                unsafe { *out_task = token };
                ScStatus::Ok
            }
            Err(status) => status,
        }
    })
}

/// Starts one provider run for a request and waits only for the manager to hand the task back.
///
/// Starting is bookkeeping rather than network work, so this returns as soon as the provider task exists; the
/// download itself proceeds on the library runtime. A resume calls this again with the same request, which is
/// what makes the paused run's journal the resume's starting point.
fn start_provider_run(
    engine_entry: &crate::EngineEntry,
    request: DownloadRequest,
) -> Result<DownloadTask, ScStatus> {
    let manager = engine_entry.engine.downloads();
    let runtime = crate::session::runtime()?;
    let (sender, receiver) = std::sync::mpsc::channel();
    runtime.spawn(async move {
        let started = manager.start(request).await;
        let _ = sender.send(started);
    });
    match receiver.recv() {
        Ok(Ok(task)) => Ok(task),
        Ok(Err(error)) => Err(status_for_error(&error)),
        Err(_) => {
            set_error("the download manager did not answer");
            Err(ScStatus::Internal)
        }
    }
}

/// Requests a pause at the next durable chunk boundary.
///
/// The call itself never blocks on the network: the provider stops when it next reaches a boundary, publishes
/// the paused phase and event, and ends its run with the journal in place. A host that resumes afterwards gets
/// a new run over the same request.
#[no_mangle]
pub unsafe extern "C" fn sc_task_pause(task: u64) -> ScStatus {
    catch_abi(|| {
        let registry = match lock(tasks(), "task") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let Some(entry) = registry.get(&task) else {
            return invalid_handle("task");
        };
        let Some(state) = entry.download.as_ref() else {
            set_error("this task has no download work to pause");
            return ScStatus::Unsupported;
        };
        let mut state = match state.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("task state is poisoned");
                return ScStatus::Internal;
            }
        };
        state.drain();
        if state.task.is_none() {
            set_error("this task is already paused");
            return ScStatus::InvalidArgument;
        }
        match state.state {
            task_state::COMPLETED | task_state::FAILED | task_state::CANCELLED => {
                set_error("this task has already finished");
                return ScStatus::InvalidArgument;
            }
            _ => {}
        }
        state.control.pause();
        state.pause_requested = true;
        ScStatus::Ok
    })
}

/// Clears a pause and, when the run had already stopped, starts a new run over the same request.
///
/// The new run reuses the durable journal, so no committed byte is fetched twice. A pause that has not taken
/// effect yet is simply cancelled.
#[no_mangle]
pub unsafe extern "C" fn sc_task_resume(task: u64) -> ScStatus {
    catch_abi(|| {
        let registry = match lock(tasks(), "task") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let Some(entry) = registry.get(&task) else {
            return invalid_handle("task");
        };
        let Some(state) = entry.download.as_ref() else {
            set_error("this task has no download work to resume");
            return ScStatus::Unsupported;
        };
        let owner = entry.owner;
        let mut state = match state.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("task state is poisoned");
                return ScStatus::Internal;
            }
        };
        // A provider finishes independently of host polling. Consume its final events here so resume observes
        // PAUSED even when the host did not call status or poll between the pause request and this call.
        state.drain();
        if matches!(
            state.state,
            task_state::COMPLETED | task_state::FAILED | task_state::CANCELLED
        ) {
            set_error("this task has already finished");
            return ScStatus::InvalidArgument;
        }
        if !state.pause_requested {
            set_error("this task has no pending pause to resume");
            return ScStatus::InvalidArgument;
        }
        if state.state != task_state::PAUSED {
            // The accepted pause has not reached a durable boundary yet. Cancelling that request must preserve
            // the provider's truthful current phase; there is no replacement run to start.
            state.control.clear_pause();
            state.pause_requested = false;
            let current_state = state.state;
            state
                .pending
                .push_back((task_event_kind::RESUMED, u64::from(current_state)));
            return ScStatus::Ok;
        }
        let engine_entry = match lock(engines(), "engine") {
            Ok(registry) => registry.get(&owner).cloned(),
            Err(status) => return status,
        };
        let Some(engine_entry) = engine_entry else {
            set_error("the task's engine is no longer registered");
            return ScStatus::Closed;
        };
        let request = state.request.clone();
        state.control.resume();
        let started = match start_provider_run(&engine_entry, request) {
            Ok(value) => value,
            Err(status) => {
                // Startup is bookkeeping but may still fail. Restore the settled pause rather than publishing a
                // run that does not exist.
                state.control.pause();
                return status;
            }
        };
        // Commit the visible transition only after the replacement task exists. Applying the typed event keeps
        // revision and state coherent even when the earlier phase event was lost to bounded-bus overflow.
        state.pending.retain(|(kind, value)| {
            *kind != task_event_kind::PAUSED
                && !(*kind == task_event_kind::PHASE_CHANGED
                    && *value == u64::from(task_state::PAUSED))
        });
        if let Some(mapped) = state.apply(TaskEvent::Resumed) {
            state.enqueue(mapped);
        }
        state.pause_requested = false;
        state.task = Some(started);
        state.error = None;
        state.error_ordinal = task_failure::NONE;
        ScStatus::Ok
    })
}

fn status_for_error(error: &ContentError) -> ScStatus {
    set_error(error.to_string());
    match error {
        ContentError::Unsupported { .. } => ScStatus::Unsupported,
        ContentError::Sdk(inner) if inner.code == ErrorCode::InvalidInput => {
            ScStatus::InvalidArgument
        }
        ContentError::Closed => ScStatus::Closed,
        ContentError::Cancelled => ScStatus::Closed,
        _ => ScStatus::Internal,
    }
}

/// Copies only the status bytes the caller declared, preserving the pre-ADR-0038 prefix contract.
unsafe fn write_status(out: *mut ScTaskStatus, declared: u32, value: &ScTaskStatus) {
    let length = usize::try_from(declared.min(STATUS_SIZE)).expect("status size fits usize");
    unsafe {
        std::ptr::copy_nonoverlapping(
            std::ptr::from_ref(value).cast::<u8>(),
            out.cast::<u8>(),
            length,
        )
    };
}

/// Reads one task's status, draining the events it has published so far.
///
/// # Safety
/// `out` must point to a writable `sc_task_status` prefix of at least its declared size.
#[no_mangle]
pub unsafe extern "C" fn sc_task_get_status(task: u64, out: *mut ScTaskStatus) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("task status output is null");
            return ScStatus::InvalidArgument;
        }
        let declared = unsafe { std::ptr::read_unaligned(out.cast::<u32>()) };
        if declared < MIN_STATUS_SIZE {
            set_error("task status struct size is below the supported minimum");
            return ScStatus::InvalidStructSize;
        }
        let registry = match lock(tasks(), "task") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let Some(entry) = registry.get(&task) else {
            return invalid_handle("task");
        };
        let Some(state) = entry.download.as_ref() else {
            // A placeholder task has no provider work behind it yet; its state is the runtime's.
            let status = if entry.handle.is_cancelled() {
                task_state::CANCELLED
            } else {
                task_state::QUEUED
            };
            let value = ScTaskStatus {
                struct_size: declared,
                state: status,
                ..ScTaskStatus::default()
            };
            unsafe { write_status(out, declared, &value) };
            return ScStatus::Ok;
        };
        let mut state = match state.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("task state is poisoned");
                return ScStatus::Internal;
            }
        };
        state.drain();
        let progress = state.progress;
        let value = ScTaskStatus {
            struct_size: declared,
            state: state.state,
            network_bytes: progress.network_bytes,
            decoded_bytes: progress.decoded_bytes,
            written_bytes: progress.written_bytes,
            committed_bytes: progress.committed_bytes,
            cache_bytes: progress.cache_bytes,
            duplicate_bytes: progress.duplicate_bytes,
            total_decoded_bytes: progress.total_decoded_bytes.unwrap_or(0),
            error_ordinal: state.error_ordinal,
            revision: state.revision,
            network_bytes_per_second: state.network_bytes_per_second,
            first_content_received: u32::from(state.first_content_received),
            reserved: 0,
        };
        unsafe { write_status(out, declared, &value) };
        ScStatus::Ok
    })
}

/// Polls at most one task event, waiting no longer than `timeout_ms`.
///
/// # Safety
/// `out` must point to a writable `crate::ScEvent`.
#[no_mangle]
pub unsafe extern "C" fn sc_task_poll_event(
    task: u64,
    out: *mut crate::ScEvent,
    timeout_ms: u32,
) -> ScStatus {
    catch_abi(|| {
        if out.is_null() {
            set_error("task event output is null");
            return ScStatus::InvalidArgument;
        }
        let entry = match lock(tasks(), "task") {
            Ok(registry) => registry.get(&task).cloned(),
            Err(status) => return status,
        };
        let Some(entry) = entry else {
            return invalid_handle("task");
        };
        let Some(state) = entry.download.as_ref() else {
            return ScStatus::NoEvent;
        };
        let mut state = match state.lock() {
            Ok(value) => value,
            Err(_) => {
                set_error("task state is poisoned");
                return ScStatus::Internal;
            }
        };
        // Snapshot publication before draining. An event that arrives after this snapshot is either found by
        // `drain` or changes the generation that `wait_after` observes, closing both sides of the check/wait race.
        let wait = state
            .task
            .as_ref()
            .expect("download task exists")
            .event_wait_handle();
        let generation = wait.generation();
        state.drain();
        if state.pending.is_empty() && timeout_ms > 0 {
            // No registry or task-local lock is held during the bounded, publication-wakeable wait.

            drop(state);
            wait.wait_after(
                generation,
                std::time::Duration::from_millis(u64::from(timeout_ms)),
            );
            let still_registered = match lock(tasks(), "task") {
                Ok(registry) => registry
                    .get(&task)
                    .is_some_and(|current| Arc::ptr_eq(current, &entry)),
                Err(status) => return status,
            };
            if !still_registered {
                return invalid_handle("task");
            }
            state = match entry
                .download
                .as_ref()
                .expect("download state exists")
                .lock()
            {
                Ok(value) => value,
                Err(_) => {
                    set_error("task state is poisoned");
                    return ScStatus::Internal;
                }
            };
            state.drain();
        }
        let Some((kind, value)) = state.pending.pop_front() else {
            return ScStatus::NoEvent;
        };
        unsafe {
            std::ptr::write(
                out,
                crate::ScEvent {
                    kind,
                    id: task,
                    value,
                },
            )
        };
        ScStatus::Ok
    })
}

/// Copies the last redacted task diagnostic into a caller-owned buffer.
///
/// # Safety
/// `out` must point to `capacity` writable bytes when `capacity` is non-zero.
#[no_mangle]
pub unsafe extern "C" fn sc_task_last_error(
    task: u64,
    out: *mut u8,
    capacity: usize,
    out_length: *mut usize,
) -> ScStatus {
    catch_abi(|| {
        if out_length.is_null() {
            set_error("task error length output is null");
            return ScStatus::InvalidArgument;
        }
        unsafe { *out_length = 0 };
        if capacity != 0 && out.is_null() {
            set_error("task error output is null for a non-zero capacity");
            return ScStatus::InvalidArgument;
        }
        let registry = match lock(tasks(), "task") {
            Ok(value) => value,
            Err(status) => return status,
        };
        let Some(entry) = registry.get(&task) else {
            return invalid_handle("task");
        };
        let Some(state) = entry.download.as_ref() else {
            return ScStatus::NoEvent;
        };
        let text = match state.lock() {
            Ok(mut state) => {
                state.drain();
                state.error.clone()
            }
            Err(_) => {
                set_error("task state is poisoned");
                return ScStatus::Internal;
            }
        };
        let Some(text) = text else {
            return ScStatus::NoEvent;
        };
        let bytes = text.as_bytes();
        if bytes.len() > capacity {
            unsafe { *out_length = bytes.len() };
            set_error("task error buffer is too small");
            return ScStatus::BufferTooSmall;
        }
        if !bytes.is_empty() {
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
        }
        unsafe { *out_length = bytes.len() };
        ScStatus::Ok
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        register_engine_for_test, sc_engine_release, sc_engine_set_task_retention, sc_task_cancel,
        sc_task_release,
    };
    use sc_content::{
        BoxFuture, ContentEngine, ContentEngineOptions, DownloadProvider, DownloadResult,
    };
    use sc_runtime::{CancellationToken, EventBus};
    use sc_types::{ChunkId, SdkError};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// A provider that publishes the same typed events a real one does, so the ABI surface is verifiable without
    /// a session, a CDN, or a filesystem.
    struct FakeDownloadProvider;

    struct BurstDownloadProvider;

    impl DownloadProvider for BurstDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                });
                for committed_bytes in 1..=200_u64 {
                    let _ = events.publish(TaskEvent::ChunkProgress {
                        chunk_id: ChunkId::from_bytes([committed_bytes as u8; 20]),
                        progress: TaskProgress {
                            committed_bytes,
                            ..TaskProgress::default()
                        },
                    });
                }
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Verifying,
                });
                Ok(DownloadResult {
                    committed_bytes: 200,
                    outcome: sc_content::DownloadOutcome::Completed,
                })
            })
        }
    }

    struct DelayedDownloadProvider;

    /// An admitted provider that never publishes progress and never returns. The manager must turn this into a
    /// typed terminal failure instead of leaving the ABI handle in DOWNLOADING forever.
    struct NeverProgressProvider;

    struct CancellationOnDrop(Arc<std::sync::atomic::AtomicBool>, CancellationToken);

    impl Drop for CancellationOnDrop {
        fn drop(&mut self) {
            self.0
                .store(self.1.is_cancelled(), std::sync::atomic::Ordering::Release);
        }
    }

    struct NeverProgressObservingCancellation(Arc<std::sync::atomic::AtomicBool>);

    impl DownloadProvider for NeverProgressObservingCancellation {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            cancellation: CancellationToken,
            _events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            let observed = Arc::clone(&self.0);
            Box::pin(async move {
                let _guard = CancellationOnDrop(observed, cancellation);
                std::future::pending().await
            })
        }
    }

    impl DownloadProvider for NeverProgressProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                });
                std::future::pending().await
            })
        }
    }

    impl DownloadProvider for DelayedDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(40)).await;
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                });
                Ok(DownloadResult::default())
            })
        }
    }

    impl DownloadProvider for FakeDownloadProvider {
        fn start<'a>(
            &'a self,
            _request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            Box::pin(async move {
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                });
                let _ = events.publish(TaskEvent::NetworkProgress { network_bytes: 900 });
                let _ = events.publish(TaskEvent::ChunkProgress {
                    chunk_id: ChunkId::from_bytes([1; 20]),
                    progress: TaskProgress {
                        network_bytes: 768,
                        decoded_bytes: 1_100,
                        written_bytes: 1_050,
                        committed_bytes: 1024,
                        total_decoded_bytes: Some(1024),
                        ..TaskProgress::default()
                    },
                });
                let _ = events.publish(TaskEvent::ThroughputUpdated {
                    network_bytes_per_second: 4_096,
                });
                Ok(DownloadResult {
                    committed_bytes: 1024,
                    outcome: sc_content::DownloadOutcome::Completed,
                })
            })
        }
    }

    /// A provider that waits for the host's pause and reports both runs, so the ABI's pause/resume behaviour is
    /// observable without a network.
    struct PausableProvider {
        runs: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl DownloadProvider for PausableProvider {
        fn start<'a>(
            &'a self,
            request: DownloadRequest,
            _cancellation: CancellationToken,
            events: EventBus<TaskEvent>,
        ) -> BoxFuture<'a, Result<DownloadResult, SdkError>> {
            let runs = Arc::clone(&self.runs);
            Box::pin(async move {
                runs.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                let control = request.control.clone().unwrap_or_default();
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Downloading,
                });
                // Wait for the host to ask for a pause or a cancel, bounded so a resumed run still finishes
                // promptly and a broken test cannot hang the suite. The bound is generous because the host's
                // request shares a lock with every other task poll, so a busy suite can delay it.
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(3_000);
                while !control.is_paused()
                    && !control.is_cancelled()
                    && std::time::Instant::now() < deadline
                {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                if control.is_cancelled() {
                    let _ = events.publish(TaskEvent::PhaseChanged {
                        state: TaskState::Cancelled,
                    });
                    let _ = events.publish(TaskEvent::Cancelled);
                    return Ok(DownloadResult {
                        committed_bytes: 0,
                        outcome: sc_content::DownloadOutcome::Cancelled,
                    });
                }
                if control.is_paused() {
                    let _ = events.publish(TaskEvent::PhaseChanged {
                        state: TaskState::Paused,
                    });
                    let _ = events.publish(TaskEvent::Paused);
                    return Ok(DownloadResult {
                        committed_bytes: 0,
                        outcome: sc_content::DownloadOutcome::Paused,
                    });
                }
                let _ = events.publish(TaskEvent::PhaseChanged {
                    state: TaskState::Completed,
                });
                let _ = events.publish(TaskEvent::Completed);
                Ok(DownloadResult {
                    committed_bytes: 7,
                    outcome: sc_content::DownloadOutcome::Completed,
                })
            })
        }
    }

    fn engine_with_pausable_provider(runs: Arc<std::sync::atomic::AtomicUsize>) -> u64 {
        let options = ContentEngineOptions {
            download_provider: Some(Arc::new(PausableProvider { runs })),
            ..ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered")
    }

    /// Pausing ends the run at a durable boundary and resuming starts a new one, which is what makes the
    /// journal the resume's starting point instead of a second full download.
    #[test]
    fn a_paused_task_resumes_with_a_new_run() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let engine = engine_with_pausable_provider(Arc::clone(&runs));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );

        // Wait until the first run has started, then pause it.
        let mut saw_downloading = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !saw_downloading && std::time::Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            match unsafe { sc_task_poll_event(task, &mut event, 20) } {
                ScStatus::Ok => {
                    if event.kind == task_event_kind::PHASE_CHANGED
                        && event.value == u64::from(task_state::DOWNLOADING)
                    {
                        saw_downloading = true;
                    }
                }
                ScStatus::NoEvent => {}
                other => panic!("unexpected poll status: {other:?}"),
            }
        }
        assert!(saw_downloading, "the first run must report that it started");
        assert_eq!(unsafe { sc_task_pause(task) }, ScStatus::Ok);

        // The paused phase and event arrive, and the status snapshot agrees.
        let mut saw_paused = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !saw_paused && std::time::Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            if unsafe { sc_task_poll_event(task, &mut event, 20) } == ScStatus::Ok
                && event.kind == task_event_kind::PAUSED
            {
                saw_paused = true;
            }
        }
        assert!(saw_paused, "a paused run must publish the paused event");
        let state = task_state_of(task);
        assert_eq!(state, task_state::PAUSED);

        // Resuming starts a second run over the same request, which completes.
        assert_eq!(unsafe { sc_task_resume(task) }, ScStatus::Ok);
        // A resumed run waits longer for a host action before completing on its own, so the deadline here is
        // wider than the wait it can no longer beat.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut saw_completed = false;
        let mut seen: Vec<u32> = Vec::new();
        while !saw_completed && std::time::Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            if unsafe { sc_task_poll_event(task, &mut event, 20) } == ScStatus::Ok {
                seen.push(event.kind);
                if event.kind == task_event_kind::COMPLETED {
                    saw_completed = true;
                }
            }
        }
        assert!(
            saw_completed,
            "the resumed run must complete; saw {seen:?} state={} runs={}",
            task_state_of(task),
            runs.load(std::sync::atomic::Ordering::Acquire)
        );
        assert_eq!(task_state_of(task), task_state::COMPLETED);
        assert_eq!(runs.load(std::sync::atomic::Ordering::Acquire), 2);

        // A finished task refuses both controls rather than pretending to act.
        assert_eq!(unsafe { sc_task_pause(task) }, ScStatus::InvalidArgument);
        assert_eq!(unsafe { sc_task_resume(task) }, ScStatus::InvalidArgument);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::InvalidHandle);
    }

    /// Resume observes the provider's paused outcome even when the host did not poll it first.
    #[test]
    fn a_paused_task_can_resume_without_an_intermediate_poll() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let engine = engine_with_pausable_provider(Arc::clone(&runs));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_task_pause(task) }, ScStatus::Ok);

        let deadline = Instant::now() + Duration::from_secs(5);
        while runs.load(std::sync::atomic::Ordering::Acquire) < 1 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        // Give the provider time to publish PAUSED and end. Reading status/events here would hide the bug by
        // draining those events before resume does it itself.
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(unsafe { sc_task_resume(task) }, ScStatus::Ok);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut completed = false;
        let mut saw_resumed = false;
        while Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            if unsafe { sc_task_poll_event(task, &mut event, 20) } != ScStatus::Ok {
                continue;
            }
            assert_ne!(
                event.kind,
                task_event_kind::PAUSED,
                "the old run's paused event must not follow a successful resume"
            );
            if event.kind == task_event_kind::RESUMED {
                saw_resumed = true;
            }
            if event.kind == task_event_kind::COMPLETED {
                completed = true;
                break;
            }
        }
        assert!(
            completed,
            "the resumed run must complete without a pre-resume poll"
        );
        assert!(
            saw_resumed,
            "the transition must publish one resumed marker"
        );
        assert_eq!(runs.load(std::sync::atomic::Ordering::Acquire), 2);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// A cancel must reach the run a resume started, which is a new runtime task behind the same token.
    ///
    /// `sc_task_cancel` cancelled the handle captured when the token was created, so after a pause and a resume
    /// the live run was never stopped: the host was told the download was cancelled while it kept fetching and
    /// could still report completed. The control is shared across every run of one task, so the cancel has to
    /// reach that too.
    #[test]
    fn a_resumed_run_stops_when_the_host_cancels() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let engine = engine_with_pausable_provider(Arc::clone(&runs));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        // Pause before the first run reaches its own wait: the pause is a request the run observes whenever it
        // gets there, so this does not depend on the host winning a race against a 500 ms window.
        assert_eq!(unsafe { sc_task_pause(task) }, ScStatus::Ok);
        assert!(
            wait_for_task_event(task, task_event_kind::PAUSED),
            "the first run must pause"
        );
        assert_eq!(task_state_of(task), task_state::PAUSED);

        // The resume starts a second run behind the same token; the cancel that follows must stop it.
        assert_eq!(unsafe { sc_task_resume(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert!(
            wait_for_task_event(task, task_event_kind::CANCELLED),
            "the resumed run must report cancellation, saw state={} runs={}",
            task_state_of(task),
            runs.load(std::sync::atomic::Ordering::Acquire)
        );
        assert_eq!(task_state_of(task), task_state::CANCELLED);
        assert_eq!(runs.load(std::sync::atomic::Ordering::Acquire), 2);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
    }

    /// Polls until one event kind arrives, or the deadline passes.
    fn wait_for_task_event(task: u64, kind: u32) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            if unsafe { sc_task_poll_event(task, &mut event, 20) } == ScStatus::Ok
                && event.kind == kind
            {
                return true;
            }
        }
        false
    }

    fn task_state_of(task: u64) -> u32 {
        let mut snapshot = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut snapshot) },
            ScStatus::Ok
        );
        snapshot.state
    }

    fn engine_with_download_provider(provider: Arc<dyn DownloadProvider>) -> u64 {
        let options = ContentEngineOptions {
            download_provider: Some(provider),
            ..ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered")
    }

    fn engine_with(provider: bool) -> u64 {
        let options = if provider {
            ContentEngineOptions {
                download_provider: Some(Arc::new(FakeDownloadProvider)),
                ..ContentEngineOptions::default()
            }
        } else {
            ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered")
    }

    fn request() -> ScDownloadRequest {
        ScDownloadRequest {
            struct_size: FULL_REQUEST_SIZE,
            chunk_concurrency: 0,
            app_id: 7,
            depot_id: 8,
            manifest_id: 9,
            destination: std::ptr::null(),
            destination_length: 0,
        }
    }

    /// A host destination travels with the task, is validated before any network work, and an older caller's
    /// smaller struct keeps the layout's own naming.
    #[test]
    fn a_host_destination_is_read_and_validated_by_declared_size() {
        let engine = engine_with(false);
        let destination = "wallpapers/12345";
        let mut request = ScDownloadRequest {
            destination: destination.as_ptr(),
            destination_length: destination.len(),
            ..request()
        };
        let mut task = 0_u64;
        // No provider is installed on a bare engine, so the call stops at the capability check; the size and
        // destination checks that come first are what this asserts.
        assert_eq!(
            unsafe { sc_download_start(engine, &request, &mut task) },
            ScStatus::Unsupported
        );

        // An older caller: the fields past its declared size are never read, even though the memory is present.
        request.struct_size = MIN_REQUEST_SIZE;
        assert_eq!(
            unsafe { sc_download_start(engine, &request, &mut task) },
            ScStatus::Unsupported
        );

        // A destination that is not a safe relative path is rejected by the provider, not silently applied;
        // here an unsafe value only has to pass the ABI's own UTF-8 and null checks.
        request.struct_size = FULL_REQUEST_SIZE;
        request.destination = std::ptr::null();
        request.destination_length = 4;
        assert_eq!(
            unsafe { sc_download_start(engine, &request, &mut task) },
            ScStatus::InvalidArgument
        );

        // A size below the first release is still a caller error.
        request.destination_length = 0;
        request.struct_size = 4;
        assert_eq!(
            unsafe { sc_download_start(engine, &request, &mut task) },
            ScStatus::InvalidStructSize
        );
    }

    #[test]
    fn a_download_task_reports_status_and_events_through_the_abi() {
        let engine = engine_with(true);
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut completed = false;
        let mut saw_progress = false;
        while Instant::now() < deadline {
            let mut event = crate::ScEvent::default();
            match unsafe { sc_task_poll_event(task, &mut event, 20) } {
                ScStatus::Ok => {
                    assert_eq!(event.id, task, "an event must name its own task");
                    if event.kind == task_event_kind::COMPLETED {
                        completed = true;
                        break;
                    }
                    if event.kind == task_event_kind::CHUNK_PROGRESS {
                        saw_progress = true;
                        assert_eq!(event.value, 1024);
                    }
                }
                ScStatus::NoEvent => {}
                other => panic!("poll returned {other:?}"),
            }
        }
        assert!(completed, "the task never reported completion");
        assert!(saw_progress, "the task never reported chunk progress");

        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok
        );
        assert_eq!(status.state, task_state::COMPLETED);
        assert_eq!(status.committed_bytes, 1024);
        assert_eq!(
            status.decoded_bytes, 1024,
            "known totals bound decoded progress"
        );
        assert_eq!(
            status.written_bytes, 1024,
            "known totals bound written progress"
        );
        assert_eq!(status.error_ordinal, task_failure::NONE);
        assert!(status.revision > 0);
        assert_eq!(status.network_bytes, 900);
        assert_eq!(status.network_bytes_per_second, 4_096);
        assert_eq!(status.first_content_received, 1);
        let revision = status.revision;
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok
        );
        assert_eq!(
            status.revision, revision,
            "unchanged reads preserve revision"
        );

        // A caller compiled against the original 72-byte prefix remains binary compatible and receives only
        // that prefix even though this library knows the appended minor-30 fields.
        let mut old = ScTaskStatusPrefix {
            struct_size: MIN_STATUS_SIZE,
            ..ScTaskStatusPrefix::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, std::ptr::from_mut(&mut old).cast()) },
            ScStatus::Ok
        );
        assert_eq!(old.state, task_state::COMPLETED);
        assert_eq!(old.committed_bytes, 1024);

        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::InvalidHandle);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn resume_without_a_pending_pause_is_refused() {
        let engine = engine_with(true);
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_task_resume(task) }, ScStatus::InvalidArgument);
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn an_accepted_cancel_that_never_settles_has_a_bounded_terminal_path() {
        let options = ContentEngineOptions {
            download_provider: Some(Arc::new(NeverProgressProvider)),
            download_terminal_policy: sc_content::DownloadTerminalPolicy::new(
                Duration::from_secs(2),
                Duration::from_millis(60),
            )
            .expect("test terminal policy"),
            ..ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        let engine = register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert!(wait_for_task_event(task, task_event_kind::FAILED));

        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok
        );
        assert_eq!(status.state, task_state::FAILED);
        assert_eq!(status.error_ordinal, task_failure::ABORT_TIMEOUT);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn an_accepted_pause_that_never_settles_has_a_bounded_terminal_path() {
        let options = ContentEngineOptions {
            download_provider: Some(Arc::new(NeverProgressProvider)),
            download_terminal_policy: sc_content::DownloadTerminalPolicy::new(
                Duration::from_secs(2),
                Duration::from_millis(60),
            )
            .expect("test terminal policy"),
            ..ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        let engine = register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert!(wait_for_task_event(task, task_event_kind::PHASE_CHANGED));
        assert_eq!(unsafe { sc_task_pause(task) }, ScStatus::Ok);
        assert!(wait_for_task_event(task, task_event_kind::FAILED));
        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok
        );
        assert_eq!(status.state, task_state::FAILED);
        assert_eq!(status.error_ordinal, task_failure::ABORT_TIMEOUT);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn engine_release_retires_download_tasks_without_explicit_retention_opt_in() {
        let engine = engine_with_download_provider(Arc::new(NeverProgressProvider));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::InvalidHandle
        );
    }

    #[test]
    fn session_generation_loss_keeps_the_task_queryable_until_explicit_release() {
        let engine = engine_with_download_provider(Arc::new(NeverProgressProvider));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert_eq!(
            unsafe { sc_engine_set_task_retention(engine, 1) },
            ScStatus::Ok
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);

        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok,
            "generation loss must not invalidate a caller-owned task token"
        );
        assert_eq!(status.state, task_state::FAILED);
        assert_eq!(status.error_ordinal, task_failure::SESSION_GENERATION_LOST);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::InvalidHandle);
    }

    #[test]
    fn a_progress_burst_is_coalesced_without_losing_phase_or_terminal_events() {
        let engine = engine_with_download_provider(Arc::new(BurstDownloadProvider));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        // Let the provider finish before the host drains anything, reproducing a slow polling consumer.
        let deadline = Instant::now() + Duration::from_secs(2);
        while task_state_of(task) != task_state::COMPLETED && Instant::now() < deadline {
            std::thread::yield_now();
        }

        let mut kinds = Vec::new();
        let mut progress = Vec::new();
        loop {
            let mut event = crate::ScEvent::default();
            match unsafe { sc_task_poll_event(task, &mut event, 0) } {
                ScStatus::Ok => {
                    kinds.push(event.kind);
                    if event.kind == task_event_kind::CHUNK_PROGRESS {
                        progress.push(event.value);
                    }
                }
                ScStatus::NoEvent => break,
                other => panic!("unexpected poll result: {other:?}"),
            }
        }
        assert_eq!(
            progress,
            vec![200],
            "only the newest advisory sample is pending"
        );
        assert!(kinds.contains(&task_event_kind::PHASE_CHANGED));
        assert!(kinds.contains(&task_event_kind::COMPLETED));
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn an_admitted_download_without_any_progress_fails_within_policy() {
        let observed_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let options = ContentEngineOptions {
            download_provider: Some(Arc::new(NeverProgressObservingCancellation(Arc::clone(
                &observed_cancel,
            )))),
            download_terminal_policy: sc_content::DownloadTerminalPolicy::new(
                Duration::from_millis(80),
                Duration::from_millis(40),
            )
            .expect("test terminal policy"),
            ..ContentEngineOptions::default()
        };
        let engine = ContentEngine::new(options).expect("engine");
        engine.start().expect("engine start");
        let engine = register_engine_for_test(
            engine,
            Arc::new(crate::session::SlotPasswordProvider::new()),
        )
        .expect("registered");
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );

        assert!(
            wait_for_task_event(task, task_event_kind::FAILED),
            "the bounded first-progress policy must terminally fail the task"
        );
        let mut status = ScTaskStatus {
            struct_size: STATUS_SIZE,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(task, &mut status) },
            ScStatus::Ok
        );
        assert_eq!(status.state, task_state::FAILED);
        assert_eq!(status.error_ordinal, task_failure::NO_PROGRESS);
        assert!(
            observed_cancel.load(std::sync::atomic::Ordering::Acquire),
            "the forced terminal path must cancel provider work before dropping it"
        );
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn a_timed_poll_wakes_when_the_task_publishes() {
        let engine = engine_with_download_provider(Arc::new(DelayedDownloadProvider));
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        // Consume TaskCreated so the next poll genuinely waits for the delayed provider event.
        let mut event = crate::ScEvent::default();
        while unsafe { sc_task_poll_event(task, &mut event, 0) } == ScStatus::Ok {}
        let started = Instant::now();
        assert_eq!(
            unsafe { sc_task_poll_event(task, &mut event, 1_000) },
            ScStatus::Ok
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "poll slept for its full timeout instead of waking on publication"
        );
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn an_empty_timed_poll_does_not_block_other_task_controls() {
        let engine = engine_with(true);
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Ok
        );
        assert!(wait_for_task_event(task, task_event_kind::COMPLETED));

        let poll = std::thread::spawn(move || {
            let mut event = crate::ScEvent::default();
            unsafe { sc_task_poll_event(task, &mut event, 300) }
        });
        std::thread::sleep(Duration::from_millis(40));
        let started = Instant::now();
        assert_eq!(unsafe { sc_task_cancel(task) }, ScStatus::Ok);
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "one empty poll must not hold the global task registry"
        );
        assert_eq!(poll.join().unwrap(), ScStatus::NoEvent);

        let released_poll = std::thread::spawn(move || {
            let mut event = crate::ScEvent::default();
            unsafe { sc_task_poll_event(task, &mut event, 120) }
        });
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(unsafe { sc_task_release(task) }, ScStatus::Ok);
        assert_eq!(
            released_poll.join().unwrap(),
            ScStatus::InvalidHandle,
            "a poll must not return an event after release invalidates its token"
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    #[test]
    fn a_download_stays_unsupported_without_a_provider_and_rejects_bad_requests() {
        let engine = engine_with(false);
        let mut task = 0_u64;
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), &mut task) },
            ScStatus::Unsupported,
            "an engine without a data plane must not hand out a download task"
        );
        assert_eq!(task, 0);

        let mut excessive = request();
        excessive.chunk_concurrency = MAX_CHUNK_CONCURRENCY + 1;
        assert_eq!(
            unsafe { sc_download_start(engine, &excessive, &mut task) },
            ScStatus::InvalidArgument,
            "the ABI must reject a value that would create an unbounded worker set"
        );

        // A struct below the minimum, and an identity without an app or depot, are caller errors.
        let mut small = request();
        small.struct_size = 4;
        assert_eq!(
            unsafe { sc_download_start(engine, &small, &mut task) },
            ScStatus::InvalidStructSize
        );
        let mut empty = request();
        empty.app_id = 0;
        assert_eq!(
            unsafe { sc_download_start(engine, &empty, &mut task) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_download_start(engine, std::ptr::null(), &mut task) },
            ScStatus::InvalidArgument
        );
        assert_eq!(
            unsafe { sc_download_start(engine, &request(), std::ptr::null_mut()) },
            ScStatus::InvalidArgument
        );

        // The frame's struct rule applies to the status struct too.
        let mut status = ScTaskStatus {
            struct_size: 4,
            ..ScTaskStatus::default()
        };
        assert_eq!(
            unsafe { sc_task_get_status(0xfeed, &mut status) },
            ScStatus::InvalidStructSize
        );
        assert_eq!(unsafe { sc_engine_release(engine) }, ScStatus::Ok);
    }

    /// The published failure ordinals must cover the families the shipped provider actually produces: a
    /// CDN/source failure is the network family rather than an entitlement one, and a decode failure keeps its
    /// own content-corrupted ordinal.
    #[test]
    fn the_published_failure_ordinals_cover_the_provider_families() {
        assert_eq!(
            failure_ordinal(ErrorCode::CdnUnavailable),
            task_failure::NETWORK
        );
        assert_eq!(
            failure_ordinal(ErrorCode::ContentCorrupted),
            task_failure::CONTENT_CORRUPTED
        );
        assert_eq!(
            failure_ordinal(ErrorCode::StorageUnavailable),
            task_failure::STORAGE
        );
        assert_eq!(
            failure_ordinal(ErrorCode::AuthenticationRequired),
            task_failure::AUTHORIZATION
        );
        assert_eq!(
            failure_ordinal(ErrorCode::ContentDirectoryUnavailable),
            task_failure::CONTENT_DIRECTORY_UNAVAILABLE
        );
        assert_eq!(
            failure_ordinal(ErrorCode::ManifestTransportUnavailable),
            task_failure::MANIFEST_TRANSPORT_UNAVAILABLE
        );
        // The ordinals themselves stay where they were published.
        assert_eq!(task_failure::NETWORK, 2);
        assert_eq!(task_failure::STORAGE, 3);
        assert_eq!(task_failure::CONTENT_CORRUPTED, 4);
        assert_eq!(task_failure::AUTHORIZATION, 5);
        assert_eq!(task_failure::INVALID_INPUT, 6);
        assert_eq!(task_failure::INTERNAL, 7);
        assert_eq!(task_failure::CDN_REFUSED, 8);
        assert_eq!(task_failure::SESSION_GENERATION_LOST, 11);
        assert_eq!(task_failure::CONTENT_DIRECTORY_UNAVAILABLE, 12);
        assert_eq!(task_failure::MANIFEST_TRANSPORT_UNAVAILABLE, 13);
    }
}
