import { configVariable, defineConfig } from "hardhat/config";
import hardhatEthers from "@nomicfoundation/hardhat-ethers";
import hardhatEthersChaiMatchers from "@nomicfoundation/hardhat-ethers-chai-matchers";
import hardhatMocha from "@nomicfoundation/hardhat-mocha";
import hardhatNetworkHelpers from "@nomicfoundation/hardhat-network-helpers";

/**
 * Network topology
 * ----------------
 * QANTO   chain id 1234  — the Qanto Layer-0 chain (native QNTO, 9 decimals).
 * BSC     chain id 56    — BNB Smart Chain mainnet (native BNB, 18 decimals).
 * BSC T   chain id 97    — BNB Smart Chain testnet (native tBNB, 18 decimals).
 *
 * All RPC endpoints below are PUBLIC and FREE. No paid provider, no API key,
 * no metered plan. The deployment scripts refuse to run against a chain whose
 * id does not match the one requested, so a misconfigured RPC can never cause
 * a mainnet deployment from a testnet command.
 */

/** Public, free, key-less BSC endpoints for ordinary reads. */
const BSC_PUBLIC_RPC = {
  mainnet: ["https://bsc-dataseed.bnbchain.org", "https://bsc.publicnode.com"],
  testnet: ["https://bsc-testnet-dataseed.bnbchain.org", "https://bsc-testnet.publicnode.com"],
};

/**
 * Endpoints used to FORK a chain.
 *
 * These must serve HISTORICAL state, not just the latest block. The
 * `bsc-dataseed` / `bsc-testnet-dataseed` hosts prune aggressively and answer
 * a historical `eth_getCode` with `-32000 missing trie node`, which kills a
 * fork during genesis setup. The publicnode hosts serve the history.
 */
const BSC_FORK_RPC = {
  mainnet: "https://bsc-rpc.publicnode.com",
  testnet: "https://bsc-testnet.publicnode.com",
};

export default defineConfig({
  // Keep the test environment intentionally small: verification and Ignition
  // plugins are not needed to compile or exercise this contract suite.
  plugins: [
    hardhatEthers,
    hardhatEthersChaiMatchers,
    hardhatMocha,
    hardhatNetworkHelpers,
  ],
  solidity: {
    version: "0.8.24",
    settings: {
      optimizer: {
        enabled: true,
        runs: 200,
      },
      evmVersion: "cancun",
      // The via-IR pipeline is required by the DEX router: the standard
      // legacy code generator runs out of EVM stack slots in the liquidity
      // and swap entry points, which take many parameters and return several
      // values. via-IR compiles the whole contract set in ~15s and removes
      // the stack-too-deep failure mode entirely.
      viaIR: true,
    },
  },
  networks: {
    /**
     * The Qanto Layer-0 testnet. This chain is NOT BSC: Qanto has its own
     * consensus, its own block format and its own native currency. Contracts
     * deployed here exercise the Qanto EVM compatibility layer.
     */
    qanto_testnet: {
      type: "http",
      url: configVariable("QANTO_TESTNET_RPC_URL"),
      chainId: 1234, // Canonical Qanto testnet chain ID (0x4D2)
      accounts: [configVariable("QANTO_DEPLOYER_PRIVATE_KEY")],
    },

    /**
     * BNB Smart Chain testnet. Free public RPC, faucet-funded tBNB.
     * chainId 97 — see https://docs.bnbchain.org/bnb-smart-chain/developers/network_endpoints
     *
     * The RPC URL is a plain string, not `configVariable(...)`. The public
     * endpoints need no secret, so requiring an env var would only make the
     * network unusable out of the box. `configVariable`'s second argument is
     * a FORMAT string (it must contain the literal `{variable}`), not a
     * default value.
     *
     * `BSC_TESTNET_RPC_URL` may still be set to point at a different free
     * endpoint; the deployment script reads it directly.
     */
    bscTestnet: {
      type: "http",
      url: BSC_PUBLIC_RPC.testnet[0],
      chainId: 97,
      accounts: [configVariable("BSC_DEPLOYER_PRIVATE_KEY")],
    },

    /**
     * BNB Smart Chain mainnet. Free public RPC.
     * chainId 56 — see https://docs.bnbchain.org/bnb-smart-chain/developers/network_endpoints
     */
    bsc: {
      type: "http",
      url: BSC_PUBLIC_RPC.mainnet[0],
      chainId: 56,
      accounts: [configVariable("BSC_DEPLOYER_PRIVATE_KEY")],
    },

    /**
     * Local anvil node FORKING live BSC testnet state.
     *
     * This is the $0 way to exercise the whole project against real BSC
     * state: no paid archive node, no funded account on the real network for
     * reads, and no risk of touching mainnet.
     *
     *   anvil --fork-url https://bsc-testnet-dataseed.bnbchain.org --port 8545
     *
     * NOTE on the URL in the original brief (`https://bnbchain.org`): that host
     * is the BNB Chain landing page and answers a JSON-RPC POST with an HTML
     * 301 redirect, so it cannot be used as a fork URL. The dataseed hosts
     * below are the official public JSON-RPC endpoints and require no key.
     *
     * Anvil's first default account is pre-funded on the fork, so the
     * deployment script can broadcast real transactions against live BSC
     * testnet state without spending a cent.
     */
    bscFork: {
      type: "http",
      url: "http://127.0.0.1:8545",
      chainId: 97,
      accounts: [
        "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
        "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d",
        "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a",
        "0x7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6",
        "0x47e179ec197488593b187f80a00eb0da91f1b9d0b13f8733639f19c30a34926a",
      ],
    },

    /**
     * Local node that FORKS live BSC testnet state using Hardhat's own
     * forking engine.
     *
     * This is the $0 way to exercise the whole project against real BSC
     * state: no paid archive node, no funded account on the real network for
     * reads, and no risk of touching mainnet. Start it with:
     *
     *   npx hardhat node --fork bscTestnet
     *
     * The forked chain reports the BSC testnet chain id, so contract code that
     * inspects `block.chainid` behaves exactly as it would on the real
     * testnet.
     *
     * IMPORTANT: the fork URL is `bsc-testnet.publicnode.com`, NOT the
     * `bsc-testnet-dataseed.bnbchain.org` host. The dataseed endpoints are
     * fine for ordinary reads at the latest block, but they prune historical
     * state: asking them for a contract's code at a past block returns
     * `-32000 missing trie node`, which makes the fork die during genesis
     * setup. This was verified by direct request against both hosts.
     */
    hardhatForkBscTestnet: {
      type: "edr-simulated",
      chainType: "l1",
      forking: {
        url: BSC_FORK_RPC.testnet,
        chainId: 97,
      },
    },

    /**
     * Local node that FORKS live BSC mainnet state, for read-only verification
     * of mainnet-fork behaviour (token decimals, pair addresses, router
     * bytecode presence) without spending BNB.
     */
    hardhatForkBsc: {
      type: "edr-simulated",
      chainType: "l1",
      forking: {
        url: BSC_FORK_RPC.mainnet,
        chainId: 56,
      },
    },
  },
});
