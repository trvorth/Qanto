//! SECURITY REGRESSION — the Qanto-native P-256 signature forgery must be
//! REJECTED.
//!
//! Historical root cause (the bug this file now guards against):
//!
//!   The old "P-256" was not P-256 at all. It was a hand-rolled hash
//!   construction:
//!
//!     sign:   r = H(sk || H(m));  s = H(r || pk || H(m))
//!     verify: accepts iff s == H(r || pk || H(m))
//!
//!   `verify` never bound `r` to `sk`. A party holding ONLY the victim's
//!   public key could pick any `r`, compute `s = H(r || pk || H(m))`, and
//!   produce a signature the verifier accepted. Every signature was
//!   forgeable by anyone.
//!
//!   Git archaeology confirms this was a regression: commit fc896f587
//!   ("Replace fake P-256 with real ECDSA") implemented real ECDSA, and
//!   commit 398e82912 ("restore Qanto-native P-256, remove ECDSA") reverted
//!   it, restoring the forgeable scheme.
//!
//!   The earlier version of this test was INVERTED — it carried
//!   `#[should_panic = "FORGERY ACCEPTED"]`, so it PASSED precisely
//!   because the forgery succeeded. A regression guard that passes when the
//!   vulnerability is present is decoration, not a guard.
//!
//! The primitive is now genuine ECDSA over NIST P-256 (secp256r1) with
//! SHA-256, so this test asserts the forgery is REJECTED and a genuine
//! signature is ACCEPTED.

use my_blockchain::qanto_hash;
use qanto_core::qanto_native_crypto::{
    QantoP256PrivateKey, QantoP256Signature, P256_SIGNATURE_LENGTH,
};

/// The core regression: a signature forged from the public key alone must
/// NOT verify.
#[test]
fn qanto_p256_forgery_is_rejected() {
    // 1. Victim keypair (the attacker sees only the public key).
    let sk = [7u8; 32];
    let priv_key = QantoP256PrivateKey::from_bytes(&sk).unwrap();
    let pk = priv_key.public_key();

    // 2. The message an attacker wants to authorize.
    let message = b"transfer 1000 QANTO from victim to attacker";

    // Sanity: a genuine signature verifies (the scheme is internally consistent).
    let genuine = priv_key.sign(message).unwrap();
    assert!(
        pk.verify(message, &genuine).is_ok(),
        "a genuine ECDSA signature must verify"
    );

    // 3. FORGERY — no private key involved. The attacker picks an arbitrary `r` and
    //    computes `s = H(r || pk || H(msg))` exactly as the OLD broken scheme did.
    let mut forged = [0u8; P256_SIGNATURE_LENGTH];
    let chosen_r: [u8; 32] = [0xA5; 32];
    forged[..32].copy_from_slice(&chosen_r);

    // Reproduce the old scheme's `s` derivation over qanto_hash.
    let message_hash = qanto_hash(message);
    let mut s_input = Vec::new();
    s_input.extend_from_slice(&chosen_r);
    s_input.extend_from_slice(pk.as_bytes());
    s_input.extend_from_slice(message_hash.as_bytes());
    let s = qanto_hash(&s_input);
    forged[32..].copy_from_slice(s.as_bytes());

    // 4. The verifier MUST reject this.
    let forged_sig = QantoP256Signature(forged);
    assert!(
        pk.verify(message, &forged_sig).is_err(),
        "FORGERY ACCEPTED: the verifier accepted a signature the attacker produced without the \
         private key. Transaction authorization would be completely bypassable."
    );
}

/// A signature over a DIFFERENT message must not verify against this one.
#[test]
fn qanto_p256_signature_is_bound_to_its_message() {
    let priv_key = QantoP256PrivateKey::from_bytes(&[9u8; 32]).unwrap();
    let pk = priv_key.public_key();

    let signature = priv_key.sign(b"authorize this").unwrap();

    assert!(
        pk.verify(b"authorize this", &signature).is_ok(),
        "the signature must verify over its own message"
    );
    assert!(
        pk.verify(b"authorize something else", &signature).is_err(),
        "the signature must NOT verify over a different message"
    );
}

/// A signature made by one key must not verify under a different public key.
#[test]
fn qanto_p256_signature_is_bound_to_its_key() {
    let signer = QantoP256PrivateKey::from_bytes(&[11u8; 32]).unwrap();
    let other = QantoP256PrivateKey::from_bytes(&[12u8; 32]).unwrap();

    let signature = signer.sign(b"message").unwrap();

    assert!(
        other.public_key().verify(b"message", &signature).is_err(),
        "a signature must not verify under a different public key"
    );
}

/// A tampered signature must be rejected.
#[test]
fn qanto_p256_tampered_signature_is_rejected() {
    let priv_key = QantoP256PrivateKey::from_bytes(&[13u8; 32]).unwrap();
    let pk = priv_key.public_key();
    let mut signature = priv_key.sign(b"message").unwrap();

    // Flip one bit of `r`.
    signature.0[0] ^= 0x01;

    assert!(
        pk.verify(b"message", &signature).is_err(),
        "a tampered signature must be rejected"
    );
}

/// A public key that is not a valid curve point must be rejected, not panic.
#[test]
fn qanto_p256_invalid_public_key_is_rejected_without_panic() {
    let priv_key = QantoP256PrivateKey::from_bytes(&[14u8; 32]).unwrap();
    let pk = priv_key.public_key();
    let signature = priv_key.sign(b"message").unwrap();

    // An all-zero X||Y is not a point on secp256r1.
    let bogus = qanto_core::qanto_native_crypto::QantoP256PublicKey::from_bytes(&[0u8; 64])
        .expect("length is valid; the point itself is not, and that must be caught at verify");

    assert!(
        bogus.verify(b"message", &signature).is_err(),
        "a public key that is not a valid curve point must be rejected at verify time"
    );
    assert!(
        pk.verify(b"message", &signature).is_ok(),
        "the genuine key must still verify"
    );
}
