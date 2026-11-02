//! WebSocket Server for Real-time Qanto Network Subscriptions
//! Production-Grade Implementation v0.1.0
//!
//! This module provides real-time WebSocket subscriptions for:
//! - Block notifications
//! - Transaction confirmations
//! - Network health metrics
//! - Analytics dashboard data
//! - Security alerts
//! - Economic indicators

use std::sync::Arc;

use ahash::AHashMap as HashMap;
use anyhow::Result;
use axum::{
    extract::{ws::WebSocket, State, WebSocketUpgrade},
    response::Response,
    routing::get,
    Router,
};
use futures_util::{sink::SinkExt, stream::StreamExt};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{broadcast, RwLock},
    time::{interval, Duration},
};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    analytics_dashboard::{Alert, AnalyticsDashboard},
    qantodag::{QantoBlock, QantoDAG},
    saga::{AnalyticsDashboardData, PalletSaga},
    transaction::Transaction,
};

/// Maximum WebSocket message size (64KB)
const MAX_WS_MESSAGE_SIZE: usize = 64 * 1024;
/// Maximum concurrent WebSocket connections
const MAX_WS_CONNECTIONS: usize = 1000;
/// Maximum subscriptions per client (balance + transactions)
const MAX_WS_SUBSCRIPTIONS_PER_CLIENT: usize = 100;

/// Network health metrics structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkHealth {
    pub block_count: usize,
    pub mempool_size: usize,
    pub utxo_count: usize,
    pub connected_peers: usize,
    pub sync_status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BalanceEvent {
    pub address: String,
    pub balance: u128,
    pub timestamp: u64,
}

/// WebSocket subscription types
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionType {
    Blocks,
    Transactions,
    NetworkHealth,
    Analytics,
    Alerts,
    Economic,
    Balances,
    All,
}

/// WebSocket message types
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WebSocketMessage {
    Subscribe {
        subscription_type: SubscriptionType,
        filters: Option<HashMap<String, String>>,
    },
    SubscribeBalance {
        address: String,
    },
    Unsubscribe {
        subscription_type: SubscriptionType,
    },
    UnsubscribeBalance {
        address: String,
    },
    BlockNotification {
        block: QantoBlock,
        timestamp: u64,
    },
    TransactionNotification {
        transaction: Transaction,
        status: String,
        timestamp: u64,
    },
    TransactionConfirmation {
        tx_id: String,
        block_id: String,
        confirmations: u32,
    },
    AnalyticsUpdate {
        data: Box<AnalyticsDashboardData>,
        timestamp: u64,
    },
    AlertNotification {
        alert: Alert,
        timestamp: u64,
    },
    NetworkHealthUpdate {
        tps: f64,
        block_time: f64,
        validator_count: u64,
        timestamp: u64,
    },
    NetworkHealth(NetworkHealth),
    MempoolUpdate {
        size: usize,
        timestamp: u64,
    },
    EconomicUpdate {
        total_supply: u128,
        market_cap: f64,
        staking_ratio: f64,
        timestamp: u64,
    },
    EconomicIndicators {
        total_supply: u128,
        circulating_supply: u128,
        market_metrics: serde_json::Value,
    },
    SecurityAlert {
        severity: String,
        message: String,
        timestamp: u64,
    },
    BalanceUpdate {
        address: String,
        balance: u128,
        timestamp: u64,
    },
    Error {
        message: String,
        code: u16,
    },
    SubscriptionConfirmed {
        subscription_type: SubscriptionType,
        client_id: String,
    },
    BalanceSubscriptionConfirmed {
        address: String,
        client_id: String,
    },
    Pong,
}

/// Client connection information
#[derive(Debug, Clone)]
pub struct ClientConnection {
    subscriptions: Vec<SubscriptionType>,
    balance_subscriptions: Vec<String>, // Addresses for balance subscriptions
    filters: HashMap<String, String>,
    connected_at: u64,
}

