use secrecy::Secret;

fn main() {
    use qanto::wallet::Wallet;
    let wallet = Wallet::from_file("wallet.key", &Secret::new(String::new())).unwrap();
    let (_sk, pk) = wallet.get_keypair().unwrap();
    let pk_hex = hex::encode(pk.as_bytes());
    let validator_id = wallet.validator_id();
    let account_address = wallet.address();

    let genesis = serde_json::json!({
        "protocolVersion": 2,
        "networkId": "qanto-local-testnet",
        "chainId": 1234,
        "genesisTimestamp": 1717250400u64,
        "genesisValidator": validator_id,
        "genesisValidatorPublicKey": pk_hex,
        "contractAddress": "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394",
        "tokenomics": {
            "symbol": "QNTO",
            "maxSupply": "21000000000",
            "tokenDecimals": 9,
            "smallestUnitsPerQanto": "1000000000",
            "maxSupplyBaseUnits": "21000000000000000000"
        },
        "allocations": [
            {
                "address": account_address,
                "accountPublicKey": hex::encode(pk.as_bytes()),
                "amountQanto": "21000000000",
                "amountBaseUnits": "21000000000000000000",
                "role": "testnet-prefund"
            }
        ]
    });

    std::fs::write(
        "config/genesis.json",
        serde_json::to_string_pretty(&genesis).unwrap(),
    )
    .unwrap();
    println!("Created config/genesis.json");
}
