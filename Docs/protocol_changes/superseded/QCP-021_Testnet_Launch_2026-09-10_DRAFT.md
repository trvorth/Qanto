# QCP-021: Testnet Launch Plan

**Status:** Proposed
**Created:** 2026-09-10
**Author:** Protocol Engineering & Security Team
**Category:** Testnet / Launch
**Supersedes:** N/A (new proposal)

---

## 1. Abstract

This document defines the **Qanto Public Testnet Launch Plan** (codename: Ignition), establishing the genesis configuration, bootstrap infrastructure, token distribution model, validator onboarding process, and monitoring framework for the Qanto public testnet.

The testnet is designed to validate protocol safety, economic incentives, and network resilience before any value-bearing mainnet deployment. It implements the lessons from QCP-020 (Continuous Remediation) and provides a transparent, community-driven testing environment.

---

## 2. Genesis Configuration

### 2.1 Chain Parameters

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| Chain ID | `qanto-testnet-1` | Unique network identifier |
| Genesis timestamp | T+0 (launch block) | Synchronized network start |
| Block time target | 1.0 second | High-throughput testing |
| Initial difficulty | 1000 | Low barrier for testnet mining |
| Block reward | 2.5 QNTO | Incentive alignment testing |
| Max supply | 21,000,000,000 QNTO | Fixed cap, mathematically sealed |
| Decimal precision | 9 (1 QNTO = 10^9 base units) | Fixed-point arithmetic |

### 2.2 Genesis Allocation

| Allocation | Percentage | Amount (QNTO) | Vesting | Purpose |
|------------|------------|---------------|---------|---------|
| Community Airdrop | 30% | 6,300,000,000 | 100% at genesis | Broad distribution |
| Validator Rewards Pool | 25% | 5,250,000,000 | 10-year linear | Security budget |
| Ecosystem Fund | 20% | 4,200,000,000 | 4-year, 1-year cliff | Grants, development |
| Team & Contributors | 15% | 3,150,000,000 | 4-year, 1-year cliff | Core team alignment |
| Treasury | 10% | 2,100,000,000 | Governance-controlled | Protocol operations |

### 2.3 Genesis State Root

The genesis state root is computed as:

```
genesis_state_root = hash_v2(
    domain: DomainV2::StateRoot,
    chain_id: 1,
    schema: 1,
    payload: merkle_root([allocation_entries])
)
```

### 2.4 Consensus Mode

**Initial mode:** Proof-of-Work (PoW) only

**Planned activation schedule:**
- Block 0 — PoW genesis
- Block 100,000 — Hybrid PoW/DPoS activation (QIP-001 required)
- Block 500,000 — BFT finality gadget (QCP-019)

---

## 3. Bootstrap Nodes

### 3.1 Infrastructure

| Node | Region | Provider | Role |
|------|--------|----------|------|
| bootnode-1 | us-east-1 | AWS | Primary bootstrap |
| bootnode-2 | eu-west-1 | AWS | EU redundancy |
| bootnode-3 | ap-southeast-1 | AWS | APAC redundancy |
| rpc-node-1 | us-east-1 | AWS | Public RPC endpoint |
| rpc-node-2 | eu-west-1 | AWS | EU RPC endpoint |

### 3.2 Multiaddr Format

```
/ip4/<IP>/tcp/30303/p2p/12D3KooW...
```

### 3.3 Bootstrap Configuration

```toml
[network]
bootstrap_nodes = [
    "/ip4/54.12.34.56/tcp/30303/p2p/12D3KooWBUfMefQKJAkLZPAqXKRMiZ6LST4bdeZykEwovDsAdGAt",
    "/ip4/54.23.45.67/tcp/30303/p2p/12D3KooWG9h7Dz8vF2rNx5Yq3Kp8LmN4Rt6VcX1bZ0aQsYfE3mJk",
    "/ip4/54.67.89.01/tcp/30303/p2p/12D3KooWPq5Rz7vF2rNx5Yq3Kp8LmN4Rt6VcX1bZ0aQsYfE3mJk"
]
```

### 3.4 Peer Discovery

