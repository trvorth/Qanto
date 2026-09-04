# Troubleshooting Guide

## Build Issues

### RocksDB Not Found

**Symptom**: `error: linking with 'cc' failed` or `cannot find -lrocksdb`

**Linux (Ubuntu/Debian)**:
```bash
sudo apt-get install librocksdb-dev pkg-config
```

**macOS**:
```bash
brew install rocksdb
```

**Windows**: Install via vcpkg and set `ROCKSDB_LIB_DIR` environment variable.

### Rust Toolchain Mismatch

**Symptom**: `error: failed to parse manifest` or nightly feature errors

```bash
rustup show  # Verify toolchain matches rust-toolchain.toml
cargo check --workspace --locked  # Use locked dependencies
```

### Out of Memory During Build

**Symptom**: Build process killed (OOM)

```bash
# Limit parallel jobs
cargo build --release --jobs 2
# Or build specific binary
cargo build --release --bin qanto
```

## Node Startup Issues

### Node Won't Connect to Peers

**Symptom**: `No peers connected` or `Dial failed` messages

1. Verify bootnode addresses in `config.toml`:
   ```toml
   peers = ["/ip4/.../tcp/30303/p2p/..."]
   ```
2. Check firewall: ensure port 30303 (or configured P2P port) is open
3. Verify network ID matches: `network_id = "qanto-testnet"`
4. Restart with `--clean` flag to reset peer cache

### Wallet Password Rejected

**Symptom**: `Wallet decryption failed` or `Invalid password`

- Wallet created with `WALLET_PASSWORD` env var: must set same env var on startup
- Wallet created interactively: enter same password at prompt
- Password cannot be recovered — regenerate wallet if lost (funds will be inaccessible)

### Sync Stuck / Block Height Not Advancing

**Symptom**: Node running but height unchanged

1. Check peer connections: are any peers at higher height?
2. Restart with `--clean` to reset local state:
   ```bash
   cargo run --release --bin qanto -- start --config config.toml --wallet wallet.key --clean
   ```
3. Check logs for validation errors

## Mining Issues

### Mining Enabled But No Blocks Produced

**Symptom**: `mining_enabled = true` but no mining rewards

- Verify wallet address is set as `genesis_validator` in config
- Check difficulty setting (higher = harder)
- Review logs for `Block mined` messages

### GPU Mining Not Working

**Symptom**: `use_gpu = true` but CPU mining fallback

- Verify OpenCL drivers installed
- Check `kernel.cl` is accessible in working directory
- Review logs for GPU initialization errors

## Performance Issues

### High Memory Usage

- Reduce `mining_threads` in config
- Disable mining if not needed: `mining_enabled = false`
- Reduce P2P connection limits

### Slow Transaction Submission

- Increase priority_fee for faster inclusion
- Check network congestion via `/api/v1/fees/current`
- Verify local node is fully synced

## Getting Help

- [Discord](https://discord.gg/curfp5FKWV) — #support channel
- [GitHub Issues](https://github.com/trvorth/Qanto/issues) — for bugs
- [SECURITY.md](../SECURITY.md) — for security vulnerabilities (private disclosure)
