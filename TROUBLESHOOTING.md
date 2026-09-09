# Troubleshooting Guide

This guide covers common issues encountered when building, running, and interacting with a Qanto node. For FAQs, see [Docs/guide/FAQ.md](Docs/guide/FAQ.md).

---

## Build Issues

### RocksDB Not Found

**Symptom**: `error: linking with 'cc' failed` or `cannot find -lrocksdb` during build.

**Cause**: The RocksDB native library is not installed or not discoverable by the linker.

**Linux (Ubuntu/Debian)**:
```bash
sudo apt-get install librocksdb-dev pkg-config
```

**macOS**:
```bash
brew install rocksdb
```

**Windows**: Install RocksDB via vcpkg and set the environment variable:
```powershell
$env:ROCKSDB_LIB_DIR = "C:\path\to\rocksdb\lib"
```

---

### Rust Toolchain Mismatch

**Symptom**: `error: failed to parse manifest`, nightly feature errors, or unexpected compile failures.

**Cause**: The installed Rust toolchain does not match the pinned version in `rust-toolchain.toml`.

**Solution**:
```bash
# Verify active toolchain
rustup show

# Install the pinned toolchain
rustup toolchain install nightly-2026-06-28

# Set override for the project
rustup override set nightly-2026-06-28

# Verify
cargo check --workspace --locked
```

**Required toolchain**: `nightly-2026-06-28` (pinned in `rust-toolchain.toml`).

---

### Out of Memory During Build

**Symptom**: Build process killed (OOM) or system becomes unresponsive.

**Cause**: Cargo's default parallelism exceeds available memory, especially in release mode.

**Solutions**:
```bash
# Limit parallel jobs
cargo build --release --jobs 2

# Build only the specific binary you need
cargo build --release --bin qanto

# Use debug mode for development (faster, less memory)
cargo build --features infinite-strata
```

**Recommended**: At least 8 GB RAM for release builds. 16 GB recommended for full workspace builds.

---

### Feature Gating Errors

**Symptom**: `error[E0433]: failed to resolve: use of undeclared crate or module` when building without default features.

**Cause**: Some features are required for compilation. The `infinite-strata` feature is commonly needed.

**Solution**: Always include required features:
```bash
cargo build --release --features infinite-strata
```

**Note**: The `--no-default-features` build path is intentionally broken and not supported.

---

### CUDA/GPU Build Failures

**Symptom**: `error: could not find native static library cudarc` or GPU-related compile errors.

**Cause**: CUDA toolkit not installed, or the CUDA mining feature is not supported in the current build matrix.

**Solution**: GPU mining research is currently disabled. Do not enable CUDA features:
```bash
# Do NOT use:
# cargo build --features cuda

# Use instead:
cargo build --release --features infinite-strata
```

---

## Node Startup Issues

### Node Won't Start

**Symptom**: Node exits immediately with an error message.

**Common causes**:

1. **Missing wallet file**:
   ```bash
   # Generate a wallet first
   cargo run --release --bin qantowallet -- gen
   ```

2. **Wallet password mismatch**:
   - If created with `WALLET_PASSWORD` env var, the same env var must be set on startup
   - If created interactively, enter the same password at the prompt
   - **Passwords cannot be recovered** — regenerate the wallet if lost (funds will be inaccessible)

3. **Port already in use**:
   ```bash
   # Check if another process is using the P2P or API port
   lsof -i :30303  # P2P port
   lsof -i :8081   # API port
   
   # Change ports in config.toml or kill the conflicting process
   ```

4. **Data directory corruption**:
   ```bash
   # Start with clean state (WARNING: deletes local chain data)
   cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key --clean
   ```

---

### Node Won't Connect to Peers

**Symptom**: `No peers connected`, `Dial failed`, or zero peer count in logs.

**Checklist**:
1. Verify bootnode addresses in `config.toml`:
   ```toml
   peers = ["/ip4/.../tcp/30303/p2p/..."]
   ```

2. Check firewall settings:
   ```bash
   # Linux
   sudo ufw allow 30303/tcp
   sudo ufw allow 8081/tcp
   
   # macOS
   # System Preferences → Security & Privacy → Firewall → Firewall Options
   ```

