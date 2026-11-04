use std::{net::SocketAddr, pin::Pin, sync::Arc, time::Duration};

use async_trait::async_trait;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};
use tonic::{transport::Server, Request, Response, Status};

/// Generated protobuf bindings for Qanto RPC services.
///
/// This module contains the gRPC service definitions and message types
/// auto-generated from the `qanto.proto` file.
pub mod generated {
    #![allow(clippy::all)]
    tonic::include_proto!("qanto");
}

use generated::{
    qanto_rpc_server::{QantoRpc, QantoRpcServer},
    wallet_service_server::{WalletService, WalletServiceServer},
    AddressTransactionEntry, BalanceResponse, GetBalanceRequest, GetBalanceResponse,
    GetBlockRequest, GetBlockResponse, GetNetworkStatsRequest, GetNetworkStatsResponse,
    GetTransactionsByAddressRequest, GetTransactionsByAddressResponse, SubmitTransactionRequest,
    SubmitTransactionResponse, SubscribeTransactionsRequest, WalletGetBalanceRequest,
};

/// Network performance and health metrics returned by [`get_network_stats`].
///
/// All fields use base types suitable for JSON serialization and dashboard
/// rendering.
///
/// [`get_network_stats`]: QantoRpc::get_network_stats
#[derive(Clone, Debug)]
pub struct NetworkStats {
    /// Current transactions per second.
    pub tps: f64,
    /// Current blocks per second.
    pub bps: f64,
    /// Number of transactions currently in the mempool.
    pub mempool_tx_count: u64,
    /// Total size of the mempool in bytes.
    pub mempool_size_bytes: u64,
    /// Number of connected P2P peers.
    pub connected_peers: u64,
    /// Total number of blocks in the chain.
    pub block_count: u64,
    /// Time to finality in milliseconds.
    pub finality_ms: u64,
    /// Network throughput in megabits per second.
    pub network_throughput_mbps: f64,
}

/// Backend trait that RPC service implementations must satisfy.
///
/// This trait abstracts the chain, mempool, and wallet state so the gRPC layer
/// remains transport-agnostic and testable with mock implementations.
#[async_trait]
pub trait RpcBackend: Send + Sync + 'static {
    /// Submit a signed transaction to the mempool for broadcast.
    async fn submit_transaction(&self, tx: generated::Transaction) -> Result<(), String>;
    /// Return the confirmed balance for the given address in base units.
    async fn get_balance(&self, address: String) -> Result<u128, String>;
    /// Return the [`QantoBlock`] for the given block ID or height.
    async fn get_block(&self, block_id: String) -> Result<generated::QantoBlock, String>;
    /// Return current network performance and health statistics.
    async fn get_network_stats(&self) -> Result<NetworkStats, String>;
    /// Return a receiver that streams [`generated::BalanceUpdate`] events.
    fn balance_updates_receiver(
        &self,
    ) -> tokio::sync::broadcast::Receiver<generated::BalanceUpdate>;
    /// Return a receiver that streams [`AddressTransactionEntry`] events.
    fn transaction_updates_receiver(
        &self,
    ) -> tokio::sync::broadcast::Receiver<AddressTransactionEntry>;
    /// Return the confirmed balance and unconfirmed delta for a wallet address.
    async fn get_wallet_balance(&self, address: String) -> Result<(u128, u128), String>;
    /// Return paginated transaction history for an address.
    async fn get_transactions_by_address(
        &self,
        address: String,
        page: u32,
        page_size: u32,
    ) -> Result<(Vec<AddressTransactionEntry>, u64), String>;
}

/// gRPC service implementation that dispatches to a [`RpcBackend`].
#[derive(Clone)]
pub struct RpcService {
    backend: Arc<dyn RpcBackend>,
}

impl RpcService {
    /// Create a new [`RpcService`] that dispatches RPC calls to `backend`.
    pub fn new(backend: Arc<dyn RpcBackend>) -> Self {
        Self { backend }
    }

    /// Format a `u128` base-unit value as a decimal string for JSON responses.
    ///
    /// Representing monetary values as strings avoids JavaScript `Number`
    /// precision loss for values exceeding 2^53.
    fn format_monetary_value(base_units: u128) -> String {
        base_units.to_string()
    }

    /// Parse a decimal string into a `u128`, returning an invalid-argument
    /// [`Status`] on failure.
    fn parse_monetary_u128(field: &'static str, value: &str) -> Result<u128, Box<Status>> {
        value.parse::<u128>().map_err(|_| {
            Box::new(Status::invalid_argument(format!(
                "invalid monetary value for {field}: must be base-unit unsigned integer string"
            )))
        })
    }

