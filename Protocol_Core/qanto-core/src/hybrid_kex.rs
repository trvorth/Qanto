//! Hybrid post-quantum key exchange for Qanto's P2P transport.
//!
//! Closes the `Docs/TODO.md` "ML-KEM transport" gap: the P2P handshake now
//! derives its channel secret from BOTH a post-quantum KEM (ML-KEM-768, the
//! KAT-verified primitives in [`crate::qanto_native_crypto`]) AND the
//! classical leg (NIST P-256 ECDH — the owner's protected native P-256 tech,
//! kept as the classical leg per the binding design decision). Security is
//! max(both): harvest-now-decrypt-later resistance from ML-KEM, algorithm
//! diversity from the classical path.
//!
//! # Roles and message flow (2 flights, no extra round trip)
//!
//! The INITIATOR is the side that sends its handshake first (outgoing
//! connection); the RESPONDER is the side that reads first (incoming).
//!
//! 1. `I -> R`: handshake carrying [`KexPayload`] (ephemeral P-256 public key
//!    and, when PQ-capable, the ephemeral ML-KEM-768 encapsulation key).
//! 2. `R -> I`: handshake carrying the responder's [`KexPayload`] PLUS the
//!    ML-KEM ciphertext produced by encapsulating against the INITIATOR's
//!    encapsulation key, PLUS a key-confirmation tag derived from the
//!    responder's channel secret.
//!
//! Both sides then derive the identical [`ChannelSecret`]. The responder's
//! confirmation tag lets the initiator detect any PQ-side mismatch (e.g. a
//! malformed encapsulation key) and ABORT the handshake — a KEM failure is
//! never silently downgraded (binding design decision 3). The responder's
//! own encapsulation key is currently reserved (the protocol encapsulates
//! one-way, responder -> initiator, matching the TLS server-KEM pattern);
//! a future mutual-encapsulation upgrade can use it without a format change.
//!
//! # Negotiation
//!
//! Each side advertises its KEX capabilities in the existing handshake
//! capability list ([`CAP_HYBRID`] and [`CAP_CLASSICAL`]). [`negotiate`]
//! picks the strongest common mode: both PQ-capable → hybrid; either side
//! PQ-less → classical-only (the call site logs a LOUD warning so the
//! fleet's PQ coverage stays visible). No shared algorithm → the handshake
//! aborts with [`KexError::NoSharedAlgorithm`] (fail-visible; we never fall
//! back to an unauthenticated plaintext channel). In classical-only mode
//! any stray KEM material the peer still advertised is ignored: the
//! negotiated mode is the authority, and the fallback itself is loudly
//! logged, never silent.
//!
//! # Combination recipe (deterministic, KAT-pinned)
//!
//! HKDF-SHA-256 over the concatenation of both shared secrets:
//!
//! ```text
//! hybrid:         salt  = "qanto-p2p-hybrid-v1"
//!                 IKM   = ss_pq (32B, ML-KEM-768) || ss_classical (32B, P-256 ECDH)
//!                 info  = "qanto-p2p-hybrid-v1" || "/ML-KEM-768" || "/P-256-ECDH"
//!                 OKM   = 32-byte channel secret
//! classical-only: salt  = "qanto-p2p-classical-v1"
//!                 IKM   = ss_classical
//!                 info  = "qanto-p2p-classical-v1" || "/P-256-ECDH"
//! ```
//!
//! The PQ secret leads the IKM (X-Wing-style ordering) and the two modes
//! use different salt/info domains, so a hybrid channel secret can never
//! collide with a classical-only one. The known-answer test pins the exact
//! hex for a fixed ML-KEM-768 keypair (NIST ACVP vector) plus fixed
//! classical scalars, with the classical shared secret independently
//! cross-checked against OpenSSL and the classical keypair anchored to the
//! published RFC 6979 A.2.5 P-256 test key.

use hkdf::Hkdf;
use rand::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::qanto_native_crypto::{
    kem_decapsulate, kem_encapsulate, QantoKEMCiphertext, QantoKEMKeyPair, QantoKEMPublicKey,
    QantoKEMSharedSecret, QantoP256PrivateKey, QantoP256PublicKey, ML_KEM_768_PUBLIC_KEY_LENGTH,
    ML_KEM_768_SHARED_SECRET_LENGTH, P256_PUBLIC_KEY_LENGTH,
};

/// Domain-separation label for the HYBRID (ML-KEM-768 + P-256) mode. Used as
/// the HKDF salt AND the info prefix so no other protocol can share the OKM.
pub const HYBRID_LABEL: &[u8] = b"qanto-p2p-hybrid-v1";
/// Domain-separation label for the classical-only fallback mode.
pub const CLASSICAL_LABEL: &[u8] = b"qanto-p2p-classical-v1";
/// Algorithm identifier for the PQ leg (FIPS-203 parameter set).
pub const ALG_ID_ML_KEM_768: &[u8] = b"ML-KEM-768";
/// Algorithm identifier for the classical leg (NIST P-256 ECDH).
pub const ALG_ID_P256_ECDH: &[u8] = b"P-256-ECDH";
/// Capability string advertised by PQ-capable peers in the handshake.
pub const CAP_HYBRID: &str = "kex:hybrid-mlkem768-p256";
/// Capability string advertised by peers offering only the classical KEX.
pub const CAP_CLASSICAL: &str = "kex:classical-p256";
/// Key-confirmation domain (see [`ChannelSecret::responder_confirmation_tag`]).
pub const CONFIRM_LABEL: &[u8] = b"qanto-p2p-confirm-v1";
/// Channel secret length in bytes (HKDF-SHA-256 output).
pub const CHANNEL_SECRET_LENGTH: usize = 32;
/// Key-confirmation tag length in bytes.
pub const CONFIRM_TAG_LENGTH: usize = 32;

/// Errors produced by the hybrid key exchange. Every variant is a hard
/// handshake abort: there is no silent-downgrade path.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum KexError {
    /// Neither side shares a usable KEX algorithm; the handshake aborts
    /// rather than continuing on an unauthenticated plaintext channel.
    #[error(
        "hybrid KEX: no shared algorithm with peer (local offer {local:?}, peer caps {peer:?}) — \
         refusing plaintext fallback"
    )]
    NoSharedAlgorithm {
        /// This side's advertised offer.
        local: String,
        /// The peer's advertised capabilities.
        peer: String,
    },
    /// The peer's ML-KEM material is structurally invalid (wrong length or
    /// unusable encapsulation key).
    #[error("hybrid KEX: malformed KEM payload: {0}")]
    MalformedKemPayload(&'static str),
    /// The peer's classical (P-256) material is structurally invalid.
    #[error("hybrid KEX: malformed classical payload: {0}")]
    MalformedClassicalPayload(&'static str),
    /// ML-KEM encapsulation failed. Abort — never substitute a fallback.
    #[error("hybrid KEX: ML-KEM encapsulation failed")]
    EncapsulateFailed,
    /// ML-KEM decapsulation failed (wrong ciphertext length or primitive
    /// rejection). Abort — never substitute a fallback secret.
    #[error("hybrid KEX: ML-KEM decapsulation failed: {0}")]
    DecapsulateFailed(String),
    /// The P-256 ECDH step failed.
    #[error("hybrid KEX: P-256 ECDH failed: {0}")]
    EcdhFailed(&'static str),
    /// A hybrid derivation was requested without a PQ shared secret.
    #[error(
        "hybrid KEX: hybrid derivation requested but the PQ shared secret is missing — aborting \
         instead of downgrading"
    )]
    MissingPqSecret,
    /// A PQ secret was supplied for a classical-only derivation (caller bug
    /// or negotiation confusion — made loud instead of silently ignored).
    #[error("hybrid KEX: unexpected PQ shared secret for a classical-only derivation")]
    UnexpectedPqSecret,
    /// The responder's key-confirmation tag did not match — the two sides
    /// did not derive the same channel secret.
    #[error(
        "hybrid KEX: key confirmation failed — peer did not derive the same channel secret; \
         aborting handshake"
    )]
    KeyConfirmationFailed,
    /// A required KEX payload was absent from the peer's handshake.
    #[error("hybrid KEX: peer advertised KEX capabilities but sent no KEX payload")]
    MissingKexPayload,
}