3. Verify network ID matches: `network_id = "qanto-testnet"`

4. Restart with `--clean` to reset peer cache

5. Check if bootnodes are online (try pinging the endpoint)

---

### Wallet Password Rejected

**Symptom**: `Wallet decryption failed`, `Invalid password`, or node hangs at wallet prompt.

**Solutions**:
- Wallet created with `WALLET_PASSWORD` env var: must set same env var on every startup:
  ```bash
  export WALLET_PASSWORD="your-password"
  cargo run --release --bin qanto -- start --config config.toml --wallet wallet.key
  ```
- Wallet created interactively: enter the exact same password at the prompt
- **Password cannot be recovered** — there is no "forgot password" mechanism

**Last resort**: Regenerate the wallet (previous wallet and any funds will be inaccessible):
```bash
mv wallet.key wallet.key.backup
cargo run --release --bin qantowallet -- gen
```

---

## Sync Issues

### Sync Stuck / Block Height Not Advancing

**Symptom**: Node is running but block height remains constant.

**Diagnosis**:
1. Check if any peers are at a higher height (look for peer height in logs)
2. Verify the node is actually connected to peers
3. Check disk space: `df -h` (ensure at least 10 GB free)

**Solutions**:
```bash
# 1. Restart with clean state
cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key --clean

# 2. Add explicit peers in config.toml
peers = ["/ip4/<known-peer-ip>/tcp/30303/p2p/<peer-id>"]

# 3. Check logs for validation errors
RUST_LOG=debug cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key
```

**Note**: The startup sync protocol has known limitations. Authenticated checkpoint sync is not yet implemented.

---

### Slow Sync Progress

**Symptom**: Sync is working but extremely slow.

**Causes**:
- Limited peer count (check `max_peers` in config)
- Slow disk I/O (HDD instead of SSD)
- Network congestion or high latency
- Large state to download

**Mitigations**:
- Use an SSD for chain data
- Increase peer connections in config
- Ensure adequate bandwidth (10+ Mbps)

---

## Transaction Issues

### Transaction Failed / Rejected

**Symptom**: Transaction submitted but never confirmed, or returns an error.

**Common causes**:

1. **Insufficient balance**: Check balance via `eth_getBalance` or the explorer

2. **Invalid nonce**: The transaction nonce is too low or too high
   - Query the current nonce: `curl -X POST http://127.0.0.1:8081/rpc -H "Content-Type: application/json" -d '{"jsonrpc":"2.0","method":"eth_getTransactionCount","params":["0x...","latest"],"id":1}'`

3. **Inputless transaction**: The mempool now rejects transactions without valid inputs

4. **UTXO already spent**: The referenced UTXO has been consumed in another transaction

5. **Signature verification failed**: The transaction signature is invalid or the key is not bound to the sender

**Debugging**:
```bash
# Check transaction receipt
curl -s -X POST http://127.0.0.1:8081/rpc \
  -H "Content-Type: application/json" \
  -d '{"jsonrpc":"2.0","method":"eth_getTransactionReceipt","params":["0x<tx-hash>"],"id":1}'

# Check node logs for rejection reason
RUST_LOG=debug cargo run --release --features infinite-strata --bin qanto -- start --config config.toml --wallet wallet.key
```

---

### Transaction Pending Forever

**Symptom**: Transaction remains in mempool without confirmation.

**Causes**:
- Network not producing blocks (check if block height is advancing)
- Transaction nonce gap
- Insufficient priority fee during congestion

**Solutions**:
- Wait for block production to resume
- Replace the transaction with the same nonce and higher priority fee
- Restart the node with `--clean` to clear the mempool

---

## Mining Issues

### Mining Enabled But No Blocks Produced

**Symptom**: `mining_enabled = true` in config but no mining rewards received.

**Checklist**:
1. Verify wallet address is set as `genesis_validator` in config:
   ```toml
   genesis_validator = "0x<your-wallet-address>"
   ```

2. Check difficulty setting (higher = harder):
   ```toml
   difficulty = 1  # Lower for testing
   ```

