import { configureStore, createAsyncThunk, createSlice, type PayloadAction } from "@reduxjs/toolkit";
import { invoke } from "@tauri-apps/api/core";

export type WalletBalanceState = {
  available: string;
  pending: string;
  total: string;
};

export type WalletBalanceBaseUnitsState = {
  available: string;
  pending: string;
  total: string;
};

export type WalletBalanceCache = {
  address: string;
  display: WalletBalanceState;
  baseUnits: WalletBalanceBaseUnitsState;
  ts: number;
};

export type WalletState = {
  currentAddress: string | null;
  balance: WalletBalanceState;
  balanceBaseUnits: WalletBalanceBaseUnitsState;
  balanceStatus: "idle" | "loading" | "succeeded" | "failed";
  balanceError: string | null;
  balanceCache: WalletBalanceCache | null;
};

const initialState: WalletState = {
  currentAddress: null,
  balance: {
    available: "0.000000000 QNTO",
    pending: "0.000000000 QNTO",
    total: "0.000000000 QNTO",
  },
  balanceBaseUnits: {
    available: "0",
    pending: "0",
    total: "0",
  },
  balanceStatus: "idle",
  balanceError: null,
  balanceCache: readBalanceCache(),
};

function readBalanceCache(): WalletBalanceCache | null {
  try {
    const raw = window.localStorage.getItem("qanto.balance-cache");
    if (!raw) return null;
    const parsed = JSON.parse(raw) as WalletBalanceCache;
    if (parsed && typeof parsed.address === "string" && parsed.display) return parsed;
  } catch {
    /* storage is best-effort */
  }
  return null;
}

type GetWalletBalanceResponse = {
  balance: string;
  unconfirmed_balance: string;
};

/** Mirrors the Rust `WalletStatus` (serde snake_case). */
export type WalletStatusResponse = {
  exists: boolean;
  corrupt: boolean;
  keystore_path: string;
  unlocked: boolean;
  has_pin: boolean;
  address: string | null;
  validator_id: string | null;
  network_chain_id: number | null;
  unlocked_secs_remaining: number | null;
  lockout_secs_remaining: number | null;
  failed_unlocks: number;
};

export type SessionPhase =
  | "boot"
  | "error"
  | "corrupt"
  | "needs_wallet"
  | "locked"
  | "unlocked";

export type SessionState = {
  phase: SessionPhase;
  status: WalletStatusResponse | null;
  busy: boolean;
  error: string | null;
  /** Local wall-clock deadline for the unlocked session (UI countdown). */
  unlockedUntilMs: number | null;
  /** Set once per app-run when a wallet is created (drives the backup step). */
  mnemonic: string | null;
};

const sessionInitialState: SessionState = {
  phase: "boot",
  status: null,
  busy: false,
  error: null,
  unlockedUntilMs: null,
  mnemonic: null,
};

function phaseFor(status: WalletStatusResponse): SessionPhase {
  if (status.corrupt) return "corrupt";
  if (!status.exists) return "needs_wallet";
  return status.unlocked ? "unlocked" : "locked";
}

function applyStatus(state: SessionState, status: WalletStatusResponse) {
  state.status = status;
  state.phase = phaseFor(status);
  state.unlockedUntilMs = status.unlocked_secs_remaining
    ? Date.now() + status.unlocked_secs_remaining * 1000
    : null;
}

export const loadWalletStatus = createAsyncThunk<
  WalletStatusResponse,
  void,
  { rejectValue: string }
