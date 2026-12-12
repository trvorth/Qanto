//! Release submission to the BSC `QantoBridge` (QCP-034, Option A).
//!
//! Pipeline: compute the canonical release digest -> collect a threshold of
//! committee secp256k1 signatures -> ABI-encode the `release(...)` calldata ->
//! sign and broadcast an EIP-1559 transaction. The on-chain verifier
//! (`QantoBridge._requireCommitteeSignatures` → OpenZeppelin ECDSA → the
//! `ecrecover` precompile) accepts ONLY 65-byte signatures whose recovery
//! byte is the LEGACY convention v ∈ {27, 28} — verified empirically against
//! the precompile (v=0/1 return empty; v=27/28 recover) and against the real
//! `QantoBridge.release` (v=0/1 revert `InvalidSignature`; v=27/28 reach the
//! capacity check). `sign_compact` therefore emits v ∈ {27, 28}.
//!
//! The EIP-1559 typed transaction is a DIFFERENT representation: its signed
//! field list ends `[chain_id, nonce, max_priority_fee, max_fee, gas, to,
//! value, data, access_list, y_parity, r, s]` with y_parity ∈ {0, 1} (EIP-1559
//! spec, not 27/28), and the RLP encoding must be CANONICAL: a single byte
//! < 0x80 encodes as itself, integer zero encodes as the empty string `0x80`,
//! and nothing carries a redundant length header. All three rules were
//! verified against a live anvil node: the pre-fix encodings were rejected
//! with `-32602 Failed to decode transaction`; the corrected tx decodes and is
//! accepted into balance checking.
//!
//! Recovery uses k256's `recover_from_prehash` over the raw 32-byte digest
//! (the digest is already a keccak prehash, so no double hashing).

use k256::ecdsa::signature::hazmat::PrehashSigner;
use k256::ecdsa::{RecoveryId, Signature, SigningKey, VerifyingKey};
use sha3::{Digest, Keccak256};
use std::fmt::Write as _;

fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut h = Keccak256::new();
    h.update(data);
    h.finalize().into()
}

fn word_address(a: &[u8; 20]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(a);
    w
}
fn word_u64(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..].copy_from_slice(&v.to_be_bytes());
    w
}
fn word_u128(v: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..].copy_from_slice(&v.to_be_bytes());
    w
}

/// `release(address,address,uint256,bytes32,uint256,bytes[])` selector
/// (keccak256 of the canonical signature; pinned by the Foundry ground test).
const RELEASE_SELECTOR: [u8; 4] = [0xd1, 0x72, 0xb2, 0xb5];

/// The contract requires exactly 65-byte signatures
/// (`QantoBridge.sol`: `if (signature.length != 65) revert InvalidSignature()`).
const SIGNATURE_LEN: usize = 65;