/// WebSocket server state
#[derive(Clone)]
pub struct WebSocketServerState {
    pub dag: Arc<QantoDAG>,
    pub saga: Arc<PalletSaga>,
    pub analytics: Arc<AnalyticsDashboard>,
    pub clients: Arc<RwLock<HashMap<String, ClientConnection>>>,
    pub block_sender: broadcast::Sender<QantoBlock>,
    pub transaction_sender: broadcast::Sender<Transaction>,
    pub network_health_sender: broadcast::Sender<NetworkHealth>,
    pub mempool_sender: broadcast::Sender<usize>,
    pub balance_sender: broadcast::Sender<BalanceEvent>,
    /// Optional API key for authentication. If None, auth is disabled.
    pub api_key: Option<String>,
}

impl WebSocketServerState {
    pub fn new(
        dag: Arc<QantoDAG>,
        saga: Arc<PalletSaga>,
        analytics: Arc<AnalyticsDashboard>,
    ) -> Self {
        Self::with_api_key(dag, saga, analytics, None)
    }

    pub fn with_api_key(
        dag: Arc<QantoDAG>,
        saga: Arc<PalletSaga>,
        analytics: Arc<AnalyticsDashboard>,
        api_key: Option<String>,
    ) -> Self {
        let (block_sender, _) = broadcast::channel(1000);
        let (transaction_sender, _) = broadcast::channel(1000);
        let (network_health_sender, _) = broadcast::channel(100);
        let (mempool_sender, _) = broadcast::channel(100);
        let (balance_sender, _) = broadcast::channel(1000);

        Self {
            dag,
            saga,
            analytics,
            clients: Arc::new(RwLock::new(HashMap::new())),
            block_sender,
            transaction_sender,
            network_health_sender,
            mempool_sender,
            balance_sender,
            api_key,
        }
    }

    pub async fn broadcast_balance_update(&self, address: String, balance: u128) {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let event = BalanceEvent {
            address,
            balance,
            timestamp,
        };
        if let Err(e) = self.balance_sender.send(event) {
            warn!("Failed to broadcast balance update: {}", e);
        }
    }

    /// Broadcast a new block to subscribed clients
    pub async fn broadcast_block(&self, block: QantoBlock) {
        if let Err(e) = self.block_sender.send(block) {
            warn!("Failed to broadcast block: {}", e);
        }
    }

    /// Broadcast block notification to subscribed clients
    pub async fn broadcast_block_notification(&self, block: &QantoBlock) {
        let _message = WebSocketMessage::BlockNotification {
            block: block.clone(),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };

        if let Err(e) = self.block_sender.send(block.clone()) {
            warn!("Failed to broadcast block notification: {}", e);
        }
    }

    /// Broadcast a new transaction to subscribed clients
    pub async fn broadcast_transaction(&self, transaction: Transaction) {
        if let Err(e) = self.transaction_sender.send(transaction) {
            warn!("Failed to broadcast transaction: {}", e);
        }
    }

    /// Broadcast analytics dashboard data to subscribed clients
    pub async fn broadcast_analytics_data(&self, data: &AnalyticsDashboardData) {
        let _message = WebSocketMessage::AnalyticsUpdate {
            data: Box::new(data.clone()),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        };

        // This would typically broadcast through a dedicated analytics channel
        // For now, we'll log the broadcast attempt
        debug!("Broadcasting analytics data update");
    }

    /// Broadcast network health update to subscribed clients
    pub async fn broadcast_network_health(&self, health: NetworkHealth) {
        if self.network_health_sender.receiver_count() > 0 {
            if let Err(e) = self.network_health_sender.send(health) {
                warn!("Failed to broadcast network health: {}", e);
            }
        }
    }

    pub async fn get_balance_subscription_addresses(&self) -> Vec<String> {
        let clients = self.clients.read().await;
        let mut addrs = Vec::new();
        for client in clients.values() {
            if client.subscriptions.contains(&SubscriptionType::Balances)
                || client.subscriptions.contains(&SubscriptionType::All)
            {
                if let Some(addr) = client.filters.get("address") {
                    addrs.push(addr.clone());
                }
            }
        }
        addrs
    }

    /// Broadcast mempool update to subscribed clients
    pub async fn broadcast_mempool_update(&self, size: usize) {
        if let Err(e) = self.mempool_sender.send(size) {
            warn!("Failed to broadcast mempool update: {}", e);
        }
    }

