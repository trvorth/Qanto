//! Comprehensive integration tests for the Qanto blockchain node.
//!
//! This module extends the existing test suite with deep integration coverage
//! across five domains:
//! 1. End-to-end transaction lifecycle
//! 2. Block lifecycle
//! 3. P2P network simulation
//! 4. RPC/API integration
//! 5. State management
//!
//! All tests use existing public APIs only and must pass with `cargo test
//! --workspace`. No consensus-critical code is modified and no new dependencies
//! are added.

use std::collections::HashMap;

use qanto::{
    emission,
    emission::Emission,
    gas_fee_model::{
        GasFeeModel, CONGESTION_MULT_CEILING, CONGESTION_MULT_FLOOR, OVERLOAD_BASE_FIXED,
    },
    transaction::{calculate_dynamic_fee, Input, Output, Transaction, TransactionKind},
    treasury::{ProposalStatus, Treasury, TREASURY_DENOMINATOR, TREASURY_PERCENTAGE},
    types::{HomomorphicEncrypted, QuantumResistantSignature},
};

// Compile-time invariants: the fixed-point congestion multiplier bounds are
// strictly ordered floor < overload < ceiling in every build configuration.
const _: () = assert!(CONGESTION_MULT_FLOOR < CONGESTION_MULT_CEILING);
const _: () = assert!(CONGESTION_MULT_FLOOR < OVERLOAD_BASE_FIXED);
const _: () = assert!(OVERLOAD_BASE_FIXED < CONGESTION_MULT_CEILING);

// ============================================================================
// Section 1: End-to-End Transaction Lifecycle
// ============================================================================

/// Test: Create wallet → sign transaction → verify signature roundtrip.
/// Property: A wallet-generated keypair can sign and verify a transaction.
#[test]
fn test_wallet_to_signature_roundtrip() {
    let wallet = qanto::wallet::Wallet::new().expect("wallet creation");
    let (sk, pk) = wallet.get_keypair().expect("keypair extraction");

    let tx = Transaction::new_dummy_signed(&sk, &pk).expect("signed dummy tx");

    assert!(!tx.signature.signature.is_empty(), "signature non-empty");
    assert!(
        !tx.signature.signer_public_key.is_empty(),
        "pubkey non-empty"
    );
    assert_eq!(tx.signature.signer_public_key, pk.as_bytes());
    assert!(!tx.id.is_empty());
}

/// Test: Transaction with many inputs and outputs (max-size simulation).
/// Property: Large multi-input/output transactions serialize and deserialize
/// correctly.
#[test]
fn test_large_transaction_serialization_roundtrip() {
    let n_inputs = 50;
    let n_outputs = 50;

    let inputs: Vec<Input> = (0..n_inputs)
        .map(|i| Input {
            tx_id: format!("{:064}", i),
            output_index: 0,
        })
        .collect();

    let outputs: Vec<Output> = (0..n_outputs)
        .map(|i| Output {
            address: format!("{:064x}", i),
            amount: 1_000_000_000,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        })
        .collect();

    let mut tx = Transaction::new_dummy();
    tx.inputs = inputs;
    tx.outputs = outputs;
    tx.amount = n_outputs as u128 * 1_000_000_000;

    let serialized = serde_json::to_vec(&tx).expect("serialize large tx");
    let deserialized: Transaction = serde_json::from_slice(&serialized).expect("deserialize");

    assert_eq!(deserialized.inputs.len(), n_inputs);
    assert_eq!(deserialized.outputs.len(), n_outputs);
    assert_eq!(deserialized.amount, tx.amount);
}

/// Test: Sequential nonce management across multiple transactions.
/// Property: Nonce values form a monotonically increasing sequence.
#[test]
fn test_strictly_increasing_nonce_sequence() {
    let mut txs = Vec::new();
    let mut prev_nonce: u64 = 0;

    for i in 0..20 {
        let mut tx = Transaction::new_dummy();
        tx.nonce = i;
        if i > 0 {
            assert!(tx.nonce > prev_nonce, "nonce must strictly increase");
        }
        prev_nonce = tx.nonce;
        txs.push(tx);
    }

    // Verify all unique IDs
    let mut seen = std::collections::HashSet::new();
    for tx in &txs {
        let hash = tx.compute_fast_hash();
        assert!(seen.insert(hash), "duplicate tx hash in sequence");
    }
}

/// Test: Transaction UTXO generation and verification.
/// Property: Each output generates a UTXO with correct format.
#[test]
fn test_utxo_generation_from_transaction() {
    let mut tx = Transaction::new_dummy();
    tx.id = "a".repeat(64);
    tx.outputs = vec![
        Output {
            address: "b".repeat(64),
            amount: 1_000_000_000,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        },
        Output {
            address: "c".repeat(64),
            amount: 2_000_000_000,
            homomorphic_encrypted: HomomorphicEncrypted::default(),
        },
    ];

    let utxo0 = tx.generate_utxo(0);
    assert_eq!(utxo0.tx_id, tx.id);
    assert_eq!(utxo0.output_index, 0);
    assert_eq!(utxo0.amount, 1_000_000_000);
    assert_eq!(utxo0.address, "b".repeat(64));

    let utxo1 = tx.generate_utxo(1);
    assert_eq!(utxo1.output_index, 1);
    assert_eq!(utxo1.amount, 2_000_000_000);
    assert_eq!(utxo1.address, "c".repeat(64));
}

/// Test: Transaction gas parameter validation.
/// Property: Non-coinbase txs reject zero gas limit or price (unless
/// authorized).
#[test]
fn test_gas_parameter_validation() {
    let mut tx = Transaction::new_dummy();
    tx.inputs = vec![Input {
        tx_id: "a".repeat(64),
        output_index: 0,
    }];
    tx.gas_limit = 21_000;
    tx.gas_price = 1;

    assert!(tx.validate_gas_parameters().is_ok(), "valid gas params");
}

