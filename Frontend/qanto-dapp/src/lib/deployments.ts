import { defineChain, getAddress, isAddress, type Address, type Chain } from 'viem';

/**
 * Central deployment registry for every chain the Qanto dapp can talk to.
 *
 * Contract addresses are NEVER hardcoded: they are read from Vite env vars and
 * fall back to the zero address when unset. A zero address means "not deployed
 * on this chain yet" — the UI must disable the action and say so instead of
 * broadcasting a transaction to a bogus destination.
 */

export const ZERO_ADDRESS: Address = '0x0000000000000000000000000000000000000000';

/** Numeric chain identifiers supported by the dapp. */
export const ChainId = {
  QANTO_TESTNET: 1234,
  BSC_TESTNET: 97,
  BSC_MAINNET: 56,
} as const;

export type ChainId = (typeof ChainId)[keyof typeof ChainId];

/** Contract slots the dapp knows how to bind to. */
export const CONTRACT_KEYS = [
  'WQNTO',
  'QUSD',
  'FACTORY',
  'ROUTER',
  'AIRDROP',
  'STAKING',
  'BRIDGE',
  'GOVERNANCE',
  'TGE',
] as const;

export type ContractKey = (typeof CONTRACT_KEYS)[number];

export type ContractAddresses = Record<ContractKey, Address>;

/** Default slippage tolerance used by the DEX router calls (0.5% = 50 bps). */
export const DEFAULT_SLIPPAGE_BPS = 50;

export interface ChainDeployment {
  /** Chain id (EIP-155). */
  id: ChainId;
  /** Human readable chain name shown in the UI. */
  name: string;
  /** Short label used by compact UI elements. */
  shortName: string;
  /** True for test networks. */
  isTestnet: boolean;
  /** Native gas currency metadata. */
  nativeCurrency: { name: string; symbol: string; decimals: number };
  /** Public RPC endpoints (read-only for BSC, node RPC for QANTO). */
  rpcUrls: { default: { http: string[] } };
  /** Block explorer metadata. */
  blockExplorer: { name: string; url: string };
  /** Deployed contract addresses (zero address = not deployed). */
  contracts: ContractAddresses;
  /** Prefix used when building the VITE_* env var names for this chain. */
  envPrefix: string;
}

/* -------------------------------------------------------------------------- */
/* Env helpers                                                               */
/* -------------------------------------------------------------------------- */

/**
 * Reads a contract address from the environment.
 * Invalid or missing values degrade to the zero address so that the UI can
 * honestly report "not deployed" instead of using a fake placeholder.
 */
export function readEnvAddress(value: string | undefined, envName: string): Address {
  const trimmed = value?.trim();
  if (!trimmed) {
    return ZERO_ADDRESS;
  }

  if (!isAddress(trimmed, { strict: false })) {
    console.warn(`[deployments] ${envName} is not a valid EVM address — ignoring it.`);
    return ZERO_ADDRESS;
  }

  return getAddress(trimmed.toLowerCase() as Address);
}

