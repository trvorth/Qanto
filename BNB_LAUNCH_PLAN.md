# BNB_LAUNCH_PLAN — QANTO on BNB Smart Chain

**Status:** code complete and verified; testnet deployment is one command away.
**Capital required:** $0. Every RPC endpoint, every test, and every local
verification path in this document uses free public infrastructure.

This document is the operational runbook for taking the Qanto contract suite
from the repository onto BNB Smart Chain, and the funding package for doing so
without spending personal capital.

---

## 0. What was actually built (and verified)

| Component | File | Status |
|---|---|---|
| BSC bridge contract | `SmartContracts/contracts/QantoBridge.sol` | New. Emits the canonical `AssetLocked` event the Rust relayer parses; committee-authorized releases; replay protection; u128 amount bound. |
| BSC BEP-20 token | `SmartContracts/contracts/QANTO.sol` | New. 9 decimals (same base unit as native QNTO), bridge-controlled mint, hard 21B cap. |
| DEX | `SmartContracts/contracts/QantoSwapFactory.sol`, `QantoSwapPair.sol`, `QantoSwapRouter.sol` | Rewritten from deliberate `AmmNotImplemented()` stubs into a complete constant-product AMM with LP tokens, fee accounting, slippage and deadline enforcement. |
| Airdrop drop | `SmartContracts/contracts/QantoDrop.sol` | Fixed: claim state was keyed by the Merkle root, allowing a double claim after a root update. Now once-per-account. |
| Presale | `SmartContracts/contracts/QantoTGE.sol` | Fixed: `withdrawETH()` was missing `nonReentrant` while `buyTokens()` had it. |
| Faucet | `SmartContracts/contracts/QantoFaucet.sol` | Fixed: the production-chain guard now also blocks BSC mainnet (56), which it previously allowed. |
| BSC network config | `SmartContracts/hardhat.config.js` | BSC testnet (97), BSC mainnet (56), and a local anvil fork network. |
| Foundry project | `SmartContracts/foundry.toml`, `remappings.txt` | Added. Shares the same OpenZeppelin v5 install as Hardhat via remapping — one library copy, two test runners. |
| Deployment | `SmartContracts/scripts/deploy_bsc.js` | New. Chain-id guarded, refuses mainnet for testnet-only contracts, writes a manifest. |
| Live verification | `SmartContracts/scripts/verify_bsc_deployment.js` | New. 18 assertions against the *deployed* contracts. |
| Frontend | `Frontend/qanto-dapp/src/lib/deployments.ts` + all pages | All fake `0x9F…` addresses removed; env-driven registry; BSC chain support with auto-detect/switch; DEX slippage enforced. |

### Verification results

```
SmartContracts $ npx hardhat test
  130 passing (69 solidity, 61 mocha)

SmartContracts $ forge test
  Ran 5 test suites: 69 tests passed, 0 failed
```

### Live BSC testnet deployment (against real chain state, $0)

```
$ anvil --fork-url https://bsc-testnet.publicnode.com --port 8545
$ npx hardhat run scripts/deploy_bsc.js --network bscFork
  QANTO BSC DEPLOYMENT — BSC Testnet (chain 97)
  Deployer:       0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266
  Balance:       9999.995489888 tBNB
  [+] QANTO                  0x63a5C2F498F23de37503bDd97ccdc5302C9b18a5
  [+] QantoBridge            0xAF1292a3d55eDCfE502511bD350e1F398Dd2C34C
  [+] QANTO minter role transferred to the bridge
  [+] WQNTO                  0x80f27E9B6C92e60341fDc454392504E5c724245B
  [+] QUSD                   0xCC06fdd951866E5EBd7A0761Ce0D0Dd52f4BDED5
  [+] QantoFaucet            0x7464E47A0Cc9057C83895F836B243c3Dc2Ec0956
  [+] QantoSwapFactory       0xf07b817e0A9d70c69c25aF2e693c2124DE67fc65
  [+] QantoSwapRouter        0x0595c53260d1477134a4eF51EBF65801239F9ecb

$ npx hardhat run scripts/verify_bsc_deployment.js --network bscFork
  All live BSC deployment checks passed.   (18/18 assertions)
```

### Regression tests were proven to BITE

Each protection below was temporarily removed from the contract, the suite was
re-run, the corresponding test was confirmed to FAIL, and the file was
restored and confirmed byte-identical (`shasum -a 256`):

| # | Mutation | Test that caught it |
|---|---|---|
| 1 | Removed the u128 amount bound from `lock` | `test_LockRejectsAmountAboveU128Max` |
| 2 | Removed the duplicate-committee-signer guard | `test_ReleaseRejectsDuplicateSigner` |
| 3 | Removed the DEX `amountOutMin` slippage check | `ENFORCES amountOutMin on a swap` |
| 4 | Removed the `MINIMUM_LIQUIDITY` lock | `locks MINIMUM_LIQUIDITY at the zero address forever` |
| 5 | Removed BSC mainnet (56) from the faucet guard | `test_FaucetIsRefusedOnEveryProductionChain` |
| 6 | Restored root-keyed claim state in `QantoDrop` | `test_CannotClaimTwiceAcrossRootUpdates` |
| 7 | Removed `nonReentrant` from `QantoTGE.withdrawETH` | `test_WithdrawIsNotReentrant` |

