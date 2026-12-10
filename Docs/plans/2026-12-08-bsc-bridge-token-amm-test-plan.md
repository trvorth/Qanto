# BSC Bridge / BEP-20 Token / AMM — Adversarial Test Strategy

**Scope.** `SmartContracts/contracts/QantoBridge.sol`, the BSC BEP-20 QANTO token,
`QantoSwapFactory.sol` / `QantoSwapPair.sol` / `QantoSwapRouter.sol`, and the Hardhat
`bscTestnet` / `bsc` / `bscFork` network configuration.

**Status of the code under test (UPDATE, 2026-12-08 late).** This plan was
written BEFORE the implementation, against the then-current stubs. The
implementation has since landed and this plan has been partially executed. The
current state:

- `QantoBridge.sol` — **implemented** (`SmartContracts/contracts/QantoBridge.sol`).
- `QANTO.sol` — **implemented** (`SmartContracts/contracts/QANTO.sol`).
- `QantoSwapFactory.sol` / `QantoSwapPair.sol` / `QantoSwapRouter.sol` —
  **implemented**: a complete constant-product AMM with LP tokens, CREATE2 pair
  addresses, a 0.30% fee, `MINIMUM_LIQUIDITY` locked at the zero address, and
  enforced slippage and deadlines.
- Test coverage now standing at **130 Hardhat + 69 Foundry = 199 tests**, all
  passing.

**Two findings in this plan were real and have been acted on:**

1. *The public RPCs named in the original brief cannot serve a Hardhat fork.*
   `bsc-dataseed` / `bsc-testnet-dataseed` answer `eth_chainId` correctly but
   prune historical state: `eth_getCode` at a past block returns
   `-32000 missing trie node`, which kills a fork during genesis setup.
   **Fixed** in `SmartContracts/hardhat.config.js`: the fork networks now use
   `bsc-testnet.publicnode.com` and `bsc-rpc.publicnode.com`, and both forks
   were verified working.

2. *The `AssetLocked` topic assertion must use a hardcoded literal, not
   `keccak256("AssetLocked(address,address,uint256)")`.* Recomputing it from
   the event name would let a rename pass unnoticed in production.
   **Fixed**: `SmartContracts/test/foundry/QantoBridge.t.sol` and
   `SmartContracts/scripts/verify_bsc_deployment.js` now assert the literal
   `0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0`.

**One finding in this plan was wrong and is corrected here.** It states that
`configVariable(name, format)` takes a default value. It does not: the second
argument is a **format string** that must contain the literal `{variable}`.
The BSC public URLs in `hardhat.config.js` are therefore plain strings, not
`configVariable(...)` calls.

The remaining cases in this plan are still useful as an executable
specification and as a checklist for the cases not yet written. Treat the
"status of the code under test" paragraphs below as describing the pre-implementation
state.

**Grounding.** Every numeric constant, topic hash, error name, and Hardhat 3
config key in this document was verified by execution, not recalled:

| Fact | Value | How it was verified |
|---|---|---|
| `AssetLocked` topic0 | `0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0` | `ethers.id("AssetLocked(address,address,uint256)")` in the repo's own ethers 6.17.0 |
| Rust relayer topic source | `sha3::Keccak256` over `b"AssetLocked(address,address,uint256)"` | `Protocol_Core/qanto-relayer/src/adapters/evm_rpc.rs:59-64` |
| Rust u128 rule | top 16 bytes of the 32-byte word must be zero; else `"amount exceeds u128"` | `evm_rpc.rs:124-139` (`bytes[..16].iter().any(\|b\| *b != 0)`) |
| Rust topic count rule | exactly 3 topics; `log.topics.len() != 3` -> error | `evm_rpc.rs:280-285` |
| Rust topic decode | `bytes[12..]` of a 32-byte topic = address | `evm_rpc.rs:141-151` |
| Rust amount decode | `log.data` (not a topic) is the 32-byte uint256 | `evm_rpc.rs:289` |
| Rust replay key | `"{tx_hash}:{log_index}"` | `ports/types.rs:19-21` |
| HH3 default mocha timeout | 40000 ms | `hardhat-mocha/dist/src/hookHandlers/config.js:80` |
| HH3 network config key for forking | `type: "edr-simulated"` + `forking: { url, blockNumber }` | `network-manager/type-extensions/config.d.ts:69-111` |
| HH3 chain-id override | `await network.create({ override: { chainId: 56 } })` works and the contract sees `block.chainid == 56` | executed |
| Public BSC RPC `eth_chainId` | testnet `0x61` (97), mainnet `0x38` (56) | live `curl` to both dataseeds, both answered correctly |
| Uniswap-V2 `getAmountOut` reference | `amountInWithFee*reserveOut / (reserveIn*1000 + amountInWithFee)` | reimplemented and checked against a reference pair |

---

## 0. Executive summary — the five tests that matter most

Ranked by expected loss if the defect ships:

1. **T-01 `AssetLocked` topic0 + topic count + data width** — if the event signature drifts by
   one character, the Rust relayer's `eth_getLogs` filter never matches. Every lock is
   invisible to the relayer and every user believes their funds crossed the bridge.
   This is a *silent* total-failure mode: the Solidity suite would still be green.
2. **T-02 Amount exceeds `u128`** — the Rust side rejects the log and the *whole log
   is dropped* (`if let Ok(event) = Self::decode_log(...)` at `evm_rpc.rs:223` — an
   error is swallowed, not surfaced). One oversized lock and the user's tokens are
   locked on BSC forever with no release, and the relayer reports success.
3. **T-07 Bridge release reentrancy** — a malicious ERC-20 in the release path can
   re-enter and drain more than the claim authorizes.
4. **T-11 AMM `k` invariant on every swap** — without it, `swap` is a free money
   printer: a trader can pull out more than they put in.
5. **T-13 LP share inflation / first-depositor donation** — the classic AMM drain,
   where a victim's deposit is captured by a pre-seeded attacker.

---

## 1. Cross-language conformance: the Solidity contract must agree with Rust

This is the highest-risk area in the whole change and it is *not* testable from
Solidity alone. The Rust relayer has a fixed, non-negotiable contract with the EVM.

### T-01 — `AssetLocked` emits the exact topic0 the Rust relayer polls for
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** any change to the event signature (renaming the event, changing a
parameter type, adding a parameter) silently breaks relayer discovery. Because the
relayer filters `eth_getLogs` by `topics: [topic0]`, a mismatch produces *zero* events
and *zero* errors — the relayer simply reports nothing to do.

The test must assert the **hardcoded literal**, not `ethers.id(...)` computed from
the same string you also used to declare the event. If both sides use the same
constant, renaming the event renames both and the test stays green while production
breaks. So:

