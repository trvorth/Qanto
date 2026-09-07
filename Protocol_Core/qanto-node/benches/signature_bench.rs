//! Signature, KEM, and Transaction Validation Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench signature_bench`
//!
//! Covers:
//! - ML-DSA-65 signature verification throughput
//! - Batch signature verification with different batch sizes
//! - ML-KEM-768 key generation, encapsulation, and decapsulation
//! - Transaction validation throughput

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use std::hint::black_box;
use std::time::Duration;

// Re-export the types we need from the qanto library crate
use qanto::post_quantum_crypto::{generate_pq_keypair, pq_verify};
use qanto::signature_verification::verify_signatures_batch;
use qanto::transaction::Transaction;
use qanto_core::qanto_native_crypto::{QantoKEMKeyPair, QantoPQPublicKey, QantoPQSignature};

// Use OsRng for seeding to avoid from_entropy (which requires getrandom feature on rand_core)
use rand::rngs::OsRng;
use rand::SeedableRng;

// ─────────────────────────────────────────────────────────────────────
// ML-DSA-65 Signature Verification Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Generate a signed message for benchmarking signature verification.
/// Returns (public_key, message, signature).
fn generate_signed_message(seed_byte: u8) -> (QantoPQPublicKey, Vec<u8>, QantoPQSignature) {
    let (pk, sk) = generate_pq_keypair(Some([seed_byte; 32])).expect("keypair generation failed");
    let message = format!("benchmark message for seed {}", seed_byte).into_bytes();
    let sig = sk.sign(&message).expect("signing failed");
    (pk, message, sig)
}

/// Benchmark: Single ML-DSA-65 signature verification throughput
fn bench_ml_dsa65_verify_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("ml_dsa65_verify");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(500);
    group.throughput(Throughput::Elements(1));

    // Pre-generate a valid signature to verify
    let (pk, message, sig) = generate_signed_message(42);
    let pk_bytes = pk.as_bytes().to_vec();
    let sig_bytes = sig.as_bytes().to_vec();

    group.bench_function("verify_valid_signature", |b| {
        b.iter(|| {
            let pk = QantoPQPublicKey::from_bytes(&pk_bytes).expect("pk");
            let sig = QantoPQSignature::from_bytes(&sig_bytes).expect("sig");
            let result = pq_verify(&pk, &message, &sig).expect("verify");
            black_box(result);
        });
    });

    group.bench_function("verify_invalid_signature", |b| {
        let (pk, message, _sig) = generate_signed_message(43);
        let pk_bytes = pk.as_bytes().to_vec();
        // Create a signature with a different key - will fail verification
        let (_pk2, _sk2) = generate_pq_keypair(Some([99u8; 32])).expect("keypair");
        let wrong_sig = _sk2.sign(&message).expect("signing");
        let wrong_sig_bytes = wrong_sig.as_bytes().to_vec();

        b.iter(|| {
            let pk = QantoPQPublicKey::from_bytes(&pk_bytes).expect("pk");
            let sig = QantoPQSignature::from_bytes(&wrong_sig_bytes).expect("sig");
            let result = pq_verify(&pk, &message, &sig).unwrap_or(false);
            black_box(result);
        });
    });

    group.finish();
}

/// Benchmark: ML-DSA-65 key generation throughput
fn bench_ml_dsa65_keygen(c: &mut Criterion) {
    let mut group = c.benchmark_group("ml_dsa65_keygen");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);

    group.bench_function("generate_keypair", |b| {
        let mut seed_counter: u8 = 0;
        b.iter(|| {
            let seed = [seed_counter.wrapping_add(1); 32];
            seed_counter = seed_counter.wrapping_add(1);
            let (_pk, sk) = generate_pq_keypair(Some(seed)).expect("keypair");
            black_box(sk);
        });
    });

    group.finish();
}