/// Result type for hybrid KEX operations.
pub type KexResult<T> = std::result::Result<T, KexError>;

/// What a side OFFERS: its strongest supported KEX mode.
///
/// PQ-capable builds offer [`KexOffer::HybridMlKem768P256`] (and implicitly
/// remain classical-compatible for the negotiated fallback); a build with PQ
/// disabled offers [`KexOffer::ClassicalP256Only`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KexOffer {
    /// Hybrid ML-KEM-768 + P-256 ECDH (post-quantum capable).
    HybridMlKem768P256,
    /// Classical P-256 ECDH only.
    ClassicalP256Only,
}

impl KexOffer {
    /// The capabilities this offer advertises on the wire, strongest first.
    /// A hybrid offer also lists the classical capability: the negotiation
    /// fallback must remain discoverable by classical-only peers.
    pub fn capabilities(self) -> [&'static str; 2] {
        match self {
            KexOffer::HybridMlKem768P256 => [CAP_HYBRID, CAP_CLASSICAL],
            KexOffer::ClassicalP256Only => [CAP_CLASSICAL, CAP_CLASSICAL],
        }
    }

    /// Parse an offer from a single capability string.
    pub fn from_capability(cap: &str) -> Option<Self> {
        match cap {
            CAP_HYBRID => Some(KexOffer::HybridMlKem768P256),
            CAP_CLASSICAL => Some(KexOffer::ClassicalP256Only),
            _ => None,
        }
    }
}

/// The KEX mode actually selected for a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NegotiatedKex {
    /// Both sides PQ-capable: channel secret combines ML-KEM-768 + P-256.
    Hybrid,
    /// Negotiated fallback: channel secret from the classical leg only.
    ClassicalOnly,
}

/// Pick the strongest KEX mode supported by BOTH sides.
///
/// Pure function (deterministic, no I/O) so the negotiation matrix is unit
/// tested exhaustively. The LOUD "lacks PQ transport" warning is logged by
/// the transport call site when this returns [`NegotiatedKex::ClassicalOnly`]
/// against a hybrid-capable local side.
pub fn negotiate(local_offer: KexOffer, peer_caps: &[String]) -> KexResult<NegotiatedKex> {
    let peer_has_hybrid = peer_caps.iter().any(|c| c == CAP_HYBRID);
    let peer_has_classical = peer_caps.iter().any(|c| c == CAP_CLASSICAL);

    if local_offer == KexOffer::HybridMlKem768P256 && peer_has_hybrid {
        return Ok(NegotiatedKex::Hybrid);
    }
    if peer_has_classical {
        // Classical is the universal fallback: a hybrid-capable local side
        // still supports the classical leg, and so does a classical-only
        // peer. The transport logs the coverage warning for this branch.
        return Ok(NegotiatedKex::ClassicalOnly);
    }
    Err(KexError::NoSharedAlgorithm {
        local: format!("{local_offer:?}"),
        peer: format!("{peer_caps:?}"),
    })
}

/// The KEX material a side attaches to its handshake message.
///
/// `kem_ciphertext` is populated ONLY by the responder's reply (flight 2).
#[derive(Clone, Serialize, Deserialize)]
pub struct KexPayload {
    /// Ephemeral classical public key, native Qanto encoding: X || Y (64 B).
    pub classical_public: QantoP256PublicKey,
    /// Ephemeral ML-KEM-768 encapsulation key (1184 B) when PQ-capable.
    /// Reserved on the responder's side (see module docs).
    #[serde(default)]
    pub kem_public: Option<QantoKEMPublicKey>,
    /// ML-KEM ciphertext produced by the responder against the initiator's
    /// encapsulation key (1088 B).
    #[serde(default)]
    pub kem_ciphertext: Option<QantoKEMCiphertext>,
}

impl std::fmt::Debug for KexPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Public material, but keep logs compact and stable.
        f.debug_struct("KexPayload")
            .field("classical_public", &format_args!("[64 bytes]"))
            .field(
                "kem_public",
                &self.kem_public.as_ref().map(|k| k.as_bytes().len()),
            )
            .field(
                "kem_ciphertext",
                &self.kem_ciphertext.as_ref().map(|c| c.as_bytes().len()),
            )
            .finish()
    }
}

/// The responder's flight-2 reply: the KEM ciphertext for the initiator.
#[derive(Clone)]
pub struct KexReply {
    /// ML-KEM ciphertext encapsulated against the initiator's key.
    pub kem_ciphertext: Option<QantoKEMCiphertext>,
}

impl std::fmt::Debug for KexReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KexReply")
            .field(
                "kem_ciphertext",
                &self.kem_ciphertext.as_ref().map(|c| c.as_bytes().len()),
            )
            .finish()
    }
}

/// Per-connection ephemeral KEX state (private material; zeroized on drop).
pub struct KexState {
    offer: KexOffer,
    classical_secret: QantoP256PrivateKey,
    classical_public: QantoP256PublicKey,
    /// Our ML-KEM-768 keypair when PQ-capable. Only the INITIATOR's is used
    /// by the current protocol (decapsulation); the responder's is reserved
    /// for a future mutual-encapsulation upgrade.
    kem_keypair: Option<QantoKEMKeyPair>,
}

impl std::fmt::Debug for KexState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KexState")
            .field("offer", &self.offer)
            .field("classical_secret", &"[REDACTED]")
            .field("kem_keypair", &self.kem_keypair.is_some())
            .finish()
    }
}

impl KexState {
    /// Create a fresh ephemeral KEX state: a native P-256 keypair (the
    /// protected classical leg) and, when PQ-capable, an ML-KEM-768 keypair
    /// from the KAT-verified native primitives.
    pub fn new<R: CryptoRng + RngCore>(rng: &mut R, offer: KexOffer) -> Self {
        let classical_secret = QantoP256PrivateKey::generate(rng);
        let classical_public = classical_secret.public_key();
        let kem_keypair = match offer {
            KexOffer::HybridMlKem768P256 => Some(QantoKEMKeyPair::generate(rng)),
            KexOffer::ClassicalP256Only => None,
        };
        Self {
            offer,
            classical_secret,
            classical_public,
            kem_keypair,
        }
    }

    /// This side's advertised offer.
    pub fn offer(&self) -> KexOffer {
        self.offer
    }

