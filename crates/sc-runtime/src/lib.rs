//! Runtime primitives for the high-level Steam Content SDK.
//!
//! This crate owns lifecycle and cancellation semantics, but deliberately does not own Steam
//! authentication, filesystem paths, network clients, or platform handles.  Data-plane crates can
//! inject their work through the typed event and cancellation interfaces exposed here.

use sc_types::{ErrorCode, SdkError, TaskId};
use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use tokio::sync::{broadcast, watch, Notify};

/// The maturity label attached to a capability.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Maturity {
    /// An internal or incomplete capability that can change without notice.
    Experimental,
    /// A usable preview that is not yet a support promise.
    Preview,
    /// A capability covered by the current runtime test contract.
    Supported,
    /// A capability retained only for migration and not recommended for new callers.
    Deprecated,
}

impl Maturity {
    /// Returns the stable label used by reports and bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Experimental => "experimental",
            Self::Preview => "preview",
            Self::Supported => "supported",
            Self::Deprecated => "deprecated",
        }
    }
}

impl fmt::Display for Maturity {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A high-level feature whose availability can be queried without attempting the operation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Capability {
    EngineLifecycle,
    CapabilityQuery,
    TypedEventBus,
    TaskCancellation,
    StreamCancellation,
    SessionControlPlane,
    WorkshopControlPlane,
    DownloadProviderComposition,
    StreamProviderComposition,
}

impl Capability {
    /// Returns the stable identifier used by reports and bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::EngineLifecycle => "engine_lifecycle",
            Self::CapabilityQuery => "capability_query",
            Self::TypedEventBus => "typed_event_bus",
            Self::TaskCancellation => "task_cancellation",
            Self::StreamCancellation => "stream_cancellation",
            Self::SessionControlPlane => "session_control_plane",
            Self::WorkshopControlPlane => "workshop_control_plane",
            Self::DownloadProviderComposition => "download_provider_composition",
            Self::StreamProviderComposition => "stream_provider_composition",
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Whether a capability is engine-implemented, host-configured, or blocked.
///
/// A caller must be able to tell "this build does not implement it" apart from "it is implemented
/// but this host has not configured it" without probing Steam or guessing from a bare boolean.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CapabilityState {
    /// Implemented and owned by the engine; usable without host configuration.
    Implemented,
    /// Implemented, but the host must supply configuration or provider wiring first.
    Configured,
    /// Not implemented in this build, or intentionally unavailable.
    Blocked,
}

impl CapabilityState {
    /// Returns the stable label used by reports and bindings.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Implemented => "implemented",
            Self::Configured => "configured",
            Self::Blocked => "blocked",
        }
    }

    /// Returns whether a capability needs host configuration to become usable.
    pub const fn requires_host_configuration(self) -> bool {
        matches!(self, Self::Configured)
    }
}

impl fmt::Display for CapabilityState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One capability and its explicit availability, state, and maturity information.
///
/// The `available` field is kept consistent with `state` by the constructors and
/// [`CapabilityDescriptor::set_configured`]: `Implemented` is always available and `Blocked` is
/// never available, while a `Configured` capability reports whether this host configured it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapabilityDescriptor {
    pub capability: Capability,
    pub maturity: Maturity,
    pub state: CapabilityState,
    pub available: bool,
    pub note: &'static str,
}

impl CapabilityDescriptor {
    /// Describes an engine-implemented capability that is usable now.
    pub const fn implemented(
        capability: Capability,
        maturity: Maturity,
        note: &'static str,
    ) -> Self {
        Self {
            capability,
            maturity,
            state: CapabilityState::Implemented,
            available: true,
            note,
        }
    }

    /// Describes an implemented capability that requires host configuration.
    pub const fn configured(
        capability: Capability,
        maturity: Maturity,
        configured: bool,
        note: &'static str,
    ) -> Self {
        Self {
            capability,
            maturity,
            state: CapabilityState::Configured,
            available: configured,
            note,
        }
    }

    /// Describes a capability this build does not implement.
    pub const fn blocked(capability: Capability, maturity: Maturity, note: &'static str) -> Self {
        Self {
            capability,
            maturity,
            state: CapabilityState::Blocked,
            available: false,
            note,
        }
    }

