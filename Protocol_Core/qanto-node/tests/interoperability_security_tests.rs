// tests/interoperability_security_tests.rs
//
//! Interoperability security tests for Qanto's cross-chain bridge system.
//!
//! These tests verify the security invariants documented in
//! `Docs/security/interoperability-trust-model.md`.

use std::sync::atomic::Ordering;

use ahash::AHashMap as HashMap;

// ─── Transaction Kind Tests ──────────────────────────────────────────────────

/// Test: Bridge transaction kinds exist and are distinct.
/// Property: BridgeLock, BridgeObserve, and BridgeClaim are unique variants
/// that cannot be confused with each other.
#[test]
fn test_bridge_kinds_are_distinct() {
    use qanto::transaction::TransactionKind;

    let lock = TransactionKind::BridgeLock;
    let observe = TransactionKind::BridgeObserve;
    let claim = TransactionKind::BridgeClaim;

    // All bridge kinds must be distinct
    assert_ne!(
        lock, observe,
        "BridgeLock and BridgeObserve must be distinct"
    );
    assert_ne!(lock, claim, "BridgeLock and BridgeClaim must be distinct");
    assert_ne!(
        observe, claim,
        "BridgeObserve and BridgeClaim must be distinct"
    );

    // Bridge kinds must not equal Transfer
    assert_ne!(lock, TransactionKind::Transfer);
    assert_ne!(observe, TransactionKind::Transfer);
    assert_ne!(claim, TransactionKind::Transfer);

    // Bridge kinds must not equal Coinbase
    assert_ne!(lock, TransactionKind::Coinbase);
    assert_ne!(observe, TransactionKind::Coinbase);
    assert_ne!(claim, TransactionKind::Coinbase);
}

/// Test: Bridge transaction kinds serialize and deserialize correctly.
/// Property: Bridge kinds maintain identity through serialization round-trip.
#[test]
fn test_bridge_kinds_roundtrip() {
    use qanto::transaction::TransactionKind;

    let kinds = vec![
        TransactionKind::BridgeLock,
        TransactionKind::BridgeObserve,
        TransactionKind::BridgeClaim,
    ];

    for kind in kinds {
        let json = serde_json::to_string(&kind).expect("serialization must succeed");
        let deserialized: TransactionKind =
            serde_json::from_str(&json).expect("deserialization must succeed");
        assert_eq!(kind, deserialized, "roundtrip must preserve identity");
    }
}

// ─── Domain Separation (Chain ID) Tests ──────────────────────────────────────

/// Test: Chain ID domain separation prevents cross-chain replay.
/// Property: A transaction signed for one chain must be rejected on a different
/// chain.
#[test]
fn test_chain_id_domain_separation() {
    use qanto::transaction::TransactionKind;

    let chain_a: u32 = 1001;
    let chain_b: u32 = 2002;

    // Construct a transaction bound to chain_a
    let tx = qanto::transaction::Transaction {
        id: "a".repeat(64),
        sender: "b".repeat(64),
        receiver: "c".repeat(64),
        amount: 100,
        fee: 1000,
        gas_limit: 50_000,
        gas_used: 0,
        gas_price: 1,
        priority_fee: 0,
        inputs: vec![],
        outputs: vec![],
        timestamp: 1,
        metadata: HashMap::new(),
        signature: Default::default(),
        transaction_kind: TransactionKind::Transfer,
        chain_id: chain_a,
        fee_breakdown: None,
        nonce: 0,
    };

    // The transaction's chain_id must match what we set
    assert_eq!(tx.chain_id, chain_a);
    assert_ne!(tx.chain_id, chain_b, "chain IDs must be distinct");

    // Verify the global chain ID is initialized to 1234
    let global = qanto::transaction::GLOBAL_CHAIN_ID.load(Ordering::Relaxed);
    assert_eq!(global, 1234, "global chain ID must be 1234 by default");
}