    /// The payload to attach to OUR handshake message.
    pub fn payload(&self) -> KexPayload {
        KexPayload {
            classical_public: self.classical_public,
            kem_public: self.kem_keypair.as_ref().map(|kp| kp.public_key.clone()),
            kem_ciphertext: None,
        }
    }

    /// RESPONDER path: process the initiator's payload.
    ///
    /// Performs the classical ECDH immediately and, when the negotiated mode
    /// is hybrid, encapsulates against the initiator's ML-KEM key. Returns
    /// the reply ciphertext (to attach to the responder's handshake) plus a
    /// [`KexFinisher`] that yields the channel secret.
    pub fn responder_respond<R: CryptoRng + RngCore>(
        self,
        peer_payload: &KexPayload,
        negotiated: NegotiatedKex,
        rng: &mut R,
    ) -> KexResult<(KexReply, KexFinisher)> {
        let classical = p256_ecdh(&self.classical_secret, &peer_payload.classical_public)?;

        match negotiated {
            NegotiatedKex::Hybrid => {
                let peer_kem =
                    peer_payload
                        .kem_public
                        .as_ref()
                        .ok_or(KexError::MalformedKemPayload(
                            "hybrid negotiated but the peer sent no encapsulation key",
                        ))?;
                if peer_kem.as_bytes().len() != ML_KEM_768_PUBLIC_KEY_LENGTH {
                    return Err(KexError::MalformedKemPayload(
                        "encapsulation key has the wrong length",
                    ));
                }
                let (ct, ss_pq) =
                    kem_encapsulate(peer_kem, rng).map_err(|_| KexError::EncapsulateFailed)?;
                Ok((
                    KexReply {
                        kem_ciphertext: Some(ct),
                    },
                    KexFinisher {
                        negotiated,
                        pq_secret: Some(ss_pq),
                        classical_secret: classical,
                    },
                ))
            }
            NegotiatedKex::ClassicalOnly => {
                // Stray KEM material an offer-hybrid initiator advertised
                // before the negotiation outcome was known: unused here, and
                // the fallback itself is logged loudly at the call site.
                Ok((
                    KexReply {
                        kem_ciphertext: None,
                    },
                    KexFinisher {
                        negotiated,
                        pq_secret: None,
                        classical_secret: classical,
                    },
                ))
            }
        }
    }

    /// INITIATOR path: process the responder's payload and derive the
    /// channel secret.
    ///
    /// When the negotiated mode is hybrid, the responder's ciphertext is
    /// decapsulated with our ML-KEM secret key. Any decapsulation failure is
    /// returned as an error — the handshake aborts, it never downgrades.
    pub fn initiator_finish(
        self,
        peer_payload: &KexPayload,
        negotiated: NegotiatedKex,
    ) -> KexResult<ChannelSecret> {
        let classical = p256_ecdh(&self.classical_secret, &peer_payload.classical_public)?;

        match negotiated {
            NegotiatedKex::Hybrid => {
                let ct =
                    peer_payload
                        .kem_ciphertext
                        .as_ref()
                        .ok_or(KexError::MalformedKemPayload(
                            "hybrid negotiated but the responder sent no KEM ciphertext",
                        ))?;
                let own_kem = self
                    .kem_keypair
                    .as_ref()
                    .ok_or(KexError::MalformedKemPayload(
                        "hybrid negotiated but local state has no KEM keypair",
                    ))?;
                let ss_pq = kem_decapsulate(&own_kem.private_key, ct)
                    .map_err(|e| KexError::DecapsulateFailed(format!("{e:?}")))?;
                combine(Some(&ss_pq), &classical, negotiated)
            }
            NegotiatedKex::ClassicalOnly => combine(None, &classical, negotiated),
        }
    }
}

/// Responder-side accumulator: holds the derived shared inputs until the
/// transport is ready to finalize the channel secret.
pub struct KexFinisher {
    negotiated: NegotiatedKex,
    pq_secret: Option<QantoKEMSharedSecret>,
    classical_secret: [u8; 32],
}

impl KexFinisher {
    /// Derive the responder's channel secret (identical to the initiator's).
    pub fn finish(self) -> KexResult<ChannelSecret> {
        combine(
            self.pq_secret.as_ref(),
            &self.classical_secret,
            self.negotiated,
        )
    }
}

/// Combine the leg secrets into the channel secret via HKDF-SHA-256.
///
/// This is the exact, KAT-pinned recipe from the module docs. The PQ secret
/// leads the IKM (X-Wing-style ordering); each mode uses its own salt+info
/// domain so hybrid and classical-only secrets can never collide.
pub fn combine(
    pq_secret: Option<&QantoKEMSharedSecret>,
    classical_secret: &[u8; 32],
    negotiated: NegotiatedKex,
) -> KexResult<ChannelSecret> {
    match negotiated {
        NegotiatedKex::Hybrid => {
            let pq = pq_secret.ok_or(KexError::MissingPqSecret)?;
            if pq.as_bytes().len() != ML_KEM_768_SHARED_SECRET_LENGTH {
                return Err(KexError::MalformedKemPayload(
                    "PQ shared secret has the wrong length",
                ));
            }
            let mut ikm = Vec::with_capacity(ML_KEM_768_SHARED_SECRET_LENGTH + 32);
            ikm.extend_from_slice(pq.as_bytes());
            ikm.extend_from_slice(classical_secret);
            let hk = Hkdf::<Sha256>::new(Some(HYBRID_LABEL), &ikm);
            let mut okm = [0u8; CHANNEL_SECRET_LENGTH];
            hk.expand_multi_info(
                &[
                    HYBRID_LABEL,
                    b"/",
                    ALG_ID_ML_KEM_768,
                    b"/",
                    ALG_ID_P256_ECDH,
                ],
                &mut okm,
            )
            .expect("32 bytes is a valid HKDF-SHA-256 output length");
            ikm.zeroize();
            Ok(ChannelSecret(okm))
        }
        NegotiatedKex::ClassicalOnly => {
            if pq_secret.is_some() {
                return Err(KexError::UnexpectedPqSecret);
            }
            let hk = Hkdf::<Sha256>::new(Some(CLASSICAL_LABEL), classical_secret);
            let mut okm = [0u8; CHANNEL_SECRET_LENGTH];
            hk.expand_multi_info(&[CLASSICAL_LABEL, b"/", ALG_ID_P256_ECDH], &mut okm)
                .expect("32 bytes is a valid HKDF-SHA-256 output length");
            Ok(ChannelSecret(okm))
        }
    }
}

/// The derived channel secret. Zeroized on drop; Debug output is redacted.
#[derive(Clone, PartialEq, Eq, ZeroizeOnDrop)]
pub struct ChannelSecret([u8; CHANNEL_SECRET_LENGTH]);

impl ChannelSecret {
    /// Raw channel-secret bytes (32).
    pub fn as_bytes(&self) -> &[u8; CHANNEL_SECRET_LENGTH] {
        &self.0
    }

