//! Comprehensive Performance Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench comprehensive_bench`
//!
//! Measures throughput of all critical hot paths including:
//! - Transaction validation (single and batch)
//! - Block validation (empty, small, large)
//! - State operations (get, put, delete, root computation)
//! - Merkle tree operations (proof generation and verification)
//! - Signature verification (single, batch with different sizes)
//! - Hash operations (small, medium, large inputs)
//! - Fee calculation with various transaction sizes
//! - Emission schedule computation at different epochs
//! - Canonical record serialization/deserialization
//! - Address generation from public keys

use std::{hint::black_box, time::Duration};

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
// Re-export the types we need from the qanto library crate
use qanto::post_quantum_crypto::{generate_pq_keypair, pq_verify};
use qanto::{signature_verification::verify_signatures_batch, transaction::Transaction};
use qanto_consensus_primitives::{
    hash::{hash_v2, DomainV2, HashV2},
    merkle::{merkle_root, merkle_root_and_proof, verify_merkle_proof},
    record::CanonicalRecord,
    state::StateTrie,
};
use qanto_core::{
    protocol_identity::account_address_v2,
    qanto_native_crypto::{QantoPQPublicKey, QantoPQSignature},
};

// ═══════════════════════════════════════════════════════════════════════════════
// 1. Transaction Validation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Generate a signed transaction for benchmarking.
fn generate_signed_tx(seed_byte: u8) -> Transaction {
    let (_pk, sk) = generate_pq_keypair(Some([seed_byte; 32])).expect("keypair generation failed");
    Transaction::new_dummy_signed(&sk, &sk.public_key()).expect("signed tx creation failed")
}

/// Benchmark: Single transaction validation via batch path.
fn bench_tx_validation_single(c: &mut Criterion) {
    let mut group = c.benchmark_group("tx_validation_single");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(200);
    group.throughput(Throughput::Elements(1));

    let tx = generate_signed_tx(42);

    group.bench_function("single_tx_verify", |b| {
        b.iter(|| {
            let results = verify_signatures_batch(std::slice::from_ref(&tx));
            black_box(results);
        });
    });

    group.finish();
}

/// Benchmark: Batch transaction validation at different batch sizes.
fn bench_tx_validation_batch(c: &mut Criterion) {
    let mut group = c.benchmark_group("tx_validation_batch");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);

    for &size in &[10, 50, 100, 500, 1000] {
        let txs: Vec<Transaction> = (0..size)
            .map(|i| generate_signed_tx((i % 256) as u8))
            .collect();
        group.throughput(Throughput::Elements(size as u64));

        group.bench_function(format!("batch_{size}"), |b| {
            b.iter(|| {
                let results = verify_signatures_batch(&txs);
                assert!(results.iter().all(|&r| r), "all txs should be valid");
                black_box(results);
            });
        });
    }

    group.finish();
}