/// Benchmark: ML-DSA-65 signing throughput
fn bench_ml_dsa65_sign_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("ml_dsa65_sign");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(200);

    let (_pk, sk) = generate_pq_keypair(Some([77u8; 32])).expect("keypair");
    let message = b"benchmark signing throughput message";

    group.bench_function("sign_message", |b| {
        b.iter(|| {
            let sig = sk.sign(message).expect("signing failed");
            black_box(sig);
        });
    });

    group.finish();
}

// ─────────────────────────────────────────────────────────────────────
// Batch Signature Verification Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Generate a batch of signed transactions for benchmarking.
fn generate_signed_transactions(count: usize) -> Vec<Transaction> {
    let mut txs = Vec::with_capacity(count);
    for i in 0..count {
        let seed = (i % 256) as u8;
        let (_pk, sk) = generate_pq_keypair(Some([seed.wrapping_add(1); 32]))
            .expect("keypair generation failed");
        let tx = Transaction::new_dummy_signed(&sk, &sk.public_key())
            .expect("signed tx creation failed");
        txs.push(tx);
    }
    txs
}

/// Benchmark: Batch signature verification with different batch sizes
fn bench_batch_signature_verification(c: &mut Criterion) {
    let mut group = c.benchmark_group("batch_signature_verify");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);

    // Prepare batches of different sizes
    for &size in &[10, 50, 100, 500] {
        let txs = generate_signed_transactions(size);
        group.throughput(Throughput::Elements(size as u64));

        group.bench_function(format!("batch_{size}"), |b| {
            b.iter(|| {
                let results = verify_signatures_batch(&txs);
                black_box(results);
            });
        });
    }

    group.finish();
}

/// Benchmark: Batch verification comparison (cached vs uncached)
fn bench_batch_signature_cached(c: &mut Criterion) {
    let mut group = c.benchmark_group("batch_signature_cached");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(100);

    let txs = generate_signed_transactions(100);

    group.bench_function("uncached_first_run", |b| {
        b.iter_batched(
            || generate_signed_transactions(100),
            |txs| {
                let results = verify_signatures_batch(&txs);
                black_box(results);
            },
            BatchSize::SmallInput,
        );
    });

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

// ─────────────────────────────────────────────────────────────────────
// ML-KEM-768 Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Benchmark: ML-KEM-768 key generation
fn bench_mlkem768_keygen(c: &mut Criterion) {
    let mut group = c.benchmark_group("mlkem768_keygen");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(50);
    group.throughput(Throughput::Elements(1));

    group.bench_function("generate_keypair", |b| {
        b.iter(|| {
            let mut rng = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
            let keypair = QantoKEMKeyPair::generate(&mut rng);
            black_box(keypair);
        });
    });

    group.finish();
}

/// Benchmark: ML-KEM-768 encapsulation
fn bench_mlkem768_encapsulate(c: &mut Criterion) {
    let mut group = c.benchmark_group("mlkem768_encapsulate");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(200);
    group.throughput(Throughput::Elements(1));

    let mut rng = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
    let keypair = QantoKEMKeyPair::generate(&mut rng);

    group.bench_function("encapsulate", |b| {
        b.iter(|| {
            let mut rng = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
            let (ct, ss) = keypair.encapsulate(&mut rng).expect("encapsulation failed");
            black_box((ct, ss));
        });
    });

    group.finish();
}

/// Benchmark: ML-KEM-768 decapsulation
fn bench_mlkem768_decapsulate(c: &mut Criterion) {
    let mut group = c.benchmark_group("mlkem768_decapsulate");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(200);
    group.throughput(Throughput::Elements(1));

    let mut rng = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
    let keypair = QantoKEMKeyPair::generate(&mut rng);
    let (ct, _expected_ss) = keypair.encapsulate(&mut rng).expect("encapsulation failed");

    group.bench_function("decapsulate", |b| {
        b.iter(|| {
            let ss = keypair.decapsulate(&ct).expect("decapsulation failed");
            black_box(ss);
        });
    });

    group.finish();
}

/// Benchmark: ML-KEM-768 full KEM cycle (keygen + encaps + decaps)
fn bench_mlkem768_full_cycle(c: &mut Criterion) {
    let mut group = c.benchmark_group("mlkem768_full_cycle");
    group.measurement_time(Duration::from_secs(30));
    group.sample_size(30);

    group.bench_function("keygen_encaps_decaps", |b| {
        b.iter(|| {
            let mut rng = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
            let keypair = QantoKEMKeyPair::generate(&mut rng);
            let mut rng2 = rand::rngs::StdRng::from_rng(OsRng).expect("rng seeding");
            let (ct, _ss1) = keypair.encapsulate(&mut rng2).expect("encaps");
            let ss2 = keypair.decapsulate(&ct).expect("decaps");
            black_box(ss2);
        });
    });

    group.finish();
}

// ─────────────────────────────────────────────────────────────────────
// Transaction Validation Throughput Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Benchmark: Transaction signature verification throughput (single TX)
fn bench_transaction_validation(c: &mut Criterion) {
    let mut group = c.benchmark_group("transaction_validation");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(200);

    // Generate a single valid transaction
    let tx = generate_signed_transactions(1)
        .pop()
        .expect("tx creation failed");

    group.bench_function("verify_single_tx_signature", |b| {
        b.iter(|| {
            let results = verify_signatures_batch(&[tx.clone()]);
            black_box(results);
        });
    });

    group.finish();
}

/// Benchmark: Transaction validation throughput at different scales
fn bench_transaction_validation_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("tx_validation_throughput");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(30);

    for &size in &[100, 500, 1000] {
        let txs = generate_signed_transactions(size);
        group.throughput(Throughput::Elements(size as u64));

        group.bench_function(format!("verify_batch_{size}"), |b| {
            b.iter(|| {
                let results = verify_signatures_batch(&txs);
                assert!(results.iter().all(|&r| r), "all txs should be valid");
                black_box(results);
            });
        });
    }

    group.finish();
}