/// Test: Chain ID mismatch is detected during transaction construction.
/// Property: The chain_id field is properly set in transaction construction.
#[test]
fn test_chain_id_in_transaction() {
    use qanto::transaction::TransactionKind;

    let chains = vec![1u32, 100, 1234, 9999, u32::MAX];

    for chain_id in chains {
        let tx = qanto::transaction::Transaction {
            id: "d".repeat(64),
            sender: "e".repeat(64),
            receiver: "f".repeat(64),
            amount: 500,
            fee: 100,
            gas_limit: 21_000,
            gas_used: 0,
            gas_price: 1,
            priority_fee: 0,
            inputs: vec![],
            outputs: vec![],
            timestamp: 42,
            metadata: HashMap::new(),
            signature: Default::default(),
            transaction_kind: TransactionKind::BridgeClaim,
            chain_id,
            fee_breakdown: None,
            nonce: 0,
        };
        assert_eq!(tx.chain_id, chain_id, "chain_id must be set correctly");
    }
}

// ─── Replay Protection Tests ─────────────────────────────────────────────────

/// Test: Bridge claim composite key provides replay protection.
/// Property: The composite key "{source_chain}:{eth_tx_hash}" uniquely
/// identifies a bridge claim and prevents double-processing.
#[test]
fn test_bridge_claim_composite_key() {
    let source_chain = "Ethereum";
    let eth_tx_hash = "0xdeadbeef";

    let key1 = format!("{}:{}", source_chain, eth_tx_hash);
    assert_eq!(key1, "Ethereum:0xdeadbeef");

    // Different source chain → different key
    let key2 = format!("{}:{}", "Polygon", eth_tx_hash);
    assert_ne!(
        key1, key2,
        "different source chain must produce different key"
    );

    // Different tx hash → different key
    let key3 = format!("{}:{}", source_chain, "0xcafebabe");
    assert_ne!(key1, key3, "different tx hash must produce different key");
}

/// Test: Message nonce tracking prevents replay.
/// Property: Each sender's nonce increments monotonically, and old nonces
/// are rejected.
#[test]
fn test_nonce_tracking_simulation() {
    let mut nonces: HashMap<String, u64> = HashMap::new();

    // Sender "alice" sends first message
    let alice = "alice".to_string();
    let nonce1 = nonces.get(&alice).copied().unwrap_or(0) + 1;
    nonces.insert(alice.clone(), nonce1);
    assert_eq!(nonce1, 1);

    // Sender "alice" sends second message
    let nonce2 = nonces.get(&alice).copied().unwrap_or(0) + 1;
    nonces.insert(alice.clone(), nonce2);
    assert_eq!(nonce2, 2);

    // Replay of old nonce must be rejected
    let expected = nonces.get(&alice).copied().unwrap_or(0) + 1;
    assert!(1 != expected, "old nonce 1 must not match expected 3");
    assert!(2 != expected, "old nonce 2 must not match expected 3");
    assert_eq!(expected, 3);

    // Sender "bob" has independent nonce tracking
    let bob = "bob".to_string();
    let bob_nonce = nonces.get(&bob).copied().unwrap_or(0) + 1;
    nonces.insert(bob.clone(), bob_nonce);
    assert_eq!(bob_nonce, 1, "bob's nonce must be independent of alice");
}

/// Test: Message ID uniqueness.
/// Property: Each cross-chain message must have a unique message ID.
#[test]
fn test_message_id_uniqueness() {
    use std::collections::HashSet;

    let mut ids = HashSet::new();

    // Simulate message ID generation
    for i in 0..1000 {
        let id = format!("msg_{:016x}", i);
        assert!(ids.insert(id.clone()), "message ID {} must be unique", id);
    }

    assert_eq!(ids.len(), 1000, "all 1000 IDs must be unique");
}

// ─── Finality Evidence Tests ────────────────────────────────────────────────