>("session/loadWalletStatus", async (_arg, thunkApi) => {
  try {
    return await invoke<WalletStatusResponse>("wallet_status");
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

export const createWallet = createAsyncThunk<
  { status: WalletStatusResponse; mnemonic: string },
  { password: string },
  { rejectValue: string }
>("session/createWallet", async ({ password }, thunkApi) => {
  try {
    await invoke<string>("create_wallet", { password });
    // Create does not populate the session server-side; unlock immediately
    // with the same password the user just chose so onboarding can show the
    // backup phrase and continue without a second prompt.
    await invoke<string>("unlock_wallet", { password });
    const mnemonic = await invoke<string>("export_mnemonic", { password });
    const status = await invoke<WalletStatusResponse>("wallet_status");
    return { status, mnemonic };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

export const unlockWallet = createAsyncThunk<
  WalletStatusResponse,
  { password: string },
  { rejectValue: string }
>("session/unlockWallet", async ({ password }, thunkApi) => {
  try {
    await invoke<string>("unlock_wallet", { password });
    return await invoke<WalletStatusResponse>("wallet_status");
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

export const unlockWalletWithPin = createAsyncThunk<
  WalletStatusResponse,
  { pin: string },
  { rejectValue: string }
>("session/unlockWalletWithPin", async ({ pin }, thunkApi) => {
  try {
    await invoke<string>("unlock_wallet_with_pin", { pin });
    return await invoke<WalletStatusResponse>("wallet_status");
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

export const lockWallet = createAsyncThunk<
  WalletStatusResponse,
  void,
  { rejectValue: string }
>("session/lockWallet", async (_arg, thunkApi) => {
  try {
    await invoke("lock_wallet");
    return await invoke<WalletStatusResponse>("wallet_status");
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

export const purgeCorruptKeystore = createAsyncThunk<
  { backupPath: string; status: WalletStatusResponse },
  void,
  { rejectValue: string }
>("session/purgeCorruptKeystore", async (_arg, thunkApi) => {
  try {
    const backupPath = await invoke<string>("purge_corrupt_keystore");
    const status = await invoke<WalletStatusResponse>("wallet_status");
    return { backupPath, status };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

const sessionSlice = createSlice({
  name: "session",
  initialState: sessionInitialState,
  reducers: {
    clearSessionError(state) {
      state.error = null;
    },
    clearMnemonic(state) {
      state.mnemonic = null;
    },
  },
  extraReducers: (builder) => {
    builder
      .addCase(loadWalletStatus.pending, (state) => {
        state.busy = true;
        state.error = null;
      })
      .addCase(loadWalletStatus.fulfilled, (state, action) => {
        state.busy = false;
        applyStatus(state, action.payload);
      })
      .addCase(loadWalletStatus.rejected, (state, action) => {
        state.busy = false;
        state.phase = "error";
        state.error = action.payload ?? "wallet status unavailable";
      })
      .addCase(createWallet.pending, (state) => {
        state.busy = true;
        state.error = null;
      })
      .addCase(createWallet.fulfilled, (state, action) => {
        state.busy = false;
        state.mnemonic = action.payload.mnemonic;
        applyStatus(state, action.payload.status);
      })
      .addCase(createWallet.rejected, (state, action) => {
        state.busy = false;
        state.error = action.payload ?? "wallet creation failed";
      })
      .addCase(unlockWallet.pending, (state) => {
        state.busy = true;
        state.error = null;
      })
      .addCase(unlockWallet.fulfilled, (state, action) => {
        state.busy = false;
        applyStatus(state, action.payload);
      })
      .addCase(unlockWallet.rejected, (state, action) => {
        state.busy = false;
        state.error = action.payload ?? "unlock failed";
      })
      .addCase(unlockWalletWithPin.pending, (state) => {
        state.busy = true;
        state.error = null;
      })
      .addCase(unlockWalletWithPin.fulfilled, (state, action) => {
        state.busy = false;
        applyStatus(state, action.payload);
      })
      .addCase(unlockWalletWithPin.rejected, (state, action) => {
        state.busy = false;
        state.error = action.payload ?? "unlock failed";
      })
      .addCase(lockWallet.fulfilled, (state, action) => {
        state.mnemonic = null;
        applyStatus(state, action.payload);
      })
      .addCase(purgeCorruptKeystore.fulfilled, (state, action) => {
        applyStatus(state, action.payload.status);
      })
      .addCase(purgeCorruptKeystore.rejected, (state, action) => {
        state.error = action.payload ?? "purge failed";
      });
  },
});

export const { clearSessionError, clearMnemonic } = sessionSlice.actions;

function formatBaseUnitsToQNTO(baseUnits: string): string {
  const smallestUnits = 1_000_000_000n;
  const raw = BigInt(baseUnits);
  const intPart = (raw / smallestUnits).toString();
  const frac9 = (raw % smallestUnits).toString().padStart(9, "0");
  // Group thousands so a 10-billion-QNTO balance stays readable.
  const grouped = intPart.replace(/\B(?=(\d{3})+(?!\d))/g, ",");

  return `${grouped}.${frac9} QNTO`;
}

export const refreshBalance = createAsyncThunk<
  { display: WalletBalanceState; baseUnits: WalletBalanceBaseUnitsState },
  { address?: string } | undefined,
  { state: RootState; rejectValue: string }
>("wallet/refreshBalance", async (arg, thunkApi) => {
  const address = arg?.address ?? thunkApi.getState().wallet.currentAddress;
  if (!address) {
    return thunkApi.rejectWithValue("no wallet address selected");
  }

  try {
    const resp = await invoke<GetWalletBalanceResponse>("get_wallet_balance", { address });
    const confirmed = BigInt(resp.balance);
    const pending = BigInt(resp.unconfirmed_balance);
    const total = confirmed + pending;

    return {
      display: {
        available: formatBaseUnitsToQNTO(confirmed.toString()),
        pending: formatBaseUnitsToQNTO(pending.toString()),
        total: formatBaseUnitsToQNTO(total.toString()),
      },
      baseUnits: {
        available: confirmed.toString(),
        pending: pending.toString(),
        total: total.toString(),
      },
    };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return thunkApi.rejectWithValue(message);
  }
});

const walletSlice = createSlice({
  name: "wallet",
  initialState,
  reducers: {
    setCurrentAddress(state, action: PayloadAction<string | null>) {
      state.currentAddress = action.payload;
      state.balanceError = null;
      state.balanceStatus = "idle";
    },
  },
  extraReducers: (builder) => {
    builder
      .addCase(refreshBalance.pending, (state) => {
        state.balanceStatus = "loading";
        state.balanceError = null;
      })
      .addCase(refreshBalance.fulfilled, (state, action) => {
        state.balanceStatus = "succeeded";
        state.balance = action.payload.display;
        state.balanceBaseUnits = action.payload.baseUnits;
        const address = state.currentAddress;
        if (address) {
          const cache: WalletBalanceCache = {
            address,
            display: action.payload.display,
            baseUnits: action.payload.baseUnits,
            ts: Date.now(),
          };
          state.balanceCache = cache;
          try {
            window.localStorage.setItem("qanto.balance-cache", JSON.stringify(cache));
          } catch {
            /* storage is best-effort */
          }
        }
      })
      .addCase(refreshBalance.rejected, (state, action) => {
        state.balanceStatus = "failed";
        state.balanceError = action.payload ?? "balance refresh failed";
      })
      // The session slice is the single source of truth for "is a wallet
      // unlocked": whenever its state changes, mirror the address into the
      // wallet slice so every existing view keeps working unchanged.
      .addCase(loadWalletStatus.fulfilled, (state, action) => {
        syncAddressFromStatus(state, action.payload);
      })
      .addCase(createWallet.fulfilled, (state, action) => {
        syncAddressFromStatus(state, action.payload.status);
      })
      .addCase(unlockWallet.fulfilled, (state, action) => {
        syncAddressFromStatus(state, action.payload);
      })
      .addCase(lockWallet.fulfilled, (state, action) => {
        syncAddressFromStatus(state, action.payload);
      })
      .addCase(purgeCorruptKeystore.fulfilled, (state, action) => {
        syncAddressFromStatus(state, action.payload.status);
      });
  },
});

function syncAddressFromStatus(state: WalletState, status: WalletStatusResponse) {
  if (status.unlocked && status.address) {
    state.currentAddress = status.address;
  } else {
    state.currentAddress = null;
    state.balanceStatus = "idle";
    state.balanceError = null;
  }
}

export const { setCurrentAddress } = walletSlice.actions;

export const store = configureStore({
  reducer: {
    wallet: walletSlice.reducer,
    session: sessionSlice.reducer,
  },
});

export type RootState = ReturnType<typeof store.getState>;
export type AppDispatch = typeof store.dispatch;
