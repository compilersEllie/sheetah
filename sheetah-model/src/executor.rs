//! Background executors for shell work.
//!
//! Two tools, deliberately separate:
//!
//! - [`ComputePool`]: a bounded thread pool for CPU-heavy work (long queries, inference,
//!   sorting, indexing). Jobs are plain closures; the caller gets the value back through an
//!   async handle.
//! - [`SessionWorker`]: one worker thread with its own current-thread Tokio runtime. Async
//!   session jobs are queued and run strictly one at a time, so storage access stays ordered
//!   while UI callbacks never block.
//!
//! Shells own the UI bridge: they submit work here and receive results over a channel they
//! poll or await on their own executor.

use crate::error::{Result, SheetahError};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;

type ComputeJob = Box<dyn FnOnce() + Send + 'static>;
type AsyncJob = Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + 'static>;

/// A bounded pool of worker threads for CPU-heavy jobs.
pub struct ComputePool {
    sender: UnboundedSender<ComputeJob>,
    _workers: Vec<JoinHandle<()>>,
}

impl ComputePool {
    /// Start `threads` workers (at least one).
    pub fn new(threads: usize) -> Self {
        let threads = threads.max(1);
        let (sender, receiver) = unbounded_channel::<ComputeJob>();
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers = Vec::with_capacity(threads);
        for index in 0..threads {
            let receiver = Arc::clone(&receiver);
            workers.push(
                thread::Builder::new()
                    .name(format!("sheetah-compute-{index}"))
                    .spawn(move || {
                        loop {
                            let job = {
                                let mut queue = receiver.lock().expect("compute queue lock");
                                queue.blocking_recv()
                            };
                            match job {
                                Some(job) => job(),
                                None => break,
                            }
                        }
                    })
                    .expect("spawn compute worker"),
            );
        }
        Self {
            sender,
            _workers: workers,
        }
    }

    /// A cloneable handle callers keep without owning the pool.
    pub fn handle(&self) -> ComputeHandle {
        ComputeHandle {
            sender: self.sender.clone(),
        }
    }
}

/// Handle to the process-wide compute pool. Backends share it instead of spawning a pool per
/// instance.
pub fn shared_compute_handle() -> ComputeHandle {
    static POOL: OnceLock<ComputePool> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
        ComputePool::new(threads)
    })
    .handle()
}

/// Submit CPU-heavy jobs to a [`ComputePool`].
#[derive(Clone)]
pub struct ComputeHandle {
    sender: UnboundedSender<ComputeJob>,
}

impl std::fmt::Debug for ComputeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ComputeHandle")
    }
}

impl ComputeHandle {
    /// Run `job` on the pool and await its value.
    pub async fn run<F, T>(&self, job: F) -> Result<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let (sender, receiver) = oneshot::channel();
        self.sender
            .send(Box::new(move || {
                let _ = sender.send(job());
            }))
            .map_err(|_| SheetahError::InternalError("compute pool is closed".to_string()))?;
        receiver
            .await
            .map_err(|_| SheetahError::InternalError("compute job was cancelled".to_string()))
    }
}

/// A single worker thread that runs async session jobs serially.
pub struct SessionWorker {
    sender: UnboundedSender<AsyncJob>,
    _thread: JoinHandle<()>,
}

impl SessionWorker {
    pub fn new() -> Self {
        let (sender, mut receiver) = unbounded_channel::<AsyncJob>();
        let thread = thread::Builder::new()
            .name("sheetah-session".to_string())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("build session worker runtime");
                while let Some(job) = receiver.blocking_recv() {
                    runtime.block_on(job());
                }
            })
            .expect("spawn session worker");
        Self {
            sender,
            _thread: thread,
        }
    }

    /// Queue `future` on the worker. Jobs run in submission order.
    pub fn spawn<F>(&self, future: F) -> Result<()>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.sender
            .send(Box::new(move || Box::pin(future)))
            .map_err(|_| SheetahError::InternalError("session worker is closed".to_string()))
    }
}

impl Default for SessionWorker {
    fn default() -> Self {
        Self::new()
    }
}