- **mDNS:** Local network peer discovery (enabled by default)
- **Kademlia DHT:** Global peer discovery via libp2p
- **Static peers:** Hardcoded bootstrap nodes for initial connection

---

## 4. Token Distribution

### 4.1 Airdrop Mechanism

**Eligibility:**
- GitHub contributors to Qanto repositories
- Discord community members (verified)
- Testnet bug reporters
- Documentation contributors

**Claim process:**
1. Register on the Qanto testnet portal
2. Complete verification (GitHub/Discord OAuth)
3. Submit Qanto address (64-char hex)
4. Receive testnet tokens (up to 10,000 QNTO per address)

### 4.2 Faucet

**Rate limit:** 100 QNTO per address per 24 hours

**Endpoint:**
```
POST /api/v1/faucet
{
    "address": "ae527b...",
    "captcha": "recaptcha_token"
}
```

### 4.3 Mining Rewards

- **Block reward:** 2.5 QNTO per block
- **Halving schedule:** Every 210,000 blocks (~2.4 days at 1s block time)
- **Minimum reward:** 0.0001 QNTO (dust threshold)

---

## 5. Validator Onboarding

### 5.1 Requirements

| Requirement | Minimum | Recommended |
|-------------|---------|-------------|
| Stake | 10,000 QNTO | 100,000+ QNTO |
| CPU cores | 4 | 8+ |
| RAM | 8 GB | 16+ GB |
| Storage | 100 GB SSD | 500+ GB NVMe |
| Bandwidth | 10 Mbps | 100+ Mbps |
| Uptime | 95% | 99.9% |

### 5.2 Onboarding Steps

1. **Run a full node** — Sync to the current block height
2. **Generate validator keys** — `qantowallet gen --validator`
3. **Acquire stake** — Obtain QNTO from airdrop, faucet, or mining
4. **Register validator** — Submit registration transaction
5. **Start block production** — Enable mining in config

### 5.3 Registration Transaction

```toml
[validator]
enabled = true
stake_amount = 10000000000000  # 10,000 QNTO in base units
validator_key = "validator.key"
mining_threads = 4
```

### 5.4 Slashing Conditions

| Offense | Penalty | Detection |
|---------|---------|-----------|
| Double signing | 100% of stake | BFT finality gadget |
| Extended downtime (>1hr) | 1% of stake per hour | Validator set monitoring |
| Invalid block production | Warning → 10% slash | Peer validation |

---

## 6. Monitoring and Support

### 6.1 Network Monitoring

| Tool | Endpoint | Purpose |
|------|----------|---------|
| Prometheus | `http://monitor.qanto.internal:9090` | Metrics collection |
| Grafana | `http://monitor.qanto.internal:3000` | Dashboards |
| Alertmanager | `http://monitor.qanto.internal:9093` | Alerting |

### 6.2 Key Metrics

| Metric | Target | Alert Threshold |
|--------|--------|-----------------|
| Block time | 1.0s | >2.0s |
| Peer count | >50 | <10 |
| Block height growth | Monotonic | Stuck >5 min |
| Mempool size | <10,000 | >50,000 |
| Validator participation | >66% | <50% |

### 6.3 Public Dashboards

- **Explorer:** https://explorer.qanto-testnet.io
- **Network Stats:** https://stats.qanto-testnet.io
- **Faucet:** https://faucet.qanto-testnet.io

### 6.4 Support Channels

| Channel | URL | Purpose |
|---------|-----|---------|
| Discord | https://discord.gg/curfp5FKWV | Community support |
| GitHub Issues | https://github.com/trvorth/Qanto/issues | Bug reports |
| Documentation | https://docs.qanto.io | Guides and references |
| Status Page | https://status.qanto.io | Network status |

### 6.5 Incident Response

**Severity levels:**

| Level | Description | Response Time |
|-------|-------------|---------------|
| SEV-1 | Network halt, funds at risk | 15 minutes |
| SEV-2 | Degraded performance, no funds at risk | 1 hour |
| SEV-3 | Minor issues, workarounds available | 24 hours |
| SEV-4 | Cosmetic, documentation issues | 72 hours |

