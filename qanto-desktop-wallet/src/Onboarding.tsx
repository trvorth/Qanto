import { Fragment, useEffect, useMemo, useState } from "react";
import { useDispatch, useSelector } from "react-redux";
import { invoke } from "@tauri-apps/api/core";
import {
  clearMnemonic,
  clearSessionError,
  createWallet,
  loadWalletStatus,
  purgeCorruptKeystore,
  refreshBalance,
  unlockWallet,
  unlockWalletWithPin,
  type AppDispatch,
  type RootState,
} from "./store";
import { QantoMark } from "./Logo";
import { formatCountdown, markAirdropClaimed } from "./format";

type ClaimState =
  | { kind: "idle" }
  | { kind: "busy" }
  | { kind: "claimed"; txHash: string | null }
  | { kind: "already" }
  | { kind: "error"; message: string };

type AirdropClaimResponse = {
  status: "claimed" | "already_claimed";
  tx_hash: string | null;
};

const CREATE_STEPS = ["Password", "Back up", "Verify", "Finish"];

function useNow(intervalMs = 1000) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), intervalMs);
    return () => window.clearInterval(timer);
  }, [intervalMs]);
  return now;
}

function passwordScore(password: string): 0 | 1 | 2 | 3 {
  if (!password) return 0;
  let score = 0;
  if (password.length >= 8) score += 1;
  if (password.length >= 12) score += 1;
  const classes = [/[a-zA-Z]/, /\d/, /[^a-zA-Z0-9]/].filter((re) => re.test(password)).length;
  if (classes === 3) score += 1;
  return Math.min(3, score) as 0 | 1 | 2 | 3;
}

function scoreLabel(score: 0 | 1 | 2 | 3): string {
  switch (score) {
    case 0:
      return "Enter a password";
    case 1:
      return "Weak — add length or variety";
    case 2:
      return "Fair — keep going";
    default:
      return "Strong";
  }
}

function pickVerifyIndices(wordCount: number, count: number): number[] {
  const indices = new Set<number>();
  if (wordCount <= count) {
    for (let i = 0; i < wordCount; i += 1) indices.add(i);
    return [...indices].sort((a, b) => a - b);
  }
  while (indices.size < count) {
    indices.add(Math.floor(Math.random() * wordCount));
  }
  return [...indices].sort((a, b) => a - b);
}

function Steps({ labels, current }: { labels: string[]; current: number }) {
  return (
    <div className="steps" role="list" aria-label="Onboarding steps">
      {labels.map((label, index) => (
        <Fragment key={label}>
          {index > 0 ? <div className="step-line" aria-hidden="true" /> : null}
          <div
            role="listitem"
            className={`step${index === current ? " step-active" : ""}${
              index < current ? " step-done" : ""
            }`}
          >
            <div className="step-dot">{index < current ? "✓" : index + 1}</div>
            <span>{label}</span>
          </div>
        </Fragment>
      ))}
    </div>
  );
}

function OnboardCard({
  title,
  subtitle,
  children,
  wide = false,
}: {
  title: string;
  subtitle: string;
  children: React.ReactNode;
  wide?: boolean;
}) {
  return (
    <div className="onboard">
      <div className="window-drag-strip" data-tauri-drag-region />
      <div className="auth-aurora" aria-hidden="true">
        <span className="auth-orb auth-orb-a" />
        <span className="auth-orb auth-orb-b" />
        <span className="auth-orb auth-orb-c" />
        <span className="auth-grid" />
      </div>
      <div className="auth-shell">
        <aside className="auth-visual">
          <div className="auth-brand">
            <div className="brand-mark" aria-hidden="true">
              <QantoMark />
            </div>
            <div>
              <div className="auth-brand-name">QANTO</div>
              <div className="auth-brand-sub">Post-quantum wallet</div>
            </div>
          </div>
          <h1 className="auth-headline">
            Your keys.
            <br />
            <span>Your chain.</span>
          </h1>
          <p className="auth-lede">
            Self-custody secured by ML-DSA-65 — the same signature primitive that authorizes
            every block on Qanto.
          </p>
          <ul className="auth-points">
            <li>
              <span className="auth-point-icon">PQ</span>
              <div>
                <strong>FIPS 204 signatures</strong>
                <span>ML-DSA-65 identity for accounts and validators alike.</span>
              </div>
            </li>
            <li>
              <span className="auth-point-icon">ZK</span>
              <div>
                <strong>Keys stay local</strong>
                <span>Argon2id + AES-256-GCM keystore on this device only.</span>
              </div>
            </li>
            <li>
              <span className="auth-point-icon">◈</span>
              <div>
                <strong>Resilient fleet</strong>
                <span>Automatic failover across US, EU and Asia endpoints.</span>
              </div>
            </li>
          </ul>
          <div className="auth-visual-foot">
            <span className="conn-dot conn-dot-ok" />
            Public Testnet Alpha
          </div>
        </aside>
        <main className={wide ? "auth-panel auth-panel-wide" : "auth-panel"}>
          <div className="auth-panel-inner">
            <div className="auth-panel-head">
              <div className="auth-panel-title">{title}</div>
              <div className="auth-panel-sub">{subtitle}</div>
            </div>
            {children}
          </div>
        </main>
      </div>
    </div>
  );
}

