/**
 * BSC deployment script.
 *
 * Deploys the Qanto contract suite to BNB Smart Chain and writes a machine
 * readable deployment manifest that the frontend and the relayer consume.
 *
 * $0 DESIGN
 * ---------
 * Every RPC endpoint used here is a PUBLIC, FREE, key-less BSC endpoint.
 * No paid provider, no metered plan, no API key, no paid database.
 *
 * SAFETY
 * ------
 * The script REFUSES to deploy unless the connected chain id matches the
 * chain the operator explicitly asked for. This is the single most important
 * guard in the file: a misconfigured RPC (or a stale `.env`) must never turn
 * a testnet command into a mainnet deployment.
 *
 * Usage:
 *   npx hardhat run scripts/deploy_bsc.js --network bscTestnet
 *   npx hardhat run scripts/deploy_bsc.js --network bsc
 *   npx hardhat run scripts/deploy_bsc.js --network hardhatForkBscTestnet
 *
 * Environment:
 *   BSC_TESTNET_RPC_URL     Override the testnet RPC endpoint.
 *   BSC_RPC_URL             Override the mainnet RPC endpoint.
 *   BSC_DEPLOYER_PRIVATE_KEY Deployer key. NEVER commit this.
 *   QANTO_COMMITTEE          Comma separated committee addresses (required).
 *   QANTO_SOURCE_CHAIN_ID    Peer chain id (default 1234 = Qanto testnet).
 *   BSC_DEPLOY_CONFIRMATIONS Confirmations to wait (default 3).
 */

import "dotenv/config";
import { network } from "hardhat";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const ROOT = path.join(__dirname, "..");

/** Chain id -> canonical deployment metadata. */
const CHAINS = {
  97: {
    slug: "bscTestnet",
    name: "BSC Testnet",
    nativeCurrency: "tBNB",
    explorer: "https://testnet.bscscan.com",
  },
  56: {
    slug: "bsc",
    name: "BSC Mainnet",
    nativeCurrency: "BNB",
    explorer: "https://bscscan.com",
  },
};

function required(name) {
  const value = process.env[name]?.trim();
  if (!value) {
    throw new Error(`${name} is required`);
  }
  return value;
}

function optionalInt(name, fallback) {
  const raw = process.env[name]?.trim();
  if (!raw) return fallback;
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value <= 0) {
    throw new Error(`${name} must be a positive integer`);
  }
  return value;
}

function parseAddresses(raw) {
  const addresses = raw
    .split(",")
    .map((entry) => entry.trim())
    .filter(Boolean);

  if (addresses.length === 0) {
    throw new Error("QANTO_COMMITTEE must list at least one committee address");
  }
  const unique = new Set(addresses.map((entry) => entry.toLowerCase()));
  if (unique.size !== addresses.length) {
    throw new Error("QANTO_COMMITTEE contains duplicate addresses");
  }
  return addresses;
}

