//! Post-handshake frame encryption for the native QantoP2P transport.
//!
//! Closes the `Docs/TODO.md` "ML-KEM transport" gap's second half: the hybrid
//! key exchange ([`crate::hybrid_kex`]) already derives a per-connection
//! channel secret, but the frames exchanged AFTER the handshake still
//! travelled in the clear. This module turns that secret into a
//! ChaCha20-Poly1305 (RFC 8439) AEAD session cipher and is wired into the frame
//! read/write loop of [`crate::qanto_p2p`].
//!
//! # Key schedule
//!
//! Both DIRECTIONAL keys are derived from the 32-byte channel secret with
//! HKDF-SHA-256 under a dedicated domain, so a frame key never collides with
//! the KEX confirm tag or any other derived material:
//!
//! ```text
//! HKDF-SHA-256(salt = "qanto-p2p-frame-v1",
//!              ikm  = channel_secret,
//!              info = "qanto-p2p-frame-v1/i2r") -> 32-byte initiator->responder key
//! HKDF-SHA-256(salt = "qanto-p2p-frame-v1",
//!              ikm  = channel_secret,
//!              info = "qanto-p2p-frame-v1/r2i") -> 32-byte responder->initiator key
//! ```
//!
//! The initiator encrypts with the `i2r` key and decrypts with the `r2i`
//! key; the responder mirrors. Deriving independent keys per direction means
//! the two directions never share a key OR a nonce space.
//!
//! # Wire format (every frame after the handshake completes)
//!
//! ```text
//! [4-byte big-endian ciphertext length][AEAD ciphertext || 16-byte tag]
//!
//! plaintext       = frame_payload || [8-byte little-endian sequence number]
//! AAD             = [8-byte little-endian sequence number]
//! nonce (96-bit)  = [4-byte direction tag] || [8-byte little-endian seq]
//! ciphertext_len  = len(frame_payload) + 8 (seq) + 16 (tag)
//! frame_payload   = exactly what the pre-encryption transport wrote after
//!                   its length prefix: either "ZSTD"-magic-framed compressed
//!                   bytes or a bincode-serialized NetworkMessage
//! ```
//!
//! The handshake flights themselves remain as they were: the key-confirmation
//! tag of the hybrid KEX already authenticates them, and they must be
//! readable before the channel exists.
//!
//! # Nonces and sequence numbers
//!
//! Nonces are 96-bit: a 4-byte direction tag (`DIRECTION_I2R` = 0x00000001,
//! `DIRECTION_R2I` = 0x00000002) followed by the 8-byte little-endian
//! sequence counter. Sequences start at 0 per direction and strictly
//! increase; each direction's counter is independent, so nonce reuse is
//! impossible short of a 2^64-frame channel.
//!
//! # Replay / reorder / duplication policy: STRICT IN-ORDER
//!
//! The receiver tracks the next expected sequence number per direction and
//! decrypts with a nonce derived from it (the embedded sequence number is
//! additionally verified after the tag). Any frame whose sequence does not
//! match the expectation — a replay, a duplicate, a gap, a reordered frame —
//! produces a nonce the frame was not encrypted under, so the Poly1305 tag
//! fails and the frame is rejected. The policy is strict-in-order: there is
//! no gap-filling buffer, no retransmit layer, no grace window. The caller
//! (the P2P connection loop) treats ANY rejection as fatal: it logs a WARN
//! with the peer id and reason and DROPS the connection. No unauthenticated
//! bytes are ever passed to the message handlers, there is no plaintext
//! fallback, and there is no downgrade path.
//!
//! # Performance
//!
//! The seal/open paths work strictly in place on the caller's buffer:
//! sealing appends 8 (seq) + 16 (tag) bytes to the already-allocated payload
//! buffer and encrypts it there; opening decrypts the received buffer in
//! place and truncates the trailing sequence number. Neither path allocates
//! beyond the buffers the pre-encryption transport already allocated
//! (wire overhead: 28 bytes per frame = 4 length prefix + 8 seq + 16 tag).

use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    ChaCha20Poly1305, Key, Nonce,
};
use hkdf::Hkdf;
use sha2::Sha256;
use thiserror::Error;
use zeroize::Zeroize;

