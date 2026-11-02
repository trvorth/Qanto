export function QantoMark({ size = 26 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" fill="none" aria-hidden="true">
      <defs>
        <linearGradient
          id="qanto-brand"
          x1="4"
          y1="4"
          x2="28"
          y2="28"
          gradientUnits="userSpaceOnUse"
        >
          <stop stopColor="#38BDF8" />
          <stop offset="0.55" stopColor="#6366F1" />
          <stop offset="1" stopColor="#8B5CF6" />
        </linearGradient>
      </defs>
      <rect x="1" y="1" width="30" height="30" rx="9" fill="#0B0F1E" />
      <rect
        x="1"
        y="1"
        width="30"
        height="30"
        rx="9"
        stroke="url(#qanto-brand)"
        strokeOpacity="0.5"
        strokeWidth="1.2"
      />
      <circle cx="16" cy="15" r="7.1" stroke="url(#qanto-brand)" strokeWidth="2.6" />
      <path
        d="M19.9 18.9 23.6 22.9"
        stroke="url(#qanto-brand)"
        strokeWidth="2.6"
        strokeLinecap="round"
      />
      <rect x="14.3" y="13.3" width="3.4" height="3.4" rx="0.9" fill="url(#qanto-brand)" />
    </svg>
  );
}

export function QantoLogo() {
  return (
    <div className="brand">
      <div className="brand-mark" aria-hidden="true">
        <QantoMark />
      </div>
      <div className="brand-copy">
        <div className="brand-name">QANTO</div>
        <div className="brand-sub">Wallet</div>
      </div>
    </div>
  );
}