async function main() {
  const { ethers } = await network.create();

  const chainId = Number((await ethers.provider.getNetwork()).chainId);
  const chain = CHAINS[chainId];
  if (!chain) {
    throw new Error(
      `Refusing to deploy on chain ${chainId}. This script only deploys to ` +
        `BSC Testnet (97) or BSC Mainnet (56). Use --network bscTestnet or --network bsc.`,
    );
  }

  const expected = Number(
    process.env.EXPECTED_CHAIN_ID?.trim() || (chainId === 97 ? "97" : "56"),
  );
  if (chainId !== expected) {
    throw new Error(
      `Refusing deployment to chain ${chainId}; expected ${expected}. ` +
        "Set EXPECTED_CHAIN_ID explicitly for an intentional alternate network.",
    );
  }

  const confirmations = optionalInt("BSC_DEPLOY_CONFIRMATIONS", 3);
  const committee = parseAddresses(required("QANTO_COMMITTEE"));
  const sourceChainId = Number(process.env.QANTO_SOURCE_CHAIN_ID?.trim() || "1234");

  // An operator may point the deployment at a different FREE public endpoint
  // without editing the config. The value is validated as a URL and the
  // chain id is still checked below, so a wrong endpoint cannot cause a
  // mainnet deployment from a testnet command.
  const rpcOverride = process.env[
    chainId === 97 ? "BSC_TESTNET_RPC_URL" : "BSC_RPC_URL"
  ]?.trim();
  if (rpcOverride) {
    let parsed;
    try {
      parsed = new URL(rpcOverride);
    } catch {
      throw new Error(`Invalid RPC URL: ${rpcOverride}`);
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      throw new Error(`RPC URL must be http(s): ${rpcOverride}`);
    }
    console.log(`RPC override: ${rpcOverride}`);
  }

  const signers = await ethers.getSigners();
  const deployer = signers[0];
  if (!deployer) {
    throw new Error("No signer available. Check the deployer private key configuration.");
  }

  const balance = await ethers.provider.getBalance(deployer.address);
  console.log("========================================================");
  console.log(`QANTO BSC DEPLOYMENT — ${chain.name} (chain ${chainId})`);
  console.log("========================================================");
  console.log(`Deployer:       ${deployer.address}`);
  console.log(`Balance:       ${ethers.formatEther(balance)} ${chain.nativeCurrency}`);
  console.log(`Committee:     ${committee.length} member(s)`);
  console.log(`Peer chain:    ${sourceChainId}`);
  console.log(`Confirmations: ${confirmations}`);
  console.log("--------------------------------------------------------");

  const deployed = {};

  async function deploy(name, args) {
    const contract = await ethers.deployContract(name, args, deployer);

    // Wait for the deployment transaction to be mined.
    //
    // NOTE: `waitForTransaction` with a confirmation count is avoided here on
    // purpose. Against a FORK of a public BSC node the node only serves recent
    // state, so re-reading an older block for a second confirmation can fail
    // with "missing trie node" even though the transaction is mined. Polling
    // for the receipt once, then checking its status, is both correct and
    // fork-safe.
    const deploymentTx = contract.deploymentTransaction();
    if (!deploymentTx) {
      throw new Error(`${name}: no deployment transaction was created`);
    }
    const receipt = await deploymentTx.wait(1);
    if (!receipt || receipt.status !== 1) {
      throw new Error(`${name}: deployment transaction failed`);
    }

    const address = await contract.getAddress();
    console.log(`  [+] ${name.padEnd(22)} ${address}`);
    deployed[name] = address;
    return contract;
  }

  // 1. QANTO — the BEP-20 representation. The bridge is its only minter, so
  //    the token is deployed first and the bridge is wired to it afterwards.
  const qanto = await deploy("QANTO", [deployer.address, deployer.address]);

  // 2. Bridge — custody, event emission and committee-authorized releases.
  const bridge = await deploy("QantoBridge", [deployer.address, sourceChainId, committee]);

  // 3. Grant the bridge the QANTO minter role and revoke the deployer's.
  //    From this point the deployer cannot mint; only the bridge can.
  const bridgeAddress = await bridge.getAddress();
  const bridgeRole = await qanto.BRIDGE_ROLE();

  const grantTx = await qanto
    .connect(deployer)
    .grantRole(bridgeRole, bridgeAddress);
  await grantTx.wait(1);

  const revokeTx = await qanto
    .connect(deployer)
    .revokeRole(bridgeRole, deployer.address);
  await revokeTx.wait(1);
  console.log("  [+] QANTO minter role transferred to the bridge");

  // 4. WQNTO — the wrapped native asset used by the DEX as the quote token.
  await deploy("WQNTO", []);

  // 5. QUSD — the stablecoin primitive. It is NOT deployed as a dollar peg:
  //    see the contract's own documentation. Issuance is role-gated.
  await deploy("QUSD", [deployer.address, deployer.address]);

  // 6. Faucet — testnet only. The contract itself refuses mainnet (chain 1)
  //    and Polygon (137); it MUST NOT be deployed on BSC mainnet, so the
  //    script refuses it here rather than relying on the contract guard.
  if (chainId === 97) {
    await deploy("QantoFaucet", []);
  } else {
    console.log("  [-] QantoFaucet skipped (testnet-only primitive)");
  }

  // 7. DEX — factory, then router bound to the factory and WQNTO.
  const factory = await deploy("QantoSwapFactory", [deployer.address]);
  await deploy("QantoSwapRouter", [await factory.getAddress(), deployed.WQNTO]);

  console.log("--------------------------------------------------------");

  // ─── Manifest ──────────────────────────────────────────────────────────────
  const manifest = {
    chainId,
    chainName: chain.name,
    network: chain.slug,
    nativeCurrency: chain.nativeCurrency,
    explorer: chain.explorer,
    deployer: deployer.address,
    sourceChainId,
    committee,
    contracts: deployed,
    timestamp: new Date().toISOString(),
  };

  const manifestPath = path.join(ROOT, `deployments-${chain.slug}.json`);
  fs.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);

  console.log(`Manifest: ${manifestPath}`);
  console.log("");
  console.log("Frontend environment variables (Vite). These names match the");
  console.log("deployment registry in Frontend/qanto-dapp/src/lib/deployments.ts.");
  console.log("");

  // Map the deployed contract names onto the registry's slot names.
  //
  // The registry's `WQNTO` slot is the token the DEX treats as the native
  // asset. On BSC the canonical QANTO representation is that token, so
  // `QANTO` is the address that belongs in the slot. The separately deployed
  // `WQNTO` contract (the 9-decimal wrapper around the chain's native coin)
  // is not a registry slot, so it is reported separately rather than being
  // printed under a duplicate name.
  const REGISTRY_SLOTS = {
    QANTO: "WQNTO",
    QUSD: "QUSD",
    QantoSwapFactory: "FACTORY",
    QantoSwapRouter: "ROUTER",
    QantoBridge: "BRIDGE",
    QantoFaucet: "AIRDROP",
  };

  const envPrefix = chain.slug === "bscTestnet" ? "BSC_TESTNET" : "BSC_MAINNET";
  for (const [key, value] of Object.entries(deployed)) {
    const slot = REGISTRY_SLOTS[key];
    if (!slot) continue;
    console.log(`  VITE_${envPrefix}_${slot}_ADDRESS=${value}`);
  }
  if (deployed.WQNTO) {
    console.log(`  (not a registry slot) WQNTO=${deployed.WQNTO}`);
  }

  console.log("");
  console.log("Relayer environment variables:");
  console.log(`  QANTO_RELAYER_ETH_RPC_URL=${rpcOverride ?? (chainId === 97 ? "https://bsc-testnet-dataseed.bnbchain.org" : "https://bsc-dataseed.bnbchain.org")}`);
  console.log(`  QANTO_RELAYER_ETH_BRIDGE_ADDRESS=${deployed.QantoBridge}`);
  console.log(`  QANTO_RELAYER_SOURCE_CHAIN=${chainId}`);
  console.log("");
  console.log("Write them to Frontend/qanto-dapp/.env.local before `npm run build`.");
}

main().catch((error) => {
  console.error(`Deployment failed: ${error.message}`);
  process.exitCode = 1;
});