/** Reads a positive integer from the environment, falling back to `fallback`. */
export function readEnvInt(value: string | undefined, fallback: number): number {
  const parsed = Number.parseInt(value?.trim() ?? '', 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}

/** Reads a comma separated list of URLs from the environment. */
export function readEnvUrlList(value: string | undefined): string[] | undefined {
  const trimmed = value?.trim();
  if (!trimmed) {
    return undefined;
  }
  const urls = trimmed
    .split(',')
    .map((entry) => entry.trim())
    .filter(Boolean);
  return urls.length > 0 ? urls : undefined;
}

/* -------------------------------------------------------------------------- */
/* Viem chain definitions                                                    */
/* -------------------------------------------------------------------------- */

const QANTO_TESTNET_RPC = 'https://trvorth-qanto-testnet.hf.space/rpc';

export const QANTO_TESTNET_CHAIN = defineChain({
  id: ChainId.QANTO_TESTNET,
  name: 'QANTO Testnet',
  nativeCurrency: { name: 'QANTO', symbol: 'QNTO', decimals: 9 },
  rpcUrls: { default: { http: [QANTO_TESTNET_RPC] } },
  blockExplorers: { default: { name: 'Qanto Explorer', url: 'https://qanto.org/explorer' } },
  testnet: true,
});

export const BSC_TESTNET_CHAIN = defineChain({
  id: ChainId.BSC_TESTNET,
  name: 'BNB Smart Chain Testnet',
  nativeCurrency: { name: 'BNB', symbol: 'BNB', decimals: 18 },
  rpcUrls: {
    default: {
      http: [
        'https://bsc-testnet-dataseed.bnbchain.org',
        'https://bsc-testnet.publicnode.com',
      ],
    },
  },
  blockExplorers: { default: { name: 'BscScan', url: 'https://testnet.bscscan.com' } },
  testnet: true,
});

export const BSC_MAINNET_CHAIN = defineChain({
  id: ChainId.BSC_MAINNET,
  name: 'BNB Smart Chain',
  nativeCurrency: { name: 'BNB', symbol: 'BNB', decimals: 18 },
  rpcUrls: {
    default: {
      http: ['https://bsc-dataseed.bnbchain.org', 'https://bsc.publicnode.com'],
    },
  },
  blockExplorers: { default: { name: 'BscScan', url: 'https://bscscan.com' } },
});

const VIEM_CHAINS: Record<ChainId, Chain> = {
  [ChainId.QANTO_TESTNET]: QANTO_TESTNET_CHAIN,
  [ChainId.BSC_TESTNET]: BSC_TESTNET_CHAIN,
  [ChainId.BSC_MAINNET]: BSC_MAINNET_CHAIN,
};

/* -------------------------------------------------------------------------- */
/* Contract address tables                                                   */
/* -------------------------------------------------------------------------- */

const QANTO_TESTNET_CONTRACTS: ContractAddresses = {
  WQNTO: readEnvAddress(import.meta.env.VITE_QANTO_WQNTO_ADDRESS, 'VITE_QANTO_WQNTO_ADDRESS'),
  QUSD: readEnvAddress(import.meta.env.VITE_QANTO_QUSD_ADDRESS, 'VITE_QANTO_QUSD_ADDRESS'),
  FACTORY: readEnvAddress(import.meta.env.VITE_QANTO_FACTORY_ADDRESS, 'VITE_QANTO_FACTORY_ADDRESS'),
  ROUTER: readEnvAddress(import.meta.env.VITE_QANTO_ROUTER_ADDRESS, 'VITE_QANTO_ROUTER_ADDRESS'),
  AIRDROP: readEnvAddress(import.meta.env.VITE_QANTO_AIRDROP_ADDRESS, 'VITE_QANTO_AIRDROP_ADDRESS'),
  STAKING: readEnvAddress(import.meta.env.VITE_QANTO_STAKING_ADDRESS, 'VITE_QANTO_STAKING_ADDRESS'),
  BRIDGE: readEnvAddress(import.meta.env.VITE_QANTO_BRIDGE_ADDRESS, 'VITE_QANTO_BRIDGE_ADDRESS'),
  GOVERNANCE: readEnvAddress(
    import.meta.env.VITE_QANTO_GOVERNANCE_ADDRESS,
    'VITE_QANTO_GOVERNANCE_ADDRESS',
  ),
  TGE: readEnvAddress(import.meta.env.VITE_QANTO_TGE_ADDRESS, 'VITE_QANTO_TGE_ADDRESS'),
};

const BSC_TESTNET_CONTRACTS: ContractAddresses = {
  WQNTO: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_WQNTO_ADDRESS,
    'VITE_BSC_TESTNET_WQNTO_ADDRESS',
  ),
  QUSD: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_QUSD_ADDRESS,
    'VITE_BSC_TESTNET_QUSD_ADDRESS',
  ),
  FACTORY: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_FACTORY_ADDRESS,
    'VITE_BSC_TESTNET_FACTORY_ADDRESS',
  ),
  ROUTER: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_ROUTER_ADDRESS,
    'VITE_BSC_TESTNET_ROUTER_ADDRESS',
  ),
  AIRDROP: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_AIRDROP_ADDRESS,
    'VITE_BSC_TESTNET_AIRDROP_ADDRESS',
  ),
  STAKING: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_STAKING_ADDRESS,
    'VITE_BSC_TESTNET_STAKING_ADDRESS',
  ),
  BRIDGE: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_BRIDGE_ADDRESS,
    'VITE_BSC_TESTNET_BRIDGE_ADDRESS',
  ),
  GOVERNANCE: readEnvAddress(
    import.meta.env.VITE_BSC_TESTNET_GOVERNANCE_ADDRESS,
    'VITE_BSC_TESTNET_GOVERNANCE_ADDRESS',
  ),
  TGE: readEnvAddress(import.meta.env.VITE_BSC_TESTNET_TGE_ADDRESS, 'VITE_BSC_TESTNET_TGE_ADDRESS'),
};

