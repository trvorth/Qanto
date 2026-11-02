export function formatCountdown(seconds: number): string {
  if (seconds <= 0) return "0s";
  const mins = Math.floor(seconds / 60);
  const secs = seconds % 60;
  if (mins >= 60) {
    const hrs = Math.floor(mins / 60);
    const remMins = mins % 60;
    return `${hrs}h ${remMins.toString().padStart(2, "0")}m`;
  }
  return mins > 0 ? `${mins}m ${secs.toString().padStart(2, "0")}s` : `${secs}s`;
}

export function shortAddress(address: string, lead = 8, tail = 6): string {
  if (address.length <= lead + tail + 1) return address;
  return `${address.slice(0, lead)}…${address.slice(-tail)}`;
}

export function airdropClaimKey(address: string): string {
  return `qanto.airdrop.claimed.${address.toLowerCase()}`;
}

export function hasClaimedAirdrop(address: string): boolean {
  try {
    return window.localStorage.getItem(airdropClaimKey(address)) === "1";
  } catch {
    return false;
  }
}

export function markAirdropClaimed(address: string): void {
  try {
    window.localStorage.setItem(airdropClaimKey(address), "1");
  } catch {
    // private storage unavailable; the node remains the source of truth
  }
}

export function plural(count: number, singular: string, pluralForm?: string): string {
  return count === 1 ? singular : pluralForm ?? `${singular}s`;
}