/// HKDF salt + info prefix domain for the frame-key schedule. Pins the keys
/// to this protocol version; changing it breaks the wire format (v1).
pub const FRAME_DOMAIN: &[u8] = b"qanto-p2p-frame-v1";

/// HKDF info for the INITIATOR -> RESPONDER direction key.
const INFO_I2R: &[u8] = b"qanto-p2p-frame-v1/i2r";

/// HKDF info for the RESPONDER -> INITIATOR direction key.
const INFO_R2I: &[u8] = b"qanto-p2p-frame-v1/r2i";

/// 4-byte direction tag mixed into every i2r nonce.
pub const DIRECTION_I2R: [u8; 4] = [0x00, 0x00, 0x00, 0x01];

/// 4-byte direction tag mixed into every r2i nonce.
pub const DIRECTION_R2I: [u8; 4] = [0x00, 0x00, 0x00, 0x02];

/// Size in bytes of the sequence number appended to every frame payload and
/// used as AAD.
pub const SEQ_LEN: usize = 8;

/// Size in bytes of the Poly1305 authentication tag.
pub const TAG_LEN: usize = 16;

/// Per-frame plaintext expansion: the appended sequence number plus the
/// AEAD tag.
pub const PLAINTEXT_OVERHEAD: usize = SEQ_LEN + TAG_LEN;

/// Per-frame wire overhead: the big-endian 4-byte ciphertext length prefix
/// plus [`PLAINTEXT_OVERHEAD`].
pub const WIRE_OVERHEAD: usize = 4 + PLAINTEXT_OVERHEAD;

/// Length in bytes of a ChaCha20-Poly1305 nonce (96-bit).
const NONCE_LEN: usize = 12;

/// The smallest possible ciphertext: an empty payload still carries its
/// sequence number and the authentication tag.
pub const MIN_CIPHERTEXT_LEN: usize = SEQ_LEN + TAG_LEN;

/// Errors surfaced while sealing or opening a frame. Every variant is fatal
/// for the connection by policy — the caller must drop the peer, never
/// ignore or retry on the same channel.
#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The received buffer is smaller than seq + tag.
    #[error("frame too short: {got} bytes, minimum is {min}")]
    TooShort {
        /// Actual ciphertext length.
        got: usize,
        /// Minimum acceptable ciphertext length.
        min: usize,
    },
    /// AEAD open failed: wrong key, tampered ciphertext/tag, or a frame from
    /// the wrong direction.
    #[error("AEAD open failed (wrong key, tampered frame, or foreign direction)")]
    DecryptFailed,
    /// The tag verified but the embedded sequence number differs from the
    /// expected one (malicious or corrupted sender).
    #[error("sequence mismatch: expected {expected}, frame carries {got}")]
    SequenceMismatch {
        /// Sequence the receiver expected (and decrypted under).
        expected: u64,
        /// Sequence embedded in the decrypted frame.
        got: u64,
    },
    /// The 64-bit sequence space for this direction is exhausted.
    #[error("sequence space exhausted for this connection")]
    SequenceExhausted,
    /// AEAD seal failed (unrecoverable cipher-state error).
    #[error("AEAD seal failed")]
    EncryptFailed,
}

/// One direction's cipher state: the AEAD keyed for that direction, its
/// 4-byte nonce tag, and the next sequence number to send (or expect).
struct DirectionState {
    cipher: ChaCha20Poly1305,
    dir_tag: [u8; 4],
    next_seq: u64,
}

/// Debug output never exposes key material or sequence state.
impl std::fmt::Debug for DirectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectionState")
            .field("cipher", &"[REDACTED]")
            .field("dir_tag", &self.dir_tag)
            .field("next_seq", &self.next_seq)
            .finish()
    }
}

impl DirectionState {
    fn nonce(&self, seq: u64) -> Nonce {
        nonce_for(&self.dir_tag, seq)
    }
}

/// Build the 96-bit nonce for a direction + sequence:
/// 4-byte direction tag || 8-byte little-endian sequence.
fn nonce_for(dir_tag: &[u8; 4], seq: u64) -> Nonce {
    let mut nonce = [0u8; NONCE_LEN];
    nonce[..4].copy_from_slice(dir_tag);
    nonce[4..].copy_from_slice(&seq.to_le_bytes());
    Nonce::from(nonce)
}

