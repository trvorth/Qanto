//! Mempool Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench mempool_bench`
//!
//! Measures insert, remove, and prioritization throughput for the mempool.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use qanto::mempool::{Mempool, OptimizedMempool, PrioritizedTransaction};
use qanto::transaction::Transaction;
use std::hint::black_box;
use std::time::Duration;

/// Create a dummy transaction with a unique ID
fn create_dummy_tx(index: u64) -> Transaction {
    let mut tx = Transaction::new_dummy();
    tx.id = format!("{:064}", index);
    tx.fee = 1000 + (index % 10000) as u128;
    tx
}

/// Benchmark: OptimizedMempool transaction insertion throughput
fn bench_optimized_mempool_insert(c: &mut Criterion) {
    let mut group = c.benchmark_group("optimized_mempool_insert");
    group.throughput(Throughput::Elements(1));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("insert_{count}"), |b| {
            b.iter_batched(
                || {
                    let mempool = OptimizedMempool::new(
                        Duration::from_secs(3600),
                        100 * 1024 * 1024,
                    );
                    let txs: Vec<Transaction> = (0..count).map(create_dummy_tx).collect();
                    (mempool, txs)
                },
                |(mempool, txs)| {
                    for tx in txs {
                        let _ = rt.block_on(mempool.add_transaction(tx));
                    }
                    black_box(&mempool);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: OptimizedMempool transaction retrieval
fn bench_optimized_mempool_get_transactions(c: &mut Criterion) {
    let mut group = c.benchmark_group("optimized_mempool_get_transactions");
    group.throughput(Throughput::Elements(1));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("get_transactions_{count}"), |b| {
            b.iter_batched(
                || {
                    let mempool = OptimizedMempool::new(
                        Duration::from_secs(3600),
                        100 * 1024 * 1024,
                    );
                    for i in 0..count {
                        let tx = create_dummy_tx(i);
                        let _ = rt.block_on(mempool.add_transaction(tx));
                    }
                    mempool
                },
                |mempool| {
                    let txs = mempool.get_transactions();
                    black_box(txs.len());
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: OptimizedMempool size query
fn bench_optimized_mempool_size(c: &mut Criterion) {
    let mut group = c.benchmark_group("optimized_mempool_size");
    group.throughput(Throughput::Elements(1));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    group.bench_function("size_after_1000_inserts", |b| {
        b.iter_batched(
            || {
                let mempool = OptimizedMempool::new(
                    Duration::from_secs(3600),
                    100 * 1024 * 1024,
                );
                for i in 0..1000 {
                    let tx = create_dummy_tx(i);
                    let _ = rt.block_on(mempool.add_transaction(tx));
                }
                mempool
            },
            |mempool| {
                let size = mempool.size();
                black_box(size);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Benchmark: OptimizedMempool backpressure fee threshold calculation
fn bench_mempool_fee_threshold(c: &mut Criterion) {
    let mut group = c.benchmark_group("mempool_fee_threshold");
    group.throughput(Throughput::Elements(1));

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime");

    group.bench_function("dynamic_fee_threshold", |b| {
        b.iter_batched(
            || {
                let mempool = OptimizedMempool::new(
                    Duration::from_secs(3600),
                    100 * 1024 * 1024,
                );
                for i in 0..500 {
                    let tx = create_dummy_tx(i);
                    let _ = rt.block_on(mempool.add_transaction(tx));
                }
                mempool
            },
            |mempool| {
                let threshold = rt.block_on(mempool.calculate_dynamic_fee_threshold());
                black_box(threshold);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Benchmark: PrioritizedTransaction ordering
fn bench_prioritized_tx_ordering(c: &mut Criterion) {
    let mut group = c.benchmark_group("prioritized_tx_ordering");
    group.throughput(Throughput::Elements(1));

    use std::collections::BinaryHeap;

    group.bench_function("heap_push_pop_1000", |b| {
        b.iter_batched(
            BinaryHeap::new,
            |mut heap: BinaryHeap<PrioritizedTransaction>| {
                for i in 0..1000 {
                    let tx = create_dummy_tx(i);
                    let ptx = PrioritizedTransaction {
                        tx,
                        fee_per_byte: 1000 + (i % 1000) as u128,
                        timestamp: 1_700_000_000 + i,
                    };
                    heap.push(ptx);
                }
                black_box(&heap);
                while let Some(ptx) = heap.pop() {
                    black_box(ptx);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Benchmark: Mempool (legacy) creation and basic operations
fn bench_legacy_mempool(c: &mut Criterion) {
    let mut group = c.benchmark_group("legacy_mempool");
    group.throughput(Throughput::Elements(1));

    group.bench_function("new_mempool", |b| {
        b.iter(|| {
            let mempool = Mempool::new(3600, 100 * 1024 * 1024, 10000);
            black_box(mempool);
        });
    });

    group.finish();
}

criterion_group!(
    mempool_benches,
    bench_optimized_mempool_insert,
    bench_optimized_mempool_get_transactions,
    bench_optimized_mempool_size,
    bench_mempool_fee_threshold,
    bench_prioritized_tx_ordering,
    bench_legacy_mempool,
);
criterion_main!(mempool_benches);
