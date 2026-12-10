import { useEffect, useMemo, useState } from 'react';
import { formatUnits, parseUnits, zeroAddress, type Address } from 'viem';
import { toast } from 'react-hot-toast';
import {
  readQantoContract,
  useAccount,
  useChainId,
  useConnectModal,
  useWaitForTransactionReceipt,
  useWriteContract,
} from '../lib/qanto-wallet';
import {
  describeMissingContract,
  getContracts,
  getDeployment,
  getSlippageBps,
  hasContractAddress,
} from '../lib/deployments';

const ERC20_ABI = [
  {
    type: 'function',
    name: 'balanceOf',
    stateMutability: 'view',
    inputs: [{ name: 'account', type: 'address' }],
    outputs: [{ name: '', type: 'uint256' }],
  },
  {
    type: 'function',
    name: 'allowance',
    stateMutability: 'view',
    inputs: [
      { name: 'owner', type: 'address' },
      { name: 'spender', type: 'address' },
    ],
    outputs: [{ name: '', type: 'uint256' }],
  },
  {
    type: 'function',
    name: 'approve',
    stateMutability: 'nonpayable',
    inputs: [
      { name: 'spender', type: 'address' },
      { name: 'amount', type: 'uint256' },
    ],
    outputs: [{ name: '', type: 'bool' }],
  },
] as const;

const FACTORY_ABI = [
  {
    type: 'function',
    name: 'getPair',
    stateMutability: 'view',
    inputs: [
      { name: 'tokenA', type: 'address' },
      { name: 'tokenB', type: 'address' },
    ],
    outputs: [{ name: 'pair', type: 'address' }],
  },
] as const;

const ROUTER_ABI = [
  {
    type: 'function',
    name: 'getAmountsOut',
    stateMutability: 'view',
    inputs: [
      { name: 'amountIn', type: 'uint256' },
      { name: 'path', type: 'address[]' },
    ],
    outputs: [{ name: 'amounts', type: 'uint256[]' }],
  },
  {
    type: 'function',
    name: 'swapExactTokensForTokens',
    stateMutability: 'nonpayable',
    inputs: [
      { name: 'amountIn', type: 'uint256' },
      { name: 'amountOutMin', type: 'uint256' },
      { name: 'path', type: 'address[]' },
      { name: 'to', type: 'address' },
      { name: 'deadline', type: 'uint256' },
    ],
    outputs: [{ name: 'amounts', type: 'uint256[]' }],
  },
] as const;

/** Token metadata — addresses are resolved per chain from the deployment registry. */
const TOKEN_METADATA = {
  WQNTO: {
    symbol: 'WQNTO',
    name: 'Wrapped QANTO',
    decimals: 9,
  },
  QUSD: {
    symbol: 'QUSD',
    name: 'Qanto USD',
    decimals: 18,
  },
} as const;

type TokenKey = keyof typeof TOKEN_METADATA;
type DexAction = 'approve' | 'swap' | null;

const formatTokenAmount = (value: bigint, decimals: number) =>
  Number(formatUnits(value, decimals)).toLocaleString(undefined, {
    minimumFractionDigits: 2,
    maximumFractionDigits: 6,
  });