function BootView() {
  return (
    <OnboardCard title="qanto" subtitle="Checking local keystore…">
      <div className="row" style={{ justifyContent: "center", padding: "18px 0 8px" }}>
        <span className="spinner" />
        <span className="hint">Starting secure storage session</span>
      </div>
    </OnboardCard>
  );
}

function ErrorView({ message }: { message: string }) {
  const dispatch = useDispatch<AppDispatch>();
  return (
    <OnboardCard title="qanto" subtitle="Wallet status unavailable">
      <div className="alert alert-error">
        <div className="alert-title">Keystore Error</div>
        <div className="alert-body">{message}</div>
      </div>
      <div className="actions" style={{ marginTop: 16 }}>
        <span className="hint">The keystore is read through a local secure session.</span>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => void dispatch(loadWalletStatus())}
        >
          Retry
        </button>
      </div>
    </OnboardCard>
  );
}

function CorruptView({ keystorePath }: { keystorePath: string }) {
  const dispatch = useDispatch<AppDispatch>();
  const busy = useSelector((state: RootState) => state.session.busy);
  const error = useSelector((state: RootState) => state.session.error);
  const [confirming, setConfirming] = useState(false);

  const purge = () => {
    void dispatch(purgeCorruptKeystore());
  };

  return (
    <OnboardCard title="qanto" subtitle="Keystore file needs attention">
      <div className="notice notice-danger">
        <span aria-hidden="true">▲</span>
        <div>
          <div className="notice-title">The keystore could not be read</div>
          <div>
            <code style={{ fontSize: 12 }}>{keystorePath}</code> exists but is unreadable or has an
            invalid password blob. It may be from an incompatible version or partially written.
          </div>
        </div>
      </div>
      <div className="stack" style={{ marginTop: 14 }}>
        <p className="hint" style={{ margin: 0 }}>
          Moving it aside <strong>does not delete it</strong>: the file is renamed to{" "}
          <code>keystore.json.corrupt-&lt;unix&gt;</code> in the same directory first. Keep that
          backup — it is the only path back to any funds on the old address.
        </p>
        {!confirming ? (
          <button type="button" className="btn btn-danger" onClick={() => setConfirming(true)}>
            Move corrupt keystore aside…
          </button>
        ) : (
          <div className="row">
            <button
              type="button"
              className="btn btn-danger"
              disabled={busy}
              onClick={purge}
            >
              {busy ? <span className="spinner" /> : null}
              Confirm — move aside and continue
            </button>
            <button
              type="button"
              className="btn btn-ghost"
              disabled={busy}
              onClick={() => setConfirming(false)}
            >
              Cancel
            </button>
          </div>
        )}
        {error ? (
          <div className="alert alert-error">
            <div className="alert-title">Purge failed</div>
            <div className="alert-body">{error}</div>
          </div>
        ) : null}
      </div>
    </OnboardCard>
  );
}

type LinkedAccountInfo = {
  provider: string;
  account_id: string;
  email?: string | null;
  name?: string | null;
  linked_at?: number;
};

const PROVIDER_LABELS: Record<string, string> = {
  google: "Google",
  apple: "Apple",
  facebook: "Facebook",
};

function ProviderGlyph({ provider }: { provider: string }) {
  return (
    <span className={`provider-glyph provider-glyph-${provider}`} aria-hidden="true">
      {provider === "google" ? "G" : provider === "facebook" ? "f" : "A"}
    </span>
  );
}

