//! Process-wide admission and payload accounting for concurrent transfers.
//!
//! The governor owns no network or payload data.  It only lends RAII permits, so every return,
//! cancellation, and panic releases the corresponding task, fetch, and estimated-byte capacity.

use crate::{DownloadError, TaskControl};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

pub(crate) const MAX_ACTIVE_TASKS: usize = 8;
pub(crate) const MAX_ACTIVE_FETCHES: usize = sc_transport::MAX_PROCESS_ACTIVE_FETCHES;
pub(crate) const MAX_FETCHES_PER_TASK: usize = 16;
pub(crate) const MAX_IN_FLIGHT_ESTIMATED_BYTES: u64 =
    sc_transport::MAX_PROCESS_IN_FLIGHT_FETCH_BYTES;

#[derive(Default)]
struct State {
    next_task: u64,
    waiting_tasks: VecDeque<u64>,
    tasks: BTreeMap<u64, TaskState>,
    active_fetches: usize,
    in_flight_bytes: u64,
    #[cfg(test)]
    peak_active_fetches: usize,
    #[cfg(test)]
    peak_in_flight_bytes: u64,
    #[cfg(test)]
    peak_fetches_per_task: usize,
}

#[derive(Default)]
struct TaskState {
    ready: bool,
    started: bool,
    charged_bytes: u64,
    fetches: usize,
    cohort_member: bool,
}

#[derive(Default)]
struct Governor {
    state: Mutex<State>,
    changed: Condvar,
}

fn governor() -> &'static Governor {
    static GOVERNOR: OnceLock<Governor> = OnceLock::new();
    GOVERNOR.get_or_init(Governor::default)
}

/// Admission for one concurrent engine run.
pub(crate) struct TaskPermit {
    id: u64,
}

impl TaskPermit {
    /// Registers a serial caller without occupying the bounded concurrent-task cohort.
    ///
    /// Its individual fetches still pay the same global request and byte permits. The async provider separately
    /// bounds blocking pipeline executions; this path avoids making independent synchronous callers hold OS
    /// threads merely to wait for cohort admission.
    pub(crate) fn register() -> Result<Self, DownloadError> {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.next_task = state
            .next_task
            .checked_add(1)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let id = state.next_task;
        state.tasks.insert(id, TaskState::default());
        Ok(Self { id })
    }