    /// Marks a host-configured capability and keeps availability consistent with the state.
    pub fn set_configured(&mut self, configured: bool) {
        self.state = CapabilityState::Configured;
        self.available = configured;
    }

    /// Returns whether the capability is usable right now.
    pub const fn is_available(&self) -> bool {
        self.available
    }

    /// Returns whether the descriptor is internally consistent.
    pub const fn is_consistent(&self) -> bool {
        match self.state {
            CapabilityState::Implemented => self.available,
            CapabilityState::Configured => true,
            CapabilityState::Blocked => !self.available,
        }
    }

    /// Returns the maturity label without requiring callers to format the enum.
    pub const fn maturity_label(&self) -> &'static str {
        self.maturity.as_str()
    }

    /// Returns the state label without requiring callers to format the enum.
    pub const fn state_label(&self) -> &'static str {
        self.state.as_str()
    }
}

/// A snapshot of the runtime's capabilities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapabilityReport {
    pub api_version: &'static str,
    pub capabilities: Vec<CapabilityDescriptor>,
}

impl CapabilityReport {
    /// Returns the descriptor for a capability, if it is in this report.
    pub fn get(&self, capability: Capability) -> Option<&CapabilityDescriptor> {
        self.capabilities
            .iter()
            .find(|descriptor| descriptor.capability == capability)
    }

    /// Returns whether a capability is both present and currently usable.
    pub fn is_available(&self, capability: Capability) -> bool {
        self.get(capability)
            .map(|descriptor| descriptor.available)
            .unwrap_or(false)
    }
}

fn capability_report() -> CapabilityReport {
    CapabilityReport {
        api_version: "0.1",
        capabilities: vec![
            CapabilityDescriptor::implemented(
                Capability::EngineLifecycle,
                Maturity::Supported,
                "synchronous lifecycle and deterministic shutdown",
            ),
            CapabilityDescriptor::implemented(
                Capability::CapabilityQuery,
                Maturity::Supported,
                "reports availability without probing Steam",
            ),
            CapabilityDescriptor::implemented(
                Capability::TypedEventBus,
                Maturity::Supported,
                "bounded typed events with explicit lag reporting",
            ),
            CapabilityDescriptor::implemented(
                Capability::TaskCancellation,
                Maturity::Supported,
                "idempotent cooperative task cancellation",
            ),
            CapabilityDescriptor::implemented(
                Capability::StreamCancellation,
                Maturity::Supported,
                "idempotent cooperative stream cancellation",
            ),
            CapabilityDescriptor::blocked(
                Capability::SessionControlPlane,
                Maturity::Experimental,
                "requires a host session provider; no provider is configured",
            ),
            CapabilityDescriptor::blocked(
                Capability::WorkshopControlPlane,
                Maturity::Experimental,
                "requires a host Workshop provider; no provider is configured",
            ),
            CapabilityDescriptor::configured(
                Capability::DownloadProviderComposition,
                Maturity::Preview,
                false,
                "implemented, usable once an application injects a data-plane provider",
            ),
            CapabilityDescriptor::configured(
                Capability::StreamProviderComposition,
                Maturity::Preview,
                false,
                "implemented, usable once an application injects a range provider",
            ),
        ],
    }
}

/// A bounded typed event bus backed by Tokio broadcast delivery.
///
/// Each receiver has its own bounded cursor.  If a receiver falls behind, its next receive
/// returns [`EventBusError::Overflow`] with the exact number of skipped events.  Events are never
/// silently replaced by a generic log message.
pub struct EventBus<T> {
    sender: broadcast::Sender<T>,
    closed: Arc<AtomicBool>,
    close_signal: watch::Sender<bool>,
    gate: Arc<Mutex<()>>,
    wake: Arc<(Mutex<u64>, Condvar)>,
    capacity: usize,
}

impl<T> Clone for EventBus<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            closed: Arc::clone(&self.closed),
            close_signal: self.close_signal.clone(),
            gate: Arc::clone(&self.gate),
            wake: Arc::clone(&self.wake),
            capacity: self.capacity,
        }
    }
}

