//! Post-quantum outer wrapper for the libp2p consensus transport.
//!
//! Closes the last classical-only holdout from `Docs/TODO.md`'s "ML-KEM
//! transport" row: the libp2p consensus transport (Noise XX over X25519 in
//! `qanto-node/src/p2p.rs`) now runs INSIDE the same hybrid ML-KEM-768 +
//! P-256 channel that the native QantoP2P transport has shipped since
//! commits 5bac816/61a4f3b. This module reuses those layers verbatim —
//! [`crate::hybrid_kex`] for the key exchange and [`crate::frame_cipher`]
//! for the post-handshake AEAD framing — and wraps them around the swarm's
//! TCP/WebSocket byte stream BEFORE libp2p's Noise layer sees a single
//! byte. libp2p is NOT forked: the wrapper is a plain
//! `futures::io::AsyncRead + AsyncWrite` adapter ([`ConsensusWrapStream`])
//! that the swarm's transport produces; Noise, yamux and multistream-select
//! run unchanged on top of it, oblivious to the outer encryption.
//!
//! # Wire protocol (v1)
//!
//! A WRAPPED connection looks like this on the wire:
//!
//! ```text
//! R -> I : b"QPQ1"                          (4-byte magic, sent by the
//!                                            responder as its first write on
//!                                            the INNER transport's ESTABLISHED
//!                                            connection — for /ws that is
//!                                            inside the first WebSocket data
//!                                            frame, after the HTTP 101
//!                                            upgrade; for plain TCP the first
//!                                            bytes of the stream)
//! I -> R : flight 1  = ClientHello          (4-byte LE length-prefixed
//!                                            bincode NetworkMessage carrying
//!                                            HandshakeMessage { kex: Some(KexPayload) })
//! R -> I : flight 2  = ServerHello          (same shape; the responder's
//!                                            HandshakeMessage additionally
//!                                            carries the ML-KEM ciphertext
//!                                            and the key-confirmation tag)
//! I -> R : [4-byte BE ciphertext len || AEAD ciphertext || tag]*
//! R -> I : [4-byte BE ciphertext len || AEAD ciphertext || tag]*
//! ```
//!
//! The flight shape is byte-for-byte the shape `qanto_p2p.rs` uses for its
//! native handshake flights ([`crate::qanto_p2p::NetworkMessage`] wrapping
//! [`crate::qanto_p2p::HandshakeMessage`], 4-byte LITTLE-endian plaintext
//! length prefix, `qanhash` self-signature over the serialized handshake)
//! so both transports share one audit story. The post-handshake frames use
//! [`crate::frame_cipher`]'s wire format (4-byte BIG-endian ciphertext
//! length, per-direction ChaCha20-Poly1305 keys, strict in-order sequence
//! policy). Inside those frames the libp2p bytes (multistream-select +
//! Noise XX + yamux) flow as opaque AEAD payload: outer hybrid AEAD +
//! inner classical Noise = defense in depth.
//!
//! # Flush discipline (WS-path root cause of the reverted wrap attempts)
//!
//! Every write this module emits on the inner transport is followed by an
//! explicit flush. This is NOT optional: on the WebSocket path the inner
//! transport's output is libp2p's `RwStreamSink` over a websocket
//! `Connection`, and `RwStreamSink::poll_write` only QUEUES the frame in
//! the quicksink — nothing reaches the wire until `poll_flush` drives the
//! soketto sender. A handshake flight (or post-handshake AEAD frame) that
//! is written but not flushed therefore never leaves the host: on plain
//! TCP the OS socket buffer hides the difference, which is exactly why the
//! in-process swarm tests of the reverted wrap attempts (9d1605a/bb09740)
//! all passed while EVERY live /ws dial stalled until both
//! [`HANDSHAKE_TIMEOUT`]s fired and the mesh emptied. Both roles now run
//! the whole wrap handshake strictly AFTER the inner transport yields its
//! established (HTTP-upgraded for /ws) connection, and every write —
//! magic, flights, and each AEAD frame — is flushed before control
//! returns or the peer is waited on.
//!
//! # Protocol detection and rollout interop (fail-visible)
//!
//! Both sides must interoperate with pre-wrapper peers during the fleet
//! rollout:
//!
//! * INITIATOR (dialer): reads the first bytes of the connection. They
//!   begin with `QPQ1` -> wrapped mode (hybrid KEX, then libp2p inside).
//!   They begin with anything else -> the peer is a pre-wrapper node: the
//!   already-consumed bytes are REPLAYED to libp2p through a pushback
//!   buffer and the stream continues in PASS-THROUGH mode (the swarm layer
//!   logs the loud `peer ... lacks PQ consensus wrap, using plaintext
//!   transport` warning — it knows the peer id/address, the wrapper does
//!   not). A silent pre-wrapper listener is detected by a bounded probe
//!   window ([`MAGIC_PROBE_TIMEOUT`]): zero bytes on timeout -> pass-through
//!   with nothing to replay. Bytes that match a strict PREFIX of the magic
//!   and then stall are neither libp2p-legal nor completable: the
//!   connection aborts (fail-visible; libp2p's own first inbound bytes
//!   always start with the multistream byte `/`).
//! * RESPONDER (listener): sends `QPQ1` as its first write on the inner
//!   transport's established connection (post-upgrade for /ws), then reads
//!   the peer's first flight. A 4-byte length prefix outside
//!   [`MIN_HELLO_LEN`]..=[`MAX_HELLO_LEN`] cannot be a ClientHello (a
//!   pre-wrapper dialer's multistream bytes parse as a huge little-endian
//!   length) -> pass-through with the consumed bytes replayed. A plausible
//!   length whose body fails to decode as a ClientHello, or any KEM /
//!   key-confirmation failure afterwards, ABORTS the connection — once the
//!   responder is talking to a flight-shaped peer it is in wrapped mode and
//!   wrapped mode never downgrades.
//! * FAIL-VISIBLE: any magic/KEM/AEAD failure in wrapped mode aborts the
//!   connection. Wrapped-mode bytes are NEVER re-interpreted as plaintext.
//!
//! Rollout note (documented asymmetry): the magic is sent by the responder
//! immediately on accept, so an OLD dialer hitting a NEW listener reads
//! `QPQ1` where its multistream-select echo should be and aborts on its own
//! side (loudly, never silently downgraded); the reverse direction — new
//! dialer, old listener — passes through cleanly, so a mixed fleet stays
//! connected through the new nodes' outbound dials while the upgrade rolls.
//!
//! # Identity and authentication layering
//!
//! The wrapper's hello flights carry zero node identity and a `qanhash`
//! self-consistency signature (the wrapper has no node identity of its
//! own); peer authentication remains libp2p Noise's job on the inside, and
//! the hybrid KEX's key-confirmation tag proves both sides derived the same
//! channel secret before any payload flows.

