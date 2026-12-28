//! Reusable executor threads for script-node invocations.
//!
//! Invocations are leaf worker RPCs, so a process-wide fixed-size pool avoids
//! spawning and joining an OS thread for every node execution while keeping
//! concurrent fork branches running in parallel.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;

type Job = Box<dyn FnOnce() + Send + 'static>;

pub(crate) fn default_worker_count() -> usize {
    std::env::var("SABER_THREADS")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|value| *value > 0)
        .or_else(|| {
            std::thread::available_parallelism()
                .ok()
                .map(|value| value.get())
        })
        .unwrap_or(4)
}

struct TaskPool {
    queue: Mutex<VecDeque<Job>>,
    available: Condvar,
}

impl TaskPool {
    fn new() -> Self {
        Self {
            queue: Mutex::new(VecDeque::new()),
            available: Condvar::new(),
        }
    }

    fn worker_loop(&self) {
        loop {
            let job = {
                let mut queue = self
                    .queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                loop {
                    if let Some(job) = queue.pop_front() {
                        break job;
                    }
                    queue = self
                        .available
                        .wait(queue)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            };
            job();
        }
    }

    fn submit(&self, job: Job) {
        let mut queue = self
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.push_back(job);
        self.available.notify_one();
    }
}

static TASK_POOL: OnceLock<Arc<TaskPool>> = OnceLock::new();

fn pool() -> &'static Arc<TaskPool> {
    TASK_POOL.get_or_init(|| {
        let pool = Arc::new(TaskPool::new());
        for index in 0..default_worker_count() {
            let worker = pool.clone();
            thread::Builder::new()
                .name(format!("saber-invocation-{index}"))
                .spawn(move || worker.worker_loop())
                .expect("failed to spawn invocation thread");
        }
        pool
    })
}

pub(crate) fn spawn_invocation(job: impl FnOnce() + Send + 'static) {
    pool().submit(Box::new(job));
}
