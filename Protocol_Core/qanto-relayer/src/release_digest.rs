//! Canonical release-digest parity with `SmartContracts/contracts/QantoBridge.sol`.
//!
//! The BSC contract authorizes a release by recovering a secp256k1 signature over
//! `releaseDigest(token, recipient, amount, sourceTxHash, nonce)`, which is a
//! domain-separated digest folding in the bridge address and chain id. This
//! module reproduces that digest byte-for-byte in Rust so the relayer can sign
//! exactly what the contract verifies (QCP-034, Option A).
//!
//! NOTE: use standard Keccak-256 here. The zk-sdk helper named `keccak_bytes`
//! actually uses the custom `QantoHasher` (qanhash32x), which is NOT keccak256
//! and cannot reproduce the on-chain digest.

use sha3::{Digest, Keccak256};

const RELEASE_TYPEHASH_STR: &str = "Release(address token,address recipient,uint256 amount,uint256 sourceChainId,bytes32 sourceTxHash,uint256 nonce)";
const DOMAIN_SEPARATOR_TYPEHASH_STR: &str = "QantoBridge.Release.v1(address bridge,uint256 chainId)";

fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut h = Keccak256::new();
    h.update(data);
    h.finalize().into()
}

/// ABI-encoded 32-byte word for an address: left-padded with 12 zero bytes
/// (the 20-byte address occupies the low-order bytes), matching Solidity
/// `abi.encode` for `address`.
fn word_address(a: &[u8; 20]) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[12..].copy_from_slice(a);
    w
}

/// ABI-encoded 32-byte word for a u64, big-endian and right-aligned
/// (zero-extended), matching `abi.encode` for `uint256`.
fn word_u64(v: u64) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[24..].copy_from_slice(&v.to_be_bytes());
    w
}

/// ABI-encoded 32-byte word for a u128, big-endian and right-aligned.
fn word_u128(v: u128) -> [u8; 32] {
    let mut w = [0u8; 32];
    w[16..].copy_from_slice(&v.to_be_bytes());
    w
}

/// Compute the exact `QantoBridge.releaseDigest` for a release.
///
/// `source_chain_id` is the bridge's stored peer chain id, `bridge_address` is
/// the bridge contract address (`address(this)`), and `chain_id` is the
/// destination chain id (`block.chainid`).
pub fn release_digest(
    token: &[u8; 20],
    recipient: &[u8; 20],
    amount: u128,
    source_tx_hash: &[u8; 32],
    nonce: u64,
    source_chain_id: u64,
    bridge_address: &[u8; 20],
    chain_id: u64,
) -> [u8; 32] {
    let release_typehash = keccak256(RELEASE_TYPEHASH_STR.as_bytes());
    let domain_separator_typehash = keccak256(DOMAIN_SEPARATOR_TYPEHASH_STR.as_bytes());

    // domainSeparator = keccak256(abi.encode(DOMAIN_SEPARATOR_TYPEHASH, bridge, chainId))
    let mut domain_sep_input = Vec::with_capacity(96);
    domain_sep_input.extend_from_slice(&domain_separator_typehash);
    domain_sep_input.extend_from_slice(&word_address(bridge_address));
    domain_sep_input.extend_from_slice(&word_u64(chain_id));
    let domain_separator = keccak256(&domain_sep_input);

    // structHash = keccak256(abi.encode(RELEASE_TYPEHASH, token, recipient, amount, sourceChainId, sourceTxHash, nonce))
    let mut struct_input = Vec::with_capacity(224);
    struct_input.extend_from_slice(&release_typehash);
    struct_input.extend_from_slice(&word_address(token));
    struct_input.extend_from_slice(&word_address(recipient));
    struct_input.extend_from_slice(&word_u128(amount));
    struct_input.extend_from_slice(&word_u64(source_chain_id));
    struct_input.extend_from_slice(source_tx_hash);
    struct_input.extend_from_slice(&word_u64(nonce));
    let struct_hash = keccak256(&struct_input);

    // digest = keccak256(abi.encodePacked(domainSeparator, structHash))
    let mut packed = Vec::with_capacity(64);
    packed.extend_from_slice(&domain_separator);
    packed.extend_from_slice(&struct_hash);
    keccak256(&packed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_bytes20(s: &str) -> [u8; 20] {
        let s = s.trim_start_matches("0x");
        let mut out = [0u8; 20];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    /// address(0xB0B) as 20 bytes, built explicitly to avoid hex-length slips.
    fn recipient_b0b() -> [u8; 20] {
        let mut a = [0u8; 20];
        a[18] = 0x0b;
        a[19] = 0x0b;
        a
    }

    fn hex_to_bytes32(s: &str) -> [u8; 32] {
        let s = s.trim_start_matches("0x");
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap();
        }
        out
    }

    /// Captured from `QantoBridge.releaseDigest` on a Foundry deploy
    /// (chainid 31337, sourceChainId 1234). If the Solidity formula ever
    /// changes, this test must be regenerated against the contract.
    #[test]
    fn release_digest_matches_solidity() {
        let token = hex_to_bytes20("0x2e234DAe75C793f67A35089C9d99245E1C58470b");
        let recipient = recipient_b0b();
        let amount: u128 = 1_000_000_000;
        let source_tx_hash = hex_to_bytes32("0x009fa3ece370b5b70296b3c48adf33d148202f1e9b2f2b329ebf8370d10fdf90");
        let nonce: u64 = 7;
        let source_chain_id: u64 = 1234;
        let bridge = hex_to_bytes20("0x5615dEB798BB3E4dFa0139dFa1b3D433Cc23b72f");
        let chain_id: u64 = 31337;

        let got = release_digest(
            &token,
            &recipient,
            amount,
            &source_tx_hash,
            nonce,
            source_chain_id,
            &bridge,
            chain_id,
        );
        let expect = hex_to_bytes32("0x6350ebd723ba85d583a3da15923ab62e7566b68a4aa5f0c90560c8633922213a");
        assert_eq!(got, expect, "Rust release_digest must equal QantoBridge.releaseDigest");
    }

    #[test]
    fn digest_binds_bridge_and_chain() {
        let token = [0x11u8; 20];
        let recipient = [0x22u8; 20];
        let sxh = [0x33u8; 32];
        let base = release_digest(&token, &recipient, 1, &sxh, 1, 1234, &[0x44u8; 20], 31337);
        let other_bridge = release_digest(&token, &recipient, 1, &sxh, 1, 1234, &[0x45u8; 20], 31337);
        let other_chain = release_digest(&token, &recipient, 1, &sxh, 1, 1234, &[0x44u8; 20], 31338);
        assert_ne!(base, other_bridge, "digest must bind the bridge address");
        assert_ne!(base, other_chain, "digest must bind the chain id");
    }
}
