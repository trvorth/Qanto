//! Canonical Record and Transaction Encoding Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench record_bench`
//!
//! Measures encoding/decoding throughput for the canonical record format,
//! which is the hot path for transaction validation and hashing.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use qanto_consensus_primitives::{
    record::{CanonicalRecord, WireType},
    v2_records::TX_BODY_SPECS,
};

// ─────────────────────────────────────────────────────────────────────
// CanonicalRecord Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Build a typical transaction body record (11 fields) like
/// transaction_body_v2.
fn build_transaction_body_record() -> CanonicalRecord {
    let mut record = CanonicalRecord::new();
    record.push_u8(1, 0).unwrap(); // kind: Transfer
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
    record
}

/// Benchmark: CanonicalRecord::finish() — the serialization hot path
fn bench_record_finish(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_finish");
    group.throughput(Throughput::Elements(1));

    group.bench_function("finish_tx_body_11_fields", |b| {
        b.iter(|| {
            let bytes = build_transaction_body_record().finish();
            black_box(bytes);
        });
    });

    group.finish();
}

/// Benchmark: CanonicalRecord encoding with varying payload sizes
fn bench_record_with_payload(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_with_payload");

    for &payload_size in &[0u32, 32, 64, 128, 256, 512, 1024, 4096] {
        let payload = vec![0xabu8; payload_size as usize];

        group.throughput(Throughput::Bytes(payload_size as u64));
        group.bench_function(format!("encode_payload_{payload_size}"), |b| {
            b.iter_with_large_drop(|| {
                let mut r = CanonicalRecord::new();
                r.push_u8(1, 1).unwrap();
                r.push_u32(2, 1234).unwrap();
                r.push_bytes(3, black_box(&payload)).unwrap();
                r.push_u16(4, 0).unwrap();
                r.finish()
            });
        });
    }

    group.finish();
}

/// Benchmark: Sequence encoding (push_ordered_sequence / push_set_sequence)
fn bench_sequence_encoding(c: &mut Criterion) {
    let mut group = c.benchmark_group("sequence_encoding");

    let elements: Vec<&[u8]> = (0..10)
        .map(|i| {
            let mut buf = vec![0u8; 64];
            buf[0..4].copy_from_slice(&(i as u32).to_be_bytes());
            Box::leak(buf.into_boxed_slice()) as &[u8]
        })
        .collect();

    group.bench_function("ordered_sequence_10_elements", |b| {
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record
                .push_ordered_sequence(1, WireType::Bytes, &elements)
                .unwrap();
            let _ = record.finish();
        });
    });

    group.bench_function("set_sequence_10_elements", |b| {
        b.iter(|| {
            let mut record = CanonicalRecord::new();
            record
                .push_set_sequence(1, WireType::Bytes, &elements)
                .unwrap();
            let _ = record.finish();
        });
    });

    group.finish();
}

// ─────────────────────────────────────────────────────────────────────
// Decoding Benchmarks
// ─────────────────────────────────────────────────────────────────────

/// Build encoded bytes for a transaction body record
fn build_encoded_transaction_body() -> Vec<u8> {
    build_transaction_body_record().finish()
}

/// Benchmark: Decoding a canonical record
fn bench_record_decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("record_decode");
    group.throughput(Throughput::Elements(1));

    let encoded = build_encoded_transaction_body();

    group.bench_function("decode_structural", |b| {
        b.iter(|| {
            let decoded =
                qanto_consensus_primitives::record::DecodedRecord::decode(black_box(&encoded))
                    .unwrap();
            black_box(decoded);
        });
    });

    group.bench_function("decode_with_schema", |b| {
        b.iter(|| {
            let decoded = qanto_consensus_primitives::record::DecodedRecord::decode_with_schema(
                black_box(&encoded),
                TX_BODY_SPECS,
            )
            .unwrap();
            black_box(decoded);
        });
    });

    group.finish();
}

// ─────────────────────────────────────────────────────────────────────
// End-to-end Transaction Body Encoding + Hash
// ─────────────────────────────────────────────────────────────────────

/// Benchmark: Full transaction body build + encode + hash cycle
fn bench_tx_body_build_encode_hash(c: &mut Criterion) {
    use qanto_consensus_primitives::hash::{hash_v2, DomainV2};

    let mut group = c.benchmark_group("tx_body_full_cycle");
    group.throughput(Throughput::Elements(1));

    group.bench_function("build_encode_hash_v2", |b| {
        b.iter(|| {
            let record = build_transaction_body_record();
            let bytes = record.finish();
            let hash = hash_v2(DomainV2::TxBody, 1234, 0, &bytes);
            black_box(hash);
        });
    });

    group.finish();
}

criterion_group!(
    record_benches,
    bench_record_finish,
    bench_record_with_payload,
    bench_sequence_encoding,
    bench_record_decode,
    bench_tx_body_build_encode_hash,
);
criterion_main!(record_benches);
