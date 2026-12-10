import { useState } from 'react';
import { Outlet, Link, useLocation } from 'react-router-dom';
import { Toaster } from 'react-hot-toast';
import { Menu, X } from 'lucide-react';
import { ConnectButton, useChainId, useSwitchChain } from '../lib/qanto-wallet';
import { getSupportedDeployments } from '../lib/deployments';

export const Layout = () => {
  const location = useLocation();
  const [isMobileMenuOpen, setIsMobileMenuOpen] = useState(false);
  const chainId = useChainId();
  const { switchChain, isSwitchingChain, chainError } = useSwitchChain();
  const supportedChains = getSupportedDeployments();
  const navLinks = [
    { name: 'Home', path: 'https://qanto.org', isExternal: true },
    { name: 'Explorer', path: 'https://qanto.org/explorer', isExternal: true },
    { name: 'Doc', path: 'https://qanto.org/doc', isExternal: true },
    { name: 'Ecosystem', path: 'https://qanto.org/ecosystem', isExternal: true },
    { name: 'DEX', path: '/dex', isExternal: false },
    { name: 'Staking', path: '/staking', isExternal: false },
    { name: 'Bridge', path: '/bridge', isExternal: false },
    { name: 'Airdrop', path: '/airdrop', isExternal: false },
    { name: 'Codex', path: '/codex', isExternal: false },
    { name: 'SAGA AI', path: '/saga', isExternal: false }
  ];

  const activeChain = supportedChains.find((chain) => chain.id === chainId);

  const handleChainChange = (nextChainId: number) => {
    void switchChain(nextChainId as (typeof supportedChains)[number]['id']).catch((error: unknown) => {
      console.warn('Chain switch failed:', error instanceof Error ? error.message : error);
    });
  };

  return (
    <div className="min-h-screen bg-[#050505] text-white font-sans selection:bg-cyan-500/30">
      <Toaster
        position="top-right"
        toastOptions={{
          style: {
            background: '#1e293b',
            color: '#fff',
            border: '1px solid rgba(6,182,212,0.3)',
            borderRadius: '12px',
            fontFamily: 'sans-serif'
          }
        }}
      />

      {/* Global Navigation - Fixed padding and alignment */}
      <nav className="w-full border-b border-white/5 bg-black/50 backdrop-blur-md sticky top-0 z-50">
        <div className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 h-20 flex items-center justify-between">
          <a href="https://qanto.org" className="text-2xl font-bold tracking-tighter flex items-center gap-2" onClick={() => setIsMobileMenuOpen(false)}>
            <span className="w-8 h-8 rounded-full bg-gradient-to-tr from-cyan-500 to-purple-600 shadow-[0_0_15px_rgba(6,182,212,0.5)]"></span>
            QANTO
          </a>
          <div className="hidden md:flex space-x-1">
            {navLinks.map(link => (
              link.isExternal ? (
                <a
                  key={link.name}
                  href={link.path}
                  className="px-4 py-2 rounded-lg text-sm font-medium text-slate-400 hover:text-white hover:bg-white/5 transition-all"
                >
                  {link.name}
                </a>
              ) : (
                <Link
                  key={link.name}
                  to={link.path}
                  className={`px-4 py-2 rounded-lg text-sm font-medium transition-all ${
                    location.pathname === link.path
                      ? 'bg-white/10 text-cyan-400 shadow-[0_0_10px_rgba(6,182,212,0.15)]'
                      : 'text-slate-400 hover:text-white hover:bg-white/5'
                  }`}
                >
                  {link.name}
                </Link>
              )
            ))}
          </div>
          <div className="flex items-center gap-3 sm:gap-4">
            {/* Chain indicator + switch control */}
            <div className="flex items-center gap-2">
              <span
                className={`hidden sm:inline-block w-2 h-2 rounded-full ${
                  isSwitchingChain ? 'bg-amber-400 animate-pulse' : 'bg-emerald-400'
                }`}
                aria-hidden="true"
              />
              <div className="relative">
                <select
                  value={chainId}
                  onChange={(event) => handleChainChange(Number(event.target.value))}
                  disabled={isSwitchingChain}
                  aria-label="Active network"
                  className="appearance-none bg-cyan-500/10 border border-cyan-500/30 text-cyan-300 hover:border-cyan-400 transition-colors rounded-xl pl-3 pr-8 py-2 text-xs md:text-sm font-semibold font-mono cursor-pointer focus:outline-none focus:border-cyan-400 disabled:opacity-60 disabled:cursor-wait"
                >
                  {supportedChains.map(chain => (
                    <option key={chain.id} value={chain.id} className="bg-slate-950 text-slate-100">
                      {chain.name}
                    </option>
                  ))}
                </select>
                <svg
                  className="pointer-events-none absolute right-2.5 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-cyan-400"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2.5"
                  aria-hidden="true"
                >
                  <path d="m6 9 6 6 6-6" />
                </svg>
              </div>
            </div>

            <div className="hidden sm:block">
              <ConnectButton showBalance={false} chainStatus="icon" />
            </div>

            {/* Mobile Hamburger Button */}
            <button
              onClick={() => setIsMobileMenuOpen(!isMobileMenuOpen)}
              className="p-2 rounded-lg text-slate-400 hover:text-white hover:bg-white/5 focus:outline-none md:hidden transition-colors"
              aria-label="Toggle menu"
            >
              {isMobileMenuOpen ? <X className="w-6 h-6" /> : <Menu className="w-6 h-6" />}
            </button>
          </div>
        </div>

        {chainError && (
          <div className="w-full bg-amber-500/10 border-b border-amber-500/20 px-4 sm:px-6 lg:px-8 py-2 text-center text-[11px] font-mono text-amber-300">
            {chainError.message}
          </div>
        )}

        {/* Responsive Mobile Drawer Menu */}
        {isMobileMenuOpen && (
          <div className="md:hidden absolute top-20 left-0 w-full bg-black/95 backdrop-blur-xl border-b border-white/10 py-6 z-40 transition-all duration-300">
            <div className="flex flex-col items-center space-y-4 px-4">
              {navLinks.map(link => (
                link.isExternal ? (
                  <a
                    key={link.name}
                    href={link.path}
                    onClick={() => setIsMobileMenuOpen(false)}
                    className="w-full text-center py-3 rounded-xl text-base font-semibold text-slate-400 hover:text-white hover:bg-white/5 transition-all"
                  >
                    {link.name}
                  </a>
                ) : (
                  <Link
                    key={link.name}
                    to={link.path}
                    onClick={() => setIsMobileMenuOpen(false)}
                    className={`w-full text-center py-3 rounded-xl text-base font-semibold transition-all ${
                      location.pathname === link.path
                        ? 'bg-white/10 text-cyan-400 shadow-[0_0_15px_rgba(6,182,212,0.2)]'
                        : 'text-slate-400 hover:text-white hover:bg-white/5'
                    }`}
                  >
                    {link.name}
                  </Link>
                )
              ))}
              <div className="pt-4 w-full flex flex-col items-center gap-3 sm:hidden">
                <div className="text-[10px] font-mono text-slate-500">
                  Network: {activeChain?.name ?? `Chain ${chainId}`}
                </div>
                <ConnectButton showBalance={false} chainStatus="icon" />
              </div>
            </div>
          </div>
        )}
      </nav>

      {/* Global Main Content Wrapper - Fixes margin efficiency */}
      <main className="max-w-7xl mx-auto px-4 sm:px-6 lg:px-8 py-12">
        <Outlet />
      </main>
    </div>
  );
};