    /// Validate that all monetary fields in a [`generated::Transaction`] are
    /// valid `u128` strings.
    ///
    /// Returns `Status::invalid_argument` detailing the first invalid field
    /// encountered.
    fn validate_transaction_monetary_fields(
        tx: &generated::Transaction,
    ) -> Result<(), Box<Status>> {
        Self::parse_monetary_u128("transaction.amount", &tx.amount)?;
        Self::parse_monetary_u128("transaction.fee", &tx.fee)?;
        Self::parse_monetary_u128("transaction.gas_price", &tx.gas_price)?;
        Self::parse_monetary_u128("transaction.priority_fee", &tx.priority_fee)?;

        for (index, output) in tx.outputs.iter().enumerate() {
            let field = if index < 10 {
                match index {
                    0 => "transaction.outputs[0].amount",
                    1 => "transaction.outputs[1].amount",
                    2 => "transaction.outputs[2].amount",
                    3 => "transaction.outputs[3].amount",
                    4 => "transaction.outputs[4].amount",
                    5 => "transaction.outputs[5].amount",
                    6 => "transaction.outputs[6].amount",
                    7 => "transaction.outputs[7].amount",
                    8 => "transaction.outputs[8].amount",
                    _ => "transaction.outputs[9].amount",
                }
            } else {
                "transaction.outputs[n].amount"
            };

            Self::parse_monetary_u128(field, &output.amount)?;
        }

        if let Some(fee_breakdown) = tx.fee_breakdown.as_ref() {
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.base_fee",
                &fee_breakdown.base_fee,
            )?;
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.complexity_fee",
                &fee_breakdown.complexity_fee,
            )?;
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.storage_fee",
                &fee_breakdown.storage_fee,
            )?;
            Self::parse_monetary_u128("transaction.fee_breakdown.gas_fee", &fee_breakdown.gas_fee)?;
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.priority_fee",
                &fee_breakdown.priority_fee,
            )?;
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.total_fee",
                &fee_breakdown.total_fee,
            )?;
            Self::parse_monetary_u128(
                "transaction.fee_breakdown.gas_price",
                &fee_breakdown.gas_price,
            )?;
        }

        Ok(())
    }
}

#[tonic::async_trait]
impl QantoRpc for RpcService {
    type SubscribeBalanceStream =
        Pin<Box<dyn tokio_stream::Stream<Item = Result<generated::BalanceUpdate, Status>> + Send>>;
    type SubscribeTransactionsByAddressStream =
        Pin<Box<dyn tokio_stream::Stream<Item = Result<AddressTransactionEntry, Status>> + Send>>;

    async fn submit_transaction(
        &self,
        request: Request<SubmitTransactionRequest>,
    ) -> Result<Response<SubmitTransactionResponse>, Status> {
        let req = request.into_inner();
        let tx = req
            .transaction
            .ok_or_else(|| Status::invalid_argument("missing transaction"))?;

        Self::validate_transaction_monetary_fields(&tx).map_err(|e| *e)?;
        match self.backend.submit_transaction(tx).await {
            Ok(()) => Ok(Response::new(SubmitTransactionResponse {
                accepted: true,
                message: "Transaction accepted and broadcast".to_string(),
            })),
            Err(e) => Err(Status::invalid_argument(e)),
        }
    }

    async fn get_balance(
        &self,
        request: Request<GetBalanceRequest>,
    ) -> Result<Response<GetBalanceResponse>, Status> {
        let addr = request.into_inner().address;
        match self.backend.get_balance(addr).await {
            Ok(total) => Ok(Response::new(GetBalanceResponse {
                base_units: Self::format_monetary_value(total),
                balance: Self::format_monetary_value(total),
            })),
            Err(e) => Err(Status::invalid_argument(e)),
        }
    }

    async fn get_block(
        &self,
        request: Request<GetBlockRequest>,
    ) -> Result<Response<GetBlockResponse>, Status> {
        let block_id = request.into_inner().block_id;
        match self.backend.get_block(block_id).await {
            Ok(block) => Ok(Response::new(GetBlockResponse { block: Some(block) })),
            Err(e) => Err(Status::not_found(e)),
        }
    }