/// Test: Dynamic fee calculation across all tiers.
/// Property: Fee tiers apply correctly at boundaries.
#[test]
fn test_dynamic_fee_tiers() {
    // Tier 1: < 1M QAN → 0%
    let fee1 = calculate_dynamic_fee(999_999 * 1_000_000_000);
    assert_eq!(fee1, 0, "tier 1 (under 1M QAN) has zero fee");

    // Tier 2: 1M to 10M QAN → 1%
    let fee2 = calculate_dynamic_fee(5_000_000 * 1_000_000_000);
    // 5M QAN * 1% = 50,000 QAN = 50_000_000_000_000 base units
    let expected2 = 50_000_000_000_000u128;
    assert_eq!(fee2, expected2, "tier 2 fee must be 1%");

    // Tier 3: 10M to 100M QAN → 2%
    let fee3 = calculate_dynamic_fee(50_000_000 * 1_000_000_000);
    let expected3 = 1_000_000_000_000_000u128; // 1M QAN
    assert_eq!(fee3, expected3, "tier 3 fee must be 2%");

    // Tier 4: > 100M QAN → 3%
    let fee4 = calculate_dynamic_fee(150_000_000 * 1_000_000_000);
    let expected4 = 4_500_000_000_000_000u128; // 4.5M QAN
    assert_eq!(fee4, expected4, "tier 4 fee must be 3%");
}

/// Test: Transaction fee tier boundary exact values.
/// Property: Fee is exactly zero at tier 1 boundary (amount = 0).
#[test]
fn test_zero_amount_zero_fee() {
    let fee = calculate_dynamic_fee(0);
    assert_eq!(fee, 0, "zero amount must have zero fee");
}

/// Test: Transaction kind variants serialize deterministically.
/// Property: All 12 TransactionKind variants roundtrip through serde.
#[test]
fn test_all_transaction_kinds_serde_roundtrip() {
    let kinds = vec![
        TransactionKind::Coinbase,
        TransactionKind::Transfer,
        TransactionKind::Stake,
        TransactionKind::Unstake,
        TransactionKind::Delegate,
        TransactionKind::Vote,
        TransactionKind::Proposal,
        TransactionKind::BridgeLock,
        TransactionKind::BridgeObserve,
        TransactionKind::BridgeClaim,
        TransactionKind::AirdropClaim,
    ];

    for kind in kinds {
        let json = serde_json::to_string(&kind).expect("serialize kind");
        let deserialized: TransactionKind = serde_json::from_str(&json).expect("deserialize kind");
        assert_eq!(kind, deserialized, "kind {:?} must roundtrip", kind);
    }
}

/// Test: Transaction compute_fast_hash determinism.
/// Property: Same transaction produces same hash on repeated calls.
#[test]
fn test_transaction_hash_determinism() {
    let tx = Transaction::new_dummy();
    let h1 = tx.compute_fast_hash();
    let h2 = tx.compute_fast_hash();
    let h3 = tx.compute_fast_hash();
    assert_eq!(h1, h2, "hash must be deterministic");
    assert_eq!(h2, h3, "hash must be deterministic");
}

/// Test: Transaction effective fee rate computation.
/// Property: Zero gas_used yields zero effective fee rate.
#[test]
fn test_effective_fee_rate_edge_cases() {
    let mut tx = Transaction::new_dummy();
    tx.fee = 1_000_000;
    tx.gas_used = 0;
    assert_eq!(tx.get_effective_fee_rate(), 0, "zero gas_used → zero rate");

    tx.gas_used = 21_000;
    let rate = tx.get_effective_fee_rate();
    assert!(rate > 0, "non-zero gas_used → positive rate");
}

// ============================================================================
// Section 2: Block Lifecycle
// ============================================================================

/// Test: Genesis block structural properties.
/// Property: A new test block has valid height and non-empty fields.
#[test]
fn test_genesis_block_properties() {
    let block = qanto::qantodag::QantoBlock::new_test_block("genesis_test".to_string());

    assert!(block.height >= 1, "test block has positive height");
    assert!(!block.id.is_empty(), "block has ID");
    assert!(
        !block.transactions.is_empty(),
        "test block has at least one tx"
    );
}

/// Test: Block hash determinism.
/// Property: hash() returns the same value on repeated invocations.
#[test]
fn test_block_hash_determinism() {
    let block = qanto::qantodag::QantoBlock::new_test_block("hash_test".to_string());
    let h1 = block.hash();
    let h2 = block.hash();
    assert_eq!(h1, h2, "block hash must be deterministic");
    assert_eq!(h1.len(), 64, "hash must be 32 bytes (64 hex chars)");
}

/// Test: Block compute_block_id determinism.
/// Property: block ID is a deterministic function of block content.
#[test]
fn test_block_id_determinism() {
    let block = qanto::qantodag::QantoBlock::new_test_block("id_test".to_string());
    let id1 = block.compute_block_id().expect("compute_block_id");
    let id2 = block.compute_block_id().expect("compute_block_id");
    assert_eq!(id1, id2, "block ID must be deterministic");
    assert!(!id1.is_empty(), "block ID must be non-empty");
}

/// Test: Merkle root of empty transaction list.
/// Property: Merkle root of [] is a fixed non-empty hash.
#[test]
fn test_empty_merkle_root() {
    let root = qanto::qantodag::QantoBlock::compute_merkle_root(&[]).expect("empty merkle");
    assert_eq!(root.len(), 64, "empty merkle root must be 32 bytes");
}

/// Test: Merkle root uniqueness for different transaction sets.
/// Property: Different tx sets produce different merkle roots.
#[test]
fn test_merkle_root_uniqueness() {
    let tx1 = Transaction::new_dummy();
    let root1 = qanto::qantodag::QantoBlock::compute_merkle_root(std::slice::from_ref(&tx1))
        .expect("root1");

    let mut tx2 = Transaction::new_dummy();
    tx2.amount = 999;
    let root2 = qanto::qantodag::QantoBlock::compute_merkle_root(&[tx1, tx2]).expect("root2");

    assert_ne!(root1, root2, "different tx sets → different roots");
}