    /// The confirmation tag the RESPONDER attaches to its handshake reply.
    /// Derived from the channel secret under its own domain so a tag can
    /// never be replayed as a secret.
    pub fn responder_confirmation_tag(&self) -> [u8; CONFIRM_TAG_LENGTH] {
        let hk = Hkdf::<Sha256>::new(Some(CONFIRM_LABEL), &self.0);
        let mut tag = [0u8; CONFIRM_TAG_LENGTH];
        hk.expand_multi_info(&[HYBRID_LABEL, b"/kex-confirm"], &mut tag)
            .expect("32 bytes is a valid HKDF-SHA-256 output length");
        tag
    }

    /// Constant-time verification of the responder's confirmation tag.
    /// A mismatch means the two sides did NOT derive the same secret — the
    /// caller must abort the handshake.
    pub fn verify_responder_confirmation(&self, tag: &[u8]) -> bool {
        if tag.len() != CONFIRM_TAG_LENGTH {
            return false;
        }
        let expected = self.responder_confirmation_tag();
        expected.as_slice().ct_eq(tag).unwrap_u8() == 1
    }
}

impl std::fmt::Debug for ChannelSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChannelSecret([REDACTED])")
    }
}

/// NIST P-256 ECDH over the native Qanto key encodings (X || Y public, raw
/// scalar private). Uses the same `p256` crate that backs the native ECDSA
/// implementation; point validity is enforced by the curve library (an
/// invalid or identity point is rejected, never accepted).
fn p256_ecdh(
    secret: &QantoP256PrivateKey,
    peer_public: &QantoP256PublicKey,
) -> KexResult<[u8; 32]> {
    use p256::{elliptic_curve::sec1::FromEncodedPoint, EncodedPoint};

    let sk = p256::SecretKey::from_bytes(
        p256::elliptic_curve::FieldBytes::<p256::NistP256>::from_slice(secret.as_bytes()),
    )
    .map_err(|_| KexError::EcdhFailed("local secret is not a valid P-256 scalar"))?;

    // Native encoding is X || Y; rebuild the SEC1 uncompressed point.
    let mut sec1 = [0u8; 1 + P256_PUBLIC_KEY_LENGTH];
    sec1[0] = 0x04;
    sec1[1..].copy_from_slice(peer_public.as_bytes());
    let encoded = EncodedPoint::from_bytes(sec1)
        .map_err(|_| KexError::MalformedClassicalPayload("peer public key is not valid SEC1"))?;
    let pk = p256::PublicKey::from_encoded_point(&encoded)
        .into_option()
        .ok_or(KexError::MalformedClassicalPayload(
            "peer public key is not a valid P-256 point",
        ))?;

    let shared =
        p256::elliptic_curve::ecdh::diffie_hellman(&sk.to_nonzero_scalar(), pk.as_affine());
    let mut out = [0u8; 32];
    out.copy_from_slice(shared.raw_secret_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use rand::{rngs::StdRng, Rng, SeedableRng};

    use super::*;
    use crate::qanto_native_crypto::ML_KEM_768_CIPHERTEXT_LENGTH;

    fn caps_of(offer: KexOffer) -> Vec<String> {
        offer.capabilities().iter().map(|s| s.to_string()).collect()
    }

    /// Runs a complete in-memory handshake between two states and returns
    /// both derived secrets. Mirrors the transport's 2-flight flow.
    fn run_handshake(
        initiator: KexState,
        responder: KexState,
        rng: &mut StdRng,
    ) -> KexResult<(ChannelSecret, ChannelSecret)> {
        let i_caps = caps_of(initiator.offer());
        let r_caps = caps_of(responder.offer());
        let m1 = initiator.payload();

        // RESPONDER: read M1 (caps + payload), negotiate, respond.
        let negotiated_r = negotiate(responder.offer(), &i_caps)?;
        let r_payload = responder.payload();
        let (reply, finisher) = responder.responder_respond(&m1, negotiated_r, rng)?;
        let responder_secret = finisher.finish()?;

        let m2 = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public,
            kem_ciphertext: reply.kem_ciphertext,
        };

        // INITIATOR: read M2, negotiate, finish, verify confirmation.
        let negotiated_i = negotiate(initiator.offer(), &r_caps)?;
        assert_eq!(negotiated_r, negotiated_i, "negotiation must be symmetric");
        let initiator_secret = initiator.initiator_finish(&m2, negotiated_i)?;
        if negotiated_i == NegotiatedKex::Hybrid {
            assert!(
                initiator_secret
                    .verify_responder_confirmation(&responder_secret.responder_confirmation_tag()),
                "responder confirmation must verify on a healthy handshake"
            );
        }
        Ok((initiator_secret, responder_secret))
    }

    #[test]
    fn negotiation_matrix() {
        let hybrid = KexOffer::HybridMlKem768P256;
        let classical = KexOffer::ClassicalP256Only;

        // PQ + PQ -> hybrid
        assert_eq!(
            negotiate(hybrid, &caps_of(hybrid)).unwrap(),
            NegotiatedKex::Hybrid
        );
        // PQ + classic -> classical (the transport logs the loud warn)
        assert_eq!(
            negotiate(hybrid, &caps_of(classical)).unwrap(),
            NegotiatedKex::ClassicalOnly
        );
        // classic + PQ -> classical (classical-only side cannot do hybrid)
        assert_eq!(
            negotiate(classical, &caps_of(hybrid)).unwrap(),
            NegotiatedKex::ClassicalOnly
        );
        // classic + classic -> classical
        assert_eq!(
            negotiate(classical, &caps_of(classical)).unwrap(),
            NegotiatedKex::ClassicalOnly
        );
        // peer with no KEX caps at all -> hard abort, never plaintext
        let no_caps: Vec<String> = vec!["qanto-v1".to_string(), "compression:zstd".to_string()];
        assert_eq!(
            negotiate(hybrid, &no_caps),
            Err(KexError::NoSharedAlgorithm {
                local: format!("{hybrid:?}"),
                peer: format!("{no_caps:?}"),
            })
        );
    }

    #[test]
    fn capability_encoding_roundtrip() {
        assert_eq!(
            KexOffer::from_capability(CAP_HYBRID),
            Some(KexOffer::HybridMlKem768P256)
        );
        assert_eq!(
            KexOffer::from_capability(CAP_CLASSICAL),
            Some(KexOffer::ClassicalP256Only)
        );
        assert_eq!(KexOffer::from_capability("encryption:kyber768"), None);
        // The hybrid offer must also advertise the classical capability so
        // the negotiated fallback stays discoverable.
        assert_eq!(
            KexOffer::HybridMlKem768P256.capabilities(),
            [CAP_HYBRID, CAP_CLASSICAL]
        );
    }

    #[test]
    fn full_handshake_roundtrip_both_sides_derive_identical_secret() {
        let mut rng = StdRng::from_seed([7u8; 32]);
        for round in 0..8 {
            let initiator = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
            let responder = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
            let (i_secret, r_secret) = run_handshake(initiator, responder, &mut rng)
                .unwrap_or_else(|e| panic!("round {round}: hybrid handshake failed: {e}"));
            assert_eq!(
                i_secret.as_bytes(),
                r_secret.as_bytes(),
                "round {round}: sides derived different channel secrets"
            );
            assert_eq!(i_secret.as_bytes().len(), CHANNEL_SECRET_LENGTH);
        }
    }

    #[test]
    fn classical_fallback_roundtrip_when_peer_lacks_pq() {
        let mut rng = StdRng::from_seed([11u8; 32]);
        for round in 0..8 {
            // PQ-capable initiator meets a PQ-less peer.
            let initiator = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
            let responder = KexState::new(&mut rng, KexOffer::ClassicalP256Only);
            let (i_secret, r_secret) = run_handshake(initiator, responder, &mut rng)
                .unwrap_or_else(|e| panic!("round {round}: fallback handshake failed: {e}"));
            assert_eq!(i_secret.as_bytes(), r_secret.as_bytes());
        }
        // And the mirror image: PQ-less initiator, PQ-capable responder.
        let mut rng = StdRng::from_seed([12u8; 32]);
        let initiator = KexState::new(&mut rng, KexOffer::ClassicalP256Only);
        let responder = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let (i_secret, r_secret) =
            run_handshake(initiator, responder, &mut rng).expect("mirror fallback handshake");
        assert_eq!(i_secret.as_bytes(), r_secret.as_bytes());
    }

    #[test]
    fn hybrid_and_classical_only_secrets_differ() {
        // Domain separation: the same classical inputs under different
        // negotiated modes must produce different channel secrets.
        let mut rng = StdRng::from_seed([13u8; 32]);
        let classical_ss: [u8; 32] = rng.r#gen();
        let pq_ss = QantoKEMSharedSecret::from_bytes(&[9u8; 32]).unwrap();
        let hybrid = combine(Some(&pq_ss), &classical_ss, NegotiatedKex::Hybrid).unwrap();
        let classical = combine(None, &classical_ss, NegotiatedKex::ClassicalOnly).unwrap();
        assert_ne!(hybrid.as_bytes(), classical.as_bytes());
    }

    #[test]
    fn combine_fails_visibly_on_leg_mismatch() {
        let mut rng = StdRng::from_seed([14u8; 32]);
        let classical_ss: [u8; 32] = rng.r#gen();
        // Hybrid without the PQ secret: hard error, never a silent downgrade.
        assert_eq!(
            combine(None, &classical_ss, NegotiatedKex::Hybrid),
            Err(KexError::MissingPqSecret)
        );
        // Classical-only with a stray PQ secret: loud caller-bug error.
        let pq_ss = QantoKEMSharedSecret::from_bytes(&[9u8; 32]).unwrap();
        assert_eq!(
            combine(Some(&pq_ss), &classical_ss, NegotiatedKex::ClassicalOnly),
            Err(KexError::UnexpectedPqSecret)
        );
    }

    #[test]
    fn malformed_kem_payloads_abort_handshake() {
        let mut rng = StdRng::from_seed([21u8; 32]);
        let initiator = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let responder = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let r_payload = responder.payload();
        let i_payload = initiator.payload();

        // (a) Encapsulation key with the wrong length.
        let bad_len = KexPayload {
            classical_public: i_payload.classical_public,
            kem_public: Some(QantoKEMPublicKey(vec![0u8; 100])),
            kem_ciphertext: None,
        };
        let negotiated = NegotiatedKex::Hybrid;
        assert!(matches!(
            responder.responder_respond(&bad_len, negotiated, &mut rng),
            Err(KexError::MalformedKemPayload(_))
        ));

        // (b) Hybrid negotiated but no ciphertext at all.
        let no_ct = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public.clone(),
            kem_ciphertext: None,
        };
        assert!(matches!(
            initiator.initiator_finish(&no_ct, negotiated),
            Err(KexError::MalformedKemPayload(_))
        ));

        // (c) Truncated ciphertext.
        let real = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let truncated = QantoKEMCiphertext(vec![0u8; ML_KEM_768_CIPHERTEXT_LENGTH - 1]);
        let with_truncated = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public,
            kem_ciphertext: Some(truncated),
        };
        assert!(matches!(
            real.initiator_finish(&with_truncated, negotiated),
            Err(KexError::DecapsulateFailed(_))
        ));
    }

    #[test]
    fn garbage_encapsulation_key_is_caught_by_key_confirmation() {
        // A 1184-byte garbage encapsulation key has the right LENGTH, so the
        // structural gate passes and encapsulation succeeds — but the two
        // sides cannot derive the same PQ secret. The responder's
        // confirmation tag is what turns this into a visible handshake
        // abort instead of a silently corrupted channel.
        use rand::Rng;

        let mut rng = StdRng::from_seed([22u8; 32]);
        let garbage_ek = QantoKEMPublicKey({
            let mut v = vec![0u8; ML_KEM_768_PUBLIC_KEY_LENGTH];
            rng.fill(&mut v[..]);
            v
        });

        let mut rng2 = StdRng::from_seed([23u8; 32]);
        let initiator = KexState::new(&mut rng2, KexOffer::HybridMlKem768P256);
        let i_payload = initiator.payload();
        let responder = KexState::new(&mut rng2, KexOffer::HybridMlKem768P256);
        let r_payload = responder.payload();

        // The initiator's flight-1 payload carries the GARBAGE key.
        let m1 = KexPayload {
            classical_public: i_payload.classical_public,
            kem_public: Some(garbage_ek),
            kem_ciphertext: None,
        };
        let (reply, finisher) = responder
            .responder_respond(&m1, NegotiatedKex::Hybrid, &mut rng2)
            .expect("responder encapsulation succeeds on garbage ek");
        let responder_secret = finisher.finish().expect("responder derives a secret");

        let m2 = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public,
            kem_ciphertext: reply.kem_ciphertext,
        };
        let initiator_secret = initiator
            .initiator_finish(&m2, NegotiatedKex::Hybrid)
            .expect("initiator decapsulation succeeds (implicit rejection)");
        // The secrets differ; the confirmation tag exposes the mismatch.
        assert!(
            !initiator_secret
                .verify_responder_confirmation(&responder_secret.responder_confirmation_tag()),
            "confirmation MUST fail for a garbage encapsulation key"
        );
    }
}