impl<T: Clone + Send + 'static> EventBus<T> {
    /// Creates a bounded event bus.
    pub fn new(capacity: usize) -> Result<Self, SdkError> {
        if capacity == 0 {
            return Err(SdkError::new(
                ErrorCode::InvalidInput,
                "event bus capacity must be greater than zero",
            ));
        }
        let (sender, _) = broadcast::channel(capacity);
        let (close_signal, _) = watch::channel(false);
        Ok(Self {
            sender,
            closed: Arc::new(AtomicBool::new(false)),
            close_signal,
            gate: Arc::new(Mutex::new(())),
            wake: Arc::new((Mutex::new(0), Condvar::new())),
            capacity,
        })
    }

    /// Returns the configured queue capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Creates an independent receiver cursor.
    pub fn subscribe(&self) -> EventReceiver<T> {
        EventReceiver {
            receiver: self.sender.subscribe(),
            closed: Arc::clone(&self.closed),
            close_signal: self.close_signal.subscribe(),
            wake: Arc::clone(&self.wake),
        }
    }

    /// Publishes an event and returns the number of receivers that accepted its cursor.
    ///
    /// `Ok(0)` means that no receiver was subscribed.  It is not an overflow: a caller that needs
    /// guaranteed delivery must subscribe before publishing.
    pub fn publish(&self, event: T) -> Result<usize, EventBusError> {
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.closed.load(Ordering::Acquire) {
            return Err(EventBusError::Closed);
        }
        let result = match self.sender.send(event) {
            Ok(receiver_count) => Ok(receiver_count),
            Err(_) => Ok(0),
        };
        let (generation, wake) = &*self.wake;
        let mut generation = generation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *generation = generation.wrapping_add(1);
        wake.notify_all();
        result
    }

    /// Marks the bus closed.  Existing receivers can drain already queued events first.
    pub fn close(&self) -> bool {
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let changed = !self.closed.swap(true, Ordering::AcqRel);
        if changed {
            let _ = self.close_signal.send(true);
            let (generation, wake) = &*self.wake;
            let mut generation = generation
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *generation = generation.wrapping_add(1);
            wake.notify_all();
        }
        changed
    }

    /// Returns the number of currently subscribed receivers.
    pub fn receiver_count(&self) -> usize {
        self.sender.receiver_count()
    }
}

/// A receiver for a bounded typed event bus.
pub struct EventReceiver<T> {
    receiver: broadcast::Receiver<T>,
    closed: Arc<AtomicBool>,
    close_signal: watch::Receiver<bool>,
    wake: Arc<(Mutex<u64>, Condvar)>,
}

/// A cloneable synchronous wake handle for a receiver whose events are consumed elsewhere.
#[derive(Clone)]
pub struct EventWaitHandle {
    wake: Arc<(Mutex<u64>, Condvar)>,
}

impl EventWaitHandle {
    /// Snapshots the current publication generation before a consumer checks its queue.
    pub fn generation(&self) -> u64 {
        *self
            .wake
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits for publication/closure after `observed`, or until `timeout` expires.
    pub fn wait_after(&self, observed: u64, timeout: std::time::Duration) {
        let (generation, wake) = &*self.wake;
        let current = generation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = wake.wait_timeout_while(current, timeout, |value| *value == observed);
    }
}

impl<T: Clone + Send + 'static> EventReceiver<T> {
    /// Receives the next event, explicitly reporting queue overflow or closure.
    pub async fn recv(&mut self) -> Result<T, EventBusError> {
        loop {
            match self.receiver.try_recv() {
                Ok(event) => return Ok(event),
                Err(broadcast::error::TryRecvError::Lagged(dropped)) => {
                    return Err(EventBusError::Overflow { dropped })
                }
                Err(broadcast::error::TryRecvError::Closed) => return Err(EventBusError::Closed),
                Err(broadcast::error::TryRecvError::Empty) => {}
            }
            if self.closed.load(Ordering::Acquire) {
                return Err(EventBusError::Closed);
            }
            tokio::select! {
                result = self.receiver.recv() => match result {
                    Ok(event) => return Ok(event),
                    Err(broadcast::error::RecvError::Lagged(dropped)) => {
                        return Err(EventBusError::Overflow { dropped })
                    }
                    Err(broadcast::error::RecvError::Closed) => return Err(EventBusError::Closed),
                },
                result = self.close_signal.changed() => {
                    if result.is_err() {
                        return Err(EventBusError::Closed);
                    }
                }
            }
        }
    }

