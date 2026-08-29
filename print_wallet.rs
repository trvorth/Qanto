use qanto::wallet::Wallet;

fn main() {
    let wallet = Wallet::from_file("wallet.key", "").unwrap();
    let pk_bytes = &wallet.data.qr_public_key;
    let hex_pk = hex::encode(pk_bytes);
    println!("Public Key: {}", hex_pk);
    println!("Validator ID: {}", wallet.validator_id());
    println!("Address: {}", wallet.address());
}