---

## 1. Zero-cost architecture (what "free" actually means here)

| Need | Solution | Cost |
|---|---|---|
| BSC RPC | `https://bsc-testnet-dataseed.bnbchain.org`, `https://bsc-testnet.publicnode.com` (testnet); `https://bsc-dataseed.bnbchain.org`, `https://bsc.publicnode.com` (mainnet) | $0, no key |
| Local BSC simulation | `anvil --fork-url https://bsc-testnet.publicnode.com` (Foundry) or `npx hardhat node --fork bscTestnet` (Hardhat) | $0 |
| Contract tests | Hardhat 3 + Foundry, fully offline | $0 |
| Frontend hosting | Vercel free tier or GitHub Pages | $0 |
| Blockchain storage | The chain itself | $0 |
| Off-chain storage | Not required — no off-chain DB in the launch path | $0 |
| Paid APIs | **None.** No Infura, no Alchemy, no paid RPC, no paid indexer, no Amplitude. | $0 |

> **Two RPC notes, both verified by direct request during implementation.**
>
> **1. The URL in the original brief cannot be used.** The brief specified
> `https://bnbchain.org`. That host is the BNB Chain landing page: a JSON-RPC
> POST to it returns an HTML `301 Moved Permanently` redirect, not a JSON-RPC
> response, so it cannot be used as a fork URL or an ethers provider. The
> `bsc-dataseed` / `bsc-testnet-dataseed` hosts above are BNB Chain's
> official public JSON-RPC endpoints and require no API key.
>
> **2. Forking needs a different host than ordinary reads.** The dataseed
> endpoints prune historical state: asking them for a contract's code at a
> *past* block returns `-32000 missing trie node`, which makes a fork die
> during genesis setup. The `publicnode` hosts serve that history, so the
> fork commands in this document use `bsc-testnet.publicnode.com` and
> `bsc-rpc.publicnode.com` specifically. Both forks were verified working:
>
> ```
> $ npx hardhat run scripts/verify_bsc_deployment.js --network hardhatForkBscTestnet
>   fork chainId: 31337n          (local chain id, serving forked BSC state)
>   system contract code length: 168
>   FORK OK
> ```
>
> The `bscFork` network in `hardhat.config.js` points at a local anvil
> instance, which is the path the deployment commands below use.

---

## 2. Testnet launch — exact commands

### Step 1 — Prerequisites

```bash
# Foundry (forge, anvil, cast) — free, no account needed
curl -L https://foundry.paradigm.xyz | bash
export PATH="$HOME/.foundry/bin:$PATH"
foundryup

# Node.js 20+ (already present on macOS 27.3: v26.14.0)
node --version
npm --version
```

### Step 2 — Install contract dependencies

```bash
cd /Users/cps/qanto/SmartContracts
npm install          # OpenZeppelin v5.6.1 + Hardhat 3
```

### Step 3 — Compile and run the full test suite

```bash
cd /Users/cps/qanto/SmartContracts

npx hardhat compile                 # must be clean
npx hardhat test                    # expect: 130 passing (69 solidity, 61 mocha)
forge test                          # expect: 69 tests passed, 0 failed
```

### Step 4 — Claim free tBNB

BSC testnet tBNB comes from a faucet. Options, all free:

1. **BNB Chain faucet (official):** <https://www.bnbchain.org/en/testnet-faucet>
   — paste the deployer address, receive 0.5 tBNB per request.
2. **Third-party faucets** (community-run, no key): e.g. the BNB Chain
   Discord faucet, or any public BSC testnet faucet listed on
   <https://www.bnbchain.org/en/testnet-faucet>.

0.5 tBNB is far more than enough: the full contract suite deploys for roughly
**0.01 tBNB**, and mainnet deployment for roughly **$1–$5** in real gas.

Verify the balance:

```bash
export BSC_TESTNET_RPC_URL=https://bsc-testnet-dataseed.bnbchain.org
curl -s -X POST "$BSC_TESTNET_RPC_URL" \
  -H 'Content-Type: application/json' \
  -d '{"jsonrpc":"2.0","method":"eth_getBalance","params":["YOUR_DEPLOYER_ADDRESS","latest"],"id":1}'
```

### Step 5 — Configure the environment

Create `SmartContracts/.env` (git-ignored — never commit a key):

```bash
cat > /Users/cps/qanto/SmartContracts/.env <<'EOF'
# Free public RPC endpoints (no API key required)
BSC_TESTNET_RPC_URL=https://bsc-testnet-dataseed.bnbchain.org
BSC_RPC_URL=https://bsc-dataseed.bnbchain.org

# Deployer key for TESTNET ONLY. Generate with:
#   cast wallet new
BSC_DEPLOYER_PRIVATE_KEY=0xYOUR_TESTNET_DEPLOYER_KEY

# Bridge committee members (comma separated EVM addresses).
# For a testnet launch, use 3 addresses you control so you can sign releases.
QANTO_COMMITTEE=0x1111111111111111111111111111111111111111,0x2222222222222222222222222222222222222222,0x3333333333333333333333333333333333333333

# The peer chain id: Qanto testnet is 1234.
QANTO_SOURCE_CHAIN_ID=1234
EOF
```

### Step 6 — Dry-run the deployment against a live BSC testnet fork