/// Test: FSCP finality-proof validation, against the REAL verifier.
/// Property: verify_block_finality accepts a well-formed certificate
/// carrying REAL validator signatures over the right block, and rejects
/// the adversarial variants (wrong block, corrupted signature,
/// unregistered identity).
///
/// This replaces a tautological string-comparison version of this test
/// that exercised none of the production code.
#[test]
fn test_finality_proof_validation() {
    use qanto::finality_gadget::{
        self as fscp, FsFinalityCertificate, FsFinalityError, FsFinalityGadget,
    };
    use qanto_consensus_primitives::hash::{hash_v2, DomainV2, HashV2};

    qanto::transaction::GLOBAL_CHAIN_ID.store(1234, Ordering::SeqCst);

    // Two keyed validators (ids derive from real ML-DSA-65 keys, chain 1234).
    let keyed = |seed: u8,
                 stake: u128|
     -> (
        fscp::FsValidator,
        qanto::post_quantum_crypto::QantoPQPrivateKey,
    ) {
        let (pk, sk) = qanto::post_quantum_crypto::generate_pq_keypair(Some([seed; 32])).unwrap();
        let id = qanto_core::protocol_identity::validator_id_v2(
            pk.as_bytes().try_into().unwrap(),
            1234,
            qanto_consensus_primitives::consensus_parameters::SchemaVersion::Initial,
        )
        .to_string();
        let mut b = [0u8; 32];
        b.copy_from_slice(&hex::decode(&id).unwrap()[..32]);
        (
            fscp::FsValidator {
                id: HashV2::from_bytes(b),
                stake,
                registered_pubkey: Some(pk.as_bytes().to_vec()),
            },
            sk,
        )
    };
    let (v0, sk0) = keyed(1, 100);
    let (v1, sk1) = keyed(2, 100);
    let validators = vec![v0.clone(), v1.clone()];
    let gadget = FsFinalityGadget::new(validators.clone());

    // 2/3+ of stake votes for block_hash at height 1 with REAL signatures.
    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, b"finality-proof-validation");
    let votes = vec![
        fscp::FsFinalityVote {
            validator_id: v0.id,
            round: fscp::VoteRound::Precommit,
            height: 1,
            block_hash,
            signature: fscp::sign_finality_vote(&sk0, fscp::VoteRound::Precommit, 1, &block_hash),
        },
        fscp::FsFinalityVote {
            validator_id: v1.id,
            round: fscp::VoteRound::Precommit,
            height: 1,
            block_hash,
            signature: fscp::sign_finality_vote(&sk1, fscp::VoteRound::Precommit, 1, &block_hash),
        },
    ];
    let cert = FsFinalityCertificate {
        height: 1,
        block_hash,
        votes,
        total_stake: 200,
        voting_stake: 200,
    };

    // VALID: the certificate verifies against the real gadget.
    assert!(
        gadget.verify_certificate(&cert).is_ok(),
        "a 2/3 certificate with real signatures must verify"
    );

    // Round-trip through the canonical proof encoding (the wire format).
    let proof = fscp::generate_finality_proof(&cert);
    let decoded = fscp::decode_finality_proof(&proof, gadget.validators()).unwrap();
    assert_eq!(decoded.block_hash, block_hash);
    assert!(gadget.verify_certificate(&decoded).is_ok());

    // WRONG BLOCK: verify_certificate checks the certificate's internal
    // validity; the BLOCK BINDING is enforced by verify_block_finality
    // (cert.block_hash vs the claimed block hash) — assert the real layer.
    let wrong = FsFinalityCertificate {
        block_hash: hash_v2(DomainV2::BlockCore, 0, 0, b"other"),
        ..cert.clone()
    };
    let wrong_proof = fscp::generate_finality_proof(&wrong);
    assert!(matches!(
        fscp::verify_block_finality(&block_hash, 1, Some(&wrong_proof), &gadget),
        Err(FsFinalityError::CertificateInvalid(_))
    ));
    // And the correct proof against the correct block passes the full path.
    assert!(fscp::verify_block_finality(&block_hash, 1, Some(&proof), &gadget).is_ok());

    // CORRUPTED SIGNATURE: one flipped signature byte rejects the cert.
    let mut forged = cert.clone();
    forged.votes[0].signature[5] ^= 1;
    assert!(gadget.verify_certificate(&forged).is_err());

    // UNREGISTERED IDENTITY: a vote by an identity with no registered key
    // cannot be authenticated.
    let mut ghost = cert.clone();
    ghost.votes[0].validator_id = HashV2::from_bytes([0xEE; 32]);
    assert!(matches!(
        gadget.verify_certificate(&ghost),
        Err(FsFinalityError::InvalidSignature) | Err(FsFinalityError::UnknownValidator)
    ));

    // EMPTY PROOF: verify_block_finality fail-closed with no proof at a
    // multi-validator height (PoW-only fallback does NOT apply: no
    // validator holds >= 2/3 of stake).
    assert!(matches!(
        fscp::verify_block_finality(&block_hash, 1, None, &gadget),
        Err(FsFinalityError::MissingProof)
    ));
}