/// Known-answer tests for the combined hybrid derivation.
///
/// Anchors (external, not self-referential):
///  * ML-KEM-768 leg: NIST ACVP internalProjection vector (vsId 42, case 0) —
///    the same battery as `qanto_native_crypto`'s wrapper KAT. Deterministic
///    encapsulation must reproduce the ACVP ciphertext + shared secret; the
///    wrapper byte path must decapsulate to the same secret.
///  * Classical leg: the native wrapper must derive the PUBLISHED RFC 6979
///    A.2.5 P-256 test public key from its private scalar, and the fixed scalar
///    pair's ECDH shared secret must equal an independent OpenSSL computation
///    (`cryptography`/OpenSSL, cross-checked at authoring time).
///  * The combined HKDF outputs (hybrid secret, classical-only secret,
///    confirmation tag) are pinned to exact hex derived from those anchored
///    inputs. Any future change to the recipe, ordering, labels, or HKDF usage
///    breaks these pins loudly.
#[cfg(test)]
mod hybrid_kat_tests {
    use super::*;
    use crate::qanto_native_crypto::QantoKEMPrivateKey;

    // --- NIST ACVP ML-KEM-768 vector (vsId 42, case 0) ---
    const KAT_EK_HEX: &str = "9c6839354086919bc7b8a547ff18b523075fd1706856400952489e4cd13ed8b17a817a3076e0947b860ec9558bd9d3c94df5418a7a7301763999c09996715ce32aacfef767a44969925949cc9b8120cb78953bcf6fb8282427cb3f4cbbc50ab23274493a8ba7e5c09088160fda731b55980867912bac53125b27073bb502afac5e74973e0f3601dc50ce08cc7f3fa44ce331a43f9673be745295e693077264a8e238f0a912c0a59c44d561e2a8bd831541fe869b3110b051100db3517f87510ecad8651ce4998bb648002ba41a5351fa2a4ed94a58cb707214a59f8876176cf82fceb99364971c7c0896e8b62c0544463ff101983c2045981ccd9173eb33ba18483ed915bd11ea950db3a8787c105263242e3a64c748b8b1a5947880c5bf3896e08b4b9916a39fd70c2ff8bd041a2b18e251d16a276e38100a613ea96a86cb3652dcc83f2d31cd9f8b79e42541a66752d191436cf5b5d8350ee7835cdb122855392c1da5c33fda12ad1028f2806861a2ab9c63785fd11e220346322c250936ab819254734a8dc9241971ac90cda6696adb90d1e327dc977841aba38324c8fb2092784942003a0808e5546d034592f03bacc19e3138c9070ccea80a933d536c49e4771091af8a70207d474574c64b9f1c8e47224174061117e98c18897a7b1b3c4478c6558c321a89a84b6c508947cb61c89204fbca43bcaa1d688f768b02e50babebf0c5fb8962b2355973c4193fa92e0ce4b9f8473e154828c986bf63e1cd985c6f0462c9b4374594d226c5e99b8a844978db8dd2839e27138aacf75e917635cec4b407a54f184c22f62981b9f4552fb334ff2b7ff68b470fd61b993c32581cc0f39881a5a6a769a60297f4b0579acbf52a8abb143885886245ca2636e20498959e4f2857ab96706e6409c4164ba88c7193e568e4446120215a6d8499c6b4bc559628a9f481c7db51e2e10df1f4339a647b4ccc0405b79f70a90ca9a8ad07789222ba6e66c3aff42b61baa637af15126c88b2e210a7cad9cb08cbb5123a7f9bb4ad63daaea6b43f9aaba561212823cb898a676c967b2d64f4b6333439f8993bd7b19687248926e077a9700431a59157b9668ee022b6d31343f15c08f14488877dfb30a552c06f96a16f354b9a3f19090b32a043b43256ba5b1088b56a4125588c8746d4099ea21c4f33ad8c5c7c32286dee2ca76fc2651d57aee9d847824ac609b5bfd5c87316c2afe0e153d6326af89987ecb70cf0a0a77fa000e0e0acc2685e2317429c3a7513f42873cb98f669703ae9146919226db58d6c2b93b6f50c7cdab677b505945a0f2523886c1b82a6a7cc7eba9251096d88360d7ef6473acbcd359a0d20414b95c209b2413b1483a3a061386377b28e3896bcd8c5e2692681cc803e1694efb6ce353082ffca4079ea9bb7b2025bcb68990466ed2803ab11516d80325dc4cde3da9e020653e084c45f837c88711df3aa6075741c1283121c8b1c691013969a62b2563e556206cf0810848691c7c408d018617a7300ad943e189a9b44512ef13b669831392f1329e2ac7c623aa044223079139b7f1c213e93682ed86165468377d40884310163a5539f27745e667adf506896ba933b002e4d50b2497ecff09d0bbca4f7e6f9db9e10c643d23701bd6385e163cf71c1e919a6e20a";
    const KAT_M_HEX: &str = "4e77596168711e913965d8175ac3bd76aab08b7f9385a02ae883cf6c6e17dd81";
    const KAT_CT_HEX: &str = "0385e8044d17e2b96b3f50ed28c2502216322ac33f69d2ce34f0a11e9b3de339aebe98283a6010a34bdc98b0e5bbe142a38575da305066331d8d11d161f512b4b56b60fd049dfee3771473253a0310cd842c71cb7734474bfbdbbadd2b9b87c37804d8558b00d77b1f79f0fd2c94552a8d3b19fdd6a5511c4ebeea40aa839a489aec636b510bf51bf3782f24f53f752ee2db9fb4964e8379d0fa70603cb8c2c7293bc35a56b818257b65fbe6b2c98178b61d7ceb58c7e1a9100650a945c739e3603c188ba3c179823950c6d874d7fc8f8ddb7a9ee941f4a78a0f8a1eae080d4d77893aaefb0db452659b0275d171736390a1b23661c69058869a8c4d0bb46d1655858162012a057c7c067fd035d47d5d627e3cd27cd3ca021a34f8db6695c7e581ece67d898482d509e4df61dce5bbdfaac89465a9209c547b4263e9155940f8fcb1da3a4a7d25df2969f31644741a8c6fe8065d5f176214a4db8fe76bf41869b0f22e1f5cf5c34a5067b1d9f39f3ab4b0b9f6330d7cf6ec7477b53d9223fa70e4c680d49b32883d92b50c53cf9e61915437cf57eca49d6bbc88c64ccb222d4f20227cccd4f7e7c21f95ce74d6ab5dece17f600ad1715248648e4d1af6fe41a02023eb5cff871ec654756b7d156e601e82827e17dd0fe4f5357136120a810506a40f28a0b860c3ce75bf7796653327939b507043ab8be0175a9b312319818063ac40302eb42452da0b1cb9e3c2e43c49d740a03ac1b9057fb44eff830d548d12585f50dbaf7404c2dfa7f4403db8b7cee65df528f575c7f552d0632553fc6c90a3b09c1114492392c165e9b1b0a10e9556c72cde2bb23df6da784521249eec542012ec33599b97b95ff5234158a6d553b3bbae9704e630d64a66d658f74f27c8c30237e87686fb04551bb128d917305173e2788883352a0216fd8d0035d748c9b42a600073adba73f851bb5eca287ad325a3a3561769868c56e6d84fb661ed5a41649342ea342f82be528fd9bb4f492452c0a9426ed8677113ec6f1cac51233f0520425c3b27acfaa0d25a07bc2ca01115c90432ed14a1f4dda693c6e704a16bece8972d8218b62cec4f255058988b224d86f2bde4b221a3c672cb744ca8f9158a4e5c97d0c56af5dfc1c5f0191f64cb6d7ab86b14432eceb5a3ed77a8d3ea651a07c9a0cf95e631f41c2ab29191f66dd9a73271f47a455999c5fc8391550bbb346ca1bcad598a32a50cb52281156874f36de9d8ea5860d99703ea3f4907c640b47a75a285b4347845cd6c94407995f569fd8a4b12461d8236e4015ae000e2acaf2bd9f8d28377ec0d9e4cae714c481c5abae37448b3f84a291b84b4213c8fe1f6e0fdfa1a6d1a52c974f795c5947f667a8dbe162983ec0c71c0f0237e6ed8bcb7ac9e4c73b5a1ed85fd5e0fa2810c842d484d6f9dfcc8472f05683d9d1144ef6c36294bd06a019efec202fc46288eba2ade82aa3363faf32b9b027c75a7d615845cf2ec538141f1746009737600f697cc8d90c80c1e19f1ab2c08646c0e3958";
    const KAT_SS_HEX: &str = "79d74f6c6c2d916bec47bd828fd9b67295a37f54927fab1263c0d122f1c6f1ed";
    const KAT_DK_HEX: &str = "54027a27bc42346bce5e19b84b074781179cbda19557105f95a0639c61357dc89a0bba38a8b9201726219434905dd2bbd5f7a57fd2135ce12c094b5829f97e40fa7ae08b579322cd2e87a4b060c095c1283af19ab5761fcd5a5b556388f8582a8d941f6974857afb4efa624715772b04fa5a860999fbec9a3e3502ebd7879cd48b2b2885a9927845ab292395944c1b874dea356bec5c34bc10d7aa9ece2630d3276c0f248d70549456c70b7cf6078830b7116197264179b1825a2e8bbcf6119b81a7b9f1a3b1ce91aa2112be43fbba23dc780d34085f3730be10a824b7b0cbb6b3e54a6ce42281b72680df4b40631a173f60b92c306392e09821b771e7ab211183678b58a81340c8e1e13b49d86422d506b2024bfa974201506d9a2a099ca679c4f36ce2d6a0ee56a04f9115b9503f27a328ac49c846a4397268909439bfac8966520758cd43109944a2eb9507767406d6f08cc569792ffba976b08132c3236bf4be514baf92470b3ec70cf3077b90875831877e852b45bd1a8ddc2b9368a721d83c6cea305d2ef50031051bb3a395934ab950485ec8315c3375940be62ee333647f16718734b1ec81c4cc1902761689e72acf695b8834b04b90583adbe13bbc731c8c33cb695154f540825e84b27c8739d2962c8230ae3e09286ddc069de52937e18d0840ad339caa6d55418bfb400e83bff410a56b76c8d8d35b7b7ab2ced23912f7c4cda590980a2306ca9cbe87a4c7f5babce351c064a984236e2de2511c74aea2226648a80d830822b00b417501574e1c1412c32a323894ddbc629c4c30b1d7645893b4c1643b5f12729f2a389cf38f2045807049028271592900a79066b92159a75d5c08683c4696ca5e0ae10036b5c9df34cf61688ebc024f0ce78e26f3a329ac36bb22050ae7439a86bda6673bd4250f354653ac77990ffb215ba1c8cbe0a4f4cb3818c926215519a6e257e407a5a02470141cba499999ad053cfd89b106c855e7daa8734218ed061ba9ba82119805940a4a67e4c1e162a9c58a93698bc82f620d5bd761d2f5795a512d74753bf4881d34d476a826923d534928b77c52b3b7b28b48d6867799165412815eb7b5a79d184c12918908b410d7405e7baca50f0067825262004a9f739c7d569a6915c30c4a624c4cf7c9a559c13ec540759baea5a32715f1815e79bc23836eb96726bbc787ad1a25aa2a4783c78bce9aa05e9234c9e938c73a6e89cb1f00878b687b1bdb453e7c60203f8c91755ca7b3ea763601708ac6a4ee8b05a42b7f8941006803ab66288718807214166519eb8a57c897efd80dd346a103aa4e8fa4285cf5b2d87448f110647e7a20de210010751afe70b4da1c662210548dd8c0ea5aafd26b0363a85bf675bc0d8a77e6187ae5c041d8779dd770a4a7917317a48222573c940419269193dfeb7b41022cfa6009d3b48dee229f0d220a9960707d95292a9aba8a1bab48647be125ac1fe33a55918870b59c2a1005f8b2acaa659aa312033b6c9518f38d03581112a307907779b0f199c7471a8e7a7226ac6f87a420291b8d841bb79d5974642c29ce11aa36149d321780aa32910aa00333e738504c14b725921c8c8fd956805b7597f7e632d1a8619c6839354086919bc7b8a547ff18b523075fd1706856400952489e4cd13ed8b17a817a3076e0947b860ec9558bd9d3c94df5418a7a7301763999c09996715ce32aacfef767a44969925949cc9b8120cb78953bcf6fb8282427cb3f4cbbc50ab23274493a8ba7e5c09088160fda731b55980867912bac53125b27073bb502afac5e74973e0f3601dc50ce08cc7f3fa44ce331a43f9673be745295e693077264a8e238f0a912c0a59c44d561e2a8bd831541fe869b3110b051100db3517f87510ecad8651ce4998bb648002ba41a5351fa2a4ed94a58cb707214a59f8876176cf82fceb99364971c7c0896e8b62c0544463ff101983c2045981ccd9173eb33ba18483ed915bd11ea950db3a8787c105263242e3a64c748b8b1a5947880c5bf3896e08b4b9916a39fd70c2ff8bd041a2b18e251d16a276e38100a613ea96a86cb3652dcc83f2d31cd9f8b79e42541a66752d191436cf5b5d8350ee7835cdb122855392c1da5c33fda12ad1028f2806861a2ab9c63785fd11e220346322c250936ab819254734a8dc9241971ac90cda6696adb90d1e327dc977841aba38324c8fb2092784942003a0808e5546d034592f03bacc19e3138c9070ccea80a933d536c49e4771091af8a70207d474574c64b9f1c8e47224174061117e98c18897a7b1b3c4478c6558c321a89a84b6c508947cb61c89204fbca43bcaa1d688f768b02e50babebf0c5fb8962b2355973c4193fa92e0ce4b9f8473e154828c986bf63e1cd985c6f0462c9b4374594d226c5e99b8a844978db8dd2839e27138aacf75e917635cec4b407a54f184c22f62981b9f4552fb334ff2b7ff68b470fd61b993c32581cc0f39881a5a6a769a60297f4b0579acbf52a8abb143885886245ca2636e20498959e4f2857ab96706e6409c4164ba88c7193e568e4446120215a6d8499c6b4bc559628a9f481c7db51e2e10df1f4339a647b4ccc0405b79f70a90ca9a8ad07789222ba6e66c3aff42b61baa637af15126c88b2e210a7cad9cb08cbb5123a7f9bb4ad63daaea6b43f9aaba561212823cb898a676c967b2d64f4b6333439f8993bd7b19687248926e077a9700431a59157b9668ee022b6d31343f15c08f14488877dfb30a552c06f96a16f354b9a3f19090b32a043b43256ba5b1088b56a4125588c8746d4099ea21c4f33ad8c5c7c32286dee2ca76fc2651d57aee9d847824ac609b5bfd5c87316c2afe0e153d6326af89987ecb70cf0a0a77fa000e0e0acc2685e2317429c3a7513f42873cb98f669703ae9146919226db58d6c2b93b6f50c7cdab677b505945a0f2523886c1b82a6a7cc7eba9251096d88360d7ef6473acbcd359a0d20414b95c209b2413b1483a3a061386377b28e3896bcd8c5e2692681cc803e1694efb6ce353082ffca4079ea9bb7b2025bcb68990466ed2803ab11516d80325dc4cde3da9e020653e084c45f837c88711df3aa6075741c1283121c8b1c691013969a62b2563e556206cf0810848691c7c408d018617a7300ad943e189a9b44512ef13b669831392f1329e2ac7c623aa044223079139b7f1c213e93682ed86165468377d40884310163a5539f27745e667adf506896ba933b002e4d50b2497ecff09d0bbca4f7e6f9db9e10c643d23701bd6385e163cf71c1e919a6e20a03ecc855c2acd21b09157de2efb9a09fb3550dfee752404bdec48383110bb08f4faa97428d2ea7c8c4465ab3bb7600a9220b115e89ef378ee3c83c4aa9991c3a";