```js
// test/bridge.test.js
const EXPECTED_ASSET_LOCKED_TOPIC0 =
  "0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0";

it("emits AssetLocked with the exact topic0 the Rust relayer polls", async function () {
  await token.connect(alice).approve(await bridge.getAddress(), AMOUNT);
  await token.connect(alice).transfer(await bridge.getAddress(), AMOUNT);
  await bridge.connect(alice).lock(tokenAddress, AMOUNT, recipient);

  const receipt = await ethers.provider.getTransactionReceipt(tx.hash);
  const log = receipt.logs.find((l) => l.address === bridgeAddress);

  // Hardcoded literal, NOT ethers.id("AssetLocked(...)").
  expect(log.topics[0]).to.equal(EXPECTED_ASSET_LOCKED_TOPIC0);
  // Rust requires exactly 3 topics: [sig, user, token].
  expect(log.topics.length).to.equal(3);
  // Rust decodes user from topics[1], token from topics[2].
  expect(log.topics[1]).to.equal(ethers.zeroPadValue(user, 32));
  expect(log.topics[2]).to.equal(ethers.zeroPadValue(tokenAddress, 32));
  // Rust decodes the amount from log.data, and requires it to be exactly 32 bytes.
  expect(log.data.length).to.equal(66); // "0x" + 64 hex chars
});
```

**To prove it BITE:** mutate the Solidity event to
`event AssetLocked(address indexed user, address indexed token, uint256 indexed amount)`
(i.e. index the amount). The log then has 4 topics, `topics[1]`/`topics[2]` still match,
but `log.topics.length` becomes 4 and `log.data` becomes `"0x"`. The assertion
`expect(log.topics.length).to.equal(3)` fails. Restore.

**Second mutation to try:** rename the event to `AssetLockedV2`. `log.topics[0]`
becomes a different hash and the literal comparison fails. This is the mutation that
proves the test is not self-referential.

---

### T-02 — Amount must fit in `u128`; the Solidity side rejects what Rust would drop
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the Solidity contract accepts an amount the Rust relayer cannot
decode, so the relayer discards the log. Critically, `evm_rpc.rs:223` is
`if let Ok(event) = Self::decode_log(&log, &receipt, &block) { events.push(event); }` —
**decode errors are silently ignored**. An over-`u128` lock therefore produces a
bridge that looks healthy and a user whose tokens are stuck.

The Solidity contract must reject at lock time *and* at release/claim time:

```js
const MAX_U128 = (1n << 128n) - 1n; // 340282366920938463463374607431768211455

it("rejects amounts that exceed u128 at lock time", async function () {
  await expect(bridge.connect(alice).lock(tokenAddress, MAX_U128 + 1n, user))
    .to.be.revertedWithCustomError(bridge, "AmountExceedsU128");
});

it("accepts exactly u128::MAX", async function () {
  await expect(bridge.connect(alice).lock(tokenAddress, MAX_U128, user)).to.not.be.reverted;
});

// Mirror the Rust byte-level rule so the two sides cannot drift.
// Rust: bytes[..16].iter().any(|b| *b != 0) -> "amount exceeds u128"
it("matches the Rust top-16-bytes-zero decode rule", async function () {
  const word = ethers.zeroPadValue(ethers.toBeHex(MAX_U128), 32);
  expect(word.slice(2, 34)).to.equal("0".repeat(32));       // accepted by Rust
  const bad = ethers.zeroPadValue(ethers.toBeHex(MAX_U128 + 1n), 32);
  expect(bad.slice(2, 34)).to.not.equal("0".repeat(32));   // rejected by Rust
});
```

**To prove it BITE:** remove the `require(amount <= type(uint128).max)` from `lock`.
The first test then fails with "expected transaction to be reverted with custom error".

**Why this is adversarial and not a regression test:** the "obvious" version of this
test — `expect(amount).to.be.lessThanOrEqual(MAX_U128)` written in the test file
against a value the test itself chose — proves nothing about the *contract*. The
adversarial form requires the **contract** to reject, and the mutation is removing the
contract's guard.

---

### T-03 — Claim replay: a signed claim cannot be redeemed twice
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** replay of a committee-signed claim. The Rust relayer has replay
protection in `delivery_state.rs` (`should_skip` on `"{tx_hash}:{log_index}"`), but
that is the *relayer's* off-chain state — it protects the relayer from re-dispatching,
not the chain from re-executing. If the relayer's state file is lost, reset, or
replayed from a backup, the same claim can be submitted again. The on-chain contract
must independently reject it.

```js
it("rejects a replayed claim", async function () {
  const claim = await buildSignedClaim({ user: user.address, amount: AMOUNT });
  await expect(bridge.connect(relayer).release(claim))
    .to.emit(bridge, "AssetReleased")
    .withArgs(user.address, tokenAddress, AMOUNT);

  await expect(bridge.connect(relayer).release(claim))
    .to.be.revertedWithCustomError(bridge, "ClaimAlreadyProcessed");

  // The decisive assertion: balance moved exactly once.
  expect(await token.balanceOf(user.address)).to.equal(AMOUNT);
});
```

**To prove it BITE:** delete the `processed[claimId] = true` write (or the
`require(!processed[claimId])` check) from `release`. The second call then succeeds
and `balanceOf` is `2n * AMOUNT` — the test fails on both the revert expectation and
the balance assertion.

**Also test the near-miss:** a *different* claim id with the *same* amount and
recipient must still succeed, so the test does not pass merely because the nonce is
global. Assert `processed` is keyed by something that includes the source tx hash.

---

### T-04 — Committee signature set: wrong signer, too few signatures, and a forged member
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the threshold check accepts a signature set that does not contain
`threshold` distinct, valid committee members. Concretely: (a) a signature from an
address that is not a committee member; (b) `threshold - 1` signatures; (c) the *same*
valid signature repeated `threshold` times (the classic duplicate-count bug if the
implementation counts a list length instead of a distinct set).

```js
const COMMITTEE = [c1, c2, c3, c4, c5];
const THRESHOLD = 3;

it("rejects a claim signed below threshold", async function () {
  const sigs = await signClaim(claim, COMMITTEE.slice(0, THRESHOLD - 1));
  await expect(bridge.connect(relayer).release({ ...claim, sigs }))
    .to.be.revertedWithCustomError(bridge, "InsufficientSignatures");
});

it("rejects a claim signed by a non-committee address", async function () {
  const sigs = [...(await signClaim(claim, COMMITTEE.slice(0, THRESHOLD - 1))), await signWith(outsider)];
  await expect(bridge.connect(relayer).release({ ...claim, sigs }))
    .to.be.revertedWithCustomError(bridge, "InvalidSigner");
});

it("rejects duplicate signatures that do not reach a distinct threshold", async function () {
  const one = await signClaim(claim, [COMMITTEE[0]]);
  const sigs = [one, one, one];          // length 3 == threshold, distinct count 1
  await expect(bridge.connect(relayer).release({ ...claim, sigs }))
    .to.be.revertedWithCustomError(bridge, "InsufficientSignatures");
});

it("accepts a claim with threshold distinct committee signatures", async function () {
  const sigs = await signClaim(claim, COMMITTEE.slice(0, THRESHOLD));
  await expect(bridge.connect(relayer).release({ ...claim, sigs })).to.not.be.reverted;
});
```

