// Event synchronization with the daemon.
//
// The desktop host owns the daemon connection, Electron-style: commands go
// through `host.call("sbot.invoke")` and the host pushes changes as
// `sbot.event`. The browser/mobile build has no host, so it connects its own
// WebSocket and catches up with `sync.since`.
//
// Screens still load an authoritative snapshot through JSON-RPC; a push only
// says "the event log changed, reload". The cursor (`last_seq`) is persisted
// so a restart replays only the events it missed, and zero means "no cursor"
// (start from the latest sequence instead of replaying the whole log).

import { Storage, host, signal } from "nsh";
import { RpcClient, resolveDaemonBase } from "./rpc";

export type SyncStatus = "idle" | "connecting" | "online" | "offline";

/** A reason to reload: `streaming` deltas are model output, not state. */
export interface SyncChange {
  kind: string | null;
  streaming: boolean;
}

export const syncStatus = signal<SyncStatus>("idle");
export const syncLatestSeq = signal(0);

const CURSOR_KEY = "sbot.sync.seq";
const RECONNECT_MS = [1_000, 2_000, 5_000, 10_000, 20_000, 30_000];
const HEARTBEAT_TIMEOUT_MS = 70_000;

type ChangeListener = (change: SyncChange) => void;

const listeners = new Set<ChangeListener>();

let cursor = 0;
let token: string | null = null;
let generation = 0;
let started = false;
let stopTransport: (() => void) | null = null;
let rpc: RpcClient | null = null;
let cursorTimer: ReturnType<typeof setTimeout> | null = null;

/** Listen for pushes that invalidate a screen's snapshot. */
export function onSyncChange(listener: ChangeListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Start (or restart) the event stream for `accessToken`. */
export function startSync(accessToken: string | null): void {
  if (started && accessToken === token) return;
  stopSync();
  token = accessToken;
  started = true;
  generation += 1;
  const gen = generation;
  syncStatus.set("connecting");
  if (hostBridge()) {
    startHost(gen);
  } else {
    startSocket(gen);
  }
}

export function stopSync(): void {
  if (!started) return;
  started = false;
  generation += 1;
  const stop = stopTransport;
  stopTransport = null;
  if (stop) stop();
  syncStatus.set("idle");
}

/** A push for `kind` invalidates screens; model deltas are kept apart. */
function emit(kind: string | null): void {
  const change: SyncChange = { kind, streaming: kind === "run_delta" };
  for (const listener of [...listeners]) {
    try {
      listener(change);
    } catch {
      // A broken screen must not stop the other listeners.
    }
  }
}

function observeSeq(value: unknown): boolean {
  const seq = Number(value);
  if (!Number.isFinite(seq) || seq <= cursor) return false;
  cursor = seq;
  syncLatestSeq.set(seq);
  scheduleCursorSave();
  return true;
}

function scheduleCursorSave(): void {
  if (cursorTimer) return;
  cursorTimer = setTimeout(() => {
    cursorTimer = null;
    void saveCursor(cursor);
  }, 500);
}

async function readCursor(): Promise<number> {
  let raw: unknown = null;
  try {
    raw = await Storage.getItem(CURSOR_KEY);
  } catch {
    // Fall through to the browser store.
  }
  if (typeof raw !== "string") {
    try {
      const store = (globalThis as { localStorage?: { getItem(key: string): string | null } })
        .localStorage;
      raw = store?.getItem(CURSOR_KEY) ?? null;
    } catch {
      raw = null;
    }
  }
  const value = Number(raw);
  return Number.isFinite(value) && value > 0 ? value : 0;
}

async function saveCursor(value: number): Promise<void> {
  if (value <= 0) return;
  try {
    await Storage.setItem(CURSOR_KEY, String(value));
  } catch {
    // Fall through to the browser store.
  }
  try {
    const store = (
      globalThis as {
        localStorage?: { setItem(key: string, value: string): void };
      }
    ).localStorage;
    store?.setItem(CURSOR_KEY, String(value));
  } catch {
    // The in-memory cursor still works for this session.
  }
}

/** Whether the desktop host provides commands and events over IPC. */
function hostBridge(): boolean {
  try {
    return host.available() && String(host.params["transport"] ?? "") === "ipc";
  } catch {
    return false;
  }
}

/** The JSON-RPC client used for catch-up; the desktop path never reaches it. */
function client(): RpcClient {
  if (!rpc) rpc = new RpcClient({ getToken: () => token });
  return rpc;
}

/* ------------------------------------------------------------------ */
/* Desktop: the host owns the socket                                   */
/* ------------------------------------------------------------------ */

function startHost(gen: number): void {
  let disposed = false;
  const off = host.on<unknown>("sbot.event", (payload) => {
    if (disposed || gen !== generation) return;
    consumeHostEvent(payload);
  });
  const since = cursor;
  host
    .call("sbot.subscribe", { last_seq: since, token: token ?? undefined })
    .catch(() => {
      if (!disposed && gen === generation) syncStatus.set("offline");
    });
  stopTransport = () => {
    disposed = true;
    off();
  };
}

function consumeHostEvent(payload: unknown): void {
  if (!isObject(payload)) return;
  const type = payload["type"];
  if (type === "status") {
    observeSeq(payload["latest_seq"]);
    const status = payload["status"];
    if (status === "connecting" || status === "online" || status === "offline") {
      syncStatus.set(status);
    }
    if (status === "online") emit(null);
    return;
  }
  if (type === "heartbeat") {
    observeSeq(payload["latest_seq"]);
    return;
  }
  if (type === "event") {
    const event = payload["event"];
    const kind = isObject(event) && typeof event["kind"] === "string" ? event["kind"] : null;
    const seq = isObject(event) ? event["seq"] : undefined;
    if (seq !== undefined && !observeSeq(seq)) return;
    emit(kind);
    return;
  }
  if (type === "push") {
    consumePush(payload["push"]);
  }
}

/* ------------------------------------------------------------------ */
/* Browser / mobile: one WebSocket, sync.since for the gap              */
/* ------------------------------------------------------------------ */

async function startSocket(gen: number): Promise<void> {
  if (typeof WebSocket === "undefined") {
    syncStatus.set("offline");
    return;
  }
  if (cursor === 0) cursor = await readCursor();
  if (gen !== generation) return;

  let disposed = false;
  let socket: WebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let heartbeatTimer: ReturnType<typeof setTimeout> | null = null;
  let attempt = 0;

  const clearHeartbeat = () => {
    if (heartbeatTimer) {
      clearTimeout(heartbeatTimer);
      heartbeatTimer = null;
    }
  };
  const armHeartbeat = () => {
    clearHeartbeat();
    // The server sends a heartbeat every 25s; silence past this means the
    // socket is dead even if the browser has not fired `close` yet.
    heartbeatTimer = setTimeout(() => {
      heartbeatTimer = null;
      if (disposed) return;
      try {
        socket?.close();
      } catch {
        // The close event drives reconnection.
      }
    }, HEARTBEAT_TIMEOUT_MS);
  };

  const reconnect = () => {
    if (disposed || gen !== generation) return;
    syncStatus.set("offline");
    const delay = RECONNECT_MS[Math.min(attempt, RECONNECT_MS.length - 1)];
    attempt += 1;
    if (reconnectTimer) clearTimeout(reconnectTimer);
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      connect();
    }, delay);
  };

  const connect = () => {
    if (disposed || gen !== generation) return;
    syncStatus.set("connecting");
    let ws: WebSocket;
    try {
      ws = new WebSocket(webSocketUrl("/ws", token));
    } catch {
      reconnect();
      return;
    }
    socket = ws;

    ws.onopen = () => {
      if (disposed || socket !== ws) return;
      attempt = 0;
      armHeartbeat();
      // Live pushes may arrive while the gap is fetched; the cursor dedupes
      // them and the screens coalesce the reloads.
      void catchUp(gen)
        .catch(() => {
          // The socket is open; live events still arrive. A failed gap fetch
          // only means the snapshot reload may miss older changes.
        })
        .finally(() => {
          if (!disposed && gen === generation) {
            syncStatus.set("online");
            emit(null);
          }
        });
    };

    ws.onmessage = (event) => {
      if (disposed || socket !== ws) return;
      armHeartbeat();
      let message: unknown;
      try {
        message = JSON.parse(String(event.data));
      } catch {
        return;
      }
      consumePush(message);
    };

    ws.onerror = () => {
      // `close` follows and schedules the reconnect.
    };

    ws.onclose = () => {
      if (disposed || socket !== ws) return;
      socket = null;
      clearHeartbeat();
      reconnect();
    };
  };

  const close = () => {
    disposed = true;
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    clearHeartbeat();
    const ws = socket;
    socket = null;
    try {
      ws?.close();
    } catch {
      // Already closed.
    }
  };

  stopTransport = close;
  connect();
}

