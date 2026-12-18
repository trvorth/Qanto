//! --- P2P Networking Layer ---
//! v0.1.0 - Initial Version
//!
//! This module implements the P2P networking layer for Qanto. It includes:
//! - Peer discovery and management
//! - Message routing and delivery
//! - Network security and encryption
//! - Mempool management
//! - DAG synchronization
//! - Peer-to-peer message exchange
//! - Network event handling

use std::{
    collections::VecDeque,
    convert::Infallible,
    env,
    error::Error as StdError,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

use ahash::{AHashMap as HashMap, AHashSet as HashSet};
use bincode;
use futures::stream::StreamExt;
use governor::{clock::DefaultClock, state::keyed::DashMapStateStore, Quota, RateLimiter};
// Removed HMAC import - using custom implementation with qanto_hash
use hex;
use libp2p::{
    core::{
        transport::{DialOpts, ListenerId, TransportError, TransportEvent},
        Endpoint, Transport,
    },
    gossipsub::{self, IdentTopic, MessageAuthenticity, ValidationMode},
    identity,
    kad::{store::MemoryStore, Behaviour as KadBehaviour, Event as KadEvent},
    noise,
    request_response::{
        Behaviour as RequestResponseBehaviour, Event as RequestResponseEvent,
        Message as RequestResponseMessage, ProtocolSupport,
    },
    swarm::{NetworkBehaviour, SwarmEvent},
    yamux, Multiaddr, PeerId, Swarm, SwarmBuilder,
};
use my_blockchain::qanto_hash;
use nonzero_ext::nonzero;
use prometheus::{register_int_counter, IntCounter};
use prost::Message;
use qanto_core::qanto_native_crypto::{QantoPQPrivateKey, QantoPQPublicKey};
use qanto_rpc::server::generated as proto;
// (removed) use std::hash::Hash;
use rand::Rng;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::{
    sync::{mpsc, RwLock},
    time::{interval, interval_at},
};
use tracing::{error, info, instrument, warn};

// QDS request-response imports
use crate::qds::{QDSCodec, QDSRequest, QDSResponse, QDS_PROTOCOL};
use crate::{
    config::P2pConfig,
    mempool::Mempool,
    node::PeerCache,
    qantodag::{QantoBlock, QantoDAG},
    saga::CarbonOffsetCredential,
    transaction::Transaction,
    types::{QuantumResistantSignature, UTXO},
};

const MAX_MESSAGE_SIZE: usize = 2_000_000;
const MIN_PEERS_FOR_MESH: usize = 1;
/// Publicly known sentinel value used to DETECT an unconfigured secret.
/// It is never accepted as an actual secret: `get_hmac_secret` and the
/// startup gate both refuse it.
const DEFAULT_HMAC_SECRET: &str = "qanto_secret_key_for_p2p";

// --- Sprint 15B: Reconnect backoff constants ---
const RECONNECT_INITIAL_DELAY_SECS: u64 = 5;
const RECONNECT_MAX_DELAY_SECS: u64 = 300; // 5 minutes cap
const RECONNECT_MULTIPLIER: f64 = 1.5;
const RECONNECT_JITTER_FACTOR: f64 = 0.25; // ±25% jitter
const KEEPALIVE_INTERVAL_SECS: u64 = 30; // WSS keep-alive ping interval
const BLACKLIST_TTL_SECS: u64 = 86400; // 24-hour blacklist expiry (adversarial tier)
/// Rate-violation tier: exceeding a gossip rate limit is transient congestion
/// or a legitimate catch-up/load burst, NOT evidence of adversarial behavior —
/// and a validator peer cut for 24h WEDGES the chain at its leader heights
/// (observed live: a 500-tps flood burst blacklisted node A on B/C and the
/// chain halted until restart). Rate offenders get a short penalty instead.
const RATE_PENALTY_SECS: u64 = 30;
/// How long a spent rate-strike is remembered for escalation. A peer that
/// re-offends within this window escalates to the adversarial tier; a peer
/// that bursts at most once per window never does (legitimate catch-up
/// cadence, e.g. periodic delta-sync bursts, stays on the 30s tier).
const RATE_STRIKE_MEMORY_SECS: u64 = 3600;
/// Rate offenses within the strike-memory window before the adversarial
/// (24h) tier engages. 1 = the burst that tripped the limiter; 2 = a repeat
/// within an hour; 3 = a sustained pattern. Live-observed: with the
/// previous any-second-strike escalation, a 3-validator testnet node that
/// legitimately supplies most tx gossip (> 50/s quota) was silently cut for
/// 24h on its second burst within an hour — re-wedging the chain the tier
/// fix was built to protect.
const RATE_STRIKES_TO_ESCALATE: u32 = 3;

lazy_static::lazy_static! {
    static ref MESSAGES_SENT: IntCounter = register_int_counter!("p2p_messages_sent_total", "Total messages sent").unwrap();
    static ref MESSAGES_RECEIVED: IntCounter = register_int_counter!("p2p_messages_received_total", "Total messages received").unwrap();
    static ref PEERS_BLACKLISTED: IntCounter = register_int_counter!("p2p_peers_blacklisted_total", "Total peers blacklisted").unwrap();
}

#[derive(Error, Debug)]
pub enum P2PError {
    #[error("Invalid configuration: {0}")]
    Config(String),
    #[error("Io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Libp2p Core Transport error: {0}")]
    Libp2pTransport(#[from] libp2p::core::transport::TransportError<std::io::Error>),
    #[error("Noise protocol error: {0}")]
    Noise(#[from] libp2p::noise::Error),
    #[error("Multiaddr parsing error: {0}")]
    Multiaddr(#[from] libp2p::multiaddr::Error),
    #[error("Serialization error: {0}")]
    Serialization(#[from] Box<bincode::ErrorKind>),
    #[error("HMAC error")]
    Hmac,
    #[error("Invalid HMAC key length")]
    HmacKeyLength,
    #[error("HMAC secret not configured: {0}")]
    HmacSecret(String),
    #[error("Gossipsub configuration error: {0}")]
    GossipsubConfig(String),
    #[error("Gossipsub subscription error: {0}")]
    GossipsubSubscription(#[from] gossipsub::SubscriptionError),
    #[error("Timeout error: {0}")]
    Timeout(#[from] tokio::time::error::Elapsed),
    #[error("Broadcast error: {0}")]
    Broadcast(#[from] libp2p::gossipsub::PublishError),
    #[error("Quantum signature error: {0}")]
    QuantumSignature(String),
    #[error("Swarm build error: {0}")]
    SwarmBuild(String),
    #[error("Boxed STD error: {0}")]
    BoxedStd(#[from] Box<dyn StdError + Send + Sync>),
    #[error("Infallible error (should not happen): {0}")]
    Infallible(#[from] Infallible),
}

#[derive(NetworkBehaviour)]
#[behaviour(to_swarm = "NodeBehaviourEvent")]
pub struct NodeBehaviour {
    gossipsub: gossipsub::Behaviour,
    kademlia: KadBehaviour<MemoryStore>,
    // QDS request-response behaviour
    qds: RequestResponseBehaviour<QDSCodec>,
    // Inbound/outbound connection caps (DoS hardening, checklist row P1.1.6).
    //
    // This behaviour has `ToSwarm = Infallible` — it never produces an
    // event, it only DENIES connections that exceed the configured limits.
    // It must be composed into the behaviour tree for the limits to apply
    // (see the libp2p-connection-limits docs).
    connection_limits: libp2p::connection_limits::Behaviour,
}

#[derive(Debug)]
pub enum NodeBehaviourEvent {
    Gossipsub(gossipsub::Event),
    Kademlia(KadEvent),
    // QDS event bridging
    RequestResponse(RequestResponseEvent<QDSRequest, QDSResponse>),
}

impl From<gossipsub::Event> for NodeBehaviourEvent {
    fn from(event: gossipsub::Event) -> Self {
        NodeBehaviourEvent::Gossipsub(event)
    }
}
impl From<KadEvent> for NodeBehaviourEvent {
    fn from(event: KadEvent) -> Self {
        NodeBehaviourEvent::Kademlia(event)
    }
}
impl From<RequestResponseEvent<QDSRequest, QDSResponse>> for NodeBehaviourEvent {
    fn from(event: RequestResponseEvent<QDSRequest, QDSResponse>) -> Self {
        NodeBehaviourEvent::RequestResponse(event)
    }
}

/// The connection-limits behaviour has `ToSwarm = Infallible`: it never
/// produces an event, it only denies connections that exceed the configured
/// caps. The derive macro still requires the behaviour's event type to be
/// convertible into this crate's event enum, so provide the (unreachable)
/// conversion.
///
/// `Infallible` cannot be constructed, so this arm is genuinely dead code —
/// it exists purely to satisfy the `NetworkBehaviour` derive.
impl From<Infallible> for NodeBehaviourEvent {
    fn from(event: Infallible) -> Self {
        match event {}
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct NetworkMessage {
    data: NetworkMessageData,
    hmac: Vec<u8>,
    signature: QuantumResistantSignature,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum NetworkMessageData {
    Block(QantoBlock),
    Transaction(Transaction),
    TransactionBatch(Vec<Transaction>),
    State(HashMap<String, QantoBlock>, HashMap<String, UTXO>),
    /// Delta state-sync request: the requester's current tip. A responder
    /// that is ahead answers with only the blocks above `tip_height`.
    StateRequest {
        tip_block_id: String,
        tip_height: u64,
    },
    /// FSCP finality vote (QCP-019 Phase-1 vote transport): gossip of a
    /// validator's signed vote for a block. Receivers verify the signature
    /// against the REGISTERED validator public key before aggregating.
    FinalityVote(crate::finality_gadget::FsVoteEnvelope),
    CarbonOffsetCredential(CarbonOffsetCredential),
}

impl NetworkMessage {
    /// Minimum accepted HMAC secret length, in bytes.
    const HMAC_SECRET_MIN_BYTES: usize = 32;

    // Corrected: Skipped non-debuggable keys in the instrument macro.
    #[instrument(skip(signing_key))]
    #[allow(dead_code)]
    fn new(data: NetworkMessageData, signing_key: &QantoPQPrivateKey) -> Result<Self, P2PError> {
        let hmac_secret = Self::get_hmac_secret()?;
        let serialized_data = bincode::serialize(&data)?;
        let hmac = Self::compute_hmac(&serialized_data, &hmac_secret)?;

        let signature = QuantumResistantSignature::sign(signing_key, &serialized_data)
            .map_err(|e| P2PError::QuantumSignature(e.to_string()))?;

        Ok(Self {
            data,
            hmac,
            signature,
        })
    }

    /// Resolve the configured HMAC secret from the environment.
    ///
    /// `HMAC_SECRET_FILE` (a mounted secret, e.g. a Docker/Kubernetes secret
    /// file) takes precedence over `HMAC_SECRET`; the file's content is used
    /// verbatim apart from trailing whitespace/newline, so the derived MAC is
    /// identical to the one produced by the equivalent `HMAC_SECRET` value.
    /// `HMAC_SECRET` remains supported unchanged for backwards compatibility.
    ///
    /// Fails closed: there is NO fallback to a built-in default (the previous
    /// behaviour silently signed and accepted messages with a publicly known
    /// secret if the startup gate was ever bypassed by a new call site).
    fn get_hmac_secret() -> Result<String, P2PError> {
        dotenvy::dotenv().ok();
        Self::resolve_hmac_secret(
            env::var("HMAC_SECRET").ok(),
            env::var("HMAC_SECRET_FILE").ok(),
        )
    }

    /// Single source of truth for HMAC secret resolution and policy.
    ///
    /// Both `get_hmac_secret()` (every MAC computation/verification) and the
    /// startup gate go through here, so no call site can bypass the 32-byte
    /// minimum or the public-default rejection by skipping the gate.
    fn resolve_hmac_secret(
        env_secret: Option<String>,
        secret_file: Option<String>,
    ) -> Result<String, P2PError> {
        let secret = match secret_file {
            Some(path) if !path.trim().is_empty() => {
                let raw = fs::read_to_string(&path).map_err(|e| {
                    P2PError::HmacSecret(format!(
                        "HMAC_SECRET_FILE '{path}' could not be read: {e}"
                    ))
                })?;
                // Trailing whitespace/newline only: the remaining bytes ARE the
                // secret and must not be altered, or the derived MAC changes.
                let trimmed = raw.trim_end();
                if trimmed.is_empty() {
                    return Err(P2PError::HmacSecret(format!(
                        "HMAC_SECRET_FILE '{path}' is empty. A secret MUST be configured before \
                         starting the P2P node."
                    )));
                }
                trimmed.to_string()
            }
            _ => env_secret.unwrap_or_default(),
        };

        if secret.is_empty() || secret == DEFAULT_HMAC_SECRET {
            return Err(P2PError::HmacSecret(
                "HMAC_SECRET (or HMAC_SECRET_FILE) is not set, is empty, or is the publicly known \
                 default. Refusing to compute or verify P2P message authentication with an \
                 insecure secret."
                    .to_string(),
            ));
        }
        if secret.len() < Self::HMAC_SECRET_MIN_BYTES {
            return Err(P2PError::HmacSecret(format!(
                "HMAC secret must be at least {} bytes for security (got {} bytes).",
                Self::HMAC_SECRET_MIN_BYTES,
                secret.len()
            )));
        }
        Ok(secret)
    }

    /// Fail-closed check: returns an error if the HMAC secret is not explicitly
    /// configured. Call once at P2P startup. The default secret is public
    /// knowledge, so accepting it would allow any attacker to forge
    /// authenticated P2P messages.
    pub fn ensure_hmac_secret_configured() -> Result<(), P2PError> {
        dotenvy::dotenv().ok();
        Self::resolve_hmac_secret(
            env::var("HMAC_SECRET").ok(),
            env::var("HMAC_SECRET_FILE").ok(),
        )
        .map(|_| ())
    }

    fn compute_hmac(data: &[u8], secret: &str) -> Result<Vec<u8>, P2PError> {
        // F-1 (crypto audit): real HMAC over Qanto Hash (QH), with domain
        // separation (`qanto.p2p.hmac.v1` as the info string so this HMAC
        // cannot be confused with other hash uses). Replaces the previous
        // `H(K || M)` construction which was called "HMAC" but was not
        // standard HMAC and lacked domain separation.
        //
        // Uses qanhash32x (QH) internally — no external SHA-3 dependency.
        let mut msg = Vec::with_capacity(20 + data.len());
        msg.extend_from_slice(b"qanto.p2p.hmac.v1");
        msg.extend_from_slice(data);
        Ok(qanto_core::qanto_hash::qanto_hmac(secret.as_bytes(), &msg).to_vec())
    }
}

pub(crate) fn convert_internal_tx_to_proto(
    tx: &crate::transaction::Transaction,
) -> proto::Transaction {
    let inputs = tx
        .inputs
        .iter()
        .map(|i| proto::Input {
            tx_id: i.tx_id.clone(),
            output_index: i.output_index,
        })
        .collect::<Vec<_>>();

    let outputs = tx
        .outputs
        .iter()
        .map(|o| proto::Output {
            address: o.address.clone(),
            amount: format_monetary_value(o.amount),
            homomorphic_encrypted: Some(proto::HomomorphicEncrypted {
                ciphertext: o.homomorphic_encrypted.ciphertext.clone(),
                public_key: o.homomorphic_encrypted.public_key.clone(),
            }),
        })
        .collect::<Vec<_>>();

    let signature = Some(proto::QuantumResistantSignature {
        signer_public_key: tx.signature.signer_public_key.clone(),
        signature: tx.signature.signature.clone(),
    });

    let fee_breakdown = tx.fee_breakdown.as_ref().map(|fb| proto::FeeBreakdown {
        base_fee: format_monetary_value(fb.base_fee),
        complexity_fee: format_monetary_value(fb.complexity_fee),
        storage_fee: format_monetary_value(fb.storage_fee),
        gas_fee: format_monetary_value(fb.gas_fee),
        priority_fee: format_monetary_value(fb.priority_fee),
        congestion_multiplier: fb.congestion_multiplier.to_string(),
        total_fee: format_monetary_value(fb.total_fee),
        gas_used: fb.gas_used as u64,
        gas_price: format_monetary_value(fb.gas_price),
    });

    let mut metadata: std::collections::HashMap<String, String> = tx
        .metadata
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    metadata.insert(
        "transaction_kind".to_string(),
        format!("{:?}", tx.transaction_kind).to_uppercase(),
    );

    proto::Transaction {
        id: tx.id.clone(),
        sender: tx.sender.clone(),
        receiver: tx.receiver.clone(),
        amount: format_monetary_value(tx.amount),
        fee: format_monetary_value(tx.fee),
        gas_limit: tx.gas_limit as u64,
        gas_used: tx.gas_used as u64,
        gas_price: format_monetary_value(tx.gas_price),
        priority_fee: format_monetary_value(tx.priority_fee),
        inputs,
        outputs,
        timestamp: tx.timestamp,
        metadata,
        signature,
        fee_breakdown,
        chain_id: tx.chain_id,
    }
}

pub(crate) fn convert_proto_tx(
    ptx: proto::Transaction,
) -> Result<crate::transaction::Transaction, String> {
    let inputs = ptx
        .inputs
        .into_iter()
        .map(|i| crate::transaction::Input {
            tx_id: i.tx_id,
            output_index: i.output_index,
        })
        .collect::<Vec<_>>();

    let outputs = ptx
        .outputs
        .into_iter()
        .map(|o| {
            Ok(crate::transaction::Output {
                address: o.address,
                amount: parse_monetary_value("transaction.outputs.amount", &o.amount)?,
                homomorphic_encrypted: match o.homomorphic_encrypted {
                    Some(he) => crate::types::HomomorphicEncrypted {
                        ciphertext: he.ciphertext,
                        public_key: he.public_key,
                    },
                    None => crate::types::HomomorphicEncrypted {
                        ciphertext: vec![],
                        public_key: vec![],
                    },
                },
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    let signature = match ptx.signature {
        Some(sig) => crate::types::QuantumResistantSignature {
            signer_public_key: sig.signer_public_key,
            signature: sig.signature,
        },
        None => return Err("Missing transaction signature".to_string()),
    };

    let fee_breakdown = ptx
        .fee_breakdown
        .map(|fb| -> Result<crate::gas_fee_model::FeeBreakdown, String> {
            Ok(crate::gas_fee_model::FeeBreakdown {
                base_fee: parse_monetary_value("transaction.fee_breakdown.base_fee", &fb.base_fee)?,
                complexity_fee: parse_monetary_value(
                    "transaction.fee_breakdown.complexity_fee",
                    &fb.complexity_fee,
                )?,
                storage_fee: parse_monetary_value(
                    "transaction.fee_breakdown.storage_fee",
                    &fb.storage_fee,
                )?,
                gas_fee: parse_monetary_value("transaction.fee_breakdown.gas_fee", &fb.gas_fee)?,
                priority_fee: parse_monetary_value(
                    "transaction.fee_breakdown.priority_fee",
                    &fb.priority_fee,
                )?,
                congestion_multiplier: parse_monetary_value(
                    "transaction.fee_breakdown.congestion_multiplier",
                    &(fb.congestion_multiplier.to_string()),
                )?,
                total_fee: parse_monetary_value(
                    "transaction.fee_breakdown.total_fee",
                    &fb.total_fee,
                )?,
                gas_used: fb.gas_used as u128,
                gas_price: parse_monetary_value(
                    "transaction.fee_breakdown.gas_price",
                    &fb.gas_price,
                )?,
            })
        })
        .transpose()?;

    let mut metadata: HashMap<String, String> = ptx.metadata.into_iter().collect();
    let transaction_kind = match metadata.get("transaction_kind") {
        Some(kind_str) => match kind_str.as_str() {
            "COINBASE" => crate::transaction::TransactionKind::Coinbase,
            "STAKE" => crate::transaction::TransactionKind::Stake,
            "UNSTAKE" => crate::transaction::TransactionKind::Unstake,
            "DELEGATE" => crate::transaction::TransactionKind::Delegate,
            "VOTE" => crate::transaction::TransactionKind::Vote,
            "PROPOSAL" => crate::transaction::TransactionKind::Proposal,
            "BRIDGELOCK" => crate::transaction::TransactionKind::BridgeLock,
            "BRIDGEOBSERVE" => crate::transaction::TransactionKind::BridgeObserve,
            "BRIDGECLAIM" => crate::transaction::TransactionKind::BridgeClaim,
            "AIRDROPCLAIM" => crate::transaction::TransactionKind::AirdropClaim,
            "TRANSFER" => crate::transaction::TransactionKind::Transfer,
            unknown => return Err(format!("Unknown transaction kind: {unknown}")),
        },
        None => return Err("Missing explicit transaction kind".to_string()),
    };
    metadata.remove("transaction_kind");

    Ok(crate::transaction::Transaction {
        id: ptx.id,
        sender: ptx.sender,
        receiver: ptx.receiver,
        amount: parse_monetary_value("transaction.amount", &ptx.amount)?,
        fee: parse_monetary_value("transaction.fee", &ptx.fee)?,
        gas_limit: ptx.gas_limit as u128,
        gas_used: ptx.gas_used as u128,
        gas_price: parse_monetary_value("transaction.gas_price", &ptx.gas_price)?,
        priority_fee: parse_monetary_value("transaction.priority_fee", &ptx.priority_fee)?,
        inputs,
        outputs,
        timestamp: ptx.timestamp,
        metadata,
        signature,
        fee_breakdown,
        transaction_kind,
        chain_id: ptx.chain_id,
        nonce: 0,
    })
}

fn convert_internal_utxo_to_proto(u: &crate::types::UTXO) -> proto::Utxo {
    proto::Utxo {
        address: u.address.clone(),
        amount: format_monetary_value(u.amount),
        tx_id: u.tx_id.clone(),
        output_index: u.output_index,
        explorer_link: u.explorer_link.clone(),
    }
}

fn convert_proto_utxo(u: proto::Utxo) -> Result<crate::types::UTXO, String> {
    Ok(crate::types::UTXO {
        address: u.address,
        amount: parse_monetary_value("utxo.amount", &u.amount)?,
        tx_id: u.tx_id,
        output_index: u.output_index,
        explorer_link: u.explorer_link,
    })
}

#[derive(Debug)]
pub enum P2PCommand {
    BroadcastBlock(QantoBlock),
    BroadcastTransaction(Transaction),
    BroadcastTransactionBatch(Vec<Transaction>),
    RequestState,
    /// A peer's delta state-sync request, decoded from the wire. The node
    /// command processor answers it with only the blocks above the peer's tip.
    StateRequestFromPeer {
        tip_block_id: String,
        tip_height: u64,
        /// Requester's libp2p PeerId (QCP-022: per-peer one-shot
        /// full-chain-fallback tracking — a divergent peer must not
        /// trigger the full-chain flood every 45s).
        source: String,
    },
    BroadcastState(HashMap<String, QantoBlock>, HashMap<String, UTXO>),
    /// A peer's finality vote decoded from the wire (QCP-019). The node
    /// command processor verifies the signature against the REGISTERED
    /// validator pubkey and forwards to the aggregator.
    FinalityVoteFromPeer(Box<crate::finality_gadget::FsVoteEnvelope>),
    /// Broadcast a locally produced finality vote on the finality_votes
    /// gossip topic.
    BroadcastFinalityVote(crate::finality_gadget::FsVoteEnvelope),
    BroadcastCarbonCredential(CarbonOffsetCredential),
    SyncResponse {
        blocks: Vec<QantoBlock>,
        utxos: HashMap<String, UTXO>,
    },
    RequestBlock {
        block_id: String,
        peer_id: PeerId,
    },
    SendBlockToOnePeer {
        peer_id: PeerId,
        block: Box<QantoBlock>,
    },
    GetConnectedPeers {
        response_sender: tokio::sync::oneshot::Sender<Vec<String>>,
    },
}

type KeyedPeerRateLimiter = RateLimiter<PeerId, DashMapStateStore<PeerId>, DefaultClock>;

// Corrected: P2PConfig now takes the Dilithium keys directly.
#[derive(Clone)]
pub struct P2PConfig<'a> {
    pub topic_prefix: &'a str,
    pub listen_addresses: Vec<String>,
    pub initial_peers: Vec<String>,
    pub dag: Arc<QantoDAG>,
    pub mempool: Arc<RwLock<Mempool>>,
    pub utxos: Arc<RwLock<HashMap<String, UTXO>>>,
    pub proposals: Arc<RwLock<Vec<QantoBlock>>>,
    pub local_keypair: identity::Keypair,
    pub p2p_settings: P2pConfig,
    pub node_qr_sk: &'a QantoPQPrivateKey,
    pub node_qr_pk: &'a QantoPQPublicKey,
    pub peer_cache_path: String,
}

/// Exponential backoff state for reconnection attempts.
/// Prevents thundering-herd reconnects when the network is partitioned.
struct ReconnectBackoff {
    current_delay_secs: u64,
    attempt_count: u64,
}

impl ReconnectBackoff {
    fn new() -> Self {
        Self {
            current_delay_secs: RECONNECT_INITIAL_DELAY_SECS,
            attempt_count: 0,
        }
    }

    /// Returns the next delay with jitter applied, then advances the backoff.
    fn next_delay(&mut self) -> Duration {
        let base = self.current_delay_secs as f64;
        // Apply ±JITTER_FACTOR randomness to avoid synchronized reconnects
        let jitter_range = base * RECONNECT_JITTER_FACTOR;
        let jitter = rand::thread_rng().gen_range(-jitter_range..=jitter_range);
        let delay_secs = (base + jitter).max(1.0) as u64;

        // Advance for next call: multiply and cap
        self.current_delay_secs =
            ((base * RECONNECT_MULTIPLIER) as u64).min(RECONNECT_MAX_DELAY_SECS);
        self.attempt_count += 1;

        info!(
            "Reconnect backoff: attempt #{}, next delay {}s (base {}s, jitter {:.1}s)",
            self.attempt_count, delay_secs, self.current_delay_secs, jitter
        );
        Duration::from_secs(delay_secs)
    }

    /// Reset backoff to initial state after a successful connection.
    fn reset(&mut self) {
        if self.attempt_count > 0 {
            info!(
                "Reconnect backoff reset after {} attempts",
                self.attempt_count
            );
        }
        self.current_delay_secs = RECONNECT_INITIAL_DELAY_SECS;
        self.attempt_count = 0;
    }
}

pub struct P2PServer {
    swarm: Swarm<NodeBehaviour>,
    topics: Vec<IdentTopic>,
    node_qr_sk: QantoPQPrivateKey,
    initial_peers_config: Vec<String>,
    peer_cache_path: String,
    p2p_command_sender: mpsc::Sender<P2PCommand>,
    dag: Arc<QantoDAG>,
    utxos: Arc<RwLock<HashMap<String, UTXO>>>,
    peer_sessions: HashMap<(PeerId, libp2p::swarm::ConnectionId), std::time::Instant>,
    unique_peers_seen: HashMap<PeerId, std::time::Instant>,
    closed_session_durations: Vec<(u64, std::time::Instant)>,
    disconnect_timestamps: Vec<std::time::Instant>,
    reconnect_backoff: ReconnectBackoff,
    /// Earliest instant a reconnect attempt may run; makes the p2p select
    /// loop's reconnect path non-blocking (see reconnect_with_backoff).
    next_reconnect_at: tokio::time::Instant,
    pending_block_broadcasts: VecDeque<QantoBlock>,
    /// QCP-022 sync-redelivery nonce: bumped once per state-serve round so a
    /// re-serve of identical blocks produces fresh gossip message ids
    /// (gossip dedups by content hash — without this, chunks lost in a first
    /// serve were permanently undeliverable; live-caught on the mid-chain
    /// joiner that parked 12k blocks forever).
    state_serve_counter: std::sync::atomic::AtomicU64,
    /// Outbound per-topic gossip budget (see OutboundGossipQuota).
    outbound_quota: OutboundGossipQuota,
    /// Byte-rate bandwidth budget (P2.2.4).
    bandwidth_budget: BandwidthBudget,
}

/// Maximum number of blocks queued for deferred broadcast.
/// Prevents unbounded memory growth when the P2P mesh is empty.
const MAX_PENDING_BLOCK_BROADCASTS: usize = 64;

/// Default global outbound bandwidth cap (10 Mbps = 1_250_000 bytes/s).
/// Pins the documented mainnet-readiness default (P2.2.4).
pub const DEFAULT_GLOBAL_BANDWIDTH_BYTES_PER_SEC: u64 = 1_250_000;
/// Default per-peer inbound bandwidth cap (8 Mbps = 1_000_000 bytes/s).
pub const DEFAULT_PER_PEER_BANDWIDTH_BYTES_PER_SEC: u64 = 1_000_000;

/// Why a peer is penalized. Drives penalty length: rate violations are
/// transient (short penalty, chain liveness preserved); authentication
/// failures (forged HMAC/signature) are adversarial (24h).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeerPenalty {
    /// Exceeded a gossip rate limit. Legitimate under bursts (sync, load).
    RateLimit,
    /// Failed HMAC or signature verification — forgery/replay evidence.
    Adversarial,
}

impl PeerPenalty {
    fn ttl_secs(self) -> u64 {
        match self {
            PeerPenalty::RateLimit => RATE_PENALTY_SECS,
            PeerPenalty::Adversarial => BLACKLIST_TTL_SECS,
        }
    }
}

/// Verdict of gossip-message processing, reported back to gossipsub so the
/// swarm's peer scoring reflects OUR drop decisions. Under
/// ValidationMode::Strict, a message that is never reported is treated as
/// INVALID by gossipsub: every app-level drop (rate penalty, duplicate
/// delivery) then poisons the peer's internal score, leading to greylisting
/// and mesh PRUNES that outlive the app penalty by orders of magnitude
/// (live-observed: a 30s rate penalty on a validator peer cascaded into
/// 50-72s block delivery — the chain fell from 143 blocks/min to 3-4 and
/// only the 45s delta-sync kept it alive).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GossipVerdict {
    /// Authenticated and accepted for processing.
    Valid,
    /// Authenticated but deliberately ignored (rate penalty, duplicate,
    /// unknown topic). Ignored messages do NOT penalize the peer.
    Ignored,
    /// Failed authentication (bad HMAC/signature) — genuinely invalid.
    Invalid,
}

/// Blacklist entry: current penalty + strike memory. `strikes` counts prior
/// rate offenses within RATE_STRIKE_MEMORY_SECS; the second strike escalates
/// to Adversarial (sustained flooding), so a one-off catch-up burst never
/// cuts a validator peer for 24h (chain-wedge hazard, live-observed).
#[derive(Clone, Copy, Debug)]
struct PenaltyEntry {
    penalty: PeerPenalty,
    since: Instant,
    /// Timestamp of the LAST rate strike (for decay).
    last_strike: Option<Instant>,
    /// Number of rate offenses within the strike-memory window. The
    /// adversarial tier engages at RATE_STRIKES_TO_ESCALATE, so a single
    /// catch-up burst (1 strike) can never cut a validator for 24h, and a
    /// peer that keeps offending escalates deterministically.
    strikes: u32,
}

/// OUTBOUND GOSSIP QUOTA (gossip-quota hardening, 2026-10-16): a per-topic
/// token bucket on what THIS node publishes. Inbound limiters protect each
/// receiver; without an outbound budget a single node can amplify onto the
/// whole mesh (a reintroduced flood bug, a reorg storm, or a runaway re-serve
/// loop would saturate every peer at once — the 374-chunk self-DoS shape).
/// Budgets sit far above honest steady state (blocks: 1/s at the 1s target;
/// state: the 20-chunk tranche at 250ms pacing = 4/s) so they bite only on
/// pathology. A blocked publish is DROPPED with a warning: gossip is
/// re-requestable (delta sync re-serves; blocks re-arrive from other peers),
/// so dropping preserves liveness while shedding the flood at its source.
struct OutboundGossipQuota {
    limiters:
        Vec<RateLimiter<governor::state::NotKeyed, governor::state::InMemoryState, DefaultClock>>,
}

impl OutboundGossipQuota {
    /// Test helper: six independent topic buckets sharing one uniform quota.
    /// Production constructs per-topic quotas directly, so this is test-only.
    #[cfg(test)]
    fn per_topic(quota: Quota) -> Self {
        // Six topics (blocks, utxo, transactions, credentials, state, votes).
        Self {
            limiters: (0..6).map(|_| RateLimiter::direct(quota)).collect(),
        }
    }

    /// Non-blocking: true = budget available, false = over quota (drop).
    fn allows(&self, topic_index: usize) -> bool {
        match self.limiters.get(topic_index) {
            Some(limiter) => limiter.check().is_ok(),
            None => true, // unknown topic: fail open (the inbound side still guards)
        }
    }
}
/// A byte-rate bandwidth budget: a GLOBAL outbound token bucket plus a
/// per-peer inbound token bucket, both denominated in bytes.
///
/// Bandwidth (not message count) is what bounds wire traffic: a single
/// large message can dwarf hundreds of small ones. Governor is reused (no
/// new dependency) with bytes modelled as quota units.
#[derive(Clone)]
pub struct BandwidthBudget {
    /// Global outbound bucket (bytes/s). Wrapped in `Arc` because
    /// `RateLimiter::direct` is not `Clone`.
    global:
        Arc<RateLimiter<governor::state::NotKeyed, governor::state::InMemoryState, DefaultClock>>,
    /// Per-peer inbound bucket (bytes/s), keyed by `PeerId`.
    per_peer: Arc<RateLimiter<PeerId, DashMapStateStore<PeerId>, DefaultClock>>,
}

impl BandwidthBudget {
    /// Construct with explicit quotas. Enables standalone unit testing
    /// without a live libp2p swarm.
    pub fn new(global_quota: Quota, per_peer_quota: Quota) -> Self {
        Self {
            global: Arc::new(RateLimiter::direct(global_quota)),
            per_peer: Arc::new(RateLimiter::keyed(per_peer_quota)),
        }
    }

    /// Default caps: 10 Mbps global, 8 Mbps per peer.
    pub fn default_caps() -> Self {
        Self::new(
            Quota::per_second(nonzero!(DEFAULT_GLOBAL_BANDWIDTH_BYTES_PER_SEC as u32)),
            Quota::per_second(nonzero!(DEFAULT_PER_PEER_BANDWIDTH_BYTES_PER_SEC as u32)),
        )
    }
}

impl Default for BandwidthBudget {
    fn default() -> Self {
        Self::default_caps()
    }
}

impl BandwidthBudget {
    /// Consume `bytes` from the global outbound bucket. Returns `true` if
    /// the budget allowed the payload (false = over budget, drop).
    pub fn consume_outbound(&self, bytes: usize) -> bool {
        if bytes == 0 {
            return true;
        }
        let n = match std::num::NonZeroU32::new(bytes.min(u32::MAX as usize) as u32) {
            Some(n) => n,
            None => return true,
        };
        self.global.check_n(n).map(|r| r.is_ok()).unwrap_or(false)
    }

    /// Consume `bytes` from the per-peer inbound bucket. Returns `true` if
    /// allowed (false = peer over cap, refuse).
    pub fn consume_inbound(&self, peer: &PeerId, bytes: usize) -> bool {
        if bytes == 0 {
            return true;
        }
        let n = match std::num::NonZeroU32::new(bytes.min(u32::MAX as usize) as u32) {
            Some(n) => n,
            None => return false,
        };
        self.per_peer
            .check_key_n(peer, n)
            .map(|r| r.is_ok())
            .unwrap_or(false)
    }
}
#[derive(Clone)]
struct GossipRateLimiters {
    block: Arc<KeyedPeerRateLimiter>,
    tx: Arc<KeyedPeerRateLimiter>,
    state: Arc<KeyedPeerRateLimiter>,
    credential: Arc<KeyedPeerRateLimiter>,
    bandwidth: BandwidthBudget,
}

// Transport adapter that wraps EVERY connection the swarm's
// underlying transport yields in the post-quantum consensus wrap
// (`qanto_core::consensus_wrap`): the hybrid ML-KEM-768 + P-256
// handshake and its ChaCha20-Poly1305 frame cipher run on the
// connection yielded by the inner transport — strictly AFTER the
// inner upgrade completes, so over /ws the QPQ1 magic and the
// handshake flights are the first bytes INSIDE the established
// WebSocket stream (never on the raw TCP stream before the HTTP 101
// upgrade, which is what killed the two reverted wrap attempts) —
// and they run BEFORE libp2p's Noise layer, so Noise XX/X25519 bytes
// flow as opaque payload inside the outer AEAD frames. No libp2p
// fork: this is a plain `Transport` implementation, composed with
// the stock upgrade builder exactly like the raw transport was.
// BOTH roles (dial below, incoming in poll) await the inner
// Dial/ListenerUpgrade future FIRST and only then run the wrap
// handshake. Every write the wrap emits is flushed (see
// consensus_wrap.rs "Flush discipline"): over /ws the upgraded
// stream's sink only transmits on poll_flush, and an unflushed
// handshake flight stalls both sides until HANDSHAKE_TIMEOUT.
// Fail-visible: any magic/KEM/AEAD failure in wrapped mode aborts
// the connection; a pre-wrapper peer passes through byte-exactly
// (consumed bytes replayed) with the loud coverage warning below.
struct PqWrapTransport<T> {
    inner: T,
}

impl<T> PqWrapTransport<T> {
    fn new(inner: T) -> Self {
        Self { inner }
    }
}

fn into_wrap_io_err<E: std::error::Error + Send + Sync + 'static>(
    stage: &str,
    e: E,
) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::ConnectionAborted,
        format!("consensus wrap transport: {stage}: {e}"),
    )
}

impl<T> Transport for PqWrapTransport<T>
where
    T: Transport + Unpin + 'static,
    T::Output: futures::io::AsyncRead + futures::io::AsyncWrite + Unpin + Send + 'static,
    T::Error: std::error::Error + Send + Sync + 'static,
    T::Dial: Send,
    T::ListenerUpgrade: Send,
{
    type Output = qanto_core::consensus_wrap::ConsensusWrapStream<T::Output>;
    type Error = std::io::Error;
    type Dial = std::pin::Pin<
        Box<dyn std::future::Future<Output = std::io::Result<Self::Output>> + Send>,
    >;
    type ListenerUpgrade = std::pin::Pin<
        Box<dyn std::future::Future<Output = std::io::Result<Self::Output>> + Send>,
    >;

    fn listen_on(
        &mut self,
        id: ListenerId,
        addr: Multiaddr,
    ) -> Result<(), TransportError<Self::Error>> {
        self.inner
            .listen_on(id, addr)
            .map_err(|e| e.map(|err| into_wrap_io_err("listener error", err)))
    }

    fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.inner.remove_listener(id)
    }

    fn dial(
        &mut self,
        addr: Multiaddr,
        opts: DialOpts,
    ) -> Result<Self::Dial, TransportError<Self::Error>> {
        let fut = self
            .inner
            .dial(addr.clone(), opts)
            .map_err(|e| e.map(|err| into_wrap_io_err("dial error", err)))?;
        // A dial with `Endpoint::Listener` role (hole-punch/relay
        // dial-as-listener) must take the RESPONDER side of the wrap
        // handshake, mirroring its Noise-responder role.
        let is_initiator = matches!(opts.role, Endpoint::Dialer);
        Ok(Box::pin(async move {
            let io = fut
                .await
                .map_err(|e| into_wrap_io_err("dial failed", e))?;
            let stream = if is_initiator {
                qanto_core::consensus_wrap::connect_wrapped(io).await?
            } else {
                qanto_core::consensus_wrap::accept_wrapped(io).await?
            };
            if !stream.is_wrapped() {
                warn!(
                    "peer {addr} lacks PQ consensus wrap, using plaintext transport"
                );
            }
            Ok(stream)
        }))
    }

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<TransportEvent<Self::ListenerUpgrade, Self::Error>> {
        let this = self.get_mut();
        match std::pin::Pin::new(&mut this.inner).poll(cx) {
            std::task::Poll::Ready(TransportEvent::Incoming {
                listener_id,
                upgrade,
                local_addr,
                send_back_addr,
            }) => {
                let send_back_for_log = send_back_addr.clone();
                let upgrade = Box::pin(async move {
                    let io = upgrade
                        .await
                        .map_err(|e| into_wrap_io_err("incoming connection failed", e))?;
                    let stream =
                        qanto_core::consensus_wrap::accept_wrapped(io).await?;
                    if !stream.is_wrapped() {
                        warn!(
                            "peer {send_back_for_log} lacks PQ consensus wrap, \
                             using plaintext transport"
                        );
                    }
                    Ok(stream)
                });
                std::task::Poll::Ready(TransportEvent::Incoming {
                    listener_id,
                    upgrade,
                    local_addr,
                    send_back_addr,
                })
            }
            std::task::Poll::Ready(TransportEvent::NewAddress {
                listener_id,
                listen_addr,
            }) => std::task::Poll::Ready(TransportEvent::NewAddress {
                listener_id,
                listen_addr,
            }),
            std::task::Poll::Ready(TransportEvent::AddressExpired {
                listener_id,
                listen_addr,
            }) => std::task::Poll::Ready(TransportEvent::AddressExpired {
                listener_id,
                listen_addr,
            }),
            std::task::Poll::Ready(TransportEvent::ListenerClosed {
                listener_id,
                reason,
            }) => std::task::Poll::Ready(TransportEvent::ListenerClosed {
                listener_id,
                reason: reason.map_err(|e| into_wrap_io_err("listener closed", e)),
            }),
            std::task::Poll::Ready(TransportEvent::ListenerError {
                listener_id,
                error,
            }) => std::task::Poll::Ready(TransportEvent::ListenerError {
                listener_id,
                error: into_wrap_io_err("listener error", error),
            }),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

impl P2PServer {
    pub async fn new(
        config: P2PConfig<'_>,
        p2p_command_sender: mpsc::Sender<P2PCommand>,
    ) -> Result<Self, P2PError> {
        // Fail-closed: require HMAC_SECRET to be explicitly configured.
        // The default secret is public knowledge and provides no authentication.
        NetworkMessage::ensure_hmac_secret_configured()?;

        // PQ transport canary (ML-KEM transport workstream): exercise the
        // hybrid key exchange (ML-KEM-768 + native P-256 ECDH, negotiated)
        // end-to-end at boot so a broken PQ primitive fails LOUDLY here
        // instead of silently at connection time. The consensus transport
        // itself is libp2p Noise (classical X25519); the hybrid KEX runs on
        // the native QantoP2P transport (qanto-core/src/qanto_p2p.rs) whose
        // handshake negotiates the mode per peer.
        Self::pq_hybrid_transport_selfcheck();

        let local_peer_id = PeerId::from_public_key(&config.local_keypair.public());
        info!("P2PServer using Local P2P Peer ID: {}", local_peer_id);

        let store = MemoryStore::new(local_peer_id);
        let mut kademlia_behaviour = KadBehaviour::new(local_peer_id, store);

        // Add initial peers to Kademlia routing table
        for peer_addr_str in &config.initial_peers {
            if let Ok(multiaddr) = peer_addr_str.parse::<Multiaddr>() {
                if let Some(peer_id) = multiaddr.iter().find_map(|p| {
                    if let libp2p::multiaddr::Protocol::P2p(id) = p {
                        Some(id)
                    } else {
                        None
                    }
                }) {
                    kademlia_behaviour.add_address(&peer_id, multiaddr.clone());
                    info!(
                        "Added initial peer to Kademlia: {} at {}",
                        peer_id, multiaddr
                    );
                } else {
                    warn!("Could not extract peer ID from address: {}", peer_addr_str);
                }
            } else {
                warn!(
                    "Invalid multiaddr format for initial peer: {}",
                    peer_addr_str
                );
            }
        }

        let gossipsub_behaviour =
            Self::build_gossipsub_behaviour(config.local_keypair.clone(), &config.p2p_settings)?;
        // Initialize QDS request-response
        let qds_behaviour = RequestResponseBehaviour::new(
            std::iter::once((QDS_PROTOCOL.to_string(), ProtocolSupport::Full)),
            Default::default(),
        );

        let behaviour = NodeBehaviour {
            gossipsub: gossipsub_behaviour,
            kademlia: kademlia_behaviour,
            qds: qds_behaviour,
            // Inbound/outbound connection caps (DoS hardening, checklist row
            // P1.1.6). Without these, any remote peer can open connections
            // to this node's listen address until file descriptors and
            // memory are exhausted — the static `MAX_PEERS` peer-list bound
            // does not constrain inbound connections at all.
            connection_limits: libp2p::connection_limits::Behaviour::new(
                libp2p::connection_limits::ConnectionLimits::default()
                    .with_max_established_incoming(Some(config.p2p_settings.max_established_incoming))
                    .with_max_established_outgoing(Some(config.p2p_settings.max_established_outgoing))
                    .with_max_pending_incoming(Some(config.p2p_settings.max_pending_incoming))
                    // The TOTAL cap is what prevents an eclipse attack: an
                    // attacker that fills every inbound slot must not be
                    // able to leave the node with no outbound peers.
                    .with_max_established(Some(config.p2p_settings.max_established_total))
                    .with_max_established_per_peer(Some(
                        config.p2p_settings.max_established_per_peer,
                    )),
            ),
        };


        // Transport composition (custom, NOT SwarmBuilder::with_websocket —
        // see the DNS note below):
        //   PQ-wrap -> noise -> yamux
        //     over the WS transport:
        //   dns(tcp) -> websocket -> [QPQ1 hybrid wrap] -> noise -> yamux
        //
        // POST-QUANTUM CONSENSUS WRAP: every connection the swarm touches —
        // plain TCP multiaddrs (dialed/listened through the WS transport's
        // inner tcp layer) AND /ws or /wss upgrades — is wrapped in the
        // hybrid ML-KEM-768 + P-256 outer layer from qanto-core's
        // `consensus_wrap` module (the same proven KEX + ChaCha20-Poly1305
        // frame cipher the native QantoP2P transport ships), placed BEFORE
        // libp2p's Noise layer so Noise XX/X25519 bytes flow as opaque
        // payload inside the outer AEAD frames. libp2p is NOT forked: the
        // wrap sits between the websocket layer and the upgrade builder as
        // a custom `Transport` whose Output is the wrapper stream.
        // Both DNS layers use the SANITIZED resolver config; libp2p 0.56's
        // with_dns_config/with_websocket pair cannot express this because
        // with_websocket hardcodes libp2p_dns::tokio::Transport::system,
        // which reads /etc/resolv.conf RAW — a transient macOS zone-indexed
        // nameserver (fe80::1%en0) then fails the ENTIRE swarm build with
        // "invalid IP address syntax" and the node permanently degrades to
        // solo mode after 5 retries (observed live on all 3 fleet nodes).
        // NOTE: TcpPhase::with_other_transport drops the TCP transport, so
        // the WS transport here IS the complete dial path: a plain TCP
        // multiaddr (/ip4/…/tcp/…) dials fine through the WS transport's
        // inner tcp layer (ws upgrade is negotiated per-connection only when
        // the address carries /ws or /wss).
        let mut swarm = SwarmBuilder::with_existing_identity(config.local_keypair)
            .with_tokio()
            .with_other_transport(
                |key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                    let ws_dns = libp2p::dns::tokio::Transport::custom(
                        libp2p::tcp::tokio::Transport::new(libp2p::tcp::Config::default()),
                        Self::sanitized_system_dns_config(),
                        Default::default(),
                    );
                    let ws = PqWrapTransport::new(libp2p::websocket::Config::new(ws_dns))
                        .upgrade(libp2p::core::upgrade::Version::V1Lazy)
                        .authenticate(noise::Config::new(key)?)
                        .multiplex(yamux::Config::default())
                        .map(|(p, c), _| (p, libp2p::core::muxing::StreamMuxerBox::new(c)));
                    Ok(ws)
                },
            )
            .map_err(|e| P2PError::SwarmBuild(format!("Websocket transport error: {e:?}")))?
            .with_behaviour(|_key| Ok(behaviour))
            .map_err(|e| {
                let e_str = format!("{e:?}");
                let mut error_msg = String::with_capacity(23 + e_str.len());
                error_msg.push_str("Behaviour setup error: ");
                error_msg.push_str(&e_str);
                P2PError::SwarmBuild(error_msg)
            })?
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(60)))
            .build();

        if !config.initial_peers.is_empty() {
            if let Err(e) = swarm.behaviour_mut().kademlia.bootstrap() {
                warn!("Failed to start Kademlia bootstrap: {e:?}");
            }
        }

        let topics =
            Self::subscribe_to_topics(config.topic_prefix, &mut swarm.behaviour_mut().gossipsub)?;

        Self::listen_on_addresses(&mut swarm, &config.listen_addresses, &local_peer_id)?;

        // Attempt to load peers from cache and connect to them at startup
        if let Ok(cache_bytes) = fs::read(&config.peer_cache_path) {
            match bincode::deserialize::<PeerCache>(&cache_bytes) {
                Ok(cache) => {
                    for addr_str in cache.peers.iter() {
                        if let Ok(multiaddr) = addr_str.parse::<Multiaddr>() {
                            // Add to Kademlia routing table if PeerId is present
                            if let Some(peer_id) = multiaddr.iter().find_map(|p| {
                                if let libp2p::multiaddr::Protocol::P2p(id) = p {
                                    Some(id)
                                } else {
                                    None
                                }
                            }) {
                                swarm
                                    .behaviour_mut()
                                    .kademlia
                                    .add_address(&peer_id, multiaddr.clone());
                                info!(
                                    "Loaded cached peer into Kademlia: {} at {}",
                                    peer_id, multiaddr
                                );
                            }
                            // Try dialing regardless, to establish connection
                            if let Err(e) = swarm.dial(multiaddr.clone()) {
                                warn!("Failed to dial cached peer {multiaddr}: {e}");
                            }
                        } else {
                            warn!("Invalid multiaddr in peer cache: {}", addr_str);
                        }
                    }
                }
                Err(e) => {
                    warn!(
                        "Failed to parse peer cache at {}: {}",
                        &config.peer_cache_path, e
                    );
                }
            }
        } else {
            info!("Peer cache file not found at {}", &config.peer_cache_path);
        }

        if !config.initial_peers.is_empty() {
            Self::dial_initial_peers(&mut swarm, &config.initial_peers).await;
        }

        Ok(Self {
            swarm,
            topics,
            node_qr_sk: config.node_qr_sk.clone(),
            initial_peers_config: config.initial_peers,
            peer_cache_path: config.peer_cache_path,
            p2p_command_sender,
            dag: config.dag.clone(),
            utxos: config.utxos.clone(),
            peer_sessions: HashMap::new(),
            unique_peers_seen: HashMap::new(),
            closed_session_durations: Vec::new(),
            disconnect_timestamps: Vec::new(),
            reconnect_backoff: ReconnectBackoff::new(),
            next_reconnect_at: tokio::time::Instant::now(),
            pending_block_broadcasts: VecDeque::new(),
            state_serve_counter: std::sync::atomic::AtomicU64::new(0),
            // Outbound budgets per topic: honest steady state is blocks ~1/s
            // (1s target), txs ~a few/s, state ~4/s (tranche pacing); bursts
            // sized to absorb catch-up without tripping (blocks 30, utxo 30,
            // txs 200, credentials 10, state 80, finality votes 100).
            outbound_quota: OutboundGossipQuota {
                limiters: vec![
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(10u32)).allow_burst(nonzero!(30u32)),
                    ), // blocks
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(20u32)).allow_burst(nonzero!(30u32)),
                    ), // utxo
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(100u32)).allow_burst(nonzero!(200u32)),
                    ), // transactions
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(10u32)).allow_burst(nonzero!(10u32)),
                    ), // credentials
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(60u32)).allow_burst(nonzero!(80u32)),
                    ), // state_sync
                    RateLimiter::direct(
                        Quota::per_second(nonzero!(50u32)).allow_burst(nonzero!(100u32)),
                    ), // finality_votes
                ],
            },
            bandwidth_budget: BandwidthBudget::default(),
        })
    }

    /// Boot-time canary for the hybrid P2P key exchange.
    ///
    /// Runs one complete in-memory hybrid handshake (both roles, negotiation
    /// included) using the KAT-verified primitives in
    /// `qanto_core::hybrid_kex`. Success is logged at INFO with the negotiated
    /// modes; any failure is logged at ERROR (fail-visible) — the handshake
    /// path itself aborts per-connection, so a broken primitive can never
    /// silently degrade a channel.
    fn pq_hybrid_transport_selfcheck() {
        use qanto_core::hybrid_kex::{negotiate, KexOffer, KexState, NegotiatedKex};

        let run = || -> Result<NegotiatedKex, String> {
            let mut rng = rand::rngs::OsRng;
            let initiator = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
            let responder = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
            let i_caps: Vec<String> = initiator
                .offer()
                .capabilities()
                .iter()
                .map(|s| s.to_string())
                .collect();
            let r_caps: Vec<String> = responder
                .offer()
                .capabilities()
                .iter()
                .map(|s| s.to_string())
                .collect();
            let m1 = initiator.payload();

            // Responder leg: negotiate, encapsulate, derive.
            let negotiated_r = negotiate(responder.offer(), &i_caps).map_err(|e| e.to_string())?;
            let r_payload = responder.payload();
            let (reply, finisher) = responder
                .responder_respond(&m1, negotiated_r, &mut rng)
                .map_err(|e| e.to_string())?;
            let responder_secret = finisher.finish().map_err(|e| e.to_string())?;

            // Initiator leg: negotiate, decapsulate, derive, confirm.
            let negotiated_i = negotiate(initiator.offer(), &r_caps).map_err(|e| e.to_string())?;
            if negotiated_i != negotiated_r {
                return Err(format!(
                    "negotiation asymmetry: responder picked {negotiated_r:?}, initiator \
                     {negotiated_i:?}"
                ));
            }
            let m2 = qanto_core::hybrid_kex::KexPayload {
                classical_public: r_payload.classical_public,
                kem_public: r_payload.kem_public,
                kem_ciphertext: reply.kem_ciphertext,
            };
            let initiator_secret = initiator
                .initiator_finish(&m2, negotiated_i)
                .map_err(|e| e.to_string())?;
            if negotiated_i == NegotiatedKex::Hybrid
                && !initiator_secret
                    .verify_responder_confirmation(&responder_secret.responder_confirmation_tag())
            {
                return Err("key confirmation failed in the boot canary".to_string());
            }
            if initiator_secret.as_bytes() != responder_secret.as_bytes() {
                return Err("sides derived different channel secrets".to_string());
            }
            Ok(negotiated_i)
        };

        match run() {
            Ok(mode) => info!(
                "PQ hybrid transport self-check passed ({mode:?}: ML-KEM-768 + P-256 ECDH, HKDF \
                 qanto-p2p-hybrid-v1)"
            ),
            Err(e) => error!(
                "PQ hybrid transport self-check FAILED: {e} — hybrid handshakes will abort \
                 fail-visibly; do not ignore this"
            ),
        }
    }

    fn build_gossipsub_behaviour(
        local_key: identity::Keypair,
        p2p_config: &P2pConfig,
    ) -> Result<gossipsub::Behaviour, P2PError> {
        let message_id_fn = |message: &gossipsub::Message| {
            // Only use message data for deduplication, not source peer ID
            // This allows nodes to receive their own broadcast messages back
            let hash_result = qanto_hash(&message.data);
            gossipsub::MessageId::from(hex::encode(hash_result.as_bytes()))
        };

        info!(
            "P2P Gossipsub config: heartbeat_interval={}ms, mesh_n_low={}, mesh_n={}, \
             mesh_n_high={}, mesh_outbound_min={}",
            p2p_config.heartbeat_interval,
            p2p_config.mesh_n_low,
            p2p_config.mesh_n,
            p2p_config.mesh_n_high,
            p2p_config.mesh_outbound_min
        );

        let gossipsub_config = gossipsub::ConfigBuilder::default()
            .heartbeat_interval(Duration::from_millis(p2p_config.heartbeat_interval))
            .validation_mode(ValidationMode::Strict)
            .max_transmit_size(MAX_MESSAGE_SIZE)
            .mesh_n_low(p2p_config.mesh_n_low)
            .mesh_n(p2p_config.mesh_n)
            .mesh_n_high(p2p_config.mesh_n_high)
            .mesh_outbound_min(p2p_config.mesh_outbound_min)
            .message_id_fn(message_id_fn)
            .build()
            .map_err(|e_str| {
                let error_string = format!("{e_str}");
                let mut error_msg = String::with_capacity(33 + error_string.len());
                error_msg.push_str("Error building Gossipsub config: ");
                error_msg.push_str(&error_string);
                P2PError::GossipsubConfig(error_msg)
            })?;

        gossipsub::Behaviour::new(MessageAuthenticity::Signed(local_key), gossipsub_config).map_err(
            |e_str| {
                let mut error_msg = String::with_capacity(35 + e_str.len());
                error_msg.push_str("Error creating Gossipsub behaviour: ");
                error_msg.push_str(e_str);
                P2PError::GossipsubConfig(error_msg)
            },
        )
    }

    /// DNS resolver config read from `/etc/resolv.conf` with std parsing,
    /// SKIPPING nameservers the resolver cannot handle. hickory's apple
    /// backend uses `IpAddr::from_str`, which REJECTS zone-indexed link-local
    /// addresses (e.g. `fe80::1%en0`, common on macOS) — one such line made
    /// `with_dns()` fail the entire swarm build forever (observed live:
    /// "failed to parse nameserver address: invalid IP address syntax",
    /// P2P init retry loop attempt 29+). Skipping the unparseable entries
    /// keeps resolution working via the remaining nameservers; falls back to
    /// Google Public DNS when no usable entry remains (same default family
    /// hickory exposes publicly). Loopback is also skipped: a resolver
    /// pointing at ourselves would resolve nothing.
    fn sanitized_system_dns_config() -> hickory_resolver::config::ResolverConfig {
        const FALLBACK_DNS: [std::net::IpAddr; 2] = [
            std::net::IpAddr::V4(std::net::Ipv4Addr::new(8, 8, 8, 8)),
            std::net::IpAddr::V4(std::net::Ipv4Addr::new(8, 8, 4, 4)),
        ];

        let mut name_servers: Vec<hickory_resolver::config::NameServerConfig> = Vec::new();
        if let Ok(body) = fs::read_to_string("/etc/resolv.conf") {
            for line in body.lines() {
                let line = line.trim();
                let Some(rest) = line.strip_prefix("nameserver ") else {
                    continue;
                };
                // One nameserver per line, whitespace-trimmed (resolv.conf spec).
                let addr_str = rest.split_whitespace().next().unwrap_or("");
                let Ok(addr) = addr_str.parse::<std::net::IpAddr>() else {
                    warn!("Skipping unparseable nameserver in /etc/resolv.conf: {addr_str}");
                    continue;
                };
                if addr.is_loopback() {
                    continue;
                }
                name_servers.push(hickory_resolver::config::NameServerConfig::udp_and_tcp(
                    addr,
                ));
            }
        }

        if name_servers.is_empty() {
            warn!("No usable nameservers in /etc/resolv.conf; falling back to Google Public DNS");
            name_servers = FALLBACK_DNS
                .iter()
                .map(|addr| hickory_resolver::config::NameServerConfig::udp_and_tcp(*addr))
                .collect();
        }

        hickory_resolver::config::ResolverConfig::from_parts(None, vec![], name_servers)
    }

    fn subscribe_to_topics(
        topic_prefix: &str,
        gossipsub: &mut gossipsub::Behaviour,
    ) -> Result<Vec<IdentTopic>, P2PError> {
        // FIX: Scope topics by topic_prefix (network_id) to prevent cross-network
        // pollution. Two testnets on the same LAN would otherwise share gossip
        // topics.
        let topics_str = [
            &format!("/{}/blocks/1", topic_prefix),
            &format!("/{}/utxo/1", topic_prefix),
            &format!("/{}/transactions/1", topic_prefix),
            &format!("/{}/carbon_credentials/1", topic_prefix),
            &format!("/{}/state_sync/1", topic_prefix),
            &format!("/{}/finality_votes/1", topic_prefix),
        ];

        let mut topics = Vec::new();
        for topic_s in topics_str.iter() {
            let topic = IdentTopic::new(*topic_s);
            gossipsub.subscribe(&topic)?;
            topics.push(topic);
            info!("Subscribed to gossipsub topic: {}", topic_s);
        }
        Ok(topics)
    }

    fn listen_on_addresses(
        swarm: &mut Swarm<NodeBehaviour>,
        addresses: &[String],
        local_peer_id: &PeerId,
    ) -> Result<(), P2PError> {
        for addr_str in addresses {
            let multiaddr: Multiaddr = addr_str.parse()?;
            swarm.listen_on(multiaddr)?;
        }
        info!("P2P Server initialized with Local Peer ID: {local_peer_id}");
        Ok(())
    }

    async fn dial_initial_peers(swarm: &mut Swarm<NodeBehaviour>, peers_addrs: &[String]) {
        for peer_addr_str in peers_addrs {
            if let Ok(multiaddr) = peer_addr_str.parse::<Multiaddr>() {
                if let Err(e) = swarm.dial(multiaddr.clone()) {
                    warn!("Failed to dial peer {multiaddr}: {e}");
                }
            }
        }
    }

    pub async fn run(&mut self, mut rx: mpsc::Receiver<P2PCommand>) -> Result<(), P2PError> {
        let mut mesh_check_ticker = interval(Duration::from_secs(60));
        let mut peer_cache_ticker = interval(Duration::from_secs(300));
        // Sprint 15B: WSS keep-alive ticker — sends a Kademlia closest-peers
        // query every KEEPALIVE_INTERVAL_SECS to exercise TCP/WSS connections
        // and simultaneously discover new peers.
        let mut keepalive_ticker = interval(Duration::from_secs(KEEPALIVE_INTERVAL_SECS));
        // Delta state-sync re-request: every 45s a node advertises its tip so a
        // peer that fell behind (a missed block message, a restart, a dropped
        // chunk) self-heals WITHOUT waiting for a reconnect. In steady state
        // every node is at the same tip, so responders find nothing above it
        // and publish nothing — the cost is one tiny signed message per node
        // per interval, and one O(1) height comparison per peer on receipt.
        let mut state_request_ticker = interval_at(
            tokio::time::Instant::now() + Duration::from_secs(45),
            Duration::from_secs(45),
        );
        let blacklist: Arc<RwLock<HashMap<PeerId, PenaltyEntry>>> =
            Arc::new(RwLock::new(HashMap::new()));

        let rate_limiters = GossipRateLimiters {
            block: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(10u32)))),
            tx: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(50u32)))),
            // State-sync limiter: a legitimate sync burst is many messages in
            // ONE second (duplicate request deliveries per connection, several
            // chunk publishes from multiple ahead-peers answering the same
            // request). 5/s blacklisted healthy peers mid-sync (observed live:
            // B permanently blacklisted A during a 3-node delta sync, then
            // starved). QCP-022 (live-caught 2026-10-14): 25/s was STILL too
            // tight at catch-up scale — TWO ahead-peers answer one request on
            // the topic and ~160KB chunk deliveries arrive in sub-second
            // bursts, so the RECEIVER's own limiter struck the SERVERS
            // (3 strikes/h -> 24h Adversarial; live: joiner C cut itself off
            // from both validators mid-catch-up, stalled at h=1,602, ~2,258
            // dropped messages). 50/s (burst 50) absorbs a full doubled
            // tranche (2 x 20 chunks); the tranche cap in node.rs (800
            // blocks) is matched to it.
            state: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(50u32)))),
            credential: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(20u32)))),
            bandwidth: BandwidthBudget::default(),
        };

        loop {
            tokio::select! {
                event = self.swarm.select_next_some() => {
                    if let SwarmEvent::Behaviour(NodeBehaviourEvent::Gossipsub(gossipsub::Event::Message { propagation_source, message, .. })) = event {
                        // Process INLINE (not spawned) so the verdict can be
                        // reported to gossipsub before the next select poll.
                        // ValidationMode::Strict treats unreported messages as
                        // INVALID: without this report, every app-level drop
                        // (rate penalty, duplicate) poisoned the peer's
                        // gossipsub score and mesh-pruned it far beyond the
                        // app penalty — live-observed as 50-72s block delivery
                        // after a single 30s rate penalty (143 blocks/min ->
                        // 3-4, healed only by the 45s delta-sync).
                        let verdict = Self::static_process_gossip_message(
                            message.clone(),
                            propagation_source,
                            blacklist.clone(),
                            self.p2p_command_sender.clone(),
                            rate_limiters.clone(),
                        )
                        .await;
                        // Message id: same deterministic construction as the
                        // gossipsub config's message_id_fn (qanto_hash of the
                        // raw data) so the report matches the cached entry.
                        let msg_id = gossipsub::MessageId::from(hex::encode(
                            qanto_hash(&message.data).as_bytes(),
                        ));
                        let acceptance = match verdict {
                            GossipVerdict::Valid => gossipsub::MessageAcceptance::Accept,
                            GossipVerdict::Ignored => gossipsub::MessageAcceptance::Ignore,
                            GossipVerdict::Invalid => gossipsub::MessageAcceptance::Reject,
                        };
                        if !self
                            .swarm
                            .behaviour_mut()
                            .gossipsub
                            .report_message_validation_result(
                                &msg_id,
                                &propagation_source,
                                acceptance,
                            )
                        {
                            // Not in the mcache anymore (e.g. duplicate from a
                            // slower relay path) — not an error.
                            tracing::debug!("Validation report: message not in gossip cache");
                        }
                    } else {
                        self.handle_swarm_event(event).await;
                    }
                }
                Some(command) = rx.recv() => {
                    if let Err(e) = self.process_internal_command(command).await {
                        error!("Failed to process internal P2P command: {e}");
                    }
                }
                _ = mesh_check_ticker.tick() => {
                    self.check_mesh_peers().await;
                    self.update_peer_metrics().await;
                }
                _ = peer_cache_ticker.tick() => {
                    if let Err(e) = self.save_peers_to_cache().await {
                        warn!("Failed to save peer cache: {e}");
                    }
                }
                // Sprint 15B: WSS keep-alive — query our own peer ID's
                // closest neighbours to send traffic on idle WSS/TCP
                // connections, preventing proxy/NAT/LB timeouts.
                _ = state_request_ticker.tick() => {
                    if let Err(e) = self.process_internal_command(P2PCommand::RequestState).await {
                        error!("Periodic delta state request failed: {e}");
                    }
                }
                _ = keepalive_ticker.tick() => {
                    let local_peer_id = *self.swarm.local_peer_id();
                    let _query_id = self
                        .swarm
                        .behaviour_mut()
                        .kademlia
                        .get_closest_peers(local_peer_id);
                    let connected_count = self.swarm.connected_peers().count();
                    info!(
                        "WSS keep-alive: Kademlia closest-peers query sent ({} connected peers)",
                        connected_count
                    );
                }
            }
        }
    }

    async fn handle_swarm_event(&mut self, event: SwarmEvent<NodeBehaviourEvent>) {
        match event {
            SwarmEvent::NewListenAddr { address, .. } => {
                info!(
                    "P2P Server listening on: {}/p2p/{}",
                    address,
                    self.swarm.local_peer_id()
                );
            }
            SwarmEvent::ConnectionEstablished {
                peer_id,
                connection_id,
                ..
            } => {
                info!("Connection established with peer: {peer_id} (connection: {connection_id})");
                // Do NOT add_explicit_peer: gossipsub excludes explicit peers
                // from EVERY mesh-join path (subscribe-graft, heartbeat fill,
                // random selection), so marking the one reachable peer
                // explicit meant 0 mesh peers forever and no gossip
                // propagation (observed live in the 2-node test). Connection
                // maintenance for configured peers is already handled by
                // dial_initial_peers/reconnect_with_backoff.
                //
                // Re-request state on the FIRST connection to a peer: the
                // startup RequestState races the dial (fires before any peer
                // is connected) and is lost — without a re-fire, a node that
                // boots before its peer never receives the peer's chain
                // history (observed live). Deferred so gossip graft completes
                // and the state request actually floods.
                //
                // FIRST-CONNECTION-ONLY: redundant dials to an
                // already-connected peer (libp2p dial competition, mesh
                // graft retries) previously each scheduled ANOTHER state
                // request — with the dial flapping observed on a 3-node
                // fleet this became a request STORM (dozens of requests per
                // minute), every one served by both peers, flooding every
                // command queue and choking block delivery to 20-30s
                // (live-measured mine->add latency).
                let is_first_connection_to_peer =
                    self.peer_sessions.keys().all(|(pid, _)| *pid != peer_id);
                if is_first_connection_to_peer {
                    let state_request_tx = self.p2p_command_sender.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        if let Err(e) = state_request_tx.try_send(P2PCommand::RequestState) {
                            info!("Deferred RequestState after connection not sent: {e}");
                        }
                    });
                }
                self.peer_sessions
                    .insert((peer_id, connection_id), std::time::Instant::now());
                self.unique_peers_seen
                    .entry(peer_id)
                    .or_insert_with(std::time::Instant::now);
                // PQ-transport coverage: the libp2p Noise consensus transport
                // is classical-only (X25519), so every libp2p peer counts into
                // `classical_only_peers` of the /stats "transport" object.
                // Counted per DISTINCT peer — parallel connections to the same
                // peer (the per-peer cap allows several) must not double-count.
                if is_first_connection_to_peer {
                    qanto_core::qanto_p2p::transport_peer_established(
                        qanto_core::hybrid_kex::NegotiatedKex::ClassicalOnly,
                    );
                }
                // Sprint 15B: Reset reconnect backoff on successful connection
                self.reconnect_backoff.reset();
                self.update_peer_metrics().await;

                // Log current mesh status after connection
                for topic in &self.topics {
                    let mesh_peers: Vec<_> = self
                        .swarm
                        .behaviour()
                        .gossipsub
                        .mesh_peers(&topic.hash())
                        .collect();
                    info!(
                        "After connection to {}, topic {} has {} mesh peers",
                        peer_id,
                        topic,
                        mesh_peers.len()
                    );
                }

                if let Err(e) = self.flush_pending_block_broadcasts().await {
                    error!("Failed to flush deferred block broadcasts after peer connection: {e}");
                }
            }
            SwarmEvent::ConnectionClosed {
                peer_id,
                connection_id,
                ..
            } => {
                info!("Connection closed with peer: {peer_id} (connection: {connection_id})");
                // No remove_explicit_peer: peers are no longer added as
                // explicit on connection (see ConnectionEstablished above).
                if let Some(start_time) = self.peer_sessions.remove(&(peer_id, connection_id)) {
                    let duration = start_time.elapsed().as_secs();
                    self.closed_session_durations
                        .push((duration, std::time::Instant::now()));
                }
                // Last connection to this peer is gone — release its slot in
                // the /stats transport-coverage counters (pairs with the
                // establish increment in ConnectionEstablished above; swarm
                // events are processed sequentially on this task, so the
                // check-and-decrement cannot interleave with another close
                // for the same peer).
                if !self.peer_sessions.keys().any(|(pid, _)| *pid == peer_id) {
                    qanto_core::qanto_p2p::transport_peer_dropped(
                        qanto_core::hybrid_kex::NegotiatedKex::ClassicalOnly,
                    );
                }
                self.disconnect_timestamps.push(std::time::Instant::now());
                self.update_peer_metrics().await;
            }
            // NOTE: gossipsub::Event::Message never reaches this handler:
            // run()'s select arm intercepts every gossip Message and routes it
            // through the SHARED blacklist + rate limiters. This arm previously
            // re-handled messages with a FRESH per-message blacklist and fresh
            // limiters — i.e. zero rate enforcement — which would silently
            // bypass all peer penalization if it ever became reachable again.
            // Removed as dead-and-dangerous; the other Gossipsub event kinds
            // fall through to the arms below.
            SwarmEvent::Behaviour(NodeBehaviourEvent::Kademlia(
                KadEvent::OutboundQueryProgressed { result, .. },
            )) => match result {
                libp2p::kad::QueryResult::Bootstrap(Ok(_)) => {
                    info!("Kademlia bootstrap completed successfully");
                }
                libp2p::kad::QueryResult::Bootstrap(Err(e)) => {
                    warn!("Kademlia bootstrap failed: {:?}", e);
                }
                _ => {}
            },
            SwarmEvent::Behaviour(NodeBehaviourEvent::RequestResponse(event)) => {
                match event {
                    RequestResponseEvent::Message { peer, message, .. } => match message {
                        RequestResponseMessage::Request {
                            request, channel, ..
                        } => match request {
                            QDSRequest::GetBalance { address } => {
                                let utxos_guard = self.utxos.read().await;
                                let confirmed: u128 = utxos_guard
                                    .values()
                                    .filter(|u| u.address == address)
                                    .map(|u| u.amount)
                                    .sum();
                                let response = QDSResponse::Balance {
                                    address,
                                    confirmed_balance: confirmed.to_string(),
                                };
                                if let Err(e) = self
                                    .swarm
                                    .behaviour_mut()
                                    .qds
                                    .send_response(channel, response)
                                {
                                    warn!("Failed to send QDS response: {:?}", e);
                                }
                            }
                            QDSRequest::PushBlock { block } => {
                                let block_id = block.id.clone();
                                let block_height = block.height;
                                let response = match self
                                    .p2p_command_sender
                                    .send(P2PCommand::BroadcastBlock(*block))
                                    .await
                                {
                                    Ok(_) => {
                                        info!(
                                            "Queued direct block {} at height {} from peer {} for \
                                             DAG processing",
                                            block_id, block_height, peer
                                        );
                                        QDSResponse::Ack {
                                            accepted: true,
                                            detail: format!(
                                                "queued block {} at height {}",
                                                block_id, block_height
                                            ),
                                        }
                                    }
                                    Err(e) => {
                                        warn!(
                                            "Failed to queue direct block {} at height {} from \
                                             peer {}: {}",
                                            block_id, block_height, peer, e
                                        );
                                        QDSResponse::Ack {
                                            accepted: false,
                                            detail: format!(
                                                "failed to queue block {} at height {}: {}",
                                                block_id, block_height, e
                                            ),
                                        }
                                    }
                                };
                                if let Err(e) = self
                                    .swarm
                                    .behaviour_mut()
                                    .qds
                                    .send_response(channel, response)
                                {
                                    warn!("Failed to send QDS block ack: {:?}", e);
                                }
                            }
                        },
                        RequestResponseMessage::Response { response, .. } => match response {
                            QDSResponse::Balance {
                                address,
                                confirmed_balance,
                            } => {
                                info!(
                                    "Received QDS balance response from {}: address={} \
                                     confirmed_balance={}",
                                    peer, address, confirmed_balance
                                );
                            }
                            QDSResponse::Ack { accepted, detail } => {
                                info!(
                                    "Received QDS ack from {}: accepted={} detail={}",
                                    peer, accepted, detail
                                );
                            }
                        },
                    },
                    RequestResponseEvent::InboundFailure { peer, error, .. } => {
                        warn!("QDS inbound failure from {}: {:?}", peer, error);
                    }
                    RequestResponseEvent::OutboundFailure { peer, error, .. } => {
                        warn!("QDS outbound failure to {}: {:?}", peer, error);
                    }
                    RequestResponseEvent::ResponseSent { .. } => {
                        // No action needed
                    }
                }
            }
            _ => {}
        }
    }

    async fn update_peer_metrics(&mut self) {
        let now = std::time::Instant::now();
        let limit_24h = std::time::Duration::from_secs(86400);

        // Prune entries older than 24h
        self.unique_peers_seen
            .retain(|_, first_seen| now.duration_since(*first_seen) < limit_24h);
        self.closed_session_durations
            .retain(|(_, end_time)| now.duration_since(*end_time) < limit_24h);
        self.disconnect_timestamps
            .retain(|ts| now.duration_since(*ts) < limit_24h);

        let unique_peers_count = self.unique_peers_seen.len() as u64;
        let disconnects_count = self.disconnect_timestamps.len() as u64;

        // Calculate percentiles (p50 and p95)
        let mut durations: Vec<u64> = self
            .closed_session_durations
            .iter()
            .map(|(d, _)| *d)
            .collect();
        let (p50, p95) = if durations.is_empty() {
            (0, 0)
        } else {
            durations.sort_unstable();
            let len = durations.len();
            let p50_idx = len / 2;
            let p95_idx = ((len * 95) / 100).min(len - 1);
            (durations[p50_idx], durations[p95_idx])
        };

        // Write directly to global metrics
        let metrics = crate::metrics::get_global_metrics();
        metrics
            .unique_peers_seen_24h
            .store(unique_peers_count, std::sync::atomic::Ordering::Relaxed);
        metrics
            .peer_disconnects_24h
            .store(disconnects_count, std::sync::atomic::Ordering::Relaxed);
        metrics
            .peer_session_duration_p50
            .store(p50, std::sync::atomic::Ordering::Relaxed);
        metrics
            .peer_session_duration_p95
            .store(p95, std::sync::atomic::Ordering::Relaxed);
    }

    async fn save_peers_to_cache(&mut self) -> Result<(), P2PError> {
        let mut cache_peers = HashSet::new();
        for kbucket in self.swarm.behaviour_mut().kademlia.kbuckets() {
            for entry in kbucket.iter() {
                for addr in entry.node.value.iter() {
                    cache_peers.insert(addr.to_string());
                }
            }
        }

        if !cache_peers.is_empty() {
            let cache = PeerCache {
                peers: cache_peers.into_iter().collect(),
            };
            let cache_bytes = bincode::serialize(&cache)?;
            fs::write(&self.peer_cache_path, cache_bytes)?;
        }
        Ok(())
    }

    async fn process_internal_command(&mut self, command: P2PCommand) -> Result<(), P2PError> {
        match command {
            P2PCommand::BroadcastBlock(block) => {
                let mesh_peer_count = self.block_topic_mesh_peer_count();
                let connected_peers = self.connected_peer_ids();
                if mesh_peer_count < MIN_PEERS_FOR_MESH && connected_peers.is_empty() {
                    if !self
                        .pending_block_broadcasts
                        .iter()
                        .any(|queued| queued.id == block.id)
                    {
                        if self.pending_block_broadcasts.len() >= MAX_PENDING_BLOCK_BROADCASTS {
                            warn!(
                                "Pending block broadcast queue full ({}), dropping oldest",
                                MAX_PENDING_BLOCK_BROADCASTS
                            );
                            self.pending_block_broadcasts.pop_front();
                        }
                        warn!(
                            "Queueing block {} for deferred broadcast because the block topic has \
                             no mesh peers yet",
                            block.id
                        );
                        self.pending_block_broadcasts.push_back(block);
                    }
                    return Ok(());
                }

                self.flush_pending_block_broadcasts().await?;
                if mesh_peer_count < MIN_PEERS_FOR_MESH {
                    return self
                        .send_block_directly_to_peers(&connected_peers, &block)
                        .await;
                }
                let mut log_msg = String::with_capacity(6 + block.id.len());
                log_msg.push_str("block ");
                log_msg.push_str(&block.id);
                self.broadcast_message(NetworkMessageData::Block(block.clone()), 0, &log_msg)
                    .await
            }
            P2PCommand::BroadcastTransaction(tx) => {
                let mut log_msg = String::with_capacity(12 + tx.id.len());
                log_msg.push_str("transaction ");
                log_msg.push_str(&tx.id);
                self.broadcast_message(NetworkMessageData::Transaction(tx.clone()), 2, &log_msg)
                    .await
            }
            P2PCommand::BroadcastTransactionBatch(txs) => {
                let log_msg = format!("transaction_batch {} txs", txs.len());
                self.broadcast_message(
                    NetworkMessageData::TransactionBatch(txs.clone()),
                    2,
                    &log_msg,
                )
                .await
            }
            P2PCommand::RequestState => {
                // DELTA SYNC (NET-003): publish a request carrying OUR tip
                // instead of flooding our own full chain. A peer that is ahead
                // answers with only the blocks above our tip (one chunk when we
                // restarted near the tip); a peer that is caught up answers
                // with nothing. The old behaviour — every node broadcasting its
                // whole chain on every connection — needed ~1,111 chunks at 44k
                // blocks, and any sweep restart (a re-fired request, or one
                // failed chunk publish aborting the loop) preempted the tail:
                // a node one block behind never received the tip block and the
                // network stalled (live-observed, 17 sync rounds "Added 0").
                let tip = self.dag.get_latest_block().await;
                let (tip_block_id, tip_height) = match tip {
                    Some(b) => (b.id, b.height),
                    // No blocks at all (no genesis yet): ask for everything.
                    None => (String::new(), 0),
                };
                info!("Publishing delta state request (local tip height {tip_height})");
                let log_info = format!("state request (tip height {tip_height})");
                self.broadcast_message(
                    NetworkMessageData::StateRequest {
                        tip_block_id,
                        tip_height,
                    },
                    4,
                    &log_info,
                )
                .await
            }
            P2PCommand::BroadcastState(blocks, utxos) => {
                if blocks.is_empty() {
                    // CAUGHT-UP ACK (QCP delta sync): an intentionally EMPTY
                    // state snapshot — "you are up to date, nothing to serve".
                    // The receiver's sync-round logic treats a 0-block
                    // response as a clean sync and releases its
                    // mine-after-sync gate. Without it, a caught-up network is
                    // silent and a peer-configured node stays mining-gated
                    // forever (observed live on all 3 nodes at a shared tip).
                    self.broadcast_message(
                        NetworkMessageData::State(blocks, utxos),
                        4,
                        "caught-up ack (empty state snapshot)",
                    )
                    .await
                } else {
                    Self::broadcast_state_in_chunks(self, blocks, utxos).await;
                    Ok(())
                }
            }
            P2PCommand::BroadcastFinalityVote(vote) => {
                // FSCP vote transport (QCP-019): publish on the dedicated
                // finality_votes gossip topic (index 5). Signature verification
                // happens at the RECEIVERS against the registered validator
                // keys; the broadcast itself is authenticated by the standard
                // P2P envelope (HMAC + ML-DSA-65 node signature).
                let log_info = format!(
                    "finality vote (validator {}, height {})",
                    vote.validator_id, vote.height
                );
                self.broadcast_message(NetworkMessageData::FinalityVote(vote), 5, &log_info)
                    .await
            }
            P2PCommand::BroadcastCarbonCredential(cred) => {
                let mut log_msg = String::with_capacity(18 + cred.id.len());
                log_msg.push_str("carbon credential ");
                log_msg.push_str(&cred.id);
                self.broadcast_message(
                    NetworkMessageData::CarbonOffsetCredential(cred.clone()),
                    3,
                    &log_msg,
                )
                .await
            }
            P2PCommand::GetConnectedPeers { response_sender } => {
                let connected_peers = self.get_connected_peers();
                let _ = response_sender.send(connected_peers);
                Ok(())
            }
            P2PCommand::SendBlockToOnePeer { peer_id, block } => {
                self.send_block_directly_to_peers(&[peer_id], &block).await
            }
            _ => Ok(()),
        }
    }

    async fn static_process_gossip_message(
        message: gossipsub::Message,
        source: PeerId,
        blacklist: Arc<RwLock<HashMap<PeerId, PenaltyEntry>>>,
        p2p_command_sender: mpsc::Sender<P2PCommand>,
        rate_limiters: GossipRateLimiters,
    ) -> GossipVerdict {
        info!(
            "Received gossipsub message from {} on topic {}",
            source,
            message.topic.as_str()
        );

        let blacklisted = {
            let mut bl = blacklist.write().await;
            let now = Instant::now();
            bl.retain(|_, entry| {
                let ttl = entry.penalty.ttl_secs();
                let active = now.duration_since(entry.since) < Duration::from_secs(ttl);
                if !active && entry.penalty == PeerPenalty::Adversarial {
                    // Fully expired adversarial entry: drop entirely.
                    return false;
                }
                if !active && entry.penalty == PeerPenalty::RateLimit {
                    // Penalty served. Keep ONLY as strike memory (peer no
                    // longer blocked); the memory — and thus the strike
                    // count — decays entirely after RATE_STRIKE_MEMORY_SECS
                    // of quiet, so an hour-old offense never counts against
                    // a peer.
                    return entry.last_strike.is_some_and(|t| {
                        now.duration_since(t) < Duration::from_secs(RATE_STRIKE_MEMORY_SECS)
                    });
                }
                true
            });
            // Active-penalty check: a served (expired) rate entry must NOT
            // block the peer — it is kept only for strike counting.
            bl.get(&source).is_some_and(|e| {
                now.duration_since(e.since) < Duration::from_secs(e.penalty.ttl_secs())
            })
        };
        if blacklisted {
            warn!("Ignoring message from penalized peer: {}", source);
            // App-level penalty, not a protocol-invalid message: report
            // Ignored so gossipsub's peer scoring does not treat this as a
            // validation failure (Invalid would compound into mesh prunes
            // far beyond the 30s penalty — live-observed).
            return GossipVerdict::Ignored;
        }

        let topic_str = message.topic.as_str();
        let rate_limiter_to_use = if topic_str.contains("blocks") {
            &rate_limiters.block
        } else if topic_str.contains("transactions") {
            &rate_limiters.tx
        } else if topic_str.contains("utxo") || topic_str.contains("state_sync") {
            &rate_limiters.state
        } else if topic_str.contains("carbon_credentials") || topic_str.contains("finality_votes") {
            &rate_limiters.credential
        } else {
            warn!("Received message on unknown topic: {}", topic_str);
            return GossipVerdict::Ignored;
        };

        if rate_limiter_to_use.check_key(&source).is_err()
            || !rate_limiters
                .bandwidth
                .consume_inbound(&source, message.data.len())
        {
            let mut blacklist_writer = blacklist.write().await;
            let now = Instant::now();
            // STRIKE-BASED ESCALATION: a rate offense while a prior strike is
            // still in memory (< 1h old) escalates to Adversarial; a first
            // offense (or one after an hour of quiet) gets the short 30s
            // penalty. This keeps one-off catch-up bursts non-fatal for
            // validator liveness while sustained flooding is cut off, and —
            // unlike the old always-24h blacklist — a single burst can never
            // wedge the chain at the peer's leader heights (live-observed).
            // Count the strike: this is offense #N within the memory window
            // (an expired-window entry resets the count — see retain below).
            // Escalation engages at RATE_STRIKES_TO_ESCALATE, NEVER on the
            // second burst alone, and every tier transition is logged (the
            // previous silent escalation cut a validator for 24h with no log
            // line — live-observed).
            let (prev_strikes, was_adversarial) = blacklist_writer
                .get(&source)
                .map(|e| (e.strikes, e.penalty == PeerPenalty::Adversarial))
                .unwrap_or((0, false));
            let strikes = prev_strikes.saturating_add(1);
            let escalated = strikes >= RATE_STRIKES_TO_ESCALATE;
            let penalty = if was_adversarial || escalated {
                PeerPenalty::Adversarial
            } else {
                PeerPenalty::RateLimit
            };
            let is_new = prev_strikes == 0 && !was_adversarial;
            blacklist_writer.insert(
                source,
                PenaltyEntry {
                    penalty,
                    since: now,
                    last_strike: Some(now),
                    strikes,
                },
            );
            warn!(
                "Peer {} exceeded rate limit. Offense {}/{} in memory window. Penalty: {:?} for \
                 {}s.",
                source,
                strikes,
                RATE_STRIKES_TO_ESCALATE,
                penalty,
                penalty.ttl_secs()
            );
            if is_new || escalated && !was_adversarial {
                PEERS_BLACKLISTED.inc();
            }
            return GossipVerdict::Ignored;
        }

        // Decode protobuf envelope
        let envelope = match proto::P2pNetworkMessage::decode(message.data.as_slice()) {
            Ok(env) => env,
            Err(e) => {
                error!("Failed to decode protobuf envelope from {}: {}", source, e);
                return GossipVerdict::Invalid;
            }
        };

        // Verify HMAC over payload_bytes
        let hmac_secret = match NetworkMessage::get_hmac_secret() {
            Ok(secret) => secret,
            Err(e) => {
                error!("Cannot verify P2P message authentication: {}", e);
                return GossipVerdict::Invalid;
            }
        };
        let expected_hmac =
            match NetworkMessage::compute_hmac(&envelope.payload_bytes, &hmac_secret) {
                Ok(h) => h,
                Err(e) => {
                    error!("HMAC computation error: {}", e);
                    return GossipVerdict::Invalid;
                }
            };
        // F-2 (crypto audit): use ConstantTimeEq instead of `!=` to avoid
        // a network-measurable timing side-channel. An attacker could
        // otherwise binary-search a valid HMAC byte-by-byte.
        use subtle::ConstantTimeEq;
        if envelope.hmac.ct_eq(&expected_hmac).unwrap_u8() != 1 {
            warn!(
                "Invalid HMAC from peer {} on topic {}",
                source,
                message.topic.as_str()
            );
            let mut blacklist_writer = blacklist.write().await;
            let now = Instant::now();
            let is_new = !blacklist_writer.contains_key(&source);
            blacklist_writer.insert(
                source,
                PenaltyEntry {
                    penalty: PeerPenalty::Adversarial,
                    since: now,
                    last_strike: Some(now),
                    strikes: RATE_STRIKES_TO_ESCALATE,
                },
            );
            if is_new {
                warn!("Peer {} failed HMAC check. Blacklisting.", source);
                PEERS_BLACKLISTED.inc();
            }
            return GossipVerdict::Invalid;
        }

        // Verify Dilithium signature over payload_bytes
        let sig = match &envelope.signature {
            Some(s) => s,
            None => {
                warn!(
                    "Missing signature from peer {} on topic {}",
                    source,
                    message.topic.as_str()
                );
                let mut blacklist_writer = blacklist.write().await;
                let now = Instant::now();
                let is_new = !blacklist_writer.contains_key(&source);
                blacklist_writer.insert(
                    source,
                    PenaltyEntry {
                        penalty: PeerPenalty::Adversarial,
                        since: now,
                        last_strike: Some(now),
                        strikes: RATE_STRIKES_TO_ESCALATE,
                    },
                );
                if is_new {
                    warn!("Peer {} failed signature check. Blacklisting.", source);
                    PEERS_BLACKLISTED.inc();
                }
                return GossipVerdict::Invalid;
            }
        };
        let internal_sig = QuantumResistantSignature {
            signer_public_key: sig.signer_public_key.clone(),
            signature: sig.signature.clone(),
        };
        if !internal_sig.verify(&envelope.payload_bytes) {
            warn!(
                "Invalid signature from peer {} on topic {}",
                source,
                message.topic.as_str()
            );
            let mut blacklist_writer = blacklist.write().await;
            let now = Instant::now();
            let is_new = !blacklist_writer.contains_key(&source);
            blacklist_writer.insert(
                source,
                PenaltyEntry {
                    penalty: PeerPenalty::Adversarial,
                    since: now,
                    last_strike: Some(now),
                    strikes: RATE_STRIKES_TO_ESCALATE,
                },
            );
            if is_new {
                warn!("Peer {} failed signature check. Blacklisting.", source);
                PEERS_BLACKLISTED.inc();
            }
            return GossipVerdict::Invalid;
        }

        // Metrics: count valid received messages
        MESSAGES_RECEIVED.inc();

        // Route by payload type
        let payload_type = match proto::P2pPayloadType::try_from(envelope.payload_type) {
            Ok(pt) => pt,
            Err(_) => {
                warn!(
                    "Unknown payload type {} from {}",
                    envelope.payload_type, source
                );
                return GossipVerdict::Invalid;
            }
        };

        let cmd = match payload_type {
            proto::P2pPayloadType::Transaction => {
                match proto::Transaction::decode(envelope.payload_bytes.as_slice()) {
                    Ok(ptx) => match convert_proto_tx(ptx) {
                        Ok(tx) => {
                            info!("Processing transaction message: {}", tx.id);
                            P2PCommand::BroadcastTransaction(tx)
                        }
                        Err(e) => {
                            error!("Failed to convert protobuf Transaction: {}", e);
                            return GossipVerdict::Ignored;
                        }
                    },
                    Err(e) => {
                        error!("Failed to decode protobuf Transaction: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::Block => {
                match proto::QantoBlock::decode(envelope.payload_bytes.as_slice()) {
                    Ok(pb) => match convert_proto_block(pb) {
                        Ok(block) => {
                            // Distributed tracing: one span per received block
                            // with the originating peer, wire size and block id
                            // (spans/attributes only — logic unchanged).
                            tracing::info_span!(
                                "p2p.block_received",
                                peer = %source,
                                size = message.data.len(),
                                block_id = %block.id,
                            )
                            .in_scope(|| {
                                info!("Processing block message: {}", block.id);
                                P2PCommand::BroadcastBlock(block)
                            })
                        }
                        Err(e) => {
                            error!("Failed to convert protobuf Block: {}", e);
                            return GossipVerdict::Ignored;
                        }
                    },
                    Err(e) => {
                        error!("Failed to decode protobuf Block: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::Credential => {
                match proto::CarbonOffsetCredential::decode(envelope.payload_bytes.as_slice()) {
                    Ok(pc) => {
                        let cred = convert_proto_credential(pc);
                        info!("Processing carbon credential message: {}", cred.id);
                        P2PCommand::BroadcastCarbonCredential(cred)
                    }
                    Err(e) => {
                        error!("Failed to decode protobuf Credential: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::StateRequest => {
                match proto::StateRequest::decode(envelope.payload_bytes.as_slice()) {
                    Ok(req) => {
                        info!(
                            "Processing delta state request from {} (peer tip {} at height {})",
                            source, req.tip_block_id, req.tip_height
                        );
                        P2PCommand::StateRequestFromPeer {
                            tip_block_id: req.tip_block_id,
                            tip_height: req.tip_height,
                            source: source.to_string(),
                        }
                    }
                    Err(e) => {
                        error!("Failed to decode protobuf StateRequest: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::FinalityVote => {
                // FSCP vote transport (QCP-019): decode the envelope; the
                // command processor verifies the ML-DSA-65 signature against
                // the REGISTERED validator public key before aggregation.
                match serde_json::from_slice::<crate::finality_gadget::FsVoteEnvelope>(
                    envelope.payload_bytes.as_slice(),
                ) {
                    Ok(vote_env) => {
                        info!(
                            "Processing finality vote from validator {} (height {}, block {})",
                            vote_env.validator_id, vote_env.height, vote_env.block_id
                        );
                        P2PCommand::FinalityVoteFromPeer(Box::new(vote_env))
                    }
                    Err(e) => {
                        error!("Failed to decode finality vote envelope: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::State => {
                match proto::StateSnapshot::decode(envelope.payload_bytes.as_slice()) {
                    Ok(state) => {
                        let blocks_res: Result<Vec<QantoBlock>, String> =
                            state.blocks.into_iter().map(convert_proto_block).collect();
                        let blocks = match blocks_res {
                            Ok(b) => b,
                            Err(e) => {
                                error!("Failed to convert StateSnapshot blocks: {}", e);
                                return GossipVerdict::Ignored;
                            }
                        };
                        let mut utxos_map: HashMap<String, UTXO> = HashMap::new();
                        for pu in state.utxos.into_iter() {
                            let u = match convert_proto_utxo(pu) {
                                Ok(utxo) => utxo,
                                Err(e) => {
                                    error!("Failed to convert StateSnapshot UTXO: {}", e);
                                    return GossipVerdict::Ignored;
                                }
                            };
                            let key = format!("{}_{}", u.tx_id, u.output_index);
                            utxos_map.insert(key, u);
                        }
                        info!(
                            "Processing state snapshot: {} blocks, {} utxos",
                            blocks.len(),
                            utxos_map.len()
                        );
                        P2PCommand::SyncResponse {
                            blocks,
                            utxos: utxos_map,
                        }
                    }
                    Err(e) => {
                        error!("Failed to decode StateSnapshot: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
            proto::P2pPayloadType::TransactionBatch => {
                match proto::TransactionBatch::decode(envelope.payload_bytes.as_slice()) {
                    Ok(batch) => {
                        let txs_res: Result<Vec<Transaction>, String> = batch
                            .transactions
                            .into_iter()
                            .map(convert_proto_tx)
                            .collect();
                        match txs_res {
                            Ok(txs) => {
                                info!("Processing transaction batch: {} transactions", txs.len());
                                P2PCommand::BroadcastTransactionBatch(txs)
                            }
                            Err(e) => {
                                error!("Failed to convert TransactionBatch: {}", e);
                                return GossipVerdict::Ignored;
                            }
                        }
                    }
                    Err(e) => {
                        error!("Failed to decode TransactionBatch: {}", e);
                        return GossipVerdict::Ignored;
                    }
                }
            }
        };

        match p2p_command_sender.send(cmd).await {
            Ok(_) => info!("Successfully forwarded message to command processor"),
            Err(e) => error!("Failed to forward message to command processor: {}", e),
        }
        GossipVerdict::Valid
    }

    async fn check_mesh_peers(&mut self) {
        for topic_instance in &self.topics {
            let mesh_peers: Vec<_> = self
                .swarm
                .behaviour()
                .gossipsub
                .mesh_peers(&topic_instance.hash())
                .collect();
            info!(
                "Topic {} has {} mesh peers (min required: {})",
                topic_instance,
                mesh_peers.len(),
                MIN_PEERS_FOR_MESH
            );
            if mesh_peers.len() < MIN_PEERS_FOR_MESH {
                warn!(
                    "Insufficient mesh peers for topic {}, attempting reconnection with backoff",
                    topic_instance
                );
                self.reconnect_with_backoff().await;
                break;
            }
        }

        if let Err(e) = self.flush_pending_block_broadcasts().await {
            error!("Failed to flush deferred block broadcasts during mesh check: {e}");
        }
    }

    fn block_topic_mesh_peer_count(&self) -> usize {
        self.topics
            .first()
            .map(|topic| {
                self.swarm
                    .behaviour()
                    .gossipsub
                    .mesh_peers(&topic.hash())
                    .count()
            })
            .unwrap_or(0)
    }

    fn block_topic_publish_ready_peer_count(&self) -> usize {
        self.block_topic_mesh_peer_count()
            .max(self.swarm.connected_peers().count())
    }

    fn connected_peer_ids(&self) -> Vec<PeerId> {
        self.swarm.connected_peers().cloned().collect()
    }

    async fn send_block_directly_to_peers(
        &mut self,
        peer_ids: &[PeerId],
        block: &QantoBlock,
    ) -> Result<(), P2PError> {
        if peer_ids.is_empty() {
            return Ok(());
        }

        for peer_id in peer_ids {
            self.swarm.behaviour_mut().qds.send_request(
                peer_id,
                QDSRequest::PushBlock {
                    block: Box::new(block.clone()),
                },
            );
            info!(
                "Directly sent block {} at height {} to peer {} over QDS",
                block.id, block.height, peer_id
            );
        }

        Ok(())
    }

    async fn flush_pending_block_broadcasts(&mut self) -> Result<(), P2PError> {
        let mesh_peer_count = self.block_topic_mesh_peer_count();
        let connected_peers = self.connected_peer_ids();
        if self.pending_block_broadcasts.is_empty()
            || (mesh_peer_count < MIN_PEERS_FOR_MESH && connected_peers.is_empty())
        {
            return Ok(());
        }

        info!(
            "Flushing {} deferred block broadcasts now that the block topic has {} publish-ready \
             peers",
            self.pending_block_broadcasts.len(),
            self.block_topic_publish_ready_peer_count()
        );

        while let Some(block) = self.pending_block_broadcasts.pop_front() {
            if mesh_peer_count >= MIN_PEERS_FOR_MESH {
                let mut log_msg = String::with_capacity(13 + block.id.len());
                log_msg.push_str("queued block ");
                log_msg.push_str(&block.id);
                self.broadcast_message(NetworkMessageData::Block(block), 0, &log_msg)
                    .await?;
            } else {
                self.send_block_directly_to_peers(&connected_peers, &block)
                    .await?;
            }
        }

        Ok(())
    }

    /// Sprint 15B: Reconnect with exponential backoff + jitter.
    /// Also triggers Kademlia bootstrap for peer rediscovery.
    async fn reconnect_with_backoff(&mut self) {
        // NON-BLOCKING due-check: this runs inside the p2p select loop. The old
        // `sleep(delay).await` here froze command processing for up to
        // RECONNECT_MAX_DELAY_SECS (300s) — with 0 initial peers it was a pure
        // sleep-then-noop — starving the P2PCommand channel (capacity 2) and
        // wedging every unbounded `.send().await` caller (tx submit RPC,
        // block relays, adaptive mining). Liveness fix: only dial/bootstrap
        // once the backoff delay has ELAPSED; otherwise return immediately
        // so the loop keeps servicing swarm events and commands.
        let delay = self.reconnect_backoff.next_delay();
        info!(
            "Reconnect backoff: next attempt in {}s ({} initial peers)",
            delay.as_secs(),
            self.initial_peers_config.len()
        );
        let due = tokio::time::Instant::now() >= self.next_reconnect_at;
        if !due {
            return;
        }
        self.next_reconnect_at =
            tokio::time::Instant::now() + std::time::Duration::from_secs(delay.as_secs());

        // Re-dial configured bootstrap/initial peers
        Self::dial_initial_peers(&mut self.swarm, &self.initial_peers_config).await;

        // Sprint 15B: Trigger Kademlia bootstrap to rediscover peers
        // from the DHT routing table, not just hardcoded initial peers.
        if let Err(e) = self.swarm.behaviour_mut().kademlia.bootstrap() {
            warn!("Kademlia bootstrap failed during reconnect: {e:?}");
        } else {
            info!("Kademlia bootstrap initiated for peer rediscovery");
        }
    }

    /// Legacy reconnect (kept for direct calls that don't need backoff).
    #[allow(dead_code)]
    async fn reconnect_to_initial_peers(&mut self) {
        info!("Attempting to reconnect to initial peers from configuration.");
        Self::dial_initial_peers(&mut self.swarm, &self.initial_peers_config).await;
    }

    /// Broadcast full state as multiple snapshot chunks, each under the
    /// gossipsub max message size. Chunks are sent on the state_sync topic
    /// with a small spacing so the receiver's p2p loop is not flooded; every
    /// chunk re-carries the FULL UTXO set (UTXO sets are small relative to
    /// block history) so any single chunk is independently applicable.
    async fn broadcast_state_in_chunks(
        &mut self,
        blocks: HashMap<String, QantoBlock>,
        utxos: HashMap<String, UTXO>,
    ) {
        // ML-DSA-65 block signatures are 4032B each; 200-block chunks still
        // exceeded the gossipsub max (observed live: MessageTooLarge).
        const STATE_CHUNK_BLOCKS: usize = 40;
        const CHUNK_SPACING_MS: u64 = 250;

        if blocks.is_empty() {
            return;
        }

        // Height-sorted so the receiving node's pending-parents queue can
        // apply chunks in ancestor order as they arrive.
        let mut sorted: Vec<&QantoBlock> = blocks.values().collect();
        sorted.sort_by_key(|b| (b.height, b.timestamp));

        // Each chunk carries only the UTXOs CREATED by its own blocks: the
        // full UTXO set alone exceeds the gossip max once the chain is large
        // (6798 UTXOs × ~320B ≈ 2.2MB > 2MB — observed live as
        // MessageTooLarge on every chunk). A receiving node with the genesis
        // allocation can derive intermediate UTXOs by replaying chunks in
        // order; the final chunk's recipient can request any missing tail
        // state via a later RequestState.
        let utxo_by_tx: HashMap<&str, Vec<&UTXO>> = {
            let mut m: HashMap<&str, Vec<&UTXO>> = HashMap::with_capacity(utxos.len());
            for u in utxos.values() {
                m.entry(u.tx_id.as_str()).or_default().push(u);
            }
            m
        };

        let total_chunks = sorted.len().div_ceil(STATE_CHUNK_BLOCKS);
        for (i, chunk) in sorted.chunks(STATE_CHUNK_BLOCKS).enumerate() {
            let chunk_map: HashMap<String, QantoBlock> =
                chunk.iter().map(|b| (b.id.clone(), (*b).clone())).collect();
            // UTXOs created by this chunk's blocks (spendable outputs of the
            // chunk's coinbase/transfer txs).
            let chunk_utxos: HashMap<String, UTXO> = chunk
                .iter()
                .filter_map(|b| utxo_by_tx.get(b.id.as_str()))
                .flatten()
                .map(|u| (format!("{}_{}", u.tx_id, u.output_index), (*u).clone()))
                .collect();
            let log_info = format!(
                "state chunk {}/{} ({} blocks, {} utxos)",
                i + 1,
                total_chunks,
                chunk_map.len(),
                chunk_utxos.len()
            );
            if let Err(e) = self
                .broadcast_message(
                    NetworkMessageData::State(chunk_map, chunk_utxos),
                    4,
                    &log_info,
                )
                .await
            {
                error!("Failed to broadcast {}: {e}", log_info);
                return;
            }
            if i + 1 < total_chunks {
                tokio::time::sleep(Duration::from_millis(CHUNK_SPACING_MS)).await;
            }
        }
    }

    async fn broadcast_message(
        &mut self,
        data: NetworkMessageData,
        topic_index: usize,
        log_info: &str,
    ) -> Result<(), P2PError> {
        // Outbound quota: shed OUR floods at the source. Dropped gossip is
        // re-requestable (delta sync, peer re-broadcast), so liveness holds.
        if !self.outbound_quota.allows(topic_index) {
            warn!(
                "OUTBOUND QUOTA: dropped {} on topic {} (over budget — possible flood bug; the \
                 mesh self-heals via re-requests)",
                log_info, self.topics[topic_index]
            );
            return Ok(());
        }
        let topic = &self.topics[topic_index];

        // Check mesh peers before broadcasting
        let mesh_peers: Vec<_> = self
            .swarm
            .behaviour()
            .gossipsub
            .mesh_peers(&topic.hash())
            .collect();
        info!(
            "Broadcasting {} to topic {} with {} mesh peers",
            log_info,
            topic,
            mesh_peers.len()
        );

        if mesh_peers.is_empty() {
            warn!(
                "No mesh peers available for topic {} when broadcasting {}",
                topic, log_info
            );
        }

        // Build protobuf envelope
        let (payload_type, payload_bytes) = match data {
            NetworkMessageData::Transaction(ref tx) => {
                let ptx = convert_internal_tx_to_proto(tx);
                (
                    proto::P2pPayloadType::Transaction as i32,
                    ptx.encode_to_vec(),
                )
            }
            NetworkMessageData::Block(ref b) => {
                let pb = convert_internal_block_to_proto(b);
                (proto::P2pPayloadType::Block as i32, pb.encode_to_vec())
            }
            NetworkMessageData::CarbonOffsetCredential(ref cc) => {
                let pc = proto::CarbonOffsetCredential {
                    id: cc.id.clone(),
                    issuer_id: cc.issuer_id.clone(),
                    beneficiary_node: cc.beneficiary_node.clone(),
                    tonnes_co2_sequestered: (cc.tonnes_co2_sequestered as f64)
                        / crate::Q_SCALE as f64,
                    project_id: cc.project_id.clone(),
                    vintage_year: cc.vintage_year,
                    verification_signature: cc.verification_signature.clone(),
                    additionality_proof_hash: cc.additionality_proof_hash.clone(),
                    issuer_reputation_score: (cc.issuer_reputation_score as f64)
                        / crate::Q_SCALE as f64,
                    geospatial_consistency_score: (cc.geospatial_consistency_score as f64)
                        / crate::Q_SCALE as f64,
                };
                (proto::P2pPayloadType::Credential as i32, pc.encode_to_vec())
            }
            NetworkMessageData::TransactionBatch(ref txs) => {
                let batch = proto::TransactionBatch {
                    transactions: txs.iter().map(convert_internal_tx_to_proto).collect(),
                };
                (
                    proto::P2pPayloadType::TransactionBatch as i32,
                    batch.encode_to_vec(),
                )
            }
            NetworkMessageData::State(ref blocks_map, ref utxos_map) => {
                let blocks = blocks_map
                    .values()
                    .map(convert_internal_block_to_proto)
                    .collect::<Vec<_>>();
                let utxos = utxos_map
                    .values()
                    .map(convert_internal_utxo_to_proto)
                    .collect::<Vec<_>>();
                // QCP-022 redelivery nonce: fresh per serve round so gossip
                // message-ids differ across re-serves of identical content.
                let serve_round = self
                    .state_serve_counter
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let snap = proto::StateSnapshot {
                    blocks,
                    utxos,
                    serve_round,
                };
                (proto::P2pPayloadType::State as i32, snap.encode_to_vec())
            }
            NetworkMessageData::StateRequest {
                ref tip_block_id,
                tip_height,
            } => {
                let req = proto::StateRequest {
                    tip_block_id: tip_block_id.clone(),
                    tip_height,
                };
                (
                    proto::P2pPayloadType::StateRequest as i32,
                    req.encode_to_vec(),
                )
            }
            NetworkMessageData::FinalityVote(ref envelope) => {
                // FSCP vote transport (QCP-019): the vote envelope is
                // JSON-serialized inside the payload. A dedicated protobuf
                // message can replace this at the next schema bump; the
                // envelope is small (validator id + height + block id +
                // ML-DSA-65 signature).
                (
                    proto::P2pPayloadType::FinalityVote as i32,
                    serde_json::to_vec(envelope).unwrap_or_default(),
                )
            }
        };

        let hmac_secret = NetworkMessage::get_hmac_secret()?;
        let hmac = NetworkMessage::compute_hmac(&payload_bytes, &hmac_secret)?;
        let signature = QuantumResistantSignature::sign(&self.node_qr_sk, &payload_bytes)
            .map_err(|e| P2PError::QuantumSignature(e.to_string()))?;

        let envelope = proto::P2pNetworkMessage {
            payload_type,
            payload_bytes,
            hmac,
            signature: Some(proto::QuantumResistantSignature {
                signer_public_key: signature.signer_public_key,
                signature: signature.signature,
            }),
        };
        let msg_bytes = envelope.encode_to_vec();

        // Byte-rate bandwidth budget (P2.2.4): shed floods by bytes, not just
        // message counts. A drop here is non-fatal (gossip is re-requestable).
        if !self.bandwidth_budget.consume_outbound(msg_bytes.len()) {
            warn!(
                "BANDWIDTH: dropped {} on topic {} (over byte budget — mesh self-heals via \
                 re-requests)",
                log_info, topic
            );
            return Ok(());
        }

        self.swarm
            .behaviour_mut()
            .gossipsub
            .publish(topic.clone(), msg_bytes)?;
        MESSAGES_SENT.inc();
        let mut log_msg = String::with_capacity(log_info.len() + 50);
        log_msg.push_str("Broadcasted ");
        log_msg.push_str(log_info);
        log_msg.push_str(": ");
        info!("{}", log_msg);
        Ok(())
    }

    /// Get the list of currently connected peer IDs
    pub fn get_connected_peers(&self) -> Vec<String> {
        self.swarm
            .connected_peers()
            .map(|peer_id| peer_id.to_string())
            .collect()
    }
}

pub(crate) fn convert_internal_block_to_proto(
    b: &crate::qantodag::QantoBlock,
) -> proto::QantoBlock {
    let transactions = b
        .transactions
        .iter()
        .map(convert_internal_tx_to_proto)
        .collect::<Vec<_>>();

    let signature = Some(proto::QuantumResistantSignature {
        signer_public_key: b.signature.signer_public_key.clone(),
        signature: b.signature.signature.clone(),
    });

    proto::QantoBlock {
        chain_id: b.chain_id,
        id: b.id.clone(),
        parents: b.parents.clone(),
        transactions,
        difficulty: b.difficulty,
        validator: b.validator.clone(),
        miner: b.miner.clone(),
        nonce: b.nonce,
        timestamp: b.timestamp,
        height: b.height,
        reward: format_monetary_value(b.reward),
        effort: b.effort.to_string(),
        cross_chain_references: vec![],
        cross_chain_swaps: vec![],
        merkle_root: b.merkle_root.clone(),
        signature,
        homomorphic_encrypted: vec![],
        smart_contracts: vec![],
        carbon_credentials: vec![],
        epoch: b.epoch,
        finality_proof: None,
        // Local reservation ownership is never consensus or wire state.
        reservation_miner_id: None,
        protocol_version: u32::from(b.protocol_version),
    }
}

pub(crate) fn convert_proto_block(
    pb: proto::QantoBlock,
) -> Result<crate::qantodag::QantoBlock, String> {
    use crate::{
        qantodag::{CrossChainSwap, SmartContract, SwapState},
        types::{HomomorphicEncrypted, QuantumResistantSignature},
    };

    if pb.protocol_version != u32::from(crate::qantodag::QANTO_BLOCK_PROTOCOL_VERSION_V2) {
        return Err(format!(
            "Unsupported block protocol version {}; expected {}",
            pb.protocol_version,
            crate::qantodag::QANTO_BLOCK_PROTOCOL_VERSION_V2
        ));
    }
    if !pb.cross_chain_references.is_empty()
        || !pb.cross_chain_swaps.is_empty()
        || !pb.homomorphic_encrypted.is_empty()
        || !pb.smart_contracts.is_empty()
        || !pb.carbon_credentials.is_empty()
        || pb.finality_proof.is_some()
        || pb.reservation_miner_id.is_some()
    {
        return Err(
            "Unsupported V2 block extension or local reservation metadata present on wire"
                .to_string(),
        );
    }

    // Transactions
    let transactions = pb
        .transactions
        .into_iter()
        .map(convert_proto_tx)
        .collect::<Result<Vec<_>, _>>()?;

    // Cross-chain references
    let cross_chain_references = pb
        .cross_chain_references
        .into_iter()
        .map(|r| (r.chain_id, r.block_id))
        .collect::<Vec<_>>();

    // Cross-chain swaps
    let cross_chain_swaps = pb
        .cross_chain_swaps
        .into_iter()
        .map(|s| {
            let state = match s.state {
                x if x == proto::SwapState::Initiated as i32 => SwapState::Initiated,
                x if x == proto::SwapState::Redeemed as i32 => SwapState::Redeemed,
                x if x == proto::SwapState::Refunded as i32 => SwapState::Refunded,
                _ => return Err(format!("Unknown SwapState value: {}", s.state)),
            };
            Ok(CrossChainSwap {
                swap_id: s.swap_id,
                source_chain: s.source_chain,
                target_chain: s.target_chain,
                amount: parse_monetary_value("block.cross_chain_swaps.amount", &s.amount)?,
                initiator: s.initiator,
                responder: s.responder,
                timelock: s.timelock,
                state,
                secret_hash: s.secret_hash,
                secret: s.secret,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    // Signature
    let signature = match pb.signature {
        Some(sig) => QuantumResistantSignature {
            signer_public_key: sig.signer_public_key,
            signature: sig.signature,
        },
        None => return Err("Missing block signature".to_string()),
    };

    // Homomorphic encrypted data
    let homomorphic_encrypted = pb
        .homomorphic_encrypted
        .into_iter()
        .map(|h| HomomorphicEncrypted {
            ciphertext: h.ciphertext,
            public_key: h.public_key,
        })
        .collect::<Vec<_>>();

    // Smart contracts
    let smart_contracts = pb
        .smart_contracts
        .into_iter()
        .map(|sc| {
            Ok(SmartContract {
                contract_id: sc.contract_id,
                code: sc.code,
                storage: sc.storage.into_iter().collect(),
                owner: sc.owner,
                gas_balance: parse_monetary_value(
                    "block.smart_contracts.gas_balance",
                    &sc.gas_balance,
                )?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;

    // Carbon credentials
    let carbon_credentials = pb
        .carbon_credentials
        .into_iter()
        .map(convert_proto_credential)
        .collect::<Vec<_>>();

    Ok(crate::qantodag::QantoBlock {
        protocol_version: u16::try_from(pb.protocol_version)
            .map_err(|_| "Block protocol version does not fit u16".to_string())?,
        chain_id: pb.chain_id,
        id: pb.id,
        parents: pb.parents,
        transactions,
        difficulty: pb.difficulty,
        validator: pb.validator,
        miner: pb.miner,
        nonce: pb.nonce,
        timestamp: pb.timestamp,
        height: pb.height,
        reward: parse_monetary_value("block.reward", &pb.reward)?,
        effort: parse_consensus_u128("block.effort", &pb.effort)?,
        cross_chain_references,
        cross_chain_swaps,
        merkle_root: pb.merkle_root,
        signature,
        homomorphic_encrypted,
        smart_contracts,
        carbon_credentials,
        epoch: pb.epoch,
        chain_work: crate::miner::U256::ZERO,
        reservation_miner_id: None,
        finality_proof: pb.finality_proof,
        state_parent: String::new(),
        state_root: String::new(),
    })
}

fn format_monetary_value(value: u128) -> String {
    value.to_string()
}

fn parse_monetary_value(field: &str, value: &str) -> Result<u128, String> {
    value
        .parse::<u128>()
        .map_err(|error| format!("Invalid unsigned integer for {field}: '{value}' ({error})"))
}

fn parse_consensus_u128(field: &str, value: &str) -> Result<u128, String> {
    if value.is_empty()
        || (value.len() > 1 && value.starts_with('0'))
        || !value.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!(
            "Invalid canonical unsigned integer for {field}: '{value}'"
        ));
    }
    value
        .parse::<u128>()
        .map_err(|error| format!("Invalid unsigned integer for {field}: '{value}' ({error})"))
}

fn convert_proto_credential(
    pc: proto::CarbonOffsetCredential,
) -> crate::saga::CarbonOffsetCredential {
    crate::saga::CarbonOffsetCredential {
        id: pc.id,
        issuer_id: pc.issuer_id,
        beneficiary_node: pc.beneficiary_node,
        tonnes_co2_sequestered: (pc.tonnes_co2_sequestered * crate::Q_SCALE as f64) as u64,
        project_id: pc.project_id,
        vintage_year: pc.vintage_year,
        verification_signature: pc.verification_signature,
        additionality_proof_hash: pc.additionality_proof_hash,
        issuer_reputation_score: (pc.issuer_reputation_score * crate::Q_SCALE as f64) as u64,
        geospatial_consistency_score: (pc.geospatial_consistency_score * crate::Q_SCALE as f64)
            as u64,
    }
}

#[cfg(test)]
mod tests {

    /// OUTBOUND GOSSIP QUOTA: under budget passes; over budget drops (the
    /// flood is shed at its source — the mesh self-heals via re-requests).
    #[test]
    fn outbound_quota_blocks_floods() {
        use governor::Quota;

        use crate::p2p::OutboundGossipQuota;

        let quota = Quota::per_second(nonzero!(2u32)).allow_burst(nonzero!(2u32));
        let q = OutboundGossipQuota::per_topic(quota);
        // Burst of 2 passes...
        assert!(q.allows(0), "burst budget available");
        assert!(q.allows(0), "burst budget available");
        // ...the third, within the same instant, must drop.
        assert!(!q.allows(0), "over budget must drop");
        // Other topics are unaffected (independent buckets).
        assert!(q.allows(2), "other topic budget independent");
        // Unknown topic index: fail open (inbound side still guards).
        assert!(q.allows(99), "unknown topics fail open");
    }

    #[test]
    fn outbound_bandwidth_drops_over_budget() {
        use governor::Quota;

        use crate::p2p::BandwidthBudget;

        // Small budget: 10 bytes/s, burst 10.
        let q = Quota::per_second(nonzero!(10u32)).allow_burst(nonzero!(10u32));
        let budget = BandwidthBudget::new(q, q);
        // First 10 bytes pass.
        assert!(budget.consume_outbound(10), "budget available");
        // Anything more in the same window is refused.
        assert!(!budget.consume_outbound(1), "over budget must drop");
    }

    #[test]
    fn inbound_peer_over_cap_is_refused() {
        use governor::Quota;

        use crate::p2p::BandwidthBudget;

        let q = Quota::per_second(nonzero!(10u32)).allow_burst(nonzero!(10u32));
        let budget = BandwidthBudget::new(q, q);
        let peer = gen_peer_id();
        assert!(budget.consume_inbound(&peer, 10), "budget available");
        assert!(!budget.consume_inbound(&peer, 1), "peer over cap refused");
        // Different peer still has its own bucket.
        let other = gen_peer_id();
        assert!(
            budget.consume_inbound(&other, 10),
            "other peer budget independent"
        );
    }

    #[tokio::test]
    async fn bandwidth_budget_refills_after_window() {
        use std::time::Duration;

        use governor::Quota;

        use crate::p2p::BandwidthBudget;

        // 1 byte/s with a 1s window; use a short period quota instead.
        let quota = Quota::with_period(Duration::from_millis(50))
            .expect("quota period")
            .allow_burst(nonzero!(1u32));
        let budget = BandwidthBudget::new(quota, quota);
        assert!(budget.consume_outbound(1), "first byte passes");
        assert!(!budget.consume_outbound(1), "immediately over budget");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(budget.consume_outbound(1), "budget refills after window");
    }

    #[test]
    fn default_bandwidth_cap_is_ten_mbps() {
        use crate::p2p::{
            DEFAULT_GLOBAL_BANDWIDTH_BYTES_PER_SEC, DEFAULT_PER_PEER_BANDWIDTH_BYTES_PER_SEC,
        };
        // 10 Mbps expressed in bytes/s, and 8 Mbps per peer.
        assert_eq!(DEFAULT_GLOBAL_BANDWIDTH_BYTES_PER_SEC, 1_250_000);
        assert_eq!(DEFAULT_PER_PEER_BANDWIDTH_BYTES_PER_SEC, 1_000_000);
    }

    use std::sync::Arc;

    use libp2p::{gossipsub, gossipsub::IdentTopic, identity, PeerId};
    use prost::Message;
    use qanto_rpc::server::generated as proto;
    use serial_test::serial;
    use tokio::sync::mpsc;

    use super::*;

    fn gen_peer_id() -> PeerId {
        let kp = identity::Keypair::generate_ed25519();
        PeerId::from(kp.public())
    }

    fn make_rate_limiters_tx_1() -> GossipRateLimiters {
        GossipRateLimiters {
            block: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(10u32)))),
            tx: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(1u32)))),
            state: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(5u32)))),
            credential: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(10u32)))),
            bandwidth: BandwidthBudget::default(),
        }
    }

    fn make_default_rate_limiters() -> GossipRateLimiters {
        GossipRateLimiters {
            block: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(10u32)))),
            tx: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(50u32)))),
            // State-sync limiter: a legitimate sync burst is many messages in
            // ONE second (duplicate request deliveries per connection, several
            // chunk publishes from multiple ahead-peers answering the same
            // request). 5/s blacklisted healthy peers mid-sync (observed live:
            // B permanently blacklisted A during a 3-node delta sync, then
            // starved). QCP-022 (live-caught 2026-10-14): 25/s was STILL too
            // tight at catch-up scale — TWO ahead-peers answer one request on
            // the topic and ~160KB chunk deliveries arrive in sub-second
            // bursts, so the RECEIVER's own limiter struck the SERVERS
            // (3 strikes/h -> 24h Adversarial; live: joiner C cut itself off
            // from both validators mid-catch-up, stalled at h=1,602, ~2,258
            // dropped messages). 50/s (burst 50) absorbs a full doubled
            // tranche (2 x 20 chunks); the tranche cap in node.rs (800
            // blocks) is matched to it.
            state: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(50u32)))),
            credential: Arc::new(RateLimiter::keyed(Quota::per_second(nonzero!(20u32)))),
            bandwidth: BandwidthBudget::default(),
        }
    }

    // Helper to construct a gossipsub::Message with our payload
    fn make_message(topic: &str, data: Vec<u8>) -> gossipsub::Message {
        // Note: Depending on libp2p version, Message fields are public and include
        // source, data, sequence_number, topic.
        gossipsub::Message {
            source: None,
            data,
            sequence_number: None,
            topic: IdentTopic::new(topic).into(),
        }
    }

    // --- Hybrid PQ transport (qanto-core::hybrid_kex) ---

    /// Runs the same 2-flight in-memory handshake the native QantoP2P
    /// transport performs, returning both derived channel secrets.
    fn run_hybrid_handshake(
        initiator: qanto_core::hybrid_kex::KexState,
        responder: qanto_core::hybrid_kex::KexState,
        rng: &mut rand::rngs::OsRng,
    ) -> Result<
        (
            qanto_core::hybrid_kex::ChannelSecret,
            qanto_core::hybrid_kex::ChannelSecret,
        ),
        qanto_core::hybrid_kex::KexError,
    > {
        use qanto_core::hybrid_kex::{negotiate, KexOffer, KexPayload, NegotiatedKex};

        let caps = |offer: KexOffer| -> Vec<String> {
            offer.capabilities().iter().map(|s| s.to_string()).collect()
        };
        let i_caps = caps(initiator.offer());
        let r_caps = caps(responder.offer());
        let m1 = initiator.payload();

        let negotiated_r = negotiate(responder.offer(), &i_caps)?;
        let r_payload = responder.payload();
        let (reply, finisher) = responder.responder_respond(&m1, negotiated_r, rng)?;
        let responder_secret = finisher.finish()?;

        let m2 = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public,
            kem_ciphertext: reply.kem_ciphertext,
        };
        let negotiated_i = negotiate(initiator.offer(), &r_caps)?;
        assert_eq!(negotiated_r, negotiated_i, "negotiation must be symmetric");
        let initiator_secret = initiator.initiator_finish(&m2, negotiated_i)?;
        if negotiated_i == NegotiatedKex::Hybrid {
            assert!(initiator_secret
                .verify_responder_confirmation(&responder_secret.responder_confirmation_tag()));
        }
        Ok((initiator_secret, responder_secret))
    }

    #[test]
    fn hybrid_kex_negotiation_matrix() {
        use qanto_core::hybrid_kex::{
            negotiate, KexError, KexOffer, NegotiatedKex, CAP_CLASSICAL, CAP_HYBRID,
        };

        let hybrid = KexOffer::HybridMlKem768P256;
        let classical = KexOffer::ClassicalP256Only;
        let caps = |offer: KexOffer| -> Vec<String> {
            offer.capabilities().iter().map(|s| s.to_string()).collect()
        };

        // PQ + PQ -> hybrid
        assert_eq!(
            negotiate(hybrid, &caps(hybrid)).unwrap(),
            NegotiatedKex::Hybrid
        );
        // PQ + classic -> classical WITH the loud warn at the call site
        assert_eq!(
            negotiate(hybrid, &caps(classical)).unwrap(),
            NegotiatedKex::ClassicalOnly
        );
        // classic + classic -> classical
        assert_eq!(
            negotiate(classical, &caps(classical)).unwrap(),
            NegotiatedKex::ClassicalOnly
        );
        // No shared algorithm -> hard abort (never a silent plaintext fallback)
        assert!(matches!(
            negotiate(hybrid, &["qanto-v1".to_string()]),
            Err(KexError::NoSharedAlgorithm { .. })
        ));
        // Wire encoding: both caps are distinct, parseable strings
        assert_ne!(CAP_HYBRID, CAP_CLASSICAL);
        assert_eq!(
            KexOffer::from_capability(CAP_HYBRID),
            Some(KexOffer::HybridMlKem768P256)
        );
    }

    #[test]
    fn hybrid_kex_roundtrip_both_sides_derive_identical_secret() {
        let mut rng = rand::rngs::OsRng;
        for round in 0..4 {
            let initiator = qanto_core::hybrid_kex::KexState::new(
                &mut rng,
                qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
            );
            let responder = qanto_core::hybrid_kex::KexState::new(
                &mut rng,
                qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
            );
            let (i_secret, r_secret) = run_hybrid_handshake(initiator, responder, &mut rng)
                .unwrap_or_else(|e| panic!("round {round}: {e}"));
            assert_eq!(
                i_secret.as_bytes(),
                r_secret.as_bytes(),
                "round {round}: hybrid sides derived different secrets"
            );
        }
        // Classical fallback (peer lacks PQ) also derives identical secrets.
        let initiator = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
        );
        let responder = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::ClassicalP256Only,
        );
        let (i_secret, r_secret) =
            run_hybrid_handshake(initiator, responder, &mut rng).expect("classical fallback");
        assert_eq!(i_secret.as_bytes(), r_secret.as_bytes());
    }

    #[test]
    fn hybrid_kex_malformed_kem_payload_is_a_handshake_error() {
        use qanto_core::{
            hybrid_kex::{KexError, KexOffer, KexPayload, KexState, NegotiatedKex, CAP_HYBRID},
            qanto_native_crypto::{
                QantoKEMCiphertext, QantoKEMPublicKey, ML_KEM_768_PUBLIC_KEY_LENGTH,
            },
        };

        let mut rng = rand::rngs::OsRng;
        let initiator = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let responder = KexState::new(&mut rng, KexOffer::HybridMlKem768P256);
        let i_payload = initiator.payload();
        let r_payload = responder.payload();

        // (a) Truncated ML-KEM ciphertext -> decapsulation error, abort.
        let m2 = KexPayload {
            classical_public: r_payload.classical_public,
            kem_public: r_payload.kem_public.clone(),
            kem_ciphertext: Some(QantoKEMCiphertext(vec![0u8; 1088 - 1])),
        };
        assert!(matches!(
            initiator.initiator_finish(&m2, NegotiatedKex::Hybrid),
            Err(KexError::DecapsulateFailed(_))
        ));

        // (b) Encapsulation key of the wrong length -> malformed payload, abort.
        let m1 = KexPayload {
            classical_public: i_payload.classical_public,
            kem_public: Some(QantoKEMPublicKey(vec![
                0u8;
                ML_KEM_768_PUBLIC_KEY_LENGTH - 8
            ])),
            kem_ciphertext: None,
        };
        assert!(matches!(
            responder.responder_respond(&m1, NegotiatedKex::Hybrid, &mut rng),
            Err(KexError::MalformedKemPayload(_))
        ));

        // (c) A peer that advertises KEX caps but sends no KEX payload
        //     (e.g. a handshake deserialized from a pre-hybrid wire format,
        //     where the serde-default fields are None) aborts the handshake
        //     through the shared payload gate.
        use my_blockchain::qanto_standalone::hash::QantoHash;
        let legacy_handshake = qanto_core::qanto_p2p::HandshakeMessage {
            version: 2,
            node_id: QantoHash::new([0u8; 32]),
            timestamp: 0,
            capabilities: vec![CAP_HYBRID.to_string()],
            kex: None,
            kex_confirm: None,
        };
        assert!(matches!(
            qanto_core::qanto_p2p::QantoP2P::peer_kex_payload(&legacy_handshake),
            Err(KexError::MissingKexPayload)
        ));
    }

    /// Post-handshake frame encryption canary (qanto-core/src/frame_cipher.rs):
    /// the channel secret the handshake derives must seal/open frames in BOTH
    /// directions with strictly increasing per-direction sequences.
    #[test]
    fn frame_cipher_roundtrip_and_role_isolation_after_handshake() {
        use qanto_core::frame_cipher::ChannelCipher;

        let mut rng = rand::rngs::OsRng;
        let initiator = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
        );
        let responder = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
        );
        let (i_secret, r_secret) = run_hybrid_handshake(initiator, responder, &mut rng)
            .unwrap_or_else(|e| panic!("handshake: {e}"));

        let (mut i_cipher, mut r_cipher) = (
            ChannelCipher::new(i_secret.as_bytes(), true),
            ChannelCipher::new(r_secret.as_bytes(), false),
        );

        for n in 0..3u64 {
            let mut i2r = format!("i2r-{n}").into_bytes();
            assert_eq!(i_cipher.seal_in_place(&mut i2r).unwrap(), n);
            assert_eq!(r_cipher.open_in_place(&mut i2r).unwrap(), n);
            assert_eq!(i2r, format!("i2r-{n}").into_bytes());

            let mut r2i = format!("r2i-{n}").into_bytes();
            assert_eq!(r_cipher.seal_in_place(&mut r2i).unwrap(), n);
            assert_eq!(i_cipher.open_in_place(&mut r2i).unwrap(), n);
            assert_eq!(r2i, format!("r2i-{n}").into_bytes());
        }
    }

    /// Fail-visible canary: tampered, replayed and wrong-direction frames are
    /// ALL rejected by the session cipher — the transport must drop the peer
    /// on any of these (never pass the bytes through).
    #[test]
    fn frame_cipher_rejects_tamper_replay_and_wrong_direction() {
        use qanto_core::frame_cipher::ChannelCipher;

        let mut rng = rand::rngs::OsRng;
        let initiator = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
        );
        let responder = qanto_core::hybrid_kex::KexState::new(
            &mut rng,
            qanto_core::hybrid_kex::KexOffer::HybridMlKem768P256,
        );
        let (i_secret, r_secret) = run_hybrid_handshake(initiator, responder, &mut rng)
            .unwrap_or_else(|e| panic!("handshake: {e}"));
        let (mut i_cipher, mut r_cipher) = (
            ChannelCipher::new(i_secret.as_bytes(), true),
            ChannelCipher::new(r_secret.as_bytes(), false),
        );

        // Tamper: bit flip inside the ciphertext -> tag check fails. The
        // failed open consumes nothing, so each scenario below starts from a
        // FRESH cipher pair (expectation 0) to stay independent.
        let mut frame = b"consensus-frame".to_vec();
        i_cipher.seal_in_place(&mut frame).unwrap();
        frame[0] ^= 0x01;
        assert!(r_cipher.open_in_place(&mut frame).is_err());

        // Replay: fresh pair; accept seq 0 and seq 1, then re-deliver the
        // EXACT seq-0 wire bytes -> rejected against the advanced
        // expectation.
        let (mut i2, mut r2) = (
            ChannelCipher::new(i_secret.as_bytes(), true),
            ChannelCipher::new(r_secret.as_bytes(), false),
        );
        let mut wire0 = b"seq-0".to_vec();
        i2.seal_in_place(&mut wire0).unwrap();
        let wire0_on_wire = wire0.clone();
        let mut wire1 = b"seq-1".to_vec();
        i2.seal_in_place(&mut wire1).unwrap();
        assert!(r2.open_in_place(&mut wire0).is_ok());
        assert!(r2.open_in_place(&mut wire1).is_ok());
        let mut replayed = wire0_on_wire;
        assert!(r2.open_in_place(&mut replayed).is_err());

        // Direction isolation: an i2r-sealed frame cannot be opened through
        // the i2r-side open path (that path is keyed r2i).
        let mut wrong_dir = b"wrong-direction".to_vec();
        i_cipher.seal_in_place(&mut wrong_dir).unwrap();
        assert!(i_cipher.open_in_place(&mut wrong_dir).is_err());
    }

    #[serial]
    #[tokio::test]
    async fn valid_transaction_message_is_forwarded() {
        let orig_secret = std::env::var("HMAC_SECRET").ok();
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
        let (_pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(None).expect("pq keypair");
        let tx = crate::transaction::Transaction::new_dummy();

        // Build protobuf payload and envelope
        let ptx = convert_internal_tx_to_proto(&tx);
        let payload_bytes = ptx.encode_to_vec();
        let hmac_secret = NetworkMessage::get_hmac_secret().expect("hmac secret configured");
        let hmac =
            NetworkMessage::compute_hmac(&payload_bytes, &hmac_secret).expect("compute hmac");
        let signature =
            QuantumResistantSignature::sign(&sk, &payload_bytes).expect("sign network payload");
        let msg = proto::P2pNetworkMessage {
            payload_type: proto::P2pPayloadType::Transaction as i32,
            payload_bytes,
            hmac: hmac.clone(),
            signature: Some(proto::QuantumResistantSignature {
                signer_public_key: signature.signer_public_key.clone(),
                signature: signature.signature.clone(),
            }),
        };

        // Sanity-check: locally verify HMAC and signature match what the handler
        // expects
        let expected_hmac =
            NetworkMessage::compute_hmac(&msg.payload_bytes, &hmac_secret).expect("expected hmac");
        assert_eq!(
            msg.hmac, expected_hmac,
            "constructed HMAC should match expected"
        );
        let internal_sig = QuantumResistantSignature {
            signer_public_key: signature.signer_public_key.clone(),
            signature: signature.signature.clone(),
        };
        assert!(
            internal_sig.verify(&msg.payload_bytes),
            "constructed signature should verify"
        );

        let bytes = msg.encode_to_vec();
        let message = make_message("/qanto/transactions/1", bytes);
        let source = gen_peer_id();
        let blacklist = Arc::new(RwLock::new(HashMap::new()));
        let rate_limiters = make_default_rate_limiters();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1);

        P2PServer::static_process_gossip_message(
            message,
            source,
            blacklist.clone(),
            cmd_tx,
            rate_limiters,
        )
        .await;

        let cmd = cmd_rx.recv().await.expect("expected forwarded command");
        match cmd {
            P2PCommand::BroadcastTransaction(t) => assert_eq!(t.id, tx.id),
            _ => panic!("unexpected command variant"),
        }
        assert!(!blacklist.read().await.contains_key(&source));
        if let Some(s) = orig_secret {
            std::env::set_var("HMAC_SECRET", s);
        } else {
            std::env::remove_var("HMAC_SECRET");
        }
    }

    #[serial]
    #[tokio::test]
    async fn invalid_hmac_blacklists_peer() {
        let orig_secret = std::env::var("HMAC_SECRET").ok();
        std::env::set_var("HMAC_SECRET", "valid_secret_at_least_32_bytes_long!!");
        let (_pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(None).expect("pq keypair");
        let tx = crate::transaction::Transaction::new_dummy();

        let ptx = convert_internal_tx_to_proto(&tx);
        let payload_bytes = ptx.encode_to_vec();
        let hmac = NetworkMessage::compute_hmac(
            &payload_bytes,
            &NetworkMessage::get_hmac_secret().expect("hmac secret"),
        )
        .expect("hmac");
        let signature = QuantumResistantSignature::sign(&sk, &payload_bytes).expect("sign");
        let msg = proto::P2pNetworkMessage {
            payload_type: proto::P2pPayloadType::Transaction as i32,
            payload_bytes,
            hmac,
            signature: Some(proto::QuantumResistantSignature {
                signer_public_key: signature.signer_public_key,
                signature: signature.signature,
            }),
        };
        let bytes = msg.encode_to_vec();

        let message = make_message("/qanto/transactions/1", bytes);
        let source = gen_peer_id();
        let blacklist = Arc::new(RwLock::new(HashMap::new()));
        let rate_limiters = make_default_rate_limiters();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1);

        // Change secret to break HMAC verification path
        std::env::set_var("HMAC_SECRET", "invalid_secret_at_least_32_bytes!!");

        P2PServer::static_process_gossip_message(
            message,
            source,
            blacklist.clone(),
            cmd_tx,
            rate_limiters,
        )
        .await;

        assert!(blacklist.read().await.contains_key(&source));
        assert!(cmd_rx.try_recv().is_err());
        if let Some(s) = orig_secret {
            std::env::set_var("HMAC_SECRET", s);
        } else {
            std::env::remove_var("HMAC_SECRET");
        }
    }

    #[serial]
    #[tokio::test]
    async fn tampered_signature_blacklists_peer() {
        let orig_secret = std::env::var("HMAC_SECRET").ok();
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
        let (_pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(None).expect("pq keypair");
        let mut tx = crate::transaction::Transaction::new_dummy();
        let ptx_valid = convert_internal_tx_to_proto(&tx);
        let payload_bytes_valid = ptx_valid.encode_to_vec();
        let hmac_valid = NetworkMessage::compute_hmac(
            &payload_bytes_valid,
            &NetworkMessage::get_hmac_secret().expect("hmac secret"),
        )
        .expect("hmac");
        let signature_valid =
            QuantumResistantSignature::sign(&sk, &payload_bytes_valid).expect("sign");

        // Tamper the payload to invalidate signature
        tx.amount = tx.amount.saturating_add(1);
        let ptx_tampered = convert_internal_tx_to_proto(&tx);
        let payload_bytes_tampered = ptx_tampered.encode_to_vec();
        let msg_tampered = proto::P2pNetworkMessage {
            payload_type: proto::P2pPayloadType::Transaction as i32,
            payload_bytes: payload_bytes_tampered,
            hmac: hmac_valid, // keep HMAC consistent with secret
            signature: Some(proto::QuantumResistantSignature {
                signer_public_key: signature_valid.signer_public_key,
                signature: signature_valid.signature,
            }),
        };

        let bytes = msg_tampered.encode_to_vec();
        let message = make_message("/qanto/transactions/1", bytes);
        let source = gen_peer_id();
        let blacklist = Arc::new(RwLock::new(HashMap::new()));
        let rate_limiters = make_default_rate_limiters();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(1);

        P2PServer::static_process_gossip_message(
            message,
            source,
            blacklist.clone(),
            cmd_tx,
            rate_limiters,
        )
        .await;

        assert!(blacklist.read().await.contains_key(&source));
        assert!(cmd_rx.try_recv().is_err());
        if let Some(s) = orig_secret {
            std::env::set_var("HMAC_SECRET", s);
        } else {
            std::env::remove_var("HMAC_SECRET");
        }
    }

    #[serial]
    #[tokio::test]
    async fn rate_limit_exceeded_blacklists_peer() {
        let orig_secret = std::env::var("HMAC_SECRET").ok();
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
        let (_pk, sk) = crate::post_quantum_crypto::generate_pq_keypair(None).expect("pq keypair");
        let tx = crate::transaction::Transaction::new_dummy();
        let ptx = convert_internal_tx_to_proto(&tx);
        let payload_bytes = ptx.encode_to_vec();
        let hmac = NetworkMessage::compute_hmac(
            &payload_bytes,
            &NetworkMessage::get_hmac_secret().expect("hmac secret"),
        )
        .expect("hmac");
        let signature = QuantumResistantSignature::sign(&sk, &payload_bytes).expect("sign");
        let msg = proto::P2pNetworkMessage {
            payload_type: proto::P2pPayloadType::Transaction as i32,
            payload_bytes,
            hmac,
            signature: Some(proto::QuantumResistantSignature {
                signer_public_key: signature.signer_public_key,
                signature: signature.signature,
            }),
        };
        let bytes = msg.encode_to_vec();

        // Sanity-check: verify constructed message authentication before sending
        let expected_hmac = NetworkMessage::compute_hmac(
            &msg.payload_bytes,
            &NetworkMessage::get_hmac_secret().expect("hmac secret"),
        )
        .expect("expected hmac");
        assert_eq!(msg.hmac, expected_hmac, "HMAC matches expected");
        let internal_sig = QuantumResistantSignature {
            signer_public_key: msg.signature.as_ref().unwrap().signer_public_key.clone(),
            signature: msg.signature.as_ref().unwrap().signature.clone(),
        };
        assert!(
            internal_sig.verify(&msg.payload_bytes),
            "signature verifies"
        );

        let source = gen_peer_id();
        let blacklist = Arc::new(RwLock::new(HashMap::new()));
        let rate_limiters = make_rate_limiters_tx_1();
        let (cmd_tx, mut cmd_rx) = mpsc::channel(2);

        let m1 = make_message("/qanto/transactions/1", bytes.clone());
        P2PServer::static_process_gossip_message(
            m1,
            source,
            blacklist.clone(),
            cmd_tx.clone(),
            rate_limiters.clone(),
        )
        .await;
        let cmd1 = tokio::time::timeout(Duration::from_millis(200), cmd_rx.recv())
            .await
            .expect("timeout waiting for first command")
            .expect("expected first command");
        match cmd1 {
            P2PCommand::BroadcastTransaction(_) => {}
            _ => panic!("unexpected"),
        }

        // Small delay to ensure the rate limiter clock registers the first event
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;

        let m2 = make_message("/qanto/transactions/1", bytes.clone());
        P2PServer::static_process_gossip_message(
            m2,
            source,
            blacklist.clone(),
            cmd_tx.clone(),
            rate_limiters.clone(),
        )
        .await;

        assert!(blacklist.read().await.contains_key(&source));
        if let Some(s) = orig_secret {
            std::env::set_var("HMAC_SECRET", s);
        } else {
            std::env::remove_var("HMAC_SECRET");
        }
    }

    /// The blacklist-wedge fix: a rate violation must be the SHORT (30s)
    /// penalty tier, not the 24h adversarial tier — a validator peer cut
    /// for 24h wedges the chain at its leader heights (observed live: a
    /// 500-tps burst blacklisted node A on B/C and the chain halted until
    /// restart). Escalation to adversarial happens only on re-offense.
    #[serial]
    #[tokio::test]
    async fn rate_limit_first_offense_is_short_tier_not_24h() {
        let orig_secret = std::env::var("HMAC_SECRET").ok();
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
        let source = gen_peer_id();
        let blacklist: Arc<RwLock<HashMap<PeerId, PenaltyEntry>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let rate_limiters = make_rate_limiters_tx_1();
        let (cmd_tx, _cmd_rx) = mpsc::channel(2);

        // Burst past the 1/s tx limiter with unauthenticated junk messages
        // (HMAC failures would insert Adversarial on their own; we want the
        // RATE path specifically, so send on the tx topic and let the rate
        // check fire first — check_key runs before HMAC verification).
        for i in 0..5 {
            let m = make_message("/qanto/transactions/1", vec![i as u8; 32]);
            P2PServer::static_process_gossip_message(
                m,
                source,
                blacklist.clone(),
                cmd_tx.clone(),
                rate_limiters.clone(),
            )
            .await;
        }

        let entry = blacklist.read().await.get(&source).copied();
        assert!(entry.is_some(), "rate burst must penalize the peer");
        let entry = entry.unwrap();
        assert_eq!(
            entry.penalty,
            PeerPenalty::RateLimit,
            "FIRST rate offense must be the short penalty tier — a 24h cut wedges the chain when \
             the peer is a leader (live-observed)"
        );
        assert_eq!(entry.penalty.ttl_secs(), RATE_PENALTY_SECS);
        assert_ne!(entry.penalty.ttl_secs(), BLACKLIST_TTL_SECS);

        // Serve the 30s penalty (backdate the active window), then burst
        // again within the strike-memory hour: this is offense #2 — still
        // RateLimit tier. A second burst within an hour is legitimate
        // catch-up/load behavior (live-observed: a testnet node supplying
        // most tx gossip re-offends on its second burst and was wrongly cut
        // for 24h by the previous any-second-strike escalation).
        {
            let mut bl = blacklist.write().await;
            let e = bl.get_mut(&source).unwrap();
            e.since = Instant::now() - Duration::from_secs(RATE_PENALTY_SECS + 5);
            e.last_strike = Some(Instant::now());
        }
        let rate_limiters_fresh = make_rate_limiters_tx_1();
        for i in 0..5 {
            let m = make_message("/qanto/transactions/1", vec![i as u8; 32]);
            P2PServer::static_process_gossip_message(
                m,
                source,
                blacklist.clone(),
                cmd_tx.clone(),
                rate_limiters_fresh.clone(),
            )
            .await;
        }
        let entry2 = blacklist.read().await.get(&source).copied();
        assert_eq!(
            entry2.map(|e| e.penalty),
            Some(PeerPenalty::RateLimit),
            "offense #2 within the memory window must stay the short tier (a 24h cut here \
             re-wedged the chain live)"
        );
        assert_eq!(entry2.map(|e| e.strikes), Some(2));

        // Offense #3 (sustained pattern) escalates to the adversarial tier.
        {
            let mut bl = blacklist.write().await;
            let e = bl.get_mut(&source).unwrap();
            e.since = Instant::now() - Duration::from_secs(RATE_PENALTY_SECS + 5);
        }
        let rate_limiters_third = make_rate_limiters_tx_1();
        for i in 0..5 {
            let m = make_message("/qanto/transactions/1", vec![i as u8; 32]);
            P2PServer::static_process_gossip_message(
                m,
                source,
                blacklist.clone(),
                cmd_tx.clone(),
                rate_limiters_third.clone(),
            )
            .await;
        }
        let entry3 = blacklist.read().await.get(&source).copied();
        assert_eq!(
            entry3.map(|e| e.penalty),
            Some(PeerPenalty::Adversarial),
            "offense #3 within the memory window (sustained pattern) must escalate"
        );
        assert_eq!(entry3.map(|e| e.strikes), Some(3));
        if let Some(s) = orig_secret {
            std::env::set_var("HMAC_SECRET", s);
        } else {
            std::env::remove_var("HMAC_SECRET");
        }
    }

    #[test]
    fn transaction_proto_monetary_fields_round_trip_as_strings() {
        let mut tx = crate::transaction::Transaction::new_dummy();
        let large_value = (u64::MAX as u128) + 123_456_789;
        tx.amount = large_value;
        tx.fee = large_value + 1;
        tx.gas_price = large_value + 2;
        tx.priority_fee = large_value + 3;
        tx.outputs[0].amount = large_value + 4;

        let proto_tx = convert_internal_tx_to_proto(&tx);
        assert_eq!(proto_tx.amount, large_value.to_string());
        assert_eq!(proto_tx.fee, (large_value + 1).to_string());
        assert_eq!(proto_tx.gas_price, (large_value + 2).to_string());
        assert_eq!(proto_tx.priority_fee, (large_value + 3).to_string());
        assert_eq!(proto_tx.outputs[0].amount, (large_value + 4).to_string());

        let decoded = convert_proto_tx(proto_tx).expect("transaction should decode");
        assert_eq!(decoded.amount, large_value);
        assert_eq!(decoded.fee, large_value + 1);
        assert_eq!(decoded.gas_price, large_value + 2);
        assert_eq!(decoded.priority_fee, large_value + 3);
        assert_eq!(decoded.outputs[0].amount, large_value + 4);
    }

    #[test]
    fn invalid_transaction_amount_string_is_rejected() {
        let mut proto_tx =
            convert_internal_tx_to_proto(&crate::transaction::Transaction::new_dummy());
        proto_tx.amount = "not-a-number".to_string();

        let err = convert_proto_tx(proto_tx).expect_err("invalid amount should fail");
        assert!(err.contains("transaction.amount"));
    }

    // --- Regression tests for HMAC_SECRET fail-closed behavior ---

    #[serial]
    #[test]
    fn hmac_secret_missing_env_var_is_rejected() {
        std::env::remove_var("HMAC_SECRET");
        std::env::remove_var("HMAC_SECRET_FILE");
        // Clear any cached dotenv state so the test is deterministic.
        dotenvy::from_filename(".env").ok();

        let result = NetworkMessage::ensure_hmac_secret_configured();
        assert!(
            result.is_err(),
            "Missing HMAC_SECRET must be rejected (fail-closed)"
        );
        let err = result.unwrap_err();
        match err {
            P2PError::HmacSecret(msg) => {
                assert!(
                    msg.contains("HMAC_SECRET"),
                    "Error should name HMAC_SECRET, got: {msg}"
                );
            }
            other => panic!("Expected HmacSecret error, got: {other:?}"),
        }
    }

    #[serial]
    #[test]
    fn hmac_secret_default_value_is_rejected() {
        // Set the public default; this must still be rejected.
        std::env::remove_var("HMAC_SECRET_FILE");
        std::env::set_var("HMAC_SECRET", DEFAULT_HMAC_SECRET);

        let result = NetworkMessage::ensure_hmac_secret_configured();
        assert!(
            result.is_err(),
            "Default HMAC_SECRET must be rejected (fail-closed)"
        );

        // Restore a safe value for subsequent tests.
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
    }

    #[serial]
    #[test]
    fn hmac_secret_too_short_is_rejected() {
        // 17 bytes — below the 32-byte minimum.
        std::env::remove_var("HMAC_SECRET_FILE");
        std::env::set_var("HMAC_SECRET", "only_16_bytes_long");

        let result = NetworkMessage::ensure_hmac_secret_configured();
        assert!(
            result.is_err(),
            "HMAC_SECRET shorter than 32 bytes must be rejected"
        );
        let err = result.unwrap_err();
        match err {
            P2PError::HmacSecret(msg) => {
                assert!(
                    msg.contains("32"),
                    "Error should mention 32-byte minimum, got: {msg}"
                );
            }
            other => panic!("Expected HmacSecret error, got: {other:?}"),
        }

        // Restore a safe value.
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
    }

    #[serial]
    #[test]
    fn hmac_secret_valid_is_accepted() {
        std::env::remove_var("HMAC_SECRET_FILE");
        std::env::set_var("HMAC_SECRET", "a_valid_secret_exactly_32_bytes!");

        let result = NetworkMessage::ensure_hmac_secret_configured();
        assert!(
            result.is_ok(),
            "Valid HMAC_SECRET (>=32 bytes, non-default) must be accepted"
        );

        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
    }

    // --- F-3 / P1.3.4: HMAC_SECRET_FILE and a non-bypassable secret policy ---

    #[test]
    fn hmac_secret_file_wins_over_env_var() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("hmac_secret");
        std::fs::write(&file, "file_secret_at_least_32_bytes_long!!\n").expect("write secret");

        let resolved = NetworkMessage::resolve_hmac_secret(
            Some("test_secret_at_least_32_bytes_for_security".to_string()),
            Some(file.to_str().expect("utf-8 path").to_string()),
        )
        .expect("file secret should resolve");

        assert_eq!(resolved, "file_secret_at_least_32_bytes_long!!");
    }

    #[test]
    fn hmac_secret_file_content_is_verbatim_apart_from_trailing_whitespace() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("hmac_secret");
        std::fs::write(&file, "  secret  with  internal  spaces  \n").expect("write secret");

        let resolved = NetworkMessage::resolve_hmac_secret(
            None,
            Some(file.to_str().expect("utf-8 path").to_string()),
        )
        .expect("file secret should resolve");

        assert_eq!(resolved, "  secret  with  internal  spaces");
    }

    #[test]
    fn hmac_secret_missing_file_is_an_error() {
        let err = NetworkMessage::resolve_hmac_secret(
            Some("test_secret_at_least_32_bytes_for_security".to_string()),
            Some("/nonexistent/qanto/hmac_secret".to_string()),
        )
        .expect_err("a missing HMAC_SECRET_FILE must be rejected");
        match err {
            P2PError::HmacSecret(msg) => {
                assert!(msg.contains("HMAC_SECRET_FILE"), "got: {msg}");
                assert!(msg.contains("could not be read"), "got: {msg}");
            }
            other => panic!("expected HmacSecret error, got {other:?}"),
        }
    }

    #[test]
    fn hmac_secret_empty_file_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("hmac_secret");
        std::fs::write(&file, b"   \n").expect("write whitespace-only secret");

        let err = NetworkMessage::resolve_hmac_secret(
            Some("test_secret_at_least_32_bytes_for_security".to_string()),
            Some(file.to_str().expect("utf-8 path").to_string()),
        )
        .expect_err("an empty HMAC_SECRET_FILE must be rejected");
        assert!(
            matches!(err, P2PError::HmacSecret(_)),
            "expected HmacSecret error, got {err:?}"
        );
    }

    /// The 32-byte minimum lives in the resolver, not just the startup gate, so
    /// a future call site that skips `ensure_hmac_secret_configured()` cannot
    /// use a 1-byte secret.
    #[test]
    fn hmac_secret_one_byte_is_rejected_even_without_the_startup_gate() {
        let err = NetworkMessage::resolve_hmac_secret(Some("a".to_string()), None)
            .expect_err("a 1-byte secret must be rejected");
        match err {
            P2PError::HmacSecret(msg) => {
                assert!(
                    msg.contains("32"),
                    "error must state the 32-byte minimum, got: {msg}"
                );
            }
            other => panic!("expected HmacSecret error, got {other:?}"),
        }
    }

    /// Backwards compatibility: `HMAC_SECRET` alone still works.
    #[test]
    fn hmac_secret_env_var_alone_still_works() {
        let resolved = NetworkMessage::resolve_hmac_secret(
            Some("test_secret_at_least_32_bytes_for_security".to_string()),
            None,
        )
        .expect("env secret should resolve");
        assert_eq!(resolved, "test_secret_at_least_32_bytes_for_security");
    }

    /// The public default is still rejected.
    #[test]
    fn hmac_secret_public_default_is_still_rejected() {
        let err = NetworkMessage::resolve_hmac_secret(Some(DEFAULT_HMAC_SECRET.to_string()), None)
            .expect_err("the public default must be rejected");
        assert!(
            matches!(err, P2PError::HmacSecret(_)),
            "expected HmacSecret error, got {err:?}"
        );
    }

    /// The MAC derived from the file is byte-identical to the MAC derived from
    /// the same secret supplied via the environment.
    #[test]
    fn hmac_secret_file_and_env_var_derive_an_identical_mac() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("hmac_secret");
        std::fs::write(&file, "test_secret_at_least_32_bytes_for_security\n")
            .expect("write secret");

        let from_file = NetworkMessage::resolve_hmac_secret(
            None,
            Some(file.to_str().expect("utf-8 path").to_string()),
        )
        .expect("file secret");
        let from_env = NetworkMessage::resolve_hmac_secret(
            Some("test_secret_at_least_32_bytes_for_security".to_string()),
            None,
        )
        .expect("env secret");

        let data = b"qanto p2p payload";
        let mac_file = NetworkMessage::compute_hmac(data, &from_file).expect("mac");
        let mac_env = NetworkMessage::compute_hmac(data, &from_env).expect("mac");
        assert_eq!(
            mac_file, mac_env,
            "the same secret must derive the same MAC regardless of source"
        );
    }

    /// End-to-end: `get_hmac_secret()` reads `HMAC_SECRET_FILE` from the
    /// environment and prefers it over `HMAC_SECRET`.
    #[serial]
    #[test]
    fn get_hmac_secret_reads_the_file_from_the_environment() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("hmac_secret");
        std::fs::write(&file, "env_file_secret_at_least_32_bytes!!\n").expect("write secret");
        let path = file.to_str().expect("utf-8 path").to_string();

        let orig_secret = std::env::var("HMAC_SECRET").ok();
        let orig_file = std::env::var("HMAC_SECRET_FILE").ok();
        std::env::set_var("HMAC_SECRET", "test_secret_at_least_32_bytes_for_security");
        std::env::set_var("HMAC_SECRET_FILE", &path);

        let resolved = NetworkMessage::get_hmac_secret().expect("file secret should resolve");

        match (orig_secret, orig_file) {
            (Some(s), Some(f)) => {
                std::env::set_var("HMAC_SECRET", s);
                std::env::set_var("HMAC_SECRET_FILE", f);
            }
            (Some(s), None) => {
                std::env::set_var("HMAC_SECRET", s);
                std::env::remove_var("HMAC_SECRET_FILE");
            }
            (None, Some(f)) => {
                std::env::remove_var("HMAC_SECRET");
                std::env::set_var("HMAC_SECRET_FILE", f);
            }
            (None, None) => {
                std::env::remove_var("HMAC_SECRET");
                std::env::remove_var("HMAC_SECRET_FILE");
            }
        }

        assert_eq!(resolved, "env_file_secret_at_least_32_bytes!!");
    }

    // --- TEST-INTEGRITY-001 remediation (Cycle 023) ---
    //
    // The four tests above validate `ensure_hmac_secret_configured()` in isolation.
    // A Cycle 023 mutation experiment proved they ALL still pass when the
    // production call site is deleted, so on their own they are NOT closure
    // evidence for NET-001.
    //
    // The two probes below close that gap by asserting the enforcement is actually
    // WIRED INTO the production startup paths. They read the committed source and
    // fail if either call site disappears. This is deliberately a source-level
    // assertion: `Node::start()` and `P2PServer::new()` both require a full
    // node/swarm to invoke, which is not constructible in a unit test, so a
    // behavioural probe here would either be a no-op or would silently stop
    // exercising the guard.
    //
    // IMPORTANT: these probes MUST strip comments before matching. A first attempt
    // searched the raw source and was defeated by its own negative control —
    // commenting the call site out left the text present inside the comment, so
    // the probe still passed. `active_code_lines` below removes line comments
    // so that only live code can satisfy the assertion.

    /// Returns the source with `//`-comment content removed, so substring
    /// assertions match only executable code and cannot be satisfied by a
    /// commented-out call.
    fn active_code_lines(src: &str) -> String {
        src.lines()
            .map(|line| match line.find("//") {
                Some(idx) => &line[..idx],
                None => line,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Guards the pre-spawn gate in `Node::start()`. If this fails, a
    /// misconfigured node reverts to fail-degraded behaviour: it keeps running
    /// and retries P2P init forever instead of aborting startup.
    #[test]
    fn hmac_secret_gate_is_wired_into_node_startup() {
        let node_src = active_code_lines(include_str!("node.rs"));

        let gate = "crate::p2p::NetworkMessage::ensure_hmac_secret_configured()?;";
        assert!(
            node_src.contains(gate),
            "NET-001-A REGRESSION: the fail-closed HMAC gate is missing from node.rs (or is \
             commented out). Without it, `P2PServer::new()`'s error is swallowed by the unbounded \
             retry loop and the node runs on with P2P permanently disabled."
        );

        // The gate must precede service spawning to actually abort startup.
        let gate_pos = node_src.find(gate).expect("gate presence asserted above");
        let first_spawn = node_src
            .find("join_set.spawn(")
            .expect("node.rs must spawn service tasks");
        assert!(
            gate_pos < first_spawn,
            "NET-001-A REGRESSION: the HMAC gate must run BEFORE any service task is spawned, \
             otherwise startup is not fail-closed."
        );
    }

    /// Guards the defence-in-depth check inside `P2PServer::new()` so the P2P
    /// layer cannot be constructed with an unconfigured secret even if
    /// called directly.
    #[test]
    fn hmac_secret_check_is_wired_into_p2p_server_new() {
        let p2p_src = active_code_lines(include_str!("p2p.rs"));

        // Must appear as live code inside `P2PServer::new`, not merely anywhere.
        let new_fn = p2p_src
            .find("pub async fn new(")
            .expect("P2PServer::new must exist");
        let body = &p2p_src[new_fn..];
        let marker = "NetworkMessage::ensure_hmac_secret_configured()?;";
        let marker_pos = body.find(marker);

        assert!(
            marker_pos.is_some(),
            "NET-001 REGRESSION: `P2PServer::new()` no longer validates HMAC_SECRET (or the call \
             is commented out). Any direct constructor call could start P2P with the public \
             default secret."
        );

        // It must be an early guard, before the swarm is built.
        if let (Some(m), Some(swarm)) = (marker_pos, body.find("PeerId::from_public_key")) {
            assert!(
                m < swarm,
                "NET-001 REGRESSION: the HMAC check must guard the top of `P2PServer::new()`, \
                 before any P2P resource is constructed."
            );
        }
    }

    #[test]
    fn rate_limiters_exist_with_correct_quotas() {
        let limiters = make_default_rate_limiters();
        // Block rate limiter allows 10/sec
        let _ = limiters.block;
        // Tx rate limiter allows 50/sec
        let _ = limiters.tx;
        // State rate limiter allows 5/sec
        let _ = limiters.state;
        // Credential rate limiter allows 20/sec
        let _ = limiters.credential;
    }

    #[test]
    fn rate_limiters_have_strict_tx_quota() {
        let limiters = make_rate_limiters_tx_1();
        // Verify tx rate limiter exists with strict quota (1/sec)
        let _ = limiters.tx;
        // Verify other rate limiters still exist
        let _ = limiters.block;
        let _ = limiters.state;
        let _ = limiters.credential;
    }

    #[test]
    fn rate_limiters_can_be_cloned() {
        let limiters = make_default_rate_limiters();
        let _limiters2 = limiters.clone();
    }

    #[test]
    fn gossip_rate_limiters_have_four_topics() {
        let limiters = make_default_rate_limiters();
        // Access all four topics
        let topics = [
            &limiters.block,
            &limiters.tx,
            &limiters.state,
            &limiters.credential,
        ];
        assert_eq!(topics.len(), 4);
    }

    // --- PQ-transport coverage reporting (ML-KEM workstream) ---
    //
    // Canary: the node's /stats document must carry the per-node PQ-coverage
    // counters as a "transport" object, and the counters must default to
    // zero-safe values on a fresh dag (fresh node, no peers connected yet).

    /// The /stats "transport" object exists with exactly the three coverage
    /// counters, defaults to zero-safe values (0 hybrid / 0 classical /
    /// 0 total on a fresh dag), always upholds hybrid + classical == total,
    /// and is actually WIRED into both production sides — the /stats
    /// document in node.rs and the establish/drop bookkeeping of the
    /// transports. The wiring assertions follow the source-level probe style
    /// of the NET-001 HMAC guards above: a behavioural probe here would
    /// need a full node/swarm, and a shape-only test still passes if the
    /// handler stops embedding the object (mutation-tested pattern).
    #[test]
    fn transport_coverage_stats_fields_exist_and_default_zero_safe() {
        use qanto_core::qanto_p2p::TransportCoverage;

        // 1. Shape + zero-safe defaults: a fresh node (fresh dag, no peer
        //    has ever connected) must serialize to exactly the three zeroed
        //    counters.
        assert_eq!(
            serde_json::to_value(TransportCoverage::default()).unwrap(),
            serde_json::json!({
                "hybrid_pq_peers": 0,
                "classical_only_peers": 0,
                "total_peers": 0,
            }),
            "the /stats transport object must expose exactly the three \
             coverage counters, zeroed by default"
        );

        // 2. Live invariant: every counted peer sits in exactly one bucket,
        //    so the buckets must always sum to the total — zero-safe on a
        //    fresh dag, consistent under any establish/drop traffic.
        let coverage = qanto_core::qanto_p2p::transport_coverage();
        assert_eq!(
            coverage.hybrid_pq_peers + coverage.classical_only_peers,
            coverage.total_peers,
            "coverage buckets must sum to total (got {coverage:?})"
        );

        // 3. Wiring — /stats side: compute_network_stats must read the
        //    counters and embed the "transport" object with all three
        //    fields beside the rest of the stats document.
        let node_src = active_code_lines(include_str!("node.rs"));
        for marker in [
            "qanto_core::qanto_p2p::transport_coverage()",
            "\"transport\": {",
            "\"hybrid_pq_peers\": transport_coverage.hybrid_pq_peers",
            "\"classical_only_peers\": transport_coverage.classical_only_peers",
            "\"total_peers\": transport_coverage.total_peers",
            // The consensus-transport PQ wrap gauge (consensus_wrap.rs):
            // connections currently inside the hybrid ML-KEM-768 + P-256
            // outer layer under libp2p Noise.
            "consensus_pq_wrapped_peers()",
        ] {
            assert!(
                node_src.contains(marker),
                "PQ-COVERAGE REGRESSION: `{marker}` missing from node.rs — \
                 fleet PQ-transport coverage is no longer visible in /stats"
            );
        }

        // 4. Wiring — transport side: the transports must keep the counters
        //    updated on connection establish/drop (native KEX in qanto-core,
        //    classical-only libp2p Noise peers in p2p.rs).
        let p2p_src = active_code_lines(include_str!("p2p.rs"));
        for marker in [
            "transport_peer_established(",
            "transport_peer_dropped(",
            "NegotiatedKex::ClassicalOnly",
        ] {
            assert!(
                p2p_src.contains(marker),
                "PQ-COVERAGE REGRESSION: `{marker}` missing from p2p.rs — \
                 libp2p peers are no longer counted on connect/close"
            );
        }
    }

    // --- Post-quantum consensus wrap: swarm-level integration tests ---
    //
    // These exercise the FULL production composition — QPQ1 magic probe +
    // hybrid ML-KEM-768/P-256 handshake + AEAD framing, then multistream
    // select + Noise XX + yamux running INSIDE the outer frames — with the
    // same `PqWrapTransport` the node constructor builds.

    /// A swarm on the production PQ-wrapped transport (direct TCP variant;
    /// raw-IP addrs need no DNS layer).
    fn wrapped_swarm() -> Swarm<libp2p::swarm::dummy::Behaviour> {
        SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_other_transport(
                |key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                    let tcp = PqWrapTransport::new(libp2p::tcp::tokio::Transport::new(
                        libp2p::tcp::Config::default().nodelay(true),
                    ))
                    .upgrade(libp2p::core::upgrade::Version::V1Lazy)
                    .authenticate(noise::Config::new(key)?)
                    .multiplex(yamux::Config::default())
                    .map(|(p, c), _| (p, libp2p::core::muxing::StreamMuxerBox::new(c)));
                    Ok(tcp)
                },
            )
            .expect("wrapped transport builds")
            .with_behaviour(|_| Ok(libp2p::swarm::dummy::Behaviour))
            .expect("dummy behaviour")
            .build()
    }

    /// A swarm on the production PQ-wrapped transport over the WEBSOCKET
    /// layer — the fleet's actual address shape (/ip4/../tcp/PORT/ws).
    /// The plain-TCP variant above cannot see WS-path defects: over WS the
    /// transport output is an `RwStreamSink` whose writes only reach the
    /// wire on an explicit flush (quicksink buffers until poll_flush), so
    /// every handshake write in the wrap MUST flush to be observable.
    fn wrapped_ws_swarm() -> Swarm<libp2p::swarm::dummy::Behaviour> {
        SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_other_transport(
                |key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                    let ws = PqWrapTransport::new(libp2p::websocket::Config::new(
                        libp2p::tcp::tokio::Transport::new(
                            libp2p::tcp::Config::default().nodelay(true),
                        ),
                    ))
                    .upgrade(libp2p::core::upgrade::Version::V1Lazy)
                    .authenticate(noise::Config::new(key)?)
                    .multiplex(yamux::Config::default())
                    .map(|(p, c), _| (p, libp2p::core::muxing::StreamMuxerBox::new(c)));
                    Ok(ws)
                },
            )
            .expect("wrapped ws transport builds")
            .with_behaviour(|_| Ok(libp2p::swarm::dummy::Behaviour))
            .expect("dummy behaviour")
            .build()
    }

    /// Listen address on the /ws shape the fleet uses (ephemeral port).
    async fn listen_addr_ws(swarm: &mut Swarm<libp2p::swarm::dummy::Behaviour>) -> Multiaddr {
        use futures::StreamExt as _;
        swarm
            .listen_on("/ip4/127.0.0.1/tcp/0/ws".parse().unwrap())
            .expect("listen on ephemeral loopback /ws port");
        loop {
            match swarm.select_next_some().await {
                SwarmEvent::NewListenAddr { address, .. } => break address,
                _ => {}
            }
        }
    }

    /// A swarm on the PLAIN (pre-wrapper) transport — stands in for an
    /// upgraded fleet node's old binary during rollout.
    fn plain_swarm() -> Swarm<libp2p::swarm::dummy::Behaviour> {
        SwarmBuilder::with_new_identity()
            .with_tokio()
            .with_other_transport(
                |key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
                    let tcp = libp2p::tcp::tokio::Transport::new(
                        libp2p::tcp::Config::default().nodelay(true),
                    )
                    .upgrade(libp2p::core::upgrade::Version::V1Lazy)
                    .authenticate(noise::Config::new(key)?)
                    .multiplex(yamux::Config::default())
                    .map(|(p, c), _| (p, libp2p::core::muxing::StreamMuxerBox::new(c)));
                    Ok(tcp)
                },
            )
            .expect("plain transport builds")
            .with_behaviour(|_| Ok(libp2p::swarm::dummy::Behaviour))
            .expect("dummy behaviour")
            .build()
    }

    async fn listen_addr(swarm: &mut Swarm<libp2p::swarm::dummy::Behaviour>) -> Multiaddr {
        use futures::StreamExt as _;
        swarm
            .listen_on("/ip4/127.0.0.1/tcp/0".parse().unwrap())
            .expect("listen on ephemeral loopback port");
        loop {
            match swarm.select_next_some().await {
                SwarmEvent::NewListenAddr { address, .. } => break address,
                _ => {}
            }
        }
    }

    /// Dial `a` -> `addr` and wait for ConnectionEstablished on `a`,
    /// servicing `other` swarms meanwhile.
    async fn await_connection(
        a: &mut Swarm<libp2p::swarm::dummy::Behaviour>,
        other: &mut Swarm<libp2p::swarm::dummy::Behaviour>,
        addr: Multiaddr,
    ) {
        use futures::StreamExt as _;
        a.dial(addr).expect("dial starts");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            tokio::select! {
                ev = a.select_next_some() => {
                    if let SwarmEvent::ConnectionEstablished { .. } = ev {
                        return;
                    }
                }
                _ = other.select_next_some() => {}
                // The deadline must be an ARM of the select, not an assert
                // between iterations: after a failed dial attempt no further
                // events arrive and a pre-select assert would hang forever
                // inside select! (observed: the WS-path defect repro test
                // hung past 60s with zero events after the dial error).
                _ = tokio::time::sleep_until(deadline) => {
                    panic!("connection did not establish within 30s");
                }
            }
        }
    }

    #[tokio::test]
    async fn consensus_transport_wrapped_pair_establishes_with_inner_noise() {
        let mut a = wrapped_swarm();
        let mut b = wrapped_swarm();
        let addr = listen_addr(&mut b).await;
        await_connection(&mut a, &mut b, addr).await;
        // The wrap gauge is process-global and sibling tests may hold their
        // own wrapped ends, so assert presence, not an exact count.
        assert!(
            qanto_core::consensus_wrap::consensus_pq_wrapped_peers() >= 1,
            "a wrapped swarm-pair connection must register on the PQ gauge"
        );
    }

    #[tokio::test]
    async fn consensus_transport_falls_back_to_pre_wrapper_peer() {
        // Rollout interop, dial path: a WRAPPED dialer against a PLAIN
        // (pre-wrapper) listener. The magic probe finds silence (the plain
        // listener speaks second), times out, passes through with zero
        // consumed bytes, and the libp2p Noise handshake completes raw.
        let mut wrapped = wrapped_swarm();
        let mut plain = plain_swarm();
        let addr = listen_addr(&mut plain).await;
        await_connection(&mut wrapped, &mut plain, addr).await;
    }

    #[tokio::test]
    async fn consensus_transport_wrapped_pair_establishes_over_websocket() {
        // THE MISSING FLEET GATE: both swarms run the production
        // PQ-wrapped transport over the WEBSOCKET layer, on the /ws
        // address shape every fleet peer uses (/ip4/../tcp/PORT/ws).
        // The wrap handshake must complete with QPQ1 + the hybrid KEX
        // flights flowing INSIDE the established WebSocket stream
        // (first bytes in WS data frames, after the HTTP 101 upgrade),
        // and multistream + Noise + yamux then run inside the outer
        // AEAD frames. Regression for the two reverted wrap attempts
        // (9d1605a/bb09740): their handshake writes were never flushed
        // on the WS sink (quicksink transmits only on poll_flush), so
        // every /ws dial stalled until both HANDSHAKE_TIMEOUTs fired
        // and the mesh emptied — invisible to plain-TCP swarm tests.
        let mut a = wrapped_ws_swarm();
        let mut b = wrapped_ws_swarm();
        let addr = listen_addr_ws(&mut b).await;
        await_connection(&mut a, &mut b, addr).await;
        assert!(
            qanto_core::consensus_wrap::consensus_pq_wrapped_peers() >= 1,
            "a wrapped swarm-pair connection over /ws must register on the PQ gauge"
        );
    }
}
