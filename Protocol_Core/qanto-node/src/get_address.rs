// src/get_address.rs

use clap::{Arg, Command};
use secrecy::SecretString;

use crate::{config::Config, wallet::Wallet};

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let matches = Command::new("get_address")
        .about("Get wallet address from configuration")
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
        .get_matches();

    // Load configuration
    let config_path = matches.get_one::<String>("config").unwrap();
    let config = Config::load(config_path)?;

    // Use CLI wallet path or config wallet path
    let wallet_path = matches
        .get_one::<String>("wallet")
        .map(|s| s.to_string())
        .unwrap_or_else(|| config.wallet_path.clone());

    // Frictionless: use environment variable if set, otherwise default to empty
    // password.
    let pass = std::env::var("WALLET_PASSWORD").unwrap_or_default();

    let password = SecretString::new(pass);
    let wallet = Wallet::from_file(&wallet_path, &password)?;
    println!("Wallet address: {}", wallet.address());
    println!("Validator ID: {}", wallet.validator_id());
    if let Ok((_, pk)) = wallet.get_keypair() {
        println!("ValidatorPublicKeyHex: {}", hex::encode(pk.0));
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
