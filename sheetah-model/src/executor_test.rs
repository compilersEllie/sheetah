//! Tests for the background executors.

use crate::executor::{ComputePool, SessionWorker};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use tokio::sync::oneshot;

#[tokio::test]
async fn compute_pool_runs_jobs_on_a_worker_thread() {
    let pool = ComputePool::new(2);
    let caller = thread::current().id();
    let worker = pool
        .handle()
        .run(|| thread::current().id())
        .await
        .expect("compute job");
    assert_ne!(caller, worker, "the job must not run on the caller thread");
}

#[tokio::test]
async fn compute_pool_returns_job_values() {
    let pool = ComputePool::new(1);
    let value = pool.handle().run(|| 6 * 7).await.expect("compute job");
    assert_eq!(value, 42);
}

#[tokio::test]
async fn compute_pool_runs_jobs_in_parallel() {
    // Two jobs rendezvous on a barrier: they can only both pass when two workers run them.
    let pool = ComputePool::new(2);
    let barrier = Arc::new(Barrier::new(2));
    let handle = pool.handle();
    let first = {
        let barrier = Arc::clone(&barrier);
        handle.run(move || barrier.wait())
    };
    let second = {
        let barrier = Arc::clone(&barrier);
        handle.run(move || barrier.wait())
    };
    let (first, second) = tokio::join!(first, second);
    first.expect("first compute job");
    second.expect("second compute job");
}

#[tokio::test]
async fn session_worker_runs_jobs_serially_in_submission_order() {
    let worker = SessionWorker::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut done = Vec::new();
    for index in 0..5u32 {
        let log = Arc::clone(&log);
        let (sender, receiver) = oneshot::channel();
        worker
            .spawn(async move {
                tokio::task::yield_now().await;
                log.lock().expect("log").push(index);
                let _ = sender.send(());
            })
            .expect("spawn session job");
        done.push(receiver);
    }
    for receiver in done {
        receiver.await.expect("session job finished");
    }
    assert_eq!(*log.lock().expect("log"), vec![0, 1, 2, 3, 4]);
}
