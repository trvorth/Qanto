# Qanto Monitoring Guide

**Version:** 1.0
**Last Updated:** 2026-09-10
**Audience:** Node operators, DevOps engineers, protocol engineers

---

## Table of Contents

1. [Overview](#overview)
2. [Key Metrics](#key-metrics)
3. [Prometheus Configuration](#prometheus-configuration)
4. [Grafana Dashboard Setup](#grafana-dashboard-setup)
5. [Alert Rules](#alert-rules)
6. [Log Aggregation with Loki](#log-aggregation-with-loki)
7. [Health Check Endpoints](#health-check-endpoints)
8. [Operational Procedures](#operational-procedures)

---

## Overview

This guide describes the monitoring infrastructure for Qanto nodes. Effective monitoring is essential for:

- **Uptime assurance:** Detect node failures before they impact the network
- **Performance optimization:** Identify bottlenecks and resource constraints
- **Security monitoring:** Detect anomalous behavior and potential attacks
- **Capacity planning:** Track resource usage trends and plan upgrades

### Architecture

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                        MONITORING ARCHITECTURE                               │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│   ┌─────────────────────────────────────────────────────────────────────┐  │
│   │                         QANTO NODE                                  │  │
│   │                                                                     │  │
│   │  ┌─────────────────────────────────────────────────────────────┐   │  │
│   │  │                    Metrics Endpoints                         │   │  │
│   │  │  /metrics          → Prometheus exposition format            │   │  │
│   │  │  /metrics/prometheus → Alias for /metrics                    │   │  │
│   │  │  /health           → Liveness probe (200 OK / 503)          │   │  │
│   │  │  /ready            → Readiness probe (200 OK / 503)         │   │  │
│   │  │  /info             → Node metadata (version, chain_id)      │   │  │
│   │  └─────────────────────────────────────────────────────────────┘   │  │
│   │                                                                     │  │
│   │  ┌─────────────────────────────────────────────────────────────┐   │  │
│   │  │                    Logging (tracing)                         │   │  │
│   │  │  stdout/stderr    → Structured JSON logs                    │   │  │
│   │  │  file             → Rotating log files                      │   │  │
│   │  └─────────────────────────────────────────────────────────────┘   │  │
│   │                                                                     │  │
│   └─────────────────────────────────────────────────────────────────────┘  │
│                                    │                                        │
│                                    ▼                                        │
│   ┌─────────────────────────────────────────────────────────────────────┐  │
│   │                      MONITORING STACK                               │  │
│   │                                                                     │  │
│   │  ┌──────────────┐  ┌──────────────┐  ┌──────────────────────┐    │  │
│   │  │ Prometheus   │  │ Grafana      │  │ Loki                 │    │  │
│   │  │ (metrics     │──│ (dashboards) │──│ (log aggregation)    │    │  │
│   │  │  storage)    │  │              │  │                      │    │  │
│   │  └──────────────┘  └──────────────┘  └──────────────────────┘    │  │
│   │                                                                     │  │
│   │  ┌──────────────┐  ┌──────────────┐                              │  │
│   │  │ Alertmanager │  │ PagerDuty /  │                              │  │
│   │  │ (routing)    │──│ Opsgenie     │                              │  │
│   │  └──────────────┘  └──────────────┘                              │  │
│   │                                                                     │  │
│   └─────────────────────────────────────────────────────────────────────┘  │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## Key Metrics

### Node Health Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_node_up` | Gauge | Node is running and responsive | `node_id`, `version`, `chain_id` |
| `qanto_node_info` | Gauge | Node metadata (version, chain_id, network_id) | `version`, `chain_id`, `network_id` |
| `qanto_node_start_time_seconds` | Gauge | Unix timestamp of node startup | `node_id` |

### Blockchain Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_block_height` | Gauge | Current block height | `node_id` |
| `qanto_block_time_seconds` | Gauge | Time since last block (seconds) | `node_id` |
| `qanto_block_production_total` | Counter | Total blocks produced (if miner) | `node_id` |
| `qanto_block_propagation_seconds` | Histogram | Block propagation latency | `node_id` |
| `qanto_forks_total` | Counter | Total chain forks observed | `node_id` |
| `qanto_reorganizations_total` | Counter | Total chain reorganizations | `node_id` |

### Consensus Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_consensus_rounds_total` | Counter | Total consensus rounds | `node_id` |
| `qanto_finality_lag` | Gauge | Blocks since last finalized block | `node_id` |
| `qanto_finality_time_seconds` | Histogram | Time to finality | `node_id` |
| `qanto_validator_votes_total` | Counter | Total validator votes received | `node_id`, `vote_type` |
| `qanto_missed_blocks_total` | Counter | Blocks missed as validator | `node_id` |

### Mempool Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_mempool_size` | Gauge | Current mempool size (count) | `node_id` |
| `qanto_mempool_bytes` | Gauge | Current mempool size (bytes) | `node_id` |
| `qanto_mempool_evictions_total` | Counter | Total transactions evicted | `node_id`, `reason` |
| `qanto_tx_submitted_total` | Counter | Total transactions submitted | `node_id` |
| `qanto_tx_accepted_total` | Counter | Total transactions accepted | `node_id` |
| `qanto_tx_rejected_total` | Counter | Total transactions rejected | `node_id`, `reason` |

### Network Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_peers_connected` | Gauge | Number of connected peers | `node_id` |
| `qanto_peers_total` | Gauge | Total known peers | `node_id` |
| `qanto_bandwidth_in_bytes_total` | Counter | Total bytes received | `node_id` |
| `qanto_bandwidth_out_bytes_total` | Counter | Total bytes sent | `node_id` |
| `qanto_p2p_messages_total` | Counter | P2P messages by type | `node_id`, `message_type`, `direction` |
| `qanto_block_propagation_seconds` | Histogram | Block propagation time | `node_id` |

### System Metrics

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_process_cpu_usage` | Gauge | CPU usage percentage | `node_id` |
| `qanto_process_memory_bytes` | Gauge | Memory usage (bytes) | `node_id` |
| `qanto_process_open_fds` | Gauge | Open file descriptors | `node_id` |
| `qanto_disk_usage_bytes` | Gauge | Disk usage (bytes) | `node_id`, `mount` |
| `qanto_disk_io_bytes_total` | Counter | Disk I/O (bytes) | `node_id`, `operation` |
| `qanto_storage_operations_total` | Counter | Storage operations | `node_id`, `operation` |

### Mining Metrics (if enabled)

| Metric | Type | Description | Labels |
|--------|------|-------------|--------|
| `qanto_mining_hash_rate` | Gauge | Current hash rate (H/s) | `node_id` |
| `qanto_mining_difficulty` | Gauge | Current mining difficulty | `node_id` |
| `qanto_mining_blocks_found_total` | Counter | Total blocks found | `node_id` |
| `qanto_mining_effort_ratio` | Gauge | Effort ratio (actual/expected) | `node_id` |

---

## Prometheus Configuration

### Basic Configuration

```yaml
# prometheus.yml
global:
  scrape_interval: 15s
  evaluation_interval: 15s
  scrape_timeout: 10s

scrape_configs:
  - job_name: 'qanto-node'
    static_configs:
      - targets: ['localhost:8080']
        labels:
          environment: 'production'
          network: 'mainnet'
    metrics_path: '/metrics/prometheus'
    scheme: 'http'
    # For authenticated endpoints:
    # basic_auth:
    #   username: 'prometheus'
    #   password: 'REDACTED'

  # Multiple node monitoring
  - job_name: 'qanto-nodes'
    static_configs:
      - targets:
        - 'node1.qanto.network:8080'
        - 'node2.qanto.network:8080'
        - 'node3.qanto.network:8080'
        labels:
          group: 'validators'
    metrics_path: '/metrics/prometheus'

  # Self-monitoring
  - job_name: 'prometheus'
    static_configs:
      - targets: ['localhost:9090']
```

### Docker Compose Setup

```yaml
# docker-compose.monitoring.yml
version: '3.8'

services:
  prometheus:
    image: prom/prometheus:v2.53.0
    container_name: qanto-prometheus
    ports:
      - "9090:9090"
    volumes:
      - ./monitoring/prometheus/prometheus.yml:/etc/prometheus/prometheus.yml
      - ./monitoring/prometheus/alert_rules.yml:/etc/prometheus/alert_rules.yml
      - prometheus-data:/prometheus
    command:
      - '--config.file=/etc/prometheus/prometheus.yml'
      - '--storage.tsdb.path=/prometheus'
      - '--storage.tsdb.retention.time=30d'
      - '--web.enable-liveness'
      - '--web.enable-readiness'
    restart: unless-stopped
    networks:
      - monitoring

  grafana:
    image: grafana/grafana:11.1.0
    container_name: qanto-grafana
    ports:
      - "3000:3000"
    volumes:
      - ./monitoring/grafana/provisioning:/etc/grafana/provisioning
      - ./monitoring/grafana/dashboards:/var/lib/grafana/dashboards
      - grafana-data:/var/lib/grafana
    environment:
      - GF_SECURITY_ADMIN_PASSWORD=REDACTED
      - GF_USERS_ALLOW_SIGN_UP=false
      - GF_SERVER_ROOT_URL=https://grafana.qanto.network
    depends_on:
      - prometheus
    restart: unless-stopped
    networks:
      - monitoring

  loki:
    image: grafana/loki:3.1.0
    container_name: qanto-loki
    ports:
      - "3100:3100"
    volumes:
      - ./monitoring/loki/config.yml:/etc/loki/config.yml
      - loki-data:/loki
    command: -config.file=/etc/loki/config.yml
    restart: unless-stopped
    networks:
      - monitoring

  promtail:
    image: grafana/promtail:3.1.0
    container_name: qanto-promtail
    volumes:
      - ./monitoring/promtail/config.yml:/etc/promtail/config.yml
      - /var/log/qanto:/var/log/qanto:ro
      - /var/lib/qanto/data/logs:/var/lib/qanto/data/logs:ro
    command: -config.file=/etc/promtail/config.yml
    depends_on:
      - loki
    restart: unless-stopped
    networks:
      - monitoring

  alertmanager:
    image: prom/alertmanager:v0.27.0
    container_name: qanto-alertmanager
    ports:
      - "9093:9093"
    volumes:
      - ./monitoring/alertmanager/config.yml:/etc/alertmanager/config.yml
      - alertmanager-data:/alertmanager
    command:
      - '--config.file=/etc/alertmanager/config.yml'
      - '--storage.path=/alertmanager'
    restart: unless-stopped
    networks:
      - monitoring

volumes:
  prometheus-data:
  grafana-data:
  loki-data:
  alertmanager-data:

networks:
  monitoring:
    driver: bridge
```

---

## Grafana Dashboard Setup

### Dashboard Structure

```
Qanto Node Overview (main dashboard)
├── Node Health
│   ├── Node Status (up/down)
│   ├── CPU Usage
│   ├── Memory Usage
│   ├── Disk Usage
│   └── Network I/O
├── Blockchain
│   ├── Block Height (time series)
│   ├── Block Time (histogram)
│   ├── Transaction Throughput (TPS)
│   ├── Fork Rate
│   └── Finality Lag
├── Consensus
│   ├── Finality Time
│   ├── Validator Votes
│   ├── Missed Blocks
│   └── Consensus Round Duration
├── Mempool
│   ├── Mempool Size (count)
│   ├── Mempool Size (bytes)
│   ├── Transaction Accept/Reject Rate
│   └── Eviction Rate
├── Network
│   ├── Connected Peers
│   ├── Peer Discovery Rate
│   ├── Bandwidth In/Out
│   └── Block Propagation Time
└── Mining (conditional)
    ├── Hash Rate
    ├── Blocks Found
    └── Effort Ratio
```

### Grafana Provisioning

```yaml
# monitoring/grafana/provisioning/datasources/prometheus.yml
apiVersion: 1

datasources:
  - name: Prometheus
    type: prometheus
    access: proxy
    url: http://prometheus:9090
    isDefault: true
    editable: false

  - name: Loki
    type: loki
    access: proxy
    url: http://loki:3100
    editable: false
```

```yaml
# monitoring/grafana/provisioning/dashboards/dashboards.yml
apiVersion: 1

providers:
  - name: 'Qanto Dashboards'
    orgId: 1
    folder: 'Qanto'
    folderUid: 'qanto'
    type: file
    disableDeletion: true
    editable: false
    updateIntervalSeconds: 60
    options:
      path: /var/lib/grafana/dashboards
```

### Key Dashboard Panels

```json
{
  "title": "Qanto Node Overview",
  "panels": [
    {
      "title": "Node Status",
      "type": "stat",
      "targets": [
        {
          "expr": "qanto_node_up",
          "legendFormat": "{{node_id}}"
        }
      ]
    },
    {
      "title": "Block Height",
      "type": "timeseries",
      "targets": [
        {
          "expr": "qanto_block_height",
          "legendFormat": "{{node_id}}"
        }
      ]
    },
    {
      "title": "Transaction Throughput",
      "type": "timeseries",
      "targets": [
        {
          "expr": "rate(qanto_tx_accepted_total[1m])",
          "legendFormat": "Accepted ({{node_id}})"
        },
        {
          "expr": "rate(qanto_tx_rejected_total[1m])",
          "legendFormat": "Rejected ({{node_id}})"
        }
      ]
    },
    {
      "title": "Mempool Size",
      "type": "gauge",
      "targets": [
        {
          "expr": "qanto_mempool_size",
          "legendFormat": "{{node_id}}"
        }
      ],
      "fieldConfig": {
        "defaults": {
          "thresholds": {
            "steps": [
              {"value": 0, "color": "green"},
              {"value": 50000, "color": "yellow"},
              {"value": 90000, "color": "red"}
            ]
          }
        }
      }
    }
  ]
}
```

---

## Alert Rules

### Critical Alerts (Page immediately)

```yaml
# monitoring/prometheus/alert_rules.yml
groups:
  - name: qanto-critical
    rules:
      - alert: QantoNodeDown
        expr: qanto_node_up == 0
        for: 1m
        labels:
          severity: critical
        annotations:
          summary: "Qanto node {{ $labels.node_id }} is down"
          description: "Node {{ $labels.node_id }} has been down for more than 1 minute."

      - alert: QantoNoNewBlocks
        expr: increase(qanto_block_height[5m]) == 0
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "No new blocks on {{ $labels.node_id }}"
          description: "Block height has not increased in 5 minutes. Chain may be stalled."

      - alert: QantoHighForkRate
        expr: rate(qanto_forks_total[5m]) > 0.1
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "High fork rate on {{ $labels.node_id }}"
          description: "Fork rate is {{ $value }} per second. Potential consensus issue."

      - alert: QantoStorageFull
        expr: (qanto_disk_usage_bytes / 1073741824) > 90
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "Disk usage above 90% on {{ $labels.node_id }}"
          description: "Disk usage is at {{ $value | humanize }}%. Node may crash."

      - alert: QantoMemoryExhaustion
        expr: (qanto_process_memory_bytes / 1073741824) > 14
        for: 5m
        labels:
          severity: critical
        annotations:
          summary: "High memory usage on {{ $labels.node_id }}"
          description: "Memory usage is {{ $value | humanize }}GB. Risk of OOM."
```

### Warning Alerts (Investigate soon)

```yaml
  - name: qanto-warning
    rules:
      - alert: QantoLowPeerCount
        expr: qanto_peers_connected < 5
        for: 10m
        labels:
          severity: warning
        annotations:
          summary: "Low peer count on {{ $labels.node_id }}"
          description: "Only {{ $value }} peers connected. Minimum recommended: 10."

      - alert: QantoHighLatency
        expr: histogram_quantile(0.99, qanto_block_propagation_seconds) > 5
        for: 10m
        labels:
          severity: warning
        annotations:
          summary: "High block propagation latency on {{ $labels.node_id }}"
          description: "p99 propagation time is {{ $value }}s. Target: <2s."

      - alert: QantoMempoolNearCapacity
        expr: qanto_mempool_size > 80000
        for: 5m
        labels:
          severity: warning
        annotations:
          summary: "Mempool near capacity on {{ $labels.node_id }}"
          description: "Mempool has {{ $value }} transactions. Capacity: 100,000."

      - alert: QantoHighRejectionRate
        expr: rate(qanto_tx_rejected_total[5m]) / rate(qanto_tx_submitted_total[5m]) > 0.5
        for: 10m
        labels:
          severity: warning
        annotations:
          summary: "High transaction rejection rate on {{ $labels.node_id }}"
          description: "Rejection rate is {{ $value | humanizePercentage }}."

      - alert: QantoFinalityLag
        expr: qanto_finality_lag > 100
        for: 10m
        labels:
          severity: warning
        annotations:
          summary: "Finality lag on {{ $labels.node_id }}"
          description: "Finality lag is {{ $value }} blocks. Target: <50."

      - alert: QantoMissedBlocks
        expr: increase(qanto_missed_blocks_total[1h]) > 5
        for: 1h
        labels:
          severity: warning
        annotations:
          summary: "Missed blocks on {{ $labels.node_id }}"
          description: "{{ $value }} blocks missed in last hour."
```

### Info Alerts (Track for trends)

```yaml
  - name: qanto-info
    rules:
      - alert: QantoDiskGrowthRate
        expr: predict_linear(qanto_disk_usage_bytes[6h], 86400) > qanto_disk_usage_bytes
        for: 1h
        labels:
          severity: info
        annotations:
          summary: "Disk growing on {{ $labels.node_id }}"
          description: "At current rate, disk will fill in {{ $value | humanize }}."

      - alert: QantoLargeReorg
        expr: increase(qanto_reorganizations_total[1h]) > 0
        for: 1h
        labels:
          severity: info
        annotations:
          summary: "Chain reorg detected on {{ $labels.node_id }}"
          description: "{{ $value }} reorganizations in last hour."

      - alert: QantoValidatorInactive
        expr: increase(qanto_validator_votes_total[1h]) == 0
        for: 1h
        labels:
          severity: info
        annotations:
          summary: "Validator inactive on {{ $labels.node_id }}"
          description: "No validator votes in last hour."
```

### Alertmanager Configuration

```yaml
# monitoring/alertmanager/config.yml
global:
  resolve_timeout: 5m
  slack_api_url: 'https://hooks.slack.com/services/REDACTED'

route:
  receiver: 'default'
  group_by: ['alertname', 'node_id']
  group_wait: 30s
  group_interval: 5m
  repeat_interval: 4h
  routes:
    - match:
        severity: critical
      receiver: 'pagerduty-critical'
      continue: true
    - match:
        severity: warning
      receiver: 'slack-warnings'
      group_interval: 10m

receivers:
  - name: 'default'
    slack_configs:
      - channel: '#qanto-alerts'
        send_resolved: true

  - name: 'pagerduty-critical'
    pagerduty_configs:
      - service_key: 'REDACTED'
        severity: critical

  - name: 'slack-warnings'
    slack_configs:
      - channel: '#qanto-warnings'
        send_resolved: true
```

---

## Log Aggregation with Loki

### Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                    LOG AGGREGATION                               │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│   Qanto Node → stdout/stderr (JSON)                             │
│        │                                                         │
│        ▼                                                         │
│   Promtail (scrape) → Loki (store) → Grafana (query)           │
│                                                                  │
│   Sources:                                                       │
│   - /var/log/qanto/node.log                                     │
│   - /var/log/qanto/mining.log                                   │
│   - /var/log/qanto/p2p.log                                      │
│   - stdout/stderr (if running via systemd/docker)               │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Promtail Configuration

```yaml
# monitoring/promtail/config.yml
server:
  http_listen_port: 9080
  grpc_listen_port: 0

positions:
  filename: /tmp/positions.yml

clients:
  - url: http://loki:3100/loki/api/v1/push

scrape_configs:
  - job_name: qanto-node
    static_configs:
      - targets:
          - localhost
        labels:
          job: qanto-node
          node_id: "{{ .NodeID }}"
          __path__: /var/log/qanto/*.log
    pipeline_stages:
      - json:
          expressions:
            level: level
            message: message
            timestamp: timestamp
            module: module
      - labels:
          level:
          module:
      - timestamp:
          source: timestamp
          format: "2006-01-02T15:04:05Z"

  - job_name: qanto-stdout
    static_configs:
      - targets:
          - localhost
        labels:
          job: qanto-stdout
          __path__: /var/log/qanto/stdout.log
    pipeline_stages:
      - json:
          expressions:
            level: level
            message: message
            timestamp: timestamp
      - labels:
          level:
```

### Loki Configuration

```yaml
# monitoring/loki/config.yml
auth_enabled: false

server:
  http_listen_port: 3100
  grpc_listen_port: 9095

common:
  path_prefix: /loki
  storage:
    filesystem:
      chunks_directory: /loki/chunks
      rules_directory: /loki/rules
  replication_factor: 1
  ring:
    kvstore:
      store: inmemory

schema_config:
  configs:
    - from: 2024-01-01
      store: tsdb
      object_store: filesystem
      schema: v13
      index:
        prefix: index_
        period: 24h

limits_config:
  retention_period: 720h  # 30 days
  max_query_parallelism: 32
  split_queries_by_interval: 15m

chunk_store_config:
  max_look_back_period: 720h

table_manager:
  retention_deletes_enabled: true
  retention_period: 720h
```

### Useful LogQL Queries

```logql
# All ERROR logs
{job="qanto-node"} |= "ERROR"

# Consensus-related errors
{job="qanto-node"} | json | module="consensus" | level="ERROR"

# High-severity alerts from tracing
{job="qanto-node"} | json | level="WARN"

# Block production logs
{job="qanto-node"} | json |~ "block.*produced"

# P2P connection issues
{job="qanto-node"} | json |~ "(peer.*disconnect|eclipse|timeout)"

# Memory/CPU warnings
{job="qanto-node"} | json |~ "(memory|cpu|disk).*(high|critical|exceeded)"
```

---

## Health Check Endpoints

### `/health` — Liveness Probe

Returns 200 OK if the node is running and can respond to requests.

```bash
curl http://localhost:8080/health
```

Response:
```json
{
  "status": "ok",
  "uptime_seconds": 86400,
  "version": "2.0.0-testnet",
  "chain_id": 1234
}
```

**Use case:** Kubernetes liveness probe. Restart container if this fails.

### `/ready` — Readiness Probe

Returns 200 OK if the node is ready to serve requests (synced, connected to peers).

```bash
curl http://localhost:8080/ready
```

Response (ready):
```json
{
  "status": "ready",
  "synced": true,
  "peers_connected": 25,
  "block_height": 1234567,
  "finality_height": 1234560
}
```

Response (not ready):
```json
{
  "status": "not_ready",
  "synced": false,
  "peers_connected": 3,
  "block_height": 1234000,
  "finality_height": 1233995,
  "reason": "syncing"
}
```

**Use case:** Kubernetes readiness probe. Don't route traffic if not ready.

### `/info` — Node Metadata

```bash
curl http://localhost:8080/info
```

Response:
```json
{
  "node_id": "12D3KooW...",
  "version": "2.0.0-testnet",
  "chain_id": 1234,
  "network_id": "qanto-mainnet",
  "protocol_version": 2,
  "mining_enabled": true,
  "validator_active": true,
  "start_time": "2026-09-10T00:00:00Z",
  "features": ["infinite-strata", "zk"]
}
```

### `/metrics` — Prometheus Exposition

```bash
curl http://localhost:8080/metrics
```

Returns all metrics in Prometheus text exposition format.

---

## Operational Procedures

### Node Startup Checklist

1. [ ] Verify configuration (`config.toml`) is valid
2. [ ] Ensure sufficient disk space (>100 GB free)
3. [ ] Verify network connectivity (ports 4001, 8080, 50051)
4. [ ] Start node with `cargo run --release --bin qanto -- start --config config.toml`
5. [ ] Verify node appears in monitoring dashboard
6. [ ] Verify peer connections (`qanto_peers_connected > 10`)
7. [ ] Verify block sync (`qanto_block_height` increasing)
8. [ ] Verify finality (`qanto_finality_lag < 50`)

### Routine Maintenance

| Task | Frequency | Indicator |
|------|-----------|-----------|
| Check disk usage | Daily | `qanto_disk_usage_bytes` |
| Review alert history | Daily | Grafana alert panel |
| Check peer diversity | Weekly | `qanto_peers_connected` distribution |
| Review performance metrics | Weekly | TPS, finality time, block propagation |
| Update monitoring dashboards | Monthly | New metrics, new alerts |
| Test alert delivery | Monthly | Manual alert trigger |
| Review log retention | Monthly | Loki storage usage |

### Incident Response

1. **Alert fires:** Check dashboard for context
2. **Identify severity:** Critical vs Warning vs Info
3. **Investigate:** Check logs (Loki), metrics (Prometheus), node status
4. **Mitigate:** Restart node, clear mempool, rollback if needed
5. **Communicate:** Update status page, notify team
6. **Post-mortem:** Document root cause and prevention measures

---

*This document is a living reference. Update when new metrics are added or operational procedures change.*