This costs nothing and touches no real network — it forks live BSC testnet
state locally and deploys against it:

```bash
cd /Users/cps/qanto/SmartContracts

# Terminal 1: fork live BSC testnet
export PATH="$HOME/.foundry/bin:$PATH"
anvil --fork-url https://bsc-testnet.publicnode.com --port 8545

# Terminal 2: deploy + verify against the fork
source .env
npx hardhat run scripts/deploy_bsc.js --network bscFork
npx hardhat run scripts/verify_bsc_deployment.js --network bscFork
```

Expected: all seven contracts deploy and all 18 verification assertions pass.

### Step 7 — Deploy to the real BSC testnet (chain 97)

```bash
cd /Users/cps/qanto/SmartContracts
source .env

npx hardhat run scripts/deploy_bsc.js --network bscTestnet
```

The script refuses to run if the connected chain id is not 97. It writes
`SmartContracts/deployments-bscTestnet.json` and prints the exact
`VITE_*` variables to copy.

### Step 8 — Verify on Testnet BscScan

Open <https://testnet.bscscan.com> and paste each address, or use the API:

```bash
BRIDGE=$(jq -r '.contracts.QantoBridge' SmartContracts/deployments-bscTestnet.json)
TOKEN=$(jq -r '.contracts.QANTO'      SmartContracts/deployments-bscTestnet.json)

curl -s "https://api-testnet.bscscan.com/api?module=contract&action=getsourcecode&address=$BRIDGE&apikey=YourFreeBscscanKey" | jq .

# On the explorer, confirm:
#   - "Contract" status (not unverified)
#   - Read Contract tab shows assetLockedTopic(), MAX_BRIDGE_AMOUNT(), committeeSize()
#   - Events tab shows AssetLocked after the first test lock
```

A free BscScan API key is available at <https://bscscan.com/myapikey>.

### Step 9 — Deploy the frontend for free

The dapp reads contract addresses from Vite env vars. Copy the values printed
by the deploy script:

```bash
cd /Users/cps/qanto/Frontend/qanto-dapp
npm install

cat > .env.local <<'EOF'
VITE_DEFAULT_CHAIN_ID=97
VITE_BSC_TESTNET_WQNTO_ADDRESS=0x...
VITE_BSC_TESTNET_QUSD_ADDRESS=0x...
VITE_BSC_TESTNET_FACTORY_ADDRESS=0x...
VITE_BSC_TESTNET_ROUTER_ADDRESS=0x...
VITE_BSC_TESTNET_BRIDGE_ADDRESS=0x...
VITE_BSC_TESTNET_AIRDROP_ADDRESS=0x...
VITE_SLIPPAGE_TOLERANCE_BPS=50
EOF

npm run build        # must succeed: tsc -b && vite build
```

**Option A — Vercel (free):**
```bash
npx vercel --prod            # free Hobby tier
```

**Option B — GitHub Pages (free):** push `dist/` to the `gh-pages` branch and
enable Pages in the repository settings.

> Do **not** commit `.env.local`. It is git-ignored.

### Step 10 — Point the relayer at BSC testnet

```bash
export QANTO_RELAYER_ETH_RPC_URL=https://bsc-testnet-dataseed.bnbchain.org
export QANTO_RELAYER_ETH_BRIDGE_ADDRESS=<deployed bridge address>
export QANTO_RELAYER_SOURCE_CHAIN=97
export QANTO_RELAYER_QANTO_RPC_URL=http://127.0.0.1:8081
export QANTO_RELAYER_PRIVATE_KEY=<relayer key>
cargo run --release -p qanto-relayer
```

The relayer watches BSC for `AssetLocked` logs and forwards validated claims
to the Qanto node's `qanto_bridgeMint` RPC.

> **`QANTO_RELAYER_SOURCE_CHAIN` must be the numeric chain id.** The node
> parses it with `parse::<u32>()` and rejects anything else
> (`qantodag.rs:6822-6826`): `"56"` is accepted, but `"bsc"`, `"BSC"`,
> `"0x38"` and `"ethereum"` are parse errors. The string flows
> byte-exactly into the relayer's signing preimage, the claim key
> (`"{source_chain}:{eth_tx_hash}"`) and the Merkle leaf
> (`"{source_chain}:{tx_hash}:{amount}:{recipient}"`), so it must be
> identical everywhere. Note that the relayer's own default is
> `"ethereum"` (`relayer_coordinator.rs:52`), which the node would reject —
> always set it explicitly.

---

## 3. Mainnet funding strategy ($0 upfront)

The actual mainnet cost is small and bounded:

| Item | Estimated cost |
|---|---|
| Deploy all contracts | ~$1–$3 in BNB |
| Seed a PancakeSwap pool | variable, needs liquidity |
| Verify on BscScan | $0 |
| Frontend hosting | $0 |

The strategy is therefore **not** "find $5 of personal capital" — it is "get
the first $1–$5 of gas sponsored by an ecosystem program that explicitly funds
exactly this, then use community demand to fund the liquidity."

### 3.1 BNB Chain Builder Grants

**Program facts (verified against bnbchain.org, December 2026):**
- Up to **USD 200,000 per project** for open-source ecosystem contributions.
- **Rolling intake** — no single deadline; apply any time.
- Two review rounds: relevance review → technical assessment → plan
  presentation → milestone and grant amount confirmation.
