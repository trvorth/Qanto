//! Generate a V2 genesis document.
//!
//! # Why this tool exists in this form
//!
//! The previous version of this binary had two defects, both found by
//! measurement rather than by inspection:
//!
//! 1. **It produced a genesis that contradicts the protocol's own tokenomics.**
//!    It emitted a SINGLE allocation of the ENTIRE 21,000,000,000 QAN supply
//!    (`role = "testnet-prefund"`), while the canonical constants declare a
//!    **20% prefund** — `ECO_DEV_ALLOC` (15% = 3.15B QAN) plus
//!    `LIQUIDITY_ALLOC` (5% = 1.05B QAN) = 4.2B QAN — with the remaining 80%
//!    emitted over time (`lib.rs`). A genesis built by this tool therefore had
//!    nothing left to emit, and block rewards then minted ON TOP of an
//!    already-full supply.
//!
//! 2. **It silently destroyed a tracked file.** It wrote to the hardcoded path
//!    `config/genesis.json` — a file under version control — with no prompt and
//!    no `--force`. Running it overwrote the repository's correct template with
//!    the non-compliant shape above.
//!
//! Both are fixed here: the output now matches the declared tokenomics,
//! and the destination must be named explicitly and is never overwritten
//! without `--force`.

use secrecy::Secret;

const QAN: u128 = 1_000_000_000; // 9 decimals

fn main() -> Result<(), String> {
    use qanto::wallet::Wallet;

    // ---- arguments -------------------------------------------------------
    // There is deliberately NO default output path: writing to a tracked
    // file silently is exactly the defect this tool used to have.
    let mut out: Option<String> = None;
    let mut wallet_path = "wallet.key".to_string();
    let mut force = false;
    let mut network_id = "qanto-local-testnet".to_string();
    let mut chain_id: u32 = 1234;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => match args.next() {
                Some(v) => out = Some(v),
                None => return Err("--out requires a path".into()),
            },
            "--wallet" => match args.next() {
                Some(v) => wallet_path = v,
                None => return Err("--wallet requires a path".into()),
            },
            "--network-id" => match args.next() {
                Some(v) => network_id = v,
                None => return Err("--network-id requires a value".into()),
            },
            "--chain-id" => match args.next() {
                Some(v) => match v.parse() {
                    Ok(n) => chain_id = n,
                    Err(_) => return Err("--chain-id requires a u32".into()),
                },
                None => return Err("--chain-id requires a value".into()),
            },
            "--force" => force = true,
            "--help" | "-h" => {
                println!(
                    "usage: create_genesis --out <path> [--wallet <path>] [--network-id <id>] \
                     [--chain-id <id>] [--force]"
                );
                println!();
                println!("Writes a V2 genesis with the DECLARED 20% prefund shape:");
                println!("  ecosystem-development  3,150,000,000 QAN (15% = ECO_DEV_ALLOC)");
                println!("  liquidity              1,050,000,000 QAN ( 5% = LIQUIDITY_ALLOC)");
                println!(
                    "  total                  4,200,000,000 QAN (20%; the remaining 80% is \
                     emitted)"
                );
                println!();
                println!("The destination must be named explicitly. An existing file is NOT");
                println!("overwritten unless --force is given.");
                return Ok(());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let out = out.ok_or_else(|| {
        "--out <path> is required (there is no default, so a tracked file is never clobbered)"
            .to_string()
    })?;

    let dest = std::path::Path::new(&out);
    if dest.exists() && !force {
        return Err(format!(
            "refusing to overwrite existing file '{out}' (pass --force to do so)"
        ));
    }

    // ---- wallet ----------------------------------------------------------
    let wallet = Wallet::from_file(&wallet_path, &Secret::new(String::new()))
        .map_err(|e| format!("failed to load wallet '{wallet_path}': {e}"))?;
    let (_sk, pk) = wallet
        .get_keypair()
        .map_err(|e| format!("failed to read keypair: {e}"))?;
    let pk_hex = hex::encode(pk.as_bytes());
    let validator_id = wallet.validator_id();
    let account_address = wallet.address();

    // ---- the DECLARED tokenomics ----------------------------------------
    // Taken from the canonical constants in lib.rs (via the shared helpers)
    // rather than re-stated here, so this tool and the node's first-run
    // bootstrap cannot emit different shapes.
    let eco_dev_qan = qanto::ECO_DEV_ALLOC / QAN;
    let liquidity_qan = qanto::LIQUIDITY_ALLOC / QAN;
    let max_supply_qan = qanto::MAX_TOTAL_SUPPLY / QAN;

    let genesis = serde_json::json!({
        "protocolVersion": 2,
        "networkId": network_id,
        "chainId": chain_id,
        "genesisTimestamp": 1717250400u64,
        "genesisValidator": validator_id,
        "genesisValidatorPublicKey": pk_hex,
        "contractAddress": "4a8d50f24c5ffec79ac665d123a3bdecacaa95f9f26751385a5a925c647bd394",
        "tokenomics": qanto::genesis_tokenomics_json(),
        "allocations": qanto::genesis_prefund_allocations_json(&account_address, &pk_hex)
    });

    std::fs::write(dest, serde_json::to_string_pretty(&genesis).unwrap())
        .map_err(|e| format!("failed to write '{out}': {e}"))?;

    println!("Created {out}");
    println!("  ecosystem-development : {eco_dev_qan} QAN");
    println!("  liquidity             : {liquidity_qan} QAN");
    println!(
        "  prefund total         : {} QAN (20% of {max_supply_qan})",
        eco_dev_qan + liquidity_qan
    );
    println!(
        "  left to emit          : {} QAN (80%)",
        max_supply_qan - eco_dev_qan - liquidity_qan
    );

    Ok(())
}
