// src/qanto.rs

use std::{
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use anyhow::Result;
use clap::{Parser, Subcommand};
use signal_hook::{
    consts::{SIGINT, SIGTERM},
    iterator::Signals,
};
use tracing::{error, info};
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

use crate::{
    config::Config,
    diagnostics::{cli::DiagnosticsArgs, DiagnosticsEngine},
    node::Node,
    password_utils::prompt_for_password,
    wallet::Wallet,
};

#[derive(Parser, Debug)]
#[command(author, version, about = "Qanto Node CLI", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    #[arg(
        short,
        long,
        default_value = "config.toml",
        help = "Path to configuration file"
    )]
    config: String,
    #[arg(short, long, help = "Path to wallet key file (overrides config)")]
    wallet: Option<String>,
    #[arg(long, help = "Path to P2P identity key file (overrides config)")]
    p2p_identity: Option<String>,
    #[arg(long, help = "Path to peer cache file (overrides config)")]
    peer_cache: Option<String>,
    #[arg(long, help = "Data directory path (overrides config)")]
    data_dir: Option<String>,
    #[arg(long, help = "Database path (overrides config)")]
    db_path: Option<String>,
    #[arg(long, help = "Log file path (overrides config)")]
    log_file: Option<String>,
    #[arg(long, help = "TLS certificate path (overrides config)")]
    tls_cert: Option<String>,
    #[arg(long, help = "TLS private key path (overrides config)")]
    tls_key: Option<String>,
    /// Clean database on startup
    #[arg(long)]
    clean: bool,
    /// Enable debug mode with detailed logging
    #[arg(
        long,
        help = "Enable debug mode with detailed mining and strata logging"
    )]
    debug_mode: bool,
    /// Enable public mining mode
    #[arg(long, help = "Enable mining (overrides config)")]
    mine: bool,
    #[arg(long, help = "RPC port to bind to (overrides config)")]
    rpc_port: Option<u16>,
    #[arg(long, help = "P2P port to bind to (overrides config)")]
    p2p_port: Option<u16>,
    #[arg(long, help = "Listen multiaddress to bind to (overrides config)")]
    listen: Option<String>,
    #[arg(long, help = "Bootnode peer multiaddresses to connect to (overrides config)", num_args = 0..)]
    bootnode: Vec<String>,
    #[command(flatten)]
    diagnostics: Box<DiagnosticsArgs>,
}

#[derive(Subcommand, Debug)]
#[allow(clippy::large_enum_variant)]
enum Commands {
    /// Starts the Qanto node
    Start,
    /// Generates a new wallet
    GenerateWallet {
        #[arg(
            short,
            long,
            default_value = "wallet.key",
            help = "Output path for wallet key file"
        )]
        output: String,
    },

    /// Export the raw private key from a wallet file (requires password)
    ExportKey {
        /// Path to the wallet key file
        #[arg(short, long, default_value = "wallet.key")]
        wallet: String,
    },

    /// Display the BIP-39 mnemonic for a wallet file (requires password)
    ShowMnemonic {
        /// Path to the wallet key file
        #[arg(short, long, default_value = "wallet.key")]
        wallet: String,
    },

    /// Rotate the node's P2P identity key (Ed25519 / libp2p).
    ///
    /// This is an OPERATIONAL rotation: it changes the PeerId only. The
    /// validator's on-chain identity is derived from its ML-DSA-65 public
    /// key, not from this key, so rotating it has NO consensus effect and
    /// does not touch the validator set, the leader schedule, or the
    /// genesis document.
    ///
    /// The node MUST be stopped first — the live swarm cannot swap its
    /// keypair in place. Without --force the command refuses to run unless
    /// it can confirm the node is not holding the key.
    RotateP2PIdentity {
        /// Path to the P2P identity key file (protobuf-encoded Ed25519)
        #[arg(short, long, default_value = "p2p_identity.key")]
        path: String,

        /// Rotate even if the node may be running
        #[arg(long)]
        force: bool,
    },
}

