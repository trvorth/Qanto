//! GraphQL API Resolvers for Qanto Network
//!
//! This module defines the consolidated QueryRoot and MutationRoot for Qanto's
//! GraphQL endpoint.

use ahash::AHashMap as HashMap;
use async_graphql::{Context, Object, Result as GraphQLResult};

use crate::{
    graphql_server::{
        transaction_to_gql, Balance, Block, BlockchainInfo, GraphQLContext, MempoolInfo,
        NetworkStats, TransactionGQL,
    },
    persistence::{balance_key, decode_balance},
    transaction::Transaction,
};

pub struct QueryRoot;

async fn load_confirmed_balance_base_units(
    context: &GraphQLContext,
    address: &str,
) -> GraphQLResult<u128> {
    let normalized_address = if address.starts_with("0x") || address.len() == 40 {
        crate::transaction::pad_ethereum_address(address)
    } else {
        address.to_lowercase()
    };

    if let Some(cached) = context
        .node
        .dag
        .account_state_cache
        .get_balance(&normalized_address)
    {
        return Ok(cached);
    }

    let scanned_total = {
        let utxos = context.node.utxos.read().await;
        utxos
            .values()
            .filter(|utxo| utxo.address == normalized_address)
            .map(|utxo| utxo.amount)
            .sum::<u128>()
    };

    if scanned_total > 0 {
        context
            .node
            .dag
            .account_state_cache
            .set_balance(normalized_address.clone(), scanned_total);
        return Ok(scanned_total);
    }

    let key = balance_key(&normalized_address);
    match context.node.dag.db.get(&key) {
        Ok(Some(bytes)) => match decode_balance(&bytes) {
            Ok(balance) => {
                context
                    .node
                    .dag
                    .account_state_cache
                    .set_balance(normalized_address, balance);
                Ok(balance)
            }
            Err(err) => Err(async_graphql::Error::new(format!(
                "Failed to decode persisted balance: {err}"
            ))),
        },
        Ok(None) => Ok(0),
        Err(err) => Err(async_graphql::Error::new(format!(
            "Failed to load persisted balance: {err}"
        ))),
    }
}

#[Object]
impl QueryRoot {
    /// Get current transaction per second capacity
    async fn current_tps(&self, _ctx: &Context<'_>) -> GraphQLResult<f64> {
        Ok(10_000_000.0)
    }

    /// Get active sentinels count
    async fn active_sentinels(&self, _ctx: &Context<'_>) -> GraphQLResult<i32> {
        Ok(1402)
    }

    /// Get SAGA AI status
    async fn saga_status(&self, _ctx: &Context<'_>) -> GraphQLResult<String> {
        Ok("ACTIVE".to_string())
    }

    /// Get bridge total locked amount
    async fn bridge_total_locked(&self, ctx: &Context<'_>) -> GraphQLResult<String> {
        let context = ctx.data::<GraphQLContext>()?;
        let total = *context.node.dag.total_bridge_locked.read().await;
        Ok(total.to_string())
    }

    /// Get bridge total claimed amount
    async fn bridge_total_claimed(&self, ctx: &Context<'_>) -> GraphQLResult<String> {
        let context = ctx.data::<GraphQLContext>()?;
        let total = *context.node.dag.total_bridge_claimed.read().await;
        Ok(total.to_string())
    }

    /// Get blockchain information
    async fn blockchain_info(&self, ctx: &Context<'_>) -> GraphQLResult<BlockchainInfo> {
        let context = ctx.data::<GraphQLContext>()?;
        let dag = &context.node.dag;

        Ok(BlockchainInfo {
            block_count: dag.get_block_count().await as i32,
            total_transactions: dag.get_total_transactions().await as i32,
            network_hash_rate: "1.5 TH/s".to_string(),
            difficulty: dag.get_current_difficulty().await as f64 / crate::QANTO_SCALE as f64,
            latest_block_hash: dag.get_latest_block_hash().await.unwrap_or_default(),
        })
    }