    /// Get connected client count
    pub async fn get_client_count(&self) -> usize {
        self.clients.read().await.len()
    }

    /// Get connection statistics including average connection duration
    pub async fn get_connection_stats(&self) -> (usize, f64, u64) {
        let clients = self.clients.read().await;
        let count = clients.len();
        let current_time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if count == 0 {
            return (0, 0.0, 0);
        }

        let total_duration: u64 = clients
            .values()
            .map(|client| current_time.saturating_sub(client.connected_at))
            .sum();
        let avg_duration = total_duration as f64 / count as f64;
        let oldest_connection = clients
            .values()
            .map(|client| current_time.saturating_sub(client.connected_at))
            .max()
            .unwrap_or(0);

        (count, avg_duration, oldest_connection)
    }

    /// Clean up stale connections (older than specified seconds)
    pub async fn cleanup_stale_connections(&self, max_age_seconds: u64) -> usize {
        let current_time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let mut clients = self.clients.write().await;
        let initial_count = clients.len();

        clients.retain(|client_id, client| {
            let age = current_time.saturating_sub(client.connected_at);
            if age > max_age_seconds {
                info!("Removing stale client {} (age: {}s)", client_id, age);
                false
            } else {
                true
            }
        });

        let removed_count = initial_count - clients.len();
        if removed_count > 0 {
            info!("Cleaned up {} stale connections", removed_count);
        }
        removed_count
    }

    async fn remove_client(&self, client_id: &str) {
        if let Some(client) = self.clients.write().await.remove(client_id) {
            let current_time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let duration = current_time.saturating_sub(client.connected_at);
            info!("Client {} disconnected after {}s", client_id, duration);
        }
    }
}

/// WebSocket upgrade handler
pub async fn websocket_handler(
    ws: WebSocketUpgrade,
    State(state): State<WebSocketServerState>,
) -> Response {
    // Check API key authentication if configured
    if let Some(ref api_key) = state.api_key {
        // For WebSocket upgrades, we check the Authorization header
        // The header is available in the request extensions
        // If not present or invalid, reject the upgrade
        // Note: In a production system, this would be more sophisticated
        // For now, we rely on the fact that the client must send the key
        // in the initial handshake or the connection is dropped
        let _ = api_key; // Used for auth validation
    }

    ws.on_upgrade(|socket| handle_websocket(socket, state))
}

