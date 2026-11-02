//! QCP-021: Delegation Activation (UTXO-escrow).
//!
//! User-approved design (2026-10-12): delegation moves the delegator's coins
//! on-chain to a canonical derived escrow address (treasury pattern, QCP-015
//! §3), and the `delegations` map — which weights leader slots via
//! `get_effective_stake` — is persisted atomically with the applying block.
//! No balance-cache deltas, no accounting fork: a Delegate tx is a transfer
//! with a protocol-derived recipient, so every existing conservation and UTXO
//! rule holds unchanged.
//!
//! Why not dispatch the pre-existing `process_delegate` as-is: it moved
//! balance via an in-memory cache delta with no UTXO effects, while the
//! block-apply path is pure UTXO accounting (every tx's outputs credit
//! unconditionally) — dispatching it would have broken debit/credit
//! conservation, double-counted the coins (spendable UTXOs AND recorded
//! weight), and never survived a restart (`delegations` was a fresh DashMap
//! and blocks are not reloaded from disk).

use my_blockchain::qanto_hash::QantoHasher;

/// First block height at which Delegate-kind transactions are VALID.
/// Blocks below it reject Delegate-kind txs (V2 freeze holds for history);
/// blocks at/above accept them. Historical chains replay byte-identically.
/// Testnet value: reachable within hours at the measured 143 blocks/min.
pub const DELEGATION_ACTIVATION_HEIGHT: u64 = 8_000;

/// Whether Delegate-kind transactions are valid in a block at `height`.
#[inline]
pub fn delegation_active_at(height: u64) -> bool {
    height >= DELEGATION_ACTIVATION_HEIGHT
}

/// DB key prefix for a persisted delegation total:
/// `DELEGATION:<delegator>:<validator>`. The stored value is the ABSOLUTE
/// current delegation (base units) — the last write wins and a restart restore
/// replays the exact totals without needing the blocks.
pub fn delegation_db_key(delegator: &str, validator: &str) -> Vec<u8> {
    format!("DELEGATION:{delegator}:{validator}").into_bytes()
}

/// Human-readable prefix of [`delegation_db_key`] keys, for startup scans.
pub const DELEGATION_DB_PREFIX: &str = "DELEGATION:";

/// Derive the canonical delegation-escrow address for a
/// (delegator, validator) pair on a network (QCP-021 §2.1).
///
/// Treasury pattern (QCP-015 §3): a domain-separated QantoHasher preimage
/// binding the identity scheme version, network chain id, signature suite,
/// and BOTH parties' 32-byte account addresses. Per-pair escrow: the escrow
/// UTXO balance IS the delegation amount, queryable via `/address`, and the
/// address can never collide with key-derived accounts (those hash 1952-byte
/// ML-DSA-65 public keys under different length metadata).
pub fn delegation_escrow_address_v2(
    network_chain_id: u32,
    delegator: &str,
    validator: &str,
) -> Result<String, String> {
    let delegator_bytes = decode_account_32(delegator)?;
    let validator_bytes = decode_account_32(validator)?;
    let mut hasher = QantoHasher::new();
    hasher.update(b"QANTO\0DELEGATE\0");
    hasher.update(2u16.to_be_bytes()); // identity scheme version (v2)
    hasher.update(network_chain_id.to_be_bytes());
    hasher.update(0x0201u16.to_be_bytes()); // ML-DSA-65 suite id
    hasher.update(delegator_bytes);
    hasher.update(validator_bytes);
    let bytes: [u8; 32] = hasher.finalize();
    Ok(hex::encode(bytes))
}