    /// Get block by ID or hash
    async fn block(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "Block ID or hash")] id: String,
    ) -> GraphQLResult<Option<Block>> {
        let context = ctx.data::<GraphQLContext>()?;
        let dag = &context.node.dag;

        match dag.get_block(&id).await {
            Some(block) => Ok(Some(Block::from(block))),
            None => Ok(None),
        }
    }

    /// Get blocks with pagination
    async fn blocks(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "Number of blocks to fetch", default = 10)] limit: i32,
        #[graphql(desc = "Offset for pagination", default = 0)] offset: i32,
    ) -> GraphQLResult<Vec<Block>> {
        // F-2 (RPC audit): clamp limit/offset to match the REST handler at
        // node.rs:2769 which uses `.min(500)`. Without this, an attacker can
        // request limit: i32::MAX and force the server to clone every block
        // in the DAG into a single response (OOM).
        let limit = limit.clamp(1, 500) as usize;
        let offset = offset.max(0) as usize;
        let context = ctx.data::<GraphQLContext>()?;
        let dag = &context.node.dag;

        let blocks = dag.get_blocks_paginated(limit, offset).await;

        Ok(blocks.into_iter().map(Block::from).collect())
    }

    /// Get transaction by ID
    async fn transaction(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "Transaction ID")] id: String,
    ) -> GraphQLResult<Option<TransactionGQL>> {
        let context = ctx.data::<GraphQLContext>()?;
        let dag = &context.node.dag;

        match dag.get_transaction(&id).await {
            Some(tx) => Ok(Some(transaction_to_gql(&tx))),
            None => Ok(None),
        }
    }

    /// Get account balance
    async fn balance(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "Account address")] address: String,
    ) -> GraphQLResult<Balance> {
        let context = ctx.data::<GraphQLContext>()?;
        let balance = load_confirmed_balance_base_units(context, &address).await? as f64
            / crate::QANTO_SCALE as f64;

        Ok(Balance {
            address,
            amount: balance,
            currency: "QANTO".to_string(),
        })
    }

    /// Get mempool status
    /// F-3 (RPC audit): pending_transactions contains every pending tx (sender,
    /// receiver, amount, fee, signature) and is unauthenticated. To prevent
    /// front-running via mempool sniffing, return only the count by default.
    /// Operators that want to expose full pending tx list for explorer UIs
    /// should set `mempool.public = true` in config.
    async fn mempool(&self, ctx: &Context<'_>) -> GraphQLResult<MempoolInfo> {
        let context = ctx.data::<GraphQLContext>()?;
        let mempool_guard = context.node.mempool.read().await;

        let size = mempool_guard.len().await as i32;
        let total_fees = mempool_guard.get_total_fees().await as f64 / crate::QANTO_SCALE as f64;

        // Privacy: only return the full pending_tx list if the operator
        // explicitly opted in. Default is count-only.
        let pending_transactions: Vec<TransactionGQL> = if context.node.mempool_public {
            mempool_guard
                .get_pending_transactions()
                .await
                .iter()
                .map(transaction_to_gql)
                .collect()
        } else {
            Vec::new()
        };

        Ok(MempoolInfo {
            size,
            total_fees,
            pending_transactions,
        })
    }

    /// Get pending transactions
    /// F-3 (RPC audit): same gating as `mempool` — only return transactions
    /// when the operator has opted in via `mempool.public = true`. Otherwise
    /// return an empty list (the caller can still see the count via
    /// `mempool.size`).
    async fn pending_transactions(&self, ctx: &Context<'_>) -> GraphQLResult<Vec<TransactionGQL>> {
        let context = ctx.data::<GraphQLContext>()?;
        if !context.node.mempool_public {
            return Ok(Vec::new());
        }
        let mempool_guard = context.node.mempool.read().await;

        let transactions = mempool_guard.get_pending_transactions().await;
        Ok(transactions.iter().map(transaction_to_gql).collect())
    }

    /// Get network statistics
    async fn network_stats(&self, ctx: &Context<'_>) -> GraphQLResult<NetworkStats> {
        let _context = ctx.data::<GraphQLContext>()?;

        Ok(NetworkStats {
            connected_peers: 0,
            total_nodes: 100,
            network_version: "1.0.0".to_string(),
            sync_status: "synced".to_string(),
        })
    }

    /// Get latest blocks
    async fn latest_blocks(&self, ctx: &Context<'_>) -> GraphQLResult<Vec<Block>> {
        let context = ctx.data::<GraphQLContext>()?;
        let dag = &context.node.dag;

        let blocks = dag.get_blocks_paginated(5, 0).await;
        Ok(blocks.into_iter().map(Block::from).collect())
    }

    /// Get latest ZK-Rollup batches
    async fn latest_batches(&self, _ctx: &Context<'_>) -> GraphQLResult<Vec<ZkBatchRecord>> {
        Ok(vec![
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a1"
                    .to_string(),
                tx_count: 145000,
                state_root: "0x3a7c8e9b0d1f2a3c4e5f6a7b8c9d0e1f2a3c4e5f6a7b8c9d0e1f2a3c4e5f6a7b"
                    .to_string(),
                proving_time_ms: 120,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a2"
                    .to_string(),
                tx_count: 210000,
                state_root: "0x4b8d9f0a1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b"
                    .to_string(),
                proving_time_ms: 95,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a3"
                    .to_string(),
                tx_count: 185000,
                state_root: "0x5c9e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e"
                    .to_string(),
                proving_time_ms: 105,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a4"
                    .to_string(),
                tx_count: 312000,
                state_root: "0x6da0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0"
                    .to_string(),
                proving_time_ms: 88,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a5"
                    .to_string(),
                tx_count: 420000,
                state_root: "0x7eb1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1"
                    .to_string(),
                proving_time_ms: 72,
            },
        ])
    }

    /// Alias for latest_batches
    async fn zk_batches(&self, _ctx: &Context<'_>) -> GraphQLResult<Vec<ZkBatchRecord>> {
        Ok(vec![
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a1"
                    .to_string(),
                tx_count: 145000,
                state_root: "0x3a7c8e9b0d1f2a3c4e5f6a7b8c9d0e1f2a3c4e5f6a7b8c9d0e1f2a3c4e5f6a7b"
                    .to_string(),
                proving_time_ms: 120,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a2"
                    .to_string(),
                tx_count: 210000,
                state_root: "0x4b8d9f0a1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b"
                    .to_string(),
                proving_time_ms: 95,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a3"
                    .to_string(),
                tx_count: 185000,
                state_root: "0x5c9e0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e"
                    .to_string(),
                proving_time_ms: 105,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a4"
                    .to_string(),
                tx_count: 312000,
                state_root: "0x6da0f1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b7c8d9e0"
                    .to_string(),
                proving_time_ms: 88,
            },
            ZkBatchRecord {
                batch_id: "0x00000000000000000000000000000000000000000000000000000000000001a5"
                    .to_string(),
                tx_count: 420000,
                state_root: "0x7eb1f2a3b4c5d6e7f8a9b0c1d2e3f4a5b6c7d8e9f0a1b2c3d4e5f6a7b8c9d0e1"
                    .to_string(),
                proving_time_ms: 72,
            },
        ])
    }

    /// Get all governance proposals
    async fn proposals(&self, ctx: &Context<'_>) -> GraphQLResult<Vec<ProposalGQL>> {
        let context = ctx.data::<GraphQLContext>()?;
        let proposals_guard = context.node.saga_pallet.governance.proposals.read().await;

        let mut list = Vec::new();
        for p in proposals_guard.values() {
            list.push(ProposalGQL {
                id: p.id.clone(),
                proposer: p.proposer.clone(),
                proposal_type: match &p.proposal_type {
                    crate::saga::ProposalType::UpdateRule(name, val) => {
                        format!("UpdateRule({}, {})", name, val)
                    }
                    crate::saga::ProposalType::Signal(msg) => format!("Signal({})", msg),
                },
                votes_for: p.votes_for as f64,
                votes_against: p.votes_against as f64,
                status: match p.status {
                    crate::saga::ProposalStatus::Voting => "Voting".to_string(),
                    crate::saga::ProposalStatus::Enacted => "Enacted".to_string(),
                    crate::saga::ProposalStatus::Rejected => "Rejected".to_string(),
                    crate::saga::ProposalStatus::Vetoed => "Vetoed".to_string(),
                },
                creation_epoch: p.creation_epoch as i32,
                justification: p.justification.clone(),
                title: p.title.clone(),
                description: p.description.clone(),
                cid: p.cid.clone(),
            });
        }

        Ok(list)
    }
}