/// ABI-encode `release(token,recipient,amount,sourceTxHash,nonce,bytes[])`.
///
/// Every signature must be exactly [`SIGNATURE_LEN`] bytes: the on-chain
/// verifier reverts on any other length, so a shorter/longer (e.g. 64-byte
/// ERC-2098) signature would produce a well-formed transaction that always
/// wastes its gas. Rejected here, loudly, instead.
pub fn build_release_calldata(
    token: &[u8; 20],
    recipient: &[u8; 20],
    amount: u128,
    source_tx_hash: &[u8; 32],
    nonce: u64,
    sigs: &[Vec<u8>],
) -> Result<Vec<u8>, String> {
    for (i, sig) in sigs.iter().enumerate() {
        if sig.len() != SIGNATURE_LEN {
            return Err(format!(
                "committee signature {i} is {} bytes; the bridge verifier requires exactly \
                 {SIGNATURE_LEN} (r||s||v with v in {{27,28}})",
                sig.len()
            ));
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(&RELEASE_SELECTOR);
    out.extend_from_slice(&word_address(token));
    out.extend_from_slice(&word_address(recipient));
    out.extend_from_slice(&word_u128(amount));
    out.extend_from_slice(source_tx_hash);
    out.extend_from_slice(&word_u64(nonce));
    // Offset to the dynamic bytes[] array (6 head words = 192).
    out.extend_from_slice(&word_u64(6 * 32));

    let n = sigs.len();
    let elem_sizes: Vec<usize> = sigs.iter().map(|s| 32 + s.len().div_ceil(32) * 32).collect();
    out.extend_from_slice(&word_u64(n as u64)); // array length
    // Element offsets, relative to just past the length word.
    let mut running = 32 * n;
    for size in &elem_sizes {
        out.extend_from_slice(&word_u64(running as u64));
        running += size;
    }
    for sig in sigs {
        out.extend_from_slice(&word_u64(sig.len() as u64));
        let rem = sig.len() % 32;
        out.extend_from_slice(sig);
        if rem != 0 {
            out.extend(std::iter::repeat_n(0u8, 32 - rem));
        }
    }
    Ok(out)
}

/// secp256r1 — no, secp256k1 group order / 2, for the low-s invariant assert.
const SECP_N_HALF: [u8; 32] = [
    0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0x5d, 0x57, 0x6e, 0x73, 0x57, 0xa4, 0x50, 0x1d, 0xdf, 0xe9, 0x2f, 0x46, 0x68, 0x1b, 0x20, 0xa0,
];

/// Sign `digest`, returning (r, s, y_parity) with y_parity ∈ {0, 1}.
///
/// k256 0.13 normalizes signatures to low-s and adjusts the recovery parity
/// itself (verified against 0.13.4: `sign_prehash` always yields low-s and
/// `is_x_reduced() == false`), so no retry loop is needed — the earlier
/// "retry on high-s" loop was unreachable dead code. The invariant is asserted
/// so a future k256 behavior change fails loudly instead of silently emitting
/// malleable signatures.
fn sign_normalized(key: &SigningKey, digest: &[u8; 32]) -> ([u8; 32], [u8; 32], u8) {
    let (sig, recid) = key.sign_prehash(digest).expect("signing failed");
    let s: [u8; 32] = sig.s().to_bytes().into();
    let r: [u8; 32] = sig.r().to_bytes().into();
    debug_assert!(
        s <= SECP_N_HALF && !recid.is_x_reduced(),
        "k256 low-s normalization invariant changed"
    );
    (r, s, recid.is_y_odd() as u8)
}

/// Sign the 32-byte digest with a committee key; returns the compact 65-byte
/// `r || s || v` form with v ∈ {27, 28} — the representation the bridge
/// contract's ecrecover-based verifier accepts.
pub fn sign_compact(key: &SigningKey, digest: &[u8; 32]) -> [u8; 65] {
    let (r, s, y_parity) = sign_normalized(key, digest);
    let mut out = [0u8; 65];
    out[..32].copy_from_slice(&r);
    out[32..64].copy_from_slice(&s);
    out[64] = 27 + y_parity;
    out
}

/// Recover the signer of a 65-byte committee signature.
///
/// Only the legacy v ∈ {27, 28} convention is accepted — the same bytes the
/// on-chain verifier accepts. Compact v ∈ {0, 1} (and any other byte) is
/// rejected HERE too, so the local pre-flight check cannot accept a set the
/// chain would revert.
fn recover_address(digest: &[u8; 32], sig65: &[u8]) -> Option<[u8; 20]> {
    if sig65.len() != SIGNATURE_LEN {
        return None;
    }
    let v = sig65[64];
    if v != 27 && v != 28 {
        return None;
    }
    let mut rs = [0u8; 64];
    rs.copy_from_slice(&sig65[..64]);
    let sig = Signature::from_slice(&rs).ok()?;
    let recid = RecoveryId::from_byte(v - 27)?;
    let vk = VerifyingKey::recover_from_prehash(digest, &sig, recid).ok()?;
    let point = vk.to_encoded_point(false);
    let h = keccak256(&point.as_bytes()[1..]);
    let mut addr = [0u8; 20];
    addr.copy_from_slice(&h[12..]);
    Some(addr)
}

/// Mirror of `QantoBridge._requireCommitteeSignatures`: every signature must be
/// a distinct valid committee member (65 bytes, v ∈ {27,28}), and there must be
/// at least `threshold`. Any invalid/unknown/duplicate signature would make the
/// contract revert, so the whole set is rejected here.
pub fn verify_threshold(
    digest: &[u8; 32],
    committee: &[[u8; 20]],
    sigs: &[Vec<u8>],
    threshold: usize,
) -> bool {
    if sigs.len() < threshold {
        return false;
    }
    let mut seen: Vec<[u8; 20]> = Vec::new();
    for sig in sigs {
        let Some(addr) = recover_address(digest, sig) else {
            return false;
        };
        if !committee.contains(&addr) {
            return false;
        }
        if seen.contains(&addr) {
            return false;
        }
        seen.push(addr);
    }
    seen.len() >= threshold
}

// ─── EIP-1559 transaction building (canonical RLP) ───────────────────────

/// Canonical RLP encoding of a byte string.
///
/// - empty string → `0x80`
/// - single byte < 0x80 → the byte itself (NOT a length-prefixed string)
/// - ≤ 55 bytes → `0x80 + len || bytes`
/// - longer → `0xb7 + len(len) || len || bytes`
fn rlp_bytes(b: &[u8]) -> Vec<u8> {
    if b.is_empty() {
        return vec![0x80];
    }
    if b.len() == 1 && b[0] < 0x80 {
        return b.to_vec();
    }
    if b.len() <= 55 {
        let mut out = Vec::with_capacity(1 + b.len());
        out.push(0x80 + b.len() as u8);
        out.extend_from_slice(b);
        return out;
    }
    let len = b.len();
    let mut lb = (len as u64).to_be_bytes().to_vec();
    while lb.first() == Some(&0) {
        lb.remove(0);
    }
    let n = lb.len();
    let mut out = Vec::with_capacity(1 + n + len);
    out.push(0xb7 + n as u8);
    out.extend_from_slice(&lb);
    out.extend_from_slice(b);
    out
}

/// Canonical RLP encoding of a big-endian unsigned integer: strip ALL leading
/// zero bytes; an integer of value zero is the empty string (`0x80`).
fn rlp_uint(be: &[u8]) -> Vec<u8> {
    let mut start = 0;
    while start < be.len() && be[start] == 0 {
        start += 1;
    }
    if start == be.len() {
        return vec![0x80];
    }
    rlp_bytes(&be[start..])
}

fn rlp_list(items: &[Vec<u8>]) -> Vec<u8> {
    let payload: Vec<u8> = items.concat();
    if payload.len() <= 55 {
        let mut out = Vec::with_capacity(1 + payload.len());
        out.push(0xc0 + payload.len() as u8);
        out.extend_from_slice(&payload);
        return out;
    }
    let len = payload.len();
    let mut lb = (len as u64).to_be_bytes().to_vec();
    while lb.first() == Some(&0) {
        lb.remove(0);
    }
    let n = lb.len();
    let mut out = Vec::with_capacity(1 + n + payload.len());
    out.push(0xf7 + n as u8);
    out.extend_from_slice(&lb);
    out.extend_from_slice(&payload);
    out
}

fn be256(v: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..].copy_from_slice(&v.to_be_bytes());
    w
}

/// Build + sign an EIP-1559 transaction. Returns the raw signed tx bytes
/// (typed transaction, 0x02 prefix).
///
/// The signed field list ends `[chain_id, nonce, max_priority_fee, max_fee,
/// gas, to, value, data, access_list, y_parity, r, s]` — y_parity BEFORE r/s,
/// per EIP-1559. The y_parity field is 0/1 here (typed-tx representation);
/// only the compact committee-signature form uses 27/28.
#[allow(
    clippy::too_many_arguments,
    reason = "primitive-layer API mirroring the EIP-1559 field list; a config struct would obscure the wire mapping this module exists to get byte-exact"
)]
pub fn sign_eip1559(
    key: &SigningKey,
    chain_id: u64,
    nonce: u64,
    gas: u64,
    to: &[u8; 20],
    value: u128,
    data: &[u8],
    max_priority_fee_per_gas: u128,
    max_fee_per_gas: u128,
) -> Vec<u8> {
    let fields: Vec<Vec<u8>> = vec![
        rlp_uint(&chain_id.to_be_bytes()),
        rlp_uint(&nonce.to_be_bytes()),
        rlp_uint(&be256(max_priority_fee_per_gas)),
        rlp_uint(&be256(max_fee_per_gas)),
        rlp_uint(&gas.to_be_bytes()),
        rlp_bytes(to), // address as a 20-byte string
        rlp_uint(&be256(value)),
        rlp_bytes(data),
        rlp_list(&[]), // empty access list = 0xc0
    ];

    let mut signing_payload = vec![2u8];
    signing_payload.extend_from_slice(&rlp_list(&fields));
    let signing_hash = keccak256(&signing_payload);

    let (r, s, y_parity) = sign_normalized(key, &signing_hash);
    let mut final_fields = fields;
    final_fields.push(rlp_uint(&[y_parity])); // y_parity BEFORE r,s (EIP-1559)
    final_fields.push(rlp_uint(&r));
    final_fields.push(rlp_uint(&s));

    let mut out = vec![2u8];
    out.extend_from_slice(&rlp_list(&final_fields));
    out
}