/// Derive one direction's frame key from the channel secret.
///
/// HKDF-SHA-256 with the module-domain salt and the direction's info label;
/// 32 output bytes (infallible for HKDF-SHA-256).
fn derive_direction_key(channel_secret: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(FRAME_DOMAIN), channel_secret);
    let mut okm = [0u8; 32];
    hk.expand(info, &mut okm)
        .expect("32 bytes is a valid HKDF-SHA-256 output length");
    okm
}

/// Post-handshake session cipher for ONE peer connection.
///
/// Holds both directional states (send + receive). NOT `Clone`: the sequence
/// counters must advance exactly once per frame in exactly one place, which
/// is the connection's single read/write loop task.
pub struct ChannelCipher {
    send: DirectionState,
    recv: DirectionState,
}

impl std::fmt::Debug for ChannelCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelCipher")
            .field("send", &self.send)
            .field("recv", &self.recv)
            .finish()
    }
}

impl ChannelCipher {
    /// Derive the session cipher from the channel secret established by the
    /// hybrid key exchange.
    ///
    /// `is_initiator` selects the direction mapping: the side that SENT its
    /// handshake first (outgoing connection) encrypts with the `i2r` key and
    /// decrypts with `r2i`; the responder mirrors.
    pub fn new(channel_secret: &[u8; 32], is_initiator: bool) -> Self {
        let i2r_key = derive_direction_key(channel_secret, INFO_I2R);
        let r2i_key = derive_direction_key(channel_secret, INFO_R2I);
        let (send_key, send_tag, recv_key, recv_tag) = if is_initiator {
            (i2r_key, DIRECTION_I2R, r2i_key, DIRECTION_R2I)
        } else {
            (r2i_key, DIRECTION_R2I, i2r_key, DIRECTION_I2R)
        };
        let cipher_for = |key: [u8; 32]| ChaCha20Poly1305::new(&Key::from(key));
        let send = DirectionState {
            cipher: cipher_for(send_key),
            dir_tag: send_tag,
            next_seq: 0,
        };
        let recv = DirectionState {
            cipher: cipher_for(recv_key),
            dir_tag: recv_tag,
            next_seq: 0,
        };
        // Direction keys live only inside the AEAD instances; scrub the
        // derivation outputs immediately.
        let mut send_key = send_key;
        let mut recv_key = recv_key;
        send_key.zeroize();
        recv_key.zeroize();
        Self { send, recv }
    }

    /// Encrypt one frame IN PLACE.
    ///
    /// `frame_payload` is overwritten: the sequence number is appended, the
    /// buffer is encrypted in place, and the 16-byte tag is appended, so on
    /// success the buffer is exactly `ciphertext || tag` — the bytes that go
    /// on the wire after the 4-byte big-endian length prefix. No allocation
    /// beyond the buffer's own growth (24 bytes).
    ///
    /// Returns the sequence number used. Sequence counters advance ONLY on
    /// success; a failed seal leaves the cipher state untouched.
    pub fn seal_in_place(&mut self, frame_payload: &mut Vec<u8>) -> Result<u64, FrameError> {
        if self.send.next_seq == u64::MAX {
            return Err(FrameError::SequenceExhausted);
        }
        let seq = self.send.next_seq;
        frame_payload.reserve(PLAINTEXT_OVERHEAD);
        frame_payload.extend_from_slice(&seq.to_le_bytes());
        let nonce = self.send.nonce(seq);
        // AAD binds the sequence number itself (defense in depth: the same
        // value also selects the nonce).
        let aad = seq.to_le_bytes();
        self.send
            .cipher
            .encrypt_in_place(&nonce, &aad, frame_payload)
            .map_err(|_| FrameError::EncryptFailed)?;
        self.send.next_seq += 1;
        Ok(seq)
    }

