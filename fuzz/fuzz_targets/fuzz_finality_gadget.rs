//! Fuzz harness for finality gadget operations

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_consensus_primitives::hash::{hash_v2, DomainV2, HashV2};

fuzz_target!(|data: &[u8]| {
    if data.len() < 100 {
        return;
    }

    // Simulate fuzzing the finality vote logic
    let validator_id = hash_v2(DomainV2::ValidatorId, 0, 0, &data[0..32]);
    let block_hash = hash_v2(DomainV2::BlockCore, 0, 0, &data[32..64]);
    let height = u64::from_be_bytes([
        data[64], data[65], data[66], data[67],
        data[68], data[69], data[70], data[71],
    ]);
    let stake = u64::from_be_bytes([
        data[72], data[73], data[74], data[75],
        data[76], data[77], data[78], data[79],
    ]);

    // Compute a finality vote hash
    let mut record = Vec::new();
    record.extend_from_slice(validator_id.as_bytes());
    record.extend_from_slice(block_hash.as_bytes());
    record.extend_from_slice(&height.to_be_bytes());
    record.extend_from_slice(&stake.to_be_bytes());
    record.extend_from_slice(&data[80..]);

    let _ = hash_v2(DomainV2::FinalityVote, 0, 0, &record);
});