use std::{
    io,
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll},
    time::Duration,
};

use bincode::{deserialize, serialize};
use futures::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    ready,
};
use my_blockchain::{qanto_hash, qanto_standalone::hash::QantoHash};
use rand::rngs::OsRng;
use tracing::{info, warn};

use crate::{
    frame_cipher::{ChannelCipher, FrameError, MIN_CIPHERTEXT_LEN, PLAINTEXT_OVERHEAD},
    hybrid_kex::{self, KexOffer, KexPayload, KexState, NegotiatedKex, CAP_CLASSICAL, CAP_HYBRID},
    qanto_p2p::{HandshakeMessage, MessageType, NetworkMessage, PROTOCOL_VERSION},
};

/// Fixed 4-byte magic that opens every wrapped connection: sent by the
/// responder immediately on accept; the initiator's mode-detection probe
/// matches against it.
pub const MAGIC: [u8; 4] = *b"QPQ1";

/// How long the INITIATOR waits for the responder's magic before concluding
/// the peer is a silent pre-wrapper listener and continuing in pass-through
/// mode. A wrapped responder writes the magic immediately on accept, so this
/// window only ever elapses against pre-wrapper (or dead) peers; it is the
/// rollout cost of every new->old dial.
pub const MAGIC_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Bound on any single handshake operation (writing the magic, reading a
/// flight, writing a reply). A wrapped peer completes each step in a few
/// round trips; a peer that stalls this long is dropped (fail-visible).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// Smallest possible ClientHello flight body: a bincode `NetworkMessage`
/// envelope with an empty-capability `HandshakeMessage` cannot be smaller.
const MIN_HELLO_LEN: usize = 64;

/// Largest acceptable ClientHello flight body. A real flight is ~2.5 KiB
/// (ML-KEM-768 encapsulation key + P-256 public key inside the envelope);
/// anything above this bound is not a ClientHello and triggers responder
/// pass-through detection, never a huge allocation.
const MAX_HELLO_LEN: usize = 64 * 1024;

/// Largest acceptable AEAD ciphertext frame on a wrapped connection. The
/// inner libp2p layers write at most one Noise message (~64 KiB, libp2p
/// noise `MAX_FRAME_LEN`) per call; the bound is a generous multiple of
/// that, big enough to never reject legitimate traffic while still capping
/// a malicious length prefix's allocation.
pub const MAX_FRAME_WIRE_LEN: usize = 2 * 1024 * 1024 + 4096;

/// Largest acceptable frame PLAINTEXT the wrapper will seal per
/// `poll_write` (the same bound minus the AEAD overhead).
const MAX_FRAME_PAYLOAD_LEN: usize = MAX_FRAME_WIRE_LEN - PLAINTEXT_OVERHEAD - 4;

/// Zero identity used in the wrapper's hello flights. The wrapper has no
/// node identity; the fields exist to keep the flight shape identical to
/// the native transport's, and authentication is Noise's job inside.
fn wrap_node_id() -> QantoHash {
    QantoHash::new([0u8; 32])
}

// --- PQ-coverage counter for the consensus wrap ---
//
// Number of connections currently running INSIDE a completed hybrid
// (ML-KEM-768 + P-256) consensus wrap. Incremented when a wrapped mode
// handshake completes, decremented when the wrapped stream is dropped, so
// it is a live gauge of PQ-wrapped consensus connections rather than a
// lifetime total. Exposed on `GET /stats` in the `transport` object as
// `consensus_pq_wrapped_peers`.
static CONSENSUS_PQ_WRAPPED_PEERS: AtomicU64 = AtomicU64::new(0);

/// Read the live count of PQ-wrapped consensus connections.
pub fn consensus_pq_wrapped_peers() -> u64 {
    CONSENSUS_PQ_WRAPPED_PEERS.load(Ordering::Relaxed)
}

fn wrapped_established() {
    CONSENSUS_PQ_WRAPPED_PEERS.fetch_add(1, Ordering::Relaxed);
}

fn wrapped_dropped() {
    let _ = CONSENSUS_PQ_WRAPPED_PEERS.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
        Some(v.saturating_sub(1))
    });
}

/// Map a hybrid-KEX or frame-cipher failure to a hard connection error.
/// Every variant is fatal by policy — there is no downgrade path.
fn fatal<E: std::fmt::Display>(stage: &str, e: E) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("consensus wrap: {stage} failed ({e}) — aborting, never downgrading"),
    )
}

/// Build the hello flight `NetworkMessage` for this side, mirroring the
/// native transport's flight shape (same structs, same bincode encoding,
/// same `qanhash` self-signature recipe).
fn build_hello(kex: KexPayload, kex_confirm: Option<Vec<u8>>) -> io::Result<NetworkMessage> {
    let handshake = HandshakeMessage {
        version: PROTOCOL_VERSION,
        node_id: wrap_node_id(),
        timestamp: now_secs()?,
        capabilities: vec![
            "qanto-v1".to_string(),
            "compression:zstd".to_string(),
            CAP_HYBRID.to_string(),
            CAP_CLASSICAL.to_string(),
        ],
        kex: Some(kex),
        kex_confirm,
    };
    let payload = serialize(&handshake).map_err(|e| fatal("hello serialization", e))?;
    // Same self-signature recipe as the native transport's `sign_message`:
    // qanhash(serialized_handshake || node_id). With the wrapper's zero
    // identity this is a self-consistency hash, not an identity signature.
    let mut signed = payload.clone();
    signed.extend_from_slice(wrap_node_id().as_bytes());
    Ok(NetworkMessage {
        msg_type: MessageType::Handshake,
        payload: payload.into(),
        timestamp: handshake.timestamp,
        sender: wrap_node_id(),
        signature: qanto_hash(&signed),
    })
}

fn now_secs() -> io::Result<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(io::Error::other)
}