/// Benchmark: Transaction creation + validation pipeline.
fn bench_tx_create_and_validate(c: &mut Criterion) {
    let mut group = c.benchmark_group("tx_create_and_validate");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(20);

    group.bench_function("create_and_validate_100", |b| {
        b.iter(|| {
            let txs: Vec<Transaction> = (0..100)
                .map(|i| generate_signed_tx((i % 256) as u8))
                .collect();
            let results = verify_signatures_batch(&txs);
            black_box(results);
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 2. Block Validation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Block header hash computation (simulates validation path).
fn bench_block_validation(c: &mut Criterion) {
    let mut group = c.benchmark_group("block_validation");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(500);

    // Empty block
    group.bench_function("empty_block_hash", |b| {
        b.iter(|| {
            let mut header = Vec::with_capacity(512);
            // Simulate header fields that would be hashed during validation
            let timestamp = 1_700_000_000u64;
            let chain_id = 1234u32;
            let height = 100u64;
            let difficulty = 100_000u64;
            let merkle_root = [0u8; 32];
            let validator = [0u8; 32];
            let miner = [0u8; 32];

            header.extend_from_slice(&timestamp.to_be_bytes());
            header.extend_from_slice(&chain_id.to_be_bytes());
            header.extend_from_slice(&height.to_be_bytes());
            header.extend_from_slice(&difficulty.to_be_bytes());
            header.extend_from_slice(&merkle_root);
            header.extend_from_slice(&validator);
            header.extend_from_slice(&miner);

            let hash = blake3::hash(&header);
            let mut out = [0u8; 32];
            out.copy_from_slice(hash.as_bytes());
            black_box(out);
        });
    });

    // Small block (simulated with fewer fields)
    group.bench_function("small_block_validation", |b| {
        b.iter(|| {
            let mut header = Vec::with_capacity(512);
            header.extend_from_slice(&1_700_000_000u64.to_be_bytes());
            header.extend_from_slice(&1234u32.to_be_bytes());
            header.extend_from_slice(&1000u64.to_be_bytes());
            header.extend_from_slice(&50_000u64.to_be_bytes());
            let merkle_root = blake3::hash(&[0xABu8; 256]);
            header.extend_from_slice(merkle_root.as_bytes());
            header.extend_from_slice(&[1u8; 32]);
            header.extend_from_slice(&[2u8; 32]);
            for _ in 0..10 {
                header.extend_from_slice(blake3::hash(&[0xCDu8; 32]).as_bytes());
            }

            let hash = blake3::hash(&header);
            let mut out = [0u8; 32];
            out.copy_from_slice(hash.as_bytes());
            black_box(out);
        });
    });

    // Large block (simulated with more parent references)
    group.bench_function("large_block_validation", |b| {
        b.iter(|| {
            let mut header = Vec::with_capacity(2048);
            header.extend_from_slice(&1_700_000_000u64.to_be_bytes());
            header.extend_from_slice(&1234u32.to_be_bytes());
            header.extend_from_slice(&1_000_000u64.to_be_bytes());
            header.extend_from_slice(&200_000u64.to_be_bytes());
            let merkle_root = blake3::hash(&[0xEFu8; 1024]);
            header.extend_from_slice(merkle_root.as_bytes());
            header.extend_from_slice(&[3u8; 32]);
            header.extend_from_slice(&[4u8; 32]);
            // Simulate many parent references
            for _ in 0..100 {
                header.extend_from_slice(blake3::hash(&[0x11u8; 32]).as_bytes());
            }

            let hash = blake3::hash(&header);
            let mut out = [0u8; 32];
            out.copy_from_slice(hash.as_bytes());
            black_box(out);
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 3. State Operations Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Generate a deterministic 32-byte key from an index.
fn gen_key(index: u64) -> [u8; 32] {
    let mut key = [0u8; 32];
    key[0..8].copy_from_slice(&index.to_be_bytes());
    key[8..16].copy_from_slice(&(index.wrapping_mul(0x9E3779B97F4A7C15)).to_be_bytes());
    key[16..24].copy_from_slice(&(index.wrapping_mul(0xBF58476D1CE4E5B9)).to_be_bytes());
    key[24..32].copy_from_slice(&(index.wrapping_mul(0x94D049BB133111EB)).to_be_bytes());
    key
}

/// Generate a deterministic value hash from an index.
fn gen_value(index: u64) -> HashV2 {
    let mut payload = [0u8; 16];
    payload[0..8].copy_from_slice(&index.to_be_bytes());
    payload[8..16].copy_from_slice(&(index.wrapping_mul(0x9E3779B97F4A7C15)).to_be_bytes());
    hash_v2(DomainV2::StateLeaf, 1234, 2, &payload)
}

/// Benchmark: State put throughput.
fn bench_state_put(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_put");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("put_{count}"), |b| {
            b.iter_batched(
                StateTrie::new,
                |mut trie| {
                    for i in 0..count {
                        let key = gen_key(i);
                        let value = gen_value(i);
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

/// Benchmark: State get throughput.
fn bench_state_get(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_get");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("get_{count}"), |b| {
            b.iter_batched(
                || {
                    let mut trie = StateTrie::new();
                    for i in 0..count {
                        let key = gen_key(i);
                        let value = gen_value(i);
                        trie.insert(&key, value).expect("insert failed");
                    }
                    trie
                },
                |trie| {
                    for i in 0..count {
                        let key = gen_key(i);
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

/// Benchmark: State delete (clear) throughput.
fn bench_state_delete(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_delete");
    group.throughput(Throughput::Elements(1));

    group.bench_function("clear_1000", |b| {
        b.iter_batched(
            || {
                let mut trie = StateTrie::new();
                for i in 0..1000 {
                    let key = gen_key(i);
                    let value = gen_value(i);
                    trie.insert(&key, value).expect("insert failed");
                }
                trie
            },
            |mut trie| {
                trie.clear();
                black_box(&trie);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Benchmark: State root hash computation.
fn bench_state_root(c: &mut Criterion) {
    let mut group = c.benchmark_group("state_root");
    group.throughput(Throughput::Elements(1));

    for &count in &[100, 500, 1000] {
        group.bench_function(format!("root_{count}"), |b| {
            b.iter_batched(
                || {
                    let mut trie = StateTrie::new();
                    for i in 0..count {
                        let key = gen_key(i);
                        let value = gen_value(i);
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

// ═══════════════════════════════════════════════════════════════════════════════
// 4. Merkle Tree Operation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Generate a deterministic leaf hash from an index.
fn gen_leaf(index: u64) -> HashV2 {
    let mut payload = [0u8; 32];
    payload[0..8].copy_from_slice(&index.to_be_bytes());
    payload[8..16].copy_from_slice(&(index.wrapping_mul(0x9E3779B97F4A7C15)).to_be_bytes());
    hash_v2(DomainV2::TxMerkleLeaf, 1234, 2, &payload)
}

/// Benchmark: Merkle root computation.
fn bench_merkle_root(c: &mut Criterion) {
    let mut group = c.benchmark_group("merkle_root");

    for &size in &[10, 100, 500, 1000, 5000] {
        let leaves: Vec<HashV2> = (0..size).map(gen_leaf).collect();
        group.throughput(Throughput::Elements(size));

        group.bench_function(format!("root_{size}_leaves"), |b| {
            b.iter_batched(
                || leaves.clone(),
                |leaves| {
                    let root = merkle_root(black_box(&leaves)).expect("merkle root failed");
                    black_box(root);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: Merkle proof generation.
fn bench_merkle_proof_gen(c: &mut Criterion) {
    let mut group = c.benchmark_group("merkle_proof_gen");

    for &size in &[10, 100, 1000, 5000] {
        let leaves: Vec<HashV2> = (0..size).map(gen_leaf).collect();
        let target_index: usize = (size as usize) / 2;
        group.throughput(Throughput::Elements(1));

        group.bench_function(format!("proof_gen_{size}"), |b| {
            b.iter_batched(
                || leaves.clone(),
                |leaves| {
                    let (root, proof) = merkle_root_and_proof(black_box(&leaves), target_index)
                        .expect("proof generation failed");
                    black_box((root, proof));
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Benchmark: Merkle proof verification.
fn bench_merkle_proof_verify(c: &mut Criterion) {
    let mut group = c.benchmark_group("merkle_proof_verify");

    for &size in &[10, 100, 1000, 5000] {
        let leaves: Vec<HashV2> = (0..size).map(gen_leaf).collect();
        let target_index: usize = (size as usize) / 2;
        let (root, proof) =
            merkle_root_and_proof(&leaves, target_index).expect("proof generation failed");
        let leaf = leaves[target_index];
        group.throughput(Throughput::Elements(1));

        group.bench_function(format!("proof_verify_{size}"), |b| {
            b.iter(|| {
                let result = verify_merkle_proof(
                    black_box(&leaf),
                    target_index,
                    black_box(&proof),
                    black_box(&root),
                )
                .expect("proof verification failed");
                assert!(result, "proof should be valid");
                black_box(result);
            });
        });
    }

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 5. Signature Verification Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Single PQ signature verification.
fn bench_signature_verify_single(c: &mut Criterion) {
    let mut group = c.benchmark_group("signature_verify_single");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(500);
    group.throughput(Throughput::Elements(1));

    let (_pk, sk) = generate_pq_keypair(Some([42u8; 32])).expect("keypair");
    let message = b"benchmark signature verification message";
    let sig = sk.sign(message).expect("signing failed");
    let pk_bytes = sk.public_key().as_bytes().to_vec();
    let sig_bytes = sig.as_bytes().to_vec();

    group.bench_function("verify_single_pq", |b| {
        b.iter(|| {
            let pk = QantoPQPublicKey::from_bytes(&pk_bytes).expect("pk parse");
            let sig = QantoPQSignature::from_bytes(&sig_bytes).expect("sig parse");
            let result = pq_verify(&pk, message, &sig).expect("verify failed");
            assert!(result, "valid signature should pass");
            black_box(result);
        });
    });

    group.finish();
}

/// Benchmark: Batch PQ signature verification at different sizes.
fn bench_signature_verify_batch(c: &mut Criterion) {
    let mut group = c.benchmark_group("signature_verify_batch");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);

    for &size in &[10, 50, 100, 500] {
        let txs: Vec<Transaction> = (0..size)
            .map(|i| generate_signed_tx((i % 256) as u8))
            .collect();
        group.throughput(Throughput::Elements(size as u64));

        group.bench_function(format!("batch_verify_{size}"), |b| {
            b.iter(|| {
                let results = verify_signatures_batch(&txs);
                black_box(results);
            });
        });
    }

    group.finish();
}

/// Benchmark: Batch signature verification with cache (cached vs uncached).
fn bench_signature_cached(c: &mut Criterion) {
    let mut group = c.benchmark_group("signature_cached");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(100);

    let txs = (0..100)
        .map(|i| generate_signed_tx((i % 256) as u8))
        .collect::<Vec<_>>();

    // Warm up cache
    let _ = verify_signatures_batch(&txs);

    group.bench_function("cached_repeat_run", |b| {
        b.iter(|| {
            let results = verify_signatures_batch(&txs);
            black_box(results);
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 6. Hash Operation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Hash operations with varying input sizes.
fn bench_hash_operations(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_operations");

    // Small input (32 bytes)
    group.throughput(Throughput::Bytes(32));
    group.bench_function("hash_v2_small_32b", |b| {
        let payload = [0xABu8; 32];
        b.iter(|| {
            let hash = hash_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
            black_box(hash);
        });
    });

    // Medium input (256 bytes)
    group.throughput(Throughput::Bytes(256));
    group.bench_function("hash_v2_medium_256b", |b| {
        let payload = [0xCDu8; 256];
        b.iter(|| {
            let hash = hash_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
            black_box(hash);
        });
    });

    // Large input (4096 bytes)
    group.throughput(Throughput::Bytes(4096));
    group.bench_function("hash_v2_large_4kb", |b| {
        let payload = [0xEFu8; 4096];
        b.iter(|| {
            let hash = hash_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
            black_box(hash);
        });
    });

    // Extra-large input (65536 bytes)
    group.throughput(Throughput::Bytes(65536));
    group.bench_function("hash_v2_xlarge_64kb", |b| {
        let payload = [0x11u8; 65536];
        b.iter(|| {
            let hash = hash_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
            black_box(hash);
        });
    });

    group.finish();
}

/// Benchmark: Hash operations across different domains.
fn bench_hash_domains(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_domains");
    group.throughput(Throughput::Bytes(64));

    let payload = [0x5Au8; 64];

    let domains = [
        (DomainV2::TxBody, "TxBody"),
        (DomainV2::TxSigning, "TxSigning"),
        (DomainV2::BlockCore, "BlockCore"),
        (DomainV2::PowWork, "PowWork"),
        (DomainV2::BlockSigning, "BlockSigning"),
        (DomainV2::StateKey, "StateKey"),
        (DomainV2::StateLeaf, "StateLeaf"),
        (DomainV2::StateRoot, "StateRoot"),
        (DomainV2::ValidatorSet, "ValidatorSet"),
        (DomainV2::FinalityVote, "FinalityVote"),
    ];

    for (domain, name) in domains {
        group.bench_function(format!("hash_{name}"), |b| {
            b.iter(|| {
                let hash = hash_v2(domain, 1234, 2, black_box(&payload));
                black_box(hash);
            });
        });
    }

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 7. Fee Calculation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Fee calculation for various transaction sizes.
fn bench_fee_calculation(c: &mut Criterion) {
    let mut group = c.benchmark_group("fee_calculation");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(1000);

    // Fixed-point fee calculation (used in transaction.rs)
    group.bench_function("fee_tier1_small_tx", |b| {
        b.iter(|| {
            // Tier 1: 0% fee for amounts under 1M QAN
            let amount = 500_000_000_000_000u128; // 500,000 QAN in base units
            let rate = 0u128; // 0% fee
            let fee = amount
                .checked_mul(rate)
                .and_then(|r| r.checked_div(1_000_000_000))
                .unwrap_or(0);
            black_box(fee);
        });
    });

    group.bench_function("fee_tier2_medium_tx", |b| {
        b.iter(|| {
            // Tier 2: 1% fee
            let amount = 5_000_000_000_000_000u128; // 5,000,000 QAN
            let rate = 10_000_000u128; // 1% in fixed-point
            let fee = amount
                .checked_mul(rate)
                .and_then(|r| r.checked_div(1_000_000_000))
                .unwrap_or(0);
            black_box(fee);
        });
    });

    group.bench_function("fee_tier3_large_tx", |b| {
        b.iter(|| {
            // Tier 3: 2% fee
            let amount = 50_000_000_000_000_000u128; // 50,000,000 QAN
            let rate = 20_000_000u128; // 2% in fixed-point
            let fee = amount
                .checked_mul(rate)
                .and_then(|r| r.checked_div(1_000_000_000))
                .unwrap_or(0);
            black_box(fee);
        });
    });

    group.bench_function("fee_tier4_xlarge_tx", |b| {
        b.iter(|| {
            // Tier 4: 3% fee
            let amount = 150_000_000_000_000_000u128; // 150,000,000 QAN
            let rate = 30_000_000u128; // 3% in fixed-point
            let fee = amount
                .checked_mul(rate)
                .and_then(|r| r.checked_div(1_000_000_000))
                .unwrap_or(0);
            black_box(fee);
        });
    });

    group.finish();
}

/// Benchmark: Congestion multiplier calculation (fixed-point arithmetic).
fn bench_congestion_multiplier(c: &mut Criterion) {
    let mut group = c.benchmark_group("congestion_multiplier");
    group.throughput(Throughput::Elements(1));

    group.bench_function("low_utilization", |b| {
        b.iter(|| {
            let current_tps = 1_000_000u64;
            let target_tps = 10_000_000u64;
            let threshold_normal = (target_tps as u128) * 700_000_000 / 1_000_000_000;

            let multiplier = if (current_tps as u128) <= threshold_normal {
                1_000_000_000u128 // 1.0
            } else {
                let ramp_range = target_tps as u128 - threshold_normal;
                // `checked_div` keeps the zero-divisor guard: a zero range
                // yields zero utilization and thus the 1.0 multiplier, as before.
                let utilization = ((current_tps as u128 - threshold_normal) * 1_000_000_000)
                    .checked_div(ramp_range)
                    .unwrap_or(0);
                let adjustment = utilization * 500_000_000 / 1_000_000_000;
                1_000_000_000 + adjustment
            };
            black_box(multiplier);
        });
    });

    group.bench_function("high_utilization", |b| {
        b.iter(|| {
            let current_tps = 9_000_000u64;
            let target_tps = 10_000_000u64;
            let threshold_normal = (target_tps as u128) * 700_000_000 / 1_000_000_000;

            let multiplier = if (current_tps as u128) <= threshold_normal {
                1_000_000_000u128
            } else {
                let ramp_range = target_tps as u128 - threshold_normal;
                // `checked_div` keeps the zero-divisor guard: a zero range
                // yields zero utilization and thus the 1.0 multiplier, as before.
                let utilization = ((current_tps as u128 - threshold_normal) * 1_000_000_000)
                    .checked_div(ramp_range)
                    .unwrap_or(0);
                let adjustment = utilization * 500_000_000 / 1_000_000_000;
                1_000_000_000 + adjustment
            };
            black_box(multiplier);
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 8. Emission Schedule Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Emission schedule computation at different epochs.
fn bench_emission_schedule(c: &mut Criterion) {
    let mut group = c.benchmark_group("emission_schedule");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);

    // Use qanto's emission module constants
    const TOTAL_SUPPLY: u128 = 21_000_000_000_000_000_000; // 21B in base units
    const INITIAL_REWARD: u128 = 50_000_000_000; // 50 QAN
    const HALVING_PERIOD: u64 = 8_400_000;
    const HALVING_FACTOR: u128 = 999_000_000; // 0.999

    group.bench_function("epoch_0_genesis", |b| {
        b.iter_batched(
            || {
                let cumulative = 0u128;
                let blocks_remaining = 1u64;
                let reward = INITIAL_REWARD;
                (cumulative, blocks_remaining, reward)
            },
            |(cumulative, blocks_remaining, reward)| {
                let mut cumulative = cumulative;
                let mut blocks_remaining = blocks_remaining;
                let mut reward = reward;
                let halving_period = HALVING_PERIOD;

                while blocks_remaining > 0 && reward > 0 && cumulative < TOTAL_SUPPLY {
                    let blocks_this_period = blocks_remaining.min(halving_period);
                    let scheduled = reward * blocks_this_period as u128;
                    let remaining = TOTAL_SUPPLY - cumulative;
                    let minted = scheduled.min(remaining);
                    cumulative += minted;
                    blocks_remaining -= blocks_this_period;

                    if blocks_remaining > 0 && cumulative < TOTAL_SUPPLY {
                        reward = reward * HALVING_FACTOR / 1_000_000_000;
                    }
                }
                black_box(cumulative);
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("epoch_1_first_halving", |b| {
        b.iter_batched(
            || {
                let cumulative = 0u128;
                let blocks_remaining = HALVING_PERIOD;
                let reward = INITIAL_REWARD;
                (cumulative, blocks_remaining, reward)
            },
            |(mut cumulative, mut blocks_remaining, mut reward)| {
                let halving_period = HALVING_PERIOD;

                while blocks_remaining > 0 && reward > 0 && cumulative < TOTAL_SUPPLY {
                    let blocks_this_period = blocks_remaining.min(halving_period);
                    let scheduled = reward * blocks_remaining as u128;
                    let remaining = TOTAL_SUPPLY - cumulative;
                    let minted = scheduled.min(remaining);
                    cumulative += minted;
                    blocks_remaining -= blocks_this_period;

                    if blocks_remaining > 0 && cumulative < TOTAL_SUPPLY {
                        reward = reward * HALVING_FACTOR / 1_000_000_000;
                    }
                }
                black_box(cumulative);
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("epoch_5_multiple_halvings", |b| {
        b.iter_batched(
            || {
                let cumulative = 0u128;
                let blocks_remaining = HALVING_PERIOD * 5;
                let reward = INITIAL_REWARD;
                (cumulative, blocks_remaining, reward)
            },
            |(mut cumulative, mut blocks_remaining, mut reward)| {
                let halving_period = HALVING_PERIOD;

                while blocks_remaining > 0 && reward > 0 && cumulative < TOTAL_SUPPLY {
                    let blocks_this_period = blocks_remaining.min(halving_period);
                    let scheduled = reward * blocks_remaining as u128;
                    let remaining = TOTAL_SUPPLY - cumulative;
                    let minted = scheduled.min(remaining);
                    cumulative += minted;
                    blocks_remaining -= blocks_this_period;

                    if blocks_remaining > 0 && cumulative < TOTAL_SUPPLY {
                        reward = reward * HALVING_FACTOR / 1_000_000_000;
                    }
                }
                black_box(cumulative);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 9. Canonical Record Serialization/Deserialization Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Canonical record serialization.
fn bench_record_serialization(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_serialization");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(1000);

    // Build a typical transaction body record
    group.bench_function("serialize_tx_body", |b| {
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record.push_u8(1, 1).unwrap(); // kind: Transfer
            record.push_u64(2, 42).unwrap(); // nonce
            record.push_u128(3, 100_000).unwrap(); // gas_limit
            record.push_u128(4, 20_000_000_000u128).unwrap(); // gas_price
            record.push_u128(5, 0).unwrap(); // priority_fee
            record.push_hash32(6, &[1u8; 32]).unwrap(); // sender
            record.push_hash32(7, &[2u8; 32]).unwrap(); // receiver
            record.push_u128(8, 1_000_000_000_000_000_000u128).unwrap(); // value
            record.push_bytes(9, &[]).unwrap(); // payload (empty)
            record.push_u32(10, 1234).unwrap(); // chain_id
            record.push_u16(11, 0).unwrap(); // schema_version

            let bytes = record.finish();
            black_box(bytes);
        });
    });

    // Serialize with varying payload sizes
    group.bench_function("serialize_with_small_payload", |b| {
        let payload = vec![0xABu8; 64];
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record.push_u8(1, 1).unwrap();
            record.push_u32(2, 1234).unwrap();
            record.push_bytes(3, black_box(&payload)).unwrap();
            record.push_u16(4, 0).unwrap();
            record.finish()
        });
    });

    group.bench_function("serialize_with_large_payload", |b| {
        let payload = vec![0xCDu8; 4096];
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record.push_u8(1, 1).unwrap();
            record.push_u32(2, 1234).unwrap();
            record.push_bytes(3, black_box(&payload)).unwrap();
            record.push_u16(4, 0).unwrap();
            record.finish()
        });
    });

    group.finish();
}

/// Benchmark: Canonical record deserialization.
fn bench_record_deserialization(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_deserialization");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(1000);

    // Build a transaction body record and encode it
    let encoded = {
        let mut record = CanonicalRecord::new();
        record.push_u8(1, 1).unwrap();
        record.push_u64(2, 42).unwrap();
        record.push_u128(3, 100_000).unwrap();
        record.push_u128(4, 20_000_000_000u128).unwrap();
        record.push_u128(5, 0).unwrap();
        record.push_hash32(6, &[1u8; 32]).unwrap();
        record.push_hash32(7, &[2u8; 32]).unwrap();
        record.push_u128(8, 1_000_000_000_000_000_000u128).unwrap();
        record.push_bytes(9, &[]).unwrap();
        record.push_u32(10, 1234).unwrap();
        record.push_u16(11, 0).unwrap();
        record.finish()
    };

    group.bench_function("decode_structural", |b| {
        b.iter(|| {
            let decoded =
                qanto_consensus_primitives::record::DecodedRecord::decode(black_box(&encoded))
                    .unwrap();
            black_box(decoded);
        });
    });

    group.finish();
}

/// Benchmark: End-to-end record encode + hash cycle.
fn bench_record_encode_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_encode_hash");
    group.throughput(Throughput::Elements(1));

    group.bench_function("build_encode_hash_tx_body", |b| {
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record.push_u8(1, 1).unwrap();
            record.push_u64(2, 42).unwrap();
            record.push_u128(3, 100_000).unwrap();
            record.push_u128(4, 20_000_000_000u128).unwrap();
            record.push_u128(5, 0).unwrap();
            record.push_hash32(6, &[1u8; 32]).unwrap();
            record.push_hash32(7, &[2u8; 32]).unwrap();
            record.push_u128(8, 1_000_000_000_000_000_000u128).unwrap();
            record.push_bytes(9, &[]).unwrap();
            record.push_u32(10, 1234).unwrap();
            record.push_u16(11, 0).unwrap();

            let bytes = record.finish();
            let hash = hash_v2(DomainV2::TxBody, 1234, 0, &bytes);
            black_box(hash);
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// 10. Address Generation Benchmarks
// ═══════════════════════════════════════════════════════════════════════════════

/// Benchmark: Address generation from public keys.
fn bench_address_generation(c: &mut Criterion) {
    let mut group = c.benchmark_group("address_generation");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(500);
    group.throughput(Throughput::Elements(1));

    // Use a deterministic public key (1952 bytes for ML-DSA-65)
    let public_key = [0x7u8; 1952];

    group.bench_function("derive_account_address_v2", |b| {
        b.iter(|| {
            let address = account_address_v2(black_box(1234), black_box(&public_key))
                .expect("address derivation failed");
            black_box(address);
        });
    });

    // Different chain IDs
    group.bench_function("derive_address_mainnet", |b| {
        b.iter(|| {
            let address = account_address_v2(black_box(1), black_box(&public_key))
                .expect("address derivation failed");
            black_box(address);
        });
    });

    group.bench_function("derive_address_testnet", |b| {
        b.iter(|| {
            let address = account_address_v2(black_box(1234), black_box(&public_key))
                .expect("address derivation failed");
            black_box(address);
        });
    });

    // Batch address generation
    group.bench_function("derive_10_addresses", |b| {
        b.iter(|| {
            let mut addresses = Vec::with_capacity(10);
            for chain_id in 1..=10u32 {
                let address =
                    account_address_v2(chain_id, &public_key).expect("address derivation failed");
                addresses.push(address);
            }
            black_box(addresses);
        });
    });

    group.finish();
}

/// Benchmark: Address validation (canonical form check).
fn bench_address_validation(c: &mut Criterion) {
    let mut group = c.benchmark_group("address_validation");
    group.measurement_time(Duration::from_secs(10));
    group.sample_size(1000);

    // Pre-generate a valid address
    let public_key = [0x9u8; 1952];
    let valid_address = account_address_v2(1234, &public_key).expect("address derivation failed");

    group.bench_function("validate_canonical_address", |b| {
        b.iter(|| {
            let address_bytes = black_box(&valid_address);
            // Canonical check: 64 lowercase hex characters
            let is_valid = address_bytes.len() == 64
                && address_bytes
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            black_box(is_valid);
        });
    });

    group.bench_function("validate_and_decode_address", |b| {
        b.iter(|| {
            let address_bytes = black_box(&valid_address);
            if address_bytes.len() != 64 {
                black_box(false);
                return;
            }
            let mut decoded = [0u8; 32];
            let result = hex::decode_to_slice(address_bytes, &mut decoded);
            black_box(result.is_ok());
        });
    });

    group.finish();
}

// ═══════════════════════════════════════════════════════════════════════════════
// Criterion Group Registration
// ═══════════════════════════════════════════════════════════════════════════════

criterion_group!(
    comprehensive_benches,
    bench_tx_validation_single,
    bench_tx_validation_batch,
    bench_tx_create_and_validate,
    bench_block_validation,
    bench_state_put,
    bench_state_get,
    bench_state_delete,
    bench_state_root,
    bench_merkle_root,
    bench_merkle_proof_gen,
    bench_merkle_proof_verify,
    bench_signature_verify_single,
    bench_signature_verify_batch,
    bench_signature_cached,
    bench_hash_operations,
    bench_hash_domains,
    bench_fee_calculation,
    bench_congestion_multiplier,
    bench_emission_schedule,
    bench_record_serialization,
    bench_record_deserialization,
    bench_record_encode_hash,
    bench_address_generation,
    bench_address_validation,
);

criterion_main!(comprehensive_benches);
