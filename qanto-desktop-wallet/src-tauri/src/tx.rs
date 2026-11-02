use std::{
    collections::{BTreeMap, HashMap},
    io::{Read, Write},
    net::TcpStream,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use bincode::Options;
use my_blockchain::qanto_hash;
// Legacy PQ crypto trait imports retained for the pqcrypto-legacy feature;
// the native path (QantoPQPrivateKey) does not need them.
#[cfg(feature = "pqcrypto-legacy")]
#[allow(unused_imports)]
use pqcrypto_traits::sign::{DetachedSignature as _, SecretKey as _};
use qanto_core::qanto_native_crypto::QantoPQPrivateKey;
use serde::{Deserialize, Serialize};
use tauri::Emitter;
use tokio::time::timeout;

use crate::keystore::{
    get_key_material, record_failed_unlock, unlock_wallet_impl, validate_unlocked_identity,
    WalletSessionState, WALLET_NETWORK_CHAIN_ID,
};

const DEFAULT_GAS_LIMIT: u64 = 50_000;
const DEFAULT_GAS_PRICE: u128 = 1;
const DEFAULT_PRIORITY_FEE: u128 = 0;
/// Node-side minimum fee (transaction.rs::MIN_TX_FEE == MIN_FEE_FLOOR).
const MIN_TX_FEE_FLOOR: u128 = 1;
/// Node-side storage-fee rate (transaction.rs::STORAGE_FEE_RATE_PER_BYTE,
/// QCP-016 minimal path): base units per priced state byte.
const STORAGE_FEE_RATE_PER_BYTE: u128 = 5_000;
/// State-priced byte weights the node counts in `required_fee()`: per input,
/// tx_id string length (64) + u32 (4); per output, address length (64) +
/// u128 (16) + HomomorphicEncrypted (32).
const INPUT_STATE_BYTES: u128 = 68;
const OUTPUT_STATE_BYTES: u128 = 112;
const DEFAULT_API_ADDR: &str = "127.0.0.1:8081";

fn validate_address(address: &str) -> Result<(), String> {
    let addr = address.trim();
    if addr.len() != 64 {
        return Err("invalid address: expected 64 hex characters".to_string());
    }
    if !addr
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid address: must be lowercase hexadecimal".to_string());
    }
    Ok(())
}

fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn parse_qnto_to_base_units(amount: &str) -> Result<u128, String> {
    let s = amount.trim();
    if s.is_empty() {
        return Err("amount is required".to_string());
    }
    if s.starts_with('-') {
        return Err("amount must be positive".to_string());
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.len() > 2 {
        return Err("invalid amount format".to_string());
    }
    let int_part = parts[0];
    if int_part.is_empty() {
        return Err("invalid amount format".to_string());
    }
    if !int_part.chars().all(|c| c.is_ascii_digit()) {
        return Err("amount must be numeric".to_string());
    }
    let frac_part = if parts.len() == 2 { parts[1] } else { "" };
    if !frac_part.chars().all(|c| c.is_ascii_digit()) {
        return Err("amount must be numeric".to_string());
    }
    if frac_part.len() > 9 {
        return Err("amount supports up to 9 decimal places".to_string());
    }
    let mut frac = frac_part.to_string();
    while frac.len() < 9 {
        frac.push('0');
    }
    let combined = format!("{}{}", int_part, frac);
    combined
        .trim_start_matches('0')
        .to_string()
        .parse::<u128>()
        .or_else(|_| {
            if combined.chars().all(|c| c == '0') {
                Ok(0u128)
            } else {
                Err("amount too large".to_string())
            }
        })
}

#[derive(Serialize)]
pub struct SendTransactionResponse {
    pub tx_hash: String,
    pub fee: String,
}

#[derive(Serialize)]
pub struct MaxSendResponse {
    pub amount: String,
    pub fee: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TxRecord {
    pub tx_hash: String,
    pub sender: String,
    pub receiver: String,
    pub amount_base_units: String,
    pub block_timestamp: u64,
    pub confirmations: u64,
    pub is_finalized: bool,
    pub in_mempool: bool,
    pub status: String,
}

#[derive(Serialize)]
pub struct TxHistoryResponse {
    pub items: Vec<TxRecord>,
    pub page: u32,
    pub page_size: u32,
    pub has_more: bool,
}

#[derive(Default)]
pub struct TxSubscriptionState {
    pub tasks: Mutex<HashMap<String, tokio::task::JoinHandle<()>>>,
}

#[derive(Clone, Serialize)]
struct CanonicalInput {
    tx_id: String,
    output_index: u32,
}

#[derive(Clone, Serialize)]
struct CanonicalHomomorphicEncrypted {
    ciphertext: Vec<u8>,
    public_key: Vec<u8>,
}

#[derive(Clone, Serialize)]
struct CanonicalOutput {
    address: String,
    amount: u128,
    homomorphic_encrypted: CanonicalHomomorphicEncrypted,
}

#[derive(Clone, Deserialize)]
struct WalletUtxo {
    address: String,
    /// API serializes u128 amounts as strings (u128-serialization-panic fix);
    /// parse to u128 on receipt.
    amount: String,
    tx_id: String,
    output_index: u32,
    #[allow(dead_code)]
    explorer_link: String,
}

impl WalletUtxo {
    fn amount_u128(&self) -> Result<u128, String> {
        self.amount
            .parse::<u128>()
            .map_err(|e| format!("UTXO amount parse error: {e}"))
    }
}

#[derive(Clone, Copy, Serialize)]
#[allow(dead_code)]
enum CanonicalTransactionKind {
    /// Variant order MUST mirror the node's `TransactionKind` — bincode
    /// serializes enums by variant index, and the transaction id is
    /// QH(bincode(canonical payload)), so a divergent index breaks the
    /// node's canonical-id verification ("transaction id does not match
    /// canonical payload"). Coinbase is never built by the wallet but must
    /// stay first to keep Transfer = index 1.
    Coinbase,
    Transfer,
    Stake,
    Unstake,
    Delegate,
    Vote,
    Proposal,
    BridgeLock,
    BridgeObserve,
    BridgeClaim,
    AirdropClaim,
}

#[derive(Serialize)]
struct CanonicalTransactionIdPayload {
    sender: String,
    receiver: String,
    amount: u128,
    fee: u128,
    gas_limit: u128,
    gas_used: u128,
    gas_price: u128,
    priority_fee: u128,
    inputs: Vec<CanonicalInput>,
    outputs: Vec<CanonicalOutput>,
    metadata: BTreeMap<String, String>,
    timestamp: u64,
    transaction_kind: CanonicalTransactionKind,
    chain_id: u32,
}

#[derive(Serialize)]
struct CanonicalTransactionSigningPayload {
    id: String,
    sender: String,
    receiver: String,
    amount: u128,
    fee: u128,
    gas_limit: u128,
    gas_used: u128,
    gas_price: u128,
    priority_fee: u128,
    inputs: Vec<CanonicalInput>,
    outputs: Vec<CanonicalOutput>,
    metadata: BTreeMap<String, String>,
    timestamp: u64,
    transaction_kind: CanonicalTransactionKind,
    chain_id: u32,
}

fn canonical_serialize<T: Serialize>(value: &T) -> Result<Vec<u8>, String> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_little_endian()
        .serialize(value)
        .map_err(|e| format!("canonical transaction serialization failed: {e}"))
}

/// The minimum fee the node requires for a transfer with this many inputs
/// and outputs: spam floor + storage component over the state the tx
/// creates (transaction.rs::required_fee — deterministic across nodes).
pub fn transfer_required_fee(inputs: usize, outputs: usize) -> u128 {
    let state_bytes = (inputs as u128)
        .saturating_mul(INPUT_STATE_BYTES)
        .saturating_add((outputs as u128).saturating_mul(OUTPUT_STATE_BYTES));
    MIN_TX_FEE_FLOOR.saturating_add(state_bytes.saturating_mul(STORAGE_FEE_RATE_PER_BYTE))
}

fn build_transfer_signing_payload(
    sender: String,
    receiver: String,
    amount: u128,
    fee: u128,
    timestamp: u64,
    inputs: Vec<CanonicalInput>,
    outputs: Vec<CanonicalOutput>,
) -> Result<(String, CanonicalTransactionSigningPayload), String> {
    let metadata = BTreeMap::new();
    let transaction_kind = CanonicalTransactionKind::Transfer;

    let id_payload = CanonicalTransactionIdPayload {
        sender: sender.clone(),
        receiver: receiver.clone(),
        amount,
        fee,
        gas_limit: DEFAULT_GAS_LIMIT as u128,
        gas_used: 0,
        gas_price: DEFAULT_GAS_PRICE,
        priority_fee: DEFAULT_PRIORITY_FEE,
        inputs: inputs.clone(),
        outputs: outputs.clone(),
        metadata: metadata.clone(),
        timestamp,
        transaction_kind,
        chain_id: WALLET_NETWORK_CHAIN_ID,
    };
    let id = hex::encode(qanto_hash(&canonical_serialize(&id_payload)?).as_bytes());

    Ok((
        id.clone(),
        CanonicalTransactionSigningPayload {
            id,
            sender,
            receiver,
            amount,
            fee,
            gas_limit: DEFAULT_GAS_LIMIT as u128,
            gas_used: 0,
            gas_price: DEFAULT_GAS_PRICE,
            priority_fee: DEFAULT_PRIORITY_FEE,
            inputs,
            outputs,
            metadata,
            timestamp,
            transaction_kind,
            chain_id: WALLET_NETWORK_CHAIN_ID,
        },
    ))
}

/// Resolve the node HTTP API address (env override wins) — shared with the
/// mining-status module.
pub(crate) fn api_addr() -> String {
    std::env::var("QANTO_API_ADDR").unwrap_or_else(|_| DEFAULT_API_ADDR.to_string())
}

pub(crate) fn http_get(path: &str, api_addr: &str) -> Result<String, String> {
    let mut stream =
        TcpStream::connect(api_addr).map_err(|e| format!("API connect error ({api_addr}): {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("API read timeout setup failed ({api_addr}): {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("API write timeout setup failed ({api_addr}): {e}"))?;

    let request = format!("GET {path} HTTP/1.1\r\nHost: {api_addr}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("API request write failed ({api_addr}): {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("API request flush failed ({api_addr}): {e}"))?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| format!("API response read failed ({api_addr}): {e}"))?;

    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "API response missing body".to_string())?;
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        return Err(format!("API request failed: {headers}"));
    }
    Ok(body.to_string())
}

/// Like [`http_get`] but returns the HTTP status code alongside the body and
/// does not error on non-2xx — the Debug console needs to inspect 4xx/5xx
/// responses verbatim.
pub(crate) fn http_get_raw(path: &str, api_addr: &str) -> Result<(u16, String), String> {
    let mut stream =
        TcpStream::connect(api_addr).map_err(|e| format!("API connect error ({api_addr}): {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("API read timeout setup failed ({api_addr}): {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| format!("API write timeout setup failed ({api_addr}): {e}"))?;

    let request = format!("GET {path} HTTP/1.1\r\nHost: {api_addr}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("API request write failed ({api_addr}): {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("API request flush failed ({api_addr}): {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("API response read failed ({api_addr}): {e}"))?;

    let response = String::from_utf8_lossy(&raw);
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "API response missing body".to_string())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("API response has unparseable status line: {headers}"))?;
    Ok((status, body.to_string()))
}

/// POST a JSON document to the selected node and return the 2xx body.
/// Mirrors `http_get` (plain TcpStream, no TLS) and understands chunked
/// responses in addition to Content-Length bodies.
pub(crate) fn http_post_json(
    path: &str,
    api_addr: &str,
    json_body: &str,
) -> Result<String, String> {
    let mut stream =
        TcpStream::connect(api_addr).map_err(|e| format!("API connect error ({api_addr}): {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| format!("API read timeout setup failed ({api_addr}): {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| format!("API write timeout setup failed ({api_addr}): {e}"))?;

    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {api_addr}\r\nContent-Type: \
         application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
        json_body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("API request write failed ({api_addr}): {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("API request flush failed ({api_addr}): {e}"))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| format!("API response read failed ({api_addr}): {e}"))?;
    let response = String::from_utf8_lossy(&raw);
    let (headers, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "API response missing body".to_string())?;

    let status_line = headers.lines().next().unwrap_or_default();
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("API response has unparseable status line: {status_line}"))?;
    if !(200..300).contains(&status) {
        return Err(format!("API request failed: {status_line} — {body}"));
    }

    let chunked = headers.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    if !chunked {
        return Ok(body.to_string());
    }

    let mut decoded = String::new();
    let mut rest = body;
    loop {
        let (size_line, after_size) = rest
            .split_once("\r\n")
            .ok_or_else(|| "chunked response missing size line".to_string())?;
        let size = usize::from_str_radix(size_line.trim(), 16)
            .map_err(|e| format!("chunked response has invalid size: {e}"))?;
        if size == 0 {
            break;
        }
        if after_size.len() < size {
            return Err("chunked response truncated".to_string());
        }
        decoded.push_str(&after_size[..size]);
        rest = &after_size[size..];
        rest = rest.strip_prefix("\r\n").unwrap_or(rest);
    }
    Ok(decoded)
}

/// The node wallet's `/transfer` endpoint signs with the node's own key. It is
/// intentionally limited to loopback APIs: exposing that endpoint remotely
/// would let anyone spend the validator account without a password.
fn validate_loopback_api_addr(addr: &str) -> Result<(), String> {
    let addr = addr.trim();
    if addr.contains("://") {
        return Err(format!("endpoint must not include a scheme: {addr:?}"));
    }
    let (host, port) = addr
        .rsplit_once(':')
        .ok_or_else(|| format!("endpoint must be host:port, got {addr:?}"))?;
    port.parse::<u16>()
        .map_err(|_| format!("endpoint port is not a number: {addr:?}"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return Err(
            "node-wallet spending is only allowed against a local node (loopback API)".to_string(),
        );
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeTransferResponse {
    pub tx_id: String,
    pub sender: String,
    pub receiver: String,
    pub amount: String,
    pub fee: String,
}

/// Build and submit a transfer from the NODE wallet via `POST /transfer`.
/// The node selects the UTXO, computes the minimum fee, signs with its own
/// validator key, and broadcasts. No desktop-wallet key is involved.
pub fn node_transfer_impl(
    recipient: String,
    amount_string: String,
) -> Result<NodeTransferResponse, String> {
    let recipient = recipient.trim().to_lowercase();
    validate_address(&recipient)?;
    let amount = parse_qnto_to_base_units(&amount_string)?;
    if amount == 0 {
        return Err("amount must be greater than zero".to_string());
    }
    let addr = api_addr();
    validate_loopback_api_addr(&addr)?;
    let body = serde_json::json!({
        "to": recipient,
        "amount": amount,
    })
    .to_string();
    let response = http_post_json("/transfer", &addr, &body)?;
    serde_json::from_str(&response)
        .map_err(|e| format!("failed to parse /transfer response: {e} — {response}"))
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeWithdrawalMax {
    pub address: String,
    pub amount: String,
    pub fee: String,
    pub utxos: usize,
}

/// Node-side `/transfer` prices a one-input/two-output transfer from a fixed
/// 300-byte state estimate (see `node.rs::transfer`). Mirror it so the UI can
/// offer a safe "largest single withdrawal" amount without submitting a probe
/// transaction.
const NODE_TRANSFER_STATE_BYTES_ESTIMATE: u128 = 300;

fn node_transfer_fee() -> u128 {
    MIN_TX_FEE_FLOOR.saturating_add(
        NODE_TRANSFER_STATE_BYTES_ESTIMATE.saturating_mul(STORAGE_FEE_RATE_PER_BYTE),
    )
}

/// Maximum amount the node wallet can move in ONE `/transfer`: the largest
/// spendable reward UTXO minus the node's fixed transfer fee. The node spends
/// exactly one UTXO per transfer, so this is intentionally not the full
/// balance.
pub fn node_max_withdrawal_impl() -> Result<NodeWithdrawalMax, String> {
    let api_addr = api_addr();
    validate_loopback_api_addr(&api_addr)?;
    let body = http_get("/mining", &api_addr)?;
    let mining: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("failed to parse /mining response: {e}"))?;
    let address = mining
        .get("reward_address")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    validate_address(&address)?;
    let utxos = fetch_utxos_for_address(&address, &api_addr)?;
    let largest = utxos
        .iter()
        .filter_map(|utxo| utxo.amount_u128().ok())
        .max()
        .ok_or_else(|| "the node wallet has no spendable reward outputs".to_string())?;
    let fee = node_transfer_fee();
    if largest <= fee {
        return Err("the largest reward output does not cover the node transfer fee".to_string());
    }
    Ok(NodeWithdrawalMax {
        address,
        amount: (largest - fee).to_string(),
        fee: fee.to_string(),
        utxos: utxos.len(),
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ClaimAirdropResponse {
    /// "claimed" | "already_claimed"
    pub status: String,
    pub tx_hash: Option<String>,
}

/// Claims the one-time testnet airdrop for `address` through the node's
/// JSON-RPC endpoint (`POST /rpc`, method `qanto_claimAirdrop`). Mirrors the
/// live e2e path exercised in this module's tests.
pub async fn claim_airdrop_impl(address: String) -> Result<ClaimAirdropResponse, String> {
    validate_address(&address)?;
    let api_addr = api_addr();
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "method": "qanto_claimAirdrop",
        "params": [address],
        "id": 1
    })
    .to_string();

    let mut stream = TcpStream::connect(&api_addr)
        .map_err(|e| format!("airdrop connect error ({api_addr}): {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(8)))
        .map_err(|e| format!("airdrop read timeout setup failed ({api_addr}): {e}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(8)))
        .map_err(|e| format!("airdrop write timeout setup failed ({api_addr}): {e}"))?;

    let request = format!(
        "POST /rpc HTTP/1.1\r\nHost: {api_addr}\r\nContent-Type: \
         application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("airdrop request write failed ({api_addr}): {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("airdrop request flush failed ({api_addr}): {e}"))?;

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| format!("airdrop response read failed ({api_addr}): {e}"))?;

    let (headers, response_body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "airdrop response missing body".to_string())?;
    if !headers.starts_with("HTTP/1.1 200") && !headers.starts_with("HTTP/1.0 200") {
        return Err(format!("airdrop request failed: {headers}"));
    }

    let value: serde_json::Value = serde_json::from_str(response_body)
        .map_err(|e| format!("airdrop response parse error: {e}"))?;

    if let Some(error) = value.get("error") {
        let code = error.get("code").and_then(|c| c.as_i64());
        let message = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("airdrop claim failed");
        if code == Some(-32001) {
            return Ok(ClaimAirdropResponse {
                status: "already_claimed".to_string(),
                tx_hash: None,
            });
        }
        return Err(message.to_string());
    }

    let tx_hash = value
        .get("result")
        .and_then(|r| r.as_str())
        .map(|s| s.to_string());

    Ok(ClaimAirdropResponse {
        status: "claimed".to_string(),
        tx_hash,
    })
}

fn fetch_utxos_for_address(address: &str, api_addr: &str) -> Result<Vec<WalletUtxo>, String> {
    let body = http_get(&format!("/utxos/{address}"), api_addr)?;
    let mut utxos: Vec<WalletUtxo> = serde_json::from_str::<HashMap<String, WalletUtxo>>(&body)
        .map_err(|e| format!("failed to parse UTXO response: {e}"))?
        .into_values()
        .collect();

    utxos.sort_by(|a, b| {
        let a_amount = a.amount_u128().unwrap_or(0);
        let b_amount = b.amount_u128().unwrap_or(0);
        b_amount
            .cmp(&a_amount)
            .then_with(|| a.tx_id.cmp(&b.tx_id))
            .then_with(|| a.output_index.cmp(&b.output_index))
    });
    Ok(utxos)
}

fn build_transfer_io(
    sender: &str,
    recipient: &str,
    amount: u128,
    fee: u128,
    utxos: &[WalletUtxo],
) -> Result<(Vec<CanonicalInput>, Vec<CanonicalOutput>), String> {
    let required = amount
        .checked_add(fee)
        .ok_or_else(|| "amount overflow".to_string())?;
    let mut selected = Vec::new();
    let mut selected_total = 0u128;

    for utxo in utxos {
        if utxo.address != sender {
            continue;
        }
        selected_total = selected_total.saturating_add(utxo.amount_u128()?);
        selected.push(CanonicalInput {
            tx_id: utxo.tx_id.clone(),
            output_index: utxo.output_index,
        });
        if selected_total >= required {
            break;
        }
    }

    if selected_total < required {
        return Err(format!(
            "insufficient funds: required {required}, available {selected_total}"
        ));
    }

    let mut outputs = vec![CanonicalOutput {
        address: recipient.to_string(),
        amount,
        homomorphic_encrypted: CanonicalHomomorphicEncrypted {
            ciphertext: Vec::new(),
            public_key: Vec::new(),
        },
    }];

    let change = selected_total.saturating_sub(required);
    if change > 0 {
        outputs.push(CanonicalOutput {
            address: sender.to_string(),
            amount: change,
            homomorphic_encrypted: CanonicalHomomorphicEncrypted {
                ciphertext: Vec::new(),
                public_key: Vec::new(),
            },
        });
    }

    Ok((selected, outputs))
}

fn tx_status_from_entry(
    entry: &qanto_rpc::server::generated::AddressTransactionEntry,
) -> &'static str {
    if entry.in_mempool {
        "pending"
    } else if entry.is_finalized {
        "finalized"
    } else if entry.confirmations > 0 {
        "confirmed"
    } else {
        "pending"
    }
}

fn tx_record_from_entry(
    entry: qanto_rpc::server::generated::AddressTransactionEntry,
) -> Option<TxRecord> {
    let status = tx_status_from_entry(&entry).to_string();
    let tx = entry.transaction?;
    Some(TxRecord {
        tx_hash: tx.id,
        sender: tx.sender,
        receiver: tx.receiver,
        amount_base_units: tx.amount,
        block_timestamp: entry.block_timestamp,
        confirmations: entry.confirmations,
        is_finalized: entry.is_finalized,
        in_mempool: entry.in_mempool,
        status,
    })
}

pub async fn send_transaction_impl(
    app: &tauri::AppHandle<impl tauri::Runtime>,
    state: &WalletSessionState,
    recipient: String,
    amount_string: String,
    password: String,
) -> Result<SendTransactionResponse, String> {
    validate_address(&recipient)?;

    let sender = match unlock_wallet_impl(app, state, &password).await {
        Ok(addr) => addr,
        Err(e) => {
            record_failed_unlock(state).await;
            return Err(e);
        }
    };

    let material = get_key_material(state)
        .await
        .ok_or_else(|| "wallet is locked".to_string())?;

    if material.address != sender {
        return Err("wallet state mismatch".to_string());
    }
    validate_unlocked_identity(&material)?;

    let amount_u128 = parse_qnto_to_base_units(&amount_string)?;
    if amount_u128 == 0 {
        return Err("amount must be greater than zero".to_string());
    }
    let amount_base_units = amount_u128.to_string();
    let timestamp = now_unix_seconds();
    let api_addr = api_addr();
    let wallet_utxos = fetch_utxos_for_address(&sender, &api_addr)?;

    // Node-consistent fee: the required fee is a deterministic function of
    // the final inputs/outputs (floor + storage over priced state bytes).
    // Start from the NO-CHANGE shape (1 output): the fee only grows when the
    // selection creates change, and starting low is what makes an exact
    // "send max" converge instead of failing on a fee that is too high for
    // the balance. The contribution per extra input/output is a few thousand
    // base units, so this converges immediately for real transfers.
    let mut fee = transfer_required_fee(1, 1);
    let (inputs, outputs) = {
        let mut built = None;
        for _ in 0..8 {
            let io = build_transfer_io(&sender, &recipient, amount_u128, fee, &wallet_utxos)?;
            let required = transfer_required_fee(io.0.len(), io.1.len());
            if required == fee {
                built = Some(io);
                break;
            }
            fee = required;
        }
        built.ok_or_else(|| "fee selection failed to converge with available UTXOs".to_string())?
    };

    let (tx_hash, signing_payload) = build_transfer_signing_payload(
        sender.clone(),
        recipient.clone(),
        amount_u128,
        fee,
        timestamp,
        inputs.clone(),
        outputs.clone(),
    )?;
    let payload_bytes = canonical_serialize(&signing_payload)?;

    let pq_sk = QantoPQPrivateKey::from_bytes(&material.dilithium3_secret_key)
        .map_err(|_| "invalid native PQ secret key".to_string())?;
    // Qanto-native ML-DSA-65 signing (pure-Rust dilithium-rs, empty context) —
    // MUST match the node's native verify path. The keystore already stores
    // the native 4032-byte key; signing with the external pqcrypto dilithium3
    // produced signatures the node rejected ("Invalid transaction signature").
    let pq_sig = pq_sk
        .sign(&payload_bytes)
        .map_err(|e| format!("native PQ signing failed: {e}"))?;

    let mut metadata = HashMap::new();
    metadata.insert("transaction_kind".to_string(), "TRANSFER".to_string());

    let tx = qanto_rpc::server::generated::Transaction {
        id: tx_hash.clone(),
        sender: sender.clone(),
        receiver: recipient.clone(),
        amount: amount_base_units.clone(),
        fee: fee.to_string(),
        gas_limit: DEFAULT_GAS_LIMIT,
        gas_used: 0,
        gas_price: DEFAULT_GAS_PRICE.to_string(),
        priority_fee: DEFAULT_PRIORITY_FEE.to_string(),
        inputs: inputs
            .into_iter()
            .map(|input| qanto_rpc::server::generated::Input {
                tx_id: input.tx_id,
                output_index: input.output_index,
            })
            .collect(),
        outputs: outputs
            .into_iter()
            .map(|output| qanto_rpc::server::generated::Output {
                address: output.address,
                amount: output.amount.to_string(),
                homomorphic_encrypted: None,
            })
            .collect(),
        timestamp,
        metadata,
        signature: Some(qanto_rpc::server::generated::QuantumResistantSignature {
            signer_public_key: material.dilithium3_public_key.clone(),
            signature: pq_sig.as_bytes().to_vec(),
        }),
        fee_breakdown: None,
        chain_id: WALLET_NETWORK_CHAIN_ID,
    };

    let rpc_addr =
        std::env::var("QANTO_RPC_ADDR").unwrap_or_else(|_| "127.0.0.1:50051".to_string());
    let endpoint = format!("http://{rpc_addr}");
    let mut client = timeout(
        Duration::from_secs(3),
        qanto_rpc::server::generated::qanto_rpc_client::QantoRpcClient::connect(endpoint.clone()),
    )
    .await
    .map_err(|_| format!("RPC connect timeout ({rpc_addr})"))?
    .map_err(|e| format!("RPC connect error ({rpc_addr}): {e}"))?;

    let req = qanto_rpc::server::generated::SubmitTransactionRequest {
        transaction: Some(tx),
    };
    let resp = timeout(Duration::from_secs(5), client.submit_transaction(req))
        .await
        .map_err(|_| format!("RPC request timeout ({rpc_addr})"))?
        .map_err(|status| format!("RPC error: {}", status.message()))?
        .into_inner();

    if !resp.accepted {
        return Err(format!("transaction rejected: {}", resp.message));
    }

    Ok(SendTransactionResponse {
        tx_hash,
        fee: fee.to_string(),
    })
}

/// Exact maximum the desktop wallet can send right now: every spendable UTXO
/// minus the fee for a one-output transaction. The send path solves the same
/// fee fixpoint, so the resulting transfer consumes all inputs and creates no
/// change output.
pub async fn max_send_amount_impl(state: &WalletSessionState) -> Result<MaxSendResponse, String> {
    let material = get_key_material(state)
        .await
        .ok_or_else(|| "wallet is locked".to_string())?;
    let api_addr = api_addr();
    let utxos = fetch_utxos_for_address(&material.address, &api_addr)?;
    if utxos.is_empty() {
        return Err("no spendable outputs for this address".to_string());
    }
    let mut total = 0u128;
    for utxo in &utxos {
        total = total
            .checked_add(utxo.amount_u128()?)
            .ok_or_else(|| "balance overflow".to_string())?;
    }
    let fee = transfer_required_fee(utxos.len(), 1);
    if total <= fee {
        return Err("balance does not cover the network fee".to_string());
    }
    Ok(MaxSendResponse {
        amount: (total - fee).to_string(),
        fee: fee.to_string(),
    })
}

pub async fn get_transaction_history_impl(
    _app: &tauri::AppHandle<impl tauri::Runtime>,
    address: String,
    page: Option<u32>,
    page_size: Option<u32>,
) -> Result<TxHistoryResponse, String> {
    validate_address(&address)?;
    let page = page.unwrap_or(1).max(1);
    let page_size = page_size.unwrap_or(20).clamp(5, 100);

    let rpc_addr =
        std::env::var("QANTO_RPC_ADDR").unwrap_or_else(|_| "127.0.0.1:50051".to_string());
    let endpoint = format!("http://{rpc_addr}");

    let mut last_err: Option<String> = None;
    for attempt in 0..2u32 {
        let mut client = match timeout(
            Duration::from_secs(3),
            qanto_rpc::server::generated::qanto_rpc_client::QantoRpcClient::connect(
                endpoint.clone(),
            ),
        )
        .await
        {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                last_err = Some(format!("RPC connect error ({rpc_addr}): {e}"));
                if attempt == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
                continue;
            }
            Err(_) => {
                last_err = Some(format!("RPC connect timeout ({rpc_addr})"));
                if attempt == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
                continue;
            }
        };

        let req = qanto_rpc::server::generated::GetTransactionsByAddressRequest {
            address: address.clone(),
            page,
            page_size,
        };

        let resp = match timeout(
            Duration::from_secs(6),
            client.get_transactions_by_address(req),
        )
        .await
        {
            Ok(Ok(r)) => r.into_inner(),
            Ok(Err(status)) => {
                last_err = Some(format!("RPC error: {}", status.message()));
                if attempt == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
                continue;
            }
            Err(_) => {
                last_err = Some(format!("RPC request timeout ({rpc_addr})"));
                if attempt == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(350)).await;
                continue;
            }
        };

        let mut items: Vec<TxRecord> = Vec::with_capacity(resp.transactions.len());
        for entry in resp.transactions {
            if let Some(record) = tx_record_from_entry(entry) {
                items.push(record);
            }
        }

        let total = resp.total;
        let has_more = (page as u64).saturating_mul(page_size as u64) < total;
        return Ok(TxHistoryResponse {
            items,
            page,
            page_size,
            has_more,
        });
    }

    Err(last_err.unwrap_or_else(|| "transaction history query failed".to_string()))
}

pub async fn subscribe_transactions_impl(
    window: tauri::Window,
    subscriptions: &TxSubscriptionState,
    address: String,
) -> Result<(), String> {
    validate_address(&address)?;

    let window_key = window.label().to_string();
    if let Some(existing) = subscriptions
        .tasks
        .lock()
        .map_err(|_| "subscription lock poisoned".to_string())?
        .remove(&window_key)
    {
        existing.abort();
    }

    let window_for_task = window.clone();
    let address_for_task = address.clone();
    let handle = tokio::spawn(async move {
        let rpc_addr =
            std::env::var("QANTO_RPC_ADDR").unwrap_or_else(|_| "127.0.0.1:50051".to_string());
        let endpoint = format!("http://{rpc_addr}");

        loop {
            let mut client = match timeout(
                Duration::from_secs(3),
                qanto_rpc::server::generated::qanto_rpc_client::QantoRpcClient::connect(
                    endpoint.clone(),
                ),
            )
            .await
            {
                Ok(Ok(client)) => client,
                Ok(Err(_)) | Err(_) => {
                    tokio::time::sleep(Duration::from_millis(750)).await;
                    continue;
                }
            };

            let request = qanto_rpc::server::generated::SubscribeTransactionsRequest {
                address: address_for_task.clone(),
                include_mempool: true,
                include_confirmed: true,
                include_finalized: true,
            };

            let response = match timeout(
                Duration::from_secs(5),
                client.subscribe_transactions_by_address(request),
            )
            .await
            {
                Ok(Ok(response)) => response.into_inner(),
                Ok(Err(_)) | Err(_) => {
                    tokio::time::sleep(Duration::from_millis(750)).await;
                    continue;
                }
            };

            let mut stream = response;
            loop {
                match stream.message().await {
                    Ok(Some(entry)) => {
                        if let Some(record) = tx_record_from_entry(entry) {
                            let _ = window_for_task.emit("tx-update", &record);
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }

            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });

    subscriptions
        .tasks
        .lock()
        .map_err(|_| "subscription lock poisoned".to_string())?
        .insert(window_key, handle);

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        io::{Read, Write},
        net::TcpStream,
        path::PathBuf,
    };

    use qanto_core::{
        protocol_identity::account_address_v2, qanto_native_crypto::QantoPQPrivateKey,
    };
    use rand::{rngs::StdRng, SeedableRng};
    use serde_json::Value;
    use tauri::test::mock_app;
    use tokio::time::sleep;

    use super::*;
    use crate::{
        app::get_wallet_balance,
        keystore::{
            create_wallet_impl, export_mnemonic_impl, has_wallet_impl, keystore_path,
            unlock_wallet_impl,
        },
    };

    // Live-testnet endpoints: overridable so the sweep can point at any
    // running fleet node (e.g. Scripts/testnet fleet on 8181/51051); the
    // defaults match the single-node local testnet (8081/50051).
    const LIVE_RPC_ADDR_DEFAULT: &str = "127.0.0.1:50051";
    const LIVE_API_ADDR_DEFAULT: &str = "127.0.0.1:8081";
    fn live_rpc_addr() -> String {
        std::env::var("QANTO_TEST_RPC_ADDR").unwrap_or_else(|_| LIVE_RPC_ADDR_DEFAULT.to_string())
    }
    fn live_api_addr() -> String {
        std::env::var("QANTO_TEST_API_ADDR").unwrap_or_else(|_| LIVE_API_ADDR_DEFAULT.to_string())
    }
    const TEST_PASSWORD: &str = "Qanto#E2E123";
    const AIRDROP_BASE_UNITS: u128 = 100_000_000_000;
    const SEND_BASE_UNITS: u128 = 5_000_000_000;

    fn remove_test_keystore<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
        if let Ok(path) = keystore_path(app) {
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => panic!(
                    "test keystore cleanup failed to remove {}: {err}",
                    path.display()
                ),
            }
            if let Some(parent) = path.parent() {
                let _ = fs::remove_dir_all(parent);
            }
            assert!(
                !path.exists(),
                "test keystore cleanup must remove {}",
                path.display()
            );
        }
    }

    fn live_test_data_dir() -> PathBuf {
        std::env::temp_dir().join("qanto-wallet-live-e2e")
    }

    fn deterministic_recipient_address() -> String {
        let mut rng = StdRng::from_seed([0xA5; 32]);
        let private_key = QantoPQPrivateKey::generate(&mut rng);
        let public_key = private_key.public_key();
        account_address_v2(WALLET_NETWORK_CHAIN_ID, public_key.as_bytes())
            .expect("deterministic recipient identity")
    }

    #[test]
    fn native_transaction_addresses_are_canonical_protocol_identities() {
        let address = deterministic_recipient_address();
        validate_address(&address).expect("derived account identity");
        assert!(validate_address(&address.to_uppercase()).is_err());
    }

    #[test]
    fn node_wallet_spending_is_loopback_only() {
        assert!(validate_loopback_api_addr("127.0.0.1:8181").is_ok());
        assert!(validate_loopback_api_addr("localhost:8181").is_ok());
        assert!(validate_loopback_api_addr("[::1]:8181").is_ok());
        assert!(validate_loopback_api_addr("10.0.0.5:8181").is_err());
        assert!(validate_loopback_api_addr("example.com:8181").is_err());
        assert!(validate_loopback_api_addr("http://127.0.0.1:8181").is_err());
    }

    fn jsonrpc_post(method: &str, address: &str) -> Result<Value, String> {
        let api_addr = live_api_addr();
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": [address],
            "id": 1
        })
        .to_string();

        let mut stream =
            TcpStream::connect(&api_addr).map_err(|e| format!("jsonrpc connect error: {e}"))?;
        stream
            .write_all(
                format!(
                    "POST /rpc HTTP/1.1\r\nHost: {api_addr}\r\nContent-Type: \
                     application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .as_bytes(),
            )
            .map_err(|e| format!("jsonrpc write error: {e}"))?;
        stream
            .flush()
            .map_err(|e| format!("jsonrpc flush error: {e}"))?;

        let mut response = String::new();
        stream
            .read_to_string(&mut response)
            .map_err(|e| format!("jsonrpc read error: {e}"))?;

        let (_, body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| "jsonrpc response missing body".to_string())?;
        serde_json::from_str(body).map_err(|e| format!("jsonrpc parse error: {e}"))
    }

    async fn wait_for_confirmed_balance(
        address: &str,
        min_confirmed: u128,
    ) -> Result<crate::app::WalletBalanceResponse, String> {
        let mut last_seen = String::new();
        for _ in 0..30 {
            let balance = get_wallet_balance(address.to_string()).await?;
            last_seen = balance.balance.clone();
            let confirmed = balance
                .balance
                .parse::<u128>()
                .map_err(|e| format!("balance parse error: {e}"))?;
            if confirmed >= min_confirmed {
                return Ok(balance);
            }
            sleep(Duration::from_secs(1)).await;
        }
        Err(format!(
            "timed out waiting for confirmed balance >= {min_confirmed}, last_seen={last_seen}"
        ))
    }

    async fn wait_for_transaction(
        app: &tauri::AppHandle<impl tauri::Runtime>,
        address: &str,
        tx_hash: &str,
    ) -> Result<TxRecord, String> {
        for _ in 0..120 {
            let history =
                get_transaction_history_impl(app, address.to_string(), Some(1), Some(20)).await?;
            if let Some(record) = history
                .items
                .into_iter()
                .find(|item| item.tx_hash == tx_hash)
            {
                if !record.in_mempool {
                    return Ok(record);
                }
            }
            sleep(Duration::from_secs(1)).await;
        }
        Err(format!(
            "timed out waiting for transaction {tx_hash} on address {address}"
        ))
    }

    /// Full wallet command lifecycle against the real impls with an isolated
    /// app-data dir and no live node: every security boundary (wrong
    /// password, export, send, history) must fail closed.
    ///
    /// Env discipline: QANTO_APP_DATA_DIR is process-global and the keystore
    /// tests serialize on their own APP_DATA_ENV_LOCK — a second lock would
    /// still race, so this test grabs THAT lock via its pub(test) accessor.
    #[tokio::test(flavor = "multi_thread")]
    async fn wallet_lifecycle_commands_fail_closed_without_node() {
        // Unique per-run data dir: never share with the keystore tests'
        // qip001 dir (two tests writing one keystore.json race and corrupt).
        let dir =
            std::env::temp_dir().join(format!("qanto-wallet-lifecycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("lifecycle data dir must be creatable");
        let _env_lock = crate::keystore::test_app_data_env_lock().await;
        std::env::set_var("QANTO_RPC_ADDR", "127.0.0.1:1"); // nothing listens here
        std::env::set_var("QANTO_APP_DATA_DIR", &dir);

        let app = mock_app();
        let app_handle = app.handle();
        remove_test_keystore(app_handle);

        let session = WalletSessionState::default();

        // 1. Fresh keystore: no wallet.
        assert!(
            !has_wallet_impl(app_handle)
                .await
                .expect("has_wallet query must work"),
            "fresh keystore must report no wallet"
        );

        // 2. Create wallet: address is a 64-hex protocol identity.
        let created = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("wallet creation must work");
        assert_eq!(created.len(), 64, "wallet address must be 64 hex chars");

        // 3. Keystore now reports the wallet.
        assert!(
            has_wallet_impl(app_handle)
                .await
                .expect("has_wallet query must work"),
            "keystore must report the created wallet"
        );

        // 4. Unlock with the correct password: returns the same address.
        let unlocked = unlock_wallet_impl(app_handle, &session, TEST_PASSWORD)
            .await
            .expect("unlock with correct password must work");
        assert_eq!(unlocked, created, "unlock must return the created address");

        // 5. Unlock with a wrong password: fail-closed.
        let wrong = unlock_wallet_impl(app_handle, &session, "Definitely#Wrong999").await;
        assert!(wrong.is_err(), "wrong password must be rejected");

        // 6. Export mnemonic with the correct password: 24 BIP-39 words.
        let mnemonic = export_mnemonic_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("mnemonic export with correct password must work");
        assert_eq!(
            mnemonic.split_whitespace().count(),
            24,
            "mnemonic must be 24 words"
        );

        // 7. Export mnemonic with a wrong password: fail-closed.
        let wrong_export = export_mnemonic_impl(app_handle, "Definitely#Wrong999").await;
        assert!(
            wrong_export.is_err(),
            "wrong-password export must be rejected"
        );

        // 8. Send with no node reachable: fail-closed error, no panic.
        let send = send_transaction_impl(
            app_handle,
            &session,
            deterministic_recipient_address(),
            "1.0".to_string(),
            TEST_PASSWORD.to_string(),
        )
        .await;
        assert!(send.is_err(), "send without a node must fail closed");

        // 9. History with no node reachable: fail-closed error, not silent [].
        let history = get_transaction_history_impl(app_handle, created, None, None).await;
        assert!(history.is_err(), "history without a node must fail closed");
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires a running local QANTO testnet on 127.0.0.1:50051 and 127.0.0.1:8081"]
    async fn wallet_live_airdrop_send_history_e2e() {
        // Env lock shared with keystore tests: same process-global var.
        let _env_lock = crate::keystore::test_app_data_env_lock().await;
        std::env::set_var("QANTO_RPC_ADDR", live_rpc_addr());
        std::env::set_var("QANTO_API_ADDR", live_api_addr());
        std::env::set_var("QANTO_APP_DATA_DIR", live_test_data_dir());

        let app = mock_app();
        let app_handle = app.handle();
        remove_test_keystore(app_handle);

        let session = WalletSessionState::default();
        let recipient = deterministic_recipient_address();

        let recipient_before = get_wallet_balance(recipient.clone())
            .await
            .expect("recipient initial balance query should work");
        let recipient_before_confirmed = recipient_before
            .balance
            .parse::<u128>()
            .expect("recipient initial balance should parse");

        let sender = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("wallet should be created");
        assert_eq!(sender.len(), 64, "wallet address must remain 64 hex chars");

        let sender_initial = get_wallet_balance(sender.clone())
            .await
            .expect("sender initial balance query should work");
        assert_eq!(sender_initial.balance, "0");

        let airdrop_response =
            jsonrpc_post("qanto_claimAirdrop", &sender).expect("airdrop JSON-RPC should succeed");
        assert!(
            airdrop_response.get("error").is_none(),
            "airdrop returned error payload: {airdrop_response}"
        );

        let funded_balance = wait_for_confirmed_balance(&sender, AIRDROP_BASE_UNITS)
            .await
            .expect("sender should receive airdrop funds");
        assert_eq!(
            funded_balance
                .balance
                .parse::<u128>()
                .expect("funded sender balance should parse"),
            AIRDROP_BASE_UNITS
        );

        let send_response = send_transaction_impl(
            app_handle,
            &session,
            recipient.clone(),
            "5".to_string(),
            TEST_PASSWORD.to_string(),
        )
        .await
        .expect("wallet should send a signed transfer");
        assert_eq!(
            send_response.tx_hash.len(),
            64,
            "tx hash must remain 64 hex chars"
        );

        let sender_tx = wait_for_transaction(app_handle, &sender, &send_response.tx_hash)
            .await
            .expect("sender history should contain confirmed transaction");
        assert_eq!(sender_tx.sender, sender);
        assert_eq!(sender_tx.receiver, recipient);
        assert_eq!(sender_tx.amount_base_units, SEND_BASE_UNITS.to_string());
        assert!(!sender_tx.in_mempool, "sender tx should exit mempool");

        let recipient_tx = wait_for_transaction(app_handle, &recipient, &send_response.tx_hash)
            .await
            .expect("recipient history should contain confirmed transaction");
        assert_eq!(recipient_tx.sender, sender_tx.sender);
        assert_eq!(recipient_tx.receiver, sender_tx.receiver);
        assert_eq!(recipient_tx.amount_base_units, SEND_BASE_UNITS.to_string());

        let sender_after = get_wallet_balance(sender_tx.sender.clone())
            .await
            .expect("sender post-send balance query should work");
        let sender_after_confirmed = sender_after
            .balance
            .parse::<u128>()
            .expect("sender post-send balance should parse");
        assert_eq!(
            sender_after_confirmed,
            AIRDROP_BASE_UNITS - SEND_BASE_UNITS - transfer_required_fee(1, 2),
            "sender confirmed balance should reflect outgoing transfer + fee"
        );

        let recipient_after =
            wait_for_confirmed_balance(&recipient, recipient_before_confirmed + SEND_BASE_UNITS)
                .await
                .expect("recipient confirmed balance should include transferred funds");
        let recipient_after_confirmed = recipient_after
            .balance
            .parse::<u128>()
            .expect("recipient post-send balance should parse");
        assert_eq!(
            recipient_after_confirmed,
            recipient_before_confirmed + SEND_BASE_UNITS,
            "recipient confirmed balance should reflect incoming transfer"
        );

        remove_test_keystore(app_handle);
        std::env::remove_var("QANTO_APP_DATA_DIR");
    }

    #[tokio::test]
    #[ignore]
    async fn wallet_live_claim_airdrop_status() {
        // Env lock shared with the other live tests: same process-global vars
        // and the same on-disk test keystore.
        let _env_lock = crate::keystore::test_app_data_env_lock().await;
        std::env::set_var("QANTO_RPC_ADDR", live_rpc_addr());
        std::env::set_var("QANTO_API_ADDR", live_api_addr());
        std::env::set_var("QANTO_APP_DATA_DIR", live_test_data_dir());

        let app = mock_app();
        let app_handle = app.handle();
        remove_test_keystore(app_handle);

        let address = create_wallet_impl(app_handle, TEST_PASSWORD)
            .await
            .expect("wallet should be created");

        let first = claim_airdrop_impl(address.clone())
            .await
            .expect("first airdrop claim should succeed");
        assert_eq!(
            first.status, "claimed",
            "fresh test wallet must receive the airdrop"
        );
        assert!(
            first
                .tx_hash
                .as_deref()
                .is_some_and(|h| h.starts_with("0x")),
            "claimed airdrop must return a tx hash, got {:?}",
            first.tx_hash
        );

        let second = claim_airdrop_impl(address.clone())
            .await
            .expect("repeat claim must not error at the transport layer");
        assert_eq!(
            second.status, "already_claimed",
            "second claim for the same address must be reported as already claimed"
        );

        let funded = wait_for_confirmed_balance(&address, AIRDROP_BASE_UNITS)
            .await
            .expect("airdrop funds should confirm");
        assert_eq!(
            funded
                .balance
                .parse::<u128>()
                .expect("funded balance should parse"),
            AIRDROP_BASE_UNITS
        );

        remove_test_keystore(app_handle);
        std::env::remove_var("QANTO_APP_DATA_DIR");
    }
}