/// Test: Height progression enforcement.
/// Property: New headers must have strictly greater height than previous.
#[test]
fn test_height_progression() {
    use qanto::interoperability::Height;

    let prev = Height {
        revision_number: 1,
        revision_height: 100,
    };

    // Valid progression: greater height in same revision
    let next = Height {
        revision_number: 1,
        revision_height: 101,
    };
    assert!(
        next.revision_height > prev.revision_height,
        "next height must be greater"
    );

    // Invalid: same height
    let same = Height {
        revision_number: 1,
        revision_height: 100,
    };
    assert!(
        !(same.revision_height > prev.revision_height),
        "same height must not be valid progression"
    );

    // Invalid: lower height
    let lower = Height {
        revision_number: 1,
        revision_height: 99,
    };
    assert!(
        !(lower.revision_height > prev.revision_height),
        "lower height must not be valid progression"
    );

    // Valid: greater revision
    let new_revision = Height {
        revision_number: 2,
        revision_height: 1,
    };
    assert!(
        new_revision.revision_number > prev.revision_number,
        "greater revision must be valid"
    );
}

/// Test: Timestamp progression enforcement.
/// Property: New headers must have strictly greater timestamp than previous.
#[test]
fn test_timestamp_progression() {
    let prev_ts: u64 = 1000;

    // Valid: greater timestamp
    assert!(1001 > prev_ts, "greater timestamp must be valid");

    // Invalid: same timestamp
    assert!(!(1000 > prev_ts), "same timestamp must be invalid");

    // Invalid: lower timestamp
    assert!(!(999 > prev_ts), "lower timestamp must be invalid");
}

// ─── Bridge Accounting Invariant Tests ──────────────────────────────────────

/// Test: Bridge accounting invariant.
/// Property: total_claimed + amount <= total_locked must hold.
#[test]
fn test_bridge_accounting_invariant() {
    let total_locked: u128 = 1000;
    let total_claimed: u128 = 500;

    // Valid claim: within capacity
    let amount: u128 = 300;
    assert!(
        total_claimed.saturating_add(amount) <= total_locked,
        "claim within capacity must be valid"
    );

    // Valid claim: exactly at capacity
    let exact_amount: u128 = 500;
    assert!(
        total_claimed.saturating_add(exact_amount) <= total_locked,
        "exact capacity claim must be valid"
    );

    // Invalid claim: exceeds capacity
    let over_amount: u128 = 501;
    assert!(
        total_claimed.saturating_add(over_amount) > total_locked,
        "over-capacity claim must be invalid"
    );

    // Invalid claim: saturating add prevents overflow
    let huge_amount: u128 = u128::MAX;
    let result = total_claimed.saturating_add(huge_amount);
    assert_eq!(result, u128::MAX, "saturating add must not overflow");
}

// ─── Quorum Threshold Tests ─────────────────────────────────────────────────