function UnlockView({
  initialMode = "unlock",
  onExit,
}: {
  initialMode?: "unlock" | "recover";
  onExit?: () => void;
} = {}) {
  const dispatch = useDispatch<AppDispatch>();
  const { status, busy, error } = useSelector((state: RootState) => state.session);
  const [password, setPassword] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [capsLock, setCapsLock] = useState(false);
  const [pin, setPin] = useState("");
  const [credential, setCredential] = useState<"pin" | "password" | null>(null);
  const [mode, setMode] = useState<"unlock" | "recover">(initialMode);
  const [phrase, setPhrase] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [ack, setAck] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [restoreError, setRestoreError] = useState<string | null>(null);
  const [restoredAddress, setRestoredAddress] = useState<string | null>(null);
  const now = useNow();

  const lockoutRemaining = useMemo(() => {
    const secs = status?.lockout_secs_remaining ?? 0;
    return secs > 0 ? secs : 0;
  }, [status]);
  const lockoutDeadline = useMemo(
    () => (lockoutRemaining > 0 ? Date.now() + lockoutRemaining * 1000 : null),
    [lockoutRemaining],
  );
  const lockoutLeft = lockoutDeadline ? Math.max(0, Math.ceil((lockoutDeadline - now) / 1000)) : 0;
  const lockedOut = lockoutLeft > 0;

  const hasPin = status?.has_pin === true;
  const pinMode = (credential ?? (hasPin ? "pin" : "password")) === "pin" && hasPin;
  const freshInstall = status?.exists === false;

  const phraseWords = useMemo(
    () => (phrase.trim() ? phrase.trim().split(/\s+/).filter(Boolean) : []),
    [phrase],
  );
  const phraseValid = [12, 15, 18, 21, 24].includes(phraseWords.length);
  const newScore = passwordScore(newPassword);
  const restoreReady =
    phraseValid &&
    newScore >= 2 &&
    newPassword === confirmPassword &&
    ack &&
    !restoring;

  const submit = () => {
    if (lockedOut || busy || !password) return;
    void dispatch(unlockWallet({ password })).then((result) => {
      if (unlockWallet.fulfilled.match(result)) {
        setPassword("");
      } else {
        void dispatch(loadWalletStatus());
      }
    });
  };

  const submitPin = () => {
    if (lockedOut || busy || pin.length !== 6) return;
    void dispatch(unlockWalletWithPin({ pin })).then((result) => {
      if (unlockWalletWithPin.fulfilled.match(result)) {
        setPin("");
      } else {
        void dispatch(loadWalletStatus());
      }
    });
  };

  const switchCredential = (next: "pin" | "password") => {
    setCredential(next);
    setPassword("");
    setPin("");
    setCapsLock(false);
    dispatch(clearSessionError());
  };

  const submitRestore = async () => {
    setRestoreError(null);
    if (!phraseValid) {
      setRestoreError("Recovery phrases are 12, 15, 18, 21 or 24 words.");
      return;
    }
    if (newPassword !== confirmPassword) {
      setRestoreError("Passwords do not match.");
      return;
    }
    if (newScore < 2) {
      setRestoreError("Choose a stronger password: 8+ characters with letters, digits and symbols.");
      return;
    }
    if (!ack) {
      setRestoreError("Confirm that restoring replaces the wallet on this device.");
      return;
    }
    setRestoring(true);
    try {
      const address = await invoke<string>("restore_wallet", {
        mnemonic: phrase.trim().toLowerCase(),
        password: newPassword,
        overwrite: true,
      });
      setRestoredAddress(address);
      await dispatch(loadWalletStatus());
      const result = await dispatch(unlockWallet({ password: newPassword }));
      if (!unlockWallet.fulfilled.match(result)) {
        setRestoreError("Wallet restored, but unlock failed. Return and unlock with your new password.");
      }
    } catch (err) {
      setRestoreError(err instanceof Error ? err.message : String(err));
    } finally {
      setRestoring(false);
    }
  };

  return (
    <OnboardCard
      title={mode === "unlock" ? "Welcome back" : "Restore access"}
      subtitle={
        mode === "unlock"
          ? pinMode
            ? "Enter your 6-digit PIN to unlock this device"
            : "Unlock this device to sign with your ML-DSA-65 key"
          : "Recover your wallet from its 12–24 word phrase"
      }
    >
      {mode === "unlock" ? (
        <>
          {lockedOut ? (
            <div className="notice notice-danger" style={{ marginBottom: 14 }}>
              <span aria-hidden="true">⏳</span>
              <div>
                <div className="notice-title">Too many failed attempts</div>
                <div>Unlocking is disabled for {formatCountdown(lockoutLeft)}.</div>
              </div>
            </div>
          ) : status && status.failed_unlocks > 0 ? (
            <div className="notice notice-warn" style={{ marginBottom: 14 }}>
              <span aria-hidden="true">!</span>
              <div>
                <div className="notice-title">
                  Failed attempts: {Math.min(status.failed_unlocks, 3)} of 3
                </div>
                <div>Three consecutive failures trigger a one-hour lockout.</div>
              </div>
            </div>
          ) : null}

          {pinMode ? (
            <form
              className="form"
              onSubmit={(e) => {
                e.preventDefault();
                submitPin();
              }}
            >
              <div className="field">
                <label className="field-label" htmlFor="unlock-pin">
                  6-digit PIN
                </label>
                <input
                  id="unlock-pin"
                  className="input pin-input"
                  type="password"
                  inputMode="numeric"
                  pattern="[0-9]*"
                  maxLength={6}
                  value={pin}
                  onChange={(e) => {
                    if (error) dispatch(clearSessionError());
                    setPin(e.currentTarget.value.replace(/\D/g, "").slice(0, 6));
                  }}
                  placeholder="••••••"
                  autoComplete="off"
                  aria-label="6-digit PIN"
                  autoFocus
                  disabled={lockedOut || busy}
                />
              </div>
              <div className="auth-inline-row">
                <span className="hint">Wrong PINs share the same 3-attempt lockout.</span>
                <span className="auth-inline-links">
                  <button
                    type="button"
                    className="link-btn"
                    onClick={() => switchCredential("password")}
                  >
                    Use password
                  </button>
                </span>
              </div>
              <button
                type="submit"
                className="btn btn-primary btn-block btn-lg"
                disabled={lockedOut || busy || pin.length !== 6}
              >
                {busy ? <span className="spinner" /> : null}
                Unlock with PIN
              </button>
            </form>
          ) : (
            <form
              className="form"
              onSubmit={(e) => {
                e.preventDefault();
                submit();
              }}
            >
              <div className="field">
                <label className="field-label" htmlFor="unlock-password">
                  Password
                </label>
                <div className="password-wrap">
                  <input
                    id="unlock-password"
                    aria-label="Wallet password"
                    className={`input${capsLock ? " input-caps" : ""}`}
                    type={showPassword ? "text" : "password"}
                    value={password}
                    onChange={(e) => {
                      if (error) dispatch(clearSessionError());
                      setPassword(e.currentTarget.value);
                    }}
                    onKeyUp={(e) => setCapsLock(e.getModifierState("CapsLock"))}
                    onKeyDown={(e) => setCapsLock(e.getModifierState("CapsLock"))}
                    placeholder="Wallet password"
                    autoComplete="current-password"
                    autoFocus
                    disabled={lockedOut || busy}
                  />
                  <button
                    type="button"
                    className="password-eye"
                    onClick={() => setShowPassword((value) => !value)}
                    aria-label={showPassword ? "Hide password" : "Show password"}
                    tabIndex={-1}
                  >
                    {showPassword ? "Hide" : "Show"}
                  </button>
                </div>
                <div className="auth-inline-row">
                  <span className={`hint${capsLock ? " hint-warn" : ""}`}>
                    {capsLock ? "Caps Lock is on" : "\u00A0"}
                  </span>
                  <span className="auth-inline-links">
                    {hasPin ? (
                      <button
                        type="button"
                        className="link-btn"
                        onClick={() => switchCredential("pin")}
                      >
                        Use PIN
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="link-btn"
                      onClick={() => {
                        setMode("recover");
                        setRestoreError(null);
                      }}
                    >
                      Forgot password?
                    </button>
                  </span>
                </div>
              </div>
              <button
                type="submit"
                className="btn btn-primary btn-block btn-lg"
                disabled={lockedOut || busy || !password}
              >
                {busy ? <span className="spinner" /> : null}
                Unlock wallet
              </button>
            </form>
          )}

          {error ? (
            <div className="alert alert-error" style={{ marginTop: 14 }}>
              <div className="alert-title">Unlock failed</div>
              <div className="alert-body">{error}</div>
            </div>
          ) : null}

          <div className="auth-foot">
            <span>Auto-locks after 15 minutes.</span>
            {status?.network_chain_id != null ? (
              <span className="badge badge-info">chain {status.network_chain_id}</span>
            ) : null}
          </div>
        </>
      ) : (
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            void submitRestore();
          }}
        >
          <div className={`notice ${freshInstall ? "notice-info" : "notice-warn"}`}>
            <span aria-hidden="true">{freshInstall ? "i" : "!"}</span>
            <div>
              <div className="notice-title">
                {freshInstall
                  ? "Restore your existing wallet to this device"
                  : "Restoring replaces this device\u2019s wallet"}
              </div>
              <div>
                {freshInstall
                  ? "This device has no wallet yet. Enter the recovery phrase you saved when the wallet was created."
                  : "A timestamped backup of the previous keystore is kept automatically. Your funds remain at the restored address."}
              </div>
            </div>
          </div>

          <label className="field">
            <span className="field-label">Recovery phrase</span>
            <textarea
              className="input textarea"
              rows={3}
              value={phrase}
              onChange={(e) => setPhrase(e.currentTarget.value)}
              placeholder="word1 word2 … word12"
              autoFocus
              spellCheck={false}
              autoComplete="off"
              disabled={restoring}
            />
            <span className={`hint${phraseWords.length > 0 && !phraseValid ? " hint-warn" : ""}`}>
              {phraseWords.length} word{phraseWords.length === 1 ? "" : "s"} ·{" "}
              {phraseValid ? "length looks valid" : "12, 15, 18, 21 or 24 words"}
            </span>
          </label>

          <label className="field">
            <span className="field-label">New password</span>
            <input
              className="input"
              type="password"
              value={newPassword}
              onChange={(e) => setNewPassword(e.currentTarget.value)}
              placeholder="8+ characters"
              autoComplete="new-password"
              disabled={restoring}
            />
            <div className="pw-meter" aria-hidden="true">
              {[0, 1, 2].map((i) => (
                <div
                  key={i}
                  className={`pw-meter-seg${
                    i < newScore
                      ? newScore <= 1
                        ? " pw-meter-seg-on-weak"
                        : newScore === 2
                          ? " pw-meter-seg-on-mid"
                          : " pw-meter-seg-on-strong"
                      : ""
                  }`}
                />
              ))}
            </div>
            <div className="pw-meter-label">{scoreLabel(newScore)}</div>
          </label>

          <label className="field">
            <span className="field-label">Confirm new password</span>
            <input
              className="input"
              type="password"
              value={confirmPassword}
              onChange={(e) => setConfirmPassword(e.currentTarget.value)}
              placeholder="Repeat password"
              autoComplete="new-password"
              disabled={restoring}
            />
          </label>

          <label className="auth-check">
            <input
              type="checkbox"
              checked={ack}
              onChange={(e) => setAck(e.currentTarget.checked)}
              disabled={restoring}
            />
            <span>
              {freshInstall
                ? "I understand this restores access to my existing wallet."
                : "I understand this replaces the wallet stored on this device."}
            </span>
          </label>

          {restoreError ? (
            <div className="alert alert-error">
              <div className="alert-title">Restore failed</div>
              <div className="alert-body">{restoreError}</div>
            </div>
          ) : null}
          {restoredAddress ? (
            <div className="alert alert-ok">
              <div className="alert-title">Wallet restored</div>
              <div className="alert-body">{restoredAddress}</div>
            </div>
          ) : null}

          <div className="row">
            <button type="submit" className="btn btn-primary" disabled={!restoreReady}>
              {restoring ? <span className="spinner" /> : null}
              Restore wallet
            </button>
            <button
              type="button"
              className="btn btn-ghost"
              onClick={() => {
                if (onExit) {
                  onExit();
                  return;
                }
                setMode("unlock");
                setRestoreError(null);
              }}
              disabled={restoring}
            >
              {onExit ? "Back to create wallet" : "Back to unlock"}
            </button>
          </div>
        </form>
      )}
    </OnboardCard>
  );
}

