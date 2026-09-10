//! Fuzz harness for canonical record decoding
//!
//! This fuzz target tests the canonical record decoder with arbitrary inputs
//! to ensure it handles malformed data gracefully without panicking.

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_consensus_primitives::record::{DecodedRecord, RecordError};

fuzz_target!(|data: &[u8]| {
    // Attempt to decode arbitrary bytes as a canonical record
    let result = DecodedRecord::decode(data);

    // The decoder should never panic - it should return Ok or Err
    match result {
        Ok(record) => {
            // If decoding succeeded, verify basic properties
            let _ = record.fields();
        }
        Err(_) => {
            // Errors are expected for malformed input
        }
    }
});
