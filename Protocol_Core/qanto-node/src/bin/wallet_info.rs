use secrecy::Secret;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    use qanto::wallet::Wallet;
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "wallet.key".to_string());
    // Unlock with the same password rule as the wallet CLI and the node
    // (WALLET_PASSWORD env var, empty allowed) — an empty Secret only works
    // for unencrypted wallets, which made wallet_info fail on every real
    // (encrypted) wallet file.
    let passphrase = match std::env::var("WALLET_PASSWORD") {
        Ok(p) => Secret::new(p.trim().to_string()),
        Err(_) => Secret::new(String::new()),
    };
    let wallet = match Wallet::from_file(&path, &passphrase) {
        Ok(w) => w,
        Err(e) => {
            return Err(format!("Failed to load wallet from {path}: {e}").into());
        }
    };
    let (_sk, pk) = wallet.get_keypair().unwrap();
    println!("Public key hex: {}", hex::encode(pk.as_bytes()));
    println!("Account address(): {}", wallet.address());
    println!("Validator ID:    {}", wallet.validator_id());
    Ok(())
}
