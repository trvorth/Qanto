import { useState, useEffect, useCallback } from 'react';
import { formatUnits } from 'viem';
import { request, gql } from 'graphql-request';
import { useAccount, useBalance, useChainId } from '../lib/qanto-wallet';
import { getDeployment } from '../lib/deployments';

const GRAPHQL_ENDPOINT = 'https://trvorth-qanto-testnet.hf.space/graphql';

export function useQantoBalance() {
  const { address, isConnected } = useAccount();
  const chainId = useChainId();
  const deployment = getDeployment(chainId);
  const nativeDecimals = deployment?.nativeCurrency.decimals ?? 9;
  const rpcEndpoint = deployment?.rpcUrls.default.http[0];

  const [balanceData, setBalanceData] = useState({
    confirmed: 0,
    pending: 0,
    live: 0,
    isLoading: false,
    isError: false,
  });

  // Primary injected-wallet balance query.
  const { data: walletBalance, refetch: refetchWalletBalance } = useBalance({
    address,
    query: {
      enabled: isConnected && !!address,
    },
    chainId,
  });

  const fetchFallbackBalance = useCallback(async () => {
    if (!address) return;
    setBalanceData(prev => ({ ...prev, isLoading: true }));

    // 1. Try GraphQL Fallback (QANTO node only)
    try {
      const query = gql`
        query GetBalance($address: String!) {
          balance(address: $address) {
            amount
          }
        }
      `;
      const gqlRes = await request<{ balance: { amount: number } }>(GRAPHQL_ENDPOINT, query, { address });
      const amount = gqlRes.balance?.amount || 0;
      setBalanceData({
        confirmed: amount,
        pending: 0,
        live: amount,
        isLoading: false,
        isError: false,
      });
      return;
    } catch (gqlErr) {
      console.warn('GraphQL Balance fallback failed, trying RPC:', gqlErr);
    }

    // 2. Try RPC Fallback on the active chain
    if (!rpcEndpoint) {
      setBalanceData(prev => ({ ...prev, isLoading: false, isError: true }));
      return;
    }

    try {
      const response = await fetch(rpcEndpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          jsonrpc: '2.0',
          method: 'eth_getBalance',
          params: [address, 'latest'],
          id: 1,
        }),
      });
      const data = await response.json();
      if (data.result) {
        const balanceBaseUnits = BigInt(data.result);
        const amount = Number(formatUnits(balanceBaseUnits, nativeDecimals));
        setBalanceData({
          confirmed: amount,
          pending: 0,
          live: amount,
          isLoading: false,
          isError: false,
        });
        return;
      }
    } catch (rpcErr) {
      console.error('RPC Balance fallback failed:', rpcErr);
    }

    setBalanceData(prev => ({ ...prev, isLoading: false, isError: true }));
  }, [address, nativeDecimals, rpcEndpoint]);

  // Refresh balance
  const refresh = useCallback(async () => {
    if (refetchWalletBalance) {
      const { data } = await refetchWalletBalance();
      if (data) {
        const val = Number(formatUnits(data.value, nativeDecimals));
        setBalanceData({
          confirmed: val,
          pending: 0,
          live: val,
          isLoading: false,
          isError: false,
        });
        return;
      }
    }
    await fetchFallbackBalance();
  }, [refetchWalletBalance, fetchFallbackBalance, nativeDecimals]);

  useEffect(() => {
    let cancelled = false;

    void (async () => {
      await Promise.resolve();
      if (cancelled) {
        return;
      }

      if (isConnected && address) {
        if (walletBalance) {
          const val = Number(formatUnits(walletBalance.value, nativeDecimals));
          setBalanceData({
            confirmed: val,
            pending: 0,
            live: val,
            isLoading: false,
            isError: false,
          });
        } else {
          await fetchFallbackBalance();
        }
      } else {
        setBalanceData({
          confirmed: 0,
          pending: 0,
          live: 0,
          isLoading: false,
          isError: false,
        });
      }
    })();

    return () => {
      cancelled = true;
    };
  }, [isConnected, address, walletBalance, fetchFallbackBalance, nativeDecimals]);

  return {
    ...balanceData,
    refresh,
  };
}