const BSC_MAINNET_CONTRACTS: ContractAddresses = {
  WQNTO: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_WQNTO_ADDRESS,
    'VITE_BSC_MAINNET_WQNTO_ADDRESS',
  ),
  QUSD: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_QUSD_ADDRESS,
    'VITE_BSC_MAINNET_QUSD_ADDRESS',
  ),
  FACTORY: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_FACTORY_ADDRESS,
    'VITE_BSC_MAINNET_FACTORY_ADDRESS',
  ),
  ROUTER: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_ROUTER_ADDRESS,
    'VITE_BSC_MAINNET_ROUTER_ADDRESS',
  ),
  AIRDROP: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_AIRDROP_ADDRESS,
    'VITE_BSC_MAINNET_AIRDROP_ADDRESS',
  ),
  STAKING: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_STAKING_ADDRESS,
    'VITE_BSC_MAINNET_STAKING_ADDRESS',
  ),
  BRIDGE: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_BRIDGE_ADDRESS,
    'VITE_BSC_MAINNET_BRIDGE_ADDRESS',
  ),
  GOVERNANCE: readEnvAddress(
    import.meta.env.VITE_BSC_MAINNET_GOVERNANCE_ADDRESS,
    'VITE_BSC_MAINNET_GOVERNANCE_ADDRESS',
  ),
  TGE: readEnvAddress(import.meta.env.VITE_BSC_MAINNET_TGE_ADDRESS, 'VITE_BSC_MAINNET_TGE_ADDRESS'),
};

/* -------------------------------------------------------------------------- */
/* Deployments                                                               */
/* -------------------------------------------------------------------------- */

function withRpcOverride(
  chain: Chain,
  override: string | undefined,
): { default: { http: string[] } } {
  const overrides = readEnvUrlList(override);
  if (!overrides) {
    return { default: { http: [...chain.rpcUrls.default.http] } };
  }
  return { default: { http: [...overrides, ...chain.rpcUrls.default.http] } };
}

export const DEPLOYMENTS: Record<ChainId, ChainDeployment> = {
  [ChainId.QANTO_TESTNET]: {
    id: ChainId.QANTO_TESTNET,
    name: 'QANTO Testnet',
    shortName: 'QANTO',
    isTestnet: true,
    nativeCurrency: { ...QANTO_TESTNET_CHAIN.nativeCurrency },
    rpcUrls: withRpcOverride(QANTO_TESTNET_CHAIN, import.meta.env.VITE_QANTO_RPC_URL),
    blockExplorer: { name: 'Qanto Explorer', url: 'https://qanto.org/explorer' },
    contracts: QANTO_TESTNET_CONTRACTS,
    envPrefix: 'QANTO',
  },
  [ChainId.BSC_TESTNET]: {
    id: ChainId.BSC_TESTNET,
    name: 'BNB Smart Chain Testnet',
    shortName: 'BSC Testnet',
    isTestnet: true,
    nativeCurrency: { ...BSC_TESTNET_CHAIN.nativeCurrency },
    rpcUrls: withRpcOverride(BSC_TESTNET_CHAIN, import.meta.env.VITE_BSC_TESTNET_RPC_URL),
    blockExplorer: { name: 'BscScan', url: 'https://testnet.bscscan.com' },
    contracts: BSC_TESTNET_CONTRACTS,
    envPrefix: 'BSC_TESTNET',
  },
  [ChainId.BSC_MAINNET]: {
    id: ChainId.BSC_MAINNET,
    name: 'BNB Smart Chain',
    shortName: 'BSC',
    isTestnet: false,
    nativeCurrency: { ...BSC_MAINNET_CHAIN.nativeCurrency },
    rpcUrls: withRpcOverride(BSC_MAINNET_CHAIN, import.meta.env.VITE_BSC_MAINNET_RPC_URL),
    blockExplorer: { name: 'BscScan', url: 'https://bscscan.com' },
    contracts: BSC_MAINNET_CONTRACTS,
    envPrefix: 'BSC_MAINNET',
  },
};