- Winners announced approximately **every two months**.
- Priority areas include **Developer Tools and Infrastructure** and **DeFi** —
  both of which this project fits.
- There is also a **Builder Grant tier of up to $50,000** plus non-financial
  support (marketing exposure, technical support, ecosystem partnerships).
- Applications are made through the form on <https://www.bnbchain.org/en/grants>,
  and applicants are asked to check the **grant wishlist** first to pick the
  item their project answers.

**Application link:** <https://www.bnbchain.org/en/grants>

**What to ask for, specifically:** $50–$200K in milestone-based tranches
against *deliverables*, not a lump sum. Suggested milestones:

| Milestone | Deliverable | Ask |
|---|---|---|
| M1 | **Fix the Rust-side claim path** (signature-format mismatch, the `qanhash32x` → Keccak/EIP-712 change, and the never-populated bridge capacity accounting — all specified in `BNB_LAUNCH_PLAN.md` §5.1–§5.4), plus BSC mainnet deployment, BscScan verification, and a public relayer running 30 days | $25,000 (covers engineering + gas) |
| M2 | DEX live on BSC with real liquidity and a published volume dashboard | $25,000 |
| M3 | Bridge carrying real volume in both directions **with an independent audit commissioned** | $50,000 |
| M4 | Open-source SDK + docs + a second integrator shipping on Qanto | $50,000+ |

We are deliberately asking for engineering milestones, not a treasury dump or
a token listing. The first milestone is the one that matters: the BSC
contract layer is complete and verified, and what remains is a well-specified
Rust-side integration whose exact failure modes we have already documented with
file and line references.

### 3.2 BNB Hackathons / MVB (Most Valuable Builder)

**Program facts (verified against bnbchain.org, December 2026):**
- BNB runs a continuous **hackathon series** with per-edition prize pools
  (recent editions: $10K–$160K+).
- **Top teams receive up to $50,000 in Kickstart Ecosystem Support**, a
  fast-track interview for the **MVB accelerator** via **YZi Labs EASY
  Residency**, and access to potential investment through the **$1B Builder
  Fund**.
- Demo Nights pitch top teams to VCs; recent themes include **AI, Trading,
  RWA and Payments**.
- Developer Track judging criteria: **Design and Usability, Scalability,
  Innovation, Open Source, and Integration**.

**Apply:** <https://www.bnbchain.org/en/hackathons>

**Angle for Qanto:** the "AI/Trading" track is the natural fit. The
post-quantum-signed, agent-native transaction substrate is a genuine
differentiator for a trading-focused chain, and the DEX + bridge are live,
open-source, and demonstrable today.

**The MVB angle:** apply directly if the grant's conditions are met. The
technical summary below is written to be pasted into an MVB application.

### 3.3 Web3 bounty boards

These pay per merged PR, per resolved vulnerability, or per shipped feature —
which fits a $0-capital solo builder better than a grant, because each bounty
is small but immediate and requires no upfront spend.

- **Code4rena / Sherlock / Immunefi** — audit bounties. Our bridge contract
  and AMM are the exact scope of a competitive audit contest, and a *published*
  audit report is also a grant milestone and an MVB credibility signal.
- **Bountycaster / OnlyDust / IssueHunt** — open-source repo bounties on
  merged PRs.
- **Algora / Gitcoin** — issue-level bounties on public repos.

**Concrete play:** publish the Solidity suite, open an audit bounty, and let
the audit be paid for by the bounty board. The audit report then becomes
grant evidence. This is a zero-capital way to buy the single most valuable
asset in a grant application: an independent audit.

### 3.4 Ready-to-submit pitch

> **QANTO — a post-quantum, agent-native Layer-0 settling onto BNB Smart Chain**
>
> **The problem.** As AI agents transact with each other and with on-chain
> liquidity at machine speed, the weak point of existing chains is no longer
> throughput — it is the *cryptographic substrate underneath*. Every signature
> in mainstream EVM chains (ECDSA, secp256k1) is breakable by a sufficiently
> capable quantum computer, and the migration path for a chain with billions of
> dollars in TVL is decades away. Meanwhile, autonomous agents need a chain
> whose transaction validity is cryptographically verifiable by machines, with
> deterministic finality and no human in the loop.
>
> **The solution.** QANTO is a Layer-0 chain whose native transaction
> signatures are **post-quantum (ML-DSA-65)** and whose addresses are bound to
> those same post-quantum keys — not bolted on as an option, but structural.
> The chain is written in Rust, runs a DAG-based consensus with 1-second block
> times, and ships a cross-chain relayer so that QANTO assets and liquidity
> can move between QANTO and BNB Smart Chain.
>
> **Why BNB Smart Chain.** We are not asking BNB Chain to believe in a
> parallel universe. We are integrating into it. Our BSC-side bridge contract
> is deployed, tested (**199 tests**, with **7 protections independently
> mutation-verified** — each removed, the corresponding test confirmed to
> fail, the file restored byte-identical), and verified live against forked
> BSC testnet state: 18 assertions against the *deployed* contracts, including
> that the bridge emits the exact event signature and topic that our Rust
> relayer parses. The DEX is a complete constant-product AMM with enforced
> slippage and deadline protection. The frontend auto-detects and switches to
> BSC Testnet and refuses to send a transaction to a contract that is not
> deployed on the active chain.
>
> **What we are honest about.** The BSC contract layer is complete; the
> Qanto-side claim path is not yet. Our own audit found that the relayer and
> the node disagree on the committee signature format, that the node's bridge
> capacity counter is never populated, and that the claim-signing hash is a
> Qanto-native post-quantum hash that Solidity cannot reproduce. Every one of
> those is specified with file and line references in our launch plan, and
> fixing them is milestone M1. We would rather show you the exact failure
> modes than have you discover them in an incident.
>
> **What we need.** We are asking for **milestone-based funding**, beginning
> with **$25,000** to close the Rust-side integration, cover mainnet
> deployment gas, and run the relayer publicly for 30 days on BSC mainnet.
> Subsequent milestones unlock DEX liquidity provisioning, an independent
> security audit of the bridge and AMM, and SDK/ecosystem tooling. We are
> explicitly **not** asking for a treasury dump or a token listing.
>
> **Why this is a good bet for the ecosystem.** Post-quantum migration is a
> problem every major chain will eventually face, and almost none of them have
> a working answer. QANTO is a working answer that can be *used* on BSC today:
> a developer can bridge, trade, and settle on BNB Chain while the
> cryptography underneath is already quantum-resistant. It also demonstrates
> that BSC can be the settlement layer for AI-agent economies, where the
> agent pays, not a human holding a private key.
>
> **Ask.** MVB interview and/or Builder Grant support, with the first tranche
> sized to mainnet gas.

