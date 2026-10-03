//! SECURITY PROOF — Qanto-native P-256 signature forgery (P0)
//!
//! Demonstrates that a party holding ONLY the victim's public key can
//! produce a signature that `QantoP256PublicKey::verify` accepts,
//! without ever knowing the private key.
//!
//! Root cause (qanto_native_crypto.rs):
//!   sign:   r = H(sk || H(msg));  s = H(r || pk || H(msg))
//!   verify: accepts iff s == H(r || pk || H(msg))   <-- r is NEVER bound to sk
//!
//! Since verify cannot check r against sk, the attacker picks ANY r and
//! sets s = H(r || pk || H(msg)) themselves. This test is the regression
//! guard: it MUST fail once the scheme is replaced by real ECDSA (or any
//! signature scheme where verification is infeasible without the secret key).

use my_blockchain::qanto_hash;
use qanto_core::qanto_native_crypto::{
    P256_SIGNATURE_LENGTH, QantoP256PrivateKey, QantoP256Signature,
};

#[test]
#[should_panic = "FORGERY ACCEPTED"]
fn qanto_p256_forgery_is_trivial() {
    // 1. Victim keypair (attacker sees only the public key).
    let sk = [7u8; 32];
    let priv_key = QantoP256PrivateKey::from_bytes(&sk).unwrap();
    let pk = priv_key.public_key();

    // 2. The transaction message an attacker wants to authorize.
    let message = b"transfer 1000 QANTO from victim to attacker";

    // Sanity: a genuine signature verifies (scheme is internally consistent).
    let genuine = priv_key.sign(message).unwrap();
    assert!(pk.verify(message, &genuine).is_ok());

    // 3. FORGERY — no private key involved.
    //    Attacker picks an arbitrary r and computes s = H(r || pk || H(msg)).
    let mut forged = [0u8; P256_SIGNATURE_LENGTH];
    let chosen_r: [u8; 32] = [0xA5; 32];
    forged[..32].copy_from_slice(&chosen_r);

    let message_hash = qanto_hash(message);
    let mut s_input = Vec::new();
    s_input.extend_from_slice(&chosen_r);
    s_input.extend_from_slice(pk.as_bytes());
    s_input.extend_from_slice(message_hash.as_bytes());
    let s = qanto_hash(&s_input);
    forged[32..].copy_from_slice(s.as_bytes());

    // 4. The verifier must reject this. If it accepts, transaction
    //    authorization is completely broken.
    let forged_sig = QantoP256Signature(forged);
    match pk.verify(message, &forged_sig) {
        Ok(()) => panic!(
            "FORGERY ACCEPTED: verifier accepted a signature for which the \
             attacker did not know the private key. P0: all transaction \
             authorization is bypassable."
        ),
        Err(_) => eprintln!("forgery correctly REJECTED"),
    }
}