    async fn get_network_stats(
        &self,
        _request: Request<GetNetworkStatsRequest>,
    ) -> Result<Response<GetNetworkStatsResponse>, Status> {
        match self.backend.get_network_stats().await {
            Ok(stats) => Ok(Response::new(GetNetworkStatsResponse {
                tps: stats.tps,
                bps: stats.bps,
                mempool_tx_count: stats.mempool_tx_count,
                mempool_size_bytes: stats.mempool_size_bytes,
                connected_peers: stats.connected_peers,
                block_count: stats.block_count,
                finality_ms: stats.finality_ms,
                network_throughput_mbps: stats.network_throughput_mbps,
            })),
            Err(e) => Err(Status::unavailable(e)),
        }
    }

    async fn subscribe_balance(
        &self,
        request: Request<generated::SubscribeBalanceRequest>,
    ) -> Result<Response<Self::SubscribeBalanceStream>, Status> {
        let filter = request.into_inner().address_filter;
        let filter_opt = if filter.is_empty() {
            None
        } else {
            Some(filter)
        };
        let rx = self.backend.balance_updates_receiver();
        let stream = BroadcastStream::new(rx).filter_map(move |item| {
            let filter_opt = filter_opt.clone();
            match item {
                Ok(update) => {
                    if filter_opt.as_ref().is_none_or(|f| update.address == *f) {
                        Some(Ok(update))
                    } else {
                        None
                    }
                }
                Err(_) => None,
            }
        });
        Ok(Response::new(Box::pin(stream)))
    }

    async fn get_transactions_by_address(
        &self,
        request: Request<GetTransactionsByAddressRequest>,
    ) -> Result<Response<GetTransactionsByAddressResponse>, Status> {
        let req = request.into_inner();
        let address = req.address;
        if address.len() != 64 || !address.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(Status::invalid_argument("invalid address format"));
        }

        let page = req.page.max(1);
        let page_size = req.page_size.clamp(1, 200);

        match self
            .backend
            .get_transactions_by_address(address, page, page_size)
            .await
        {
            Ok((transactions, total)) => Ok(Response::new(GetTransactionsByAddressResponse {
                transactions,
                total,
                current_page: page,
                page_size,
            })),
            Err(e) => Err(Status::unavailable(e)),
        }
    }

    async fn subscribe_transactions_by_address(
        &self,
        request: Request<SubscribeTransactionsRequest>,
    ) -> Result<Response<Self::SubscribeTransactionsByAddressStream>, Status> {
        let req = request.into_inner();
        let address = req.address;
        if address.len() != 64 || !address.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(Status::invalid_argument("invalid address format"));
        }

        let include_mempool = req.include_mempool;
        let include_confirmed = req.include_confirmed;
        let include_finalized = req.include_finalized;

        let rx = self.backend.transaction_updates_receiver();
        let stream = BroadcastStream::new(rx).filter_map(move |item| match item {
            Ok(update) => {
                let tx = update.transaction.as_ref()?;
                let matches_address = tx.sender == address
                    || tx.receiver == address
                    || tx.outputs.iter().any(|output| output.address == address);
                if !matches_address {
                    return None;
                }

                if update.in_mempool && !include_mempool {
                    return None;
                }
                if update.is_finalized && !include_finalized {
                    return None;
                }
                if !update.in_mempool
                    && !update.is_finalized
                    && update.confirmations > 0
                    && !include_confirmed
                {
                    return None;
                }

                Some(Ok(update))
            }
            Err(_) => None,
        });

        Ok(Response::new(Box::pin(stream)))
    }
}

#[tonic::async_trait]
impl WalletService for RpcService {
    async fn get_balance(
        &self,
        request: Request<WalletGetBalanceRequest>,
    ) -> Result<Response<BalanceResponse>, Status> {
        let addr = request.into_inner().address;
        match self.backend.get_wallet_balance(addr).await {
            Ok((confirmed, unconfirmed_delta)) => Ok(Response::new(BalanceResponse {
                balance: Self::format_monetary_value(confirmed),
                unconfirmed_balance: Self::format_monetary_value(unconfirmed_delta),
            })),
            Err(e) => Err(Status::invalid_argument(e)),
        }
    }
}