    /// Returns a cloneable wake handle for synchronous consumers such as the C ABI.
    pub fn wait_handle(&self) -> EventWaitHandle {
        EventWaitHandle {
            wake: Arc::clone(&self.wake),
        }
    }

    /// Receives an event without waiting.
    pub fn try_recv(&mut self) -> Result<T, EventBusError> {
        match self.receiver.try_recv() {
            Ok(event) => Ok(event),
            Err(broadcast::error::TryRecvError::Lagged(dropped)) => {
                Err(EventBusError::Overflow { dropped })
            }
            Err(broadcast::error::TryRecvError::Closed) => Err(EventBusError::Closed),
            Err(broadcast::error::TryRecvError::Empty) if self.closed.load(Ordering::Acquire) => {
                Err(EventBusError::Closed)
            }
            Err(broadcast::error::TryRecvError::Empty) => Err(EventBusError::Empty),
        }
    }
}

/// Errors observed while consuming a bounded event bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventBusError {
    /// The receiver fell behind and this many events were discarded for it.
    Overflow { dropped: u64 },
    /// The bus has been closed and no queued event remains.
    Closed,
    /// No event is currently available for [`EventReceiver::try_recv`].
    Empty,
}

impl fmt::Display for EventBusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow { dropped } => write!(
                formatter,
                "event queue overflowed; dropped {dropped} events"
            ),
            Self::Closed => formatter.write_str("event bus is closed"),
            Self::Empty => formatter.write_str("event queue is empty"),
        }
    }
}

impl std::error::Error for EventBusError {}

/// A stream identity allocated by the runtime.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StreamId(u64);

impl StreamId {
    /// Creates a stream identity from a runtime value.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the runtime value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl fmt::Display for StreamId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum HandleKind {
    Task(TaskId),
    Stream(StreamId),
}

impl HandleKind {
    fn cancel_event(self) -> RuntimeEvent {
        match self {
            Self::Task(task_id) => RuntimeEvent::TaskCancelled { task_id },
            Self::Stream(stream_id) => RuntimeEvent::StreamCancelled { stream_id },
        }
    }

    fn close_event(self) -> RuntimeEvent {
        match self {
            Self::Task(task_id) => RuntimeEvent::TaskClosed { task_id },
            Self::Stream(stream_id) => RuntimeEvent::StreamClosed { stream_id },
        }
    }

    /// Returns the deterministic shutdown rank of this child handle.
    ///
    /// Streams are consumers and are stopped before tasks, which are producers: a consumer must not
    /// keep asking a producer for work while shutdown is in progress. Within a kind, children stop
    /// in ascending creation order so the sequence is reproducible instead of depending on hash-map
    /// iteration order.
    fn shutdown_rank(self) -> (u8, u64) {
        match self {
            Self::Stream(stream_id) => (0, stream_id.get()),
            Self::Task(task_id) => (1, task_id.get()),
        }
    }
}

struct HandleState {
    kind: HandleKind,
    cancelled: AtomicBool,
    closed: AtomicBool,
    cancellation_notify: Notify,
    events: EventBus<RuntimeEvent>,
}

impl HandleState {
    fn cancel(&self) -> bool {
        let changed = !self.cancelled.swap(true, Ordering::AcqRel);
        if changed {
            self.cancellation_notify.notify_waiters();
            let _ = self.events.publish(self.kind.cancel_event());
        }
        changed
    }

    fn close(&self) -> bool {
        let changed = !self.closed.swap(true, Ordering::AcqRel);
        if changed {
            self.cancel();
            let _ = self.events.publish(self.kind.close_event());
        }
        changed
    }

    fn finish(&self) -> bool {
        let changed = !self.closed.swap(true, Ordering::AcqRel);
        if changed {
            let _ = self.events.publish(self.kind.close_event());
        }
        changed
    }
}

/// A cooperative cancellation token passed to injected provider work.
#[derive(Clone)]
pub struct CancellationToken {
    state: Arc<HandleState>,
}

