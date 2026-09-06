# Qanto Deployment Guide

> **Document Version:** 1.0  
> **Last Updated:** 2026-09-06  
> **Scope:** Genesis configuration, bootstrap nodes, validator onboarding, monitoring, incident response, upgrades  

---

## Table of Contents

1. [Prerequisites](#1-prerequisites)
2. [Genesis Configuration](#2-genesis-configuration)
3. [Bootstrap Node Setup](#3-bootstrap-node-setup)
4. [Validator Onboarding](#4-validator-onboarding)
5. [Monitoring and Alerting](#5-monitoring-and-alerting)
6. [Incident Response Procedures](#6-incident-response-procedures)
7. [Upgrade Procedures](#7-upgrade-procedures)
8. [Troubleshooting](#8-troubleshooting)

---

## 1. Prerequisites

### Hardware Requirements

| Role | CPU | RAM | Storage | Network |
|------|-----|-----|---------|---------|
| Bootstrap Node | 2+ cores | 4 GB | 100 GB SSD | 10 Mbps |
| Validator/Miner | 4+ cores | 8 GB | 200 GB SSD | 10 Mbps |
| RPC Node | 4+ cores | 8 GB | 500 GB SSD | 100 Mbps |
| Explorer | 2 cores | 2 GB | 50 GB SSD | 10 Mbps |

### Software Requirements

- **OS:** Ubuntu 22.04 LTS or later (recommended), macOS 13+, or any Linux distro with kernel 5.15+
- **Docker:** Engine 24.0+ with Compose V2 plugin
- **Rust:** nightly-2026-06-28 (for source builds)
- **OpenSSL:** 3.0+
- **Python:** 3.10+ (for deployment scripts)

### Network Requirements

| Port | Protocol | Purpose | Direction |
|------|----------|---------|-----------|
| 8081 | TCP | HTTP API, WebSocket, JSON-RPC, metrics | Inbound |
| 30303 | TCP/UDP | P2P GossipSub + Kademlia | Inbound + Outbound |
| 50051 | TCP | gRPC RPC server | Inbound |
| 9091 | TCP | Prometheus UI | Internal |
| 3000 | TCP | Grafana UI | Internal |
| 3100 | TCP | Loki | Internal |

---

## 2. Genesis Configuration

### 2.1 Genesis File Structure

The genesis file (`config/genesis.json`) defines the initial state of the chain:

```json
{
  "chain_id": 1234,
  "network_id": "qanto-testnet",
  "timestamp": "2026-09-06T00:00:00Z",
  "initial_supply": 21000000000,
  "validator": "ae527b01ffcb3baae0106fbb954acd184e02cb379a3319ff66d3cdfb4a63f9d3",
  "allocations": [],
  "consensus_params": {
    "target_block_time_ms": 1000,
    "difficulty": 1,
    "max_block_size": 1048576,
    "max_transactions_per_block": 500
  }
}
```

### 2.2 Generating a New Genesis

1. **Generate validator wallet:**

```bash
cargo run --bin qanto-node -- generate-wallet \
  --output keys/wallet.key \
  --password-file secrets/wallet_password.txt
```

2. **Extract validator public key:**

```bash
cargo run --bin qanto-node -- export-pubkey \
  --wallet keys/wallet.key \
  --password-file secrets/wallet_password.txt
```

3. **Create genesis file:**

```bash
cargo run --bin qanto-node -- create-genesis \
  --validator <PUBKEY> \
  --chain-id 1234 \
  --output config/genesis.json
```

4. **Verify genesis:**

```bash
cargo run --bin qanto-node -- verify-genesis \
  --genesis config/genesis.json
```

### 2.3 Genesis Parameters

| Parameter | Value | Description |
|-----------|-------|-------------|
| `chain_id` | 1234 | Unique chain identifier |
| `network_id` | `qanto-testnet` | Human-readable network name |
| `initial_supply` | 21000000000 | Total supply in smallest unit (21M QAN) |
| `target_block_time_ms` | 1000 | Target 1 second block time |
| `difficulty` | 1 | Initial mining difficulty |
| `max_block_size` | 1048576 | 1 MB max block size |

---

## 3. Bootstrap Node Setup

### 3.1 Docker Compose (Recommended)

The bootstrap node is the first node in the network. Other nodes connect to it for peer discovery.

**File:** `DevOps/docker/docker-compose.yml`

```bash
cd DevOps/docker

# Create environment file
cp .env.example .env

# Edit .env with your values
# QANTO_VERSION=latest
# QANTO_DATA_PATH=./data
# QANTO_KEYS_PATH=./keys
# QANTO_LOGS_PATH=./logs

# Create required directories
mkdir -p config secrets keys data logs

# Copy and customize config
cp config/config.toml config/config.toml.local

# Generate wallet password
openssl rand -base64 48 | tr -d '\n' > secrets/wallet_password.txt
chmod 600 secrets/wallet_password.txt

# Start the bootstrap node
docker compose --profile qanto up -d

# Verify health
curl -fsS http://localhost:8081/health | jq .
```

### 3.2 Manual Bootstrap

```bash
# Build from source
cargo build --release -p qanto-node

# Run bootstrap node
./target/release/qanto-node \
  --config config/config.toml \
  --genesis config/genesis.json \
  --wallet keys/wallet.key \
  --password-file secrets/wallet_password.txt
```

### 3.3 Verify Bootstrap Node

```bash
# Check health
curl -fsS http://localhost:8081/health | jq .

# Check peer ID (needed for other nodes to connect)
curl -fsS http://localhost:8081/stats | jq '{peer_id, peer_count, block_count}'

# Check publish readiness
curl -fsS http://localhost:8081/publish-readiness | jq .
```

### 3.4 Bootstrap Node Config

Key settings in `config/config.toml` for bootstrap:

```toml
p2p_address = "/ip4/0.0.0.0/tcp/30303/ws"
api_address = "0.0.0.0:8081"
peers = []  # Empty for bootstrap
network_id = "qanto-testnet"
chain_id = 1234
mining_enabled = true
data_dir = "/opt/qanto/data"
```

---

## 4. Validator Onboarding

### 4.1 Join via Script (Recommended)

The `join-testnet.sh` script automates validator onboarding:

```bash
cd DevOps/docker

# Set bootnode address (from bootstrap node)
export QANTO_BOOTNODE_ADDR="/ip4/<BOOTNODE_IP>/tcp/30303/ws/p2p/<BOOTNODE_PEER_ID>"

# Optional settings
export QANTO_NODE_NAME="my-validator-1"
export QANTO_HTTP_PORT=8081
export QANTO_GRPC_PORT=50051
export QANTO_P2P_PORT=30303
export QANTO_MINING_ENABLED=false  # Set true when ready to mine

# Run join script
chmod +x join-testnet.sh
./join-testnet.sh
```

### 4.2 Join via Docker Compose

```bash
cd DevOps/docker

# Create .env with bootnode address
cat >> .env <<EOF
QANTO_BOOTNODE_ADDR=/ip4/<BOOTNODE_IP>/tcp/30303/ws/p2p/<BOOTNODE_PEER_ID>
EOF

# Start with bootnode
docker compose --profile qanto up -d
```

### 4.3 Join via Kubernetes

```bash
# Create namespace
kubectl apply -f DevOps/k8s/namespace.yaml

# Create configmap with bootnode address
kubectl create configmap qanto-node-config \
  --from-file=config=config/config.toml \
  --from-literal=bootnode_addr="/ip4/<BOOTNODE_IP>/tcp/30303/ws/p2p/<BOOTNODE_PEER_ID>" \
  -n qanto

# Deploy node
kubectl apply -f DevOps/k8s/manifests/

# Verify
kubectl get pods -n qanto
kubectl logs -n qanto -l app=qanto-node -f
```

### 4.4 Verify Validator

```bash
# Check sync status
curl -fsS http://localhost:8081/stats | jq '{peer_count, block_count, sync_status}'

# Check if mining (if enabled)
curl -fsS http://localhost:8081/miner/status | jq .

# Check mempool
curl -fsS http://localhost:8081/mempool | jq '{size, capacity, pending_tx_count}'
```

### 4.5 Enable Mining

Once synced, enable mining:

```bash
# Update config
sed -i 's/mining_enabled = false/mining_enabled = true/' config/config.toml

# Restart node
docker compose restart qanto-node
```

---

## 5. Monitoring and Alerting

### 5.1 Monitoring Stack

The monitoring stack includes:

- **Prometheus** — Metrics collection and alerting
- **Grafana** — Visualization dashboards
- **Loki** — Log aggregation
- **Promtail** — Log shipping

### 5.2 Start Monitoring

```bash
cd DevOps/docker

# Start full stack with monitoring
docker compose --profile full up -d

# Or start only monitoring
docker compose --profile monitoring up -d
```

### 5.3 Access Dashboards

| Service | URL | Default Credentials |
|---------|-----|---------------------|
| Grafana | http://localhost:3000 | admin / admin |
| Prometheus | http://localhost:9091 | None |
| Loki | http://localhost:3100 | None |

### 5.4 Key Metrics

| Metric | Endpoint | Alert Threshold |
|--------|----------|-----------------|
| `qanto_block_height` | `/metrics/prometheus` | Stalled for >60s |
| `qanto_peer_count` | `/metrics/prometheus` | <3 for >5min |
| `qanto_mempool_size` | `/metrics/prometheus` | >80000 |
| `qanto_block_time_seconds` | `/metrics/prometheus` | >2s for >10 blocks |
| `qanto_sync_status` | `/metrics/prometheus` | Not synced for >5min |
| Node health | `/health` | HTTP 5xx |
| Disk usage | Node exporter | >80% warn, >90% critical |

### 5.5 Prometheus Alert Rules

Create `DevOps/docker/monitoring/prometheus/rules/qanto-alerts.yml`:

```yaml
groups:
  - name: qanto-alerts
    rules:
      - alert: QantoNodeDown
        expr: up{job="qanto-node"} == 0
        for: 1m
        labels:
          severity: critical
        annotations:
          summary: "Qanto node is down"

      - alert: QantoBlockStalled
        expr: rate(qanto_block_height[5m]) == 0
        for: 2m
        labels:
          severity: critical
        annotations:
          summary: "Block production stalled"

      - alert: QantoLowPeers
        expr: qanto_peer_count < 3
        for: 5m
        labels:
          severity: warning
        annotations:
          summary: "Low peer count: {{ $value }}"

      - alert: QantoHighMempool
        expr: qanto_mempool_size > 80000
        for: 5m
        labels:
          severity: warning
        annotations:
          summary: "Mempool near capacity: {{ $value }}"

      - alert: QantoDiskUsageHigh
        expr: (node_filesystem_avail_bytes / node_filesystem_size_bytes) < 0.1
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "Disk usage above 90%"
```

### 5.6 Grafana Dashboards

Pre-configured dashboards are available at:

- `DevOps/docker/monitoring/grafana/dashboards/qanto-node-overview.json` — Node health, peers, blocks
- `DevOps/docker/monitoring/grafana/dashboards/system-overview.json` — CPU, memory, disk, network

---

## 6. Incident Response Procedures

### 6.1 Node Down

**Symptoms:** Health check fails, no block production

**Procedure:**

```bash
# 1. Check container status
docker ps -a | grep qanto-node

# 2. Check logs
docker logs qanto-node --tail 100

# 3. Check disk space
df -h /var/lib/docker

# 4. Restart if needed
docker compose restart qanto-node

# 5. If restart fails, rebuild
docker compose up -d --build --force-recreate
```

### 6.2 Chain Split / Fork

**Symptoms:** Different block heights across nodes, conflicting blocks

**Procedure:**

```bash
# 1. Identify the canonical chain
curl -fsS http://localhost:8081/stats | jq '{block_hash, block_height}'

# 2. Compare with other validators
# 3. If on wrong chain, rollback to last common ancestor
curl -fsS -X POST http://localhost:8081/admin/rollback \
  -d '{"height": <SAFE_HEIGHT>}'

# 4. Restart node
docker compose restart qanto-node
```

### 6.3 Mempool Overflow

**Symptoms:** High mempool size, slow transaction processing

**Procedure:**

```bash
# 1. Check mempool status
curl -fsS http://localhost:8081/mempool | jq .

# 2. Increase batch size temporarily
# Edit config: tx_batch_size = 1000

# 3. Clear stale transactions
curl -fsS -X POST http://localhost:8081/admin/mempool/prune

# 4. Restart node
docker compose restart qanto-node
```

### 6.4 Disk Space Exhaustion

**Symptoms:** Node crashes, write errors in logs

**Procedure:**

```bash
# 1. Check disk usage
du -sh /var/lib/docker/volumes/*/

# 2. Prune old checkpoints
curl -fsS -X POST http://localhost:8081/admin/checkpoints/prune \
  -d '{"keep_last": 1}'

# 3. If using Docker, prune unused images
docker system prune -f

# 4. If still critical, enable pruning mode
# Edit config: pruning_enabled = true
```

### 6.5 Security Incident

**Symptoms:** Unauthorized access, suspicious transactions

**Procedure:**

```bash
# 1. Isolate node
docker network disconnect qanto-network qanto-node

# 2. Preserve evidence
docker logs qanto-node > /tmp/qanto-incident-$(date +%s).log

# 3. Rotate keys
# Generate new wallet
cargo run --bin qanto-node -- generate-wallet \
  --output keys/wallet_new.key \
  --password-file secrets/wallet_password_new.txt

# 4. Update config with new wallet
# 5. Restart node
# 6. Notify network operators
```

### 6.6 Emergency Contacts

| Role | Contact | Escalation |
|------|---------|------------|
| On-Call Engineer | ops@qanto.org | 15 min |
| Security Team | security@qanto.org | Immediate |
| Lead Architect | lead@qanto.org | 30 min |

---

## 7. Upgrade Procedures

### 7.1 Rolling Upgrade (Docker Compose)

```bash
cd DevOps/docker

# 1. Pull new image
docker pull qanto/qanto-node:<NEW_VERSION>

# 2. Update .env
echo "QANTO_VERSION=<NEW_VERSION>" >> .env

# 3. Rolling restart (one at a time for validators)
docker compose up -d --no-deps --build qanto-node

# 4. Verify upgrade
curl -fsS http://localhost:8081/stats | jq '{version, block_height}'
```

### 7.2 Kubernetes Rolling Upgrade

```bash
# 1. Update image tag
kubectl set image deployment/qanto-node \
  qanto-node=qanto/qanto-node:<NEW_VERSION> \
  -n qanto

# 2. Watch rollout
kubectl rollout status deployment/qanto-node -n qanto

# 3. Verify
kubectl get pods -n qanto
```

### 7.3 Hard Fork Upgrade

For consensus-breaking changes:

1. **Announce upgrade** — Notify all validators 72h in advance
2. **Set activation height** — Configure `ACTIVATION_HEIGHT` in genesis
3. **Coordinate shutdown** — All nodes stop at activation height - 1
4. **Update binaries** — Deploy new version to all nodes
5. **Restart network** — Bootstrap node first, then validators

```bash
# 1. Stop all nodes
docker compose down

# 2. Update code
git fetch origin
git checkout <UPGRADE_TAG>

# 3. Rebuild
cargo build --release -p qanto-node

# 4. Start bootstrap first
docker compose up -d qanto-node

# 5. Verify bootstrap
curl -fsS http://localhost:8081/health

# 6. Start validators
# (on each validator host)
docker compose up -d
```

### 7.4 Rollback Procedure

If upgrade fails:

```bash
# 1. Stop nodes
docker compose down

# 2. Revert to previous version
git checkout <PREVIOUS_TAG>

# 3. Rebuild
cargo build --release -p qanto-node

# 4. Restore data from backup (if needed)
# cp -r /backup/qanto-data-<TIMESTAMP> /var/lib/docker/volumes/qanto-data

# 5. Start nodes
docker compose up -d
```

---

## 8. Troubleshooting

### 8.1 Common Issues

| Issue | Cause | Solution |
|-------|-------|----------|
| Node won't start | Port conflict | Check ports 8081, 30303, 50051 are free |
| No peers | Firewall | Open port 30303 TCP/UDP |
| Sync stuck | Bootnode unreachable | Verify `QANTO_BOOTNODE_ADDR` |
| High CPU | Mining threads | Reduce `mining_threads` |
| OOM killed | Memory limit | Increase `MEMORY_LIMIT` in .env |
| DB corruption | Disk full | Free space, restart from snapshot |

### 8.2 Debug Commands

```bash
# Check node info
curl -fsS http://localhost:8081/stats | jq .

# Check connected peers
curl -fsS http://localhost:8081/peers | jq .

# Check mempool
curl -fsS http://localhost:8081/mempool | jq .

# Check block by height
curl -fsS http://localhost:8081/block/<HEIGHT> | jq .

# Check transaction
curl -fsS http://localhost:8081/tx/<TX_HASH> | jq .

# Check wallet balance
curl -fsS http://localhost:8081/balance/<ADDRESS> | jq .
```

### 8.3 Log Levels

Adjust log level for debugging:

```toml
# In config.toml
[logging]
level = "debug"  # error, warn, info, debug, trace
```

Or via environment:

```bash
RUST_LOG=debug docker compose up -d
```

### 8.4 Backup and Recovery

```bash
# Backup data
tar -czf qanto-backup-$(date +%Y%m%d).tar.gz \
  /var/lib/docker/volumes/qanto-data \
  /var/lib/docker/volumes/qanto-keys

# Restore from backup
tar -xzf qanto-backup-<DATE>.tar.gz -C /
docker compose restart qanto-node
```

---

## References

- `Docs/MAINNET_READINESS_CHECKLIST.md` — Pre-launch checklist
- `ARCHITECTURE.md` — Protocol architecture
- `DevOps/docker/README.md` — Docker deployment details
- `DevOps/docker/config/config.toml` — Reference configuration
- `DevOps/k8s/` — Kubernetes manifests