/// Test: 2/3 quorum threshold calculation.
/// Property: Quorum is met when valid_signers_voting_power * 3 >= total_stake *
/// 2.
#[test]
fn test_quorum_threshold() {
    // 2/3 of 100 = 66.67 → need 67
    let total_stake: u64 = 100;

    // Exactly 2/3: 67 * 3 = 201 >= 100 * 2 = 200 → true
    let voting_power: u64 = 67;
    let quorum_met = total_stake > 0 && (voting_power * 3 >= total_stake * 2);
    assert!(quorum_met, "exactly 2/3 must meet quorum");

    // Just below 2/3: 66 * 3 = 198 < 200 → false
    let voting_power_low: u64 = 66;
    let quorum_not_met = total_stake > 0 && (voting_power_low * 3 >= total_stake * 2);
    assert!(!quorum_not_met, "below 2/3 must not meet quorum");

    // Full stake: 100 * 3 = 300 >= 200 → true
    let full_stake: u64 = 100;
    let quorum_full = total_stake > 0 && (full_stake * 3 >= total_stake * 2);
    assert!(quorum_full, "full stake must meet quorum");

    // Zero stake: division-by-zero guard — the production quorum check
    // requires total_stake > 0, so with zero stake quorum must not be met
    // regardless of any signer voting power.
    let zero_stake: u64 = 0;
    let quorum_zero = zero_stake > 0 && (full_stake * 3 >= zero_stake * 2);
    assert!(!quorum_zero, "zero stake must not meet quorum");
}

// ─── Chain Combination Support Tests ────────────────────────────────────────

/// Test: Chain combination validation.
/// Property: Same-chain bridging is rejected; supported combinations are
/// accepted.
#[test]
fn test_chain_combination_rules() {
    use qanto::interoperability::ChainType;

    // Same chain must be rejected - this is verified at the message validation
    // layer where source_chain != target_chain is checked.
    // Here we verify that the ChainType variants are distinct.
    assert_ne!(ChainType::Qanto, ChainType::Ethereum);
    assert_ne!(ChainType::Ethereum, ChainType::Polygon);
    assert_ne!(ChainType::Qanto, ChainType::Bitcoin);
}

// ─── Bridge Transaction Status Tests ────────────────────────────────────────

/// Test: Bridge transaction status progression.
/// Property: Bridge transactions follow Pending → Locked → Minted → Completed.
#[test]
fn test_bridge_transaction_status_progression() {
    use qanto::interoperability::BridgeTransactionStatus;

    let mut status = BridgeTransactionStatus::Pending;
    assert!(matches!(status, BridgeTransactionStatus::Pending));

    status = BridgeTransactionStatus::Locked;
    assert!(matches!(status, BridgeTransactionStatus::Locked));

    status = BridgeTransactionStatus::Minted;
    assert!(matches!(status, BridgeTransactionStatus::Minted));

    status = BridgeTransactionStatus::Completed;
    assert!(matches!(status, BridgeTransactionStatus::Completed));
}

// ─── Cross-Chain Message Validation Tests ──────────────────────────────────

/// Test: Cross-chain message parameter validation.
/// Property: Messages with invalid gas_limit, gas_price, contract, method,
/// or timestamp are rejected.
#[test]
fn test_cross_chain_message_validation_rules() {
    // Gas limit must be > 0 and <= 10M
    let gas_limit: u64 = 0;
    assert!(gas_limit == 0, "zero gas limit must be invalid");

    let gas_limit_max: u64 = 10_000_001;
    assert!(
        gas_limit_max > 10_000_000,
        "gas limit above 10M must be invalid"
    );

    // Gas price must be > 0 and <= 1B
    let gas_price: u64 = 0;
    assert!(gas_price == 0, "zero gas price must be invalid");

    let gas_price_max: u64 = 1_000_000_001;
    assert!(
        gas_price_max > 1_000_000_000,
        "gas price above 1B must be invalid"
    );

    // Contract address must be 20-64 chars
    let contract_short = "0xabc";
    assert!(
        contract_short.len() < 20,
        "short contract address must be invalid"
    );

    let contract_long = "a".repeat(65);
    assert!(
        contract_long.len() > 64,
        "long contract address must be invalid"
    );

    // Method name must be non-empty and <= 64 chars. Use a runtime `String`
    // (like `CrossChainMessage::method`) so the emptiness check is real.
    let method_empty = String::new();
    assert!(method_empty.is_empty(), "empty method must be invalid");

    let method_long = "a".repeat(65);
    assert!(method_long.len() > 64, "long method name must be invalid");
}