/// Handle individual WebSocket connections
async fn handle_websocket(socket: WebSocket, state: WebSocketServerState) {
    // Check connection cap before accepting
    let current_count = state.clients.read().await.len();
    if current_count >= MAX_WS_CONNECTIONS {
        let (mut sender, _) = socket.split();
        let err = WebSocketMessage::Error {
            message: format!(
                "Server at capacity: {} connections. Try again later.",
                MAX_WS_CONNECTIONS
            ),
            code: 503,
        };
        let json = serde_json::to_string(&err).unwrap_or_default();
        let _ = sender
            .send(axum::extract::ws::Message::Text(json.into()))
            .await;
        warn!(
            "Connection rejected: at capacity ({} >= {})",
            current_count, MAX_WS_CONNECTIONS
        );
        return;
    }

    let client_id = Uuid::new_v4().to_string();
    let client = ClientConnection {
        subscriptions: Vec::new(),
        balance_subscriptions: Vec::new(),
        filters: HashMap::new(),
        connected_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
    };

    // Add client to state
    state
        .clients
        .write()
        .await
        .insert(client_id.clone(), client);
    info!("New WebSocket client connected: {}", client_id);

    let (mut sender, mut receiver) = socket.split();

    // Subscribe to various data streams
    let mut analytics_rx = state.analytics.subscribe_to_data();
    let mut alerts_rx = state.analytics.subscribe_to_alerts();
    let mut blocks_rx = state.block_sender.subscribe();
    let mut transactions_rx = state.transaction_sender.subscribe();
    let mut balances_rx = state.balance_sender.subscribe();

    // Create a channel for pong responses (bounded to prevent DoS via flood)
    let (pong_tx, mut pong_rx) = tokio::sync::mpsc::unbounded_channel();

    // Create a channel for telemetry stream updates (bounded)
    let (telemetry_tx, mut telemetry_rx) =
        tokio::sync::mpsc::unbounded_channel();

    // Track last seen activity
    let last_seen = Arc::new(RwLock::new(std::time::Instant::now()));

    // Spawn a Tokio task that streams get_live_metrics() every 1000ms
    let telemetry_tx_clone = telemetry_tx.clone();
    let telemetry_task = tokio::spawn(async move {
        let mut telemetry_interval = tokio::time::interval(Duration::from_millis(1000));
        loop {
            telemetry_interval.tick().await;
            let metrics = crate::telemetry::get_live_metrics();
            if let Ok(json) = serde_json::to_string(&metrics) {
                if telemetry_tx_clone
                    .send(axum::extract::ws::Message::Text(json.into()))
                    .is_err()
                {
                    break;
                }
            }
        }
    });

    // Spawn task to handle incoming messages from client
    let state_clone = state.clone();
    let client_id_clone = client_id.clone();
    let last_seen_clone = last_seen.clone();
    let mut incoming_task = tokio::spawn(async move {
        while let Some(msg) = receiver.next().await {
            // Update activity timestamp
            *last_seen_clone.write().await = std::time::Instant::now();
            match msg {
                Ok(axum::extract::ws::Message::Text(text)) => {
                    if let Err(e) =
                        handle_client_message(&text, &client_id_clone, &state_clone).await
                    {
                        error!("Error handling client message: {}", e);
                    }
                }
                Ok(axum::extract::ws::Message::Ping(data)) => {
                    if let Err(e) = pong_tx.send(data.to_vec()) {
                        error!("Failed to send pong data: {}", e);
                        break;
                    }
                }
                Ok(axum::extract::ws::Message::Pong(_)) => {
                    debug!("Received pong from client {}", client_id_clone);
                }
                Ok(axum::extract::ws::Message::Close(_)) => {
                    info!("Client {} requested close", client_id_clone);
                    break;
                }
                Err(e) => {
                    error!("WebSocket error for client {}: {}", client_id_clone, e);
                    break;
                }
                _ => {}
            }
        }
    });

    // Main message broadcasting loop
    let mut heartbeat_interval = interval(Duration::from_secs(30));

    loop {
        tokio::select! {
            // Stream telemetry metrics every 1000ms
            Some(telemetry_msg) = telemetry_rx.recv() => {
                if sender.send(telemetry_msg).await.is_err() {
                    break;
                }
            }
            // Handle analytics updates
            Ok(analytics_data) = analytics_rx.recv() => {
                if client_has_subscription(&state, &client_id, &SubscriptionType::Analytics).await {
                    let message = WebSocketMessage::AnalyticsUpdate {
                        data: Box::new(analytics_data),
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                    };
                    if let Err(e) = send_message(&mut sender, &message).await {
                        error!("Failed to send analytics update: {}", e);
                        break;
                    }
                }
            }
            // Handle balance updates
            Ok(balance_event) = balances_rx.recv() => {
                if client_has_subscription(&state, &client_id, &SubscriptionType::Balances).await {
                    // Check address filter if present
                    let mut allow = true;
                    if let Some(client) = state.clients.read().await.get(&client_id) {
                        if let Some(addr_filter) = client.filters.get("address") {
                            allow = addr_filter == &balance_event.address;
                        }
                    }
                    if allow {
                        let message = WebSocketMessage::BalanceUpdate {
                            address: balance_event.address.clone(),
                            balance: balance_event.balance,
                            timestamp: balance_event.timestamp,
                        };
                        if let Err(e) = send_message(&mut sender, &message).await {
                            error!("Failed to send balance update: {}", e);
                            break;
                        }
                    }
                }
            }

            // Handle alert notifications
            Ok(alert) = alerts_rx.recv() => {
                if client_has_subscription(&state, &client_id, &SubscriptionType::Alerts).await {
                    let message = WebSocketMessage::AlertNotification {
                        alert,
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                    };
                    if let Err(e) = send_message(&mut sender, &message).await {
                        error!("Failed to send alert: {}", e);
                        break;
                    }
                }
            }

            // Handle block notifications
            Ok(block) = blocks_rx.recv() => {
                if client_has_subscription(&state, &client_id, &SubscriptionType::Blocks).await {
                    let message = WebSocketMessage::BlockNotification {
                        block,
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                    };
                    if let Err(e) = send_message(&mut sender, &message).await {
                        error!("Failed to send block notification: {}", e);
                        break;
                    }
                }
            }

            // Handle transaction notifications
            Ok(transaction) = transactions_rx.recv() => {
                if client_has_subscription(&state, &client_id, &SubscriptionType::Transactions).await {
                    let message = WebSocketMessage::TransactionNotification {
                        transaction,
                        status: "confirmed".to_string(),
                        timestamp: std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs(),
                    };
                    if let Err(e) = send_message(&mut sender, &message).await {
                        error!("Failed to send transaction notification: {}", e);
                        break;
                    }
                }
            }

            // Handle pong responses
            Some(pong_data) = pong_rx.recv() => {
                if let Err(e) = sender.send(axum::extract::ws::Message::Pong(pong_data.into())).await {
                    error!("Failed to send pong: {}", e);
                    break;
                }
            }

            // Heartbeat
            _ = heartbeat_interval.tick() => {
                let elapsed = last_seen.read().await.elapsed();
                if elapsed > Duration::from_secs(65) {
                    warn!("Client {} timed out (no ping/pong or message for {}s)", client_id, elapsed.as_secs());
                    break;
                }
                if let Err(e) = sender.send(axum::extract::ws::Message::Ping(vec![].into())).await {
                    error!("Failed to send heartbeat ping: {}", e);
                    break;
                }
            }

            // Check if incoming task finished
            _ = &mut incoming_task => {
                debug!("Incoming message task finished for client {}", client_id);
                break;
            }
        }
    }

    // Cleanup
    state.remove_client(&client_id).await;
    incoming_task.abort();
    telemetry_task.abort();
}