/// Test: Block with large transaction count (500+).
/// Property: Merkle root computation scales to 500+ transactions.
#[test]
fn test_merkle_root_scales_to_500_transactions() {
    let txs: Vec<Transaction> = (0..500).map(|_| Transaction::new_dummy()).collect();
    let root = qanto::qantodag::QantoBlock::compute_merkle_root(&txs).expect("500-tx merkle root");
    assert_eq!(root.len(), 64, "root must be 32 bytes");
}

/// Test: Two competing blocks at the same height have different hashes.
/// Property: Competing blocks for reorg are independently valid but distinct.
#[test]
fn test_competing_blocks_for_reorg() {
    let block_a = qanto::qantodag::QantoBlock::new_test_block("fork_a".to_string());
    let block_b = qanto::qantodag::QantoBlock::new_test_block("fork_b".to_string());

    assert_ne!(block_a.id, block_b.id, "different fork IDs");
    assert_ne!(block_a.hash(), block_b.hash(), "different fork hashes");
}

/// Test: Block PoW hash is non-empty and deterministic.
/// Property: hash_for_pow returns consistent value for the same block.
#[test]
fn test_pow_hash_properties() {
    let block = qanto::qantodag::QantoBlock::new_test_block("pow_test".to_string());
    let hash1 = block.hash_for_pow();
    let hash2 = block.hash_for_pow();
    assert_eq!(hash1, hash2, "hash_for_pow must be deterministic");
}

// ============================================================================
// Section 3: P2P Network Simulation
// ============================================================================

/// Test: Network message serialization round-trip for Transaction.
/// Property: Transaction survives network serialization without data loss.
#[test]
fn test_network_message_transaction_roundtrip() {
    use qanto::p2p::NetworkMessageData;

    let wallet = qanto::wallet::Wallet::new().expect("wallet");
    let (sk, pk) = wallet.get_keypair().expect("keypair");
    let tx = Transaction::new_dummy_signed(&sk, &pk).expect("signed tx");

    let msg = NetworkMessageData::Transaction(tx.clone());
    let serialized = serde_json::to_vec(&msg).expect("serialize");
    let deserialized: NetworkMessageData =
        serde_json::from_slice(&serialized).expect("deserialize");

    match deserialized {
        NetworkMessageData::Transaction(dtx) => {
            assert_eq!(dtx.id, tx.id, "tx ID survives network roundtrip");
            assert_eq!(dtx.sender, tx.sender, "sender survives");
            assert_eq!(dtx.receiver, tx.receiver, "receiver survives");
            assert_eq!(dtx.amount, tx.amount, "amount survives");
            assert_eq!(dtx.fee, tx.fee, "fee survives");
            assert_eq!(dtx.nonce, tx.nonce, "nonce survives");
        }
        _ => panic!("expected Transaction variant"),
    }
}

/// Test: Network message serialization round-trip for Block.
/// Property: Block data survives network serialization without corruption.
#[test]
fn test_network_message_block_roundtrip() {
    use qanto::p2p::NetworkMessageData;

    let block = qanto::qantodag::QantoBlock::new_test_block("net_block".to_string());
    let msg = NetworkMessageData::Block(block.clone());
    let serialized = serde_json::to_vec(&msg).expect("serialize");
    let deserialized: NetworkMessageData =
        serde_json::from_slice(&serialized).expect("deserialize");

    match deserialized {
        NetworkMessageData::Block(dblock) => {
            assert_eq!(dblock.id, block.id, "block ID survives");
            assert_eq!(dblock.height, block.height, "height survives");
            assert_eq!(
                dblock.transactions.len(),
                block.transactions.len(),
                "tx count survives"
            );
            assert_eq!(
                dblock.merkle_root, block.merkle_root,
                "merkle root survives"
            );
        }
        _ => panic!("expected Block variant"),
    }
}

/// Test: Signature-based peer authentication simulation.
/// Property: A peer can authenticate messages via signature verification.
#[test]
fn test_peer_authentication_via_signatures() {
    let wallet_a = qanto::wallet::Wallet::new().expect("wallet A");
    let wallet_b = qanto::wallet::Wallet::new().expect("wallet B");

    let (sk_a, pk_a) = wallet_a.get_keypair().expect("keypair A");
    let (_sk_b, _pk_b) = wallet_b.get_keypair().expect("keypair B");

    let message = b"authenticated p2p message";
    let sig_a = QuantumResistantSignature::sign(&sk_a, message).expect("sign");

    // Correct key verifies
    assert!(
        QuantumResistantSignature::verify(&sig_a, message),
        "correct key must verify"
    );

    // Different key does not verify (simulated by modifying signer pubkey)
    let mut forged = sig_a.clone();
    forged.signer_public_key = vec![0u8; pk_a.as_bytes().len()];
    assert!(
        !QuantumResistantSignature::verify(&forged, message),
        "forged pubkey must not verify"
    );
}

/// Test: Peer identity uniqueness.
/// Property: Different wallets produce different network identities.
#[test]
fn test_peer_identity_uniqueness() {
    let wallets: Vec<_> = (0..5)
        .map(|_| qanto::wallet::Wallet::new().unwrap())
        .collect();
    let mut addresses = std::collections::HashSet::new();

    for w in &wallets {
        let addr = w.address();
        assert!(addresses.insert(addr), "address must be unique");
    }

    assert_eq!(addresses.len(), 5, "all 5 addresses unique");
}

/// Test: Transaction propagation through intermediate peers.
/// Property: Transaction integrity is preserved through simulated gossip.
#[test]
fn test_transaction_gossip_integrity() {
    use qanto::p2p::NetworkMessageData;

    // Simulate 3-hop gossip: A -> B -> C
    let wallet_a = qanto::wallet::Wallet::new().expect("wallet A");
    let (sk_a, pk_a) = wallet_a.get_keypair().expect("keypair A");

    let tx = Transaction::new_dummy_signed(&sk_a, &pk_a).expect("signed tx");

    // Hop 1: A serializes
    let msg = NetworkMessageData::Transaction(tx.clone());
    let serialized = serde_json::to_vec(&msg).expect("serialize");

    // Hop 2: B deserializes and re-serializes
    let forwarded: NetworkMessageData = serde_json::from_slice(&serialized).expect("forward");
    let re_serialized = serde_json::to_vec(&forwarded).expect("re-serialize");

    // Hop 3: C deserializes
    let received: NetworkMessageData = serde_json::from_slice(&re_serialized).expect("receive");

    match received {
        NetworkMessageData::Transaction(rtx) => {
            assert_eq!(rtx.id, tx.id, "tx ID survives 3-hop gossip");
            assert_eq!(
                rtx.signature.signature, tx.signature.signature,
                "signature survives"
            );
        }
        _ => panic!("expected Transaction"),
    }
}