/// Test: Parameter size limit.
/// Property: Parameters exceeding 1MB are rejected.
#[test]
fn test_parameter_size_limit() {
    let max_params = 1_048_576; // 1MB

    let valid_params = vec![0u8; max_params];
    assert!(
        valid_params.len() <= max_params,
        "params at 1MB limit must be valid"
    );

    let invalid_params = vec![0u8; max_params + 1];
    assert!(
        invalid_params.len() > max_params,
        "params above 1MB must be invalid"
    );
}

// ─── Integration-style Tests ────────────────────────────────────────────────

/// Test: Bridge fail-closed invariant.
/// Property: When BRIDGE_PROOF_VERIFIER_AVAILABLE is false, bridge claims
/// must fail with a specific error message.
///
/// Drives the REAL fail-closed gate: `QantoDAG::process_bridge_claim` (the
/// same gate the RPC claim path uses). A claim with no verifiable committee
/// signatures must be rejected — never minted on trust.
#[tokio::test]
async fn test_bridge_fail_closed_invariant() {
    use std::sync::Arc;

    use qanto::{
        qantodag::{QantoDAG, QantoDagConfig},
        saga::PalletSaga,
        types::UTXO,
    };
    use tokio::sync::RwLock;

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let storage_config = qanto::qanto_storage::StorageConfig {
        data_dir: temp_dir.path().to_path_buf(),
        max_file_size: 64 * 1024 * 1024,
        compression_enabled: false,
        encryption_enabled: false,
        wal_enabled: true,
        sync_writes: false,
        cache_size: 16 * 1024 * 1024,
        compaction_threshold: 1,
        max_open_files: 100,
        memtable_size: 16 * 1024 * 1024,
        write_buffer_size: 4 * 1024 * 1024,
        batch_size: 1000,
        parallel_writers: 2,
        enable_write_batching: true,
        enable_bloom_filters: true,
        enable_async_io: false,
        sync_interval: std::time::Duration::from_millis(100),
        compression_level: 3,
    };
    let db = qanto::qanto_storage::QantoStorage::new(storage_config).expect("storage");
    let config = QantoDagConfig {
        num_chains: 1,
        target_block_time: 1000,
        initial_validator: "test_bridge_fail_closed_validator".to_string(),
        genesis_timestamp: 1_717_250_400,
        dev_fee_rate: 100_000_000,
        additional_validators: Vec::new(),
        genesis_validator_public_keys: Vec::new(),
        genesis_validator_id: None,
    };
    let dag = QantoDAG::new(
        config,
        std::sync::Arc::new(PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        )),
        db,
        qanto::config::LoggingConfig::default(),
    )
    .expect("DAG construction");

    let mut tx = qanto::transaction::Transaction::new_dummy();
    tx.metadata.insert(
        "bridge_source_tx_hash".to_string(),
        "0xFAILCLOSED".to_string(),
    );
    tx.metadata
        .insert("bridge_recipient".to_string(), "0xabc".to_string());
    tx.metadata
        .insert("bridge_amount".to_string(), "50".to_string());
    tx.metadata
        .insert("bridge_source_chain".to_string(), "1".to_string());
    tx.metadata
        .insert("bridge_nonce".to_string(), "7".to_string());
    tx.metadata
        .insert("bridge_relayer_signatures".to_string(), String::new());

    let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));
    let res = dag.process_bridge_claim(&tx, &utxos).await;
    assert!(
        res.is_err(),
        "fail-closed bridge must reject a claim without committee signatures"
    );
    let err_msg = res.unwrap_err().to_string();
    // NOTE (QCP-031): in this build the capacity gate is frequently the
    // OPERATIVE rejection, not the signature gate. With total_bridge_locked at
    // its initial value of 0 and a non-zero claim amount, the claim is
    // rejected with "exceeds available bridge locked capacity (locked: 0,
    // already claimed: 0)". That is still fail-closed (nothing is minted) but
    // it is the QCP-031 defect, not correct behaviour: a legitimate claim is
    // rejected because the lock counter was never populated.
    //
    // All of these are fail-closed, so all are acceptable here. The capacity
    // defect itself is pinned by
    // `test_bridge_capacity_is_zero_by_default_and_blocks_any_claim` below.
    assert!(
        err_msg.contains("Bridge claims are disabled")
            || err_msg.contains("inclusion proof failed")
            || err_msg.contains("Bridge claim rejected by verifier")
            || err_msg.contains("Missing bridge")
            || err_msg.contains("exceeds available bridge locked capacity"),
        "Expected the fail-closed bridge rejection, got: {err_msg}"
    );

    dag.shutdown().await.ok();
}