function CreateFlow({
  startAtBackup,
  onRestore,
}: {
  startAtBackup: boolean;
  onRestore?: () => void;
}) {
  const dispatch = useDispatch<AppDispatch>();
  const { busy, error, mnemonic, status } = useSelector((state: RootState) => state.session);
  const currentAddress = useSelector((state: RootState) => state.wallet.currentAddress);

  const [step, setStep] = useState<number>(startAtBackup ? 1 : 0);
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [pinNext, setPinNext] = useState("");
  const [pinConfirm, setPinConfirm] = useState("");
  const [pinSetupError, setPinSetupError] = useState<string | null>(null);
  const [pinSetupBusy, setPinSetupBusy] = useState(false);
  const [pinSetupDone, setPinSetupDone] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  const [savedChecked, setSavedChecked] = useState(false);
  const [copyState, setCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const [addressCopyState, setAddressCopyState] = useState<"idle" | "copied" | "failed">("idle");
  const [socialOpen, setSocialOpen] = useState(false);
  const [verifyInputs, setVerifyInputs] = useState<Record<number, string>>({});
  const [verifyError, setVerifyError] = useState<string | null>(null);
  const [claim, setClaim] = useState<ClaimState>({ kind: "idle" });
  const [socialProvider, setSocialProvider] = useState<string | null>(null);
  const [socialClientId, setSocialClientId] = useState("");
  const [socialSecret, setSocialSecret] = useState("");
  const [socialBusy, setSocialBusy] = useState(false);
  const [socialError, setSocialError] = useState<string | null>(null);
  const [socialNotice, setSocialNotice] = useState<string | null>(null);
  const [socialLinked, setSocialLinked] = useState<LinkedAccountInfo[]>([]);

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const settings = await invoke<{ linked_accounts?: LinkedAccountInfo[] }>("get_settings");
        if (!cancelled) setSocialLinked(settings.linked_accounts ?? []);
      } catch {
        /* linking stays optional if settings cannot be read yet */
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const words = useMemo(
    () => (mnemonic ? mnemonic.trim().split(/\s+/).filter(Boolean) : []),
    [mnemonic],
  );
  const verifyIndices = useMemo(() => pickVerifyIndices(words.length, 3), [words.length]);

  const score = passwordScore(password);

  const address = status?.address ?? currentAddress;

  const finish = () => {
    setPassword("");
    setConfirm("");
    setPinNext("");
    setPinConfirm("");
    dispatch(clearMnemonic());
    if (address) void dispatch(refreshBalance({ address }));
  };

  // Dead-end guard: if the backup phrase is gone (e.g. session locked while
  // on the backup step) there is nothing to show — release the gate instead.
  useEffect(() => {
    if (step >= 1 && step <= 2 && !mnemonic) {
      finish();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step, mnemonic]);

  const submitCreate = () => {
    setLocalError(null);
    setPinSetupError(null);
    if (password !== confirm) {
      setLocalError("Passwords do not match.");
      return;
    }
    if (score < 2) {
      setLocalError("Choose a stronger password: 8+ characters with letters, digits and symbols.");
      return;
    }
    void dispatch(createWallet({ password })).then((result) => {
      if (createWallet.fulfilled.match(result)) {
        setStep(1);
      }
    });
  };

  const saveOnboardingPin = async () => {
    setPinSetupError(null);
    if (!/^\d{6}$/.test(pinNext)) {
      setPinSetupError("PIN must be exactly 6 digits.");
      return;
    }
    if (pinNext !== pinConfirm) {
      setPinSetupError("PINs do not match.");
      return;
    }
    if (!password) {
      setPinSetupError(
        "Wallet password is no longer held — set the PIN later from Settings → Security.",
      );
      return;
    }
    setPinSetupBusy(true);
    try {
      await invoke("set_pin", { currentPassword: password, pin: pinNext });
      setPinSetupDone(true);
      setPinNext("");
      setPinConfirm("");
    } catch (err) {
      setPinSetupError(err instanceof Error ? err.message : String(err));
    } finally {
      setPinSetupBusy(false);
    }
  };

  const submitVerify = () => {
    setVerifyError(null);
    for (const index of verifyIndices) {
      const expected = words[index] ?? "";
      const got = (verifyInputs[index] ?? "").trim().toLowerCase();
      if (got !== expected.toLowerCase()) {
        setVerifyError(`Word #${index + 1} does not match. Check your written backup.`);
        return;
      }
    }
    setStep(3);
  };

  const submitClaim = async () => {
    if (!address) {
      setClaim({ kind: "error", message: "No wallet address available yet." });
      return;
    }
    setClaim({ kind: "busy" });
    try {
      const resp = await invoke<AirdropClaimResponse>("claim_airdrop", { address });
      markAirdropClaimed(address);
      if (resp.status === "already_claimed") {
        setClaim({ kind: "already" });
      } else {
        setClaim({ kind: "claimed", txHash: resp.tx_hash });
        void dispatch(refreshBalance({ address }));
      }
    } catch (err) {
      setClaim({
        kind: "error",
        message: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const copyMnemonic = async () => {
    if (!mnemonic) return;
    try {
      await navigator.clipboard.writeText(mnemonic);
      setCopyState("copied");
      window.setTimeout(() => setCopyState("idle"), 1600);
    } catch {
      setCopyState("failed");
    }
  };

  const copyAddress = async () => {
    if (!address) return;
    try {
      await navigator.clipboard.writeText(address);
      setAddressCopyState("copied");
      window.setTimeout(() => setAddressCopyState("idle"), 1600);
    } catch {
      setAddressCopyState("failed");
    }
  };

  const linkSocial = async () => {
    if (!socialProvider) return;
    if (socialProvider === "apple") {
      setSocialError(
        "Sign in with Apple needs an Apple Developer Services ID and a server-signed client secret. Use Google or Facebook here, or set Apple up later in Settings → Linked accounts.",
      );
      return;
    }
    if (!socialClientId.trim()) {
      setSocialError("Paste the OAuth client ID from your provider console first.");
      return;
    }
    setSocialBusy(true);
    setSocialError(null);
    setSocialNotice(null);
    try {
      const account = await invoke<LinkedAccountInfo>("link_provider", {
        provider: socialProvider,
        clientId: socialClientId.trim(),
        clientSecret: socialSecret.trim() || null,
      });
      const settings = await invoke<{
        custom_nodes?: unknown[];
        linked_accounts?: LinkedAccountInfo[];
      }>("get_settings");
      const next = [
        ...(settings.linked_accounts ?? []).filter(
          (entry) =>
            !(entry.provider === account.provider && entry.account_id === account.account_id),
        ),
        account,
      ];
      await invoke("save_settings", {
        settings: { ...settings, linked_accounts: next },
      });
      setSocialLinked(next);
      setSocialNotice(
        `${PROVIDER_LABELS[account.provider] ?? account.provider} linked as ${
          account.email || account.name || account.account_id
        }. This identity is for recovery only — your password still decrypts the wallet.`,
      );
      setSocialClientId("");
      setSocialSecret("");
      setSocialProvider(null);
    } catch (err) {
      setSocialError(err instanceof Error ? err.message : String(err));
    } finally {
      setSocialBusy(false);
    }
  };

  const errText = localError ?? error;

  return (
    <OnboardCard
      title="Create your wallet"
      subtitle="A wallet is required to hold mined QNTO and send transfers"
      wide={step === 1}
    >
      <Steps labels={CREATE_STEPS} current={step} />

      {pinSetupError ? (
        <div className="alert alert-error" style={{ marginBottom: 14 }}>
          <div className="alert-title">PIN could not be saved</div>
          <div className="alert-body">
            {pinSetupError}. Add a PIN later from Settings → Security; your password and recovery
            phrase are unaffected.
          </div>
        </div>
      ) : null}

      {step === 0 ? (
        <>
          <form
            className="form"
            onSubmit={(e) => {
              e.preventDefault();
              submitCreate();
            }}
          >
            <label className="field">
              <span className="field-label">Password</span>
              <input
                className="input"
                type="password"
                value={password}
                onChange={(e) => {
                  if (errText) dispatch(clearSessionError());
                  setLocalError(null);
                  setPassword(e.currentTarget.value);
                }}
                placeholder="8+ characters"
                autoComplete="new-password"
                autoFocus
              />
            </label>
            <div>
              <div className="pw-meter" aria-hidden="true">
                {[0, 1, 2].map((i) => (
                  <div
                    key={i}
                    className={`pw-meter-seg${
                      i < score
                        ? score <= 1
                          ? " pw-meter-seg-on-weak"
                          : score === 2
                            ? " pw-meter-seg-on-mid"
                            : " pw-meter-seg-on-strong"
                        : ""
                    }`}
                  />
                ))}
              </div>
              <div className="pw-meter-label">{scoreLabel(score)}</div>
            </div>
            <label className="field">
              <span className="field-label">Confirm password</span>
              <input
                className="input"
                type="password"
                value={confirm}
                onChange={(e) => {
                  setLocalError(null);
                  setConfirm(e.currentTarget.value);
                }}
                placeholder="Re-enter password"
                autoComplete="new-password"
              />
            </label>
            <p className="hint" style={{ margin: 0 }}>
              Must include letters, digits and a special character. This password encrypts the
              keystore on this machine — it cannot be recovered.
            </p>
            <button
              type="submit"
              className="btn btn-primary btn-block btn-lg"
              disabled={busy || !password || !confirm}
            >
              {busy ? <span className="spinner" /> : null}
              Create wallet
            </button>
          </form>
          {onRestore ? (
            <div className="auth-inline-row" style={{ marginTop: 12, justifyContent: "center" }}>
              <span className="hint">Already have a wallet?</span>
              <button type="button" className="link-btn" onClick={onRestore}>
                Restore from recovery phrase
              </button>
            </div>
          ) : null}
          <div className="auth-social-block">
            <button
              type="button"
              className="auth-advanced-toggle"
              aria-expanded={socialOpen}
              onClick={() => setSocialOpen((open) => !open)}
            >
              {socialOpen
                ? "Hide advanced recovery options"
                : "Advanced: link a recovery identity (optional)"}
            </button>
            {socialOpen ? (
              <>
                <div className="auth-divider">
                  <span>optional · recovery identity</span>
                </div>
                <div className="auth-socials">
              {["google", "apple", "facebook"].map((provider) => {
                const account = socialLinked.find((entry) => entry.provider === provider);
                return (
                  <button
                    key={provider}
                    type="button"
                    className={`btn btn-social${
                      socialProvider === provider ? " is-selected" : ""
                    }${account ? " is-linked" : ""}`}
                    onClick={() => {
                      setSocialProvider(provider);
                      setSocialError(null);
                      setSocialNotice(null);
                    }}
                  >
                    <ProviderGlyph provider={provider} />
                    <span>
                      {PROVIDER_LABELS[provider]}
                      {account ? " · linked" : ""}
                    </span>
                  </button>
                );
              })}
            </div>
            {socialProvider === "apple" ? (
              <div className="notice notice-info" style={{ marginTop: 10 }}>
                <span aria-hidden="true">i</span>
                <div>
                  Sign in with Apple needs an Apple Developer Services ID and a server-signed
                  client secret. Use Google or Facebook here; Apple can be configured later in
                  Settings → Linked accounts.
                </div>
              </div>
            ) : null}
            {socialProvider && socialProvider !== "apple" ? (
              <div className="stack" style={{ marginTop: 10 }}>
                <input
                  className="input"
                  value={socialClientId}
                  onChange={(e) => setSocialClientId(e.currentTarget.value)}
                  placeholder={
                    socialProvider === "google"
                      ? "Google OAuth client ID"
                      : "Facebook app ID"
                  }
                  spellCheck={false}
                />
                {socialProvider === "facebook" ? (
                  <input
                    className="input"
                    type="password"
                    value={socialSecret}
                    onChange={(e) => setSocialSecret(e.currentTarget.value)}
                    placeholder="App secret (optional for public clients)"
                    autoComplete="off"
                  />
                ) : null}
                <div className="row">
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    disabled={socialBusy || !socialClientId.trim()}
                    onClick={() => void linkSocial()}
                  >
                    {socialBusy ? <span className="spinner" /> : null}
                    Link account
                  </button>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    disabled={socialBusy}
                    onClick={() => {
                      setSocialProvider(null);
                      setSocialError(null);
                    }}
                  >
                    Cancel
                  </button>
                </div>
                <p className="hint" style={{ margin: 0 }}>
                  Linking opens your browser for consent. It records an identity only — never a
                  key or password — and needs an OAuth client registered with the provider.
                </p>
              </div>
            ) : null}
            {socialError ? (
              <div className="notice notice-danger" style={{ marginTop: 10 }}>
                <span aria-hidden="true">!</span>
                <div>{socialError}</div>
              </div>
            ) : null}
            {socialNotice ? (
              <div className="notice notice-info" style={{ marginTop: 10 }}>
                <span aria-hidden="true">i</span>
                <div>{socialNotice}</div>
              </div>
            ) : null}
              </>
            ) : null}
          </div>
          {errText ? (
            <div className="alert alert-error" style={{ marginTop: 14 }}>
              <div className="alert-title">Could not create wallet</div>
              <div className="alert-body">{errText}</div>
            </div>
          ) : null}
        </>
      ) : null}

      {step === 1 ? (
        <>
          <div className="notice notice-info" style={{ marginBottom: 14 }}>
            <span aria-hidden="true">✎</span>
            <div>
              <div className="notice-title">Write down your recovery phrase</div>
              <div>
                These {words.length} words are the only way to restore this wallet. Store them
                offline — never share them, never paste them into a website.
              </div>
            </div>
          </div>
          <div className="mnemonic-grid">
            {words.map((word, index) => (
              <div className="word-chip" key={`${word}-${index}`}>
                <span className="word-chip-num">{index + 1}</span>
                <span>{word}</span>
              </div>
            ))}
          </div>
          <div className="row-between" style={{ marginTop: 14 }}>
            <label className="row" style={{ gap: 8, cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={savedChecked}
                onChange={(e) => setSavedChecked(e.currentTarget.checked)}
              />
              <span className="hint">I have written down my recovery phrase</span>
            </label>
            <button type="button" className="btn btn-ghost btn-sm" onClick={copyMnemonic}>
              {copyState === "copied"
                ? "Copied"
                : copyState === "failed"
                  ? "Copy failed"
                  : "Copy to clipboard"}
            </button>
          </div>
          <button
            type="button"
            className="btn btn-primary btn-block btn-lg"
            style={{ marginTop: 14 }}
            disabled={!savedChecked}
            onClick={() => setStep(2)}
          >
            Continue to verification
          </button>
        </>
      ) : null}

      {step === 2 ? (
        <>
          <p className="hint" style={{ marginTop: 0 }}>
            Confirm three words from your backup to make sure it was written down correctly.
          </p>
          <div className="verify-row">
            {verifyIndices.map((index) => (
              <label className="field" key={index}>
                <span className="field-label">Word #{index + 1}</span>
                <input
                  className="input"
                  type="text"
                  value={verifyInputs[index] ?? ""}
                  onChange={(e) =>
                    setVerifyInputs((prev) => ({ ...prev, [index]: e.currentTarget.value }))
                  }
                  placeholder={`word ${index + 1}`}
                  autoComplete="off"
                  spellCheck={false}
                />
              </label>
            ))}
          </div>
          {verifyError ? (
            <div className="alert alert-error" style={{ marginTop: 14 }}>
              <div className="alert-title">Verification failed</div>
              <div className="alert-body">{verifyError}</div>
            </div>
          ) : null}
          <div className="row" style={{ marginTop: 16 }}>
            <button
              type="button"
              className="btn btn-primary"
              onClick={submitVerify}
              disabled={verifyIndices.some((i) => !(verifyInputs[i] ?? "").trim())}
            >
              Verify words
            </button>
            <button type="button" className="btn btn-ghost" onClick={() => setStep(1)}>
              Back to phrase
            </button>
          </div>
        </>
      ) : null}

      {step === 3 ? (
        <>
          {claim.kind === "claimed" ? (
            <div className="alert alert-ok" style={{ marginBottom: 14 }}>
              <div className="alert-title">Airdrop claimed</div>
              <div className="alert-body">
                A 100 QNTO transfer was submitted from the node faucet
                {claim.txHash ? (
                  <>
                    {" "}
                    (<code>{claim.txHash.slice(0, 18)}…</code>)
                  </>
                ) : null}
                . It confirms within a few seconds — the balance appears on the Overview.
              </div>
            </div>
          ) : claim.kind === "already" ? (
            <div className="notice notice-info" style={{ marginBottom: 14 }}>
              <span aria-hidden="true">i</span>
              <div>
                <div className="notice-title">Already claimed</div>
                <div>This address already received the testnet airdrop.</div>
              </div>
            </div>
          ) : (
            <div className="notice notice-info" style={{ marginBottom: 14 }}>
              <span aria-hidden="true">◎</span>
              <div>
                <div className="notice-title">Claim 100 QNTO from the testnet faucet</div>
                <div>
                  Every new wallet can claim the testnet airdrop once, straight from your node. You
                  can also do this later from the Receive view.
                </div>
              </div>
            </div>
          )}

          {claim.kind === "error" ? (
            <div className="alert alert-error" style={{ marginBottom: 14 }}>
              <div className="alert-title">Claim failed</div>
              <div className="alert-body">{claim.message}</div>
            </div>
          ) : null}

          <div className="stack">
            {address ? (
              <div className="kv">
                <div className="kv-row">
                  <span className="kv-key">Wallet address</span>
                  <span className="kv-val kv-mono" style={{ wordBreak: "break-all" }}>
                    {address}
                  </span>
                </div>
                <div className="row" style={{ marginTop: 10 }}>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => void copyAddress()}
                  >
                    {addressCopyState === "copied"
                      ? "Copied"
                      : addressCopyState === "failed"
                        ? "Copy failed"
                        : "Copy address"}
                  </button>
                </div>
              </div>
            ) : null}
            <div className="auth-divider">
              <span>optional · quick unlock</span>
            </div>
            <div>
              <p className="hint" style={{ marginTop: 0 }}>
                {pinSetupDone
                  ? "PIN saved — the lock screen can now unlock with it. Your password still guards exports and password changes."
                  : "Set a 6-digit PIN so the lock screen can unlock with a few keystrokes. The password is still required for exports and password changes. Skip now — add or remove it anytime in Settings → Security."}
              </p>
              <div className="row" style={{ gap: 10, marginTop: 8 }}>
                <input
                  className="input"
                  type="password"
                  value={pinNext}
                  onChange={(e) => {
                    setPinSetupError(null);
                    setPinNext(e.currentTarget.value.replace(/\D/g, "").slice(0, 6));
                  }}
                  placeholder={pinSetupDone ? "●●●●●●" : "6-digit PIN"}
                  inputMode="numeric"
                  autoComplete="new-password"
                  disabled={pinSetupDone}
                  style={{ maxWidth: 150 }}
                />
                <input
                  className="input"
                  type="password"
                  value={pinConfirm}
                  onChange={(e) => {
                    setPinSetupError(null);
                    setPinConfirm(e.currentTarget.value.replace(/\D/g, "").slice(0, 6));
                  }}
                  placeholder={pinSetupDone ? "saved" : "Confirm PIN"}
                  inputMode="numeric"
                  autoComplete="new-password"
                  disabled={pinSetupDone}
                  style={{ maxWidth: 150 }}
                />
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => void saveOnboardingPin()}
                  disabled={pinSetupDone || pinSetupBusy || pinNext.length < 6 || pinConfirm.length < 6}
                >
                  {pinSetupBusy ? <span className="spinner" /> : null}
                  {pinSetupDone ? "PIN saved" : "Save PIN"}
                </button>
              </div>
            </div>
            <div className="row">
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void submitClaim()}
                disabled={claim.kind === "busy" || claim.kind === "claimed" || claim.kind === "already"}
              >
                {claim.kind === "busy" ? <span className="spinner" /> : null}
                {claim.kind === "claimed"
                  ? "Claimed"
                  : claim.kind === "already"
                    ? "Already claimed"
                    : "Claim 100 QNTO"}
              </button>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={finish}
              >
                {claim.kind === "claimed" || claim.kind === "already"
                  ? "Enter wallet"
                  : "Skip for now"}
              </button>
            </div>
          </div>
        </>
      ) : null}
    </OnboardCard>
  );
}

export default function Onboarding() {
  const phase = useSelector((state: RootState) => state.session.phase);
  const status = useSelector((state: RootState) => state.session.status);
  const mnemonic = useSelector((state: RootState) => state.session.mnemonic);
  const error = useSelector((state: RootState) => state.session.error);
  const [recovering, setRecovering] = useState(false);

  if (phase === "boot") return <BootView />;
  if (phase === "error") {
    return <ErrorView message={error ?? "unknown error"} />;
  }
  if (phase === "corrupt") {
    return <CorruptView keystorePath={status?.keystore_path ?? "keystore.json"} />;
  }
  if (phase === "needs_wallet") {
    return recovering ? (
      <UnlockView initialMode="recover" onExit={() => setRecovering(false)} />
    ) : (
      <CreateFlow startAtBackup={false} onRestore={() => setRecovering(true)} />
    );
  }
  if (phase === "unlocked" && mnemonic) {
    return <CreateFlow startAtBackup />;
  }
  return <UnlockView />;
}