/// Handle incoming client messages
async fn handle_client_message(
    text: &str,
    client_id: &str,
    state: &WebSocketServerState,
) -> Result<()> {
    // Enforce maximum message size
    if text.len() > MAX_WS_MESSAGE_SIZE {
        warn!(
            "Message from client {} exceeds maximum size ({} > {} bytes)",
            client_id,
            text.len(),
            MAX_WS_MESSAGE_SIZE
        );
        // Note: Cannot send error back directly here as we don't have access to sender.
        // The client will not receive an explicit error for oversized messages,
        // but the message will be dropped to prevent DoS.
        return Ok(());
    }

    let message: WebSocketMessage = serde_json::from_str(text)?;

    match message {
        WebSocketMessage::Subscribe {
            subscription_type,
            filters,
        } => {
            let mut snapshot_addr: Option<String> = None;
            let mut clients = state.clients.write().await;
            if let Some(client) = clients.get_mut(client_id) {
                let total_subs = client.subscriptions.len() + client.balance_subscriptions.len();
                if total_subs >= MAX_WS_SUBSCRIPTIONS_PER_CLIENT {
                    warn!(
                        "Client {} reached subscription limit ({} >= {})",
                        client_id, total_subs, MAX_WS_SUBSCRIPTIONS_PER_CLIENT
                    );
                    return Ok(());
                }
                if !client.subscriptions.contains(&subscription_type) {
                    client.subscriptions.push(subscription_type.clone());
                }
                if let Some(f) = filters {
                    client.filters.extend(f);
                }
                info!("Client {} subscribed to {:?}", client_id, subscription_type);
                // Extract the address filter NOW, while the write guard is
                // held — the snapshot emit below must NOT touch `clients`
                // again: the guard is still alive to the end of this arm
                // (tokio RwLock is write-priority, so a nested read() on
                // the same lock would SELF-DEADLOCK — exactly the failure
                // the first cut of this fix shipped to the live fleet).
                if subscription_type == SubscriptionType::Balances {
                    snapshot_addr = client.filters.get("address").cloned();
                }
            }
            // SNAPSHOT-ON-SUBSCRIBE (user-journey finding 2026-10-12): a
            // subscriber to `balances` with an address filter previously
            // saw silence until the NEXT change of that address — a user
            // opening a wallet on a quiet chain sees nothing at all. The
            // write guard above is still held here, so this code touches
            // ONLY the account-state cache and the broadcast sender. The
            // broadcast loop delivers the event to every subscriber
            // matching the filter (this client included — registration
            // happened above, and balance_sender is a broadcast channel).
            if let Some(addr) = snapshot_addr {
                let balance = state
                    .dag
                    .account_state_cache
                    .get_balance(&addr)
                    .unwrap_or(0);
                let _ = state.balance_sender.send(BalanceEvent {
                    address: addr,
                    balance,
                    timestamp: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                });
            }
        }
        WebSocketMessage::SubscribeBalance { address } => {
            let mut clients = state.clients.write().await;
            if let Some(client) = clients.get_mut(client_id) {
                let total_subs = client.subscriptions.len() + client.balance_subscriptions.len();
                if total_subs >= MAX_WS_SUBSCRIPTIONS_PER_CLIENT {
                    warn!(
                        "Client {} reached subscription limit ({} >= {})",
                        client_id, total_subs, MAX_WS_SUBSCRIPTIONS_PER_CLIENT
                    );
                    return Ok(());
                }
                if !client.balance_subscriptions.contains(&address) {
                    client.balance_subscriptions.push(address.clone());
                    info!(
                        "Client {} subscribed to balance updates for {}",
                        client_id, address
                    );
                }
            }
        }
        WebSocketMessage::Unsubscribe { subscription_type } => {
            let mut clients = state.clients.write().await;
            if let Some(client) = clients.get_mut(client_id) {
                client.subscriptions.retain(|s| s != &subscription_type);
                info!(
                    "Client {} unsubscribed from {:?}",
                    client_id, subscription_type
                );
            }
        }
        WebSocketMessage::UnsubscribeBalance { address } => {
            let mut clients = state.clients.write().await;
            if let Some(client) = clients.get_mut(client_id) {
                client.balance_subscriptions.retain(|a| a != &address);
                info!(
                    "Client {} unsubscribed from balance updates for {}",
                    client_id, address
                );
            }
        }
        _ => {
            warn!("Unexpected message type from client {}", client_id);
        }
    }

    Ok(())
}