/// Submit a raw signed transaction via `eth_sendRawTransaction`.
///
/// Hardened after review: bounded timeouts (a hung endpoint must not stall the
/// release path forever), JSON-RPC shapes handled honestly (`"error": null` is
/// SUCCESS; a missing/non-string result is an ERROR, never an empty hash), and
/// error strings that never echo the RPC URL (BSC provider URLs commonly embed
/// API keys — reqwest's error Display appends the full URL, so it is not
/// propagated). The signing key never touches this path: only the already-
/// signed raw tx travels in the request body.
pub async fn submit_raw(rpc_url: &str, raw_tx: &[u8]) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| format!("rpc client build failed: {e}"))?;
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "eth_sendRawTransaction",
        "params": [format!("0x{}", hex_encode(raw_tx))],
        "id": 1
    });
    let resp = client
        .post(rpc_url)
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            format!(
                "rpc transport error (status {:?}); endpoint redacted",
                e.status()
            )
        })?;
    let status = resp.status();
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|_| format!("rpc response was not valid JSON (http {status})"))?;
    // A JSON-RPC body may carry `"error": null` on success — only a NON-null
    // error is a failure.
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(format!("rpc error: {err}"));
    }
    match v.get("result").and_then(|r| r.as_str()) {
        Some(hash) if !hash.is_empty() => Ok(hash.to_string()),
        // A missing or non-string result on an error-free body is a malformed
        // response, NOT a success with an empty tx hash.
        _ => Err(format!("rpc response carried no transaction hash (http {status})")),
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Pinned ground truth: the `release(...)` calldata for the fixture inputs
/// below, generated by `abi.encodeWithSelector` in the Solidity Foundry test
/// (`ReleaseCalldataGroundTest`) and byte-for-byte cross-checked against
/// ethers v6 `AbiCoder` (review, finding 16). Inlined rather than
/// `include_str!`-ed because the previous `tests/data/` path matched the
/// repo-wide `data/` gitignore rule — a fresh clone could not compile.
#[cfg(test)]
const RELEASE_CD3_EXPECTED_HEX: &str = "d172b2b50000000000000000000000002e234dae75c793f67a35089c9d99245e1c58470b0000000000000000000000000000000000000000000000000000000000000b0b000000000000000000000000000000000000000000000000000000003b9aca00009fa3ece370b5b70296b3c48adf33d148202f1e9b2f2b329ebf8370d10fdf90000000000000000000000000000000000000000000000000000000000000000700000000000000000000000000000000000000000000000000000000000000c00000000000000000000000000000000000000000000000000000000000000003000000000000000000000000000000000000000000000000000000000000006000000000000000000000000000000000000000000000000000000000000000e00000000000000000000000000000000000000000000000000000000000000160000000000000000000000000000000000000000000000000000000000000004111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000411111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000041111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111111200000000000000000000000000000000000000000000000000000000000000";

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes20(s: &str) -> [u8; 20] {
        let s = s.trim_start_matches("0x");
        let mut out = [0u8; 20];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }
    fn hex_to_bytes32(s: &str) -> [u8; 32] {
        let s = s.trim_start_matches("0x");
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }
    fn sk(seed: u8) -> SigningKey {
        let mut k = [0u8; 32];
        k[0] = seed;
        SigningKey::from_slice(&k).unwrap()
    }
    fn addr_of(key: &SigningKey) -> [u8; 20] {
        let vk = VerifyingKey::from(key);
        let p = vk.to_encoded_point(false);
        let h = keccak256(&p.as_bytes()[1..]);
        let mut a = [0u8; 20];
        a.copy_from_slice(&h[12..]);
        a
    }

    #[test]
    fn calldata_matches_solidity_ground_truth() {
        let token = hex_to_bytes20("0x2e234DAe75C793f67A35089C9d99245E1C58470b");
        let recipient = hex_to_bytes20("0x0000000000000000000000000000000000000b0b");
        let amount: u128 = 1_000_000_000;
        let source_tx_hash =
            hex_to_bytes32("0x009fa3ece370b5b70296b3c48adf33d148202f1e9b2f2b329ebf8370d10fdf90");
        let nonce: u64 = 7;
        let sigs: Vec<Vec<u8>> = (0..3u8)
            .map(|i| {
                let mut s = vec![0x11u8; 65];
                s[64] = 0x10 + i;
                s
            })
            .collect();
        let got = build_release_calldata(&token, &recipient, amount, &source_tx_hash, nonce, &sigs)
            .expect("65-byte fixture signatures");
        assert_eq!(
            hex_encode(&got),
            RELEASE_CD3_EXPECTED_HEX,
            "calldata must equal Solidity abi.encode(release(...))"
        );
    }

    #[test]
    fn calldata_rejects_non_65_byte_signatures() {
        let token = hex_to_bytes20("0x2e234DAe75C793f67A35089C9d99245E1C58470b");
        let recipient = hex_to_bytes20("0x0000000000000000000000000000000000000b0b");
        let source_tx_hash =
            hex_to_bytes32("0x009fa3ece370b5b70296b3c48adf33d148202f1e9b2f2b329ebf8370d10fdf90");
        // 64-byte ERC-2098 form: well-formed ABI, always reverted on-chain.
        let erc2098 = vec![0x11u8; 64];
        assert!(build_release_calldata(
            &token,
            &recipient,
            1,
            &source_tx_hash,
            1,
            &[erc2098]
        )
        .is_err());
    }

    #[test]
    fn threshold_accepts_valid_distinct_and_rejects_others() {
        let digest = keccak256(b"release-threshold-test");
        let k1 = sk(1);
        let k2 = sk(2);
        let k3 = sk(3);
        let committee: [[u8; 20]; 3] = [addr_of(&k1), addr_of(&k2), addr_of(&k3)];
        let s1 = sign_compact(&k1, &digest).to_vec();
        let s2 = sign_compact(&k2, &digest).to_vec();
        let s3 = sign_compact(&k3, &digest).to_vec();
        let s_out = sign_compact(&sk(99), &digest).to_vec();

        // The compact form MUST use the legacy v convention the contract accepts.
        assert!((27..=28).contains(&s1[64]), "v must be 27/28, got {}", s1[64]);

        assert!(verify_threshold(&digest, &committee, &[s1.clone(), s2.clone(), s3.clone()], 3));
        assert!(verify_threshold(&digest, &committee, &[s1.clone(), s2.clone(), s3.clone()], 2));
        assert!(!verify_threshold(&digest, &committee, &[s1.clone(), s2.clone()], 3), "2 < 3 threshold");
        assert!(!verify_threshold(&digest, &committee, &[s1.clone(), s2.clone(), s_out.clone()], 3), "non-committee signer");
        assert!(!verify_threshold(&digest, &committee, &[s1.clone(), s1.clone(), s2.clone()], 3), "duplicate signer");
        let wrong = keccak256(b"other");
        assert!(!verify_threshold(&wrong, &committee, &[s1, s2, s3], 3), "wrong digest");
    }

    #[test]
    fn verify_threshold_rejects_non_legacy_v_conventions() {
        let digest = keccak256(b"release-threshold-test");
        let k1 = sk(1);
        let k2 = sk(2);
        let committee: [[u8; 20]; 2] = [addr_of(&k1), addr_of(&k2)];
        // The SAME signature re-expressed in the compact v∈{0,1} convention is
        // rejected: the contract's ecrecover precompile cannot consume it, so
        // the local mirror must not either.
        let mut compact01 = sign_compact(&k1, &digest).to_vec();
        compact01[64] -= 27; // 27 -> 0
        assert!(!verify_threshold(&digest, &committee, &[compact01.clone()], 1), "v=0 must be rejected");
        let mut out_of_range = sign_compact(&k2, &digest).to_vec();
        out_of_range[64] = 29;
        assert!(!verify_threshold(&digest, &committee, &[out_of_range], 1), "v=29 must be rejected");
    }

    #[test]
    fn rlp_encoding_is_canonical() {
        // Canonical rules pinned against the review's live-anvil evidence: the
        // pre-fix encodings ('8138', '8105', '8100') were rejected by every
        // node with -32602 Failed to decode transaction.
        assert_eq!(hex_encode(&rlp_uint(&56u64.to_be_bytes())), "38");
        assert_eq!(hex_encode(&rlp_uint(&5u64.to_be_bytes())), "05");
        assert_eq!(hex_encode(&rlp_uint(&[0u8; 32])), "80", "integer zero is the empty string");
        let mut one = [0u8; 32];
        one[31] = 1;
        assert_eq!(hex_encode(&rlp_uint(&one)), "01");
        assert_eq!(hex_encode(&rlp_bytes(&[])), "80");
        assert_eq!(hex_encode(&rlp_bytes(&[0xaa, 0xbb])), "82aabb");
        // A single byte < 0x80 is its own encoding (no length header).
        assert_eq!(hex_encode(&rlp_bytes(&[0x05])), "05");
        // A single byte >= 0x80 still needs the header.
        assert_eq!(hex_encode(&rlp_bytes(&[0x80])), "8180");
        // The malformed pre-fix forms must NOT reappear.
        assert_ne!(hex_encode(&rlp_uint(&56u64.to_be_bytes())), "8138");
    }

    #[test]
    fn eip1559_tx_is_canonical_and_recovers_the_signer() {
        let key = sk(42);
        let expected_addr = addr_of(&key);
        let to = hex_to_bytes20("0x5615dEB798BB3E4dFa0139dFa1b3D433Cc23b72f");
        let raw = sign_eip1559(&key, 97, 5, 21_000, &to, 123, &[0xaa, 0xbb], 1_000_000, 20_000_000);

        assert_eq!(raw[0], 0x02, "typed transaction");
        let hexed = hex_encode(&raw);
        // The malformed pre-fix field encodings must not appear anywhere.
        assert!(!hexed.contains("8138"), "non-canonical chain_id");
        assert!(!hexed.contains("8105"), "non-canonical nonce");
        // Structural check on the independent decoder's view of the field
        // list: 12 fields, y_parity in {0,1} at index 9 (BEFORE r,s), and
        // canonical integer widths for r/s.
        let (items, parsed) = rlp_decode_list(&raw[1..]);
        assert!(parsed && items.len() == 12, "tx must decode into the 12 EIP-1559 fields");
        let y = items[9].first().copied().unwrap_or(255);
        assert!(y <= 1, "typed-tx y_parity must be 0/1, got {y}");
        assert!(items[10].len() <= 32 && items[11].len() <= 32, "r/s must be canonical (<=32-byte) integers");
        let (recovered, ok) = recover_sender_from_raw(&raw);
        assert!(ok, "raw tx should parse with the independent canonical decoder");
        assert_eq!(recovered, expected_addr, "recovered signer must equal the key");
    }

    /// Independent EIP-1559 decoder used ONLY by the test: parses canonical
    /// RLP and the [.., y_parity, r, s] field order WITHOUT reusing the
    /// encoder's helpers for the signature fields, so a field-order or
    /// canonicality regression fails here instead of passing tautologically
    /// (review finding 6).
    fn recover_sender_from_raw(raw: &[u8]) -> ([u8; 20], bool) {
        let body = &raw[1..];
        let (items, ok) = rlp_decode_list(body);
        if !ok || items.len() != 12 {
            return ([0u8; 20], false);
        }
        // 0 chain_id, 1 nonce, 2 maxPrio, 3 maxFee, 4 gas, 5 to, 6 value,
        // 7 data, 8 access, 9 y_parity, 10 r, 11 s  (EIP-1559 field order)
        let y_parity = items[9].first().copied().unwrap_or(0);
        let r = items[10].clone();
        let s = items[11].clone();
        // Rebuild the pre-signature payload from the FIRST NINE fields:
        // eight decoded field payloads + the empty access-list header. The
        // access-list ITEM payload is empty; its list header must be
        // re-attached for the hash to match the encoder's construction.
        // Re-encode each decoded payload: items are bare payloads, the
        // signing list needs their canonical RLP strings back (a bare-byte
        // payload re-encodes to itself; longer payloads get their length
        // header re-attached). This is also what makes the test BITE: under
        // the pre-fix non-canonical encoder, the rebuilt payload differs from
        // the one the signature was made over, so recovery fails loudly.
        let mut fields: Vec<Vec<u8>> = items.iter().take(8).map(|p| rlp_bytes(p)).collect();
        fields.push(vec![0xc0]);
        let mut signing_payload = vec![2u8];
        signing_payload.extend_from_slice(&rlp_list(&fields));
        let signing_hash = keccak256(&signing_payload);
        let mut rs = [0u8; 64];
        rs[..32].copy_from_slice(&pad32(&r));
        rs[32..].copy_from_slice(&pad32(&s));
        let sig = match Signature::from_slice(&rs) {
            Ok(s) => s,
            Err(_) => return ([0u8; 20], false),
        };
        let recid = match RecoveryId::from_byte(y_parity) {
            Some(x) => x,
            None => return ([0u8; 20], false),
        };
        let vk = match VerifyingKey::recover_from_prehash(&signing_hash, &sig, recid) {
            Ok(x) => x,
            Err(_) => return ([0u8; 20], false),
        };
        let point = vk.to_encoded_point(false);
        let hh = keccak256(&point.as_bytes()[1..]);
        let mut addr = [0u8; 20];
        addr.copy_from_slice(&hh[12..]);
        (addr, true)
    }

    fn pad32(b: &[u8]) -> [u8; 32] {
        let mut o = [0u8; 32];
        o[32 - b.len()..].copy_from_slice(b);
        o
    }
    /// Canonical-RLLP item decoder: handles bare bytes < 0x80 (payload is the
    /// byte itself), strings and lists.
    fn rlp_decode_item(input: &[u8]) -> (&[u8], usize) {
        let tag = input[0];
        if tag < 0x80 {
            return (&input[..1], 1);
        }
        let (_llen, payload_off, payload_len) = if (0x80..0xb8).contains(&tag) {
            (0, 1, (tag - 0x80) as usize)
        } else if (0xb8..=0xbf).contains(&tag) {
            let n = (tag - 0xb7) as usize;
            let mut l = 0usize;
            for b in input.iter().take(1 + n).skip(1) {
                l = (l << 8) | *b as usize;
            }
            (n, 1 + n, l)
        } else if (0xc0..0xf8).contains(&tag) {
            (0, 1, (tag - 0xc0) as usize)
        } else if (0xf8..=0xff).contains(&tag) {
            let n = (tag - 0xf7) as usize;
            let mut l = 0usize;
            for b in input.iter().take(1 + n).skip(1) {
                l = (l << 8) | *b as usize;
            }
            (n, 1 + n, l)
        } else {
            return (&[], 0);
        };
        let start = payload_off;
        if start + payload_len > input.len() {
            return (&[], 0);
        }
        (&input[start..start + payload_len], start + payload_len)
    }
    fn rlp_decode_list(input: &[u8]) -> (Vec<Vec<u8>>, bool) {
        let tag = input[0];
        let payload = if (0xc0..0xf8).contains(&tag) {
            let len = (tag - 0xc0) as usize;
            &input[1..1 + len]
        } else if (0xf8..=0xff).contains(&tag) {
            let llen = (tag - 0xf7) as usize;
            let mut len: usize = 0;
            for b in input.iter().take(1 + llen).skip(1) {
                len = (len << 8) | *b as usize;
            }
            let start = 1 + llen;
            &input[start..start + len]
        } else {
            return (Vec::new(), false);
        };
        let mut items = Vec::new();
        let mut off = 0;
        while off < payload.len() {
            let (item, used) = rlp_decode_item(&payload[off..]);
            if used == 0 {
                return (Vec::new(), false);
            }
            items.push(item.to_vec());
            off += used;
        }
        (items, off == payload.len())
    }
}
