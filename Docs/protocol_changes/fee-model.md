# Fee Model

## Multi-Dimensional Fee Structure

Qanto implements a multi-dimensional fee model where transaction costs depend on computational complexity, storage usage, network congestion, and optional priority.

## Formula

```
Total Fee = (Base Fee + Complexity Fee + Storage Fee) × Congestion Multiplier + Priority Fee
```

## Components

| Component | Description | Default |
|-----------|-------------|---------|
| **Base Fee** | Fixed cost for any transaction | 0.0001 QANTO |
| **Complexity Fee** | Multiplier based on operation type | 1.0x–5.0x |
| **Storage Fee** | Per-byte cost for on-chain data | 0.000001–0.00001 QANTO/byte |
| **Congestion Multiplier** | Dynamic based on network load | 1.0x–3.0x |
| **Priority Fee** | Optional tip for faster inclusion | User-defined |

## Complexity Multipliers

| Operation Type | Multiplier |
|----------------|------------|
| Simple Transfer | 1.0x |
| Smart Contract Call | 1.5x–5.0x |
| Multi-Signature | 1.2x per additional sig |
| Cross-Chain | 2.0x |
| Privacy (ZK) | 3.0x |

## Congestion Pricing

- Under 70% of target TPS (10M): 1.0x multiplier
- 70%–100%: Linear increase to 1.5x
- Over 100%: Exponential increase (quadratic)

## Fee Distribution

| Recipient | Share |
|-----------|-------|
| Validators | 70% |
| Development Fund | 20% |
| Burn | 10% |

## Examples

| Transaction | Estimated Fee |
|-------------|---------------|
| Simple transfer | ~0.000132 QANTO |
| Multi-sig (2-of-3) | ~0.000236 QANTO |
| Contract deployment (10KB) | ~0.1027 QANTO |
| Cross-chain transfer | ~0.0012 QANTO |
| Privacy transaction | ~0.0053 QANTO |