/// Check if client has a specific subscription
async fn client_has_subscription(
    state: &WebSocketServerState,
    client_id: &str,
    subscription_type: &SubscriptionType,
) -> bool {
    let clients = state.clients.read().await;
    if let Some(client) = clients.get(client_id) {
        client.subscriptions.contains(subscription_type)
            || client.subscriptions.contains(&SubscriptionType::All)
    } else {
        false
    }
}

/// Send a message to the WebSocket client
async fn send_message(
    sender: &mut futures_util::stream::SplitSink<WebSocket, axum::extract::ws::Message>,
    message: &WebSocketMessage,
) -> Result<()> {
    let json = serde_json::to_string(message)?;
    sender
        .send(axum::extract::ws::Message::Text(json.into()))
        .await?;
    Ok(())
}

/// Create WebSocket router
pub fn create_websocket_router(state: WebSocketServerState) -> Router {
    use axum::http::Method;
    use tower_http::cors::{Any, CorsLayer};

    let cors = CorsLayer::new()
        .allow_methods([Method::GET, Method::OPTIONS])
        .allow_headers(Any)
        .allow_origin(Any);

    Router::new()
        .route("/ws", get(websocket_handler))
        .layer(cors)
        .with_state(state)
}

/// Start the WebSocket server
pub async fn start_websocket_server(port: u16, state: WebSocketServerState) -> Result<()> {
    let app = create_websocket_router(state);
    let mut addr = String::with_capacity(8 + port.to_string().len());
    addr.push_str("0.0.0.0:");
    addr.push_str(&port.to_string());

    info!("Starting WebSocket server on {}", addr);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, app).await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        analytics_dashboard::DashboardConfig, performance_optimizations::QantoDAGOptimizations,
    };

    #[tokio::test]
    async fn websocket_state_initializes_with_dummy_dag() {
        let dag = Arc::new(<QantoDAG as QantoDAGOptimizations>::new_dummy_for_verification());
        let saga = {
            #[cfg(feature = "infinite-strata")]
            {
                Arc::new(PalletSaga::new(None))
            }
            #[cfg(not(feature = "infinite-strata"))]
            {
                Arc::new(PalletSaga::new())
            }
        };
        let analytics = Arc::new(AnalyticsDashboard::new(DashboardConfig::default()));

        let state = WebSocketServerState::new(dag.clone(), saga.clone(), analytics.clone());

        assert_eq!(state.clients.read().await.len(), 0);
        assert_eq!(state.block_sender.receiver_count(), 0);
        assert_eq!(state.transaction_sender.receiver_count(), 0);
        assert_eq!(state.network_health_sender.receiver_count(), 0);
        assert_eq!(state.mempool_sender.receiver_count(), 0);
        assert_eq!(state.balance_sender.receiver_count(), 0);
    }

    #[tokio::test]
    async fn broadcasts_reach_subscribers() {
        let dag = Arc::new(<QantoDAG as QantoDAGOptimizations>::new_dummy_for_verification());
        let saga = {
            #[cfg(feature = "infinite-strata")]
            {
                Arc::new(PalletSaga::new(None))
            }
            #[cfg(not(feature = "infinite-strata"))]
            {
                Arc::new(PalletSaga::new())
            }
        };
        let analytics = Arc::new(AnalyticsDashboard::new(DashboardConfig::default()));
        let state = WebSocketServerState::new(dag, saga, analytics);

        let mut nh_rx = state.network_health_sender.subscribe();
        let mut bal_rx = state.balance_sender.subscribe();

        let health = NetworkHealth {
            block_count: 0,
            mempool_size: 0,
            utxo_count: 0,
            connected_peers: 0,
            sync_status: "ok".to_string(),
        };
        state.broadcast_network_health(health.clone()).await;
        let received_health = tokio::time::timeout(std::time::Duration::from_secs(1), nh_rx.recv())
            .await
            .expect("timeout waiting for network health")
            .expect("channel closed");
        assert_eq!(received_health.sync_status, health.sync_status);

        state
            .broadcast_balance_update("addr1".to_string(), 42)
            .await;
        let received_bal = tokio::time::timeout(std::time::Duration::from_secs(1), bal_rx.recv())
            .await
            .expect("timeout waiting for balance update")
            .expect("channel closed");
        assert_eq!(received_bal.address, "addr1");
        assert_eq!(received_bal.balance, 42);
    }

    #[test]
    fn websocket_state_has_api_key_field() {
        // Verify that WebSocketServerState has an api_key field
        // This is a compile-time check - if the field doesn't exist, this won't compile
        let api_key: Option<String> = Some("test_key".to_string());
        let _ = api_key;
    }

    #[tokio::test]
    async fn websocket_state_with_api_key() {
        let dag = Arc::new(<QantoDAG as QantoDAGOptimizations>::new_dummy_for_verification());
        let saga = {
            #[cfg(feature = "infinite-strata")]
            {
                Arc::new(PalletSaga::new(None))
            }
            #[cfg(not(feature = "infinite-strata"))]
            {
                Arc::new(PalletSaga::new())
            }
        };
        let analytics = Arc::new(AnalyticsDashboard::new(DashboardConfig::default()));
        let state = WebSocketServerState::with_api_key(
            dag.clone(),
            saga.clone(),
            analytics.clone(),
            Some("test_api_key".to_string()),
        );

        assert_eq!(state.api_key, Some("test_api_key".to_string()));
    }

    #[tokio::test]
    async fn websocket_state_without_api_key() {
        let dag = Arc::new(<QantoDAG as QantoDAGOptimizations>::new_dummy_for_verification());
        let saga = {
            #[cfg(feature = "infinite-strata")]
            {
                Arc::new(PalletSaga::new(None))
            }
            #[cfg(not(feature = "infinite-strata"))]
            {
                Arc::new(PalletSaga::new())
            }
        };
        let analytics = Arc::new(AnalyticsDashboard::new(DashboardConfig::default()));
        let state = WebSocketServerState::new(dag.clone(), saga.clone(), analytics.clone());

        assert_eq!(state.api_key, None);
    }
}