/// Write one plaintext hello flight: 4-byte LITTLE-endian length prefix +
/// bincode body (the native transport's plaintext handshake framing).
///
/// The write is FLUSHED before returning: on the WebSocket path the
/// upgraded stream's sink (libp2p `RwStreamSink` -> quicksink -> soketto)
/// queues writes until `poll_flush`, so a flight that is not explicitly
/// flushed never reaches the peer and both handshake sides stall until
/// [`HANDSHAKE_TIMEOUT`] — the exact mechanism that emptied the live
/// fleet's mesh in the reverted wrap attempts (see the module header).
/// On plain TCP the flush is a no-op.
async fn send_flight<S: AsyncWrite + Unpin>(io: &mut S, msg: &NetworkMessage) -> io::Result<()> {
    let body = serialize(msg).map_err(|e| fatal("flight serialization", e))?;
    let len = u32::try_from(body.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "hello flight too large"))?;
    let mut wire = Vec::with_capacity(4 + body.len());
    wire.extend_from_slice(&len.to_le_bytes());
    wire.extend_from_slice(&body);
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        io.write_all(&wire).await?;
        io.flush().await
    })
    .await
    .map_err(|_| {
        io::Error::new(io::ErrorKind::TimedOut, "consensus wrap: flight write timed out")
    })?
}

/// Read one plaintext hello flight body (after the 4-byte LE length prefix).
async fn read_flight<S: AsyncRead + Unpin>(io: &mut S) -> io::Result<Vec<u8>> {
    let mut len_bytes = [0u8; 4];
    tokio::time::timeout(HANDSHAKE_TIMEOUT, io.read_exact(&mut len_bytes))
        .await
        .map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "consensus wrap: flight read timed out")
        })??;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if !(MIN_HELLO_LEN..=MAX_HELLO_LEN).contains(&len) {
        return Err(fatal(
            "hello length",
            format!("{len} bytes outside [{MIN_HELLO_LEN}, {MAX_HELLO_LEN}]"),
        ));
    }
    let mut body = vec![0u8; len];
    tokio::time::timeout(HANDSHAKE_TIMEOUT, io.read_exact(&mut body))
        .await
        .map_err(|_| {
            io::Error::new(io::ErrorKind::TimedOut, "consensus wrap: flight read timed out")
        })??;
    Ok(body)
}

/// Validate a received hello flight into its `HandshakeMessage`.
///
/// A flight that decodes but is not a current-version Handshake carrying
/// KEX material is a wrapped-mode failure: hard error, never pass-through
/// (the sender already proved it speaks the flight framing).
fn parse_hello(body: &[u8]) -> io::Result<HandshakeMessage> {
    let msg: NetworkMessage = deserialize(body).map_err(|e| fatal("hello decode", e))?;
    if msg.msg_type != MessageType::Handshake {
        return Err(fatal("hello type", format!("{:?}", msg.msg_type)));
    }
    let handshake: HandshakeMessage =
        deserialize(&msg.payload).map_err(|e| fatal("handshake decode", e))?;
    if handshake.version != PROTOCOL_VERSION {
        return Err(fatal(
            "hello protocol version",
            format!("{} != {PROTOCOL_VERSION}", handshake.version),
        ));
    }
    if handshake.kex.is_none() {
        return Err(fatal(
            "KEX payload",
            hybrid_kex::KexError::MissingKexPayload,
        ));
    }
    if !handshake
        .capabilities
        .iter()
        .any(|c| c == CAP_HYBRID || c == CAP_CLASSICAL)
    {
        return Err(fatal("hello KEX capabilities", "none advertised"));
    }
    Ok(handshake)
}

/// Outcome of the initiator's magic probe.
enum Probe {
    /// Full magic seen: wrapped mode.
    Magic,
    /// Bytes consumed that diverge from the magic: pre-wrapper peer; the
    /// bytes must be replayed to libp2p.
    Other(Vec<u8>),
    /// Probe window elapsed with zero bytes: silent pre-wrapper listener.
    Silence,
    /// A strict magic prefix arrived and then stalled: neither libp2p-legal
    /// (its inbound bytes start with `/`) nor completable — abort.
    StalledPrefix(Vec<u8>),
}

/// Read up to the 4 magic bytes, classifying the outcome. Consumes exactly
/// the bytes it reads (a short read never over-consumes), so pass-through
/// replay stays byte-exact.
async fn probe_magic<S: AsyncRead + Unpin>(io: &mut S, probe: Duration) -> io::Result<Probe> {
    let mut seen = Vec::with_capacity(4);
    let deadline = tokio::time::Instant::now() + probe;
    loop {
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout_at(deadline, io.read(&mut byte)).await;
        let n = match read {
            Ok(n) => n?,
            Err(_) => {
                return Ok(if seen.is_empty() {
                    Probe::Silence
                } else {
                    Probe::StalledPrefix(seen)
                });
            }
        };
        if n == 0 {
            // EOF: with bytes already consumed the peer said *something*
            // non-magic — replay it and let libp2p draw its own conclusion;
            // with nothing consumed the connection is simply dead.
            return if seen.is_empty() {
                Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "consensus wrap: connection closed before the wrap magic",
                ))
            } else {
                Ok(Probe::Other(seen))
            };
        }
        seen.push(byte[0]);
        if seen.as_slice() != &MAGIC[..seen.len()] {
            return Ok(Probe::Other(seen));
        }
        if seen.len() == MAGIC.len() {
            return Ok(Probe::Magic);
        }
    }
}