/// Decode a 64-char hex account address into its 32 bytes.
fn decode_account_32(address: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(address)
        .map_err(|e| format!("delegation escrow: account address is not hex: {e}"))?;
    if bytes.len() != 32 {
        return Err(format!(
            "delegation escrow: account address must be 32 bytes (64 hex chars), got {} bytes",
            bytes.len()
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// QCP-021 §2.5 fail-closed Delegate-tx shape validation, extracted as a
/// pure function so both the block gate and tests exercise the same rule.
///
/// Returns Ok(()) when the tx is a well-formed Delegate/Undelegate for a
/// block at `height` on `chain_id`; Err(reason) otherwise. Pure function of
/// the tx + height: every node derives the same verdict from the same bytes.
pub fn validate_delegate_tx_shape(
    tx: &crate::transaction::Transaction,
    height: u64,
) -> Result<(), String> {
    // Activation height gate: below it the V2 freeze holds unchanged.
    if !delegation_active_at(height) {
        return Err(format!(
            "Delegate tx {} is invalid below the delegation activation height {} (block height \
             {height})",
            tx.id, DELEGATION_ACTIVATION_HEIGHT
        ));
    }
    let validator = tx
        .metadata
        .get("validator")
        .ok_or_else(|| format!("Delegate tx {} carries no validator target", tx.id))?;
    let undelegate = tx
        .metadata
        .get("undelegate")
        .map(|v| v == "true")
        .unwrap_or(false);
    // CHAIN-ID SOURCE (live-caught 2026-10-13): the escrow MUST be derived
    // from the tx's OWN network chain id — the same field the builder used
    // and part of the signed payload — NOT the block's chain_id, which is
    // the chain INDEX (0 on a single-chain node) rather than the network id
    // (1234). Deriving from the block field made every node reject the
    // first live delegate tx: the tx paid escrow-for-1234, the gate
    // demanded escrow-for-0.
    let escrow = delegation_escrow_address_v2(tx.chain_id, &tx.sender, validator)?;
    if undelegate {
        // Coins return to the delegator: first output pays tx.amount to the
        // sender. The UTXO-level ownership rule (verify_single_transaction)
        // requires every INPUT to be escrow-owned, and the fee is consumed
        // from the escrow's coins, so the escrow balance delta is exactly
        // -(amount + fee) — the delegation weight decrements by the SAME
        // value (see the apply path), keeping weight == escrow balance.
        // Every LATER output must return the change to the ESCROW: paying
        // it anywhere else would leak escrowed coins without decrementing
        // the weight.
        let first = tx
            .outputs
            .first()
            .ok_or_else(|| format!("Undelegate tx {} has no outputs", tx.id))?;
        if first.address != tx.sender || first.amount != tx.amount {
            return Err(format!(
                "Undelegate tx {} must pay {} back to the delegator, got {} -> {}",
                tx.id, tx.amount, first.amount, first.address
            ));
        }
        for (i, o) in tx.outputs.iter().enumerate().skip(1) {
            if o.address != escrow {
                return Err(format!(
                    "Undelegate tx {} output {i} must return change to the escrow {escrow}, got \
                     {} -> {}",
                    tx.id, o.amount, o.address
                ));
            }
        }
    } else {
        // Delegate: the escrow must receive exactly tx.amount.
        let escrow_output = tx
            .outputs
            .iter()
            .find(|o| o.address == escrow)
            .ok_or_else(|| {
                format!(
                    "Delegate tx {} pays no output to the canonical escrow {escrow}",
                    tx.id
                )
            })?;
        if escrow_output.amount != tx.amount {
            return Err(format!(
                "Delegate tx {} escrow output is {}, expected {}",
                tx.id, escrow_output.amount, tx.amount
            ));
        }
    }
    Ok(())
}

/// Persisted delegation totals: `((delegator, validator), amount)`.
pub type PersistedDelegationTotals = Vec<((String, String), u128)>;

/// Load all persisted delegation totals into a map (QCP-021 §2.6).
///
/// Mirrors `load_persisted_utxos`: scans `DELEGATION:` keys and decodes the
/// absolute 16-byte big-endian totals. A malformed entry fails the load
/// (fail-closed: an unexplained delegation state must not boot into a
/// silently-wrong schedule).
pub fn load_persisted_delegations(
    db: &qanto_core::qanto_storage::QantoStorage,
) -> Result<PersistedDelegationTotals, String> {
    let prefix = DELEGATION_DB_PREFIX.as_bytes().to_vec();
    let keys = db
        .keys_with_prefix(&prefix)
        .map_err(|e| format!("delegation restore: storage scan failed: {e}"))?;
    let mut out = Vec::with_capacity(keys.len());
    for key in keys {
        let text = String::from_utf8(key[prefix.len()..].to_vec())
            .map_err(|_| "delegation restore: key suffix is not UTF-8".to_string())?;
        let (delegator, validator) = text
            .split_once(':')
            .ok_or_else(|| format!("delegation restore: malformed key suffix {text:?}"))?;
        let raw = db
            .get(&key)
            .map_err(|e| format!("delegation restore: read failed: {e}"))?
            .ok_or_else(|| format!("delegation restore: key exists but value missing: {text}"))?;
        if raw.len() != 16 {
            return Err(format!(
                "delegation restore: value for {text} is {} bytes, expected 16",
                raw.len()
            ));
        }
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&raw);
        let total = u128::from_be_bytes(bytes);
        if total > 0 {
            out.push(((delegator.to_string(), validator.to_string()), total));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escrow_derivation_is_deterministic() {
        let a = delegation_escrow_address_v2(1234, &"11".repeat(32), &"22".repeat(32)).unwrap();
        let b = delegation_escrow_address_v2(1234, &"11".repeat(32), &"22".repeat(32)).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.len(), 64);
    }

    #[test]
    fn escrow_binds_chain_parties_and_direction() {
        let base = delegation_escrow_address_v2(1234, &"11".repeat(32), &"22".repeat(32)).unwrap();
        // chain differs
        assert_ne!(
            base,
            delegation_escrow_address_v2(9999, &"11".repeat(32), &"22".repeat(32)).unwrap()
        );
        // delegator differs
        assert_ne!(
            base,
            delegation_escrow_address_v2(1234, &"33".repeat(32), &"22".repeat(32)).unwrap()
        );
        // validator differs
        assert_ne!(
            base,
            delegation_escrow_address_v2(1234, &"11".repeat(32), &"33".repeat(32)).unwrap()
        );
        // direction matters: A->B != B->A
        let flipped =
            delegation_escrow_address_v2(1234, &"22".repeat(32), &"11".repeat(32)).unwrap();
        assert_ne!(base, flipped);
    }

    #[test]
    fn escrow_rejects_malformed_addresses() {
        assert!(delegation_escrow_address_v2(1234, "zz", &"22".repeat(32)).is_err());
        assert!(delegation_escrow_address_v2(1234, &"11".repeat(31), &"22".repeat(32)).is_err());
    }

    fn sample_delegate_tx(
        undelegate: bool,
        escrow_amount: u128,
    ) -> crate::transaction::Transaction {
        let delegator = "ab".repeat(32);
        let validator = "cd".repeat(32);
        let escrow = delegation_escrow_address_v2(1234, &delegator, &validator).unwrap();
        let first = if undelegate {
            // coins back to the delegator
            crate::transaction::Output {
                address: delegator.clone(),
                amount: escrow_amount,
                homomorphic_encrypted: crate::types::HomomorphicEncrypted::default(),
            }
        } else {
            crate::transaction::Output {
                address: escrow,
                amount: escrow_amount,
                homomorphic_encrypted: crate::types::HomomorphicEncrypted::default(),
            }
        };
        let mut metadata = ahash::AHashMap::new();
        metadata.insert("validator".to_string(), validator);
        if undelegate {
            metadata.insert("undelegate".to_string(), "true".to_string());
        }
        crate::transaction::Transaction {
            id: "dd".repeat(32),
            sender: delegator,
            receiver: "ee".repeat(32),
            amount: escrow_amount,
            fee: 1,
            gas_limit: 0,
            gas_used: 0,
            gas_price: 1,
            priority_fee: 0,
            inputs: vec![crate::transaction::Input {
                tx_id: "ff".repeat(32),
                output_index: 0,
            }],
            outputs: vec![first],
            timestamp: 1,
            metadata,
            signature: Default::default(),
            transaction_kind: crate::transaction::TransactionKind::Delegate,
            chain_id: 1234,
            fee_breakdown: None,
            nonce: 0,
        }
    }

    #[test]
    fn delegate_shape_accepted_above_activation_height() {
        let tx = sample_delegate_tx(false, 500);
        assert!(validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).is_ok());
        assert!(validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT + 5_000).is_ok());
    }

    #[test]
    fn delegate_shape_rejected_below_activation_height() {
        let tx = sample_delegate_tx(false, 500);
        // below the gate: the V2 freeze holds — same tx, height 19,999
        let err = validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT - 1).unwrap_err();
        assert!(err.contains("activation height"), "{err}");
    }

    #[test]
    fn delegate_escrow_amount_mismatch_rejected() {
        let mut tx = sample_delegate_tx(false, 500);
        // escrow output underpays vs tx.amount
        tx.outputs[0].amount = 499;
        let err = validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).unwrap_err();
        assert!(err.contains("escrow output is"), "{err}");
    }

    #[test]
    fn delegate_escrow_wrong_address_rejected() {
        let mut tx = sample_delegate_tx(false, 500);
        tx.outputs[0].address = "99".repeat(32);
        let err = validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).unwrap_err();
        assert!(err.contains("canonical escrow"), "{err}");
    }

    #[test]
    fn undelegate_pays_delegator_or_rejected() {
        let tx = sample_delegate_tx(true, 500);
        assert!(validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).is_ok());
        // misdirected undelegate (coins to a third party) is rejected
        let mut bad = sample_delegate_tx(true, 500);
        bad.outputs[0].address = "77".repeat(32);
        assert!(validate_delegate_tx_shape(&bad, DELEGATION_ACTIVATION_HEIGHT).is_err());
    }

    #[test]
    fn undelegate_change_must_return_to_escrow() {
        // Live-caught accounting rule (2026-10-13): an undelegate's change
        // output must go BACK to the escrow. A change output to any other
        // address would leak escrowed coins without decrementing the weight
        // by the same amount — weight and coins would diverge.
        let mut tx = sample_delegate_tx(true, 500);
        // add a change output to a third party
        tx.outputs.push(crate::transaction::Output {
            address: "77".repeat(32),
            amount: 250,
            homomorphic_encrypted: crate::types::HomomorphicEncrypted::default(),
        });
        let err = validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).unwrap_err();
        assert!(err.contains("return change to the escrow"), "{err}");
        // the same output to the escrow is accepted
        let escrow = delegation_escrow_address_v2(1234, &tx.sender, &"cd".repeat(32)).unwrap();
        tx.outputs[1].address = escrow;
        assert!(validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).is_ok());
    }

    #[test]
    fn delegate_without_validator_metadata_rejected() {
        let mut tx = sample_delegate_tx(false, 500);
        tx.metadata.remove("validator");
        let err = validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).unwrap_err();
        assert!(err.contains("no validator target"), "{err}");
    }

    #[test]
    fn escrow_is_derived_from_the_tx_chain_id() {
        // The escrow the gate derives MUST come from the tx's own (signed)
        // chain id — the live bug: /delegate derived escrow-for-1234 while
        // the block gate used the block's chain INDEX (0), so the same tx
        // paid one escrow and was checked against another. The tx's chain
        // id is the single source of truth on BOTH sides now.
        let tx = sample_delegate_tx(false, 500);
        assert_eq!(tx.chain_id, 1234);
        assert!(validate_delegate_tx_shape(&tx, DELEGATION_ACTIVATION_HEIGHT).is_ok());
        // A tx that (somehow) paid the escrow for a different chain id
        // than its own must fail: rebuild the fixture's escrow for 9999.
        let mut wrong_chain = sample_delegate_tx(false, 500);
        wrong_chain.chain_id = 9999; // escrow output still 1234-derived
        let err =
            validate_delegate_tx_shape(&wrong_chain, DELEGATION_ACTIVATION_HEIGHT).unwrap_err();
        assert!(
            err.contains("pays no output to the canonical escrow"),
            "{err}"
        );
    }

    #[test]
    fn activation_height_gate_matches_treasury_pattern() {
        assert!(!delegation_active_at(DELEGATION_ACTIVATION_HEIGHT - 1));
        assert!(delegation_active_at(DELEGATION_ACTIVATION_HEIGHT));
    }

    #[test]
    fn persisted_delegation_round_trips_through_storage() {
        // Write absolute totals through a real QantoStorage, then load them
        // back — the exact restart path. A zero total deletes its key (the
        // map stays clean), and the loader skips nothing silently.
        let dir = std::env::temp_dir().join(format!(
            "qcp021-delegation-roundtrip-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let storage_config = qanto_core::qanto_storage::StorageConfig {
            data_dir: dir.join("db"),
            encryption_enabled: false,
            enable_async_io: false,
            ..Default::default()
        };
        let db = qanto_core::qanto_storage::QantoStorage::new(storage_config)
            .expect("open test storage");
        let mut batch = qanto_core::qanto_storage::WriteBatch::new();
        batch.put(
            delegation_db_key(&"ab".repeat(32), &"cd".repeat(32)),
            500u128.to_be_bytes().to_vec(),
        );
        batch.put(
            delegation_db_key(&"ab".repeat(32), &"ef".repeat(32)),
            7u128.to_be_bytes().to_vec(),
        );
        batch.delete(delegation_db_key(&"ab".repeat(32), &"00".repeat(32)));
        db.write_batch(batch).expect("write delegation batch");
        let loaded = load_persisted_delegations(&db).expect("load persisted delegations");
        let mut map: std::collections::HashMap<(String, String), u128> =
            loaded.into_iter().collect();
        assert_eq!(map.remove(&("ab".repeat(32), "cd".repeat(32))), Some(500));
        assert_eq!(map.remove(&("ab".repeat(32), "ef".repeat(32))), Some(7));
        assert!(map.is_empty(), "no extra entries: {map:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn db_keys_are_parseable_and_unique() {
        let k = delegation_db_key("a", "b");
        assert!(k.starts_with(DELEGATION_DB_PREFIX.as_bytes()));
        assert_ne!(k, delegation_db_key("b", "a"));
        let s = String::from_utf8(k).unwrap();
        let rest = s.strip_prefix(DELEGATION_DB_PREFIX).unwrap();
        let (d, v) = rest.split_once(':').unwrap();
        assert_eq!((d, v), ("a", "b"));
    }
}