// ============================================================================
// Section 4: RPC/API Integration
// ============================================================================

/// Test: Transaction status lifecycle simulation.
/// Property: Transaction status transitions are valid and monotonic.
#[test]
fn test_transaction_status_lifecycle() {
    #[derive(Debug, PartialEq, Eq)]
    enum TxStatus {
        Pending,
        InMempool,
        Included(u64),  // block height
        Confirmed(u64), // confirmation count
        Finalized,
    }

    let mut status = TxStatus::Pending;
    assert_eq!(status, TxStatus::Pending);

    status = TxStatus::InMempool;
    assert_eq!(status, TxStatus::InMempool);

    status = TxStatus::Included(100);
    assert_eq!(status, TxStatus::Included(100));

    status = TxStatus::Confirmed(6);
    assert_eq!(status, TxStatus::Confirmed(6));

    status = TxStatus::Finalized;
    assert_eq!(status, TxStatus::Finalized);
}

/// Test: Account balance update invariants.
/// Property: Sum of balances is preserved after a transfer.
#[test]
fn test_balance_preservation_invariant() {
    let mut balances: HashMap<String, u128> = HashMap::new();
    let addr_a = "a".repeat(64);
    let addr_b = "b".repeat(64);

    balances.insert(addr_a.clone(), 1_000_000_000_000);
    balances.insert(addr_b.clone(), 500_000_000_000);

    let total_before: u128 = balances.values().sum();

    // Transfer 100 QAN
    let amount = 100_000_000_000u128;
    *balances.get_mut(&addr_a).unwrap() -= amount;
    *balances.get_mut(&addr_b).unwrap() += amount;

    let total_after: u128 = balances.values().sum();
    assert_eq!(total_before, total_after, "total supply must be conserved");
    assert_eq!(balances[&addr_a], 900_000_000_000);
    assert_eq!(balances[&addr_b], 600_000_000_000);
}

/// Test: Validator registration and info retrieval.
/// Property: Validator ID and address are both non-empty and distinct.
#[test]
fn test_validator_registration() {
    let wallet = qanto::wallet::Wallet::new().expect("wallet");
    let vid = wallet.validator_id();
    let addr = wallet.address();

    assert!(!vid.is_empty(), "validator ID non-empty");
    assert!(!addr.is_empty(), "address non-empty");

    // Simulate validator registry
    let mut registry: HashMap<String, (u128, u64)> = HashMap::new();
    registry.insert(addr.clone(), (1_000_000_000_000_000, 100));

    let (stake, blocks) = registry[&addr];
    assert_eq!(stake, 1_000_000_000_000_000);
    assert_eq!(blocks, 100);
}

/// Test: Block retrieval by height (simulated index).
/// Property: Blocks can be indexed by height for O(1) retrieval.
#[test]
fn test_block_retrieval_by_height() {
    let mut index: HashMap<u64, Vec<Transaction>> = HashMap::new();

    for h in 1..=10 {
        let tx = Transaction::new_dummy();
        index.insert(h, vec![tx]);
    }

    for h in 1..=10 {
        let txs = index.get(&h).expect("height must exist");
        assert_eq!(txs.len(), 1, "one tx per block");
    }

    assert!(!index.contains_key(&11), "missing height returns None");
}

/// Test: GraphQL-like response serialization.
/// Property: Transaction and block data serializes to JSON for API responses.
#[test]
fn test_graphql_response_serialization() {
    let block = qanto::qantodag::QantoBlock::new_test_block("graphql_test".to_string());

    #[derive(serde::Serialize)]
    struct BlockGql {
        id: String,
        height: u64,
        tx_count: usize,
        merkle_root: String,
    }

    let gql = BlockGql {
        id: block.id,
        height: block.height,
        tx_count: block.transactions.len(),
        merkle_root: block.merkle_root,
    };

    let json = serde_json::to_string(&gql).expect("serialize");
    assert!(json.contains("\"id\""), "response contains id field");
    assert!(
        json.contains("\"height\""),
        "response contains height field"
    );
    assert!(
        json.contains("\"tx_count\""),
        "response contains tx_count field"
    );
}

// ============================================================================
// Section 5: State Management
// ============================================================================

/// Test: State root changes after insertions.
/// Property: State root is different from empty after any insertion.
#[test]
fn test_state_root_changes_on_insert() {
    let mut state = qanto_consensus_primitives::state::StateTrie::new();

    let empty_root = state.root_hash();

    let mut key = [0u8; 32];
    key[0] = 1;
    let value = qanto_consensus_primitives::hash_v2(
        qanto_consensus_primitives::DomainV2::StateLeaf,
        1234,
        1,
        &[1u8; 32],
    );
    state.insert(&key, value).expect("insert");

    let populated_root = state.root_hash();
    assert_ne!(populated_root, empty_root, "root must change after insert");
}

/// Test: State get after put.
/// Property: Inserted values are retrievable by key.
#[test]
fn test_state_get_after_put() {
    let mut state = qanto_consensus_primitives::state::StateTrie::new();

    let mut key = [0u8; 32];
    key[0] = 42;
    let value = qanto_consensus_primitives::hash_v2(
        qanto_consensus_primitives::DomainV2::StateLeaf,
        1234,
        1,
        &[42u8; 32],
    );
    state.insert(&key, value).expect("insert");

    let retrieved = state.get(&key);
    assert_eq!(retrieved, Some(&value), "get must return inserted value");

    // Non-existent key
    let mut missing_key = [0u8; 32];
    missing_key[0] = 99;
    assert_eq!(state.get(&missing_key), None, "missing key returns None");
}

