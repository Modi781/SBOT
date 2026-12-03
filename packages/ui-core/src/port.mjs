/**
 * Transport-agnostic client port contract.
 *
 * A shell (Web, GPUI, NSH) owns a concrete transport and exposes it to shared
 * UI code through this interface. Nothing in `ui-core` imports fetch,
 * WebSocket, Electron, Tauri or filesystem APIs: the port is the only seam.
 *
 * @module @sbot/ui-core/port
 */

/**
 * @typedef {"connecting" | "online" | "offline" | "error"} ClientConnectionState
 */

/**
 * @typedef {Object} ClientStatus
 * @property {ClientConnectionState} state Current connection state.
 * @property {string | null} [transport] Human-readable transport label, e.g. `"websocket"`.
 * @property {string | null} [endpoint] Sanitized endpoint label; never include credentials.
 * @property {number | null} [lastSeq] Highest server sequence observed.
 * @property {string | null} [error] Last transport error message, if any.
 * @property {boolean} [reconnecting] True while the shell is retrying.
 */

/**
 * A server push or replayed event envelope. The merger understands the raw
 * `{ seq, kind, payload, ... }` envelope and the `{ event: ..., seq }` wrapper.
 *
 * @typedef {Object} ClientPush
 * @property {string} [method] Push method such as `task.updated` or `sync.since`.
 * @property {Object} [params]
 * @property {Object} [event] Raw event envelope.
 * @property {number} [seq]
 */

/**
 * @callback ClientCall
 * @param {string} method JSON-RPC method name, e.g. `"approval.respond"`.
 * @param {Record<string, unknown>} [params]
 * @returns {Promise<unknown>} Resolves with the method result; rejects with an
 *   `Error`-like object carrying at least `message` and optionally `code`.
 */

/**
 * @callback ClientSubscribe
 * @param {(push: ClientPush) => void} listener Called for every server push.
 * @returns {() => void} Unsubscribe function. Calling it twice is a no-op.
 */

/**
 * @typedef {Object} ClientPort
 * @property {ClientCall} call Perform one request/response call.
 * @property {ClientSubscribe} subscribe Subscribe to server pushes.
 * @property {ClientStatus} status Current transport status (may be a getter).
 */

/** Frozen list of the required port members. */
export const CLIENT_PORT_METHODS = Object.freeze(["call", "subscribe", "status"]);

/**
 * Structural check for a `ClientPort`. This is a convenience for shells and
 * tests, not authorization; the daemon still enforces every policy rule.
 *
 * @param {unknown} value
 * @returns {value is ClientPort}
 */
export function isClientPort(value) {
  if (value === null || typeof value !== "object") return false;
  if (typeof value.call !== "function") return false;
  if (typeof value.subscribe !== "function") return false;
  const status = value.status;
  return status !== null && typeof status === "object" && typeof status.state === "string";
}
