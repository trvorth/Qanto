//! Fuzz harness for transaction validation
//!
//! Tests transaction consensus validation with arbitrary inputs.

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_consensus_primitives::transaction::Transaction;

fuzz_target!(|data: &[u8]| {
    // Try to construct a transaction from fuzz data
    // The validate_consensus function should never panic
    if data.len() >= 65 {
        let mut tx = Transaction::new();
        
        // Use fuzz data for signature (65 bytes)
        tx.signature = data[..65].to_vec();
        
        // Use remaining data for other fields if present
        if data.len() >= 70 {
            tx.version = u32::from_be_bytes([
                data[65], data[66], data[67], data[68]
            ]);
        }
        if data.len() >= 78 {
            tx.nonce = u64::from_be_bytes([
                data[69], data[70], data[71], data[72],
                data[73], data[74], data[75], data[76]
            ]);
        }
        
        // Should never panic
        let _ = tx.validate_consensus(1234, 2);
    }
});