impl CancellationToken {
    /// Returns whether the owning task or stream has been cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::Acquire)
    }

    /// Waits until cancellation is requested.
    pub async fn cancelled(&self) {
        while !self.is_cancelled() {
            let notified = self.state.cancellation_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// Typed runtime events concerning task and stream ownership.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeEvent {
    TaskCreated { task_id: TaskId },
    TaskCancelled { task_id: TaskId },
    TaskClosed { task_id: TaskId },
    StreamCreated { stream_id: StreamId },
    StreamCancelled { stream_id: StreamId },
    StreamClosed { stream_id: StreamId },
    EngineClosed,
}

/// A task handle whose cancellation and close operations are idempotent.
#[derive(Clone)]
pub struct TaskHandle {
    state: Arc<HandleState>,
    task_id: TaskId,
}

impl TaskHandle {
    /// Returns the task identity.
    pub const fn id(&self) -> TaskId {
        self.task_id
    }

    /// Requests cooperative cancellation.  The return value is true only for the first request.
    pub fn cancel(&self) -> bool {
        self.state.cancel()
    }

    /// Closes the handle and propagates cancellation.  Repeated calls are harmless.
    pub fn close(&self) -> bool {
        self.state.close()
    }

    /// Marks a completed task terminal without turning completion into cancellation.
    pub fn finish(&self) -> bool {
        self.state.finish()
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::Acquire)
    }

    /// Returns whether the handle has been closed.
    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }

    /// Returns a token that provider work can poll or await.
    pub fn cancellation_token(&self) -> CancellationToken {
        CancellationToken {
            state: Arc::clone(&self.state),
        }
    }
}

impl fmt::Debug for TaskHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TaskHandle")
            .field("id", &self.task_id)
            .field("cancelled", &self.is_cancelled())
            .field("closed", &self.is_closed())
            .finish()
    }
}

/// A stream handle whose cancellation and close operations are idempotent.
#[derive(Clone)]
pub struct StreamHandle {
    state: Arc<HandleState>,
    stream_id: StreamId,
}

impl StreamHandle {
    /// Returns the stream identity.
    pub const fn id(&self) -> StreamId {
        self.stream_id
    }

    /// Requests cooperative cancellation.  The return value is true only for the first request.
    pub fn cancel(&self) -> bool {
        self.state.cancel()
    }

    /// Closes the handle and propagates cancellation.  Repeated calls are harmless.
    pub fn close(&self) -> bool {
        self.state.close()
    }

    /// Returns whether cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.state.cancelled.load(Ordering::Acquire)
    }

    /// Returns whether the handle has been closed.
    pub fn is_closed(&self) -> bool {
        self.state.closed.load(Ordering::Acquire)
    }

    /// Returns a token that provider work can poll or await.
    pub fn cancellation_token(&self) -> CancellationToken {
        CancellationToken {
            state: Arc::clone(&self.state),
        }
    }
}

impl fmt::Debug for StreamHandle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StreamHandle")
            .field("id", &self.stream_id)
            .field("cancelled", &self.is_cancelled())
            .field("closed", &self.is_closed())
            .finish()
    }
}

/// Lifecycle states of an [`Engine`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineState {
    Created,
    Running,
    Closing,
    Closed,
}

impl EngineState {
    fn as_u8(self) -> u8 {
        match self {
            Self::Created => 0,
            Self::Running => 1,
            Self::Closing => 2,
            Self::Closed => 3,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            0 => Self::Created,
            1 => Self::Running,
            2 => Self::Closing,
            _ => Self::Closed,
        }
    }
}

/// Options for creating a runtime engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EngineOptions {
    /// Maximum number of events retained per event receiver.
    pub event_capacity: usize,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self { event_capacity: 64 }
    }
}

struct EngineInner {
    lifecycle_gate: Mutex<()>,
    state: AtomicU8,
    next_task_id: AtomicU64,
    next_stream_id: AtomicU64,
    events: EventBus<RuntimeEvent>,
    children: Mutex<HashMap<HandleKind, Weak<HandleState>>>,
}

/// A cloneable, platform-neutral engine owner.
#[derive(Clone)]
pub struct Engine {
    inner: Arc<EngineInner>,
}