/// Rotate the node's P2P identity key.
///
/// # What this does and does not change
///
/// The libp2p Ed25519 keypair IS the node's network identity (its PeerId).
/// Rotating it makes remote peers see a different node; it does NOT change
/// the validator's on-chain identity, which is derived from the ML-DSA-65
/// public key (`protocol_identity::validator_id_v2`) and is fixed in the
/// genesis document. There is therefore no consensus effect, no slashing
/// interaction, and no governance requirement.
///
/// # Safety
///
/// The node must be stopped: the swarm is built once at startup from this
/// key, so replacing the file under a running node has no effect until a
/// restart and could leave an operator believing they rotated when they
/// did not. The command refuses to proceed without `--force` unless it can
/// confirm the file is not currently in use.
///
/// The old key is backed up to `<path>.previous` before the new one is
/// written, so a rotation can be undone.
fn rotate_p2p_identity(path: &str, force: bool) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let key_path = Path::new(path);
    let existing = fs::read(key_path).map_err(|e| {
        anyhow::anyhow!(
            "cannot read the P2P identity key at '{path}': {e}. There is nothing to rotate — the \
             node generates a key on first start."
        )
    })?;

    let old_keypair =
        libp2p::identity::Keypair::from_protobuf_encoding(&existing).map_err(|e| {
            anyhow::anyhow!(
                "the file at '{path}' is not a valid libp2p identity key: {e}. Refusing to \
                 overwrite it."
            )
        })?;
    let old_peer_id = libp2p::PeerId::from_public_key(&old_keypair.public());

    // Refuse to rotate under a running node unless forced. There is no
    // portable way to ask the OS whether another process holds the file,
    // so the check is a loud warning plus the requirement of --force.
    if !force {
        eprintln!("WARNING: the node must be STOPPED before rotating its P2P identity.");
        eprintln!("         The live swarm cannot swap its keypair in place, so a rotation");
        eprintln!("         while the node runs has no effect until restart.");
        eprintln!();
        eprintln!("Stop the node, then re-run with --force to confirm.");
        anyhow::bail!("refusing to rotate without --force while the node may be running");
    }

    // Back up the old key so the rotation is reversible.
    let backup_path = format!("{path}.previous");
    fs::write(&backup_path, &existing)
        .map_err(|e| anyhow::anyhow!("failed to back up the old key to '{backup_path}': {e}"))?;
    let _ = fs::set_permissions(&backup_path, fs::Permissions::from_mode(0o600));

    // Generate and encode the replacement.
    let new_keypair = libp2p::identity::Keypair::generate_ed25519();
    let new_bytes = new_keypair
        .to_protobuf_encoding()
        .map_err(|e| anyhow::anyhow!("failed to encode the new P2P key: {e:?}"))?;
    let new_peer_id = libp2p::PeerId::from_public_key(&new_keypair.public());

    // Atomic replace: write a temp file, set 0600, then rename over the
    // target. A crash mid-rotation must never leave a truncated key.
    let tmp_path = format!("{path}.tmp.{}", std::process::id());
    {
        use std::io::Write as _;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        let mut file = opts
            .open(&tmp_path)
            .map_err(|e| anyhow::anyhow!("failed to create '{tmp_path}': {e}"))?;
        file.write_all(&new_bytes)
            .map_err(|e| anyhow::anyhow!("failed to write '{tmp_path}': {e}"))?;
        file.flush()?;
        let perms = fs::Permissions::from_mode(0o600);
        fs::set_permissions(&tmp_path, perms)?;
    }
    fs::rename(&tmp_path, key_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        anyhow::anyhow!("failed to replace '{path}': {e}")
    })?;

    println!("P2P identity rotated.");
    println!("  old PeerId: {old_peer_id}");
    println!("  new PeerId: {new_peer_id}");
    println!("  key file:   {path} (mode 0600)");
    println!("  backup:     {backup_path}");
    println!();
    println!("Restart the node to use the new identity.");
    println!("To undo: stop the node and mv '{backup_path}' '{path}'.");
    Ok(())
}