/// RESPONDER side of the wrapper: run on an accepted inbound connection
/// AFTER the inner transport has yielded it (for /ws: the HTTP-upgraded
/// WebSocket stream).
///
/// Sends [`MAGIC`] as the first write on that established stream, then
/// detects whether the dialer speaks the wrapped protocol. Returns a stream
/// that is either
/// AEAD-framed (wrapped mode, hybrid KEX completed) or a byte-exact
/// pass-through of the raw connection (pre-wrapper peer / garbage; the
/// already-consumed bytes are replayed first).
pub async fn accept_wrapped<S>(io: S) -> io::Result<ConsensusWrapStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut io = io;
    // The magic goes out as the responder's FIRST write on the inner
    // transport's ESTABLISHED connection — i.e. strictly AFTER the upgrade:
    // for /ws that means inside the first WebSocket data frame, after the
    // HTTP 101 handshake has completed (the caller awaited the websocket
    // transport's upgraded stream before handing `io` over). The explicit
    // flush is mandatory on the WS path (quicksink transmits only on
    // poll_flush); before any byte is read.
    tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        io.write_all(&MAGIC).await?;
        io.flush().await
    })
    .await
    .map_err(|_| {
        io::Error::new(io::ErrorKind::TimedOut, "consensus wrap: magic write timed out")
    })??;

    // First flight from the dialer. Detection: the 4-byte LITTLE-endian
    // length of a real ClientHello is small and positive; a pre-wrapper
    // dialer's multistream/Noise bytes parse as a huge length here.
    let mut len_bytes = [0u8; 4];
    let read_head = tokio::time::timeout(HANDSHAKE_TIMEOUT, io.read_exact(&mut len_bytes)).await;
    match read_head {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "consensus wrap: no ClientHello after the wrap magic",
            ));
        }
    }
    let hello_len = u32::from_le_bytes(len_bytes) as usize;
    if !(MIN_HELLO_LEN..=MAX_HELLO_LEN).contains(&hello_len) {
        // Not a ClientHello: the dialer is pre-wrapper (or garbage). We
        // already sent the magic (the old dialer will abort on its side —
        // visible, never silent); on OUR side the correct behavior is a
        // byte-exact pass-through of the raw connection.
        warn!(
            "inbound consensus connection answered the PQ wrap magic with non-ClientHello bytes; \
             continuing pass-through (pre-wrapper peer or garbage)"
        );
        return Ok(ConsensusWrapStream::passthrough(io, len_bytes.to_vec()));
    }
    // From here on the peer speaks flight framing: wrapped mode. Any
    // failure is a hard abort — never a pass-through.
    let mut body = vec![0u8; hello_len];
    tokio::time::timeout(HANDSHAKE_TIMEOUT, io.read_exact(&mut body))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "consensus wrap: hello read timed out"))??;
    let handshake = parse_hello(&body)?;
    let (cipher, reply) = responder_handshake(handshake)?;
    send_flight(&mut io, &reply).await?;
    wrapped_established();
    info!("consensus transport PQ wrap established (responder, hybrid ML-KEM-768 + P-256)");
    Ok(ConsensusWrapStream::framed(io, cipher))
}

/// RESPONDER KEX step: negotiate, encapsulate against the initiator's key,
/// derive the channel secret and build the reply flight.
fn responder_handshake(handshake: HandshakeMessage) -> io::Result<(ChannelCipher, NetworkMessage)> {
    let negotiated = hybrid_kex::negotiate(KexOffer::HybridMlKem768P256, &handshake.capabilities)
        .map_err(|e| fatal("KEX negotiation", e))?;
    if negotiated == NegotiatedKex::ClassicalOnly {
        warn!("peer lacks PQ transport, using classical only");
    }
    let peer_kex: &KexPayload = handshake
        .kex
        .as_ref()
        .ok_or_else(|| fatal("KEX payload", hybrid_kex::KexError::MissingKexPayload))?;
    let mut rng = OsRng;
    let kex_state = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
    let own_payload = kex_state.payload();
    let (reply, finisher) = kex_state
        .responder_respond(peer_kex, negotiated, &mut rng)
        .map_err(|e| fatal("KEX responder step", e))?;
    let secret = finisher
        .finish()
        .map_err(|e| fatal("KEX responder derivation", e))?;
    let confirm = match negotiated {
        NegotiatedKex::Hybrid => Some(secret.responder_confirmation_tag().to_vec()),
        NegotiatedKex::ClassicalOnly => None,
    };
    let mut reply_payload = own_payload;
    reply_payload.kem_ciphertext = reply.kem_ciphertext;
    let reply_msg = build_hello(reply_payload, confirm)?;
    Ok((ChannelCipher::new(secret.as_bytes(), false), reply_msg))
}

/// INITIATOR side of the wrapper: run on a freshly dialed connection, with
/// the production probe window ([`MAGIC_PROBE_TIMEOUT`]).
pub async fn connect_wrapped<S>(io: S) -> io::Result<ConsensusWrapStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    connect_wrapped_with_probe(io, MAGIC_PROBE_TIMEOUT).await
}

/// INITIATOR side with a caller-chosen magic-probe window (tests use a
/// short one; production uses [`MAGIC_PROBE_TIMEOUT`]).
pub async fn connect_wrapped_with_probe<S>(
    io: S,
    probe: Duration,
) -> io::Result<ConsensusWrapStream<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut io = io;
    match probe_magic(&mut io, probe).await? {
        Probe::Magic => {}
        Probe::Silence => {
            // A silent listener never sent the magic: pre-wrapper peer.
            // Nothing was consumed, so nothing needs replaying.
            return Ok(ConsensusWrapStream::passthrough(io, Vec::new()));
        }
        Probe::Other(consumed) => {
            // Pre-wrapper peer: replay the already-consumed bytes to
            // libp2p and continue as a raw pipe. The loud coverage warning
            // is logged by the swarm layer, which knows the peer id.
            return Ok(ConsensusWrapStream::passthrough(io, consumed));
        }
        Probe::StalledPrefix(consumed) => {
            return Err(fatal(
                "magic probe",
                format!("peer sent a partial wrap magic prefix {consumed:?} and stalled"),
            ));
        }
    }
    // Wrapped mode: send the ClientHello flight, then read the reply.
    let mut rng = OsRng;
    let kex_state = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
    let hello = build_hello(kex_state.payload(), None)?;
    send_flight(&mut io, &hello).await?;

    let reply = read_flight(&mut io).await?;
    let handshake = parse_hello(&reply)?;
    let negotiated = hybrid_kex::negotiate(KexOffer::HybridMlKem768P256, &handshake.capabilities)
        .map_err(|e| fatal("KEX negotiation", e))?;
    if negotiated == NegotiatedKex::ClassicalOnly {
        warn!("peer lacks PQ transport, using classical only");
    }
    let peer_kex: &KexPayload = handshake
        .kex
        .as_ref()
        .ok_or_else(|| fatal("KEX payload", hybrid_kex::KexError::MissingKexPayload))?;
    let secret = kex_state
        .initiator_finish(peer_kex, negotiated)
        .map_err(|e| fatal("KEX initiator step", e))?;
    if negotiated == NegotiatedKex::Hybrid {
        let tag = handshake.kex_confirm.as_deref().ok_or_else(|| {
            fatal("key confirmation", "responder sent no key-confirmation tag")
        })?;
        if !secret.verify_responder_confirmation(tag) {
            return Err(fatal(
                "key confirmation",
                "channel secrets differ; aborting handshake",
            ));
        }
    }
    wrapped_established();
    info!("consensus transport PQ wrap established (initiator, hybrid ML-KEM-768 + P-256)");
    Ok(ConsensusWrapStream::framed(
        io,
        ChannelCipher::new(secret.as_bytes(), true),
    ))
}

