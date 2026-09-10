//! State Trie Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench state_trie_bench`
//!
//! Measures insert, get, and root hash computation throughput for the state trie.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use qanto_consensus_primitives::hash::{hash_v2, DomainV2, HashV2};
use qanto_consensus_primitives::state::StateTrie;
use std::hint::black_box;

/// Generate a deterministic 32-byte key from an index
fn generate_key(index: u64) -> [u8; 32] {
    let mut key = [0u8; 32];
    key[0..8].copy_from_slice(&index.to_be_bytes());
    key[8..16].copy_from_slice(&(index.wrapping_mul(0x9E3779B97F4A7C15)).to_be_bytes());
    key[16..24].copy_from_slice(&(index.wrapping_mul(0xBF58476D1CE4E5B9)).to_be_bytes());
    key[24..32].copy_from_slice(&(index.wrapping_mul(0x94D049BB133111EB)).to_be_bytes());
    key
}

/// Generate a deterministic value hash from an index
fn generate_value(index: u64) -> HashV2 {
    let mut payload = [0u8; 16];
    payload[0..8].copy_from_slice(&index.to_be_bytes());
    payload[8..16].copy_from_slice(&(index.wrapping_mul(0x9E3779B97F4A7C15)).to_be_bytes());
    hash_v2(DomainV2::StateLeaf, 1234, 2, &payload)
}

/// Benchmark: State trie insert throughput
fn bench_state_trie_insert(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_trie_insert");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("insert_{count}"), |b| {
            b.iter_batched(
                StateTrie::new,
                |mut trie| {
                    for i in 0..count {
                        let key = generate_key(i);
                        let value = generate_value(i);
                        trie.insert(&key, value).expect("insert failed");
                    }
                    black_box(&trie);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: State trie get throughput
fn bench_state_trie_get(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_trie_get");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("get_{count}"), |b| {
            b.iter_batched(
                || {
                    let mut trie = StateTrie::new();
                    for i in 0..count {
                        let key = generate_key(i);
                        let value = generate_value(i);
                        trie.insert(&key, value).expect("insert failed");
                    }
                    trie
                },
                |trie| {
                    for i in 0..count {
                        let key = generate_key(i);
                        let result = trie.get(&key);
                        black_box(result);
                    }
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: State trie root hash computation
fn bench_state_trie_root_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_trie_root_hash");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("root_hash_{count}"), |b| {
            b.iter_batched(
                || {
                    let mut trie = StateTrie::new();
                    for i in 0..count {
                        let key = generate_key(i);
                        let value = generate_value(i);
                        trie.insert(&key, value).expect("insert failed");
                    }
                    trie
                },
                |trie| {
                    let root = trie.root_hash();
                    black_box(root);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: State trie insert + get + root hash combined
fn bench_state_trie_combined(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_trie_combined");
    group.throughput(Throughput::Elements(1));

    group.bench_function("insert_get_root_500", |b| {
        b.iter_batched(
            StateTrie::new,
            |mut trie| {
                // Insert phase
                for i in 0..500 {
                    let key = generate_key(i);
                    let value = generate_value(i);
                    trie.insert(&key, value).expect("insert failed");
                }
                // Get phase
                for i in 0..500 {
                    let key = generate_key(i);
                    black_box(trie.get(&key));
                }
                // Root hash phase
                black_box(trie.root_hash());
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Benchmark: State trie update existing keys
fn bench_state_trie_update(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_trie_update");
    group.throughput(Throughput::Elements(1));

    group.bench_function("update_500", |b| {
        b.iter_batched(
            || {
                let mut trie = StateTrie::new();
                for i in 0..500 {
                    let key = generate_key(i);
                    let value = generate_value(i);
                    trie.insert(&key, value).expect("insert failed");
                }
                trie
            },
            |mut trie| {
                for i in 0..500 {
                    let key = generate_key(i);
                    let new_value = generate_value(i + 10000);
                    trie.insert(&key, new_value).expect("update failed");
                }
                black_box(&trie);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

criterion_group!(
    state_trie_benches,
    bench_state_trie_insert,
    bench_state_trie_get,
    bench_state_trie_root_hash,
    bench_state_trie_combined,
    bench_state_trie_update,
);
criterion_main!(state_trie_benches);