export const SUPPORTED_CHAIN_IDS: ChainId[] = [
  ChainId.QANTO_TESTNET,
  ChainId.BSC_TESTNET,
  ChainId.BSC_MAINNET,
];

/* -------------------------------------------------------------------------- */
/* Public helpers                                                            */
/* -------------------------------------------------------------------------- */

/** True when the dapp has a registry entry for this chain id. */
export function isChainSupported(chainId: number): chainId is ChainId {
  return Object.prototype.hasOwnProperty.call(DEPLOYMENTS, chainId);
}

/** Registry entry for a chain, or `undefined` when the chain is unsupported. */
export function getDeployment(chainId: number): ChainDeployment | undefined {
  return isChainSupported(chainId) ? DEPLOYMENTS[chainId] : undefined;
}

/**
 * Contract addresses for a chain. Unsupported chains resolve to an all-zero
 * address map so callers never receive a stale/fake deployment.
 */
export function getContracts(chainId: number): ContractAddresses {
  const deployment = getDeployment(chainId);
  if (deployment) {
    return deployment.contracts;
  }

  return CONTRACT_KEYS.reduce((acc, key) => {
    acc[key] = ZERO_ADDRESS;
    return acc;
  }, {} as ContractAddresses);
}

/** True when a contract is deployed (configured and not the zero address). */
export function hasContractAddress(chainId: number, key: ContractKey): boolean {
  const address = getContracts(chainId)[key];
  return Boolean(address) && address !== ZERO_ADDRESS;
}

/** Chain id the dapp connects to by default (VITE_DEFAULT_CHAIN_ID, default 97). */
export function getDefaultChainId(): ChainId {
  const configured = readEnvInt(import.meta.env.VITE_DEFAULT_CHAIN_ID, ChainId.BSC_TESTNET);
  return isChainSupported(configured) ? configured : ChainId.BSC_TESTNET;
}

/** Viem chain object for a supported chain id. */
export function getChain(chainId: number): Chain | undefined {
  return isChainSupported(chainId) ? VIEM_CHAINS[chainId] : undefined;
}

/** All registry entries, in display order. */
export function getSupportedDeployments(): ChainDeployment[] {
  return SUPPORTED_CHAIN_IDS.map((id) => DEPLOYMENTS[id]);
}

/** Env var name that configures a contract on a given chain. */
export function getContractEnvVarName(chainId: number, key: ContractKey): string {
  const deployment = getDeployment(chainId);
  const prefix = deployment?.envPrefix ?? 'CHAIN';
  return `VITE_${prefix}_${key}_ADDRESS`;
}

/**
 * Human readable explanation used by the UI when a contract is missing on the
 * currently selected chain.
 */
export function describeMissingContract(chainId: number, key: ContractKey): string {
  const deployment = getDeployment(chainId);
  if (!deployment) {
    const supported = getSupportedDeployments()
      .map((entry) => entry.name)
      .join(', ');
    return `Unsupported network (chain ${chainId}) — switch to ${supported}.`;
  }
  return `Not deployed on ${deployment.name} — set ${getContractEnvVarName(chainId, key)} to enable.`;
}

/** Slippage tolerance in basis points (VITE_SLIPPAGE_TOLERANCE_BPS, default 50 = 0.5%). */
export function getSlippageBps(): number {
  const configured = readEnvInt(import.meta.env.VITE_SLIPPAGE_TOLERANCE_BPS, DEFAULT_SLIPPAGE_BPS);
  return Math.min(configured, 10_000);
}
