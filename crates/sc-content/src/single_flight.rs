//! Bounded, process-local reuse and single-flight for short-lived preparation results.
//!
//! This seam deliberately stores only values already owned by `sc-content`. It has no persistence or logging,
//! and failures are broadcast to current waiters but are never retained as cache entries.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

struct Flight<V, E> {
    result: Mutex<Option<Result<Arc<V>, E>>>,
    abandoned: AtomicBool,
    ready: Notify,
}

enum State<V, E> {
    Ready { value: Arc<V>, resolved_at: Instant },
    Running(Arc<Flight<V, E>>),
}

struct Entry<K, V, E> {
    key: K,
    state: State<V, E>,
}

struct ProducerGuard<'a, K: Copy + Eq, V, E> {
    owner: &'a BoundedSingleFlight<K, V, E>,
    key: K,
    flight: Arc<Flight<V, E>>,
    completed: bool,
}

impl<K, V, E> Drop for ProducerGuard<'_, K, V, E>
where
    K: Copy + Eq,
{
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        self.flight.abandoned.store(true, Ordering::Release);
        let mut entries = self
            .owner
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.retain(|entry| {
            !(entry.key == self.key
                && matches!(&entry.state, State::Running(found) if Arc::ptr_eq(found, &self.flight)))
        });
        self.flight.ready.notify_waiters();
    }
}

/// A bounded table that shares one producer for a key and briefly reuses successful results.
pub(crate) struct BoundedSingleFlight<K, V, E> {
    window: Duration,
    capacity: usize,
    entries: Mutex<Vec<Entry<K, V, E>>>,
    /// Bounds producers even when every cache slot is occupied by another in-flight key.
    producer_slots: tokio::sync::Semaphore,
}

impl<K, V, E> BoundedSingleFlight<K, V, E>
where
    K: Copy + Eq,
    E: Clone,
{
    pub(crate) fn new(window: Duration, capacity: usize) -> Self {
        Self {
            window,
            capacity,
            entries: Mutex::new(Vec::new()),
            producer_slots: tokio::sync::Semaphore::new(capacity.max(1)),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.entries
            .lock()
            .map(|entries| entries.len())
            .unwrap_or(0)
    }

    pub(crate) fn invalidate(&self, key: K) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|entry| entry.key != key);
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.clear();
        }
    }

    pub(crate) async fn get_or_try_init<F, Fut>(&self, key: K, producer: F) -> Result<Arc<V>, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Arc<V>, E>>,
    {
        enum Action<V, E> {
            Ready(Arc<V>),
            Wait(Arc<Flight<V, E>>),
            Produce(Option<Arc<Flight<V, E>>>),
        }

        let mut producer = Some(producer);
        loop {
            let action = 'choose: {
                let now = Instant::now();
                let mut entries = self
                    .entries
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                entries.retain(|entry| match &entry.state {
                    State::Ready { resolved_at, .. } => {
                        now.duration_since(*resolved_at) < self.window
                    }
                    State::Running(_) => true,
                });
                if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
                    match &entry.state {
                        State::Ready { value, .. } => Action::Ready(Arc::clone(value)),
                        State::Running(flight) => Action::Wait(Arc::clone(flight)),
                    }
                } else if self.capacity == 0 {
                    Action::Produce(None)
                } else {
                    while entries.len() >= self.capacity {
                        let Some(index) = entries
                            .iter()
                            .position(|entry| matches!(entry.state, State::Ready { .. }))
                        else {
                            // Never evict a running producer: when every bounded slot is occupied, this key runs
                            // uncached rather than growing the table or disrupting existing waiters.
                            break 'choose Action::Produce(None);
                        };
                        entries.remove(index);
                    }
                    let flight = Arc::new(Flight {
                        result: Mutex::new(None),
                        abandoned: AtomicBool::new(false),
                        ready: Notify::new(),
                    });
                    entries.push(Entry {
                        key,
                        state: State::Running(Arc::clone(&flight)),
                    });
                    Action::Produce(Some(flight))
                }
            };

            match action {
                Action::Ready(value) => return Ok(value),
                Action::Wait(flight) => loop {
                    let notified = flight.ready.notified();
                    tokio::pin!(notified);
                    // Register before inspecting state so abandonment cannot notify in the gap between the
                    // check and this waiter actually sleeping.
                    notified.as_mut().enable();
                    if let Some(result) = flight
                        .result
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone()
                    {
                        return result;
                    }
                    if flight.abandoned.load(Ordering::Acquire) {
                        break;
                    }
                    notified.await;
                },
                Action::Produce(None) => {
                    let _slot = self
                        .producer_slots
                        .acquire()
                        .await
                        .expect("the preparation producer semaphore is never closed");
                    return producer.take().expect("producer is consumed once")().await;
                }
                Action::Produce(Some(flight)) => {
                    // Install the cancellation guard before waiting for producer admission; otherwise dropping
                    // this future while the semaphore is full would leave a permanent Running entry.
                    let mut guard = ProducerGuard {
                        owner: self,
                        key,
                        flight: Arc::clone(&flight),
                        completed: false,
                    };
                    let _slot = self
                        .producer_slots
                        .acquire()
                        .await
                        .expect("the preparation producer semaphore is never closed");
                    let result = producer.take().expect("producer is consumed once")().await;
                    {
                        let mut slot = flight
                            .result
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        *slot = Some(result.clone());
                    }
                    flight.ready.notify_waiters();
                    let mut entries = self
                        .entries
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if let Some(index) = entries.iter().position(|entry| {
                    entry.key == key
                        && matches!(&entry.state, State::Running(found) if Arc::ptr_eq(found, &flight))
                }) {
                    match &result {
                        Ok(value) if self.window > Duration::ZERO => {
                            entries[index].state = State::Ready {
                                value: Arc::clone(value),
                                resolved_at: Instant::now(),
                            };
                        }
                        _ => {
                            entries.remove(index);
                        }
                    }
                }
                    guard.completed = true;
                    return result;
                }
            }
        }
    }
}
