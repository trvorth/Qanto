/* eslint-disable react-refresh/only-export-components */
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import {
  createPublicClient,
  createWalletClient,
  custom,
  encodeFunctionData,
  http,
  type Address,
  type Hash,
  type Hex,
  type PublicClient,
} from 'viem';
import {
  ChainId,
  getChain,
  getDefaultChainId,
  getDeployment,
  getSupportedDeployments,
  isChainSupported,
  QANTO_TESTNET_CHAIN,
  type ChainDeployment,
} from './deployments';

/** Backwards compatible alias — the QANTO testnet chain definition. */
export const qantoChain = QANTO_TESTNET_CHAIN;

const queryClient = new QueryClient();

interface EthereumProvider {
  request(args: { method: string; params?: unknown[] | object }): Promise<unknown>;
  on(event: string, listener: (...args: unknown[]) => void): void;
  removeListener(event: string, listener: (...args: unknown[]) => void): void;
}

declare global {
  interface Window {
    ethereum?: EthereumProvider;
  }
}

interface WalletContextValue {
  address?: Address;
  isConnected: boolean;
  isConnecting: boolean;
  isSwitchingChain: boolean;
  chainId: ChainId;
  chain?: ChainDeployment;
  chainError: Error | null;
  connect: () => Promise<Address>;
  disconnect: () => void;
  getProvider: () => EthereumProvider;
  getWalletClient: () => Promise<ReturnType<typeof createWalletClient>>;
  switchChain: (chainId: ChainId) => Promise<void>;
}

interface Web3ProviderProps {
  children: ReactNode;
}

interface MutationCallbacks {
  mutation?: {
    onError?: (error: Error) => void;
  };
}

interface SendTransactionRequest {
  to: Address;
  value?: bigint;
  data?: Hex;
}

interface WriteContractRequest {
  abi: readonly unknown[];
  address: Address;
  functionName: string;
  args?: readonly unknown[];
  value?: bigint;
}

interface ReadContractRequest {
  abi: readonly unknown[];
  address: Address;
  functionName: string;
  args?: readonly unknown[];
  /** Optional chain override — defaults to the currently active chain. */
  chainId?: number;
}

interface BalanceHookOptions {
  address?: Address;
  query?: {
    enabled?: boolean;
  };
  /** Optional chain override — defaults to the currently active chain. */
  chainId?: number;
}

interface ConnectButtonProps {
  label?: string;
  showBalance?: boolean;
  chainStatus?: 'icon' | 'name' | 'none';
}

const WalletContext = createContext<WalletContextValue | null>(null);

/** Module-level active chain, readable outside of React (e.g. read helpers). */
let activeChainId: ChainId = getDefaultChainId();

/** Cache of read-only clients, one per supported chain. */
const publicClientCache = new Map<number, PublicClient>();

function normalizeError(error: unknown): Error {
  if (error instanceof Error) {
    return error;
  }
  return new Error(typeof error === 'string' ? error : 'Unknown wallet error');
}

function formatAddress(address?: string): string {
  if (!address) {
    return 'Connect Wallet';
  }
  return `${address.slice(0, 6)}...${address.slice(-4)}`;
}

function getInjectedProvider(): EthereumProvider {
  if (typeof window === 'undefined' || !window.ethereum) {
    throw new Error('No injected EVM wallet found in this browser.');
  }
  return window.ethereum;
}

function isUserRejected(error: unknown): boolean {
  const candidate = error as { code?: number; message?: string } | undefined;
  return (
    candidate?.code === 4001 ||
    /user rejected|rejected the request/i.test(candidate?.message ?? '')
  );
}

function toHexChainId(chainId: number): string {
  return `0x${chainId.toString(16)}`;
}

/**
 * Ensures the wallet is connected to `targetChainId`.
 *
 * - `wallet_switchEthereumChain` for a known chain.
 * - `wallet_addEthereumChain` (then switch) when the wallet reports the chain
 *   as unknown (error code 4902).
 * - A user rejection (4001) is surfaced as a clear error instead of an
 *   unhandled rejection.
 */