/// The live connection state of a [`ConsensusWrapStream`].
enum Mode {
    /// Hybrid KEX completed: every byte is AEAD-framed with the channel
    /// cipher; libp2p's bytes are opaque payload inside the frames.
    Framed(FramedState),
    /// Pre-wrapper peer detected: raw byte pipe. `pushback` holds the bytes
    /// consumed during magic/ClientHello detection and is served to the
    /// reader BEFORE the underlying stream, so libp2p sees its stream
    /// exactly as if the wrapper had never touched it.
    Passthrough { pushback: Vec<u8>, pos: usize },
}

struct FramedState {
    cipher: ChannelCipher,
    /// Raw bytes read from the wire that have not yet decoded into a full
    /// frame (leftovers belong to the NEXT frame — never discarded).
    rd_raw: Vec<u8>,
    /// Decoded plaintext pending delivery to the reader.
    rd_plain: Vec<u8>,
    rd_pos: usize,
    /// Sealed frame awaiting write completion (length prefix + ciphertext).
    wr_ct: Vec<u8>,
    wr_pos: usize,
}

/// An `AsyncRead + AsyncWrite` adapter that transparently carries a byte
/// stream inside the hybrid-KEX AEAD framing (wrapped mode) or as a raw
/// pass-through with detection pushback (pre-wrapper peers).
///
/// NOT `Clone` (single cipher/sequence owner); `Send` when the underlying
/// stream is, which is what the libp2p transport composition requires.
pub struct ConsensusWrapStream<S> {
    io: S,
    mode: Mode,
}

impl<S> ConsensusWrapStream<S> {
    fn framed(io: S, cipher: ChannelCipher) -> Self {
        Self {
            io,
            mode: Mode::Framed(FramedState {
                cipher,
                rd_raw: Vec::new(),
                rd_plain: Vec::new(),
                rd_pos: 0,
                wr_ct: Vec::new(),
                wr_pos: 0,
            }),
        }
    }

    fn passthrough(io: S, pushback: Vec<u8>) -> Self {
        Self {
            io,
            mode: Mode::Passthrough { pushback, pos: 0 },
        }
    }

    /// Whether this connection completed the hybrid (PQ) consensus wrap.
    /// `false` means pass-through mode (pre-wrapper peer).
    pub fn is_wrapped(&self) -> bool {
        matches!(self.mode, Mode::Framed(_))
    }
}

impl<S> Drop for ConsensusWrapStream<S> {
    fn drop(&mut self) {
        // Live-gauge bookkeeping: only a completed wrap counted itself in.
        if matches!(self.mode, Mode::Framed(_)) {
            wrapped_dropped();
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for ConsensusWrapStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match &mut this.mode {
            Mode::Passthrough { pushback, pos } => {
                if *pos < pushback.len() {
                    // Replay the bytes consumed during detection, byte-exact.
                    let n = std::cmp::min(buf.len(), pushback.len() - *pos);
                    buf[..n].copy_from_slice(&pushback[*pos..*pos + n]);
                    *pos += n;
                    return Poll::Ready(Ok(n));
                }
                Pin::new(&mut this.io).poll_read(cx, buf)
            }
            Mode::Framed(state) => loop {
                if state.rd_pos < state.rd_plain.len() {
                    let n = std::cmp::min(buf.len(), state.rd_plain.len() - state.rd_pos);
                    buf[..n].copy_from_slice(&state.rd_plain[state.rd_pos..state.rd_pos + n]);
                    state.rd_pos += n;
                    if state.rd_pos == state.rd_plain.len() {
                        state.rd_plain.clear();
                        state.rd_pos = 0;
                    }
                    return Poll::Ready(Ok(n));
                }
                // Decode the next complete frame out of the raw buffer.
                if state.rd_raw.len() >= 4 {
                    let ct_len = u32::from_be_bytes([
                        state.rd_raw[0],
                        state.rd_raw[1],
                        state.rd_raw[2],
                        state.rd_raw[3],
                    ]) as usize;
                    if !(MIN_CIPHERTEXT_LEN..=MAX_FRAME_WIRE_LEN).contains(&ct_len) {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "consensus wrap: frame length anomaly: {ct_len} bytes — aborting, \
                                 never continuing wrapped bytes as plaintext"
                            ),
                        )));
                    }
                    if state.rd_raw.len() >= 4 + ct_len {
                        let mut frame = state.rd_raw.split_off(4);
                        let rest = frame.split_off(ct_len);
                        state.rd_raw = rest;
                        // Fail-visible: an open failure kills the connection.
                        state.cipher.open_in_place(&mut frame).map_err(|e| {
                            io::Error::new(
                                io::ErrorKind::InvalidData,
                                format!("consensus wrap: frame rejected ({e}) — aborting"),
                            )
                        })?;
                        state.rd_plain.extend_from_slice(&frame);
                        continue;
                    }
                }
                // Need more raw bytes from the wire.
                let mut scratch = [0u8; 8192];
                let n = ready!(Pin::new(&mut this.io).poll_read(cx, &mut scratch))?;
                if n == 0 {
                    if state.rd_raw.is_empty() {
                        return Poll::Ready(Ok(0));
                    }
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "consensus wrap: connection closed mid-frame — aborting",
                    )));
                }
                state.rd_raw.extend_from_slice(&scratch[..n]);
            },
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for ConsensusWrapStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        match &mut this.mode {
            Mode::Passthrough { .. } => Pin::new(&mut this.io).poll_write(cx, buf),
            Mode::Framed(state) => {
                // Drain any ciphertext left over from a previous call first.
                while state.wr_pos < state.wr_ct.len() {
                    let n =
                        ready!(Pin::new(&mut this.io).poll_write(cx, &state.wr_ct[state.wr_pos..]))?;
                    if n == 0 {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "consensus wrap: underlying write made no progress",
                        )));
                    }
                    state.wr_pos += n;
                }
                if !state.wr_ct.is_empty() {
                    state.wr_ct.clear();
                    state.wr_pos = 0;
                }
                // Seal the caller's payload into a fresh frame.
                if buf.len() > MAX_FRAME_PAYLOAD_LEN {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "consensus wrap: {}-byte payload exceeds the {}-byte frame bound",
                            buf.len(),
                            MAX_FRAME_PAYLOAD_LEN
                        ),
                    )));
                }
                let mut payload = buf.to_vec();
                state
                    .cipher
                    .seal_in_place(&mut payload)
                    .map_err(|e| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("consensus wrap: seal failed ({e})"),
                        )
                    })?;
                state.wr_ct.reserve(4 + payload.len());
                state
                    .wr_ct
                    .extend_from_slice(&(payload.len() as u32).to_be_bytes());
                state.wr_ct.extend_from_slice(&payload);
                state.wr_pos = 0;
                // Write the frame out; if it does not fully drain this call
                // the remainder is driven by poll_flush / the next call.
                while state.wr_pos < state.wr_ct.len() {
                    let n =
                        ready!(Pin::new(&mut this.io).poll_write(cx, &state.wr_ct[state.wr_pos..]))?;
                    if n == 0 {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "consensus wrap: underlying write made no progress",
                        )));
                    }
                    state.wr_pos += n;
                }
                let written = buf.len();
                state.wr_ct.clear();
                state.wr_pos = 0;
                // FLUSH the completed frame to the underlying transport
                // before reporting success: on the WebSocket path the
                // upgraded sink (RwStreamSink -> quicksink -> soketto) only
                // transmits a queued frame on poll_flush, so a frame left
                // unflushed here never reaches the peer and the inner
                // libp2p Noise/multistream handshake deadlocks on its next
                // read (WS-path root cause of the reverted wrap attempts;
                // the module header has the full story). Plain TCP: no-op.
                ready!(Pin::new(&mut this.io).poll_flush(cx))?;
                Poll::Ready(Ok(written))
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        match &mut this.mode {
            Mode::Passthrough { .. } => Pin::new(&mut this.io).poll_flush(cx),
            Mode::Framed(state) => {
                while state.wr_pos < state.wr_ct.len() {
                    let n =
                        ready!(Pin::new(&mut this.io).poll_write(cx, &state.wr_ct[state.wr_pos..]))?;
                    if n == 0 {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "consensus wrap: underlying write made no progress",
                        )));
                    }
                    state.wr_pos += n;
                }
                Pin::new(&mut this.io).poll_flush(cx)
            }
        }
    }

    fn poll_close(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // Flush pending ciphertext, then close the underlying stream. There
        // is no close frame in the wrap protocol: the native transport's
        // policy applies (an abrupt close is just a dropped peer).
        ready!(Pin::new(&mut *this).poll_flush(cx))?;
        Pin::new(&mut this.io).poll_close(cx)
    }
}

