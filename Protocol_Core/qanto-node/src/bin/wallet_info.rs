use secrecy::Secret;

fn main() {
    use qanto::wallet::Wallet;
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "wallet.key".to_string());
    let wallet = match Wallet::from_file(&path, &Secret::new(String::new())) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("Failed to load wallet from {path}: {e}");
            std::process::exit(1);
        }
    };
    let (_sk, pk) = wallet.get_keypair().unwrap();
    println!("Public key hex: {}", hex::encode(pk.as_bytes()));
    println!("Account address(): {}", wallet.address());
    println!("Validator ID:    {}", wallet.validator_id());
}
