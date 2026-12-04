// Token persistence for the mobile shell.
//
// NSH Storage keeps values in the app sandbox on every platform, including
// the web build. If the embedding host did not provide it (a plain browser
// preview outside the NSH runtime) we fall back to localStorage; if neither
// exists the caller keeps the token in memory for the session only.

import { Storage, host } from "nsh";

export const TOKEN_KEY = "sbot.mobile.token";

/** The token the embedding host injected, if any. The GPUI desktop host
 * supplies the daemon's local token as `host.params.token`; it takes
 * precedence over anything persisted by an earlier web session. */
export function resolveInitialToken(): string | null {
  try {
    const params = host.params;
    if (host.available() || Object.keys(params).length > 0) {
      const value = params["token"];
      if (typeof value === "string" && value.trim()) return value.trim();
    }
  } catch {
    // Fall through to storage.
  }
  return null;
}

/** The token to start with: the host's, else the persisted one.
 *
 * An embedding host (GPUI) may attach its launch parameters a moment after
 * the JS root starts, so the host's token is retried briefly before falling
 * back to storage. On the web the host has no parameters and this costs at
 * most a few hundred milliseconds before the pairing screen. */
export async function loadInitialToken(): Promise<string | null> {
  for (let attempt = 0; attempt < 6; attempt += 1) {
    const hosted = resolveInitialToken();
    if (hosted) return hosted;
    const stored = await loadToken();
    if (stored) return stored;
    if (attempt < 5) await new Promise((resolve) => setTimeout(resolve, 100));
  }
  return null;
}

type LocalStorageLike = {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
};

function webStorage(): LocalStorageLike | null {
  try {
    const candidate = (globalThis as { localStorage?: LocalStorageLike }).localStorage;
    return candidate ?? null;
  } catch {
    return null;
  }
}

export async function loadToken(): Promise<string | null> {
  try {
    const stored = await Storage.getItem(TOKEN_KEY);
    if (typeof stored === "string" && stored.trim()) return stored.trim();
  } catch {
    // Fall through to the browser store.
  }
  try {
    const stored = webStorage()?.getItem(TOKEN_KEY);
    return stored && stored.trim() ? stored.trim() : null;
  } catch {
    return null;
  }
}

export async function saveToken(token: string): Promise<void> {
  const value = token.trim();
  if (!value) return;
  let saved = false;
  try {
    await Storage.setItem(TOKEN_KEY, value);
    saved = true;
  } catch {
    // Fall through.
  }
  try {
    webStorage()?.setItem(TOKEN_KEY, value);
  } catch {
    // The in-memory token still works for this session.
  }
  if (!saved) {
    // Nothing else to do: App keeps the token signal.
  }
}

export async function clearToken(): Promise<void> {
  try {
    await Storage.removeItem(TOKEN_KEY);
  } catch {
    // Ignore.
  }
  try {
    webStorage()?.removeItem(TOKEN_KEY);
  } catch {
    // Ignore.
  }
}

/** A short, non-secret fingerprint for showing which token is active. */
export function describeToken(token: string | null): string {
  if (!token) return "未配对";
  if (token.length <= 8) return `••••${token.slice(-4)}`;
  return `••••${token.slice(-6)}`;
}
