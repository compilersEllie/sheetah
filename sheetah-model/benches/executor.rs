//! Dependency-free baseline benchmarks for the background executors.
//!
//! Run with `cargo bench -p sheetah-model --bench executor`. Numbers are a
//! rough baseline, not a statistical benchmark: use them to spot regressions
//! in round-trip overhead.

use sheetah_model::frontend::{ComputePool, SessionWorker};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

fn report(name: &str, elapsed: Duration, iterations: u32) {
    println!(
        "{name:<36} {:>10.0} ns/iter",
        elapsed.as_nanos() as f64 / f64::from(iterations)
    );
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().expect("bench runtime");
    runtime.block_on(async {
        let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
        let pool = ComputePool::new(threads);
        let handle = pool.handle();
        let _ = handle.run(|| 2 + 2).await.expect("warm up");

        let iterations = 1_000;
        let start = Instant::now();
        for _ in 0..iterations {
            let value = handle.run(|| 2 + 2).await.expect("compute job");
            assert_eq!(value, 4);
        }
        report("ComputePool round trip", start.elapsed(), iterations);

        let worker = SessionWorker::new();
        let start = Instant::now();
        for _ in 0..iterations {
            let (sender, receiver) = oneshot::channel();
            worker
                .spawn(async move {
                    let _ = sender.send(());
                })
                .expect("session job");
            receiver.await.expect("session job finished");
        }
        report("SessionWorker round trip", start.elapsed(), iterations);
    });
}