async function ensureChain(provider: EthereumProvider, targetChainId: ChainId): Promise<void> {
  const target = getDeployment(targetChainId);
  if (!target) {
    throw new Error(`Unsupported chain id ${targetChainId}.`);
  }

  const chainIdHex = toHexChainId(targetChainId);

  try {
    await provider.request({
      method: 'wallet_switchEthereumChain',
      params: [{ chainId: chainIdHex }],
    });
  } catch (error) {
    const switchError = error as { code?: number; message?: string };

    if (switchError.code === 4902) {
      try {
        await provider.request({
          method: 'wallet_addEthereumChain',
          params: [
            {
              chainId: chainIdHex,
              chainName: target.name,
              nativeCurrency: target.nativeCurrency,
              rpcUrls: target.rpcUrls.default.http,
              blockExplorerUrls: [target.blockExplorer.url],
            },
          ],
        });
      } catch (addError) {
        if (isUserRejected(addError)) {
          throw new Error(
            `Adding ${target.name} to your wallet was rejected. Enable the network manually and try again.`,
            { cause: addError },
          );
        }
        throw normalizeError(addError);
      }

      await provider.request({
        method: 'wallet_switchEthereumChain',
        params: [{ chainId: chainIdHex }],
      });
      return;
    }

    if (isUserRejected(error)) {
      throw new Error(`Switching to ${target.name} was rejected by the user.`, { cause: error });
    }

    throw normalizeError(error);
  }
}

/** Reads the chain id currently selected inside the wallet. */
async function readProviderChainId(provider: EthereumProvider): Promise<number | undefined> {
  try {
    const raw = (await provider.request({ method: 'eth_chainId' })) as string | number;
    if (typeof raw === 'number') {
      return raw;
    }
    if (typeof raw === 'string') {
      return Number.parseInt(raw, raw.startsWith('0x') ? 16 : 10);
    }
  } catch {
    return undefined;
  }
  return undefined;
}

/**
 * Read-only client for a chain. BSC uses the public RPC endpoints (read-only),
 * QANTO testnet uses its node RPC.
 */
function getPublicClient(chainId: number): PublicClient {
  const cached = publicClientCache.get(chainId);
  if (cached) {
    return cached;
  }

  const chain = getChain(chainId);
  if (!chain) {
    throw new Error(`Unsupported chain id ${chainId}.`);
  }

  const client = createPublicClient({
    chain,
    transport: http(chain.rpcUrls.default.http[0]),
  });

  publicClientCache.set(chainId, client);
  return client;
}