3. Review logs for `Block mined` messages

4. Verify the node is fully synced (mining on a fork produces orphan blocks)

5. Check that another node isn't winning all blocks (competing miners)

---

### GPU Mining Not Working

**Symptom**: `use_gpu = true` but mining falls back to CPU.

**Cause**: GPU mining research is currently disabled. The CUDA feature fails to compile, and OpenCL/CUDA/Metal backends compute different hash functions.

**Solution**: Do not enable GPU mining. Use CPU mining only:
```toml
use_gpu = false
mining_threads = 4  # Adjust based on CPU cores
```

---

## Performance Issues

### High Memory Usage

**Symptom**: Node consumes excessive RAM (8+ GB).

**Mitigations**:
```toml
# In config.toml:
mining_threads = 2      # Reduce from default 4
max_peers = 20          # Limit peer connections
```

```bash
# Disable mining if not needed
mining_enabled = false
```

**Expected usage**: 2-4 GB RAM for a non-mining node; 4-8 GB for mining.

---

### High CPU Usage

**Symptom**: Node uses 100% CPU constantly.

**Causes**:
- Mining with too many threads
- Large DAG validation backlog
- Peer connection handling

**Solutions**:
- Reduce `mining_threads` in config
- Reduce `max_peers` to limit connection overhead
- Check for runaway processes: `top -pid $(pgrep qanto)`

---

### Slow API Responses

**Symptom**: JSON-RPC or REST API calls timeout or respond slowly.

**Causes**:
- Node is syncing
- Heavy chain state query
- Insufficient system resources

**Solutions**:
- Check sync status: `eth_syncing` RPC call
- Verify the node is fully synced
- Increase system resources (RAM, CPU)
- Check for resource contention with other processes

---

## Peer Connection Issues

### Peer Connection Drops

**Symptom**: Peers connect then disconnect frequently.

**Causes**:
- Network instability
- Firewall/NAT issues
- Peer reputation scoring (misbehavior detection)

**Solutions**:
- Check network connectivity
- Ensure consistent public IP or proper NAT traversal
- Review logs for disconnect reasons
- Add reliable peers to `config.toml`

---

### Eclipse Attack Susceptibility

**Symptom**: Node has very few peers or only connects to a single peer group.

**Current limitations**: Qanto's eclipse resistance is unproven. Default peer targets are low and there is no network diversity or anchor policy.

**Mitigations**:
- Manually specify diverse peers in config
- Run multiple outbound connections
- Monitor peer count and diversity regularly

---

## Smart Contract Issues

### Contract Deployment Fails

**Symptom**: Solidity deployment script fails or returns an error.

**Common causes**:
1. **Wrong chain ID**: Expected chain 1234 (`0x4D2`)
2. **Missing environment variables**: `PRIVATE_KEY`, `RPC_URL` must be set
3. **Insufficient gas**: Increase gas limit in deployment config

**Debugging**:
```bash
# Verify chain ID
cd SmartContracts
RPC_URL=http://127.0.0.1:8081 node deploy_wqnto.js

# Check environment
echo $RPC_URL
echo $PRIVATE_KEY
```

---

### Contract Call Returns Unexpected Value

**Symptom**: View function returns zero, empty, or unexpected data.

**Causes**:
- Contract not deployed to expected address
- Wrong chain ID
- Contract state not initialized

**Solutions**:
- Verify contract address on the explorer
- Confirm you're connected to the correct network (chain ID 1234)
- Check that the contract was properly initialized

---

## Getting More Help

If your issue is not covered here:

1. **Check the logs**: `RUST_LOG=debug cargo run ...` for detailed output
2. **Review existing issues**: [GitHub Issues](https://github.com/trvorth/Qanto/issues)
3. **Ask on Discord**: [Discord #support](https://discord.gg/curfp5FKWV)
4. **Open a new issue**: Include your OS, Rust version, config.toml (without secrets), and relevant log output

**When reporting bugs, include**:
- Operating system and version
- Rust toolchain version (`rustup show`)
- Node configuration (without private keys)
- Error messages and log excerpts
- Steps to reproduce the issue