**Escalation path:**
1. On-call engineer acknowledges
2. Security team notified (SEV-1/2)
3. Protocol lead engaged
4. Community communication published

---

## 7. Launch Checklist

### 7.1 Pre-Launch (T-14 days)

- [ ] Genesis configuration finalized and audited
- [ ] Bootstrap nodes deployed and tested
- [ ] RPC endpoints load-tested
- [ ] Faucet smart contract deployed
- [ ] Explorer and dashboards ready
- [ ] Documentation complete (this guide, RPC_API.md, QUICKSTART.md)
- [ ] Community announcement prepared

### 7.2 Launch Day (T-0)

- [ ] Genesis block produced
- [ ] Bootstrap nodes online and peered
- [ ] Public RPC endpoints accessible
- [ ] Faucet operational
- [ ] Explorer syncing
- [ ] Monitoring alerts configured
- [ ] Community channels open

### 7.3 Post-Launch (T+7 days)

- [ ] 100+ active peers
- [ ] 1000+ blocks produced
- [ ] Airdrop claims processed
- [ ] First validator registrations
- [ ] Bug reports triaged
- [ ] Performance baseline established

### 7.4 Stabilization (T+30 days)

- [ ] 500+ active peers
- [ ] 50+ validators
- [ ] All critical bugs resolved
- [ ] Network uptime >99%
- [ ] Community feedback incorporated
- [ ] Mainnet readiness assessment

---

## 8. Security Considerations

### 8.1 Threat Model

| Threat | Likelihood | Impact | Mitigation |
|--------|------------|--------|------------|
| 51% attack | Low | High | PoW + planned DDoS |
| Sybil attack | Medium | Medium | Peer scoring, stake requirements |
| Eclipse attack | Low | High | Diverse bootstrap, connection limits |
| Smart contract bug | Medium | High | Audits, formal validation |
| Validator collusion | Low | High | Slashing, decentralization |

### 8.2 Testnet-Specific Protections

- **No real value** — Testnet tokens have no monetary value
- **Frequent resets** — Testnet may be reset for major upgrades
- **Lower difficulty** — Reduces attack cost for testing
- **Monitoring** — All anomalous behavior logged and analyzed

---

## 9. Governance

### 9.1 Testnet Governance

Testnet governance is simplified for rapid iteration:

- **Parameter changes:** Core team multisig (3/5)
- **Upgrades:** Announced 48 hours in advance
- **Resets:** Announced 7 days in advance

### 9.2 Mainnet Governance Transition

Mainnet governance will transition to:

- **Token-weighted voting** — 1 QNTO = 1 vote
- **Delegation** — Token holders can delegate to validators
- **Timelock** — 48-hour delay on executed proposals
- **Veto** — Security council can veto malicious proposals

---

## 10. Timeline

| Milestone | Target Date | Dependencies |
|-----------|-------------|--------------|
| Genesis config freeze | T-14 days | QCP-021 ratification |
| Bootstrap deployment | T-7 days | Infrastructure ready |
| Documentation complete | T-3 days | All guides finalized |
| **Testnet launch** | **T-0** | All pre-launch complete |
| Validator onboarding | T+7 days | Staking activated |
| First governance vote | T+30 days | Governance module ready |
| Mainnet readiness review | T+90 days | All metrics met |

---

## 11. References

- [QCP-020: Continuous Remediation](QCP-020_Continuous_Remediation.md)
- [QCP-017: V2 Genesis Fair Launch](QCP-017_V2_Genesis_Fair_Launch.md)
- [QCP-019: BFT Finality Activation](QCP-019_BFT_Finality_Activation.md)
- [QUICKSTART.md](QUICKSTART.md) — User guide
- [RPC_API.md](RPC_API.md) — API reference
- [Qanto Architecture](../../ARCHITECTURE.md)

---

## 12. Approval

| Role | Name | Status |
|------|------|--------|
| Protocol Lead | — | Pending |
| Security Lead | — | Pending |
| Infrastructure Lead | — | Pending |
| Community Lead | — | Pending |

---

*Last updated: 2026-09-10 — QANTO v1.0.0-testnet*
