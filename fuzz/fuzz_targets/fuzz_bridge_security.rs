//! Fuzz harness for bridge security operations

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_consensus_primitives::hash::{hash_v2, DomainV2, HashV2};

fuzz_target!(|data: &[u8]| {
    if data.len() < 100 {
        return;
    }

    // Simulate fuzzing the bridge deposit validation logic
    let deposit_id = u64::from_be_bytes([
        data[0], data[1], data[2], data[3],
        data[4], data[5], data[6], data[7],
    ]);
    let source_chain_id = u32::from_be_bytes([data[8], data[9], data[10], data[11]]);
    let amount = u128::from_be_bytes([
        data[12], data[13], data[14], data[15],
        data[16], data[17], data[18], data[19],
        data[20], data[21], data[22], data[23],
        data[24], data[25], data[26], data[27],
    ]);
    let confirmations = u64::from_be_bytes([
        data[28], data[29], data[30], data[31],
        data[32], data[33], data[34], data[35],
    ]);

    // Compute a deposit hash (simulating bridge deposit validation)
    let mut record = Vec::new();
    record.extend_from_slice(&deposit_id.to_be_bytes());
    record.extend_from_slice(&source_chain_id.to_be_bytes());
    record.extend_from_slice(&amount.to_be_bytes());
    record.extend_from_slice(&confirmations.to_be_bytes());
    record.extend_from_slice(&data[36..]);

    let _ = hash_v2(DomainV2::BridgeClaim, 0, 0, &record);
});