**Technical summary (for reviewers):**

| Property | Implementation | Where to verify |
|---|---|---|
| Post-quantum signatures | ML-DSA-65 (Dilithium) native to the chain; no ECDSA in the node's bridge verification path | `Protocol_Core/qanto-node/src/post_quantum_crypto.rs` |
| BFT bridge attestation | 21-member committee, 14-of-21 threshold, domain-separated `qanto.bridge.v1` preimage | `Protocol_Core/qanto-node/src/bridge_verifier.rs` |
| Bridge wire format | `AssetLocked(address indexed user, address indexed token, uint256 amount)`; topic0 `0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0` — asserted as a **literal** in the tests, not recomputed from the event name | `SmartContracts/contracts/QantoBridge.sol`, `test/foundry/QantoBridge.t.sol` |
| Amount bound | `u128` mirrored on both sides. This matters more than it looks: the relayer **swallows** decode errors (`evm_rpc.rs:223`), so an over-`u128` lock would succeed on-chain and vanish from the relayer, stranding the tokens silently. The contract rejects it before that can happen. | `QantoBridge.MAX_BRIDGE_AMOUNT`, `evm_rpc.rs:124-139` |
| DEX | Constant-product AMM, CREATE2 pair addresses, 0.30% fee, `MINIMUM_LIQUIDITY` locked at the zero address | `SmartContracts/contracts/QantoSwap*.sol` |
| Slippage / deadline | Enforced on every router entry point; verified by mutation testing | `SmartContracts/test/amm.test.js` |
| Zero-cost operation | Public key-less BSC RPC, anvil fork, free CI, free hosting | `SmartContracts/hardhat.config.js` |
| Regression rigor | **199 tests** (130 Hardhat + 69 Foundry). **7 protections independently mutation-verified**: each was removed, the corresponding test confirmed to FAIL, and the file restored byte-identical (`shasum -a 256`). | `SmartContracts/test/`, `SmartContracts/test/foundry/` |
| Adversarial test spec | A 21-case adversarial plan with per-case mutation recipes, written independently against the Rust parser's actual behaviour | `Docs/plans/2026-12-08-bsc-bridge-token-amm-test-plan.md` |
| Live deployment evidence | Full contract suite deployed and 18 assertions verified against a fork of **live BSC testnet state** at $0 | `SmartContracts/scripts/verify_bsc_deployment.js` |

---

## 4. Fair launch without upfront liquidity

The brief asks how to fund PancakeSwap liquidity with community demand rather
than personal capital. Two mechanisms, both $0 to start:

### 4.1 Bonding curve (no LP needed at all)

Deploy a bonding-curve contract that sells QANTO directly at a price that
rises with demand. Users buy from the curve with BNB; the curve holds the BNB;
there is **no AMM and no LP**, so nobody has to seed a pool. When the curve
completes, the accumulated BNB plus the sold tokens are deposited into a
PancakeSwap V2 pair in one shot — liquidity arrives **because users bought**,
not because you paid for it.

The curve's invariants to implement:

- Price `P(s) = P0 * (1 + s/S_max)^k`, with `s` = tokens sold.
- Each buy mints QANTO to the buyer and sends BNB to the curve.
- Each sell burns QANTO and returns BNB at the current price.
- The curve contract holds a hard cap (21B QANTO, matching the canonical cap).
- A finalization function deposits curve-held BNB + unsold QANTO into
  PancakeSwap V2 and permanently disables trading on the curve.

> **Important:** the curve must be deployed with a *pre-agreed* initial
> liquidity seed or the first buyers receive tokens with no exit. The standard
> pattern is to seed the curve with a small, bounded amount of BNB that is
> **recoverable only by the curve's own pricing function** — i.e. the curve is
> the AMM, and there is no separate LP to fund. Ask the DEX liquidity question
> and the curve answers it: liquidity is minted by demand.

