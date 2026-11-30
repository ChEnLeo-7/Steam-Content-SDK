use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

// Shared CDN activity budget is 48; stream admission and decoded-memory reservations remain separate.
const WORKER_COUNT: usize = sc_transport::MAX_PROCESS_ACTIVE_FETCHES;

type Task = Box<dyn FnOnce() + Send + 'static>;

struct Job {
    generation: u64,
    run: Task,
    cancel: Task,
}

#[derive(Default)]
struct Queue {
    streams: HashMap<u64, VecDeque<Job>>,
    ready: VecDeque<u64>,
    minimum_generation: HashMap<u64, u64>,
    closed: HashSet<u64>,
}

struct Executor {
    queue: Mutex<Queue>,
    available: Condvar,
}

impl Executor {
    fn global() -> &'static Arc<Self> {
        static EXECUTOR: OnceLock<Arc<Executor>> = OnceLock::new();
        EXECUTOR.get_or_init(|| {
            let executor = Arc::new(Self {
                queue: Mutex::new(Queue::default()),
                available: Condvar::new(),
            });
            for index in 0..WORKER_COUNT {
                let worker = Arc::clone(&executor);
                std::thread::Builder::new()
                    .name(format!("sc-stream-spec-{index}"))
                    .spawn(move || worker.worker_loop())
                    .expect("failed to start the range-stream speculative executor");
            }
            executor
        })
    }

    fn worker_loop(&self) {
        loop {
            let job = {
                let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
                loop {
                    if let Some(stream_id) = queue.ready.pop_front() {
                        let (job, has_more) = {
                            let jobs = queue
                                .streams
                                .get_mut(&stream_id)
                                .expect("ready stream must have a queue");
                            let job = jobs.pop_front().expect("ready stream must have a job");
                            (job, !jobs.is_empty())
                        };
                        if has_more {
                            queue.ready.push_back(stream_id);
                        } else {
                            queue.streams.remove(&stream_id);
                        }
                        break job;
                    }
                    queue = self
                        .available
                        .wait(queue)
                        .unwrap_or_else(|error| error.into_inner());
                }
            };
            let Job { run, cancel, .. } = job;
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err() {
                cancel();
            }
        }
    }

    fn submit(&self, stream_id: u64, job: Job) {
        let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
        if queue.closed.contains(&stream_id)
            || queue
                .minimum_generation
                .get(&stream_id)
                .is_some_and(|minimum| job.generation < *minimum)
        {
            drop(queue);
            (job.cancel)();
            return;
        }
        let jobs = queue.streams.entry(stream_id).or_default();
        let was_empty = jobs.is_empty();
        jobs.push_back(job);
        if was_empty {
            queue.ready.push_back(stream_id);
        }
        self.available.notify_one();
    }

    fn cancel_before_generation(&self, stream_id: u64, generation: u64) {
        let cancelled = {
            let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
            queue
                .minimum_generation
                .entry(stream_id)
                .and_modify(|minimum| *minimum = (*minimum).max(generation))
                .or_insert(generation);
            let mut cancelled = VecDeque::new();
            if let Some(jobs) = queue.streams.get_mut(&stream_id) {
                let mut retained = VecDeque::new();
                while let Some(job) = jobs.pop_front() {
                    if job.generation < generation {
                        cancelled.push_back(job);
                    } else {
                        retained.push_back(job);
                    }
                }
                *jobs = retained;
                if jobs.is_empty() {
                    queue.streams.remove(&stream_id);
                    queue.ready.retain(|queued| *queued != stream_id);
                }
            }
            cancelled
        };
        for job in cancelled {
            (job.cancel)();
        }
    }

    fn close_stream(&self, stream_id: u64) {
        let cancelled = {
            let mut queue = self.queue.lock().unwrap_or_else(|error| error.into_inner());
            queue.closed.insert(stream_id);
            queue.ready.retain(|queued| *queued != stream_id);
            queue.streams.remove(&stream_id).unwrap_or_default()
        };
        for job in cancelled {
            (job.cancel)();
        }
    }
}

pub(crate) fn submit(stream_id: u64, generation: u64, run: Task, cancel: Task) {
    Executor::global().submit(
        stream_id,
        Job {
            generation,
            run,
            cancel,
        },
    );
}

pub(crate) fn cancel_before_generation(stream_id: u64, generation: u64) {
    Executor::global().cancel_before_generation(stream_id, generation);
}

pub(crate) fn close_stream(stream_id: u64) {
    Executor::global().close_stream(stream_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn job(generation: u64, ran: Arc<AtomicUsize>, cancelled: Arc<AtomicUsize>) -> Job {
        Job {
            generation,
            run: Box::new(move || {
                ran.fetch_add(1, Ordering::SeqCst);
            }),
            cancel: Box::new(move || {
                cancelled.fetch_add(1, Ordering::SeqCst);
            }),
        }
    }

    #[test]
    fn close_tombstone_rejects_late_submission() {
        let executor = Executor {
            queue: Mutex::new(Queue::default()),
            available: Condvar::new(),
        };
        let ran = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));
        executor.close_stream(7);
        executor.submit(7, job(0, Arc::clone(&ran), Arc::clone(&cancelled)));
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(executor.queue.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn generation_tombstone_rejects_a_late_old_submission() {
        let executor = Executor {
            queue: Mutex::new(Queue::default()),
            available: Condvar::new(),
        };
        let ran = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));
        executor.cancel_before_generation(9, 2);
        executor.submit(9, job(1, Arc::clone(&ran), Arc::clone(&cancelled)));
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(executor.queue.lock().unwrap().streams.is_empty());
    }

    #[test]
    fn generation_cancellation_removes_only_stale_jobs() {
        let executor = Executor {
            queue: Mutex::new(Queue::default()),
            available: Condvar::new(),
        };
        let ran = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicUsize::new(0));
        {
            let mut queue = executor.queue.lock().unwrap();
            queue.streams.insert(
                9,
                VecDeque::from([
                    job(0, Arc::clone(&ran), Arc::clone(&cancelled)),
                    job(1, Arc::clone(&ran), Arc::clone(&cancelled)),
                ]),
            );
            queue.ready.push_back(9);
        }
        executor.cancel_before_generation(9, 1);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        let queue = executor.queue.lock().unwrap();
        assert_eq!(queue.streams[&9].len(), 1);
        assert_eq!(queue.streams[&9][0].generation, 1);
    }
}