    pub(crate) fn acquire(control: &TaskControl) -> Result<Self, DownloadError> {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.next_task = state
            .next_task
            .checked_add(1)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let id = state.next_task;
        state.waiting_tasks.push_back(id);
        loop {
            let is_front = state.waiting_tasks.front() == Some(&id);
            let active_cohort = state
                .tasks
                .values()
                .filter(|task| task.cohort_member)
                .count();
            if is_front && active_cohort < MAX_ACTIVE_TASKS {
                state.waiting_tasks.pop_front();
                state.tasks.insert(
                    id,
                    TaskState {
                        cohort_member: true,
                        ..TaskState::default()
                    },
                );
                governor.changed.notify_all();
                return Ok(Self { id });
            }
            if control.is_cancelled() || control.is_paused() {
                state.waiting_tasks.retain(|ticket| *ticket != id);
                governor.changed.notify_all();
                return Err(if control.is_paused() {
                    DownloadError::Paused
                } else {
                    DownloadError::Cancelled
                });
            }
            let (next, _) = governor
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }

    /// Makes this task eligible for its startup fetch. Tasks still preparing do not stall useful work.
    pub(crate) fn ready(&self) {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(task) = state.tasks.get_mut(&self.id) {
            task.ready = true;
        }
        governor.changed.notify_all();
    }

    pub(crate) fn acquire_fetch(
        &self,
        compressed: u64,
        decoded: u64,
        control: &TaskControl,
        wait: bool,
    ) -> Result<Option<EncodedLease>, DownloadError> {
        let bytes = compressed
            .checked_add(decoded)
            .ok_or(DownloadError::ArithmeticOverflow)?;
        let oversized = bytes > MAX_IN_FLIGHT_ESTIMATED_BYTES;

        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        loop {
            let (own_fetches, own_started) = state
                .tasks
                .get(&self.id)
                .map_or((0, false), |task| (task.fetches, task.started));
            let startup_waiting = state
                .tasks
                .iter()
                .any(|(id, task)| *id != self.id && task.ready && !task.started);
            let own_charged = state
                .tasks
                .get(&self.id)
                .map_or(0, |task| task.charged_bytes);
            let lower_served_peer_active = state.tasks.iter().any(|(id, task)| {
                *id != self.id
                    && task.ready
                    && task.started
                    && task.fetches > 0
                    && task.charged_bytes < own_charged
            });
            let bytes_after = state.in_flight_bytes.checked_add(bytes);
            let memory_available = if oversized {
                state.active_fetches == 0 && state.in_flight_bytes == 0
            } else {
                bytes_after.is_some_and(|total| total <= MAX_IN_FLIGHT_ESTIMATED_BYTES)
            };
            let last_fetch_slot = state.active_fetches + 1 >= MAX_ACTIVE_FETCHES;
            let available = own_fetches < MAX_FETCHES_PER_TASK
                && state.active_fetches < MAX_ACTIVE_FETCHES
                && memory_available
                && (!own_started || !startup_waiting)
                && (!last_fetch_slot || !lower_served_peer_active);
            if available {
                let charged_after = own_charged
                    .checked_add(bytes)
                    .ok_or(DownloadError::ArithmeticOverflow)?;
                let task = state
                    .tasks
                    .get_mut(&self.id)
                    .ok_or(DownloadError::Cancelled)?;
                task.fetches += 1;
                task.started = true;
                task.charged_bytes = charged_after;
                state.active_fetches += 1;
                state.in_flight_bytes = bytes_after.expect("availability checked byte total");
                #[cfg(test)]
                {
                    state.peak_active_fetches = state.peak_active_fetches.max(state.active_fetches);
                    state.peak_in_flight_bytes =
                        state.peak_in_flight_bytes.max(state.in_flight_bytes);
                    state.peak_fetches_per_task = state.peak_fetches_per_task.max(own_fetches + 1);
                }
                return Ok(Some(EncodedLease {
                    permit: FetchPermit {
                        task_id: self.id,
                        bytes,
                        active: true,
                    },
                }));
            }
            if !wait {
                return Ok(None);
            }
            if control.is_cancelled() || control.is_paused() {
                return Err(DownloadError::Cancelled);
            }
            let (next, _) = governor
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state = next;
        }
    }
}

impl Drop for TaskPermit {
    fn drop(&mut self) {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        debug_assert_eq!(state.tasks.get(&self.id).map(|task| task.fetches), Some(0));
        state.tasks.remove(&self.id);
        governor.changed.notify_all();
    }
}

/// Capacity attached to one queued, fetching, or fetched-but-not-consumed encoded chunk.
pub(crate) struct EncodedLease {
    permit: FetchPermit,
}

impl EncodedLease {
    /// Releases the network slot while retaining the payload-byte charge for decode/verify/write.
    pub(crate) fn into_decoded(self) -> DecodedLease {
        DecodedLease {
            _permit: self.permit.into_bytes(),
        }
    }
}

/// Capacity owned by a chunk after its encoded payload leaves the network stage.
pub(crate) struct DecodedLease {
    _permit: BytePermit,
}

struct FetchPermit {
    task_id: u64,
    bytes: u64,
    active: bool,
}

impl FetchPermit {
    fn into_bytes(mut self) -> BytePermit {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(task) = state.tasks.get_mut(&self.task_id) {
            task.fetches = task.fetches.saturating_sub(1);
        }
        state.active_fetches = state.active_fetches.saturating_sub(1);
        let bytes = self.bytes;
        self.active = false;
        self.bytes = 0;
        drop(state);
        governor.changed.notify_all();
        BytePermit { bytes }
    }
}

struct BytePermit {
    bytes: u64,
}

#[cfg(test)]
pub(crate) fn snapshot() -> (usize, usize, usize, u64) {
    let state = governor()
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    (
        state
            .tasks
            .values()
            .filter(|task| task.cohort_member)
            .count(),
        state.waiting_tasks.len(),
        state.active_fetches,
        state.in_flight_bytes,
    )
}

impl Drop for FetchPermit {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(task) = state.tasks.get_mut(&self.task_id) {
            task.fetches = task.fetches.saturating_sub(1);
        }
        state.active_fetches = state.active_fetches.saturating_sub(1);
        state.in_flight_bytes = state.in_flight_bytes.saturating_sub(self.bytes);
        governor.changed.notify_all();
    }
}

impl Drop for BytePermit {
    fn drop(&mut self) {
        let governor = governor();
        let mut state = governor
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.in_flight_bytes = state.in_flight_bytes.saturating_sub(self.bytes);
        governor.changed.notify_all();
    }
}