/// Maximum wall-clock time allowed for a single gRPC request handler.
///
/// Mirrors the 30 s deadline applied to the plain HTTP API so that no
/// gRPC endpoint can hang indefinitely. Applied at the transport level via
/// [`tonic::transport::Server::timeout`].
///
/// # Scope: handler setup, not stream lifetime
///
/// tonic implements this as its `GrpcTimeout` layer, whose
/// `ResponseFuture::poll` polls the INNER service future FIRST and only
/// falls through to the deadline when that future is still pending. A
/// server-streaming handler returns its response head immediately (the
/// body streams afterwards), so the inner future resolves at once and the
/// deadline never engages for the STREAM itself.
///
/// This crate exposes two long-lived server-streaming RPCs
/// (`subscribe_balance` and `subscribe_transactions_by_address`), and two
/// real clients depend on them (`qanto-desktop-wallet/src-tauri/src/tx.rs`
/// and `qantowallet`). If the deadline DID cancel them, every subscription
/// would silently die after 30 s. It does not — proven by
/// `server_timeout_does_not_cancel_a_long_lived_stream`, which runs a
/// server with a 1 s timeout and asserts the client still receives a
/// stream item well after that deadline.
///
/// The deadline therefore bounds how long a handler may take to START
/// responding, which is exactly the resource-exhaustion concern it exists
/// to address.
pub const GRPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum size in bytes of a single decoded (inbound) gRPC message.
///
/// tonic's default is 4 MiB; setting an explicit value documents the limit
/// rather than leaving it implied by the library default.
pub const GRPC_MAX_DECODING_MESSAGE_SIZE: usize = 4 * 1024 * 1024;

/// Maximum size in bytes of a single encoded (outbound) gRPC message.
///
/// tonic's default for encoding is unbounded (`usize::MAX`); cap it at the
/// same 4 MiB as decoding so a runaway response cannot exhaust memory.
pub const GRPC_MAX_ENCODING_MESSAGE_SIZE: usize = 4 * 1024 * 1024;