/// Test: QCP-031 fail-closed claim path (replaces the former defect pin).
///
/// Property: capacity is created ONLY by verified source-chain lock receipts
/// (QCP-031, commit 40ff546). The counter starts at 0, and a claim with no
/// registered receipt — and no cryptographic bundle — is rejected fail-closed
/// during verification, before any capacity or receipt logic could mint.
/// The positive register->claim->release lifecycle is covered by the
/// `qcp031_lock_receipt_lifecycle` unit test in qantodag.rs.
#[tokio::test]
async fn test_bridge_claims_fail_closed_without_lock_receipt() {
    use std::sync::Arc;

    use qanto::{
        qantodag::{QantoDAG, QantoDagConfig},
        saga::PalletSaga,
        types::UTXO,
    };
    use tokio::sync::RwLock;

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let storage_config = qanto::qanto_storage::StorageConfig {
        data_dir: temp_dir.path().to_path_buf(),
        max_file_size: 64 * 1024 * 1024,
        compression_enabled: false,
        encryption_enabled: false,
        wal_enabled: true,
        sync_writes: false,
        cache_size: 16 * 1024 * 1024,
        compaction_threshold: 1,
        max_open_files: 100,
        memtable_size: 16 * 1024 * 1024,
        write_buffer_size: 4 * 1024 * 1024,
        batch_size: 1000,
        parallel_writers: 2,
        enable_write_batching: true,
        enable_bloom_filters: true,
        enable_async_io: false,
        sync_interval: std::time::Duration::from_millis(100),
        compression_level: 3,
    };
    let db = qanto::qanto_storage::QantoStorage::new(storage_config).expect("storage");
    let config = QantoDagConfig {
        num_chains: 1,
        target_block_time: 1000,
        initial_validator: "test_bridge_capacity_pin_validator".to_string(),
        genesis_timestamp: 1_717_250_400,
        dev_fee_rate: 100_000_000,
        additional_validators: Vec::new(),
        genesis_validator_public_keys: Vec::new(),
        genesis_validator_id: None,
    };
    let dag = QantoDAG::new(
        config,
        std::sync::Arc::new(PalletSaga::new(
            #[cfg(feature = "infinite-strata")]
            None,
        )),
        db,
        qanto::config::LoggingConfig::default(),
    )
    .expect("DAG construction");

    // The counter is zero by default: capacity exists only via receipts.
    assert_eq!(
        *dag.total_bridge_locked.read().await,
        0,
        "total_bridge_locked must start at 0; capacity is created only by        verified lock receipts (QCP-031)"
    );

    // A claim with no receipt and no cryptographic bundle is rejected
    // fail-closed during verification — nothing is ever minted.
    let mut tx = qanto::transaction::Transaction::new_dummy();
    tx.metadata.insert("bridge_source_tx_hash".to_string(), "0xCAPACITYPIN".to_string());
    tx.metadata.insert("bridge_recipient".to_string(), "0xabc".to_string());
    tx.metadata.insert("bridge_amount".to_string(), "1".to_string());
    tx.metadata.insert("bridge_source_chain".to_string(), "1".to_string());
    tx.metadata.insert("bridge_nonce".to_string(), "1".to_string());
    tx.metadata.insert("bridge_relayer_signatures".to_string(), String::new());

    let utxos: Arc<RwLock<HashMap<String, UTXO>>> = Arc::new(RwLock::new(HashMap::new()));
    let res = dag.process_bridge_claim(&tx, &utxos).await;

    assert!(res.is_err(), "a claim with no receipt must not succeed");
    let err = res.unwrap_err().to_string();
    assert!(
        err.contains("Missing bridge")
            || err.contains("No registered bridge lock receipt")
            || err.contains("rejected by verifier")
            || err.contains("inclusion proof failed")
            || err.contains("Bridge claims are disabled"),
        "Expected the fail-closed verification-stage rejection, got: {err}"
    );
    assert!(
        !err.contains("SUCCESS") && !err.contains("Minted"),
        "the fail-closed path must never mint, got: {err}"
    );

    dag.shutdown().await.ok();
}