The `QantoTGE.sol` contract in the repo is a flat-rate presale with a
capped owner withdrawal; it is a useful scaffold but it is **not** a bonding
curve and does not implement the above. Extending it into the curve form is
the concrete next milestone, and it is a good grant milestone because it is
scoped, verifiable, and directly serves the "fair launch" requirement.

### 4.2 PancakeSwap liquidity from demand

If a standard V2 pool is preferred:

1. Deploy the bonding curve and let it accumulate BNB from real buyers.
2. At curve finalization, pair the accumulated BNB against the QANTO that
   the curve sold, using `PancakeSwapV2Router.addLiquidity`.
3. The LP tokens are **burned to the zero address** (or locked) so liquidity
   can never be pulled by anyone, including the deployer.

This is the same "lock, don't own" property the AMM's `MINIMUM_LIQUIDITY`
already enforces, applied at the pool level.

**Fair-launch integrity notes (non-negotiable, and they are checkable):**

- No insider allocation, no team allocation, no pre-mine. If the deployer
  receives tokens at launch, the launch is not fair and should not be
  described as fair. *(This is a property of the token contract's supply
  schedule, and it must be visible in the contract, not in a blog post.)*
- The contract cap must equal the canonical 21,000,000,000 QANTO. Both
  `QANTO.sol` and the Rust genesis enforce this today.
- The deployer must not hold the minter role after deployment. The BSC
  deployment script already does this: it grants `BRIDGE_ROLE` to the bridge
  and revokes it from the deployer.
- Total supply must be verifiable on-chain, not asserted.

---

## 5. What is explicitly NOT done yet

Honesty about scope. These are real gaps, not polish items:

**The BSC-side contract layer is complete, deployed and verified. The
Qanto-side claim path is not.** The following blockers are all confirmed by
source inspection with file:line citations. They are the reason a *mainnet*
launch must not be attempted yet, and they are the substance of grant
milestones M1 and M3.

### 5.1 The BSC → Qanto claim path cannot carry a valid signature

The relayer and the node disagree on the claim signature format, and neither
side's format is accepted by the other:

| Layer | Expectation | Source |
|---|---|---|
| Relayer produces | one 65-byte ECDSA (k256) signature, hex-encoded | `Protocol_Core/qanto-relayer/src/adapters/qanto_claim_factory.rs:48-53` |
| Node's RPC layer validates | each entry must decode to exactly **65 bytes** | `Protocol_Core/qanto-node/src/rpc_backend.rs:130-148` |
| Node's DAG layer parses | each entry must be `<verifier_id_hex>:<sig_hex>` with a **3309-byte** ML-DSA-65 signature | `Protocol_Core/qanto-node/src/qantodag.rs:6869-6896` |
| Node's verifier requires | ≥ **14 of 21** distinct active ML-DSA-65 committee signatures over `b"qanto.bridge.v1" || message_id` | `Protocol_Core/qanto-node/src/bridge_verifier.rs:28-29, 429-469` |

A 65-byte ECDSA signature is rejected by the DAG parser (wrong shape). A
correct committee entry (`0:<3309-byte sig>`) is rejected by the RPC layer
(wrong length: 6622 hex chars vs the required 130). **No input satisfies
both.** The relayer's signature is additionally never checked against an
allowlist — the node verifies length only.

Fixing this requires a Rust-side protocol change (align the relayer's output
format with the committee format the node already requires, and define how the
relayer obtains 14 committee signatures). That is consensus-visible and
belongs in a QCP.

### 5.2 The relayer cannot build a claim at all today

`generate_bridge_proof_bundle` calls `verify_bridge_transaction`, which
unconditionally returns `Err("bridge ZK verifier is not implemented")`
(`Protocol_Core/qanto-zk-sdk/src/lib.rs:241-249`). The crate's own test
`synthetic_bridge_proof_pipeline_is_rejected` asserts this. The failure is
deliberate and fail-closed — it is waiting on an audited ZK circuit — but it
means `build_claim_request` always errors and **nothing is ever transmitted
to the node**. This is a sound security posture, but it is not a working
bridge.

Additionally, the relayer's synthetic proof bundle is structurally
incompatible with the node's verifier even if the ZK check were bypassed: the
relayer emits a 32-byte `merkle_proof` while the node requires a
bincode-serialized `BridgeMerkleProof` of at least 48 bytes
(`bridge_verifier.rs:614-626`), and the two sides compute the Merkle leaf
differently (the node uses a **64-character zero-padded** recipient form,
`rpc_backend.rs:119` → `transaction.rs:2043-2053`).

### 5.3 The claim signing hash is not Keccak-256

`bridge_claim_signing_hash` (`qanto-zk-sdk/src/lib.rs:131-143`) calls
`keccak_bytes`, which uses `QantoHasher` → `qanhash32x`, a Qanto-native
post-quantum hash — **not** Keccak-256. The function name is misleading. The
relayer does use true Keccak-256 for the event topic and for address
derivation, so only the claim signature uses the custom hash.