**To prove it BITE:** change the threshold check from a distinct-set count to
`sigs.length >= threshold`. The duplicate-signature test then passes validation and
the "rejects duplicate" test fails.

**Signing in tests.** Use ethers 6 directly, not `ethers.signMessage` (which is
`undefined` at the ethers namespace level — verified). Use either:

```js
// Raw digest signing (matches Rust `sign_prehash`, which signs a 32-byte prehash
// rather than an EIP-191 personal_sign message).
const digest = ethers.TypedDataEncoder.hash(domain, types, value);
const sig = await signer.signingKey.sign(digest);   // 65 bytes, v in {27,28}
```

or EIP-712 typed data, which is the better choice because it binds `chainId` and
`verifyingContract` into the digest and prevents cross-chain signature reuse:

```js
const domain = {
  name: "QantoBridge", version: "1",
  chainId: 97, verifyingContract: await bridge.getAddress(),
};
const types = { Claim: [
  { name: "recipient", type: "address" },
  { name: "token", type: "address" },
  { name: "amount", type: "uint256" },
  { name: "sourceChainId", type: "uint256" },
  { name: "sourceTxHash", type: "bytes32" },
  { name: "logIndex", type: "uint256" },
]};
```

---

### T-05 — The claim digest binds amount, token, recipient, source chain, source tx, and log index
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** a signing hash that omits any field, so a valid committee
signature can be re-pointed at a different recipient or a larger amount. This is the
single most valuable bridge test after T-01/T-02.

The Rust side's `bridge_claim_signing_hash` (`qanto-zk-sdk/src/lib.rs:131-143`)
hashes exactly four things: `source_chain`, `source_tx_hash`, `amount`, `recipient`.
Note it does **not** include `token_address`, `block_number`, or `log_index`. The
Solidity contract must therefore either match that hash exactly (and accept the
token-swap risk) or — better — define an EIP-712 hash that binds everything. Either
way, the test must pin which.

```js
it("a signature for one amount cannot be reused for a larger amount", async function () {
  const sigs = await signClaim({ ...claim, amount: AMOUNT }, COMMITTEE.slice(0, THRESHOLD));
  await expect(bridge.connect(relayer).release({ ...claim, amount: AMOUNT * 10n, sigs }))
    .to.be.revertedWithCustomError(bridge, "InvalidSignature");
});

it("a signature for one recipient cannot be redirected", async function () {
  const sigs = await signClaim({ ...claim, recipient: user.address }, COMMITTEE.slice(0, THRESHOLD));
  await expect(bridge.connect(relayer).release({ ...claim, recipient: attacker.address, sigs }))
    .to.be.revertedWithCustomError(bridge, "InvalidSignature");
});

it("a signature for one token cannot be swapped for another token", async function () {
  const sigs = await signClaim({ ...claim, token: tokenAddress }, COMMITTEE.slice(0, THRESHOLD));
  await expect(bridge.connect(relayer).release({ ...claim, token: otherTokenAddress, sigs }))
    .to.be.revertedWithCustomError(bridge, "InvalidSignature");
});
```

**To prove it BITE:** remove `amount` from the struct hashed in `release`. The first
test then succeeds and releases `10 * AMOUNT` against a signature for `AMOUNT`.

---

### T-06 — Chain-id guard: the BSC bridge must refuse to deploy on the wrong chain
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** deploying a BSC-targeted bridge to BSC **mainnet (56)** where it
is inappropriate, or to an unrelated chain. The contract should assert
`block.chainid == EXPECTED_CHAIN_ID` (97 for testnet, 56 for mainnet) in the
constructor and revert otherwise.

This is testable **without any network**, using Hardhat 3's chain-id override —
verified working:

```js
it("refuses to deploy on BSC mainnet when configured for testnet", async function () {
  const mainnetConn = await network.create({ override: { chainId: 56 } });
  const { ethers: e56 } = mainnetConn;
  const Bridge = await e56.getContractFactory("QantoBridge");
  await expect(Bridge.deploy(97, committee, tokenAddress))
    .to.be.revertedWithCustomError(Bridge, "WrongChainId");   // or a require string
  await mainnetConn.close();
});

it("deploys on BSC testnet (97)", async function () {
  const testnetConn = await network.create({ override: { chainId: 97 } });
  const { ethers: e97 } = testnetConn;
  const Bridge = await e97.getContractFactory("QantoBridge");
  const b = await Bridge.deploy(97, committee, tokenAddress);
  await b.waitForDeployment();
  expect(await b.CHAIN_ID()).to.equal(97n);
  await testnetConn.close();
});
```

Note the deployment must be attempted through the **overridden** connection's ethers,
not the default one — the default network's chain id is 31337.

**To prove it BITE:** delete the constructor's chain-id check. The first test then
deploys successfully and the revert expectation fails.

---

### T-07 — Bridge release/withdraw is not reentrant
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** reentrancy in the release path. `release` transfers tokens to the
recipient; a malicious/hostile token (or a recipient contract with a callback) can
re-enter `release` while the first call is mid-flight, before the claim is marked
processed, and pull out more than the claim authorizes.

Use a purpose-built hostile ERC-20 that calls back into the bridge on `transfer`:

```solidity
// contracts/test/ReentrantERC20.sol  (test-only helper)
contract ReentrantERC20 is ERC20 {
    address public bridge;
    bytes public payload;
    bool public attacking;
    constructor(address _bridge) ERC20("Reentrant", "REENT") { bridge = _bridge; }
    function attack(bytes calldata _payload) external { payload = _payload; attacking = true; }
    function _update(address from, address to, uint256 value) internal override {
        super._update(from, to, value);
        if (attacking && from == bridge) {
            attacking = false; // one shot, so the test terminates
            (bool ok,) = bridge.call(payload);
            require(ok, "reenter failed");
        }
    }
}
```

```js
it("blocks reentrant release", async function () {
  const evil = await (await ethers.getContractFactory("ReentrantERC20")).deploy(await bridge.getAddress());
  await evil.waitForDeployment();
  await evil.mint(alice.address, 1000n);
  await evil.connect(alice).approve(await bridge.getAddress(), 1000n);

  const claim = await buildSignedClaim({ user: alice.address, amount: 500n, token: await evil.getAddress() });
  const payload = evil.interface.encodeFunctionData("release", [claim]);

  await evil.connect(alice).attack(payload);
  // Either the whole tx reverts, or the reentrant call is rejected.
  // The invariant that must hold: alice never receives more than the claim amount.
  await expect(bridge.connect(relayer).release(claim)).to.be.reverted;  // tighten if the impl reverts on the inner call
  expect(await evil.balanceOf(alice.address)).to.be.lessThanOrEqual(500n);
});
```

