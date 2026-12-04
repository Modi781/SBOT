// JSON-RPC 2.0 client for the SBOT daemon.
//
// The standalone web build talks to the origin that served it; the embedded
// desktop build (the GPUI host through nsh-platform-gpui) has no page origin,
// so the host injects `daemon_url` and a local `token` as launch parameters.
// Every request is built against `resolveDaemonBase()` as an absolute URL,
// which also works in a headless test engine with no location.

import { host } from "nsh";

export const APP_UNAUTHENTICATED = 40101;
export const APP_TOKEN_EXPIRED = 40102;
export const APP_POLICY_DENIED = 40301;

/** The daemon origin for this run: the host's `daemon_url` when embedded
 * (the GPUI desktop host), else the page origin, else loopback for a desktop
 * or headless run that has no origin. Trailing slashes are removed. */
export function resolveDaemonBase(): string {
  try {
    const params = host.params;
    if (host.available() || Object.keys(params).length > 0) {
      const value = params["daemon_url"];
      if (typeof value === "string" && value.trim()) {
        return value.trim().replace(/\/+$/, "");
      }
    }
  } catch {
    // A host that is present but unreadable behaves like the standalone app.
  }
  try {
    const location = (globalThis as { location?: { origin?: string } }).location;
    const origin = location?.origin;
    // The NSH web runtime executes app code in a sandboxed realm whose origin
    // is the opaque string "null". Requests must then stay root-absolute
    // ("/rpc"), which the browser resolves against the page that loaded /m/.
    if (typeof origin === "string" && /^https?:\/\//i.test(origin)) {
      return origin.replace(/\/+$/, "");
    }
    if (location) return "";
  } catch {
    // No location (headless, embedded).
  }
  return "http://127.0.0.1:8787";
}

/** Address `path` (starting with `/`) against the resolved daemon base. */
export function daemonUrl(path: string): string {
  return `${resolveDaemonBase()}${path}`;
}


export interface RpcErrorShape {
  code: number | string;
  message: string;
  data?: unknown;
}

export class RpcError extends Error {
  readonly code: number | string;
  readonly data?: unknown;
  readonly status?: number;
  readonly authRequired: boolean;
  readonly localOnly: boolean;

  constructor(
    code: number | string,
    message: string,
    options: { data?: unknown; status?: number; authRequired?: boolean; localOnly?: boolean } = {},
  ) {
    super(message);
    this.name = "RpcError";
    this.code = code;
    this.data = options.data;
    this.status = options.status;
    this.authRequired =
      options.authRequired === true ||
      code === APP_UNAUTHENTICATED ||
      code === APP_TOKEN_EXPIRED ||
      options.status === 401;
    this.localOnly =
      options.localOnly === true ||
      (code === APP_POLICY_DENIED && String(message).includes("local_only"));
  }
}

export interface RpcClientOptions {
  endpoint?: string;
  getToken?: () => string | null;
  timeoutMs?: number;
}

interface RpcEnvelope {
  jsonrpc?: string;
  id?: number | string | null;
  result?: unknown;
  error?: RpcErrorShape;
}

/** The desktop host's answer to `sbot.invoke`, as `sbot-desktop` builds it. */
interface HostInvokeReply {
  ok?: boolean;
  result?: unknown;
  error?: {
    code?: number | string;
    message?: string;
    data?: unknown;
    status?: number;
  };
}