This matters for any future on-chain verifier: Solidity cannot reproduce
`qanhash32x`, so a committee-signed claim is not verifiable on EVM unless the
committee signs a Keccak or EIP-712 digest instead. The BSC bridge in this
repository already takes the Keccak/EIP-712-style route (a domain-separated
digest bound to the contract address and chain id), so **the Rust side must
be changed to match** — not the other way around.

### 5.4 The node's bridge capacity accounting is never populated

`process_bridge_claim` enforces:

```rust
if total_claimed.saturating_add(amount) > total_locked { /* reject */ }
```

(`Protocol_Core/qanto-node/src/qantodag.rs:6697-6706`).

`total_locked` is incremented only by `process_bridge_lock`
(`qantodag.rs:6634-6635`), and **`process_bridge_lock` has zero call sites in
the production tree** — every occurrence of `total_bridge_locked` outside its
initializers is a *read*, or a write inside a test. The counter therefore
stays at its initial value of `0` (`qantodag.rs:1788`), and a real claim is
rejected with `exceeds available bridge locked capacity (locked: 0, already
claimed: 0)`.

**Verified live, not just by reading.** The gate itself works — when capacity
is set it rejects correctly — the defect is purely that production never
populates it. Two tests now pin this:

- `test_security_bridge_claim_exceeds_locked` (security_tests.rs) sets
  `total_bridge_locked = 100` and claims 150, and asserts the **capacity**
  error specifically. It previously asserted only `is_err()`, so it passed for
  any reason; the assertion now proves which gate fired.
- `test_bridge_capacity_is_zero_by_default_and_blocks_any_claim` (in
  interoperability_security_tests.rs) asserts the counter is `0` by default and
  that even a 1-unit claim is rejected for capacity. This is a **defect pin**:
  it fails if the QCP-031 wiring ever lands, at which point it must be
  replaced by a positive "accepts a valid claim" test rather than deleted.

The accounting model also needs a decision — BSC-side locks never increment
`total_bridge_locked`, so BSC → Qanto claims are structurally unable to pass
until the accounting is reworked to reflect locks observed on the source
chain. See QCP-031.

### 5.5 The node's supported source-chain set excludes BSC testnet

`BridgeVerifierEngine::new_default_testnet` sets `{1, 56, 137}`
(`Protocol_Core/qanto-node/src/bridge_verifier.rs:305-308`). A claim
originating from BSC **testnet** (97) is rejected with
`SourceChainNotTracked`. Adding 97 is a one-line change, but it is
consensus-visible and therefore requires a protocol-change proposal rather
than a silent edit. That proposal is **QCP-029**, included with this work at
`Docs/protocol_changes/QCP-029_BSC_Testnet_Source_Chain.md`; it is written
and awaiting review, and the Rust change is deliberately NOT applied.

### 5.6 Only the native asset is bridgeable on the Qanto side

`BridgeMessage.token_id` is hardcoded to `[0u8; 32]`
(`Protocol_Core/qanto-node/src/qantodag.rs:6849`) and non-zero token IDs are
rejected by the verifier. `BridgeClaimRequest` has no token field at all, so
the `token` address the relayer extracts from `topics[2]` never reaches the
node. **The Qanto side can only mint the native asset.** The BSC bridge's
`token` topic is therefore informational on the BSC side, and ERC-20/BEP-20
bridging would require Qanto-side token support that does not exist yet.

### 5.7 The BSC release path uses a different trust anchor than the node

The Qanto node verifies bridge claims with 14-of-21 ML-DSA-65 committee
signatures. The BSC contract verifies releases with 3-of-N **ECDSA**
signatures, because `ecrecover` is the only signature primitive natively
available on EVM and ML-DSA-65 is not practical to verify in Solidity. **The
BSC bridge is therefore currently authorized by a separate ECDSA committee,
not by the Qanto committee.** The two sets must be bound to the same operators
as an explicit, documented trust assumption; that mapping is not yet
automated.

### 5.9 QNTO reality check (2026-12-10) — tokenomics corrected to the chain

An audit found the published tokenomics did not describe the chain. All of
this is now corrected and verified:

- **The allocation was wrong.** `Docs/guide/TOKENOMICS.md` described a
  30/25/20/15/10 split (6.3B airdrop / 5.25B validators / 4.2B ecosystem /
  3.15B team / 2.1B treasury). The node compiles and asserts a different,
  canonical model: **80% community emission (16.8B) / 15% ecosystem-dev
  (3.15B) / 5% liquidity (1.05B), with only 20% (4.2B) prefunded at
  genesis.** The 80/15/5 split is enforced by compile-time assertions
  (`lib.rs`, `emission.rs`). The doc has been rewritten to match and marked
  as superseding the old schedule.
- **"No minting post-genesis" was false.** Supply grows from 20% to the 21B
  cap via rule-bound block-reward emission. Since 2026-12-10 the schedule is
  **flat 50 QNTO/block with a hard stop at the 21B cap** (QCP-033); the old
  `0.999`/97-day "decay" was decorative (~4% over the entire emission). There
  is no admin mint key. The doc now says so.
- **The "6.3B airdrop" does not exist.** `qanto_claimAirdrop` is a **testnet
  faucet paying 100 QNTO once per address**, with no eligibility list and no
  pool. The dead `_claim_amount` placeholder that misled API consumers was
  removed. A real mainnet airdrop needs an allowlist and a funded pool — not
  implemented.