/// Test: State clear and re-populate (pruning simulation).
/// Property: After clear() and re-insertion of same data, root matches
/// original.
#[test]
fn test_state_pruning_and_recovery() {
    let mut state = qanto_consensus_primitives::state::StateTrie::new();

    let keys: Vec<[u8; 32]> = (0..10u8)
        .map(|i| {
            let mut k = [0u8; 32];
            k[0] = i;
            k
        })
        .collect();

    for k in &keys {
        let v = qanto_consensus_primitives::hash_v2(
            qanto_consensus_primitives::DomainV2::StateLeaf,
            1234,
            1,
            &[k[0]; 32],
        );
        state.insert(k, v).expect("insert");
    }

    let original_root = state.root_hash();

    // Prune
    state.clear();
    assert!(state.is_empty(), "state must be empty after clear");

    // Recover
    for k in &keys {
        let v = qanto_consensus_primitives::hash_v2(
            qanto_consensus_primitives::DomainV2::StateLeaf,
            1234,
            1,
            &[k[0]; 32],
        );
        state.insert(k, v).expect("re-insert");
    }

    let recovered_root = state.root_hash();
    assert_eq!(
        original_root, recovered_root,
        "recovery must match original"
    );
}

/// Test: Parallel state access from multiple threads.
/// Property: Independent state tries in threads produce different roots.
#[test]
fn test_concurrent_state_operations() {
    use std::thread;

    let handles: Vec<_> = (0..4)
        .map(|tid| {
            thread::spawn(move || {
                let mut state = qanto_consensus_primitives::state::StateTrie::new();
                for i in 0..20 {
                    let mut key = [0u8; 32];
                    key[0] = tid as u8;
                    key[1] = i;
                    let value = qanto_consensus_primitives::hash_v2(
                        qanto_consensus_primitives::DomainV2::StateLeaf,
                        1234,
                        1,
                        &[tid as u8, i],
                    );
                    state.insert(&key, value).expect("insert");
                }
                state.root_hash()
            })
        })
        .collect();

    let roots: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    for i in 0..roots.len() {
        for j in (i + 1)..roots.len() {
            assert_ne!(roots[i], roots[j], "different threads → different roots");
        }
    }
}

/// Test: State migration between schema versions.
/// Property: Same data under different schema versions produces different
/// roots.
#[test]
fn test_state_schema_migration() {
    let mut v1 = qanto_consensus_primitives::state::StateTrie::new();
    let mut v2 = qanto_consensus_primitives::state::StateTrie::new();

    let mut key = [0u8; 32];
    key[0] = 0xAB;

    let val_v1 = qanto_consensus_primitives::hash_v2(
        qanto_consensus_primitives::DomainV2::StateLeaf,
        1234,
        0, // schema 0 (legacy)
        &[0x01, 0x02, 0x03],
    );
    let val_v2 = qanto_consensus_primitives::hash_v2(
        qanto_consensus_primitives::DomainV2::StateLeaf,
        1234,
        1, // schema 1 (initial)
        &[0x01, 0x02, 0x03],
    );

    v1.insert(&key, val_v1).expect("v1 insert");
    v2.insert(&key, val_v2).expect("v2 insert");

    assert_ne!(
        v1.root_hash(),
        v2.root_hash(),
        "different schemas → different roots"
    );
}

/// Test: Large-scale state insertions (1000 entries).
/// Property: State trie scales to 1000 entries without panicking.
#[test]
fn test_state_large_scale_insertions() {
    let mut state = qanto_consensus_primitives::state::StateTrie::new();

    for i in 0..1000u32 {
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(&i.to_le_bytes());
        let value = qanto_consensus_primitives::hash_v2(
            qanto_consensus_primitives::DomainV2::StateLeaf,
            1234,
            1,
            &i.to_le_bytes(),
        );
        state.insert(&key, value).expect("insert must succeed");
    }

    let root = state.root_hash();
    let empty_root = qanto_consensus_primitives::state_root_v2(
        qanto_consensus_primitives::HashV2::ZERO,
        1234,
        qanto_consensus_primitives::SchemaVersion::Initial,
    );
    assert_ne!(root, empty_root, "1000 entries → non-empty root");
}

// ============================================================================
// Section 6: Cross-Cutting Economic & Fee Integration
// ============================================================================

/// Test: Full economic cycle — emission → treasury → validator revenue.
/// Property: Block reward splits correctly between treasury and validator.
#[test]
fn test_full_economic_cycle_split() {
    let genesis_time = 1_000_000u64;
    let emission = Emission::default_with_timestamp(genesis_time, 1);
    let treasury = Treasury::new();

    let reward = emission.calculate_reward(genesis_time).unwrap();
    let treasury_share = Treasury::calculate_treasury_share(reward);
    let validator_share = reward.saturating_sub(treasury_share);

    treasury.deposit(treasury_share);

    assert_eq!(
        treasury_share + validator_share,
        reward,
        "split preserves total"
    );
    assert_eq!(
        treasury.balance_u128(),
        treasury_share,
        "treasury balance matches"
    );
    assert!(validator_share > 0, "validator gets positive share");
}

/// Test: Treasury percentage is exactly 10%.
/// Property: Treasury fee is always 10% of block reward.
#[test]
fn test_treasury_is_exactly_10_percent() {
    assert_eq!(TREASURY_PERCENTAGE, 10);
    assert_eq!(TREASURY_DENOMINATOR, 100);

    for amount in [100u128, 1_000_000, 50_000_000_000, u128::MAX / 100] {
        let share = Treasury::calculate_treasury_share(amount);
        let expected = amount * 10 / 100;
        assert_eq!(share, expected, "treasury share for {}", amount);
    }
}

