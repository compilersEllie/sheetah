//! Round-trip benchmarks for the background executors.
//!
//! Run with `cargo bench -p sheetah-model --bench executor`.

use sheetah_model::frontend::{ComputePool, SessionWorker};
use tokio::sync::oneshot;

fn main() {
    divan::main();
}

#[divan::bench]
fn compute_pool_round_trip(bencher: divan::Bencher) {
    let runtime = tokio::runtime::Runtime::new().expect("bench runtime");
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get());
    let pool = ComputePool::new(threads);
    let handle = pool.handle();
    bencher.bench(|| {
        runtime.block_on(async {
            let value = handle.run(|| 2 + 2).await.expect("compute job");
            assert_eq!(value, 4);
        });
    });
}

#[divan::bench]
fn session_worker_round_trip(bencher: divan::Bencher) {
    let runtime = tokio::runtime::Runtime::new().expect("bench runtime");
    let worker = SessionWorker::new();
    bencher.bench(|| {
        runtime.block_on(async {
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
