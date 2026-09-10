//! Fuzz harness for hash frame construction
//!
//! Tests hash frame encoding with arbitrary inputs.

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_consensus_primitives::hash::{hash_v2, DomainV2};

fuzz_target!(|data: &[u8]| {
    // Split data into chain_id, schema, and payload
    if data.len() >= 6 {
        let chain_id = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let schema = u16::from_be_bytes([data[4], data[5]]);
        let payload = &data[6..];
        
        // Hash should never panic regardless of input
        let hash = hash_v2(DomainV2::TxBody, chain_id, schema, payload);
        
        // Verify hash is always 32 bytes
        assert_eq!(hash.as_bytes().len(), 32);
    }
});