impl Engine {
    /// Creates an engine in the [`EngineState::Created`] state.
    pub fn new(options: EngineOptions) -> Result<Self, SdkError> {
        Ok(Self {
            inner: Arc::new(EngineInner {
                lifecycle_gate: Mutex::new(()),
                state: AtomicU8::new(EngineState::Created.as_u8()),
                next_task_id: AtomicU64::new(1),
                next_stream_id: AtomicU64::new(1),
                events: EventBus::new(options.event_capacity)?,
                children: Mutex::new(HashMap::new()),
            }),
        })
    }

    /// Returns the current lifecycle state.
    pub fn state(&self) -> EngineState {
        EngineState::from_u8(self.inner.state.load(Ordering::Acquire))
    }

    /// Starts the engine.  Calling start while already running is idempotent.
    pub fn start(&self) -> Result<(), SdkError> {
        let _lifecycle = self
            .inner
            .lifecycle_gate
            .lock()
            .map_err(|_| internal_error("engine lifecycle gate is poisoned"))?;
        loop {
            let state = self.state();
            match state {
                EngineState::Running => return Ok(()),
                EngineState::Created => match self.inner.state.compare_exchange(
                    EngineState::Created.as_u8(),
                    EngineState::Running.as_u8(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return Ok(()),
                    Err(_) => continue,
                },
                EngineState::Closing | EngineState::Closed => {
                    return Err(lifecycle_error("engine cannot start after shutdown"))
                }
            }
        }
    }

    /// Closes the engine and all child handles.  Repeated calls are harmless.
    ///
    /// Shutdown order is deterministic: stream consumers are cancelled and closed before task
    /// producers, and each group closes in ascending creation order. New tasks and streams are
    /// rejected as soon as the engine leaves `Running`.
    pub fn close(&self) -> Result<(), SdkError> {
        let _lifecycle = self
            .inner
            .lifecycle_gate
            .lock()
            .map_err(|_| internal_error("engine lifecycle gate is poisoned"))?;
        match self.state() {
            EngineState::Closed => return Ok(()),
            EngineState::Created | EngineState::Running | EngineState::Closing => self
                .inner
                .state
                .store(EngineState::Closing.as_u8(), Ordering::Release),
        }

        let mut handles = self
            .inner
            .children
            .lock()
            .map_err(|_| internal_error("engine child registry is poisoned"))?
            .values()
            .filter_map(Weak::upgrade)
            .collect::<Vec<_>>();
        handles.sort_by_key(|handle| handle.kind.shutdown_rank());
        for handle in handles {
            handle.close();
        }
        let _ = self.inner.events.publish(RuntimeEvent::EngineClosed);
        self.inner.events.close();
        self.inner
            .state
            .store(EngineState::Closed.as_u8(), Ordering::Release);
        Ok(())
    }

    /// Alias for callers that use shutdown terminology.
    pub fn shutdown(&self) -> Result<(), SdkError> {
        self.close()
    }

    /// Returns the runtime event receiver for this engine instance.
    pub fn events(&self) -> EventReceiver<RuntimeEvent> {
        self.inner.events.subscribe()
    }

    /// Returns the capability report without contacting Steam or a provider.
    pub fn capabilities(&self) -> CapabilityReport {
        capability_report()
    }

    /// Allocates a child task handle.  Tasks can only be created after start.
    pub fn create_task(&self) -> Result<TaskHandle, SdkError> {
        let _lifecycle = self
            .inner
            .lifecycle_gate
            .lock()
            .map_err(|_| internal_error("engine lifecycle gate is poisoned"))?;
        self.ensure_running()?;
        let task_id = TaskId::new(next_id(&self.inner.next_task_id)?);
        let state = Arc::new(HandleState {
            kind: HandleKind::Task(task_id),
            cancelled: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            cancellation_notify: Notify::new(),
            events: self.inner.events.clone(),
        });
        self.register_child(&state)?;
        if let Err(error) =
            publish_runtime(&self.inner.events, RuntimeEvent::TaskCreated { task_id })
        {
            if let Ok(mut children) = self.inner.children.lock() {
                children.remove(&state.kind);
            }
            state.close();
            return Err(error);
        }
        Ok(TaskHandle { state, task_id })
    }

    /// Allocates a child stream handle.  Streams can only be opened after start.
    pub fn create_stream(&self) -> Result<StreamHandle, SdkError> {
        let _lifecycle = self
            .inner
            .lifecycle_gate
            .lock()
            .map_err(|_| internal_error("engine lifecycle gate is poisoned"))?;
        self.ensure_running()?;
        let stream_id = StreamId::new(next_id(&self.inner.next_stream_id)?);
        let state = Arc::new(HandleState {
            kind: HandleKind::Stream(stream_id),
            cancelled: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            cancellation_notify: Notify::new(),
            events: self.inner.events.clone(),
        });
        self.register_child(&state)?;
        if let Err(error) = publish_runtime(
            &self.inner.events,
            RuntimeEvent::StreamCreated { stream_id },
        ) {
            if let Ok(mut children) = self.inner.children.lock() {
                children.remove(&state.kind);
            }
            state.close();
            return Err(error);
        }
        Ok(StreamHandle { state, stream_id })
    }

    fn ensure_running(&self) -> Result<(), SdkError> {
        if self.state() == EngineState::Running {
            Ok(())
        } else {
            Err(lifecycle_error("engine must be running for this operation"))
        }
    }

    fn register_child(&self, state: &Arc<HandleState>) -> Result<(), SdkError> {
        let mut children = self
            .inner
            .children
            .lock()
            .map_err(|_| internal_error("engine child registry is poisoned"))?;
        if self.state() != EngineState::Running {
            return Err(lifecycle_error("engine is shutting down"));
        }
        children.retain(|_, handle| handle.strong_count() != 0);
        children.insert(state.kind, Arc::downgrade(state));
        Ok(())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if Arc::strong_count(&self.inner) == 1 {
            let _ = self.close();
        }
    }
}

fn next_id(counter: &AtomicU64) -> Result<u64, SdkError> {
    let mut current = counter.load(Ordering::Acquire);
    loop {
        let next = current
            .checked_add(1)
            .ok_or_else(|| internal_error("runtime identity counter exhausted"))?;
        match counter.compare_exchange(current, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Ok(current),
            Err(actual) => current = actual,
        }
    }
}

fn publish_runtime(events: &EventBus<RuntimeEvent>, event: RuntimeEvent) -> Result<(), SdkError> {
    events
        .publish(event)
        .map(|_| ())
        .map_err(|_| internal_error("runtime event bus is closed"))
}

fn lifecycle_error(summary: &'static str) -> SdkError {
    SdkError::new(ErrorCode::InvalidInput, summary)
}

fn internal_error(summary: &'static str) -> SdkError {
    SdkError::new(ErrorCode::InternalError, summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_lifecycle_is_explicit_and_idempotent() {
        let engine = Engine::new(EngineOptions::default()).unwrap();
        assert_eq!(engine.state(), EngineState::Created);
        engine.start().unwrap();
        engine.start().unwrap();
        assert_eq!(engine.state(), EngineState::Running);
        engine.close().unwrap();
        engine.close().unwrap();
        assert_eq!(engine.state(), EngineState::Closed);
        assert_eq!(engine.start().unwrap_err().code, ErrorCode::InvalidInput);
    }

    #[test]
    fn capability_report_labels_unsupported_control_planes() {
        let engine = Engine::new(EngineOptions::default()).unwrap();
        let report = engine.capabilities();
        let session = report.get(Capability::SessionControlPlane).unwrap();
        assert!(!session.available);
        assert_eq!(session.maturity_label(), "experimental");
        assert!(report.is_available(Capability::TaskCancellation));
    }

    #[test]
    fn capability_report_distinguishes_implemented_configured_and_blocked() {
        let engine = Engine::new(EngineOptions::default()).unwrap();
        let report = engine.capabilities();

        // Engine-owned behavior is implemented and usable without host configuration.
        let lifecycle = report.get(Capability::EngineLifecycle).unwrap();
        assert_eq!(lifecycle.state, CapabilityState::Implemented);
        assert!(lifecycle.available);
        assert!(!lifecycle.state.requires_host_configuration());
        assert_eq!(lifecycle.state_label(), "implemented");

        // Provider composition is implemented but unusable until the host injects a provider.
        let download = report.get(Capability::DownloadProviderComposition).unwrap();
        assert_eq!(download.state, CapabilityState::Configured);
        assert!(download.state.requires_host_configuration());
        assert!(!download.available);
        assert!(!report.is_available(Capability::DownloadProviderComposition));

        // A missing control plane is reported as blocked rather than merely unavailable.
        let session = report.get(Capability::SessionControlPlane).unwrap();
        assert_eq!(session.state, CapabilityState::Blocked);
        assert!(!session.available);
        assert_eq!(session.state_label(), "blocked");

        // Every descriptor in the report keeps state and availability consistent.
        for descriptor in &report.capabilities {
            assert!(
                descriptor.is_consistent(),
                "inconsistent descriptor: {descriptor:?}"
            );
        }
    }

    #[test]
    fn set_configured_keeps_state_and_availability_consistent() {
        let mut descriptor = CapabilityDescriptor::configured(
            Capability::StreamProviderComposition,
            Maturity::Preview,
            false,
            "synthetic",
        );
        assert!(!descriptor.available);
        descriptor.set_configured(true);
        assert_eq!(descriptor.state, CapabilityState::Configured);
        assert!(descriptor.available);
        assert!(descriptor.is_consistent());
        descriptor.set_configured(false);
        assert!(!descriptor.available);
        assert!(descriptor.is_consistent());
    }

    #[test]
    fn shutdown_order_is_deterministic_and_consumers_stop_first() {
        let engine = Engine::new(EngineOptions::default()).unwrap();
        let mut events = engine.events();
        engine.start().unwrap();

        // Create children in a deliberately interleaved order.
        let task_a = engine.create_task().unwrap();
        let stream_a = engine.create_stream().unwrap();
        let task_b = engine.create_task().unwrap();
        let stream_b = engine.create_stream().unwrap();
        let (task_a_id, task_b_id) = (task_a.id().get(), task_b.id().get());
        let (stream_a_id, stream_b_id) = (stream_a.id().get(), stream_b.id().get());

        // New work is rejected as soon as shutdown starts, before any handle is closed.
        engine.close().unwrap();
        assert!(engine.create_task().is_err());
        assert!(engine.create_stream().is_err());

        let mut closed = Vec::new();
        while let Ok(event) = events.try_recv() {
            match event {
                RuntimeEvent::StreamClosed { stream_id } => {
                    closed.push(("stream", stream_id.get()))
                }
                RuntimeEvent::TaskClosed { task_id } => closed.push(("task", task_id.get())),
                _ => {}
            }
        }
        assert_eq!(
            closed,
            vec![
                ("stream", stream_a_id),
                ("stream", stream_b_id),
                ("task", task_a_id),
                ("task", task_b_id),
            ]
        );

        // Repeated shutdown is harmless and publishes nothing further.
        engine.close().unwrap();
        assert_eq!(events.try_recv(), Err(EventBusError::Closed));
    }

    #[tokio::test]
    async fn event_queue_overflow_is_typed_and_bounded() {
        let bus = EventBus::new(2).unwrap();
        let mut receiver = bus.subscribe();
        assert_eq!(bus.publish(1_u8).unwrap(), 1);
        assert_eq!(bus.publish(2_u8).unwrap(), 1);
        assert_eq!(bus.publish(3_u8).unwrap(), 1);
        assert_eq!(
            receiver.try_recv(),
            Err(EventBusError::Overflow { dropped: 1 })
        );
        assert_eq!(receiver.try_recv(), Ok(2));
        assert_eq!(receiver.try_recv(), Ok(3));
    }

    #[tokio::test]
    async fn handle_cancellation_is_idempotent_and_wakes_provider_work() {
        let engine = Engine::new(EngineOptions::default()).unwrap();
        engine.start().unwrap();
        let task = engine.create_task().unwrap();
        let token = task.cancellation_token();
        assert!(task.cancel());
        assert!(!task.cancel());
        token.cancelled().await;
        assert!(token.is_cancelled());
        assert!(task.close());
        assert!(!task.close());

        let stream = engine.create_stream().unwrap();
        assert!(stream.close());
        assert!(!stream.close());
    }
}
