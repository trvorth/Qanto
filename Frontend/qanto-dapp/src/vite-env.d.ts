/// <reference types="vite/client" />

/**
 * Typed Vite environment variables for the Qanto dapp.
 *
 * Every contract address is opt-in per chain. When a variable is missing the
 * deployment registry falls back to the zero address and the UI disables the
 * corresponding action with an honest "not deployed" message.
 */
interface ImportMetaEnv {
  /** Chain id the wallet switches to on connect (97 = BSC Testnet by default). */
  readonly VITE_DEFAULT_CHAIN_ID?: string;
  /** DEX slippage tolerance in basis points (50 = 0.5%). */
  readonly VITE_SLIPPAGE_TOLERANCE_BPS?: string;

  /** Optional RPC endpoint overrides (comma separated). */
  readonly VITE_QANTO_RPC_URL?: string;
  readonly VITE_BSC_TESTNET_RPC_URL?: string;
  readonly VITE_BSC_MAINNET_RPC_URL?: string;

  /** QANTO Testnet (chain 1234) contract addresses. */
  readonly VITE_QANTO_WQNTO_ADDRESS?: string;
  readonly VITE_QANTO_QUSD_ADDRESS?: string;
  readonly VITE_QANTO_FACTORY_ADDRESS?: string;
  readonly VITE_QANTO_ROUTER_ADDRESS?: string;
  readonly VITE_QANTO_AIRDROP_ADDRESS?: string;
  readonly VITE_QANTO_STAKING_ADDRESS?: string;
  readonly VITE_QANTO_BRIDGE_ADDRESS?: string;
  readonly VITE_QANTO_GOVERNANCE_ADDRESS?: string;
  readonly VITE_QANTO_TGE_ADDRESS?: string;

  /** BNB Smart Chain Testnet (chain 97) contract addresses. */
  readonly VITE_BSC_TESTNET_WQNTO_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_QUSD_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_FACTORY_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_ROUTER_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_AIRDROP_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_STAKING_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_BRIDGE_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_GOVERNANCE_ADDRESS?: string;
  readonly VITE_BSC_TESTNET_TGE_ADDRESS?: string;

  /** BNB Smart Chain Mainnet (chain 56) contract addresses. */
  readonly VITE_BSC_MAINNET_WQNTO_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_QUSD_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_FACTORY_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_ROUTER_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_AIRDROP_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_STAKING_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_BRIDGE_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_GOVERNANCE_ADDRESS?: string;
  readonly VITE_BSC_MAINNET_TGE_ADDRESS?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
