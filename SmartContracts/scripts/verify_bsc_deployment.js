/**
 * Live smoke test for the BSC deployment.
 *
 * Runs against a local anvil fork of BSC testnet (or a real BSC testnet with
 * a funded deployer) and asserts the DEPLOYED contracts behave correctly:
 *
 *   - QANTO reports 9 decimals and the bridge holds the minter role
 *   - the deployer can no longer mint
 *   - the bridge emits the canonical `AssetLocked` log the Rust relayer parses
 *   - the log has exactly three topics and a 32-byte amount
 *   - the bridge refuses an amount above the relayer's u128 bound
 *
 * Usage:
 *   npx hardhat run scripts/verify_bsc_deployment.js --network bscFork
 */

import "dotenv/config";
import { network } from "hardhat";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT = path.join(__dirname, "..");

function assert(condition, message) {
  if (!condition) {
    throw new Error(`Verification failed: ${message}`);
  }
  console.log(`  [ok] ${message}`);
}

async function main() {
  const { ethers } = await network.create();

  const manifestPath = path.join(ROOT, "deployments-bscTestnet.json");
  if (!fs.existsSync(manifestPath)) {
    throw new Error(`No deployment manifest at ${manifestPath}. Run deploy_bsc.js first.`);
  }
  const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8"));

  const chainId = Number((await ethers.provider.getNetwork()).chainId);
  assert(chainId === manifest.chainId, `connected chain id matches manifest (${chainId})`);

  const qanto = await ethers.getContractAt("QANTO", manifest.contracts.QANTO);
  const bridge = await ethers.getContractAt("QantoBridge", manifest.contracts.QantoBridge);

  // ─── Token ────────────────────────────────────────────────────────────────
  assert((await qanto.decimals()) === 9n, "QANTO uses 9 decimals like native QNTO");
  assert(
    (await qanto.name()) === "Qanto" && (await qanto.symbol()) === "QANTO",
    "QANTO metadata is correct",
  );
  assert(
    (await qanto.MAX_SUPPLY()) === 21_000_000_000n * 10n ** 9n,
    "QANTO supply cap matches the canonical 21B QNTO",
  );

  const bridgeRole = await qanto.BRIDGE_ROLE();
  assert(
    await qanto.hasRole(bridgeRole, manifest.contracts.QantoBridge),
    "the bridge holds the QANTO minter role",
  );
  assert(
    !(await qanto.hasRole(bridgeRole, manifest.deployer)),
    "the deployer no longer holds the QANTO minter role",
  );

  // ─── Bridge ───────────────────────────────────────────────────────────────
  assert(
    (await bridge.sourceChainId()) === BigInt(manifest.sourceChainId),
    `bridge is bound to peer chain ${manifest.sourceChainId}`,
  );
  // The LITERAL topic the Rust relayer filters on
  // (Protocol_Core/qanto-relayer/src/adapters/evm_rpc.rs). Recomputing it
  // from the event name would let a rename pass unnoticed.
  assert(
    (await bridge.assetLockedTopic()) ===
      "0xfc0e5343b8982ee4b13b0825e15a7dabfca91f426404884173ee48d3b06e1ab0",
    "AssetLocked topic matches the literal topic the Rust relayer filters on",
  );
  assert(
    (await bridge.MAX_BRIDGE_AMOUNT()) === (1n << 128n) - 1n,
    "bridge amount bound matches the relayer's u128 bound",
  );
  assert(
    (await bridge.committeeSize()) === BigInt(manifest.committee.length),
    "committee membership matches the manifest",
  );

  // ─── Live lock behaviour ──────────────────────────────────────────────────
  const wqnto = await ethers.getContractAt("WQNTO", manifest.contracts.WQNTO);
  const [deployer] = await ethers.getSigners();
  const amount = 1_000_000_000n; // 1 QNTO at 9 decimals

  const lockTx = await wqnto.connect(deployer).deposit({ value: amount });
  await lockTx.wait(1);

  await (await wqnto.connect(deployer).approve(manifest.contracts.QantoBridge, amount)).wait(1);

  const recipient = "0x000000000000000000000000000000000000dEaD";
  const lockEventTx = await bridge
    .connect(deployer)
    .lock(manifest.contracts.WQNTO, amount, recipient);
  const lockReceipt = await lockEventTx.wait(1);

  // Reconstruct the log exactly as the relayer's eth_getLogs would see it.
  const logs = await ethers.provider.getLogs({
    address: manifest.contracts.QantoBridge,
    topics: [await bridge.assetLockedTopic()],
    fromBlock: lockReceipt.blockNumber,
    toBlock: lockReceipt.blockNumber,
  });
  assert(logs.length === 1, "exactly one AssetLocked log was emitted");
  assert(logs[0].topics.length === 3, "the log carries exactly three topics");
  assert(
    `0x${logs[0].topics[1].slice(26)}`.toLowerCase() === recipient.toLowerCase(),
    "topics[1] carries the recipient (relayer reads this as the user)",
  );
  assert(
    `0x${logs[0].topics[2].slice(26)}`.toLowerCase() ===
      manifest.contracts.WQNTO.toLowerCase(),
    "topics[2] carries the token address",
  );
  assert(logs[0].data.length === 66, "the amount is a single 32-byte word");
  assert(
    BigInt(logs[0].data) === amount,
    "the amount in the log data equals the locked amount",
  );
  assert(
    (await bridge.totalLocked(manifest.contracts.WQNTO)) === amount,
    "the bridge accounted for the locked balance",
  );

  // ─── u128 bound enforcement on a live contract ────────────────────────────
  const tooBig = (1n << 128n);
  await (await wqnto.connect(deployer).deposit({ value: 1n })).wait(1);
  await (
    await wqnto.connect(deployer).approve(manifest.contracts.QantoBridge, 1n)
  ).wait(1);

  let rejected = false;
  try {
    await bridge
      .connect(deployer)
      .lock(manifest.contracts.WQNTO, tooBig, recipient);
  } catch (error) {
    rejected = true;
  }
  assert(rejected, "the deployed bridge rejects an amount above the u128 bound");

  console.log("");
  console.log("All live BSC deployment checks passed.");
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