/// Benchmark: Mixed batch verification (valid + invalid transactions)
fn bench_mixed_batch_verification(c: &mut Criterion) {
    let mut group = c.benchmark_group("mixed_batch_verification");
    group.measurement_time(Duration::from_secs(15));
    group.sample_size(50);

    // Create a batch with some invalid signatures (every 5th is corrupted)
    let mut txs = generate_signed_transactions(100);
    for (i, tx) in txs.iter_mut().enumerate() {
        if i % 5 == 0 {
            tx.signature.signature[0] ^= 0x01;
        }
    }

    group.bench_function("mixed_valid_invalid_100", |b| {
        b.iter(|| {
            let results = verify_signatures_batch(&txs);
            let valid_count = results.iter().filter(|&r| *r).count();
            black_box(valid_count);
        });
    });

    group.finish();
}

/// Benchmark: Transaction batch processing with pre-generated data
fn bench_tx_creation_and_validation(c: &mut Criterion) {
    let mut group = c.benchmark_group("tx_creation_validation");
    group.measurement_time(Duration::from_secs(20));
    group.sample_size(20);

    group.bench_function("create_and_validate_100", |b| {
        b.iter(|| {
            let txs = generate_signed_transactions(100);
            let results = verify_signatures_batch(&txs);
            black_box(results);
        });
    });

    group.finish();
}

// ─────────────────────────────────────────────────────────────────────
// Criterion Group Registration
// ─────────────────────────────────────────────────────────────────────

criterion_group!(
    signature_benches,
    bench_ml_dsa65_keygen,
    bench_ml_dsa65_sign_throughput,
    bench_ml_dsa65_verify_throughput,
    bench_batch_signature_verification,
    bench_batch_signature_cached,
    bench_mlkem768_keygen,
    bench_mlkem768_encapsulate,
    bench_mlkem768_decapsulate,
    bench_mlkem768_full_cycle,
    bench_transaction_validation,
    bench_transaction_validation_throughput,
    bench_mixed_batch_verification,
    bench_tx_creation_and_validation,
);
criterion_main!(signature_benches);