    /// Decrypt one received frame IN PLACE.
    ///
    /// `frame` must be exactly the bytes read off the wire after the
    /// 4-byte big-endian length prefix (`ciphertext || tag`). On success the
    /// buffer is truncated back to `frame_payload` and the frame's sequence
    /// number is returned. The frame is accepted only when it was encrypted
    /// under the NEXT expected sequence number of this direction: replays,
    /// duplicates, gaps and reorders all fail the tag check (strict in-order
    /// policy — see the module docs).
    ///
    /// The expected sequence advances ONLY on success.
    pub fn open_in_place(&mut self, frame: &mut Vec<u8>) -> Result<u64, FrameError> {
        if frame.len() < MIN_CIPHERTEXT_LEN {
            return Err(FrameError::TooShort {
                got: frame.len(),
                min: MIN_CIPHERTEXT_LEN,
            });
        }
        let expected = self.recv.next_seq;
        let nonce = self.recv.nonce(expected);
        let aad = expected.to_le_bytes();
        self.recv
            .cipher
            .decrypt_in_place(&nonce, &aad, frame)
            .map_err(|_| FrameError::DecryptFailed)?;
        // The tag verified under the predicted nonce; the plaintext now ends
        // with the sender's sequence number. It MUST equal the expectation —
        // verify without branching on secret-independent data (both operands
        // are public) and with the same constant-time care as the KEX tag.
        let seq_bytes: [u8; SEQ_LEN] = frame[frame.len() - SEQ_LEN..]
            .try_into()
            .map_err(|_| FrameError::DecryptFailed)?;
        let got = u64::from_le_bytes(seq_bytes);
        if got != expected {
            return Err(FrameError::SequenceMismatch { expected, got });
        }
        frame.truncate(frame.len() - SEQ_LEN);
        self.recv.next_seq += 1;
        Ok(got)
    }

    /// The next sequence number that will be attached to a SENT frame in
    /// this direction (exposed for diagnostics and tests).
    pub fn next_send_seq(&self) -> u64 {
        self.send.next_seq
    }