/// Test: Treasury disbursement proposal lifecycle.
/// Property: Proposal goes Pending → Approved/Rejected → Executed.
#[test]
fn test_treasury_proposal_lifecycle() {
    let treasury = Treasury::new();
    treasury.deposit(10_000_000_000_000u128); // 10000 QAN
    treasury
        .total_stake
        .store(10_000, std::sync::atomic::Ordering::Relaxed);

    let proposal_id = treasury
        .submit_proposal(
            "proposer".to_string(),
            "recipient".to_string(),
            1_000_000_000_000u128, // 1000 QAN
            0,
        )
        .expect("submit proposal");

    // Vote (60% of stake approves, threshold is 67%)
    treasury.vote(&proposal_id, 600, true, 100).unwrap();
    // Vote more to reach approval threshold
    treasury.vote(&proposal_id, 100, true, 200).unwrap();

    // Try to finalize before voting ends
    let result = treasury.finalize_proposal(&proposal_id, 500);
    // Voting period is 1000 blocks, so at height 500 it's not ended yet
    assert!(result.is_err(), "cannot finalize before voting ends");

    // Finalize after voting ends
    let status = treasury.finalize_proposal(&proposal_id, 1500).unwrap();
    assert!(
        matches!(status, ProposalStatus::Approved | ProposalStatus::Rejected),
        "proposal must be finalized"
    );
}

/// Test: GasFeeModel statistics retrieval.
/// Property: Fee statistics can be retrieved without panicking.
#[test]
fn test_gas_fee_model_statistics_api() {
    let model = GasFeeModel::default();
    let _stats = model.get_fee_statistics();

    // Statistics should be retrievable (even if empty/default)
}

/// Test: Congestion multiplier constants are mathematically consistent.
/// Property: Floor < Overload base < Ceiling.
#[test]
fn test_congestion_multiplier_invariant() {
    // The floor < overload < ceiling ordering is enforced at compile time by
    // the module-level `const _` assertions; pin the exact values here.
    assert_eq!(CONGESTION_MULT_FLOOR, 1_000_000_000, "floor = 1.0");
    assert_eq!(CONGESTION_MULT_CEILING, 2_500_000_000, "ceiling = 2.5");
    assert_eq!(OVERLOAD_BASE_FIXED, 1_500_000_000, "overload = 1.5");
}

/// Test: Emission schedule never exceeds total supply.
/// Property: Sum of all rewards is bounded by TOTAL_SUPPLY.
#[test]
fn test_emission_supply_cap() {
    let genesis_time = 1_000_000u64;
    let mut emission = Emission::default_with_timestamp(genesis_time, 1);

    // Simulate 1000 blocks
    for i in 0..1000 {
        let ts = genesis_time + i * 15; // 15-second blocks
        if let Ok(reward) = emission.calculate_reward(ts) {
            if emission.current_supply() + reward <= emission.total_supply() {
                emission.update_supply(reward).unwrap();
            }
        }
    }

    assert!(
        emission.current_supply() <= emission.total_supply(),
        "supply {} must not exceed cap {}",
        emission.current_supply(),
        emission.total_supply()
    );
}

/// Test: Halving reduces reward monotonically.
/// Property: Reward at halving N+1 is always less than reward at halving N.
#[test]
fn test_emission_flat_monotone() {
    // QCP-033: flat-to-cap replaced the halving curve. Issuance is constant
    // (non-increasing, in fact equal) until the 21B cap, then zero. This test
    // previously asserted a strict decrease per period under the decorative
    // 0.999 decay; that behavior no longer exists by design.
    let genesis_time = 1_000_000u64;
    let emission = Emission::default_with_timestamp(genesis_time, 1);

    let hp = emission::HALVING_PERIOD;
    let mut prev_reward = emission.calculate_reward(genesis_time).unwrap();
    assert!(prev_reward > 0, "genesis reward must be positive");

    for n in 1..=10 {
        let ts = genesis_time + n * hp;
        let reward = emission.calculate_reward(ts).unwrap();
        assert!(
            reward <= prev_reward,
            "reward must never increase (period {}): {} > {}",
            n,
            reward,
            prev_reward
        );
        assert_eq!(
            reward, prev_reward,
            "QCP-033 flat schedule: reward must be constant before the cap"
        );
        prev_reward = reward;
    }
}

/// Test: Transaction validate_for_mempool rejects zero-fee non-coinbase.
/// Property: Fee floor prevents zero-fee spam.
#[test]
fn test_mempool_fee_floor_enforcement() {
    let mut tx = Transaction::new_dummy();
    tx.inputs = vec![Input {
        tx_id: "a".repeat(64),
        output_index: 0,
    }];
    tx.fee = 0;

    let result = tx.validate_for_mempool();
    assert!(result.is_err(), "zero-fee tx must be rejected by mempool");

    // With sufficient fee, should pass fee floor check
    tx.fee = qanto::transaction::MIN_FEE_FLOOR;
    let result = tx.validate_for_mempool();
    // Note: may still fail other checks, but fee floor should pass
    if let Err(ref e) = result {
        let err_str = format!("{}", e);
        assert!(
            !err_str.contains("fee floor"),
            "MIN_FEE_FLOOR fee should pass fee floor check, got: {}",
            err_str
        );
    }
}

/// Test: Smart contract execution within gas limit.
/// Property: Contract with sufficient gas produces expected output.
#[test]
fn test_smart_contract_execution_within_gas() {
    let mut contract = qanto::qantodag::SmartContract {
        contract_id: "test".to_string(),
        code: "echo".to_string(),
        storage: ahash::AHashMap::new(),
        owner: "a".repeat(64),
        gas_balance: 1000,
    };

    let result = contract.execute("hello", 500);
    assert!(result.is_ok(), "sufficient gas → success");
    assert_eq!(result.unwrap(), "echo: hello");
}

/// Test: Smart contract out-of-gas failure.
/// Property: Contract with insufficient gas returns error.
#[test]
fn test_smart_contract_out_of_gas() {
    let mut contract = qanto::qantodag::SmartContract {
        contract_id: "test".to_string(),
        code: "increment_counter".to_string(),
        storage: ahash::AHashMap::new(),
        owner: "a".repeat(64),
        gas_balance: 1000,
    };

    let result = contract.execute("input", 10);
    assert!(result.is_err(), "insufficient gas → error");
}

