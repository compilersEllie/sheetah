//! Round-trip benchmarks for the background executors.
//!
//! Run with `cargo bench -p sheetah-model --bench executor`.

use criterion::async_executor::FuturesExecutor;
use criterion::{Criterion, criterion_group, criterion_main};
use sheetah_model::frontend::{ComputePool, SessionWorker};
use tokio::sync::oneshot;

fn executor_round_trips(c: &mut Criterion) {
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
    let pool = ComputePool::new(threads);
    let handle = pool.handle();

    c.bench_function("ComputePool round trip", |b| {
        b.to_async(FuturesExecutor).iter(|| {
            let handle = handle.clone();
            async move {
                let value = handle.run(|| 2 + 2).await.expect("compute job");
                assert_eq!(value, 4);
            }
        });
    });

    let worker = SessionWorker::new();
    c.bench_function("SessionWorker round trip", |b| {
        b.to_async(FuturesExecutor).iter(|| async {
            let (sender, receiver) = oneshot::channel();
            worker
                .spawn(async move {
                    let _ = sender.send(());
                })
                .expect("session job");
            receiver.await.expect("session job finished");
        });
    });
}

criterion_group!(benches, executor_round_trips);
criterion_main!(benches);
