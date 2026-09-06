# QANTO Protocol — Incident Response Plan

**Version**: 1.0
**Date**: September 2026
**Scope**: Protocol Core, Bridge, Governance, Network Operations
**Audience**: Security team, node operators, validators, core developers

---

## 1. Overview

This document defines the incident response procedures for the QANTO protocol. It covers key compromise response, chain fork resolution, emergency shutdown procedures, and communication protocols.

### Incident Severity Levels

| Level | Name | Description | Response Time |
|-------|------|-------------|---------------|
| **P0** | Critical | Active exploit, fund loss, or chain halt | Immediate (< 15 min) |
| **P1** | High | Potential exploit, significant degradation | < 1 hour |
| **P2** | Medium | Minor vulnerability, performance degradation | < 4 hours |
| **P3** | Low | Informational, no immediate risk | < 24 hours |

### Response Team Roles

| Role | Responsibility | Backup |
|------|---------------|--------|
| **Incident Commander** | Coordinates response, makes final decisions | Deputy IC |
| **Security Lead** | Analyzes vulnerability, develops fix | Security team member |
| **Protocol Engineer** | Implements and tests fix | Core developer |
| **Communications Lead** | Manages external communications | Community manager |
| **Node Operations** | Coordinates node updates | DevOps engineer |

---

## 2. Key Compromise Response

### 2.1 Overview

Key compromise is a **P0 incident** requiring immediate response. This covers validator keys, bridge relayer keys, and administrative keys.

### 2.2 Detection

**Indicators of compromise**:
- Unexpected blocks signed by validator
- Unauthorized bridge claims
- Anomalous governance proposals
- Unusual transaction patterns from known addresses
- Reports from community or monitoring systems

### 2.3 Immediate Actions (0-15 minutes)

1. **Assess scope**:
   - Identify which key(s) are compromised
   - Determine if funds are at risk
   - Check if the compromise is ongoing

2. **Contain**:
   - If validator key: stop the validator immediately
   - If bridge relayer: pause bridge operations
   - If admin key: revoke associated permissions

