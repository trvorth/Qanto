//! Fuzz harness for secure comparison functions

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_core::secure_compare::{constant_time_eq, is_zero_constant_time};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    // Split the input into two halves for comparison
    let mid = data.len() / 2;
    let (a, b) = data.split_at(mid);

    // constant_time_eq should never panic
    let _ = constant_time_eq(a, b);

    // is_zero_constant_time should never panic
    let _ = is_zero_constant_time(data);

    // Verify that equal slices return true
    let _ = constant_time_eq(a, a);

    // Verify that comparison with self is always true (reflexivity)
    assert!(constant_time_eq(a, a));
    assert!(constant_time_eq(b, b));
});