pub async fn run() -> Result<()> {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("🚨 CRITICAL NODE EXCEPTION DETECTED: {}", info);
    }));

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // OpenTelemetry OTLP tracing (src/otel.rs): enabled only when
    // QANTO_OTLP_ENDPOINT is set; when unset the layer is `None` and the
    // subscriber chain is byte-identical to the pre-OpenTelemetry setup. The
    // handle is held for the process lifetime so the provider keeps exporting
    // and is flushed/shutdown on drop.
    let otel = crate::otel::init();
    let otel_layer = otel.layer();
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(otel_layer)
        .with(fmt::layer().with_target(true))
        .try_init();
    // Log the init result only now: before the subscriber existed the event
    // would have been dropped.
    otel.log_status();

    let cli = Cli::parse();

    match cli.command {
        Some(Commands::GenerateWallet { output }) => {
            println!("Generating new wallet...");
            let password = prompt_for_password(true, None)
                .map_err(|e| anyhow::anyhow!("Password error: {e}"))?;
            let wallet = Wallet::new()?;
            // Correctly save the wallet with the SecretString.
            wallet.save_to_file(&output, &password)?;
            println!(
                "New wallet saved to {}. Address: {}",
                output,
                wallet.address()
            );
            println!("IMPORTANT: Please back up this file securely and remember your password.");
        }
        Some(Commands::ExportKey {
            wallet: wallet_path,
        }) => {
            // SENSITIVE OPERATION: Interactive password prompt required
            println!("⚠️  Exporting private key requires authentication.");
            let password = prompt_for_password(false, Some("Enter wallet password:"))
                .map_err(|e| anyhow::anyhow!("Password error: {e}"))?;
            let wallet_instance = Wallet::from_file(&wallet_path, &password)?;
            println!("Address: {}", wallet_instance.address());
            println!(
                "Private Key (hex): {}",
                wallet_instance.export_private_key_hex()
            );
            println!("⚠️  NEVER share this private key. Store it securely offline.");
        }
        Some(Commands::ShowMnemonic {
            wallet: wallet_path,
        }) => {
            // SENSITIVE OPERATION: Interactive password prompt required
            println!("⚠️  Displaying mnemonic requires authentication.");
            let password = prompt_for_password(false, Some("Enter wallet password:"))
                .map_err(|e| anyhow::anyhow!("Password error: {e}"))?;
            let wallet_instance = Wallet::from_file(&wallet_path, &password)?;
            match wallet_instance.get_mnemonic() {
                Some(mnemonic) => {
                    println!("BIP-39 Mnemonic Phrase:");
                    println!("{}", mnemonic);
                    println!("⚠️  NEVER share this mnemonic. Store it securely offline.");
                }
                None => {
                    println!("This wallet was imported without a mnemonic phrase.");
                }
            }
        }
        Some(Commands::RotateP2PIdentity { path, force }) => {
            rotate_p2p_identity(&path, force)?;
        }
        None | Some(Commands::Start) => {
            let config = cli.config;
            let wallet = cli.wallet;
            let p2p_identity = cli.p2p_identity;
            let peer_cache = cli.peer_cache;
            let data_dir = cli.data_dir;
            let db_path = cli.db_path;
            let log_file = cli.log_file;
            let tls_cert = cli.tls_cert;
            let tls_key = cli.tls_key;
            let clean = cli.clean;
            let debug_mode = cli.debug_mode;
            let mine = cli.mine;
            let rpc_port = cli.rpc_port;
            let p2p_port = cli.p2p_port;
            let listen = cli.listen;
            let bootnode = cli.bootnode;
            let diagnostics = cli.diagnostics;

            println!("Qanto node starting...");
            let config_path = Path::new(&config);
            if !config_path.exists() {
                anyhow::bail!("Configuration file not found: {}", config_path.display());
            }
            println!("Configuration loaded from '{}'.", config_path.display());

            let mut node_config = Config::load(&config)?;

            // Honor the local node policy for the ΛΣ-ΩMEGA stability gate.
            // This is NOT a consensus setting: ΩMEGA's accept/reject decision is
            // node-local and is never part of block finalization. On a fresh
            // testnet the heuristic rejects every transaction, so testnet configs
            // disable it to keep value transfer usable. `reflect_on_action` already
            // honors the QANTO_OMEGA_DISABLE environment flag.
            if node_config.omega_disabled {
                std::env::set_var("QANTO_OMEGA_DISABLE", "true");
                info!(
                    "ΛΣ-ΩMEGA pre-transaction gate disabled by node configuration (testnet \
                     policy)."
                );
            }

            let bootnodes_opt = if bootnode.is_empty() {
                None
            } else {
                Some(bootnode)
            };

            // Apply CLI overrides including network overrides
            node_config.apply_cli_overrides(
                wallet,
                p2p_identity,
                data_dir,
                db_path,
                log_file,
                tls_cert,
                tls_key,
                None, // adaptive_mining_enabled not supported in this binary
                rpc_port,
                p2p_port,
                listen,
                bootnodes_opt,
            );

            if mine {
                node_config.mining_enabled = true;
            }

            let db_path = node_config.db_path.clone();

            info!("Checking for clean flag");
            if clean {
                println!("'--clean' flag detected. Removing old database directory: {db_path}");
                if Path::new(&db_path).exists() {
                    info!("Removing existing database directory: {db_path}");
                    if let Err(e) = fs::remove_dir_all(&db_path) {
                        anyhow::bail!("Failed to remove database directory '{db_path}': {e}");
                    }
                    println!("Database directory removed successfully.");
                    info!("Database directory removed successfully");
                } else {
                    info!("No existing database directory to remove");
                }
            } else {
                info!("Clean flag not set, proceeding without database removal");
            }

            info!("Node running seamlessly without interactive password prompt.");
            // Use environment variable if set, otherwise default to empty password for
            // seamless startup
            let password_str = std::env::var("WALLET_PASSWORD").unwrap_or_else(|_| String::new());
            let password = secrecy::SecretString::new(password_str.trim().to_string());
            info!("Wallet password loaded (defaulting to empty if not provided)");

            // Use paths from config instead of hardcoded values
            let wallet_path = node_config.wallet_path.clone();
            let p2p_identity_path = node_config.p2p_identity_path.clone();

            // Load wallet or generate new one headlessly if it doesn't exist
            let wallet_instance = if !Path::new(&wallet_path).exists() {
                info!(
                    "Wallet file not found at {}. Generating a new one headlessly...",
                    wallet_path
                );
                let new_wallet = Wallet::new()?;
                new_wallet.save_to_file(&wallet_path, &password)?;
                info!(
                    "Generated new wallet at {} with address: {}",
                    wallet_path,
                    new_wallet.address()
                );
                node_config.genesis_validator = new_wallet.validator_id();
                node_config.save(&config)?;

                // Create/update the genesis document to match the new wallet.
                // Honor QANTO_GENESIS_FILE (multi-node testnets pin the path)
                // and the configured network identity: hardcoding either made
                // the first-run bootstrap write a genesis the loader then
                // rejected for a differently-configured node.
                let genesis_path = std::env::var("QANTO_GENESIS_FILE")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| std::path::PathBuf::from("config/genesis.json"));
                let (_sk, pk) = new_wallet.get_keypair()?;
                let pk_hex = hex::encode(pk.as_bytes());
                let account_address = new_wallet.address();
                let wallet_validator = new_wallet.validator_id();

                // Only (re)generate when the existing document cannot be used:
                // unparseable/invalid (e.g. the stale pre-V2 sample), or bound
                // to a different wallet. A valid document for this wallet —
                // including a shared multi-node genesis — is never clobbered.
                let existing_validator = std::fs::read_to_string(&genesis_path)
                    .ok()
                    .and_then(|raw| {
                        serde_json::from_str::<crate::absolute_genesis::GenesisDocument>(&raw).ok()
                    })
                    .and_then(|document| {
                        crate::absolute_genesis::compute_genesis_commitments(&document)
                            .ok()
                            .map(|_| document.genesis_validator)
                    });

                if existing_validator.as_deref() == Some(wallet_validator.as_str()) {
                    info!(
                        "Genesis document at {} already matches this wallet; leaving it untouched",
                        genesis_path.display()
                    );
                } else {
                    if genesis_path.exists() {
                        info!(
                            "Genesis document at {} is invalid or belongs to another wallet; \
                             regenerating",
                            genesis_path.display()
                        );
                    }
                    let genesis = serde_json::json!({
                        "protocolVersion": 2u32,
                        "networkId": node_config.network_id.clone(),
                        "chainId": node_config.chain_id.unwrap_or(1234),
                        "genesisTimestamp": 1717250400u64,
                        "genesisValidator": wallet_validator,
                        "genesisValidatorPublicKey": pk_hex,
                        "contractAddress": "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394",
                        // Derived from the canonical constants in lib.rs, NOT
                        // hardcoded. This bootstrap used to emit a SINGLE
                        // allocation of the ENTIRE 21B supply with
                        // role = "testnet-prefund", which contradicts the
                        // declared tokenomics (nothing left to emit) and is
                        // what clobbered the tracked config/genesis.json with
                        // an illegal shape. Shared with create_genesis so the
                        // two paths cannot diverge again.
                        "tokenomics": crate::genesis_tokenomics_json(),
                        "allocations": crate::genesis_prefund_allocations_json(
                            &account_address,
                            &pk_hex,
                        )
                    });

                    let serialized_genesis = serde_json::to_string_pretty(&genesis)?;
                    if let Some(parent) = genesis_path.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&genesis_path, &serialized_genesis)?;
                    info!("Created {} matching new wallet", genesis_path.display());

                    // Compute and save manifest hash
                    let document: crate::absolute_genesis::GenesisDocument =
                        serde_json::from_str(&serialized_genesis)?;
                    let (manifest_hash, _state_root) =
                        crate::absolute_genesis::compute_genesis_commitments(&document)?;
                    node_config.genesis_manifest_hash = Some(manifest_hash.clone());
                    node_config.save(&config)?;
                    info!("Updated genesis_manifest_hash in config");
                }

                new_wallet
            } else {
                Wallet::from_file(&wallet_path, &password)?
            };
            let wallet_arc = Arc::new(wallet_instance);

            // Create shutdown flag
            let shutdown = Arc::new(AtomicBool::new(false));
            let shutdown_clone = shutdown.clone();

            // Setup signal handlers
            let mut signals = Signals::new([SIGINT, SIGTERM])?;
            std::thread::spawn(move || {
                for sig in signals.forever() {
                    match sig {
                        SIGINT => {
                            info!("Received SIGINT (Ctrl+C). Initiating graceful shutdown...");
                            shutdown_clone.store(true, Ordering::Relaxed);
                            break;
                        }
                        SIGTERM => {
                            info!("Received SIGTERM. Initiating graceful shutdown...");
                            shutdown_clone.store(true, Ordering::Relaxed);
                            break;
                        }
                        _ => {}
                    }
                }
            });

            println!("Initializing Qanto services... (Press Ctrl+C for graceful shutdown)");

            // Initialize diagnostics engine
            let diagnostics_engine = Arc::new(DiagnosticsEngine::new(debug_mode));

            // Process diagnostics CLI commands if any
            if diagnostics.show_mining_stats
                || diagnostics.analyze_issues
                || diagnostics.export_diagnostics.is_some()
            {
                crate::diagnostics::cli::process_diagnostics_commands(
                    &diagnostics,
                    &diagnostics_engine,
                )
                .await?;
                return Ok(());
            }

            if debug_mode {
                println!("🔍 Debug mode enabled - detailed logging active");
                info!("Debug mode enabled with comprehensive diagnostics");
            }

            // Default peer cache under the node data dir so multiple local nodes do not
            // collide.
            let peer_cache_path =
                peer_cache.unwrap_or_else(|| format!("{}/peer_cache.json", node_config.data_dir));

            let node = Node::new(
                node_config,
                config.clone(),
                wallet_arc.clone(),
                &p2p_identity_path,
                peer_cache_path,
            )
            .await?;

            // Hold the node in an Arc so we can trigger shutdown while it runs
            let node = Arc::new(node);

            // Start background DAG preloading task (non-blocking)
            let qdag_gen_for_preload = node.dag.qdag_generator.clone();
            let shutdown_for_preload = shutdown.clone();
            tokio::spawn(async move {
                info!("🚀 Starting background DAG preloading for epochs 0-9...");
                for epoch in 0..10 {
                    if shutdown_for_preload.load(Ordering::Relaxed) {
                        info!("⚠️ Shutdown requested during DAG preloading. Aborting preloading.");
                        break;
                    }

                    let qdag_gen = qdag_gen_for_preload.clone();
                    let handle = tokio::task::spawn_blocking(move || {
                        tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .unwrap()
                            .block_on(qdag_gen.get_qdag(epoch as u64))
                    });

                    match handle.await {
                        Ok(_) => {
                            info!(
                                "✅ Background DAG preloading for epoch {}/9 complete",
                                epoch
                            );
                        }
                        Err(e) => {
                            error!("❌ Failed to preload DAG for epoch {}: {}", epoch, e);
                        }
                    }
                }
                info!("🎯 Background DAG preloading completed for all epochs");
            });

            info!(
                "🌟 Node services starting immediately (DAG preloading continues in background)..."
            );

            // Start node with shutdown monitoring using tokio::select!
            let node_for_task = node.clone();
            let node_handle = tokio::spawn(async move { node_for_task.start().await });

            // Wire OS signals to the coordinated cancellation token
            let cleanup_for_signals = node.resource_cleanup.clone();
            let shutdown_signal_flag = shutdown.clone();
            std::thread::spawn(move || {
                let mut signals =
                    Signals::new([SIGINT, SIGTERM]).expect("Failed to register signal handlers");
                for sig in signals.forever() {
                    match sig {
                        SIGINT => {
                            info!("Received SIGINT (Ctrl+C). Initiating graceful shutdown...");
                            shutdown_signal_flag.store(true, Ordering::Relaxed);
                            cleanup_for_signals.request_shutdown();
                            break;
                        }
                        SIGTERM => {
                            info!("Received SIGTERM. Initiating graceful shutdown...");
                            shutdown_signal_flag.store(true, Ordering::Relaxed);
                            cleanup_for_signals.request_shutdown();
                            break;
                        }
                        _ => {}
                    }
                }
            });

            // Concurrently await either cancellation or node task completion
            let shutdown_token = node.resource_cleanup.get_cancellation_token();
            tokio::select! {
                _ = shutdown_token.cancelled() => {
                    info!("Shutdown requested via cancellation token; stopping node...");
                    // Unconditionally await the node's shutdown to completion
                    info!("Waiting for node shutdown to complete...");
                    if let Err(e) = node.shutdown().await {
                        error!("Node shutdown error: {}", e);
                    } else {
                        info!("Node shutdown completed successfully.");
                    }
                }
                res = node_handle => {
                    match res {
                        Ok(Ok(_)) => {
                            info!("Node stopped normally.");
                            // Still ensure proper shutdown even if node stopped normally
                            if let Err(e) = node.shutdown().await {
                                error!("Node shutdown error: {}", e);
                            }
                        }
                        Ok(Err(e)) => {
                            error!("Node runtime error: {}", e);
                            // Ensure shutdown even on error
                            if let Err(shutdown_err) = node.shutdown().await {
                                error!("Node shutdown error after runtime error: {}", shutdown_err);
                            }
                            return Err(anyhow::anyhow!("Node runtime error: {e}"));
                        }
                        Err(e) => {
                            if e.is_cancelled() {
                                info!("Node task was cancelled.");
                            } else {
                                error!("Node task panicked: {}", e);
                            }
                            // Ensure shutdown even on panic/cancellation
                            if let Err(shutdown_err) = node.shutdown().await {
                                error!("Node shutdown error after task failure: {}", shutdown_err);
                            }
                            if !e.is_cancelled() {
                                return Err(anyhow::anyhow!("Node task panicked: {e}"));
                            }
                        }
                    }
                }
            }

            info!("Qanto node has shut down gracefully.");
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn placeholder() {
        // Reference test to prevent test runner warnings
    }
}
