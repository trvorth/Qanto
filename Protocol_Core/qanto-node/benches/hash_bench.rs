//! Hash Computation Benchmarks for Qanto
//!
//! Run with: `cargo bench --bench hash_bench`
//!
//! Measures throughput of all V2 hash domains and frame encoding.

use std::hint::black_box;

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use qanto_consensus_primitives::hash::{encode_hash_frame_v2, hash_v2, DomainV2, HashV2};

/// Benchmark: hash_v2 across all domains with small payload
fn bench_hash_v2_all_domains(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_v2_all_domains");
    group.throughput(Throughput::Elements(1));

    let payload = [0xABu8; 64];
    let chain_id: u32 = 1234;
    let schema: u16 = 2;

    let domains = [
        DomainV2::TxBody,
        DomainV2::TxSigning,
        DomainV2::TxEnvelope,
        DomainV2::UtxoOutpoint,
        DomainV2::BlockCore,
        DomainV2::PowWork,
        DomainV2::BlockSigning,
        DomainV2::BlockId,
        DomainV2::TxMerkleEmpty,
        DomainV2::TxMerkleLeaf,
        DomainV2::TxMerkleNode,
        DomainV2::TxMerkleRoot,
        DomainV2::StateKey,
        DomainV2::StateLeaf,
        DomainV2::StateNode,
        DomainV2::StateRoot,
        DomainV2::AccountId,
        DomainV2::ValidatorId,
        DomainV2::PeerId,
        DomainV2::FinalityVote,
        DomainV2::FinalityCertificate,
        DomainV2::ValidatorSet,
        DomainV2::BridgeClaim,
        DomainV2::BridgeNullifier,
        DomainV2::ZkVerifyingKey,
        DomainV2::P2pEnvelope,
        DomainV2::SnapshotManifest,
        DomainV2::GenesisManifest,
        DomainV2::ConsensusParameters,
        DomainV2::DomainRegistry,
    ];

    for domain in domains {
        group.bench_function(format!("{:?}", domain), |b| {
            b.iter(|| {
                let hash = hash_v2(black_box(domain), chain_id, schema, &payload);
                black_box(hash);
            });
        });
    }

    group.finish();
}

/// Benchmark: hash_v2 with varying payload sizes
fn bench_hash_v2_payload_sizes(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_v2_payload_sizes");

    for &size in &[0u32, 32, 64, 128, 256, 512, 1024, 4096] {
        let payload = vec![0xCDu8; size as usize];
        group.throughput(Throughput::Bytes(size as u64));
        group.bench_function(format!("hash_payload_{size}"), |b| {
            b.iter(|| {
                let hash = hash_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
                black_box(hash);
            });
        });
    }

    group.finish();
}

/// Benchmark: encode_hash_frame_v2 throughput
fn bench_encode_hash_frame(c: &mut Criterion) {
    let mut group = c.benchmark_group("encode_hash_frame");
    group.throughput(Throughput::Bytes(64));

    let payload = [0xEFu8; 64];

    group.bench_function("encode_64_bytes", |b| {
        b.iter(|| {
            let frame = encode_hash_frame_v2(DomainV2::TxBody, 1234, 2, black_box(&payload));
            black_box(frame);
        });
    });

    group.finish();
}

/// Benchmark: hash_v2 with different chain IDs
fn bench_hash_v2_chain_ids(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_v2_chain_ids");
    group.throughput(Throughput::Elements(1));

    let payload = [0x11u8; 32];

    for &chain_id in &[0u32, 1, 1234, 65535, u32::MAX] {
        group.bench_function(format!("chain_{chain_id}"), |b| {
            b.iter(|| {
                let hash = hash_v2(DomainV2::BlockCore, black_box(chain_id), 2, &payload);
                black_box(hash);
            });
        });
    }

    group.finish();
}

/// Benchmark: hash_v2 with different schema versions
fn bench_hash_v2_schema_versions(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_v2_schema_versions");
    group.throughput(Throughput::Elements(1));

    let payload = [0x22u8; 32];

    for &schema in &[0u16, 1, 2, 100, u16::MAX] {
        group.bench_function(format!("schema_{schema}"), |b| {
            b.iter(|| {
                let hash = hash_v2(DomainV2::TxBody, 1234, black_box(schema), &payload);
                black_box(hash);
            });
        });
    }

    group.finish();
}

/// Benchmark: HashV2 construction and comparison
fn bench_hash_v2_operations(c: &mut Criterion) {
    let mut group = c.benchmark_group("hash_v2_operations");
    group.throughput(Throughput::Elements(1));

    let bytes = [0x33u8; 32];
    let hash = HashV2::from_bytes(bytes);

    group.bench_function("from_bytes", |b| {
        b.iter(|| {
            let h = HashV2::from_bytes(black_box(bytes));
            black_box(h);
        });
    });

    group.bench_function("as_bytes", |b| {
        b.iter(|| {
            let b = hash.as_bytes();
            black_box(b);
        });
    });

    group.bench_function("equality", |b| {
        let other = HashV2::from_bytes([0x33u8; 32]);
        b.iter(|| {
            let eq = hash == other;
            black_box(eq);
        });
    });

    group.finish();
}

criterion_group!(
    hash_benches,
    bench_hash_v2_all_domains,
    bench_hash_v2_payload_sizes,
    bench_encode_hash_frame,
    bench_hash_v2_chain_ids,
    bench_hash_v2_schema_versions,
    bench_hash_v2_operations,
);
criterion_main!(hash_benches);