export function Web3Provider({ children }: Web3ProviderProps) {
  const [address, setAddress] = useState<Address | undefined>();
  const [isConnecting, setIsConnecting] = useState(false);
  const [isSwitchingChain, setIsSwitchingChain] = useState(false);
  const [chainId, setChainId] = useState<ChainId>(getDefaultChainId());
  const [chainError, setChainError] = useState<Error | null>(null);

  const getProvider = useCallback(() => getInjectedProvider(), []);

  const applyChainId = useCallback((nextChainId: number) => {
    if (!isChainSupported(nextChainId)) {
      return;
    }
    activeChainId = nextChainId;
    setChainId(nextChainId);
  }, []);

  const getWalletClient = useCallback(async () => {
    const provider = getProvider();
    const chain = getChain(chainId);
    if (!chain) {
      throw new Error(`Unsupported chain id ${chainId}.`);
    }
    return createWalletClient({
      chain,
      transport: custom(provider),
    });
  }, [chainId, getProvider]);

  /** Reads the connected accounts without mutating state. */
  const readAccounts = useCallback(async (): Promise<Address | undefined> => {
    try {
      const provider = getProvider();
      const accounts = (await provider.request({
        method: 'eth_accounts',
      })) as string[];

      return accounts.length > 0 ? (accounts[0] as Address) : undefined;
    } catch {
      return undefined;
    }
  }, [getProvider]);

  useEffect(() => {
    void readAccounts().then((nextAddress) => {
      setAddress(nextAddress);
    });

    if (typeof window === 'undefined' || !window.ethereum) {
      return;
    }

    const provider = window.ethereum;

    const handleAccountsChanged = (accounts: unknown) => {
      const nextAccounts = Array.isArray(accounts) ? accounts : [];
      setAddress(nextAccounts[0] as Address | undefined);
    };

    const handleChainChanged = (chainIdHex: unknown) => {
      const parsed =
        typeof chainIdHex === 'string'
          ? Number.parseInt(chainIdHex, chainIdHex.startsWith('0x') ? 16 : 10)
          : typeof chainIdHex === 'number'
            ? chainIdHex
            : Number.NaN;

      if (Number.isFinite(parsed) && isChainSupported(parsed)) {
        applyChainId(parsed);
      }

      void readAccounts().then((nextAddress) => {
        setAddress(nextAddress);
      });
    };

    provider.on('accountsChanged', handleAccountsChanged);
    provider.on('chainChanged', handleChainChanged);

    void readProviderChainId(provider).then((detected) => {
      if (detected !== undefined && isChainSupported(detected)) {
        applyChainId(detected);
      }
    });

    return () => {
      provider.removeListener('accountsChanged', handleAccountsChanged);
      provider.removeListener('chainChanged', handleChainChanged);
    };
  }, [applyChainId, readAccounts]);

  const connect = useCallback(async () => {
    setIsConnecting(true);
    setChainError(null);

    try {
      const provider = getProvider();

      const accounts = (await provider.request({
        method: 'eth_requestAccounts',
      })) as string[];

      const nextAddress = accounts[0] as Address | undefined;
      if (!nextAddress) {
        throw new Error('The wallet did not return an account.');
      }

      setAddress(nextAddress);

      // Detect the wallet's current chain and move it to the configured default chain.
      const detectedChainId = await readProviderChainId(provider);
      const targetChainId = getDefaultChainId();

      if (detectedChainId !== undefined && detectedChainId !== targetChainId) {
        try {
          await ensureChain(provider, targetChainId);
          applyChainId(targetChainId);
        } catch (error) {
          const normalized = normalizeError(error);
          setChainError(normalized);
          if (detectedChainId !== undefined && isChainSupported(detectedChainId)) {
            applyChainId(detectedChainId);
          }
        }
      } else if (detectedChainId !== undefined && isChainSupported(detectedChainId)) {
        applyChainId(detectedChainId);
      }

      return nextAddress;
    } catch (error) {
      throw normalizeError(error);
    } finally {
      setIsConnecting(false);
    }
  }, [applyChainId, getProvider]);

  const disconnect = useCallback(() => {
    setAddress(undefined);
  }, []);

  const switchChain = useCallback(
    async (targetChainId: ChainId) => {
      setChainError(null);
      setIsSwitchingChain(true);

      try {
        const provider = getProvider();
        await ensureChain(provider, targetChainId);
        applyChainId(targetChainId);
      } catch (error) {
        const normalized = normalizeError(error);
        setChainError(normalized);
        throw normalized;
      } finally {
        setIsSwitchingChain(false);
      }
    },
    [applyChainId, getProvider],
  );

  const chain = useMemo(() => getDeployment(chainId), [chainId]);

  const contextValue = useMemo<WalletContextValue>(
    () => ({
      address,
      isConnected: Boolean(address),
      isConnecting,
      isSwitchingChain,
      chainId,
      chain,
      chainError,
      connect,
      disconnect,
      getProvider,
      getWalletClient,
      switchChain,
    }),
    [
      address,
      chain,
      chainError,
      chainId,
      connect,
      disconnect,
      getProvider,
      getWalletClient,
      isConnecting,
      isSwitchingChain,
      switchChain,
    ],
  );

  return (
    <WalletContext.Provider value={contextValue}>
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    </WalletContext.Provider>
  );
}