    // --- Fixed classical scalars (deterministic label hashes, in P-256 range) ---
    const KAT_CLASSICAL_SK_I_HEX: &str =
        "51bd5c36a416253f56e5b9ea210c1a30e17f908bdedfb014c6161d003340936b";
    const KAT_CLASSICAL_SK_R_HEX: &str =
        "d85e5ea3e4c96ae4cf39a86d1dbc2ec51996c72aa9c2c1ec27f81a607d41177a";
    /// ECDH(sk_i, pk_r) — independently computed with OpenSSL (`cryptography`).
    const KAT_CLASSICAL_SS_HEX: &str =
        "8a46401bc50d5a99f48b72fa9ca742dc5e6fdb6d5104dc61759c0b563d1b26d2";

    // --- RFC 6979 A.2.5 published P-256 test key (external anchor) ---
    const RFC6979_SK_HEX: &str = "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721";
    const RFC6979_QX_HEX: &str = "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6";
    const RFC6979_QY_HEX: &str = "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299";

    // --- Pinned combined outputs (HKDF-SHA-256 recipe) ---
    const KAT_HYBRID_SECRET_HEX: &str =
        "e736986525943e3ec112578ca232d96a458b3ab04c9bd8243e81a9e133f43414";
    const KAT_CLASSICAL_SECRET_HEX: &str =
        "8274e473c31bcbb5e90fc8699cbd9d882ea8b2ce637d7b6309e2be636398b8f2";
    const KAT_CONFIRM_TAG_HEX: &str =
        "b6fdc11487c7651b44fc9cefbb9428c0bbc60731601653f6c0490029184bcab9";

