use std::{
    fs::{create_dir_all, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{Arc, Mutex},
};

use clap::{Arg, ArgAction, Command};
#[cfg(feature = "dhat-heap")]
use dhat;
use secrecy::SecretString;
use tracing_subscriber::{fmt, prelude::*, EnvFilter};

use crate::{config::Config, node::Node, wallet::Wallet};

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn validate_adaptive_mining_cli_request(requested: bool) -> io::Result<()> {
    crate::adaptive_mining::validate_adaptive_mining_activation(requested)
        .map_err(|reason| io::Error::new(io::ErrorKind::Unsupported, reason))
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("🚨 CRITICAL NODE EXCEPTION DETECTED: {}", info);
    }));

    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();
    let matches = Command::new("start_node")
        .about("Start a Qanto node")
        .arg(
            Arg::new("config")
                .short('c')
                .long("config")
                .value_name("FILE")
                .help("Configuration file path")
                .default_value("config.toml"),
        )
        .arg(
            Arg::new("wallet")
                .short('w')
                .long("wallet")
                .value_name("FILE")
                .help("Wallet file path (overrides config)"),
        )
        .arg(
            Arg::new("data-dir")
                .short('d')
                .long("data-dir")
                .value_name("DIR")
                .help("Data directory path (overrides config)"),
        )
        .arg(
            Arg::new("db-path")
                .long("db-path")
                .value_name("PATH")
                .help("Database path (overrides config)"),
        )
        .arg(
            Arg::new("log-file")
                .long("log-file")
                .value_name("FILE")
                .help("Log file path (overrides config)"),
        )
        .arg(
            Arg::new("mine")
                .long("mine")
                .action(clap::ArgAction::SetTrue)
                .help("Enable mining (default: true, use --no-mine for light client mode)"),
        )
        .arg(
            Arg::new("no-mine")
                .long("no-mine")
                .help("Disable mining")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("adaptive-mining")
                .long("adaptive-mining")
                .help("Unavailable: adaptive mining is fail-closed pending consensus hardening")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("no-adaptive-mining")
                .long("no-adaptive-mining")
                .help("Disable adaptive mining")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("celebrate")
                .long("celebrate")
                .help("Enable block celebration logging (overrides config)")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("export-key")
                .long("export-key")
                .help("Export the raw private key (requires password prompt)")
                .action(ArgAction::SetTrue),
        )
        .arg(
            Arg::new("show-mnemonic")
                .long("show-mnemonic")
                .help("Display the BIP-39 mnemonic (requires password prompt)")
                .action(ArgAction::SetTrue),
        )
        .get_matches();

    // Reject the explicit activation flag before loading configuration, creating
    // files, initializing telemetry, or opening a wallet.
    validate_adaptive_mining_cli_request(matches.get_flag("adaptive-mining"))?;

    // Load configuration
    let config_path = matches.get_one::<String>("config").unwrap();
    let mut config = Config::load(config_path)?;

    // Apply CLI overrides
    let adaptive_mining_flag = if matches.get_flag("adaptive-mining") {
        Some(true)
    } else if matches.get_flag("no-adaptive-mining") {
        Some(false)
    } else {
        None
    };

    // Handle celebrate flag
    if matches.get_flag("celebrate") {
        config.logging.enable_block_celebrations = true;
    }

    config.apply_cli_overrides(
        matches.get_one::<String>("wallet").cloned(),
        None, // p2p_identity not supported in this binary
        matches.get_one::<String>("data-dir").cloned(),
        matches.get_one::<String>("db-path").cloned(),
        matches.get_one::<String>("log-file").cloned(),
        None, // tls_cert not supported in this binary
        None, // tls_key not supported in this binary
        adaptive_mining_flag,
        None, // rpc_port
        None, // p2p_port
        None, // listen
        None, // bootnodes
    );

    // Revalidate CLI-derived state. This also protects against future override
    // paths that attempt to enable the contained adaptive miner.
    config.validate()?;

    // Initialize tracing (console + optional file) using config.logging.level
    //
    // The output FORMAT is selectable (readiness checklist row P3.3.5):
    // "text" (default) is the historical human-readable output; "json" emits
    // one structured JSON object per line, which is what a log aggregator
    // (Loki, Elastic, a SIEM) needs to index the node's output. Previously
    // the node could only emit plain text, so structured logging required a
    // fragile regex scrape.
    //
    // The two formatters are DIFFERENT TYPES (`fmt::Layer` vs
    // `fmt::Layer<..., Json>`), so the subscriber chain is built separately
    // for each format rather than sharing one layer.
    let env_filter =
        EnvFilter::try_new(config.logging.level.clone()).unwrap_or_else(|_| EnvFilter::new("info"));
    let log_format = config.logging.format.clone();
    // OpenTelemetry OTLP tracing (src/otel.rs): enabled only when
    // QANTO_OTLP_ENDPOINT is set; when unset the layer is `None` and the
    // subscriber chain is byte-identical to the pre-OpenTelemetry setup. The
    // handle is held for the process lifetime (export batch flush on drop).
    let otel = crate::otel::init();
    let otel_layer = otel.layer();

    if log_format == crate::config::LOG_FORMAT_JSON {
        // Structured JSON output.
        let console_layer = fmt::layer().json().with_target(true);

        if let Some(ref log_path) = config.log_file_path {
            if let Some(parent) = Path::new(log_path).parent() {
                // Ensure parent directory exists for log file
                let _ = create_dir_all(parent);
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path)?;
            let file = Arc::new(Mutex::new(file));
            let file_layer = fmt::layer()
                .json()
                .with_ansi(false)
                .with_target(true)
                .with_writer(move || LockedWriter { file: file.clone() });
            tracing_subscriber::registry()
                .with(env_filter)
                .with(otel_layer)
                .with(console_layer)
                .with(file_layer)
                .init();
        } else {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(otel_layer)
                .with(console_layer)
                .init();
        }
    } else {
        // Human-readable text output — the historical behaviour, unchanged.
        let console_layer = fmt::layer().with_target(true);

        if let Some(ref log_path) = config.log_file_path {
            if let Some(parent) = Path::new(log_path).parent() {
                // Ensure parent directory exists for log file
                let _ = create_dir_all(parent);
            }
            let file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(log_path)?;
            let file = Arc::new(Mutex::new(file));
            let file_layer = fmt::layer()
                .with_ansi(false)
                .with_target(true)
                .with_writer(move || LockedWriter { file: file.clone() });
            tracing_subscriber::registry()
                .with(env_filter)
                .with(otel_layer)
                .with(console_layer)
                .with(file_layer)
                .init();
        } else {
            tracing_subscriber::registry()
                .with(env_filter)
                .with(otel_layer)
                .with(console_layer)
                .init();
        }
    }
    // Log the OpenTelemetry init result only now: before the subscriber
    // existed the event would have been dropped.
    otel.log_status();

    // Validate configuration addresses
    if config.genesis_validator.len() != 64 || hex::decode(&config.genesis_validator).is_err() {
        return Err(format!(
            "Invalid genesis_validator address format: {}",
            config.genesis_validator
        )
        .into());
    }
    if config.contract_address.len() != 64 || hex::decode(&config.contract_address).is_err() {
        return Err(format!(
            "Invalid contract_address format: {}",
            config.contract_address
        )
        .into());
    }

    // Check mining configuration
    let mining_enabled = if matches.get_flag("no-mine") {
        false // Light client mode
    } else {
        // Default to true if neither flag is set
        // If --mine is provided, use it; otherwise default to true
        matches.get_flag("mine") || !matches.get_flag("no-mine")
    };

    // Set test difficulty for easier mining
    config.difficulty = 1; // Set to minimum allowed difficulty for testing

    // Apply mining flag to config
    config.mining_enabled = mining_enabled;

    let mode = if mining_enabled {
        "full node"
    } else {
        "light client"
    };

    println!("Configuration loaded successfully:");
    println!(
        "  Genesis Validator: {genesis}",
        genesis = config.genesis_validator
    );
    println!(
        "  Contract Address: {contract}",
        contract = config.contract_address
    );
    println!(
        "  Test Difficulty: {difficulty}",
        difficulty = config.difficulty
    );
    println!(
        "  Mining enabled: {enabled} ({mode})",
        enabled = config.mining_enabled,
        mode = mode
    );

    // Handle sensitive key export operations FIRST — these are the ONLY paths
    // that require an interactive password prompt. They exit before node boot.
    if matches.get_flag("export-key") {
        use crate::password_utils::prompt_for_password;
        println!("⚠️  Exporting private key requires authentication.");
        let password = prompt_for_password(false, Some("Enter wallet password:"))?;
        let wallet = Wallet::from_file(&config.wallet_path, &password)?;
        println!("Address: {}", wallet.address());
        println!("Private Key (hex): {}", wallet.export_private_key_hex());
        println!("⚠️  NEVER share this private key. Store it securely offline.");
        return Ok(());
    }

    if matches.get_flag("show-mnemonic") {
        use crate::password_utils::prompt_for_password;
        println!("⚠️  Displaying mnemonic requires authentication.");
        let password = prompt_for_password(false, Some("Enter wallet password:"))?;
        let wallet = Wallet::from_file(&config.wallet_path, &password)?;
        match wallet.get_mnemonic() {
            Some(mnemonic) => {
                println!("BIP-39 Mnemonic Phrase:");
                println!("{}", mnemonic);
                println!("⚠️  NEVER share this mnemonic. Store it securely offline.");
            }
            None => {
                println!("This wallet was imported without a mnemonic phrase.");
            }
        }
        return Ok(());
    }

    // Wallet password resolution. Fail closed: an UNSET or EMPTY password is
    // refused, because the previous default silently booted production nodes
    // with an empty-password wallet (anyone with file access could decrypt
    // the key). Ephemeral dev/test networks can opt in explicitly with
    // QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 (their scripts set this).
    let pass = std::env::var("WALLET_PASSWORD").unwrap_or_default();
    if pass.trim().is_empty()
        && std::env::var("QANTO_ALLOW_INSECURE_EMPTY_PASSWORD").as_deref() != Ok("1")
    {
        return Err(
            "WALLET_PASSWORD is unset or empty. Refusing to start the node with an empty-password \
             wallet. Set WALLET_PASSWORD to a non-empty secret, or set \
             QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 for an ephemeral dev/test network."
                .into(),
        );
    }
    if pass.trim().is_empty() {
        tracing::warn!(
            "SECURITY: WALLET_PASSWORD is empty and QANTO_ALLOW_INSECURE_EMPTY_PASSWORD=1 is set. \
             This is acceptable ONLY for ephemeral local/test networks."
        );
    }

    let password = SecretString::new(pass);
    let wallet = Wallet::from_file(&config.wallet_path, &password)?;
    let wallet = Arc::new(wallet);

    let node = Node::new(
        config.clone(),
        config_path.to_string(),
        wallet,
        &config.p2p_identity_path,
        "start_node_peer_cache.json".to_string(),
    )
    .await?;
    node.start().await?;

    Ok(())
}

// Custom writer that safely writes to a shared File using a mutex
struct LockedWriter {
    file: Arc<Mutex<std::fs::File>>,
}

impl Write for LockedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut f = self
            .file
            .lock()
            .map_err(|_| io::Error::other("log file mutex poisoned"))?;
        f.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut f = self
            .file
            .lock()
            .map_err(|_| io::Error::other("log file mutex poisoned"))?;
        f.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_mining_cli_request_fails_before_startup() {
        validate_adaptive_mining_cli_request(false).unwrap();

        let error = validate_adaptive_mining_cli_request(true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(
            error.to_string(),
            crate::adaptive_mining::ADAPTIVE_MINING_DISABLED_REASON
        );
    }
}