The `nonReentrant` modifier from OpenZeppelin v5.6.1 reverts with
`ReentrancyGuardReentrantCall()` (verified: `utils/ReentrancyGuard.sol:56`).

**To prove it BITE:** remove `nonReentrant` from `release`. The inner call then
succeeds and `balanceOf(alice)` exceeds `500n`, failing the final invariant.

---

### T-08 — Escrow accounting: the bridge's token balance equals locked minus released
**Type: (i) ordinary regression test** (but assert it as an *invariant* across a
sequence, not a single point).
**Defect caught:** the contract transfers out more than it received, or fails to
transfer out at all, or double-counts a lock.

```js
it("maintains the escrow invariant across lock and release", async function () {
  await token.connect(alice).approve(await bridge.getAddress(), AMOUNT * 3n);
  await token.connect(alice).transfer(await bridge.getAddress(), AMOUNT * 3n);

  await bridge.connect(alice).lock(tokenAddress, AMOUNT, user);
  await bridge.connect(alice).lock(tokenAddress, AMOUNT, user);

  const claim = await buildSignedClaim({ user: user.address, amount: AMOUNT });
  await bridge.connect(relayer).release(claim);

  expect(await token.balanceOf(await bridge.getAddress())).to.equal(AMOUNT); // 3 - 2 locked - 1 released
  expect(await token.balanceOf(user.address)).to.equal(AMOUNT);
});
```

---

## 2. BEP-20 QANTO token (9 decimals, bridge-controlled supply)

### T-09 — Decimals are exactly 9, matching the Qanto native standard
**Type: (i) ordinary regression test.**
**Defect caught:** a token deployed with 18 decimals while the Qanto chain uses 9
(`Docs/bridge-wqnto.md:11-17`, `WQNTO.sol:13-15`). This is a silent 10^9
accounting error that shows up as "the bridge UI shows 1 billion QANTO".

```js
it("has 9 decimals matching the QANTO layer-0 standard", async function () {
  expect(await qanto.decimals()).to.equal(9);
  expect(await qanto.name()).to.equal("Qanto");
  expect(await qanto.symbol()).to.equal("QANTO");
});
```

### T-10 — Supply is controlled by the bridge alone
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** a publicly callable `mint`, an owner mint with no cap, or a
missing bridge-role check. Any of these lets someone inflate supply and break the
1:1 lock/mint invariant.

```js
it("rejects mint from a non-bridge account", async function () {
  await expect(qanto.connect(alice).mint(alice.address, 1n))
    .to.be.revertedWithCustomError(qanto, "Unauthorized");   // match the actual error name
});

it("rejects burn from a non-bridge account", async function () {
  await expect(qanto.connect(alice).burn(alice.address, 1n))
    .to.be.revertedWithCustomError(qanto, "Unauthorized");
});

it("lets the bridge mint and lets the holder's tokens be burned by the bridge", async function () {
  await qanto.connect(bridge).mint(user.address, AMOUNT);
  expect(await qanto.balanceOf(user.address)).to.equal(AMOUNT);
  expect(await qanto.totalSupply()).to.equal(AMOUNT);
});
```

**To prove it BITE:** change `onlyBridge` to `public` on `mint`.

### T-11 — Bridge-controlled supply keeps total locked == total minted
**Type: (i) ordinary regression test** with an invariant assertion.
**Defect caught:** a release path that mints without burning the locked token on the
other side (or vice versa), breaking the conservation invariant that
`Docs/bridge-wqnto.md:61` requires.

```js
it("total minted never exceeds total locked", async function () {
  await token.connect(alice).approve(await bridge.getAddress(), AMOUNT);
  await token.connect(alice).transfer(await bridge.getAddress(), AMOUNT);
  await bridge.connect(alice).lock(tokenAddress, AMOUNT, user);
  const claim = await buildSignedClaim({ user: user.address, amount: AMOUNT });
  await bridge.connect(relayer).release(claim);
  expect(await qanto.totalSupply()).to.equal(AMOUNT);
});
```

---

## 3. AMM: factory, pair, router

The reference numbers below come from a Uniswap-V2-style implementation executed
during this reconnaissance (0.3% fee, `amountInWithFee = amountIn * 997`,
`MINIMUM_LIQUIDITY = 1000` locked forever). Use them as **sanity anchors**, not as
golden constants — your implementation's rounding may differ by 1-2 units.

### T-12 — `createPair` is deterministic and idempotent
**Type: (i) ordinary regression test.**
**Defect caught:** `getPair` returning a different address for `(A,B)` and `(B,A)`,
which breaks the frontend, which calls `getPair(WQNTO, QUSD)` in a fixed order
(`Frontend/qanto-dapp/src/pages/DEX.tsx:158-166`).

```js
it("returns the same pair for either token order", async function () {
  const pair = await factory.createPair(tokenA, tokenB);
  expect(await factory.getPair(tokenA, tokenB)).to.equal(pair);
  expect(await factory.getPair(tokenB, tokenA)).to.equal(pair);
});

it("rejects a duplicate pair and identical tokens", async function () {
  await factory.createPair(tokenA, tokenB);
  await expect(factory.createPair(tokenA, tokenB)).to.be.revertedWithCustomError(factory, "PairExists");
  await expect(factory.createPair(tokenA, tokenA)).to.be.revertedWithCustomError(factory, "IdenticalAddresses");
});

it("sorts token0 below token1", async function () {
  const pair = await factory.createPair(tokenB, tokenA);   // deliberately reversed
  const p = await ethers.getContractAt("QantoSwapPair", await factory.getPair(tokenB, tokenA));
  expect(await p.token0()).to.equal(tokenA < tokenB ? tokenA : tokenB);
});
```

**Why the token ordering matters:** the router computes reserves by looking up
`token0`/`token1`, and the frontend assumes `getPair` is order-insensitive.