/// Start the gRPC server, serving both [`QantoRpcServer`] and
/// [`WalletServiceServer`].
///
/// The server listens on `addr` and dispatches incoming calls to `backend`.
///
/// # Timeouts and message sizes
///
/// Every request handler is wrapped in [`GRPC_REQUEST_TIMEOUT`] (30 s) via
/// [`tonic::transport::Server::timeout`]. The deadline bounds how long a
/// handler may take to START responding; it does NOT bound the lifetime of
/// the two long-lived server-streaming RPCs `subscribe_balance` and
/// `subscribe_transactions_by_address`, because a streaming handler returns
/// its response head immediately and the deadline therefore never engages
/// for the stream body. See [`GRPC_REQUEST_TIMEOUT`] for the mechanism and
/// `server_timeout_does_not_cancel_a_long_lived_stream` for the proof.
///
/// Inbound/outbound messages are capped at
/// [`GRPC_MAX_DECODING_MESSAGE_SIZE`] / [`GRPC_MAX_ENCODING_MESSAGE_SIZE`]
/// (4 MiB) on both services.
///
/// # Errors
///
/// Returns [`tonic::transport::Error`] if the server fails to bind or
/// encounters a transport-level error while serving.
pub async fn start(
    addr: SocketAddr,
    backend: Arc<dyn RpcBackend>,
) -> Result<(), tonic::transport::Error> {
    let svc = RpcService::new(backend);

    Server::builder()
        .timeout(GRPC_REQUEST_TIMEOUT)
        .add_service(
            QantoRpcServer::new(svc.clone())
                .max_decoding_message_size(GRPC_MAX_DECODING_MESSAGE_SIZE)
                .max_encoding_message_size(GRPC_MAX_ENCODING_MESSAGE_SIZE),
        )
        .add_service(
            WalletServiceServer::new(svc)
                .max_decoding_message_size(GRPC_MAX_DECODING_MESSAGE_SIZE)
                .max_encoding_message_size(GRPC_MAX_ENCODING_MESSAGE_SIZE),
        )
        .serve(addr)
        .await
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use generated::{
        BalanceUpdate, FeeBreakdown, GetBalanceRequest, Output, QantoBlock,
        QuantumResistantSignature, SubmitTransactionRequest, Transaction, WalletGetBalanceRequest,
    };
    use tokio::sync::broadcast;

    use super::*;

    struct TestBackend {
        balance: u128,
        wallet_balance: (u128, u128),
        balance_sender: broadcast::Sender<BalanceUpdate>,
        tx_sender: broadcast::Sender<AddressTransactionEntry>,
    }

    impl TestBackend {
        fn new(balance: u128, wallet_balance: (u128, u128)) -> Self {
            let (balance_sender, _) = broadcast::channel(8);
            let (tx_sender, _) = broadcast::channel(8);
            Self {
                balance,
                wallet_balance,
                balance_sender,
                tx_sender,
            }
        }
    }

    #[async_trait]
    impl RpcBackend for TestBackend {
        async fn submit_transaction(&self, _tx: generated::Transaction) -> Result<(), String> {
            Ok(())
        }

        async fn get_balance(&self, _address: String) -> Result<u128, String> {
            Ok(self.balance)
        }

        async fn get_block(&self, block_id: String) -> Result<QantoBlock, String> {
            Ok(QantoBlock {
                id: block_id,
                signature: Some(QuantumResistantSignature::default()),
                ..QantoBlock::default()
            })
        }

        async fn get_network_stats(&self) -> Result<NetworkStats, String> {
            Ok(NetworkStats {
                tps: 0.0,
                bps: 0.0,
                mempool_tx_count: 0,
                mempool_size_bytes: 0,
                connected_peers: 0,
                block_count: 0,
                finality_ms: 0,
                network_throughput_mbps: 0.0,
            })
        }

        fn balance_updates_receiver(&self) -> tokio::sync::broadcast::Receiver<BalanceUpdate> {
            self.balance_sender.subscribe()
        }

        fn transaction_updates_receiver(
            &self,
        ) -> tokio::sync::broadcast::Receiver<AddressTransactionEntry> {
            self.tx_sender.subscribe()
        }

        async fn get_wallet_balance(&self, _address: String) -> Result<(u128, u128), String> {
            Ok(self.wallet_balance)
        }

        async fn get_transactions_by_address(
            &self,
            _address: String,
            _page: u32,
            _page_size: u32,
        ) -> Result<(Vec<AddressTransactionEntry>, u64), String> {
            Ok((Vec::new(), 0))
        }
    }

    #[tokio::test]
    async fn get_balance_returns_full_precision_strings() {
        let large_balance = (u64::MAX as u128) + 42;
        let service = RpcService::new(Arc::new(TestBackend::new(large_balance, (0, 0))));

        let response = QantoRpc::get_balance(
            &service,
            Request::new(GetBalanceRequest {
                address: "abc".to_string(),
            }),
        )
        .await
        .expect("get_balance response")
        .into_inner();

        assert_eq!(response.base_units, large_balance.to_string());
        assert_eq!(response.balance, large_balance.to_string());
    }

    #[tokio::test]
    async fn wallet_balance_returns_full_precision_strings() {
        let confirmed = (u64::MAX as u128) + 7;
        let unconfirmed = (u64::MAX as u128) + 99;
        let service = RpcService::new(Arc::new(TestBackend::new(0, (confirmed, unconfirmed))));

        let response = WalletService::get_balance(
            &service,
            Request::new(WalletGetBalanceRequest {
                address: "def".to_string(),
            }),
        )
        .await
        .expect("wallet get_balance response")
        .into_inner();

        assert_eq!(response.balance, confirmed.to_string());
        assert_eq!(response.unconfirmed_balance, unconfirmed.to_string());
    }

    #[tokio::test]
    async fn submit_transaction_rejects_invalid_monetary_strings() {
        let service = RpcService::new(Arc::new(TestBackend::new(0, (0, 0))));
        let tx = Transaction {
            id: "tx".to_string(),
            sender: "sender".to_string(),
            receiver: "receiver".to_string(),
            amount: "12x".to_string(),
            fee: "1".to_string(),
            gas_limit: 0,
            gas_used: 0,
            gas_price: "1".to_string(),
            priority_fee: "0".to_string(),
            outputs: vec![Output {
                address: "receiver".to_string(),
                amount: "1".to_string(),
                ..Output::default()
            }],
            fee_breakdown: Some(FeeBreakdown {
                base_fee: "1".to_string(),
                complexity_fee: "0".to_string(),
                storage_fee: "0".to_string(),
                gas_fee: "0".to_string(),
                priority_fee: "0".to_string(),
                total_fee: "1".to_string(),
                gas_used: 0,
                gas_price: "1".to_string(),
                ..FeeBreakdown::default()
            }),
            ..Transaction::default()
        };

        let err = QantoRpc::submit_transaction(
            &service,
            Request::new(SubmitTransactionRequest {
                transaction: Some(tx),
            }),
        )
        .await
        .unwrap_err();

        assert_eq!(err.code(), tonic::Code::InvalidArgument);
        assert!(err.message().contains("invalid monetary value"));
    }

    #[test]
    fn grpc_timeout_and_message_size_constants() {
        assert_eq!(GRPC_REQUEST_TIMEOUT, Duration::from_secs(30));
        assert_eq!(GRPC_MAX_DECODING_MESSAGE_SIZE, 4 * 1024 * 1024);
        assert_eq!(GRPC_MAX_ENCODING_MESSAGE_SIZE, 4 * 1024 * 1024);
    }

    #[test]
    fn server_builder_applies_timeout_and_size_limits() {
        // Construct the builder chain (without binding/serving) to prove the
        // timeout and message-size APIs compose with the generated services.
        let backend = Arc::new(TestBackend::new(0, (0, 0)));
        let svc = RpcService::new(backend);

        let _router = tonic::transport::Server::builder()
            .timeout(GRPC_REQUEST_TIMEOUT)
            .add_service(
                QantoRpcServer::new(svc.clone())
                    .max_decoding_message_size(GRPC_MAX_DECODING_MESSAGE_SIZE)
                    .max_encoding_message_size(GRPC_MAX_ENCODING_MESSAGE_SIZE),
            )
            .add_service(
                WalletServiceServer::new(svc)
                    .max_decoding_message_size(GRPC_MAX_DECODING_MESSAGE_SIZE)
                    .max_encoding_message_size(GRPC_MAX_ENCODING_MESSAGE_SIZE),
            );
    }

    /// REGRESSION: the server-wide request timeout must NOT terminate a
    /// long-lived server-streaming subscription.
    ///
    /// `Server::timeout` installs tonic's `GrpcTimeout` layer, whose
    /// `ResponseFuture::poll` checks the INNER future FIRST and only falls
    /// through to the sleep when the inner future is still pending. A
    /// server-streaming handler returns its response head IMMEDIATELY (the
    /// body streams afterwards), so the inner future resolves at once and the
    /// timeout never engages — the subscription is not cancelled.
    ///
    /// This matters because two real clients depend on these streams
    /// (`qanto-desktop-wallet/src-tauri/src/tx.rs` uses
    /// `subscribe_transactions_by_address`; `qantowallet` uses
    /// `subscribe_balance`). If the timeout DID cancel them, every
    /// subscription would silently die after 30 s and the wallet would stop
    /// showing live updates — a liveness defect introduced by the timeout
    /// meant to add one.
    ///
    /// The test uses a SHORT timeout (1s) so the whole thing runs in
    /// seconds, and asserts the client still receives a stream item well
    /// AFTER that deadline.
    #[tokio::test]
    async fn server_timeout_does_not_cancel_a_long_lived_stream() {
        use tokio::net::TcpListener;

        let backend = Arc::new(TestBackend::new(0, (0, 0)));
        let svc = RpcService::new(backend.clone());

        // Bind an ephemeral port so the test never collides with a running
        // node's gRPC listener.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local addr");

        // A 1s server timeout: if it applied to the stream, the client would
        // be disconnected at ~1s instead of receiving the item at ~1.2s.
        const TEST_STREAM_TIMEOUT: Duration = Duration::from_secs(1);

        let router = tonic::transport::Server::builder()
            .timeout(TEST_STREAM_TIMEOUT)
            .add_service(
                QantoRpcServer::new(svc)
                    .max_decoding_message_size(GRPC_MAX_DECODING_MESSAGE_SIZE)
                    .max_encoding_message_size(GRPC_MAX_ENCODING_MESSAGE_SIZE),
            );

        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
            let _ = router
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = stop_rx.await;
                })
                .await;
        });

        // Let the server come up.
        tokio::time::sleep(Duration::from_millis(200)).await;

        let mut client =
            generated::qanto_rpc_client::QantoRpcClient::connect(format!("http://{addr}"))
                .await
                .expect("gRPC client connect");

        let mut stream = client
            .subscribe_balance(generated::SubscribeBalanceRequest {
                address_filter: String::new(),
            })
            .await
            .expect("subscribe_balance must be accepted")
            .into_inner();

        // Push an update AFTER the server timeout has already elapsed. If the
        // timeout cancelled the stream, this send would arrive on a dead
        // stream and the recv below would error instead of yielding the item.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        backend
            .balance_sender
            .send(BalanceUpdate {
                address: "a".repeat(64),
                base_units: "42".to_string(),
                timestamp: 0,
            })
            .expect("send balance update");

        let received = tokio::time::timeout(Duration::from_secs(5), stream.message())
            .await
            .expect("stream item must arrive within 5s")
            .expect("stream must not error")
            .expect("stream must yield a message");
        assert_eq!(received.base_units, "42");

        let _ = stop_tx.send(());
    }
}
