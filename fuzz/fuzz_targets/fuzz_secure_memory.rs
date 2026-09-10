//! Fuzz harness for secure memory types

#![no_main]

use libfuzzer_sys::fuzz_target;
use qanto_core::secure_memory::{zeroize_slice, SecureVec};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    // Test SecureVec with arbitrary data
    let mut secure = SecureVec::new(data.to_vec());

    // Verify data is accessible
    assert_eq!(secure.as_slice(), data);
    assert_eq!(secure.len(), data.len());

    // Test manual zeroize (preserves length)
    for byte in secure.as_mut_slice() {
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    assert!(secure.is_zeroized());

    // Test zeroize_slice on a copy
    let mut copy = data.to_vec();
    zeroize_slice(&mut copy);
    assert!(copy.iter().all(|&b| b == 0));
});