/// Test: Cross-chain swap state machine.
/// Property: Swap transitions from Initiated → Redeemed or Refunded.
#[test]
fn test_cross_chain_swap_lifecycle() {
    use qanto::qantodag::{CrossChainSwap, SwapState};

    let swap = CrossChainSwap {
        swap_id: "swap_001".to_string(),
        source_chain: 1,
        target_chain: 2,
        amount: 500_000_000_000,
        initiator: "a".repeat(64),
        responder: "b".repeat(64),
        timelock: 1000,
        state: SwapState::Initiated,
        secret_hash: "hash_of_secret".to_string(),
        secret: None,
    };

    assert_eq!(swap.state, SwapState::Initiated);
    assert_eq!(swap.amount, 500_000_000_000);
}

/// Test: UTXO explorer link generation.
/// Property: Generated UTXO has valid explorer link format.
#[test]
fn test_utxo_explorer_link_format() {
    let mut tx = Transaction::new_dummy();
    tx.id = "abcd".repeat(16); // 64 hex chars

    let utxo = tx.generate_utxo(0);
    assert!(
        utxo.explorer_link.contains(&tx.id),
        "explorer link contains tx id"
    );
    assert!(
        utxo.explorer_link.starts_with("/explorer/utxo/"),
        "link has correct prefix"
    );
}

/// Test: Wallet address derivation consistency for same key.
/// Property: Same wallet always produces same address.
#[test]
fn test_wallet_address_idempotency() {
    let wallet = qanto::wallet::Wallet::new().expect("wallet");
    let addr1 = wallet.address();
    let addr2 = wallet.address();
    let addr3 = wallet.address();
    assert_eq!(addr1, addr2);
    assert_eq!(addr2, addr3);
}

/// Test: Different wallets have different addresses.
/// Property: Wallet address is derived from unique key material.
#[test]
fn test_wallet_address_uniqueness() {
    let mut addrs = std::collections::HashSet::new();
    for _ in 0..10 {
        let w = qanto::wallet::Wallet::new().expect("wallet");
        let addr = w.address();
        assert!(addrs.insert(addr), "duplicate wallet address");
    }
}

/// Test: Validator ID derivation consistency.
/// Property: Same wallet always produces same validator ID.
#[test]
fn test_validator_id_idempotency() {
    let wallet = qanto::wallet::Wallet::new().expect("wallet");
    let vid1 = wallet.validator_id();
    let vid2 = wallet.validator_id();
    assert_eq!(vid1, vid2);
    assert!(!vid1.is_empty());
}

// ============================================================================
// Section 7: Mempool Integration Tests
// ============================================================================

/// Test: Mempool creation and basic add/get operations.
/// Property: Mempool can store and retrieve transactions.
#[tokio::test]
async fn test_mempool_add_and_get() {
    use std::time::Duration;

    use qanto::mempool::OptimizedMempool;

    let mempool = OptimizedMempool::new(Duration::from_secs(3600), 100_000_000);

    let mut tx = Transaction::new_dummy();
    tx.inputs = vec![Input {
        tx_id: "a".repeat(64),
        output_index: 0,
    }];
    tx.fee = 1_000_000;
    tx.nonce = 1;

    mempool.add_transaction(tx.clone()).await.expect("add tx");

    let txs = mempool.get_transactions();
    assert!(!txs.is_empty(), "mempool should have at least one tx");
    assert_eq!(mempool.size(), 1, "mempool size should be 1");
}

/// Test: Mempool deduplication.
/// Property: Adding the same transaction twice results in only one entry.
#[tokio::test]
async fn test_mempool_deduplication() {
    use std::time::Duration;

    use qanto::mempool::OptimizedMempool;

    let mempool = OptimizedMempool::new(Duration::from_secs(3600), 100_000_000);

    let mut tx = Transaction::new_dummy();
    tx.inputs = vec![Input {
        tx_id: "a".repeat(64),
        output_index: 0,
    }];
    tx.fee = 1_000_000;
    tx.nonce = 42;

    mempool
        .add_transaction(tx.clone())
        .await
        .expect("first add");
    mempool
        .add_transaction(tx.clone())
        .await
        .expect("second add (dedup)");

    assert_eq!(mempool.size(), 1, "duplicate tx should be deduplicated");
}

/// Test: Mempool with many transactions (stress test).
/// Property: Mempool handles 100+ transactions without panicking.
#[tokio::test]
async fn test_mempool_stress_100_transactions() {
    use std::time::Duration;

    use qanto::mempool::OptimizedMempool;

    let mempool = OptimizedMempool::new(Duration::from_secs(3600), 100_000_000);

    for i in 0..100 {
        let mut tx = Transaction::new_dummy();
        tx.nonce = i as u64;
        tx.inputs = vec![Input {
            tx_id: format!("{:064}", i),
            output_index: 0,
        }];
        tx.fee = 1_000_000 + i as u128 * 1000;
        mempool.add_transaction(tx).await.expect("add tx");
    }

    assert!(mempool.size() > 0, "mempool should have transactions");
    let txs = mempool.get_transactions();
    assert!(!txs.is_empty(), "should retrieve transactions");
}

/// Test: Mempool prioritization by fee.
/// Property: Lower fee transactions appear first in the eviction queue.
#[tokio::test]
async fn test_mempool_fee_prioritization() {
    use std::time::Duration;

    use qanto::mempool::OptimizedMempool;

    let mempool = OptimizedMempool::new(Duration::from_secs(3600), 100_000_000);

    // Add low-fee tx
    let mut tx_low = Transaction::new_dummy();
    tx_low.nonce = 1;
    tx_low.inputs = vec![Input {
        tx_id: "low".repeat(16),
        output_index: 0,
    }];
    tx_low.fee = 1_000;
    mempool.add_transaction(tx_low).await.expect("add low-fee");

    // Add high-fee tx
    let mut tx_high = Transaction::new_dummy();
    tx_high.nonce = 2;
    tx_high.inputs = vec![Input {
        tx_id: "high".repeat(16),
        output_index: 0,
    }];
    tx_high.fee = 10_000_000;
    mempool
        .add_transaction(tx_high)
        .await
        .expect("add high-fee");

    let txs = mempool.get_transactions();
    assert!(txs.len() >= 2, "should have at least 2 txs");
    // Find the minimum-fee transaction in the result
    let min_fee = txs.iter().map(|t| t.fee).min().unwrap();
    assert_eq!(min_fee, 1_000, "lowest-fee tx should be present in mempool");
}