/** Whether the desktop host owns the daemon connection for this run. */
function hostBridge(): boolean {
  try {
    return host.available() && String(host.params["transport"] ?? "") === "ipc";
  } catch {
    return false;
  }
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function parseEnvelope(text: string): RpcEnvelope | null {
  if (!text) return null;
  try {
    const value: unknown = JSON.parse(text);
    return isObject(value) ? (value as RpcEnvelope) : null;
  } catch {
    return null;
  }
}

export class RpcClient {
  private readonly endpoint: string | null;
  private readonly getToken: () => string | null;
  private readonly timeoutMs: number;
  private nextId = 1;

  constructor(options: RpcClientOptions = {}) {
    this.endpoint = options.endpoint ?? null;
    this.getToken = options.getToken ?? (() => null);
    this.timeoutMs = options.timeoutMs ?? 15_000;
  }

  token(): string | null {
    return this.getToken();
  }

  url(): string {
    return this.endpoint ?? daemonUrl("/rpc");
  }

  async call<T = unknown>(method: string, params: unknown = {}): Promise<T> {
    // Desktop builds reach the daemon through the host's IPC bridge, the
    // Electron-style path: the token and the HTTP client stay in the shell.
    if (hostBridge()) {
      return this.callHost<T>(method, params);
    }

    const id = this.nextId++;
    const token = this.getToken();
    const headers: Record<string, string> = {
      "content-type": "application/json",
      accept: "application/json",
    };
    if (token) headers.authorization = `Bearer ${token}`;

    const controller = new AbortController();
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      controller.abort();
    }, this.timeoutMs);

    let response: Response;
    let text: string;
    try {
      response = await fetch(this.url(), {
        method: "POST",
        headers,
        body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
        signal: controller.signal,
        cache: "no-store",
      });
      text = await response.text();
    } catch (error) {
      if (timedOut) {
        throw new RpcError("timeout", "请求超时，请检查与 daemon 的连接后重试。");
      }
      throw new RpcError(
        "network",
        `无法连接 daemon：${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      clearTimeout(timer);
    }

    const envelope = parseEnvelope(text);
    if (envelope?.error) {
      const error = envelope.error;
      throw new RpcError(error.code, chineseRpcMessage(error.code, error.message), {
        data: error.data,
        status: response.status,
      });
    }
    if (response.status === 401) {
      throw new RpcError(APP_UNAUTHENTICATED, "登录已失效，请重新配对。", {
        status: response.status,
        authRequired: true,
      });
    }
    if (!response.ok) {
      throw new RpcError(
        response.status,
        `daemon 返回 HTTP ${response.status}，请稍后重试。`,
        { status: response.status },
      );
    }
    if (!envelope) {
      throw new RpcError("invalid_response", "daemon 返回了无法解析的响应。", {
        status: response.status,
      });
    }
    return envelope.result as T;
  }

  /** One command through `host.call("sbot.invoke")`. The host answers with a
   * structured failure instead of rejecting so JSON-RPC codes survive. */
  private async callHost<T>(method: string, params: unknown): Promise<T> {
    let reply: HostInvokeReply;
    try {
      reply = await host.call<HostInvokeReply>("sbot.invoke", {
        method,
        params: params ?? {},
        token: this.getToken() ?? undefined,
      });
    } catch (error) {
      throw new RpcError(
        "host",
        error instanceof Error ? error.message : String(error),
      );
    }
    if (!reply || reply.ok !== true) {
      const failure = reply?.error ?? {};
      const code = failure.code ?? "host_error";
      const message =
        typeof failure.message === "string" && failure.message
          ? failure.message
          : "daemon 处理请求失败。";
      throw new RpcError(code, chineseRpcMessage(code, message), {
        data: failure.data,
        status: failure.status,
      });
    }
    return reply.result as T;
  }
}

function chineseRpcMessage(code: number | string, raw: string): string {
  switch (code) {
    case APP_UNAUTHENTICATED:
    case APP_TOKEN_EXPIRED:
      return "登录已失效，请重新配对。";
    case APP_POLICY_DENIED:
      return raw.includes("local_only")
        ? "该操作仅允许在本机桌面控制台执行。"
        : "当前设备没有执行该操作的权限。";
    case 40401:
      return "对象不存在或已被清理。";
    case 40901:
    case 40902:
      return "状态已变化，请刷新后重试。";
    case 42901:
      return "请求过于频繁，请稍后再试。";
    case 40001:
      return raw ? `参数错误：${raw}` : "参数错误。";
    default:
      return raw || "daemon 处理请求失败。";
  }
}

export async function fetchSessionToken(timeoutMs = 5_000): Promise<string | null> {
  const controller = new AbortController();
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    controller.abort();
  }, timeoutMs);
  try {
    const response = await fetch(daemonUrl("/api/session"), {
      method: "GET",
      headers: { accept: "application/json" },
      signal: controller.signal,
      cache: "no-store",
    });
    if (response.status === 401 || response.status === 403) return null;
    if (!response.ok) {
      throw new RpcError(
        response.status,
        `无法读取本机会话（HTTP ${response.status}）。`,
        { status: response.status },
      );
    }
    const text = await response.text();
    const body = parseEnvelope(text) as Record<string, unknown> | null;
    return typeof body?.token === "string" && body.token ? body.token : null;
  } catch (error) {
    if (timedOut) {
      throw new RpcError("timeout", "读取本机会话超时。");
    }
    if (error instanceof RpcError) throw error;
    throw new RpcError(
      "network",
      `无法读取本机会话：${error instanceof Error ? error.message : String(error)}`,
    );
  } finally {
    clearTimeout(timer);
  }
}