    #[test]
    fn ml_kem_leg_reproduces_nist_acvp_vector() {
        use ml_kem::{EncapsulateDeterministic as _, EncodedSizeUser};

        let ek_bytes = hex::decode(KAT_EK_HEX).unwrap();
        let ek_b =
            ml_kem::Encoded::<ml_kem::kem::EncapsulationKey<ml_kem::MlKem768Params>>::try_from(
                ek_bytes.as_slice(),
            )
            .unwrap();
        let ek = ml_kem::kem::EncapsulationKey::<ml_kem::MlKem768Params>::from_bytes(&ek_b);
        let m: [u8; 32] = hex::decode(KAT_M_HEX).unwrap().try_into().unwrap();
        let (ct, ss) = ek
            .encapsulate_deterministic(&ml_kem::B32::from(m))
            .expect("deterministic encapsulation");
        assert_eq!(
            ct.as_slice(),
            hex::decode(KAT_CT_HEX).unwrap().as_slice(),
            "ML-KEM-768 leg: ciphertext diverged from NIST ACVP"
        );
        assert_eq!(
            ss.as_slice(),
            hex::decode(KAT_SS_HEX).unwrap().as_slice(),
            "ML-KEM-768 leg: shared secret diverged from NIST ACVP"
        );

        // Wrapper byte path (what the transport actually runs).
        let kp = QantoKEMKeyPair {
            public_key: QantoKEMPublicKey::from_bytes(&ek_bytes).unwrap(),
            private_key: QantoKEMPrivateKey::from_bytes(&hex::decode(KAT_DK_HEX).unwrap()).unwrap(),
        };
        let ct_wrap = QantoKEMCiphertext::from_bytes(&hex::decode(KAT_CT_HEX).unwrap()).unwrap();
        let ss_wrap = kp.decapsulate(&ct_wrap).expect("wrapper decapsulation");
        assert_eq!(
            ss_wrap.as_bytes(),
            hex::decode(KAT_SS_HEX).unwrap().as_slice(),
            "ML-KEM-768 leg: wrapper decapsulation diverged from NIST ACVP"
        );
    }