### T-13 — First-depositor donation / LP share inflation
**Type: (ii) ADVERSARIAL — must BITE.** This is the highest-value AMM test.
**Defect caught:** a pair that lets the first depositor set the price arbitrarily and
then captures a later, larger depositor's funds. Classic Uniswap-V2 mitigations:
lock `MINIMUM_LIQUIDITY` permanently, and use `sqrt(amount0*amount1) - MINIMUM_LIQUIDITY`
for the first mint (which this codebase's sibling contract must adopt).

The attack, expressed as an executable test:

```js
it("does not let a first depositor capture a later depositor's funds", async function () {
  // Attacker seeds a tiny, price-skewing position.
  await tokenA.connect(attacker).approve(pair, 1001n);
  await tokenB.connect(attacker).approve(pair, 1001n);
  await tokenA.connect(attacker).transfer(pair, 1001n);
  await tokenB.connect(attacker).transfer(pair, 1001n);
  await pair.connect(attacker).mint(attacker.address);
  const attackerLp0 = await lp.balanceOf(attacker.address);

  // Attacker skews the price by donating tokenB directly to the pair.
  await tokenB.connect(attacker).transfer(pair, 10n ** 20n);

  // Victim adds liquidity at the pre-donation ratio.
  await tokenA.connect(victim).approve(pair, 1000n);
  await tokenB.connect(victim).approve(pair, 1000n);
  await tokenA.connect(victim).transfer(pair, 1000n);
  await tokenB.connect(victim).transfer(pair, 1000n);
  await pair.connect(victim).mint(victim.address);

  // The victim must receive a non-trivial share, and the attacker must not be
  // able to extract the victim's contribution.
  const victimLp = await lp.balanceOf(victim.address);
  expect(victimLp).to.be.greaterThan(0n);
  // With a correct MINIMUM_LIQUIDITY lock, the victim's mint reverts
  // ("INSUFFICIENT_LIQUIDITY_MINTED") rather than silently donating to the attacker.
  expect(await attackerLp.balanceOf(attacker.address)).to.be.greaterThan(attackerLp0);
});
```

**To prove it BITE:** remove the `MINIMUM_LIQUIDITY` lock from the first-mint path
(and change the first-mint formula to `sqrt(amount0*amount1)` with no subtraction),
or make `mint` compute shares without guarding the `liquidity == 0` case. The
victim's mint then succeeds with a near-zero share and the attacker sweeps their
deposit — the test fails.

### T-14 — `k` invariant is preserved on every swap
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** a `swap` that lets the constant-product invariant decrease, i.e.
lets a trader extract more than they put in. This is the "AMM prints money" bug.

The Uniswap-V2 form of the check (which the implementation should adopt) is:

```
balance0Adjusted = balance0 * 1000 - amount0In * 3
balance1Adjusted = balance1 * 1000 - amount1In * 3
require(balance0Adjusted * balance1Adjusted >= reserve0 * reserve1 * 1000**2)
```

Test it three ways — invariant preserved, k grows by the fee, and a bad swap reverts:

```js
it("increases k by the fee on every swap", async function () {
  const [r0, r1] = await pair.getReserves();
  const kBefore = r0 * r1;

  const amountIn = 10n ** 10n;
  await tokenA.connect(bob).approve(pair, amountIn);
  await tokenA.connect(bob).transfer(pair, amountIn);
  const expectedOut = getAmountOut(amountIn, r0, r1); // 997/1000 formula
  await pair.connect(bob).swap(0, expectedOut, bob.address);

  const [r0b, r1b] = await pair.getReserves();
  expect(r0b * r1b).to.be.greaterThan(kBefore);   // k strictly grows: the fee stays in the pool
});

it("rejects a swap that would decrease k", async function () {
  // Ask for more out than the curve allows.
  const [r0, r1] = await pair.getReserves();
  await expect(pair.connect(bob).swap(0, (r1 * 9n) / 10n, bob.address))
    .to.be.reverted;   // expect "K" / "INSUFFICIENT_OUTPUT_AMOUNT" / "INSUFFICIENT_LIQUIDITY"
});

it("keeps k monotonically non-decreasing over a randomized sequence", async function () {
  let lastK = 0n;
  for (let i = 0; i < 20; i++) {
    // alternate directions, random-ish sizes
    const [r0, r1] = await pair.getReserves();
    const amountIn = 10n ** (9n + BigInt(i % 3));
    await tokenA.connect(bob).approve(pair, amountIn);
    await tokenA.connect(bob).transfer(pair, amountIn);
    await pair.connect(bob).swap(0, getAmountOut(amountIn, r0, r1), bob.address);
    const [a, b] = await pair.getReserves();
    const k = a * b;
    expect(k).to.be.greaterThanOrEqual(lastK);
    lastK = k;
  }
});
```

**To prove it BITE:** remove the `K` check from `swap`. The "rejects a swap that
would decrease k" test then succeeds instead of reverting.

### T-15 — Fee accounting: the fee is retained by the pool, not paid to the trader
**Type: (i) ordinary regression test with exact assertions.**
**Defect caught:** the fee being deducted from the output instead of the input, or
being silently burned. Grounded reference numbers from the executed reference pair
(with reserves `1e12 / 1e21` and `amountIn = 1e10`):

```
out               = 9871580343970612988     (trader receives exactly the 997/1000 quote)
k_before          = 1000000000000000000000000000000000
k_after           = 1000029703852589680882120000000000
k_growth          = 29703852589680882120000000000
fee_in_units      = 30000000                (amountIn * 3 / 1000)
```

```js
it("charges the fee to the input, not the output", async function () {
  const [r0, r1] = await pair.getReserves();
  const amountIn = 10n ** 10n;
  await tokenA.connect(bob).approve(pair, amountIn);
  await tokenA.connect(bob).transfer(pair, amountIn);
  const quote = getAmountOut(amountIn, r0, r1);
  await pair.connect(bob).swap(0, quote, bob.address);

  // The trader receives exactly the quoted amount; the 0.3% stays in the pool.
  expect(await tokenB.balanceOf(bob.address)).to.equal(quote);
  // And the pool's k grew by more than the quote alone would imply.
  const [r0b, r1b] = await pair.getReserves();
  expect(r0b * r1b).to.be.greaterThan(r0 * r1);
});
```

### T-16 — Router enforces `amountOutMin` (slippage) and `deadline`
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the router ignoring `amountOutMin`, which turns every swap into a
sandwich target. The frontend currently passes `amountOutMin: 0n` (`DEX.tsx:291`),
which means the *frontend* provides zero slippage protection — the contract is the
only line of defence, which makes this test critical.

```js
it("reverts when the realised output is below amountOutMin", async function () {
  await tokenA.connect(bob).approve(await router.getAddress(), 10n ** 10n);
  const deadline = BigInt((await ethers.provider.getBlock("latest")).timestamp + 3600);

  // A 1% slippage floor computed from the current quote.
  const quote = await getQuote(10n ** 10n);
  const minOut = (quote * 990n) / 1000n;

  // Move the price first, then swap: the realised output will fall below minOut.
  await movePrice();

  await expect(router.connect(bob).swapExactTokensForTokens(
    10n ** 10n, minOut, [tokenA, tokenB], bob.address, deadline
  )).to.be.revertedWithCustomError(router, "InsufficientOutputAmount");
});

it("reverts on an expired deadline", async function () {
  const deadline = BigInt((await ethers.provider.getBlock("latest")).timestamp - 1);
  await expect(router.connect(bob).swapExactTokensForTokens(
    10n ** 10n, 0n, [tokenA, tokenB], bob.address, deadline
  )).to.be.revertedWithCustomError(router, "Expired");
});
```

**To prove it BITE:** delete the `if (amountOut < amountOutMin) revert` check from
the router. The first test then succeeds and the revert expectation fails.

### T-17 — Front-running a swap: the sandwich is neutralized by `amountOutMin`
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the router being front-runnable into a sandwich. A victim swap
with a sane `amountOutMin` must revert when the price is moved against them.
Grounded reference: with reserves `1e12 / 1e21`, an honest `amountIn = 1e10` yields
`9871580343970612988`; after a `1e13` front-run the same input yields only
`82547209227101546` — a **99.16%** loss.

```js
it("a front-run that moves the price causes the victim swap to revert", async function () {
  const honestQuote = getAmountOut(10n ** 10n, 1_000_000_000_000n, 1_000_000_000_000_000_000_000n);
  const minOut = (honestQuote * 990n) / 1000n;   // 1% slippage tolerance

  // Front-run: a large buy pushes the price up.
  await tokenA.connect(attacker).approve(pair, 10n ** 13n);
  await tokenA.connect(attacker).transfer(pair, 10n ** 13n);
  const [r0, r1] = await pair.getReserves();
  await pair.connect(attacker).swap(0, getAmountOut(10n ** 13n, r0, r1), attacker.address);

  // The victim's swap now realises far less than the honest quote.
  await tokenA.connect(bob).approve(await router.getAddress(), 10n ** 10n);
  await expect(router.connect(bob).swapExactTokensForTokens(
    10n ** 10n, minOut, [tokenA, tokenB], bob.address, deadline
  )).to.be.revertedWithCustomError(router, "InsufficientOutputAmount");
});
```

**To prove it BITE:** remove the slippage check -> the victim loses ~99% and the
test fails.

### T-18 — `swapTokensForExactTokens` enforces `amountInMax`
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the exact-output path not bounding the input, letting a
front-runner extract value. Assert the symmetric protection.

```js
it("reverts when the required input exceeds amountInMax", async function () {
  const amountOut = 10n ** 9n;
  const amountInMax = getAmountIn(amountOut, r0, r1) * 99n / 100n; // 1% under the fair price
  await expect(router.connect(bob).swapTokensForExactTokens(
    amountOut, amountInMax, [tokenA, tokenB], bob.address, deadline
  )).to.be.revertedWithCustomError(router, "ExcessiveInputAmount");
});
```

### T-19 — ERC-20 approve race: the router's pull pattern cannot be front-run into over-spending
**Type: (ii) ADVERSARIAL — must BITE.**
**Defect caught:** the classic approve race — `approve(spender, X)` when the current
allowance is already non-zero lets a spender front-run the change and spend the old
allowance *plus* the new one. Two mitigations to test: the contract uses
`increaseAllowance`/`decreaseAllowance` semantics, or the router zeroes the
allowance before setting it, or the token supports `permit`.

```js
it("the router does not leave a stale non-zero allowance that can be double-spent", async function () {
  // After a swap the router should have consumed exactly what it needed.
  await tokenA.connect(bob).approve(await router.getAddress(), 10n ** 10n);
  await router.connect(bob).swapExactTokensForTokens(10n ** 10n, 0n, [tokenA, tokenB], bob.address, deadline);
  expect(await tokenA.allowance(bob.address, await router.getAddress())).to.equal(0n);
});

it("re-approving from a non-zero allowance does not grant the sum of both", async function () {
  // If the router uses approve(), it must zero first.
  await tokenA.connect(bob).approve(await router.getAddress(), 10n ** 10n);
  // ... contract-level: assert the router's allowance helper zeroes before setting.
});
```

Note OpenZeppelin v5.6.1's `ERC20` does **not** itself expose `increaseAllowance` /
`decreaseAllowance` (verified: only `SafeERC20.safeIncreaseAllowance` /
`safeDecreaseAllowance` exist, in `token/ERC20/utils/SafeERC20.sol:72,86`). If the
BSC token needs the classic mitigation, it must add `increaseAllowance`/`decreaseAllowance`
explicitly or use `ERC20Permit`.

### T-20 — `removeLiquidity` burns LP and returns the pro-rata reserves
**Type: (i) ordinary regression test.**
**Defect caught:** LP tokens not burned on removal (inflation of LP supply), or the
wrong amounts returned, which lets a user drain the pool without paying.

```js
it("burns LP tokens and returns pro-rata reserves on removeLiquidity", async function () {
  const lpBefore = await lp.balanceOf(alice.address);
  const [r0, r1] = await pair.getReserves();
  const total = await lp.totalSupply();

  await lp.connect(alice).approve(await router.getAddress(), lpBefore);
  const [a0, a1] = await router.connect(alice).removeLiquidity(
    tokenA, tokenB, lpBefore, 0n, 0n, alice.address, deadline
  );

  expect(await lp.balanceOf(alice.address)).to.equal(0n);
  expect(a0).to.be.closeTo((r0 * lpBefore) / total, 2n);
  expect(a1).to.be.closeTo((r1 * lpBefore) / total, 2n);
});
```

### T-21 — `addLiquidity` / `removeLiquidity` respect `amountAMin` / `amountBMin`
**Type: (i) ordinary regression test.**
**Defect caught:** slippage bounds ignored on the liquidity legs, which is how a
liquidity provider gets sandwiched out of their position.

```js
it("reverts when addLiquidity realises less than amountAMin", async function () {
  await expect(router.connect(alice).addLiquidity(
    tokenA, tokenB, 1000n, 1000n, 999999n, 999999n, alice.address, deadline
  )).to.be.revertedWithCustomError(router, "InsufficientLiquidity");
});
```

---

## 4. Network configuration and the BSC-fork test mode

### 4.1 The `bscTestnet` / `bsc` HTTP networks

```js
// SmartContracts/hardhat.config.js
networks: {
  bscTestnet: {
    type: "http",
    url: configVariable("BSC_TESTNET_RPC_URL", "https://bsc-testnet-dataseed.bnbchain.org"),
    chainId: 97,
    accounts: []            // no funded key required for read-only/fork use
  },
  bsc: {
    type: "http",
    url: configVariable("BSC_RPC_URL", "https://bsc-dataseed.bnbchain.org"),
    chainId: 56,
    accounts: []
  },
  ...
}
```

Two notes on Hardhat 3 specifics, both verified:

* `configVariable(name, format)` — the **second argument is a format string that must
  contain the literal `{variable}`** (`internal/core/config.js:9-15`), *not* a default
  value. `configVariable("X", "https://foo")` throws
  `CONFIGURATION_VARIABLE_FORMAT_MUST_INCLUDE_VARIABLE`. To supply a default URL,
  either use a plain string (`url: "https://bsc-dataseed.bnbchain.org"`, which passes
  `sensitiveUrlSchema` — verified at `hardhat-zod-utils/dist/src/index.js:146-149`),
  or use `configVariable("BSC_RPC_URL", "{variable}")` and require the env var.
  For a *public, key-free* endpoint, a plain string is the simpler and correct choice.
* An `http` network with `accounts: []` and no funded key is fine for reading chain
  state; it is **not** able to send transactions.

### 4.2 The BSC-fork mode — the $0 requirement, and the important caveat

**Empirical result: the two public RPCs named in the task cannot serve a Hardhat
fork.** I tested this directly.

`https://bsc-dataseed.bnbchain.org` and `https://bsc-testnet-dataseed.bnbchain.org`
answer `eth_chainId` correctly (`0x38` and `0x61`) but they are **not archive
nodes**. A fork at any historical block fails:

```
eth_getBalance @ 0x83be920  ->  {"code":-32000,"message":"missing trie node"}
```

and Hardhat surfaces it as:

```
UnknownError: The response reported error `-32000`: `missing trie node`.
  Request: {"method":"eth_getBalance","params":["0xbcd4...","0x83be920"]}
```

Forcing a fork against the dataseeds fails at genesis setup (it needs
`eth_getTransactionCount` / `eth_getCode` for the default accounts at the fork block),
even with **no** `blockNumber` pinned — the node cannot serve state for accounts at
the head block either, because EDR asks for the *pre-state* of accounts it is about
to overwrite.

**RPCs that were verified to work as forks, at $0:**

| RPC | Chain | Pinned `blockNumber` | Unpinned | Result |
|---|---|---|---|---|
| `https://bsc-mainnet.public.blastapi.io` | 56 | 50000000 | 138145893 | **both work** (4s pinned / fast unpinned) |
| `https://bsc-mainnet.nodereal.io/v1/64a9df0874fb4a93b9d0a3849de012d3` | 56 | 50000000 | timed out at 40s | pinned works |
| `https://bsc-testnet.publicnode.com` | 97 | 40000000 | 147277837 | **both work** |
| `https://bsc-rpc.publicnode.com` | 56 | 403 (archive requests need a token) | 138146627 | unpinned only |
| `https://bsc-dataseed.bnbchain.org` | 56 | `missing trie node` | `missing trie node` | **fails** |
| `https://bsc-testnet-dataseed.bnbchain.org` | 97 | `missing trie node` | — | **fails** |

So the fork network config should look like this — **pinned block numbers for
determinism**, and an archive-capable URL:

```js
bscFork: {
  type: "edr-simulated",
  chainId: 56,
  chainType: "l1",
  forking: {
    url: "https://bsc-mainnet.public.blastapi.io",
    blockNumber: 50000000          // pinned => reproducible state across runs
  }
},
bscTestnetFork: {
  type: "edr-simulated",
  chainId: 97,
  chainType: "l1",
  forking: {
    url: "https://bsc-testnet.publicnode.com",
    blockNumber: 40000000
  }
}
```

Verified end to end: a fork at BSC mainnet block 50000000 reports
`CHAINID: 56`, `BLOCK: 50000000`, and a contract deployed on it sees
`block.chainid == 56`; `getCode` for WBNB
(`0xbb4CdB9CBd36B01bD1cBaEBF2De08d9173bc095c`) returns 3124 bytes of real code, so
live BSC state is genuinely present.

**How to keep it $0 and funded-account-free:**

1. `type: "edr-simulated"` — Hardhat's local EVM, not a live node. Deployments happen
   locally; nothing is broadcast to BSC. **No BNB is spent, no private key is needed.**
2. `forking.url` is only ever *read* to fetch state. The forked RPC never sees a
   transaction.
3. `accounts` is left at the default 20 Hardhat accounts, which are pre-funded
   *locally* by EDR with 10,000 ETH each. Their BNB balance is irrelevant because
   gas is not paid on the live chain.
4. Run the fork suite **out of the default `test/` discovery path** so `npx hardhat test`
   stays hermetic and fast. Hardhat 3's mocha task accepts explicit file paths and
   runs files outside `test/` — verified with `test-fork/external.test.js`. Use a
   separate directory, e.g. `test-fork/`, and a separate npm script:
   ```json
   "test": "hardhat test",
   "test:fork": "hardhat test test-fork/*.test.js --network bscFork"
   ```
5. `hardhat test` picks up **all** `.js`/`.ts` files under `paths.tests.mocha`
   recursively (`hardhat-mocha/dist/src/task-action.js:24`), so a fork file placed in
   `test/` would make the default suite depend on the network. Keep them separate.
6. **Raise the timeout.** The default is 40 000 ms (verified at
   `hardhat-mocha/dist/src/hookHandlers/config.js:80`). The NodeReal unpinned fork
   actually exceeded it. Use `this.timeout(120000)` in fork suites, and prefer
   *pinned* block numbers, which completed in ~4 s.

**What the fork mode is actually good for.** It is valuable for *state-dependent*
assertions: that a deployment lands on a chain with real WBNB/USDT code, that the
bridge's chain-id guard agrees with the live chain, that a real token contract on BSC
behaves as the bridge assumes. It is **not** the right place for the adversarial
suite — those tests should run on the default local EVM where they are deterministic
and fast.

---

## 5. Flaky / environment-dependent tests and their deterministic alternatives

| # | Test | Why it is flaky | Deterministic alternative |
|---|---|---|---|
| F-1 | Any test that forks from a public RPC | Depends on a third-party endpoint being up, not rate-limiting, and serving the requested block. NodeReal unpinned exceeded the 40 s mocha timeout. publicnode mainnet returns 403 for pinned (archive) requests. drpc rate-limits with HTTP 429. | Keep fork tests in `test-fork/`, run them on demand via `npm run test:fork`, pin `blockNumber`, set `this.timeout(120000)`, and **do not** include them in the default `npx hardhat test` gate. |
| F-2 | `expect(await ethers.provider.getBalance(addr)).to.be.greaterThan(0n)` on a public RPC | Depends on a live account's balance at the current block. | Use the fork's local accounts (locally funded by EDR), or assert against a *specific* block number. |
| F-3 | A test that asserts "BSC mainnet has X" | Mainnet state changes; the assertion rots. | Assert against a pinned fork block, or assert only on invariants (chain id, code size > 0) that cannot change. |
| F-4 | `time.latest()`-based deadline assertions | Wall-clock dependent; can flake if the test straddles a second boundary. | Use `networkHelpers.time.increase(...)` to move the chain clock deterministically — the existing suite already does this (`contracts.test.js:67`). Note the existing suite's `nextClaimTime` test reads `block.timestamp` from the mined receipt, which is deterministic. |
| F-5 | A test that assumes `chainId === 31337` | Breaks the moment a fork network is used. | Assert `chainId` explicitly per network, or use `network.create({ override: { chainId: 56 } })` for chain-id-guard tests (T-06), which is fully local and instant. |
| F-6 | Comparing floating-point ratios of token balances | `0.1 + 0.2 !== 0.3`; BigInt division truncates. | Use BigInt arithmetic with an explicit tolerance: `expect(a).to.be.closeTo(expected, 2n)`, and assert `k` with `greaterThan`/`greaterThanOrEqual` rather than equality. |
| F-7 | Asserting an exact `amountOut` | Any change in rounding direction changes it by 1-2 units and the test breaks for no reason. | Assert the *relationship* (`out` within `[quote-2, quote]`) and assert `k` growth separately, which is rounding-independent. |
| F-8 | A test that assumes a specific `block.timestamp` on a fork | The fork's timestamps come from live BSC and advance between runs if unpinned. | Pin `blockNumber`; never assert on absolute timestamps; use relative comparisons. |
| F-9 | `revertedWithCustomError` when the contract uses `require` strings | Error-name mismatch causes a confusing failure. | Pick one style and use it consistently. The existing suite mixes `revertedWithCustomError` (QUSD/QantoFaucet) with `to.be.revert(ethers)` (`contracts.test.js:271-273`). Prefer custom errors for new code — OpenZeppelin v5 exposes `ECDSAInvalidSignature()`, `ECDSAInvalidSignatureS(bytes32)`, `ReentrancyGuardReentrantCall()`, `OwnableUnauthorizedAccount(address)`, `AccessControlUnauthorizedAccount(address,bytes32)`, `EnforcedPause()`, `SafeERC20FailedOperation(address)` — all verified present in the installed v5.6.1. |
| F-10 | A test that counts events in a receipt | A contract that emits helper events changes the count. | Filter by event topic before counting: `receipt.logs.filter(l => l.topics[0] === ethers.id("Swap(address,uint256,uint256,uint256,uint256,address)"))`. |
| F-11 | Parallel mocha execution | `hardhat-mocha` supports `parallel: true`; tests that share a fixture then race. | Keep the suite serial (the current config is serial) or use `networkHelpers.loadFixture` for isolation. |

---

## 6. Prioritized implementation order

**Phase 1 — conformance first (blocks everything else).**
Write T-01 and T-02 before writing any bridge logic. They are the two tests that
catch a class of defect no Solidity-only review would find, because the bug lives
in the *agreement between two codebases*.

**Phase 2 — bridge core.** T-08, T-10, T-11 (happy paths and accounting), then
T-03, T-04, T-05, T-07 (adversarial).

**Phase 3 — AMM.** T-12 and T-13 (factory + LP inflation) before T-14/T-15/T-16.
A pair with a broken first-mint formula makes every later AMM test meaningless.

**Phase 4 — router.** T-16 through T-21.

**Phase 5 — config + fork.** T-06 (chain-id guards, local and instant), then the
fork network config from §4.2, then a *small* fork suite that only asserts
state-independent facts.

### Adversarial "must BITE" checklist

Every test marked *(ii)* must be demonstrated failing against a mutated contract,
then restored. Suggested mutations, one per test:

| Test | Mutation to prove the bite |
|---|---|
| T-01 | index the `amount` parameter, or rename the event |
| T-02 | remove `require(amount <= type(uint128).max)` from `lock` |
| T-03 | remove the `processed[claimId]` write |
| T-04 | replace the distinct-set threshold check with `sigs.length >= threshold` |
| T-05 | drop `amount` (or `recipient`, or `token`) from the hashed struct |
| T-06 | delete the constructor's chain-id check |
| T-07 | remove `nonReentrant` from `release` |
| T-10 | change `onlyBridge` to `public` on `mint` |
| T-13 | remove the `MINIMUM_LIQUIDITY` lock and the `liquidity > 0` guard |
| T-14 | remove the `K` check from `swap` |
| T-16 | remove the `amountOutMin` check from the router |
| T-17 | remove the `amountOutMin` check from the router |
| T-18 | remove the `amountInMax` check from the router |
| T-19 | make the router `approve()` without zeroing first |

Note that T-16, T-17 and T-18 all bite on the same mutation. That is expected and
correct — they are three *different exploits* (slippage on exact-in, sandwich on
exact-in, slippage on exact-out) of the same missing check, and each should be
proven separately so a future refactor that restores one path does not silently
reopen the others.

---

## 7. Known gaps this plan does not close

* **Status check against the in-flight implementation.** A `QantoBridge.sol` draft
  now exists in the main checkout (written by a parallel agent, not by this task).
  A read-only inspection confirms it already implements the three structural
  safeguards this plan calls for: `MAX_BRIDGE_AMOUNT = type(uint128).max`
  (T-02), a `RELEASE_TYPEHASH` over
  `(token, recipient, amount, sourceChainId, sourceTxHash, nonce)` in a
  `keccak256(abi.encode(...))` struct hash bound to a domain separator that
  includes `address(this)` and `block.chainid` (T-05/T-06), and a `nonce` in the
  signed payload (T-03). The tests below are therefore still required — they are
  what proves those guards are load-bearing — but the *design* risk is lower than
  assumed at first reading. Note the digest uses `nonce`, not `logIndex`; T-05's
  "different log index => different digest" assertion must be re-pointed at the
  nonce/claim-id field actually used by the implementation.
* **The Rust relayer's hash function is not Keccak-256.** `evm_rpc.rs:59-64` uses
  `sha3::Keccak256` for the topic (correct — this matched the ethers-computed
  topic0 exactly). But the *claim* signing hash in
  `qanto-zk-sdk/src/lib.rs:131-143` goes through `QantoHasher`, which is
  `qanhash32x` (`Protocol_Core/qanto-core/src/qanto_hash.rs:38-40`) — a
  **Qanto-native hash, not Keccak-256**. A Solidity contract **cannot** reproduce
  that hash. This is the single biggest unresolved interoperability issue in the
  design: the Solidity bridge cannot verify a Rust-signed claim unless either
  (a) the committee signs a Keccak-256/EIP-712 digest that Solidity can recompute,
  or (b) `qanhash32x` is implemented on-chain (infeasible).
  **This must be resolved before any committee-signature test can be written, and
  the decision should be recorded in the contract's NatSpec.** T-04/T-05 assume
  option (a).
* **`bridge_conformance_tests.rs` is not wired into the crate.** No `mod
  bridge_conformance_tests;` appears in `src/lib.rs` — the module's `mod`
  declarations are `adapters`, `config`, `coordinator`, `error`, `ports`, `runtime`.
  The Rust-side replay/reorg/timeout tests are therefore **not running**. Adding
  the `mod` line is a one-line change that turns a large body of dormant coverage
  back on, and it should be done in the same PR.
* **`bridge_conformance_tests.rs` also does not compile as written** — it references
  `event.tx_hash`, `event.sender`, `event.recipient`, `event.source_chain` and
  `TransactionReceipt { status_ok, logs }`, none of which exist on the current
  `AssetLockedEvent` / `TransactionReceipt` types (`ports/types.rs:6-15, 43-50`).
  Wiring the module in will surface these errors; they need fixing in the same PR.
* **No finality / confirmation depth** is modelled in the Solidity design. A claim
  for a source-chain block that later reorgs out is still redeemable. The Rust
  relayer has `removed: true` handling (`evm_rpc.rs:209-211`) but that is
  relayer-side only. A claim should carry a source block number and the contract
  should apply a confirmation delay or a finality proof.
* **`Docs/bridge-wqnto.md` states the bridge is fail-closed and must not accept
  deposits** until the audit gates close (lines 5-7, 63-66). These tests do not
  change that status; shipping a tested-but-unlaunched bridge is still a launch
  gate, not a green test suite.