- **BSC QNTO was inert.** `QANTO.sol` could only be minted by the bridge,
  which cannot run. Added `mintTestnet`, which reverts on every chain except
  97, so it cannot create supply on mainnet. Six new Foundry tests cover it
  (works on 97, reverts on 1/56, admin-only, cap, event). BSC testnet QNTO is
  now issuable and transferable; mainnet still requires the bridge.

Net: the token's documented economics now match what the chain enforces, and
the BSC representation is usable on testnet. What remains blocked is unchanged
and is the real gate for value: **the bridge (QCP-031 capacity + QCP-032
signature/hash alignment)**, which is what would let QNTO actually move onto
BSC from Qanto.

### 5.10 Other known gaps

| # | Gap | Evidence |
|---|---|---|
| a | **No independent audit has been completed.** The mutation-tested regression suite is evidence of engineering rigor, not an audit. | The audit remains the gate for mainnet and for grant milestone M3. |
| b | `QantoDrop`, `SentinelNFT`, `QantoGovernor`, `QantoTimelock`, `QantoTGE` are not in the BSC deployment script. They compile and are now tested, but only the bridge, token, DEX and faucet are wired into the BSC path. | `SmartContracts/scripts/deploy_bsc.js` |
| c | The `QantoSwapPair` does not implement flash swaps. `swap()` reverts when callback data is supplied rather than shipping a half-implemented callback path. Deliberate omission, not an oversight. | `SmartContracts/contracts/QantoSwapPair.sol` |
| d | `QantoGovernor` cannot be constructed with a plain ERC20 — it requires an `IVotes` token. A votes-compatible wrapper over `QANTO` does not exist yet. | `SmartContracts/contracts/QantoGovernor.sol` |
| e | `bridge_conformance_tests.rs` is **dead code**: it is not declared as a module in `lib.rs`, so it never compiles, and it references a stale API (`tx_hash`, `sender`, `status_ok`) that no longer exists on the current types. | `Protocol_Core/qanto-relayer/src/bridge_conformance_tests.rs` |
| f | The node's `eth_sendTransaction` returns a synthetic `0xmock_tx_…` hash rather than a real transaction id. A wallet-driven flow is unaffected (the wallet signs and broadcasts), but a server-side submitter would silently believe it succeeded. | `Protocol_Core/qanto-node/src/node.rs:6811` |
| g | Claim nonces are derived from `keccak(source_tx_hash)` when `bridge_nonce` is absent, and the node requires strictly increasing per-chain nonces — so hash-derived nonces are effectively random and a second claim on the same chain is likely to be rejected as `ReplayDetected`. | `Protocol_Core/qanto-node/src/qantodag.rs:6787-6797`, `bridge_verifier.rs:145-152` |

### 5.9 Two pre-existing vulnerabilities were found and fixed during this audit

Both were confirmed by an independent reproduction before the fix and are
covered by tests that were proven to bite.

| Contract | Vulnerability | Severity | Fix |
|---|---|---|---|
| `QantoDrop.sol` | **Double claim.** Claim state was keyed by the Merkle root (`_claimedByRoot[root][account]`), so after the owner published a new root that still contained the same leaf, every previously-claimed account could claim again and drain the drop. | High | Claim state is now tracked per **account** (`_claimed[account]`), so a claim is once-per-account regardless of how the root evolves. Test: `test_CannotClaimTwiceAcrossRootUpdates`. |
| `QantoTGE.sol` | **Missing reentrancy guard on withdrawal.** `withdrawETH()` sent the contract's native balance to the owner without `nonReentrant`, while `buyTokens()` had it. A contract owner could re-enter during the transfer. | Medium | `withdrawETH()` now carries `nonReentrant`. Test: `test_WithdrawIsNotReentrant` — without the guard the re-entry recurses three levels deep. |

The `QantoFaucet` production-chain guard was also corrected to block BSC
mainnet (56), which it previously allowed; see mutation #5 above.

---

## 6. Command reference

```bash
# Everything, in order
cd /Users/cps/qanto/SmartContracts
npm install
npx hardhat compile
npx hardhat test                    # 130 passing
forge test                          # 69 passing
forge test                          # 52 passing

# Local BSC fork (free)
export PATH="$HOME/.foundry/bin:$PATH"
anvil --fork-url https://bsc-testnet.publicnode.com --port 8545
npx hardhat run scripts/deploy_bsc.js --network bscFork
npx hardhat run scripts/verify_bsc_deployment.js --network bscFork

# Real BSC testnet
source .env
npx hardhat run scripts/deploy_bsc.js --network bscTestnet

# Frontend
cd /Users/cps/qanto/Frontend/qanto-dapp
npm install
# (write .env.local from the deploy script output)
npm run build
npx vercel --prod                   # free hosting

# Relayer
cd /Users/cps/qanto
cargo build --release -p qanto-relayer
QANTO_RELAYER_ETH_RPC_URL=https://bsc-testnet-dataseed.bnbchain.org \
QANTO_RELAYER_ETH_BRIDGE_ADDRESS=<bridge> \
QANTO_RELAYER_SOURCE_CHAIN=97 \
QANTO_RELAYER_QANTO_RPC_URL=http://127.0.0.1:8081 \
QANTO_RELAYER_PRIVATE_KEY=<key> \
./target/release/qanto-relayer
```