    /// The next sequence number this side expects to RECEIVE in its inbound
    /// direction (exposed for diagnostics and tests).
    pub fn next_recv_seq(&self) -> u64 {
        self.recv.next_seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET_A: [u8; 32] = [0x5Au8; 32];
    const SECRET_B: [u8; 32] = [0xA5u8; 32];

    fn init_pair(secret: &[u8; 32]) -> (ChannelCipher, ChannelCipher) {
        (
            ChannelCipher::new(secret, true),
            ChannelCipher::new(secret, false),
        )
    }

    #[test]
    fn round_trip_both_directions_interleaved() {
        let (mut init, mut resp) = init_pair(&SECRET_A);

        // i2r: initiator seals, responder opens.
        let mut f0 = b"block-payload-0".to_vec();
        assert_eq!(init.seal_in_place(&mut f0).unwrap(), 0);
        assert_eq!(resp.open_in_place(&mut f0).unwrap(), 0);
        assert_eq!(f0, b"block-payload-0");

        // r2i: responder seals, initiator opens.
        let mut f1 = b"ack-payload-1".to_vec();
        assert_eq!(resp.seal_in_place(&mut f1).unwrap(), 0);
        assert_eq!(init.open_in_place(&mut f1).unwrap(), 0);
        assert_eq!(f1, b"ack-payload-1");

        // Sequences advance strictly per direction across interleaving.
        for n in 1..5u64 {
            let mut fi = format!("i{n}").into_bytes();
            assert_eq!(init.seal_in_place(&mut fi).unwrap(), n);
            assert_eq!(resp.open_in_place(&mut fi).unwrap(), n);
            assert_eq!(fi, format!("i{n}").into_bytes());

            let mut fr = format!("r{n}").into_bytes();
            assert_eq!(resp.seal_in_place(&mut fr).unwrap(), n);
            assert_eq!(init.open_in_place(&mut fr).unwrap(), n);
            assert_eq!(fr, format!("r{n}").into_bytes());
        }
        assert_eq!(init.next_send_seq(), 5);
        assert_eq!(resp.next_recv_seq(), 5);
        assert_eq!(resp.next_send_seq(), 5);
        assert_eq!(init.next_recv_seq(), 5);
    }

    #[test]
    fn empty_and_large_payloads_round_trip() {
        let (mut init, mut resp) = init_pair(&SECRET_A);

        let mut empty = Vec::new();
        init.seal_in_place(&mut empty).unwrap();
        resp.open_in_place(&mut empty).unwrap();
        assert!(empty.is_empty());

        // 1 MiB frame (blocks can be large; MAX_MESSAGE_SIZE is 32 MiB).
        let mut big: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
        let expected = big.clone();
        init.seal_in_place(&mut big).unwrap();
        resp.open_in_place(&mut big).unwrap();
        assert_eq!(big, expected);
    }

    #[test]
    fn wire_format_shape() {
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let payload = b"shape".to_vec();
        let mut frame = payload.clone();
        init.seal_in_place(&mut frame).unwrap();
        // ciphertext_len = payload + 8 seq + 16 tag
        assert_eq!(frame.len(), payload.len() + PLAINTEXT_OVERHEAD);
        assert_eq!(frame.len(), payload.len() + 24);
        // It must open back to exactly the payload.
        resp.open_in_place(&mut frame).unwrap();
        assert_eq!(frame, payload);
        // Nonce layout: 4-byte direction tag || 8-byte LE seq.
        let nonce = nonce_for(&DIRECTION_I2R, 0x0102030405060708);
        assert_eq!(&nonce[..4], &DIRECTION_I2R);
        assert_eq!(
            &nonce[4..],
            &[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]
        );
    }

    #[test]
    fn tampered_ciphertext_is_rejected() {
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let mut frame = b"tamper-me".to_vec();
        init.seal_in_place(&mut frame).unwrap();

        // Flip a bit in the middle of the ciphertext (before the tag).
        let mid = frame.len() / 2;
        frame[mid] ^= 0x01;
        assert!(matches!(
            resp.open_in_place(&mut frame),
            Err(FrameError::DecryptFailed)
        ));
    }

    #[test]
    fn tampered_tag_is_rejected() {
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let mut frame = b"tag-flip".to_vec();
        init.seal_in_place(&mut frame).unwrap();

        // Flip a bit in the trailing 16-byte tag.
        let last = frame.len() - 1;
        frame[last] ^= 0x80;
        assert!(matches!(
            resp.open_in_place(&mut frame),
            Err(FrameError::DecryptFailed)
        ));
    }

    #[test]
    fn replayed_frame_is_rejected() {
        let (mut init, mut resp) = init_pair(&SECRET_A);

        let mut f0 = b"first".to_vec();
        init.seal_in_place(&mut f0).unwrap();
        let f0_wire = f0.clone();
        resp.open_in_place(&mut f0).unwrap();

        let mut f1 = b"second".to_vec();
        init.seal_in_place(&mut f1).unwrap();
        resp.open_in_place(&mut f1).unwrap();

        // Re-deliver the EXACT seq-0 frame after the receiver moved on.
        let mut replay = f0_wire;
        assert!(matches!(
            resp.open_in_place(&mut replay),
            Err(FrameError::DecryptFailed)
        ));
        // The receiver state was not advanced by the rejected frame.
        assert_eq!(resp.next_recv_seq(), 2);
    }

    #[test]
    fn reordered_and_skipped_frames_are_rejected_strict_in_order() {
        // Policy: STRICT IN-ORDER (documented in the module docs). A frame
        // that arrives with a gap before it is rejected immediately; there
        // is no gap-filling buffer, the connection is aborted by the caller.
        let (mut init, mut resp) = init_pair(&SECRET_A);

        let mut frames = Vec::new();
        for n in 0..3u64 {
            let mut f = format!("frame-{n}").into_bytes();
            init.seal_in_place(&mut f).unwrap();
            frames.push(f);
        }

        // Deliver seq 0, then SKIP seq 1 and deliver seq 2.
        resp.open_in_place(&mut frames[0]).unwrap();
        assert!(matches!(
            resp.open_in_place(&mut frames[2].clone()),
            Err(FrameError::DecryptFailed)
        ));
        assert_eq!(resp.next_recv_seq(), 1);
    }

    #[test]
    fn rejected_frame_does_not_advance_the_expectation() {
        // A skipped/reordered frame is rejected immediately AND leaves the
        // expectation untouched (state advances only on success). In the
        // live transport the connection is already dropped at this point
        // (strict in-order policy, handled by the connection loop); at the
        // cipher level the invariant is: a failed open consumes nothing.
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let mut f1 = b"one".to_vec();
        let mut f2 = b"two".to_vec();
        init.seal_in_place(&mut f1).unwrap(); // seq 0
        init.seal_in_place(&mut f2).unwrap(); // seq 1

        // Gap: seq 1 delivered against expectation 0 -> rejected.
        assert!(resp.open_in_place(&mut f2).is_err());
        assert_eq!(resp.next_recv_seq(), 0);

        // The in-order frame (seq 0) still verifies against the unchanged
        // expectation — and only then does the expectation advance.
        assert_eq!(resp.open_in_place(&mut f1).unwrap(), 0);
        assert_eq!(resp.next_recv_seq(), 1);
    }

    #[test]
    fn i2r_key_cannot_open_r2i_frames_and_vice_versa() {
        let (mut init, mut resp) = init_pair(&SECRET_A);

        // Initiator seals with i2r; feed it to the initiator's own OPEN path
        // (which is keyed r2i) -> must fail.
        let mut i_frame = b"from-initiator".to_vec();
        init.seal_in_place(&mut i_frame).unwrap();
        assert!(matches!(
            init.open_in_place(&mut i_frame.clone()),
            Err(FrameError::DecryptFailed)
        ));

        // Responder seals with r2i; feed it to the responder's own OPEN path
        // (keyed i2r) -> must fail.
        let mut r_frame = b"from-responder".to_vec();
        resp.seal_in_place(&mut r_frame).unwrap();
        assert!(matches!(
            resp.open_in_place(&mut r_frame.clone()),
            Err(FrameError::DecryptFailed)
        ));

        // Cross-delivery still works: each direction opens ONLY its own.
        assert!(resp.open_in_place(&mut i_frame).is_ok());
        assert!(init.open_in_place(&mut r_frame).is_ok());
    }

    #[test]
    fn wrong_secret_frames_are_rejected() {
        let (mut init, _) = init_pair(&SECRET_A);
        let (mut resp_wrong, _) = init_pair(&SECRET_B);

        let mut frame = b"secret-a".to_vec();
        init.seal_in_place(&mut frame).unwrap();
        assert!(matches!(
            resp_wrong.open_in_place(&mut frame),
            Err(FrameError::DecryptFailed)
        ));
    }

    #[test]
    fn embedded_sequence_mismatch_is_detected() {
        // A corrupted/malicious sender that holds the key can encrypt under
        // the EXPECTED nonce but embed a different sequence number. The tag
        // verifies (nonce + AAD match the expectation), and the explicit
        // embedded-seq check must still reject it.
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let expected = resp.recv.next_seq; // 0

        // Malicious seal: nonce for seq 0, AAD for seq 0, but the plaintext
        // carries seq 9.
        let mut frame = b"evil".to_vec();
        frame.extend_from_slice(&9u64.to_le_bytes());
        let aad = expected.to_le_bytes();
        init.send
            .cipher
            .encrypt_in_place(&init.send.nonce(expected), &aad, &mut frame)
            .unwrap();

        assert!(matches!(
            resp.open_in_place(&mut frame),
            Err(FrameError::SequenceMismatch {
                expected: 0,
                got: 9
            })
        ));
    }

    #[test]
    fn short_frames_are_rejected_structurally() {
        let (_, mut resp) = init_pair(&SECRET_A);
        let mut short = vec![0u8; MIN_CIPHERTEXT_LEN - 1];
        assert!(matches!(
            resp.open_in_place(&mut short),
            Err(FrameError::TooShort { got: 23, min: 24 })
        ));
    }

    #[test]
    fn key_schedule_matches_the_documented_recipe() {
        // Pin the key schedule: salt "qanto-p2p-frame-v1", info
        // "qanto-p2p-frame-v1/i2r" and "/r2i" over the channel secret. A
        // drift here breaks the wire format — this is the regression tripwire.
        let hk = Hkdf::<Sha256>::new(Some(FRAME_DOMAIN), &SECRET_A);
        let mut i2r = [0u8; 32];
        let mut r2i = [0u8; 32];
        hk.expand(INFO_I2R, &mut i2r).unwrap();
        hk.expand(INFO_R2I, &mut r2i).unwrap();

        // The implementation must match the documented recipe exactly.
        assert_eq!(derive_direction_key(&SECRET_A, INFO_I2R), i2r);
        assert_eq!(derive_direction_key(&SECRET_A, INFO_R2I), r2i);
        // The two directions MUST be different keys (different HKDF info).
        assert_ne!(i2r, r2i);

        // Round-trip works only because the directions interlock; prove the
        // derived keys are in use by checking a known frame through both
        // ciphers and pinning the first i2r ciphertext below.
        let (mut init_m, mut resp_m) = init_pair(&SECRET_A);
        let mut frame = b"kat".to_vec();
        init_m.seal_in_place(&mut frame).unwrap();
        resp_m.open_in_place(&mut frame).unwrap();
        assert_eq!(frame, b"kat");
    }

    #[test]
    fn frame_kat_pins_the_wire_bytes() {
        // Known-answer pin for the exact wire bytes of the first i2r frame
        // over a fixed secret (strengthens `key_schedule_matches_the_...`):
        // any change to key schedule, nonce layout, seq encoding or tag
        // ordering changes this hex and fails the test.
        let (mut init, mut resp) = init_pair(&SECRET_A);
        let mut frame = b"kat".to_vec();
        init.seal_in_place(&mut frame).unwrap();
        let hex = hex::encode(&frame);
        assert_eq!(
            hex, "76f222aac69f65d5dffea775e2f69103a51e580a511960b68fe53d",
            "first i2r frame for secret 0x5A*32, payload b\"kat\" drifted — wire format changed"
        );
        assert_eq!(resp.open_in_place(&mut frame).unwrap(), 0);
        assert_eq!(frame, b"kat");
    }

    #[test]
    fn sequence_exhaustion_is_an_error_not_a_wraparound() {
        let (mut init, _) = init_pair(&SECRET_A);
        init.send.next_seq = u64::MAX;
        let mut frame = b"last".to_vec();
        assert!(matches!(
            init.seal_in_place(&mut frame),
            Err(FrameError::SequenceExhausted)
        ));
    }

    #[test]
    fn seal_failure_leaves_state_and_buffer_usable() {
        let (mut init, _) = init_pair(&SECRET_A);
        init.send.next_seq = u64::MAX; // force the seal to fail
        let mut frame = b"payload".to_vec();
        assert!(init.seal_in_place(&mut frame).is_err());
        // The buffer was NOT encrypted or extended.
        assert_eq!(frame, b"payload");
        // A healthy cipher still round-trips.
        let (mut i2, mut r2) = init_pair(&SECRET_A);
        let mut ok = b"fine".to_vec();
        i2.seal_in_place(&mut ok).unwrap();
        r2.open_in_place(&mut ok).unwrap();
        assert_eq!(ok, b"fine");
    }

    #[test]
    fn debug_output_never_leaks_keys() {
        let (init, _) = init_pair(&SECRET_A);
        let rendered = format!("{init:?}");
        assert!(!rendered.contains("5a"), "debug leaked key material");
        assert!(rendered.contains("REDACTED"));
    }

    /// Performance probe (run explicitly: `cargo test -p qanto-core --lib
    /// frame_cipher -- --ignored --nocapture`). Reports ns/frame for seal
    /// and open at a 1 KiB gossip-sized payload so the wire overhead stays a
    /// reported number rather than a guess.
    #[test]
    #[ignore]
    fn perf_seal_open_1kib() {
        const ITERS: u32 = 20_000;
        let payload: Vec<u8> = (0..1024).map(|i| (i % 251) as u8).collect();
        let (mut init, mut resp) = init_pair(&SECRET_A);

        let start = std::time::Instant::now();
        for _ in 0..ITERS {
            let mut frame = payload.clone();
            init.seal_in_place(&mut frame).unwrap();
            resp.open_in_place(&mut frame).unwrap();
        }
        let elapsed = start.elapsed();
        let per_frame_ns = elapsed.as_nanos() / u128::from(ITERS);
        println!(
            "frame_cipher 1KiB round-trip: {per_frame_ns} ns/frame over {ITERS} iterations (wire \
             overhead {WIRE_OVERHEAD} B/frame)"
        );
        assert!(per_frame_ns < 100_000, "frame path regressed past 100us");
    }
}