3. **Alert**:
   - Notify Incident Commander
   - Activate security response channel (#security-incidents)
   - Begin incident log

### 2.4 Short-Term Actions (15-60 minutes)

1. **Investigate**:
   - Determine attack vector (phishing, malware, insider, etc.)
   - Assess extent of compromise
   - Check for lateral movement

2. **Mitigate**:
   - Generate new keys on secure hardware
   - Update validator set to exclude compromised key
   - If bridge: pause all claims until new relayer set is established

3. **Document**:
   - Record timeline of events
   - Preserve evidence (logs, network captures)
   - Document all actions taken

### 2.5 Recovery (1-24 hours)

1. **Restore operations**:
   - Deploy new keys to secure infrastructure
   - Verify new keys are functioning correctly
   - Resume normal operations

2. **Post-incident**:
   - Conduct root cause analysis
   - Implement additional security measures
   - Update key management procedures

### 2.6 Key Rotation Procedures

#### Validator Key Rotation

```bash
# 1. Generate new keypair on secure hardware
qanto-cli validator generate-key --output /secure/path/new-validator.key

# 2. Submit key rotation transaction
qanto-cli validator rotate-key --new-key /secure/path/new-validator.key

# 3. Verify rotation
qanto-cli validator info --address <validator-address>
```

#### Bridge Relayer Key Rotation

```bash
# 1. Generate new relayer keypair
qanto-cli bridge generate-relayer-key --output /secure/path/new-relayer.key

# 2. Submit relayer set update proposal
qanto-cli governance propose-relayer-update --new-relayers <new-relayer-list>

# 3. After governance approval, activate new relayer set
qanto-cli bridge activate-relayer-set --proposal-id <proposal-id>
```

### 2.7 Key Compromise Checklist

- [ ] Compromised key identified and scope assessed
- [ ] Validator/relayer operations halted
- [ ] Security team alerted and incident log started
- [ ] New keys generated on secure hardware
- [ ] Key rotation transaction submitted and confirmed
- [ ] New keys verified operational
- [ ] Root cause analysis initiated
- [ ] Additional security measures implemented
- [ ] Incident report published

---

## 3. Chain Fork Resolution

### 3.1 Overview

Chain forks can occur due to consensus bugs, network partitions, or malicious activity. This section covers detection, analysis, and resolution procedures.

### 3.2 Fork Types

| Type | Description | Severity |
|------|-------------|----------|
| **Temporary Fork** | Short-lived divergence, resolves naturally | P2-P3 |
| **Persistent Fork** | Long-lived divergence requiring intervention | P1-P2 |
| **Consensus Fork** | Fundamental disagreement on consensus rules | P0-P1 |
| **Malicious Fork** | Attacker-created fork for double-spend | P0 |

### 3.3 Detection

**Monitoring indicators**:
- Multiple blocks at same height from different validators
- Finality not being achieved
- Nodes reporting different chain tips
- Community reports of chain divergence

### 3.4 Analysis

1. **Identify fork point**:
   ```bash
   # Check chain status
   qanto-cli chain status
   
   # Compare with multiple peers
   qanto-cli chain compare --peers <peer-list>
   ```

2. **Determine fork type**:
   - Check if fork is due to consensus rule disagreement
   - Check if fork is due to network partition
   - Check if fork is malicious (unauthorized blocks)

3. **Assess impact**:
   - Number of blocks affected
   - Transactions at risk
   - Finality status

### 3.5 Resolution Procedures

#### Temporary Fork (Self-Healing)

1. **Monitor**: Wait for natural resolution (typically 1-2 epochs)
2. **Verify**: Confirm finality is restored
3. **Document**: Record fork details for analysis

#### Persistent Fork (Manual Intervention)

1. **Coordinate**: Contact other validators to agree on canonical chain
2. **Select chain**: Choose chain with:
   - Greater total stake weight
   - More finalized blocks
   - Greater chain work
3. **Coordinate rollback**: If necessary, coordinate with validators to rollback to fork point
4. **Verify**: Confirm all nodes converge on canonical chain

#### Consensus Fork (Emergency)

1. **Halt**: Consider emergency shutdown if consensus cannot be reached
2. **Analyze**: Determine root cause (bug, attack, misconfiguration)
3. **Fix**: Deploy patch or configuration change
4. **Restart**: Coordinate network restart with fix applied

#### Malicious Fork (Attack Response)

1. **Identify attacker**: Analyze fork origin and attacker addresses
2. **Slash**: Submit slashing evidence for equivocation
3. **Isolate**: Block attacker peers at P2P layer
4. **Coordinate**: Work with honest validators to maintain canonical chain
5. **Recover**: If funds stolen, trace and attempt recovery

### 3.6 Fork Resolution Checklist

- [ ] Fork detected and severity assessed
- [ ] Fork point identified
- [ ] Fork type determined (temporary/persistent/consensus/malicious)
- [ ] Impact assessed (blocks, transactions, finality)
- [ ] Resolution strategy selected
- [ ] Validators coordinated (if manual intervention needed)
- [ ] Canonical chain verified
- [ ] Finality restored
- [ ] Root cause analysis completed
- [ ] Preventive measures implemented

---

## 4. Emergency Shutdown Procedures

### 4.1 Overview

Emergency shutdown is a last-resort measure to protect funds and prevent further damage during a critical incident. This section covers when and how to execute an emergency shutdown.

### 4.2 Shutdown Triggers

An emergency shutdown should be considered when:

- **Active exploit** is draining funds or causing irreversible damage
- **Consensus failure** prevents finality and risks double-spends
- **Bridge exploit** threatens bridge solvency
- **Critical vulnerability** cannot be patched immediately
- **Coordinated attack** threatens network integrity

### 4.3 Shutdown Authority

| Action | Authority | Threshold |
|--------|-----------|-----------|
| **Recommend shutdown** | Any core developer | Single |
| **Approve shutdown** | Security Lead + 2 Core Developers | 3-of-5 |
| **Execute shutdown** | Node Operations | Upon approval |
| **Approve restart** | Security Lead + 2 Core Developers | 3-of-5 |

### 4.4 Shutdown Procedure

#### Phase 1: Decision (0-15 minutes)

1. **Assess**: Confirm shutdown is necessary
2. **Approve**: Obtain required approvals
3. **Announce**: Notify validators and node operators

#### Phase 2: Execution (15-30 minutes)

1. **Halt block production**:
   ```bash
   # Stop validator block production
   qanto-cli validator halt
   ```

2. **Pause bridge operations**:
   ```bash
   # Pause bridge claims
   qanto-cli bridge pause
   ```

3. **Disable mempool**:
   ```bash
   # Stop accepting new transactions
   qanto-cli node disable-mempool
   ```

4. **Preserve state**:
   ```bash
   # Create state snapshot
   qanto-cli node snapshot --output /secure/path/emergency-snapshot.qdb
   ```

#### Phase 3: Verification (30-60 minutes)

1. **Confirm halt**: Verify no new blocks are being produced
2. **Verify state**: Confirm state snapshot is valid
3. **Monitor**: Watch for any continued malicious activity

### 4.5 Restart Procedure

1. **Fix applied**: Ensure vulnerability is patched or issue resolved
2. **Test**: Verify fix on testnet
3. **Approve**: Obtain restart approvals
4. **Coordinate**: Agree on restart time with validators
5. **Execute**: Restart nodes with fix applied
6. **Verify**: Confirm normal operations restored

### 4.6 Emergency Shutdown Checklist

- [ ] Shutdown trigger identified and confirmed
- [ ] Shutdown approved by required authorities
- [ ] Validators and node operators notified
- [ ] Block production halted
- [ ] Bridge operations paused
- [ ] Mempool disabled
- [ ] State snapshot created
- [ ] Halt confirmed across network
- [ ] Root cause identified and fix developed
- [ ] Fix tested on testnet
- [ ] Restart approved
- [ ] Network restarted and verified operational

---

## 5. Communication Protocols

### 5.1 Overview

Effective communication is critical during security incidents. This section defines communication channels, templates, and escalation procedures.

### 5.2 Communication Channels

| Channel | Purpose | Access |
|---------|---------|--------|
| **#security-incidents** (Discord) | Real-time incident coordination | Security team, core devs |
| **security@qanto.org** | External reports | Public |
| **security@qanto.org** | Internal security discussions | Security team |
| **Status page** | Public status updates | Public |
| **Twitter/X** | Public announcements | Communications team |
| **Blog** | Detailed post-incidents | Communications team |

### 5.3 Internal Communication

#### Incident Declaration Template

```
🚨 SECURITY INCIDENT DECLARED 🚨

Severity: [P0/P1/P2/P3]
Incident ID: INC-YYYY-NNN
Time Detected: [UTC timestamp]
Description: [Brief description]
Impact: [Known or suspected impact]
Current Status: [Investigating/Mitigating/Resolved]
Next Update: [Expected time]

Incident Commander: [Name]
Security Lead: [Name]
```

#### Status Update Template

```
📋 INCIDENT UPDATE: INC-YYYY-NNN

Time: [UTC timestamp]
Status: [Investigating/Mitigating/Resolved]
Progress: [What has been done]
Next Steps: [What will be done next]
Next Update: [Expected time]
```

### 5.4 External Communication

#### Initial Acknowledgment (within 1 hour)

```
We are aware of [brief description] and are actively investigating. 
We will provide updates as more information becomes available.
```

#### Status Update (every 2-4 hours during active incident)

```
Update on [incident description]:

- [Key finding 1]
- [Key finding 2]
- [Action taken]

Next update expected by [time].
```

#### Resolution Notice

```
We have resolved [incident description].

Summary:
- [What happened]
- [How it was resolved]
- [Impact assessment]
- [Preventive measures]

We thank the community for their patience and [reporter name] for responsible disclosure.
```

### 5.5 Responsible Disclosure

#### Receiving Reports

1. Acknowledge receipt within 24 hours
2. Assess severity and assign priority
3. Investigate and develop fix
4. Coordinate disclosure timeline with reporter
5. Credit reporter (with permission) in disclosure

#### Disclosure Timeline

| Severity | Fix Timeline | Disclosure Timeline |
|----------|-------------|---------------------|
| P0 | 24-72 hours | After fix deployed |
| P1 | 1-2 weeks | After fix deployed |
| P2 | 1 month | After fix deployed |
| P3 | Next release | With release notes |

### 5.6 Escalation Procedures

#### Escalation Matrix

| Situation | Escalate To | Timeframe |
|-----------|-------------|-----------|
| No response from on-call | Incident Commander | 15 minutes |
| IC unavailable | Deputy IC | 15 minutes |
| Decision needed | Security Lead + Core Devs | 30 minutes |
| External communication needed | Communications Lead | 1 hour |
| Legal implications | Legal counsel | 2 hours |

#### Contact Information

| Role | Primary | Backup |
|------|---------|--------|
| Incident Commander | [Name/Contact] | [Name/Contact] |
| Security Lead | [Name/Contact] | [Name/Contact] |
| Communications Lead | [Name/Contact] | [Name/Contact] |
| Legal Counsel | [Name/Contact] | [Name/Contact] |

### 5.7 Communication Checklist

- [ ] Incident declared in #security-incidents
- [ ] Incident Commander assigned
- [ ] Initial internal notification sent
- [ ] External acknowledgment published (if public)
- [ ] Regular status updates scheduled
- [ ] All stakeholders informed
- [ ] Resolution notice prepared
- [ ] Post-incident report scheduled
- [ ] Lessons learned documented

---

## 6. Post-Incident Procedures

### 6.1 Post-Incident Review

Within 48 hours of incident resolution:

1. **Timeline reconstruction**: Document exact sequence of events
2. **Root cause analysis**: Identify underlying cause
3. **Impact assessment**: Quantify damage (funds lost, downtime, etc.)
4. **Response evaluation**: Assess effectiveness of response
5. **Lessons learned**: Identify improvements for future

### 6.2 Post-Incident Report

Publish a detailed report including:

- Executive summary
- Technical details
- Timeline
- Impact assessment
- Response actions
- Root cause
- Preventive measures
- Acknowledgments

### 6.3 Preventive Measures

Based on post-incident review:

1. **Code fixes**: Patch vulnerabilities
2. **Process improvements**: Update procedures
3. **Monitoring improvements**: Add detection capabilities
4. **Training**: Conduct security training
5. **Testing**: Add regression tests

---

## 7. Drills and Training

### 7.1 Regular Drills

| Drill Type | Frequency | Participants |
|------------|-----------|--------------|
| Key compromise simulation | Quarterly | Security team, validators |
| Fork resolution simulation | Quarterly | Core devs, validators |
| Emergency shutdown simulation | Bi-annually | All stakeholders |
| Communication drill | Quarterly | Communications team |

### 7.2 Training

- New team members: Security onboarding within first week
- All developers: Annual security training
- Validators: Annual incident response briefing
- Community: Quarterly security updates

---

## 8. Appendices

### Appendix A: Key Contacts

| Organization | Contact | Purpose |
|--------------|---------|---------|
| Qanto Security | security@qanto.org | Security incidents |
| Qanto Core Devs | core@qanto.org | Protocol issues |
| Certik | [Contact] | Audit firm |
| [Law Enforcement] | [Contact] | Criminal activity |

### Appendix B: Useful Commands

```bash
# Check node status
qanto-cli node status

# Check validator status
qanto-cli validator info

# Check bridge status
qanto-cli bridge status

# Create state snapshot
qanto-cli node snapshot

# Halt validator
qanto-cli validator halt

# Pause bridge
qanto-cli bridge pause

# Check chain status
qanto-cli chain status
```

### Appendix C: Incident Log Template

```
Incident ID: INC-YYYY-NNN
Date: [UTC date]
Severity: [P0/P1/P2/P3]
Status: [Open/Investigating/Mitigating/Resolved/Closed]

Description:
[Detailed description]

Timeline:
[UTC time] - [Event]
[UTC time] - [Event]

Actions Taken:
- [Action 1]
- [Action 2]

Root Cause:
[Root cause analysis]

Impact:
[Impact assessment]

Lessons Learned:
[Lessons learned]

Preventive Measures:
- [Measure 1]
- [Measure 2]
```