    #[test]
    fn classical_leg_matches_external_anchors() {
        // (1) The native wrapper must derive the PUBLISHED RFC 6979 A.2.5
        //     public key from its private scalar.
        let rfc_sk =
            QantoP256PrivateKey::from_bytes(&hex::decode(RFC6979_SK_HEX).unwrap()).unwrap();
        let rfc_pk = rfc_sk.public_key();
        let mut expected_pk = Vec::with_capacity(64);
        expected_pk.extend_from_slice(&hex::decode(RFC6979_QX_HEX).unwrap());
        expected_pk.extend_from_slice(&hex::decode(RFC6979_QY_HEX).unwrap());
        assert_eq!(
            rfc_pk.as_bytes(),
            expected_pk.as_slice(),
            "native P-256 wrapper diverged from the published RFC 6979 A.2.5 key"
        );

        // (2) Fixed scalars -> ECDH shared secret equal to the independent
        //     OpenSSL computation.
        let sk_i =
            QantoP256PrivateKey::from_bytes(&hex::decode(KAT_CLASSICAL_SK_I_HEX).unwrap()).unwrap();
        let sk_r =
            QantoP256PrivateKey::from_bytes(&hex::decode(KAT_CLASSICAL_SK_R_HEX).unwrap()).unwrap();
        let ss_ir = p256_ecdh(&sk_i, &sk_r.public_key()).expect("ECDH i->r");
        assert_eq!(
            ss_ir.as_slice(),
            hex::decode(KAT_CLASSICAL_SS_HEX).unwrap().as_slice(),
            "classical leg diverged from the OpenSSL cross-checked shared secret"
        );
        // (3) ECDH commutativity on the fixed pair.
        let ss_ri = p256_ecdh(&sk_r, &sk_i.public_key()).expect("ECDH r->i");
        assert_eq!(ss_ir, ss_ri);
    }

    #[test]
    fn combined_channel_secrets_pin_exact_hex() {
        let pq_ss = QantoKEMSharedSecret::from_bytes(&hex::decode(KAT_SS_HEX).unwrap()).unwrap();
        let mut classical_ss = [0u8; CHANNEL_SECRET_LENGTH];
        classical_ss.copy_from_slice(&hex::decode(KAT_CLASSICAL_SS_HEX).unwrap());

        let hybrid =
            combine(Some(&pq_ss), &classical_ss, NegotiatedKex::Hybrid).expect("hybrid combine");
        assert_eq!(
            hex::encode(hybrid.as_bytes()),
            KAT_HYBRID_SECRET_HEX,
            "hybrid channel secret diverged from the pinned KAT"
        );

        let classical = combine(None, &classical_ss, NegotiatedKex::ClassicalOnly)
            .expect("classical-only combine");
        assert_eq!(
            hex::encode(classical.as_bytes()),
            KAT_CLASSICAL_SECRET_HEX,
            "classical-only channel secret diverged from the pinned KAT"
        );

        assert_eq!(
            hex::encode(hybrid.responder_confirmation_tag()),
            KAT_CONFIRM_TAG_HEX,
            "key-confirmation tag diverged from the pinned KAT"
        );

        // Determinism: recomputation over the same anchored inputs is exact.
        let again = combine(Some(&pq_ss), &classical_ss, NegotiatedKex::Hybrid).unwrap();
        assert_eq!(hybrid.as_bytes(), again.as_bytes());
    }
}