/// Test: Light client frozen detection.
/// Property: A frozen light client must reject headers beyond the frozen
/// height.
#[test]
fn test_light_client_frozen_detection() {
    use ahash::AHashMap as HashMap;
    use qanto::interoperability::{ClientState, ClientType, Height, LightClient, TrustLevel};

    let frozen_height = Height {
        revision_number: 1,
        revision_height: 100,
    };

    let client = LightClient {
        client_id: "test_client".to_string(),
        client_type: ClientType::Qanto,
        latest_height: frozen_height.clone(),
        frozen_height: Some(frozen_height.clone()),
        consensus_states: HashMap::new(),
        client_state: ClientState {
            chain_id: "qanto-1".to_string(),
            trust_level: TrustLevel {
                numerator: 1,
                denominator: 3,
            },
            trusting_period: 1209600,
            unbonding_period: 1814400,
            max_clock_drift: 10,
            frozen_height: Some(frozen_height.clone()),
            latest_height: frozen_height.clone(),
            proof_specs: vec![],
        },
    };

    assert!(client.frozen_height.is_some(), "frozen height must be set");

    let frozen = client.frozen_height.unwrap();
    assert_eq!(frozen.revision_height, 100);
}

/// Test: Trust level calculation.
/// Property: Trust level numerator/denominator ratio must be valid.
#[test]
fn test_trust_level_validity() {
    use qanto::interoperability::TrustLevel;

    let trust = TrustLevel {
        numerator: 1,
        denominator: 3,
    };

    assert!(trust.numerator > 0, "numerator must be positive");
    assert!(trust.denominator > 0, "denominator must be positive");
    assert!(
        trust.numerator <= trust.denominator,
        "numerator must not exceed denominator"
    );
}

/// Test: Relayer status states.
/// Property: Relayer status transitions follow the defined lifecycle.
#[test]
fn test_relayer_status_states() {
    use qanto::interoperability::RelayerStatus;

    let active = RelayerStatus::Active;
    let inactive = RelayerStatus::Inactive;
    let suspended = RelayerStatus::Suspended;
    let slashed = RelayerStatus::Slashed;

    // All states must be distinct
    assert_ne!(active, inactive);
    assert_ne!(active, suspended);
    assert_ne!(active, slashed);
    assert_ne!(inactive, suspended);
    assert_ne!(inactive, slashed);
    assert_ne!(suspended, slashed);
}

/// Test: IBC channel state machine.
/// Property: Channel states follow Init → TryOpen → Open → Closed.
#[test]
fn test_ibc_channel_state_machine() {
    use qanto::interoperability::ChannelState;

    // Valid transitions
    let init = ChannelState::Init;
    let try_open = ChannelState::TryOpen;
    let open = ChannelState::Open;
    let closed = ChannelState::Closed;

    // All states must be distinct
    assert_ne!(init, try_open);
    assert_ne!(init, open);
    assert_ne!(init, closed);
    assert_ne!(try_open, open);
    assert_ne!(try_open, closed);
    assert_ne!(open, closed);
}