async function catchUp(gen: number): Promise<void> {
  // One query advances the cursor to the store's latest sequence. Screens
  // reload their authoritative snapshot once when the stream reports online,
  // so replaying every missed event would only multiply work.
  const result = await client().call<{ latest_seq?: number }>("sync.since", {
    last_seq: cursor,
    limit: 1,
  });
  if (gen === generation) observeSeq(result?.latest_seq);
}

function consumePush(value: unknown): void {
  if (!isObject(value)) return;
  const method = typeof value["method"] === "string" ? value["method"] : "";
  const params = isObject(value["params"]) ? value["params"] : {};
  if (method === "heartbeat") {
    observeSeq(params["latest_seq"]);
    return;
  }
  const nested = isObject(params["event"]) ? params["event"] : null;
  const kind =
    typeof params["kind"] === "string"
      ? params["kind"]
      : typeof nested?.["kind"] === "string"
        ? String(nested["kind"])
        : null;
  const seq = params["seq"] ?? nested?.["seq"];
  // A superseded pump can overlap a new one briefly; the cursor drops the
  // duplicate so a screen reloads once per event.
  if (seq !== undefined && !observeSeq(seq)) return;
  emit(kind);
}

/** The daemon's WebSocket URL, keeping the page's origin in the web build. */
function webSocketUrl(path: string, accessToken: string | null): string {
  const query = accessToken ? `?token=${encodeURIComponent(accessToken)}` : "";
  const base = resolveDaemonBase();
  if (/^https?:\/\//i.test(base)) {
    return `${base.replace(/^http/i, "ws")}${path}${query}`;
  }
  try {
    const location = (globalThis as { location?: { protocol?: string; host?: string } }).location;
    if (location?.protocol && location.host) {
      const scheme = location.protocol === "https:" ? "wss:" : "ws:";
      return `${scheme}//${location.host}${path}${query}`;
    }
  } catch {
    // No location (embedded, headless).
  }
  return `ws://127.0.0.1:8787${path}${query}`;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}