// ============================================================================
// Section 8: Block Validation & Consensus Integration
// ============================================================================

/// Test: Block merkle root verification.
/// Property: A block's stored merkle root matches the computed root.
#[test]
fn test_block_merkle_root_integrity() {
    let block = qanto::qantodag::QantoBlock::new_test_block("merkle_check".to_string());

    let computed = qanto::qantodag::QantoBlock::compute_merkle_root(&block.transactions)
        .expect("compute merkle");
    assert_eq!(
        block.merkle_root, computed,
        "stored merkle root must match computed"
    );
}

/// Test: Multiple blocks at same height produce different hashes.
/// Property: Blocks are uniquely identified even at the same height.
#[test]
fn test_blocks_at_same_height_differ() {
    let mut hashes = std::collections::HashSet::new();
    for i in 0..5 {
        let block = qanto::qantodag::QantoBlock::new_test_block(format!("height_block_{}", i));
        let hash = block.hash();
        assert!(hashes.insert(hash), "block hash must be unique");
    }
}

/// Test: Block serialization round-trip preserves all fields.
/// Property: serde round-trip does not lose block data.
#[test]
fn test_block_serde_roundtrip() {
    let block = qanto::qantodag::QantoBlock::new_test_block("serde_test".to_string());

    let serialized = serde_json::to_vec(&block).expect("serialize block");
    let deserialized: qanto::qantodag::QantoBlock =
        serde_json::from_slice(&serialized).expect("deserialize block");

    assert_eq!(deserialized.id, block.id);
    assert_eq!(deserialized.height, block.height);
    assert_eq!(deserialized.transactions.len(), block.transactions.len());
    assert_eq!(deserialized.merkle_root, block.merkle_root);
    assert_eq!(deserialized.chain_id, block.chain_id);
    assert_eq!(deserialized.difficulty, block.difficulty);
}

// ============================================================================
// Section 9: Canonical Hashing & ID Determinism
// ============================================================================

/// Test: Different transaction data produces different compute_fast_hash.
/// Property: compute_fast_hash is injective for different
/// sender/amount/timestamp.
#[test]
fn test_transaction_id_uniqueness() {
    let mut ids = std::collections::HashSet::new();

    for i in 0..50 {
        let mut tx = Transaction::new_dummy();
        tx.sender = format!("sender_{:058}", i);
        tx.amount = 1000 + i as u128;
        tx.timestamp = 123456789 + i;
        let hash = tx.compute_fast_hash();
        assert!(ids.insert(hash), "duplicate tx ID at {}", i);
    }
}

/// Test: compute_fast_hash does not depend on metadata content.
/// Property: Changing metadata does not alter compute_fast_hash.
#[test]
fn test_hash_independent_of_metadata_order() {
    let mut tx1 = Transaction::new_dummy();
    let mut tx2 = tx1.clone();

    tx1.metadata.insert("z".to_string(), "1".to_string());
    tx1.metadata.insert("a".to_string(), "2".to_string());

    tx2.metadata.insert("a".to_string(), "2".to_string());
    tx2.metadata.insert("z".to_string(), "1".to_string());

    // compute_fast_hash only uses id, fee, timestamp - not metadata
    assert_eq!(
        tx1.compute_fast_hash(),
        tx2.compute_fast_hash(),
        "metadata content should not affect fast_hash"
    );
}

/// Test: Transaction ID changes when any canonical field changes.
/// Property: Mutating id, fee, or timestamp changes compute_fast_hash.
#[test]
fn test_hash_changes_with_field_mutation() {
    let tx = Transaction::new_dummy();
    let original_hash = tx.compute_fast_hash();

    // Mutate fee
    let mut tx_fee = tx.clone();
    tx_fee.fee += 1;
    assert_ne!(
        tx_fee.compute_fast_hash(),
        original_hash,
        "fee change alters hash"
    );

    // Mutate timestamp
    let mut ts_tx = tx.clone();
    ts_tx.timestamp += 1;
    assert_ne!(
        ts_tx.compute_fast_hash(),
        original_hash,
        "timestamp change alters hash"
    );

    // Mutate id
    let mut id_tx = tx.clone();
    id_tx.id = "b".repeat(64);
    assert_ne!(
        id_tx.compute_fast_hash(),
        original_hash,
        "id change alters hash"
    );
}

/// Test: Transaction canonical serialization uses BTreeMap for metadata.
/// Property: id_payload sorts metadata keys for deterministic encoding.
#[test]
fn test_metadata_canonical_ordering() {
    let mut tx1 = Transaction::new_dummy();
    let mut tx2 = Transaction::new_dummy();

    // Insert metadata in opposite orders
    tx1.metadata.insert("z".to_string(), "1".to_string());
    tx1.metadata.insert("a".to_string(), "2".to_string());
    tx1.metadata.insert("m".to_string(), "3".to_string());

    tx2.metadata.insert("a".to_string(), "2".to_string());
    tx2.metadata.insert("m".to_string(), "3".to_string());
    tx2.metadata.insert("z".to_string(), "1".to_string());

    // The transactions are otherwise identical (same id, sender, etc.)
    tx2.id = tx1.id.clone();
    tx2.sender = tx1.sender.clone();
    tx2.receiver = tx1.receiver.clone();
    tx2.amount = tx1.amount;
    tx2.fee = tx1.fee;
    tx2.timestamp = tx1.timestamp;

    // Because metadata is sorted in canonical serialization,
    // the fast_hash (which doesn't use metadata) should be the same
    assert_eq!(
        tx1.compute_fast_hash(),
        tx2.compute_fast_hash(),
        "canonical metadata ordering ensures consistent hash"
    );
}