function useWalletContext(): WalletContextValue {
  const context = useContext(WalletContext);
  if (!context) {
    throw new Error('Wallet hooks must be used inside Web3Provider.');
  }
  return context;
}

export function useWalletSession() {
  const { address, isConnected, isConnecting, connect, disconnect } = useWalletContext();
  return { address, isConnected, isConnecting, connect, disconnect };
}

export function useAccount() {
  const { address, isConnected } = useWalletContext();
  return { address, isConnected };
}

export function useConnectModal() {
  const { connect, isConnecting } = useWalletContext();
  return {
    openConnectModal: connect,
    connectModalOpen: isConnecting,
  };
}

/** Currently active chain id (defaults to `VITE_DEFAULT_CHAIN_ID`, i.e. BSC Testnet). */
export function useChainId(): ChainId {
  return useWalletContext().chainId;
}

/** Deployment metadata for the currently active chain. */
export function useActiveChain(): ChainDeployment | undefined {
  return useWalletContext().chain;
}

/** Imperative chain switching helper. */
export function useSwitchChain() {
  const { chainId, chain, isSwitchingChain, chainError, switchChain } = useWalletContext();
  return {
    chainId,
    chain,
    isSwitchingChain,
    chainError,
    switchChain,
    supportedChains: getSupportedDeployments(),
  };
}

export function ConnectButton({ label }: ConnectButtonProps) {
  const { address, isConnected, isConnecting, connect, disconnect } = useWalletSession();

  const handleClick = async () => {
    if (isConnected) {
      disconnect();
      return;
    }

    try {
      await connect();
    } catch (error) {
      // Surfaced through the provider's chainError state; swallow to avoid
      // an unhandled rejection from the click handler.
      console.warn('Wallet connection failed:', normalizeError(error).message);
    }
  };

  return (
    <button
      type="button"
      onClick={() => {
        void handleClick();
      }}
      className="rounded-xl border border-cyan-500/30 bg-cyan-500/10 px-4 py-2 text-sm font-semibold text-cyan-300 transition-all hover:border-cyan-400 hover:bg-cyan-500 hover:text-white"
    >
      {isConnecting ? 'Connecting...' : isConnected ? formatAddress(address) : label ?? 'Connect Wallet'}
    </button>
  );
}

export function useSendTransaction(options?: MutationCallbacks) {
  const { address, connect, getWalletClient, getProvider, chainId } = useWalletContext();
  const [data, setData] = useState<Hash | undefined>();
  const [error, setError] = useState<Error | null>(null);
  const [isPending, setIsPending] = useState(false);
  const [isSuccess, setIsSuccess] = useState(false);

  const sendTransaction = useCallback(
    async (request: SendTransactionRequest) => {
      setIsPending(true);
      setError(null);
      setIsSuccess(false);

      try {
        const account = address ?? (await connect());
        const chain = getChain(chainId);
        if (!chain) {
          throw new Error(`Unsupported chain id ${chainId}.`);
        }

        // Never broadcast on the wrong chain — verify the wallet really is on
        // the chain the dapp is targeting before sending.
        const provider = getProvider();
        const walletChainId = await readProviderChainId(provider);
        if (walletChainId !== undefined && walletChainId !== chainId) {
          throw new Error(
            `Wallet is on chain ${walletChainId} but this action targets chain ${chainId}. Switch the network and try again.`,
          );
        }

        const walletClient = await getWalletClient();
        const hash = await walletClient.sendTransaction({
          account,
          chain,
          to: request.to,
          value: request.value ?? 0n,
          data: request.data,
        });

        setData(hash);
        setIsSuccess(true);
        return hash;
      } catch (nextError) {
        const normalized = normalizeError(nextError);
        setError(normalized);
        options?.mutation?.onError?.(normalized);
        throw normalized;
      } finally {
        setIsPending(false);
      }
    },
    [address, chainId, connect, getProvider, getWalletClient, options],
  );

  return { sendTransaction, data, error, isPending, isSuccess, chainId };
}