export const DEX = () => {
  const { isConnected, address } = useAccount();
  const { openConnectModal } = useConnectModal();
  const chainId = useChainId();

  const deployment = getDeployment(chainId);
  const contracts = getContracts(chainId);
  const slippageBps = getSlippageBps();

  const [fromToken, setFromToken] = useState<TokenKey>('WQNTO');
  const [toToken, setToToken] = useState<TokenKey>('QUSD');
  const [fromAmount, setFromAmount] = useState('');
  const [pairAddress, setPairAddress] = useState<Address | null>(null);
  const [pairCheckError, setPairCheckError] = useState<string | null>(null);
  const [quotedAmountOut, setQuotedAmountOut] = useState<bigint | null>(null);
  const [quoteError, setQuoteError] = useState<string | null>(null);
  const [allowance, setAllowance] = useState<bigint>(0n);
  const [balances, setBalances] = useState<Record<TokenKey, bigint>>({
    WQNTO: 0n,
    QUSD: 0n,
  });
  const [lastAction, setLastAction] = useState<DexAction>(null);
  const [lastConfirmedHash, setLastConfirmedHash] = useState<string | null>(null);

  const routerAddress = contracts.ROUTER;
  const factoryAddress = contracts.FACTORY;
  const wqntoAddress = contracts.WQNTO;
  const qusdAddress = contracts.QUSD;

  const routerDeployed = hasContractAddress(chainId, 'ROUTER');
  const factoryDeployed = hasContractAddress(chainId, 'FACTORY');
  const tokensDeployed = hasContractAddress(chainId, 'WQNTO') && hasContractAddress(chainId, 'QUSD');

  const tokens = useMemo(
    () => ({
      WQNTO: { ...TOKEN_METADATA.WQNTO, address: wqntoAddress },
      QUSD: { ...TOKEN_METADATA.QUSD, address: qusdAddress },
    }),
    [wqntoAddress, qusdAddress],
  );

  const { writeContract, data: txHash, isPending: isWritePending, chainId: txChainId } =
    useWriteContract({
      mutation: {
        onError: (error: Error & { code?: number }) => {
          toast.dismiss();
          if (error.message?.includes('User rejected') || error.code === 4001) {
            toast.error('Transaction cancelled by user.');
          } else {
            toast.error(error.message || 'DEX transaction failed on-chain.');
          }
        },
      },
    });
  const { isLoading: isConfirming, isSuccess: isConfirmed } = useWaitForTransactionReceipt({
    hash: txHash,
    chainId: txChainId,
  });

  const fromTokenConfig = tokens[fromToken];
  const toTokenConfig = tokens[toToken];
  const isPending = isWritePending || isConfirming;

  const parsedAmount = useMemo(() => {
    const trimmed = fromAmount.trim();
    if (!trimmed) {
      return null;
    }

    try {
      const amount = parseUnits(trimmed, fromTokenConfig.decimals);
      return amount > 0n ? amount : null;
    } catch {
      return null;
    }
  }, [fromAmount, fromTokenConfig.decimals]);

  const hasPair = Boolean(pairAddress && pairAddress !== zeroAddress);
  const requiresApproval = Boolean(parsedAmount && allowance < parsedAmount);

  /** Minimum accepted output — never zero, so the swap stays sandwich-protected. */
  const amountOutMin = useMemo(() => {
    if (quotedAmountOut === null || quotedAmountOut <= 0n) {
      return null;
    }
    const slippageFactor = 10_000n - BigInt(slippageBps);
    const min = (quotedAmountOut * slippageFactor) / 10_000n;
    return min > 0n ? min : 1n;
  }, [quotedAmountOut, slippageBps]);

  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();

      if (cancelled) {
        return;
      }

      setPairAddress(null);
      setPairCheckError(null);
      setQuotedAmountOut(null);
      setQuoteError(null);
      setAllowance(0n);

      if (!routerDeployed || !factoryDeployed || !tokensDeployed) {
        setBalances({ WQNTO: 0n, QUSD: 0n });
        return;
      }

      try {
        const nextPairAddress = (await readQantoContract({
          abi: FACTORY_ABI,
          address: factoryAddress,
          functionName: 'getPair',
          args: [wqntoAddress, qusdAddress],
          chainId,
        })) as Address;
        if (cancelled) {
          return;
        }
        setPairAddress(nextPairAddress);
      } catch (error) {
        if (cancelled) {
          return;
        }
        setPairAddress(null);
        setPairCheckError((error as Error).message || 'Failed to read live pair address.');
      }

      if (!address) {
        setBalances({ WQNTO: 0n, QUSD: 0n });
        return;
      }

      try {
        const [wqntoBalance, qusdBalance, nextAllowance] = await Promise.all([
          readQantoContract({
            abi: ERC20_ABI,
            address: wqntoAddress,
            functionName: 'balanceOf',
            args: [address],
            chainId,
          }) as Promise<bigint>,
          readQantoContract({
            abi: ERC20_ABI,
            address: qusdAddress,
            functionName: 'balanceOf',
            args: [address],
            chainId,
          }) as Promise<bigint>,
          readQantoContract({
            abi: ERC20_ABI,
            address: fromTokenConfig.address,
            functionName: 'allowance',
            args: [address, routerAddress],
            chainId,
          }) as Promise<bigint>,
        ]);

        if (cancelled) {
          return;
        }

        setBalances({
          WQNTO: wqntoBalance,
          QUSD: qusdBalance,
        });
        setAllowance(nextAllowance);
      } catch (error) {
        if (!cancelled) {
          console.error('Failed to read DEX state', error);
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [
    address,
    chainId,
    factoryAddress,
    factoryDeployed,
    fromTokenConfig.address,
    routerAddress,
    routerDeployed,
    tokensDeployed,
    wqntoAddress,
    qusdAddress,
  ]);

  /** Live router quote — drives the estimated output and the slippage floor. */
  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();

      if (cancelled) {
        return;
      }

      setQuotedAmountOut(null);
      setQuoteError(null);

      if (!routerDeployed || !tokensDeployed || !parsedAmount || !hasPair) {
        return;
      }

      try {
        const amounts = (await readQantoContract({
          abi: ROUTER_ABI,
          address: routerAddress,
          functionName: 'getAmountsOut',
          args: [parsedAmount, [fromTokenConfig.address, toTokenConfig.address]],
          chainId,
        })) as readonly bigint[];

        if (cancelled) {
          return;
        }

        const output = amounts[amounts.length - 1];
        setQuotedAmountOut(output > 0n ? output : null);
        if (output <= 0n) {
          setQuoteError('Router returned a zero output for this amount.');
        }
      } catch (error) {
        if (!cancelled) {
          setQuoteError((error as Error).message || 'No route available for this pair.');
        }
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [
    chainId,
    fromTokenConfig.address,
    hasPair,
    parsedAmount,
    routerAddress,
    routerDeployed,
    toTokenConfig.address,
    tokensDeployed,
  ]);

  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();

      if (cancelled) {
        return;
      }

      if (!isConfirmed || !txHash || lastConfirmedHash === txHash) {
        return;
      }

      setLastConfirmedHash(txHash);
      toast.dismiss();

      if (lastAction === 'approve') {
        toast.success(`${fromTokenConfig.symbol} approval confirmed.`);
      } else if (lastAction === 'swap') {
        toast.success(`Router swap confirmed on ${deployment?.name ?? `chain ${chainId}`}.`);
        setFromAmount('');
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [chainId, deployment?.name, fromTokenConfig.symbol, isConfirmed, lastAction, lastConfirmedHash, txHash]);

  const switchTokens = () => {
    setFromToken(toToken);
    setToToken(fromToken);
    setFromAmount('');
    setAllowance(0n);
  };

  const handleSwap = () => {
    if (!isConnected) {
      if (openConnectModal) {
        void openConnectModal();
      } else {
        toast.error('Connect wallet to perform swap.');
      }
      return;
    }

    if (!address) {
      toast.error('Connected wallet address is unavailable.');
      return;
    }

    if (!routerDeployed || !factoryDeployed || !tokensDeployed) {
      toast.error(
        describeMissingContract(
          chainId,
          !routerDeployed ? 'ROUTER' : !factoryDeployed ? 'FACTORY' : 'WQNTO',
        ),
      );
      return;
    }

    if (!parsedAmount) {
      toast.error(`Enter a valid ${fromTokenConfig.symbol} amount.`);
      return;
    }

    if (!hasPair) {
      toast.error(
        `No live ${fromTokenConfig.symbol}/${toTokenConfig.symbol} pair is readable from the factory on ${deployment?.name ?? `chain ${chainId}`}.`,
      );
      return;
    }

    if (amountOutMin === null) {
      toast.error(
        quoteError ?? 'No router quote available — refusing to submit an unprotected swap.',
      );
      return;
    }

    if (balances[fromToken] < parsedAmount) {
      toast.error(`Insufficient ${fromTokenConfig.symbol} balance for this swap.`);
      return;
    }

    const deadline = BigInt(Math.floor(Date.now() / 1000) + 20 * 60);

    if (requiresApproval) {
      setLastAction('approve');
      toast.loading(`Approving ${fromTokenConfig.symbol} for router spending...`);
      void writeContract({
        abi: ERC20_ABI,
        address: fromTokenConfig.address,
        functionName: 'approve',
        args: [routerAddress, parsedAmount],
      });
      return;
    }

    setLastAction('swap');
    toast.loading(`Submitting router swap to ${deployment?.name ?? `chain ${chainId}`}...`);
    void writeContract({
      abi: ROUTER_ABI,
      address: routerAddress,
      functionName: 'swapExactTokensForTokens',
      args: [
        parsedAmount,
        amountOutMin,
        [fromTokenConfig.address, toTokenConfig.address],
        address,
        deadline,
      ],
    });
  };

  const notDeployedMessage = !routerDeployed
    ? describeMissingContract(chainId, 'ROUTER')
    : !factoryDeployed
      ? describeMissingContract(chainId, 'FACTORY')
      : !tokensDeployed
        ? describeMissingContract(chainId, 'WQNTO')
        : null;

  let swapButtonText = 'SWAP TOKENS';
  if (!isConnected) {
    swapButtonText = 'Connect Wallet';
  } else if (isPending) {
    swapButtonText = lastAction === 'approve' ? `Approving ${fromTokenConfig.symbol}...` : 'Submitting Swap...';
  } else if (notDeployedMessage) {
    swapButtonText = 'Not Deployed';
  } else if (!hasPair) {
    swapButtonText = 'No Live Pair';
  } else if (amountOutMin === null) {
    swapButtonText = 'No Quote';
  } else if (requiresApproval) {
    swapButtonText = `Approve ${fromTokenConfig.symbol}`;
  }

  const swapDisabled =
    isPending ||
    (isConnected && (notDeployedMessage !== null || !hasPair || amountOutMin === null));

  return (
    <div className="w-full max-w-xl mx-auto px-4 py-8 relative z-10">
      <div className="backdrop-blur-md bg-[#0a0a14]/60 border border-white/10 rounded-[28px] p-6 md:p-8 shadow-[0_0_50px_rgba(6,182,212,0.1)] relative overflow-hidden">
        {/* Decorative background radial glow */}
        <div className="absolute -top-1/2 -left-1/2 w-[200%] h-[200%] bg-[radial-gradient(circle,rgba(6,182,212,0.05)_0%,transparent_60%)] animate-spin z-0 pointer-events-none" style={{ animationDuration: '25s' }} />

        <div className="relative z-10">
          <h1 className="text-3xl font-extrabold text-white text-center mb-2 font-sans tracking-tight">
            Quantum Swap DEX
          </h1>
          <p className="text-sm text-slate-400 text-center font-sans mb-8">
            Swap live ERC-20 assets through the deployed router on {deployment?.name ?? `chain ${chainId}`}. Quotes come from the router itself and every swap enforces a minimum output.
          </p>

          {/* Swap Box */}
          <div className="space-y-4 mb-6">
            {/* Input Box 1 */}
            <div className="bg-black/40 border border-white/10 rounded-2xl p-4 flex flex-col gap-2">
              <div className="flex justify-between text-xs text-slate-500 font-mono">
                <span>Pay</span>
                <span>
                  Balance: {isConnected ? `${formatTokenAmount(balances[fromToken], fromTokenConfig.decimals)} ${fromTokenConfig.symbol}` : `0.00 ${fromTokenConfig.symbol}`}
                </span>
              </div>
              <div className="flex justify-between items-center gap-4">
                <input
                  type="number"
                  value={fromAmount}
                  onChange={(e) => setFromAmount(e.target.value)}
                  disabled={isPending || notDeployedMessage !== null}
                  className="bg-transparent text-2xl font-bold font-mono text-white outline-none border-none w-full p-0 focus:ring-0"
                  placeholder="0.0"
                />
                <select
                  value={fromToken}
                  onChange={(e) => setFromToken(e.target.value as TokenKey)}
                  disabled={isPending}
                  className="bg-white/5 border border-white/10 text-white font-bold font-mono px-3.5 py-1.5 rounded-xl text-sm"
                >
                  {Object.entries(tokens).map(([key, token]) => (
                    <option key={key} value={key} className="bg-slate-950">
                      {token.symbol}
                    </option>
                  ))}
                </select>
              </div>
            </div>

            {/* Switch Button */}
            <div className="flex justify-center -my-3 relative z-20">
              <button
                onClick={switchTokens}
                disabled={isPending}
                className="w-10 h-10 rounded-xl bg-violet-600 hover:bg-violet-500 text-white flex items-center justify-center border border-white/10 transition-transform duration-200 hover:scale-110 shadow-lg shadow-purple-900/30"
              >
                <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5">
                  <path d="M7 16V4M7 4L3 8M7 4l4 4M17 8v12M17 20l-4-4M17 20l4-4" />
                </svg>
              </button>
            </div>

            {/* Input Box 2 */}
            <div className="bg-black/40 border border-white/10 rounded-2xl p-4 flex flex-col gap-2">
              <div className="flex justify-between text-xs text-slate-500 font-mono">
                <span>Receive</span>
                <span>
                  Balance: {isConnected ? `${formatTokenAmount(balances[toToken], toTokenConfig.decimals)} ${toTokenConfig.symbol}` : `0.00 ${toTokenConfig.symbol}`}
                </span>
              </div>
              <div className="flex justify-between items-center gap-4">
                <input
                  type="text"
                  value={
                    quotedAmountOut !== null
                      ? formatTokenAmount(quotedAmountOut, toTokenConfig.decimals)
                      : '0.00'
                  }
                  disabled
                  className="bg-transparent text-lg font-bold font-mono text-slate-400 outline-none border-none w-full p-0 focus:ring-0"
                />
                <select
                  value={toToken}
                  onChange={(e) => setToToken(e.target.value as TokenKey)}
                  disabled={isPending}
                  className="bg-white/5 border border-white/10 text-white font-bold font-mono px-3.5 py-1.5 rounded-xl text-sm"
                >
                  {Object.entries(tokens).map(([key, token]) => (
                    <option key={key} value={key} className="bg-slate-950">
                      {token.symbol}
                    </option>
                  ))}
                </select>
              </div>
            </div>
          </div>

          {/* Details */}
          <div className="bg-white/[0.02] border border-white/5 rounded-xl p-4 mb-8 text-xs font-mono text-slate-400 space-y-2">
            <div className="flex justify-between">
              <span>Network:</span>
              <span className="text-cyan-400">{deployment?.name ?? `Chain ${chainId}`}</span>
            </div>
            <div className="flex justify-between">
              <span>Router:</span>
              <span className="text-cyan-400 break-all">
                {routerDeployed ? routerAddress : 'not deployed'}
              </span>
            </div>
            <div className="flex justify-between">
              <span>Factory Pair:</span>
              <span className={hasPair ? 'text-emerald-400 break-all' : 'text-rose-400'}>
                {pairAddress ?? 'unavailable'}
              </span>
            </div>
            <div className="flex justify-between">
              <span>Allowance:</span>
              <span>{formatTokenAmount(allowance, fromTokenConfig.decimals)} {fromTokenConfig.symbol}</span>
            </div>
            <div className="flex justify-between">
              <span>Estimated Output:</span>
              <span>
                {quotedAmountOut !== null
                  ? `${formatTokenAmount(quotedAmountOut, toTokenConfig.decimals)} ${toTokenConfig.symbol}`
                  : '0.00'}
              </span>
            </div>
            <div className="flex justify-between">
              <span>Min. Received ({slippageBps / 100}% slippage):</span>
              <span>
                {amountOutMin !== null
                  ? `${formatTokenAmount(amountOutMin, toTokenConfig.decimals)} ${toTokenConfig.symbol}`
                  : '—'}
              </span>
            </div>
            <div className="text-[10px] text-slate-500 leading-relaxed">
              Quotes are read from the router&apos;s <span className="text-slate-400">getAmountsOut</span>. Every swap passes a non-zero minimum output so it reverts instead of accepting a sandwiched price.
            </div>
            <div className="text-[10px] text-slate-500 leading-relaxed">
              WQNTO is the wrapped 9-decimal form of native QNTO. If your wallet only holds native QNTO, wrap it before swapping.
            </div>
            {notDeployedMessage && (
              <div className="text-[10px] text-amber-400 break-all">
                {notDeployedMessage}
              </div>
            )}
            {pairCheckError && (
              <div className="text-[10px] text-rose-400 break-all">
                Live pair lookup failed: {pairCheckError}
              </div>
            )}
            {quoteError && (
              <div className="text-[10px] text-rose-400 break-all">
                Quote unavailable: {quoteError}
              </div>
            )}
          </div>

          <div className="flex flex-col gap-4">
            <button
              onClick={handleSwap}
              disabled={swapDisabled}
              className={`w-full py-4 px-6 rounded-xl font-bold font-sans text-sm md:text-base border transition-all duration-300 ${
                !isConnected
                  ? 'bg-cyan-500 hover:bg-cyan-400 text-white shadow-[0_0_20px_rgba(6,182,212,0.4)] border-transparent hover:scale-[1.02]'
                  : isPending
                  ? 'bg-slate-800 border-transparent text-slate-500 cursor-not-allowed opacity-70'
                  : swapDisabled
                  ? 'bg-slate-800 border-transparent text-slate-500 cursor-not-allowed opacity-70'
                  : 'bg-cyan-500 hover:bg-cyan-400 text-white hover:shadow-[0_0_20px_rgba(6,182,212,0.6)] border-transparent hover:scale-[1.02]'
              }`}
            >
              {swapButtonText}
            </button>

            {isConnected && (
              <div className="flex flex-col gap-2 mt-4 text-[10px] font-mono text-slate-500 break-all text-center">
                <div>Connected User: {address}</div>
                <div>Network: {deployment?.name ?? `Chain ${chainId}`} (chain {chainId})</div>
                <div>Input Token: {fromTokenConfig.name} ({fromTokenConfig.symbol})</div>
                <div>Output Token: {toTokenConfig.name} ({toTokenConfig.symbol})</div>
                {txHash && <div className="text-cyan-400">Hash: {txHash}</div>}
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};
export default DEX;