impl<S: std::fmt::Debug> std::fmt::Debug for ConsensusWrapStream<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mode = match &self.mode {
            Mode::Framed(_) => "Framed(PQ wrap active)".to_string(),
            Mode::Passthrough { pushback, pos } => {
                format!("Passthrough(pushback {pos}/{} bytes)", pushback.len())
            }
        };
        f.debug_struct("ConsensusWrapStream")
            .field("io", &self.io)
            .field("mode", &mode)
            .finish()
    }
}

/// Whether a [`FrameError`] is an authentication failure (tamper/replay/
/// wrong key) as opposed to a structural one. Exposed so callers can
/// classify aborts without importing the frame-cipher internals.
pub fn frame_error_is_tamper(e: &FrameError) -> bool {
    matches!(
        e,
        FrameError::DecryptFailed | FrameError::SequenceMismatch { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A [`tokio::net::TcpStream`] that implements the futures
    /// `AsyncRead`/`AsyncWrite` traits — the same adapter libp2p-tcp uses —
    /// so the tests run against REAL loopback sockets with the exact trait
    /// shapes the swarm feeds through the transport stack.
    #[derive(Debug)]
    struct TestStream(tokio::net::TcpStream);

    impl AsyncRead for TestStream {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut [u8],
        ) -> Poll<io::Result<usize>> {
            let mut read_buf = tokio::io::ReadBuf::new(buf);
            ready!(tokio::io::AsyncRead::poll_read(
                Pin::new(&mut self.0),
                cx,
                &mut read_buf
            ))?;
            Poll::Ready(Ok(read_buf.filled().len()))
        }
    }

    impl AsyncWrite for TestStream {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            tokio::io::AsyncWrite::poll_write(Pin::new(&mut self.0), cx, buf)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            tokio::io::AsyncWrite::poll_flush(Pin::new(&mut self.0), cx)
        }

        fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            tokio::io::AsyncWrite::poll_shutdown(Pin::new(&mut self.0), cx)
        }
    }

    /// Real loopback TCP pair (ephemeral port — never touches the fleet's
    /// fixed ports).
    async fn tcp_pair() -> (TestStream, TestStream) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let dial = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        (TestStream(dial), TestStream(accepted))
    }

    /// Drive the RESPONDER role manually against a raw socket half,
    /// following the wire protocol exactly: send the magic first, read the
    /// initiator's ClientHello, complete the hybrid KEX, reply. Returns the
    /// responder's channel cipher and the raw stream so tests can inspect
    /// or corrupt the actual wire bytes.
    async fn manual_responder(mut io: TestStream) -> (ChannelCipher, TestStream) {
        io.write_all(&MAGIC).await.unwrap();
        io.flush().await.unwrap();
        let body = read_flight(&mut io).await.unwrap();
        let handshake = parse_hello(&body).unwrap();
        let (cipher, reply) = responder_handshake(handshake).unwrap();
        send_flight(&mut io, &reply).await.unwrap();
        (cipher, io)
    }

    #[tokio::test]
    async fn wrapped_mode_round_trip_through_both_layers() {
        let (a, b) = tcp_pair().await;
        let responder = tokio::spawn(async move { accept_wrapped(b).await.unwrap() });
        let mut initiator = connect_wrapped(a).await.unwrap();
        let mut responder = responder.await.unwrap();

        assert!(initiator.is_wrapped(), "initiator must be in wrapped mode");
        assert!(responder.is_wrapped(), "responder must be in wrapped mode");

        // Bidirectional, interleaved, multi-frame traffic of the kind the
        // inner libp2p Noise layer produces (mixed sizes, empty payloads).
        let cases: Vec<Vec<u8>> = vec![
            b"multistream/1.0.0\n".to_vec(),
            Vec::new(),
            vec![0x03; 40 * 1024], // one big Noise-style write
            b"\x01\x02\x03".to_vec(),
        ];
        for payload in &cases {
            initiator.write_all(payload).await.unwrap();
            initiator.flush().await.unwrap();
            let mut got = vec![0u8; payload.len()];
            responder.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, payload, "i2r bytes must round-trip through the wrap");
        }
        for payload in &cases {
            responder.write_all(payload).await.unwrap();
            responder.flush().await.unwrap();
            let mut got = vec![0u8; payload.len()];
            initiator.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, payload, "r2i bytes must round-trip through the wrap");
        }
    }

    #[tokio::test]
    async fn wire_is_magic_then_bincode_flights_then_encrypted_frames() {
        // Proves the double layer from the RAW side of the wire: magic on
        // the wire, bincode flight shape, and post-handshake bytes that are
        // AEAD ciphertext (never the plaintext).
        let (a, b) = tcp_pair().await;
        let wrapped = tokio::spawn(async move { connect_wrapped(a).await.unwrap() });
        let (mut cipher_r, mut raw) = manual_responder(b).await;
        let mut wrapped = wrapped.await.unwrap();

        // (a) The initiator's post-handshake write is sealed on the wire.
        let plaintext = b"inner-noise-handshake-bytes".to_vec();
        wrapped.write_all(&plaintext).await.unwrap();
        wrapped.flush().await.unwrap();

        let mut len_bytes = [0u8; 4];
        raw.read_exact(&mut len_bytes).await.unwrap();
        let ct_len = u32::from_be_bytes(len_bytes) as usize;
        assert_eq!(
            ct_len,
            plaintext.len() + PLAINTEXT_OVERHEAD,
            "frame length = payload + seq + tag"
        );
        let mut frame = vec![0u8; ct_len];
        raw.read_exact(&mut frame).await.unwrap();
        assert_ne!(
            &frame[..plaintext.len()],
            &plaintext[..],
            "wire bytes must be ciphertext, not the inner plaintext"
        );
        cipher_r.open_in_place(&mut frame).unwrap();
        assert_eq!(frame, plaintext, "responder cipher must open the frame");

        // (b) A frame sealed by the raw responder's cipher decrypts on the
        // wrapped stream.
        let reply = b"noise-reply".to_vec();
        let mut sealed = reply.clone();
        cipher_r.seal_in_place(&mut sealed).unwrap();
        raw.write_all(&(sealed.len() as u32).to_be_bytes())
            .await
            .unwrap();
        raw.write_all(&sealed).await.unwrap();
        raw.flush().await.unwrap();
        let mut got = vec![0u8; reply.len()];
        wrapped.read_exact(&mut got).await.unwrap();
        assert_eq!(got, reply);
    }

    #[tokio::test]
    async fn fallback_old_listener_without_magic_passes_through_with_replay() {
        // A chatty pre-wrapper listener: bytes that are NOT the magic. The
        // initiator must pass through AND replay the consumed bytes exactly.
        let (a, mut b) = tcp_pair().await;
        let old_first = b"/multistream/1.0.0\n".to_vec();
        let old_first_wire = old_first.clone();
        let (echo_tx, mut echo_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            // old-style listener: speaks first, then echoes whatever arrives.
            b.write_all(&old_first_wire).await.unwrap();
            b.flush().await.unwrap();
            let mut buf = [0u8; 4096];
            loop {
                let n = b.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                if echo_tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
                b.write_all(&buf[..n]).await.unwrap();
                b.flush().await.unwrap();
            }
        });
        let mut stream = connect_wrapped_with_probe(a, Duration::from_millis(500))
            .await
            .unwrap();
        assert!(!stream.is_wrapped(), "non-magic answer must yield pass-through");

        // The consumed bytes are replayed first, byte-exact.
        let mut replayed = vec![0u8; old_first.len()];
        stream.read_exact(&mut replayed).await.unwrap();
        assert_eq!(replayed, old_first, "pushback must replay the consumed bytes");

        // Then the raw pipe flows both ways.
        stream.write_all(b"hello-old-peer").await.unwrap();
        stream.flush().await.unwrap();
        let echoed = echo_rx.recv().await.unwrap();
        assert_eq!(
            echoed, b"hello-old-peer",
            "writes must reach the raw peer unmodified"
        );
        let mut back = [0u8; 14];
        stream.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"hello-old-peer");
    }

    #[tokio::test]
    async fn fallback_silent_old_listener_passes_through_without_consuming() {
        // The REAL pre-wrapper shape (libp2p listeners speak second): the
        // initiator's probe times out with zero bytes consumed, nothing is
        // replayed, and the raw pipe must be byte-untouched for the old
        // peer's libp2p handshake.
        let (a, mut b) = tcp_pair().await;
        let mut stream = connect_wrapped_with_probe(a, Duration::from_millis(120))
            .await
            .unwrap();
        assert!(!stream.is_wrapped());

        // Whatever the new dialer's libp2p writes next reaches the old
        // listener unmodified (no probe byte was consumed).
        stream
            .write_all(b"\x13/multistream/1.0.0\n")
            .await
            .unwrap();
        stream.flush().await.unwrap();
        let mut got = [0u8; 20];
        b.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"\x13/multistream/1.0.0\n");
    }

    #[tokio::test]
    async fn responder_passes_through_when_dialer_is_not_wrapped() {
        // An OLD dialer hits the NEW listener: the magic went out on accept
        // (binding design), the dialer's bytes are multistream — the
        // responder must replay them byte-exact in pass-through.
        let (mut a, b) = tcp_pair().await;
        let responder = tokio::spawn(async move { accept_wrapped(b).await.unwrap() });
        let old_bytes = b"/multistream/1.0.0\n/noise\n".to_vec();
        a.write_all(&old_bytes).await.unwrap();
        a.flush().await.unwrap();
        let mut stream = responder.await.unwrap();
        assert!(
            !stream.is_wrapped(),
            "non-ClientHello dialer must yield pass-through"
        );

        let mut replayed = vec![0u8; old_bytes.len()];
        stream.read_exact(&mut replayed).await.unwrap();
        assert_eq!(replayed, old_bytes, "consumed bytes must be replayed");

        // Raw pipe continues: dialer bytes flow through unmodified.
        a.write_all(b"next-raw-bytes-123").await.unwrap();
        let mut next = [0u8; 18];
        stream.read_exact(&mut next).await.unwrap();
        assert_eq!(&next, b"next-raw-bytes-123");
    }

    #[tokio::test]
    async fn tampered_frame_in_wrapped_mode_aborts() {
        let (a, b) = tcp_pair().await;
        let wrapped = tokio::spawn(async move { connect_wrapped(a).await.unwrap() });
        let (mut cipher_r, mut raw) = manual_responder(b).await;
        let mut wrapped = wrapped.await.unwrap();

        // The (malicious/compromised) responder side sends a TAMPERED frame.
        let payload = b"evil-payload".to_vec();
        let mut frame = payload.clone();
        cipher_r.seal_in_place(&mut frame).unwrap();
        frame[0] ^= 0x01; // flip a ciphertext bit -> Poly1305 tag must fail
        raw.write_all(&(frame.len() as u32).to_be_bytes())
            .await
            .unwrap();
        raw.write_all(&frame).await.unwrap();
        raw.flush().await.unwrap();

        // FAIL-VISIBLE: the wrapped stream errors out; it must NOT deliver
        // garbage, must NOT fall back to plaintext.
        let mut sink = [0u8; 64];
        let err = wrapped
            .read(&mut sink)
            .await
            .expect_err("tampered frame must abort");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("aborting"), "error must be explicit: {err}");
    }

    #[tokio::test]
    async fn wrong_key_frames_are_rejected_in_wrapped_mode() {
        // Frames sealed under a DIFFERENT channel secret must never open on
        // a wrapped connection (channel confusion / key mix-up).
        let (a, b) = tcp_pair().await;
        let wrapped = tokio::spawn(async move { connect_wrapped(a).await.unwrap() });
        let (_cipher_right, mut raw) = manual_responder(b).await;
        let mut wrapped = wrapped.await.unwrap();

        // A cipher derived from a DIFFERENT channel secret.
        let wrong_secret = [0xA5u8; 32];
        let mut cipher_wrong = ChannelCipher::new(&wrong_secret, false);
        let payload = b"foreign-channel-frame".to_vec();
        let mut frame = payload.clone();
        cipher_wrong.seal_in_place(&mut frame).unwrap();
        raw.write_all(&(frame.len() as u32).to_be_bytes())
            .await
            .unwrap();
        raw.write_all(&frame).await.unwrap();
        raw.flush().await.unwrap();

        let mut sink = [0u8; 64];
        let err = wrapped
            .read(&mut sink)
            .await
            .expect_err("wrong-key frame must abort");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("aborting"));
    }

    #[tokio::test]
    async fn garbage_flight2_after_magic_aborts() {
        // The responder confirmed the magic (wrapped mode) but sends bytes
        // that are not a valid ServerHello: the initiator must abort, never
        // continue or downgrade.
        let (a, mut b) = tcp_pair().await;
        let wrapped = tokio::spawn(async move { connect_wrapped(a).await });
        // Fake responder: magic, then garbage with a plausible LE length.
        b.write_all(&MAGIC).await.unwrap();
        let mut garbage = vec![0u8; 512];
        garbage[..4].copy_from_slice(&0xdead_beefu32.to_le_bytes());
        let len = garbage.len() as u32;
        b.write_all(&len.to_le_bytes()).await.unwrap();
        b.write_all(&garbage).await.unwrap();
        b.flush().await.unwrap();
        let err = wrapped
            .await
            .unwrap()
            .expect_err("garbage flight2 must abort");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn garbage_hello_body_after_plausible_length_aborts_on_responder() {
        // A peer that sends a plausible ClientHello length but a body that
        // does not decode: wrapped mode was entered (flight framing), so the
        // responder must ABORT, not pass through.
        let (mut a, b) = tcp_pair().await;
        let responder = tokio::spawn(async move { accept_wrapped(b).await });
        // Read the magic (the responder sends it on accept).
        let mut magic = [0u8; 4];
        a.read_exact(&mut magic).await.unwrap();
        assert_eq!(magic, MAGIC);
        // Plausible length, garbage body.
        let body = vec![0x42u8; 512];
        a.write_all(&(body.len() as u32).to_le_bytes()).await.unwrap();
        a.write_all(&body).await.unwrap();
        a.flush().await.unwrap();
        let err = responder
            .await
            .unwrap()
            .expect_err("garbage hello must abort");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn stalled_magic_prefix_aborts_instead_of_downgrading() {
        // Bytes that match a strict prefix of the magic and then stall are
        // neither QPQ1 nor libp2p-legal (libp2p's first inbound byte is
        // `/`): fail-visible abort.
        let (a, mut b) = tcp_pair().await;
        let probed = tokio::spawn(async move {
            connect_wrapped_with_probe(a, Duration::from_millis(120)).await
        });
        b.write_all(b"QPQ").await.unwrap();
        b.flush().await.unwrap();
        let err = probed.await.unwrap().expect_err("stalled prefix must abort");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("partial wrap magic"));
    }

    #[tokio::test]
    async fn eof_before_any_byte_is_a_dial_error_not_passthrough() {
        let (a, b) = tcp_pair().await;
        drop(b);
        let res = connect_wrapped_with_probe(a, Duration::from_millis(200)).await;
        let err = res.expect_err("dead connection must surface as an error");
        assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
    }

    #[tokio::test]
    async fn wrapped_peer_counter_tracks_live_connections() {
        // Sibling tests in this binary run in PARALLEL and share the
        // process-global gauge, so exact deltas are racy. Assert instead
        // that the gauge responds to OUR lifecycle: it must rise by at
        // least our two ends while they are live, and dip below that level
        // once they drop.
        let before = consensus_pq_wrapped_peers();
        let (a, b) = tcp_pair().await;
        let r = tokio::spawn(async move { accept_wrapped(b).await.unwrap() });
        let i = connect_wrapped(a).await.unwrap();
        let r = r.await.unwrap();
        assert!(i.is_wrapped() && r.is_wrapped());
        let during = consensus_pq_wrapped_peers();
        assert!(
            during >= before + 2,
            "both wrapped ends must be counted (before {before}, during {during})"
        );
        let peak = during;
        drop((i, r));
        // Our two decrements register synchronously in Drop; poll briefly
        // for the gauge to dip below the level seen while our ends were
        // live (concurrent sibling establishments may momentarily mask it).
        let mut dipped = false;
        for _ in 0..2000 {
            tokio::time::sleep(Duration::from_millis(1)).await;
            if consensus_pq_wrapped_peers() < peak {
                dipped = true;
                break;
            }
        }
        assert!(
            dipped,
            "gauge must fall when the wrapped ends drop (peak was {peak})"
        );
    }
}