export function useWriteContract(options?: MutationCallbacks) {
  const sendTransactionState = useSendTransaction(options);

  const writeContract = useCallback(
    async (request: WriteContractRequest) => {
      const data = encodeFunctionData({
        abi: request.abi,
        functionName: request.functionName,
        args: request.args,
      });

      return sendTransactionState.sendTransaction({
        to: request.address,
        data,
        value: request.value,
      });
    },
    [sendTransactionState],
  );

  return {
    writeContract,
    data: sendTransactionState.data,
    error: sendTransactionState.error,
    isPending: sendTransactionState.isPending,
    isSuccess: sendTransactionState.isSuccess,
    chainId: sendTransactionState.chainId,
  };
}

/**
 * Reads a contract on the given chain (defaults to the currently active chain).
 */
export async function readQantoContract(request: ReadContractRequest) {
  const targetChainId = request.chainId ?? activeChainId;
  const client = getPublicClient(targetChainId);

  return client.readContract({
    abi: request.abi,
    address: request.address,
    functionName: request.functionName,
    args: request.args,
  });
}

/**
 * Public (read-only) client for the given chain — defaults to the active chain.
 */
export function getQantoPublicClient(chainId?: number) {
  return getPublicClient(chainId ?? activeChainId);
}

export function useWaitForTransactionReceipt({ hash, chainId }: { hash?: Hash; chainId?: number }) {
  const [isLoading, setIsLoading] = useState(false);
  const [isSuccess, setIsSuccess] = useState(false);
  const [error, setError] = useState<Error | null>(null);
  const lastHashRef = useRef<Hash | undefined>(undefined);
  const targetChainId = chainId ?? activeChainId;

  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();

      if (cancelled) {
        return;
      }

      if (!hash) {
        setIsLoading(false);
        setIsSuccess(false);
        setError(null);
        lastHashRef.current = undefined;
        return;
      }

      if (lastHashRef.current === hash && (isLoading || isSuccess)) {
        return;
      }

      lastHashRef.current = hash;
      setIsLoading(true);
      setIsSuccess(false);
      setError(null);

      let client: PublicClient;
      try {
        client = getPublicClient(targetChainId);
      } catch (nextError) {
        setError(normalizeError(nextError));
        setIsLoading(false);
        return;
      }

      try {
        await client.waitForTransactionReceipt({ hash });
        if (!cancelled) {
          setIsSuccess(true);
        }
      } catch (nextError) {
        if (!cancelled) {
          setError(normalizeError(nextError));
        }
      } finally {
        if (!cancelled) {
          setIsLoading(false);
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [hash, isLoading, isSuccess, targetChainId]);

  return { isLoading, isSuccess, error };
}

export function useBalance({ address, query, chainId }: BalanceHookOptions) {
  const enabled = query?.enabled ?? Boolean(address);
  const [data, setData] = useState<{ value: bigint } | undefined>();
  const [error, setError] = useState<Error | null>(null);
  const targetChainId = chainId ?? activeChainId;

  const refetch = useCallback(async () => {
    if (!enabled || !address) {
      setData(undefined);
      return { data: undefined };
    }

    let client: PublicClient;
    try {
      client = getPublicClient(targetChainId);
    } catch (nextError) {
      const unsupported = normalizeError(nextError);
      setError(unsupported);
      return { data: undefined, error: unsupported };
    }

    try {
      const value = await client.getBalance({ address });
      const nextData = { value };
      setData(nextData);
      setError(null);
      return { data: nextData };
    } catch (nextError) {
      const normalized = normalizeError(nextError);
      setError(normalized);
      return { data: undefined, error: normalized };
    }
  }, [address, enabled, targetChainId]);

  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();

      if (cancelled) {
        return;
      }

      await refetch();
    })();

    return () => {
      cancelled = true;
    };
  }, [refetch]);

  return { data, error, refetch };
}