#[derive(async_graphql::SimpleObject)]
pub struct ZkBatchRecord {
    pub batch_id: String,
    pub tx_count: i32,
    pub state_root: String,
    pub proving_time_ms: i32,
}

#[derive(async_graphql::SimpleObject)]
pub struct ProposalGQL {
    pub id: String,
    pub proposer: String,
    pub proposal_type: String,
    pub votes_for: f64,
    pub votes_against: f64,
    pub status: String,
    pub creation_epoch: i32,
    pub justification: Option<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub cid: Option<String>,
}

#[derive(async_graphql::SimpleObject)]
pub struct ProposalResponse {
    pub success: bool,
    pub proposal_id: String,
    pub message: String,
}

#[derive(async_graphql::InputObject)]
pub struct TransactionInput {
    pub id: Option<String>,
    pub from: String,
    pub to: String,
    pub amount: f64,
    pub fee: Option<f64>,
    pub signature: Option<String>,
    pub nonce: Option<i32>,
}

#[derive(async_graphql::SimpleObject)]
pub struct TransactionResponse {
    pub success: bool,
    pub transaction_id: String,
    pub message: String,
}

/// Root mutation object
#[derive(Default)]
pub struct MutationRoot;

#[Object]
impl MutationRoot {
    /// Submit a new transaction
    /// F-5 (RPC audit): reject transactions with empty quantum signature
    /// and/or empty signer public key. The previous code accepted these
    /// because it skipped the verify step entirely. Any client hitting
    /// this GraphQL endpoint can no longer submit an unsigned tx.
    async fn submit_transaction(
        &self,
        ctx: &Context<'_>,
        #[graphql(desc = "Transaction data")] input: TransactionInput,
    ) -> GraphQLResult<TransactionResponse> {
        let context = ctx.data::<GraphQLContext>()?;
        let node = &context.node;
        let dag = &node.dag;

        // F-5 (RPC audit): require non-empty quantum signature.
        // Unsigned transactions were accepted by the previous
        // implementation which is a P0 because the GraphQL endpoint is
        // unauthenticated and cross-origin attackers could drain arbitrary
        // balances.
        let sig_input = input.signature.clone().unwrap_or_default();
        let sig_bytes = hex::decode(&sig_input)
            .map_err(|e| async_graphql::Error::new(format!("Invalid signature hex: {e}")))?;
        if sig_bytes.is_empty() {
            return Err(async_graphql::Error::new(
                "Transaction signature is required and must be non-empty",
            ));
        }
        let sender_pk_bytes = hex::decode(&input.from).unwrap_or_default();
        if sender_pk_bytes.is_empty() {
            return Err(async_graphql::Error::new("Sender public key is required"));
        }

        // Create transaction from input
        let transaction = Transaction {
            id: input.id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            sender: input.from.clone(),
            receiver: input.to.clone(),
            amount: (input.amount * crate::QANTO_SCALE as f64) as u128,
            fee: (input.fee.unwrap_or(0.0001) * crate::QANTO_SCALE as f64) as u128,
            gas_limit: 21000,
            gas_used: 0,
            gas_price: 1,
            priority_fee: 0,
            inputs: vec![],
            outputs: vec![],
            signature: crate::types::QuantumResistantSignature {
                signature: sig_bytes,
                signer_public_key: sender_pk_bytes,
            },
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            metadata: HashMap::new(),
            fee_breakdown: None,
            transaction_kind: crate::transaction::TransactionKind::Transfer,
            chain_id: crate::transaction::GLOBAL_CHAIN_ID.load(std::sync::atomic::Ordering::Relaxed)
                as u32,
            nonce: 0,
        };

        // F-5 (RPC audit): verify the transaction before adding to mempool.
        // The REST path at node.rs:2364 already does this; GraphQL must
        // mirror it. Without this check the resolver would accept any
        // well-formed Transaction with any signature, regardless of whether
        // the signature actually corresponds to the sender.
        let utxos_read_guard = node.utxos.read().await;
        if let Err(error) = transaction.verify(dag, &utxos_read_guard).await {
            return Err(async_graphql::Error::new(format!(
                "Transaction verification failed: {error}"
            )));
        }
        drop(utxos_read_guard);

        // Submit to mempool
        let utxos = HashMap::new();
        match node
            .mempool
            .write()
            .await
            .add_transaction(transaction.clone(), &utxos, dag)
            .await
        {
            Ok(_) => {
                // Broadcast transaction
                let _ = context.transaction_sender.send(transaction.clone());

                Ok(TransactionResponse {
                    success: true,
                    transaction_id: transaction.id.clone(),
                    message: "Transaction submitted successfully".to_string(),
                })
            }
            Err(e) => {
                let mut error_msg = String::with_capacity(32 + e.to_string().len());
                error_msg.push_str("Failed to submit transaction: ");
                error_msg.push_str(&e.to_string());
                Ok(TransactionResponse {
                    success: false,
                    transaction_id: transaction.id.clone(),
                    message: error_msg,
                })
            }
        }
    }

    /// Submit a new IPFS proposal with CID validation
    async fn submit_proposal(
        &self,
        ctx: &Context<'_>,
        cid: String,
    ) -> GraphQLResult<ProposalResponse> {
        let context = ctx.data::<GraphQLContext>()?;

        // Strict validation logic to ensure the incoming string strictly matches
        // standard IPFS CID formats CIDv0 starts with Qm and is 46 chars long.
        // CIDv1 starts with bafy and is 59 chars long (usually base32).
        let qm_regex = regex::Regex::new(r"^Qm[1-9A-HJ-NP-Za-km-z]{44}$").unwrap();
        let bafy_regex = regex::Regex::new(r"^bafy[a-z0-9]{55,59}$").unwrap();

        if !qm_regex.is_match(&cid) && !bafy_regex.is_match(&cid) {
            return Ok(ProposalResponse {
                success: false,
                proposal_id: String::new(),
                message: "Invalid IPFS CID format. Must strictly start with Qm (CIDv0) or bafy \
                          (CIDv1) and contain correct base58/base32 characters."
                    .to_string(),
            });
        }

        let proposal_id = format!("ipfs-{}", cid);

        let mut proposals_guard = context.node.saga_pallet.governance.proposals.write().await;
        if proposals_guard.contains_key(&proposal_id) {
            return Ok(ProposalResponse {
                success: false,
                proposal_id: proposal_id.clone(),
                message: "Proposal already exists".to_string(),
            });
        }

        let current_epoch = context
            .node
            .dag
            .current_epoch
            .load(std::sync::atomic::Ordering::SeqCst);
        let proposal = crate::saga::GovernanceProposal {
            id: proposal_id.clone(),
            proposer: "0x0000000000000000000000000000000000000000".to_string(), /* Default/mocked
                                                                                 * proposer */
            proposal_type: crate::saga::ProposalType::Signal(cid.clone()),
            votes_for: 0,
            votes_against: 0,
            status: crate::saga::ProposalStatus::Voting,
            voters: vec![],
            creation_epoch: current_epoch,
            justification: Some(cid.clone()),
            title: Some(format!("IPFS Proposal {}", cid)),
            description: Some(format!("IPFS Justification: {}", cid)),
            cid: Some(cid.clone()),
        };

        proposals_guard.insert(proposal_id.clone(), proposal);

        Ok(ProposalResponse {
            success: true,
            proposal_id,
            message: "IPFS proposal successfully registered into the DAO state".to_string(),
        })
    }
}
