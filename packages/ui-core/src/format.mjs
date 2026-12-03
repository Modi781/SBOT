/**
 * Deterministic, locale-neutral formatting helpers.
 *
 * Timestamps are rendered in UTC so snapshots, gallery output and tests are
 * identical on every machine. Money and durations use plain ASCII digits.
 *
 * @module @sbot/ui-core/format
 */

const STATE_LABELS = Object.freeze({
  proposed: "Proposed",
  running: "Running",
  paused: "Paused",
  waiting_approval: "Waiting approval",
  waiting_input: "Waiting input",
  blocked: "Blocked",
  done: "Done",
  failed: "Failed",
  cancelled: "Cancelled",
  rejected: "Rejected",
  starting: "Starting",
  co_drive: "Co-drive",
  completed: "Completed",
  pending: "Pending",
  approved: "Approved",
  expired: "Expired",
  revoked: "Revoked",
  candidate: "Candidate",
  active: "Active",
  archived: "Archived",
  superseded: "Superseded",
  deleted: "Deleted",
  not_reversible: "Not reversible",
  available: "Undo available",
  undone: "Undone",
  queued: "Queued",
  delivered: "Delivered",
  read: "Read",
  snoozed: "Snoozed",
  dismissed: "Dismissed",
  online: "Online",
  offline: "Offline",
  claimed: "Claimed",
  unknown: "Unknown",
});

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * Convert a Date, epoch millisecond number or ISO-ish string into epoch ms.
 *
 * @param {unknown} value
 * @returns {number | null}
 */
export function toTime(value) {
  if (value instanceof Date) {
    const time = value.getTime();
    return Number.isFinite(time) ? time : null;
  }
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : null;
  }
  if (typeof value === "string" && value.trim() !== "") {
    const time = Date.parse(value);
    return Number.isFinite(time) ? time : null;
  }
  return null;
}

function asNumber(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const number = Number(value);
    return Number.isFinite(number) ? number : null;
  }
  return null;
}

function pad2(value) {
  return String(value).padStart(2, "0");
}

/**
 * Format integer micro-dollars as USD. Costs below one cent keep four
 * decimals; below one dollar keep three; everything else keeps two.
 *
 * @param {unknown} micros
 * @returns {string} e.g. `"$0.00"`, `"$0.0012"`, `"$1.25"`, `"—"`.
 */
export function formatCost(micros) {
  const value = asNumber(micros);
  if (value === null) return "—";
  const dollars = value / 1_000_000;
  const sign = dollars < 0 ? "-" : "";
  const absolute = Math.abs(dollars);
  if (absolute === 0) return "$0.00";
  if (absolute < 0.01) return `${sign}$${absolute.toFixed(4)}`;
  if (absolute < 1) return `${sign}$${absolute.toFixed(3)}`;
  return `${sign}$${absolute.toFixed(2)}`;
}

/**
 * Format a millisecond duration in a compact, human-readable form.
 *
 * @param {unknown} ms
 * @returns {string} e.g. `"850ms"`, `"1.5s"`, `"1m 05s"`, `"2h 03m"`, `"—"`.
 */
export function formatDuration(ms) {
  const value = asNumber(ms);
  if (value === null || value < 0) return "—";
  if (value < 1000) return `${Math.round(value)}ms`;
  if (value < 60_000) {
    const seconds = value / 1000;
    return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  }
  const totalSeconds = Math.floor(value / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (value < 3_600_000) return `${minutes}m ${pad2(seconds)}s`;
  const hours = Math.floor(minutes / 60);
  const remainingMinutes = minutes % 60;
  if (value < 86_400_000) return `${hours}h ${pad2(remainingMinutes)}m`;
  const days = Math.floor(hours / 24);
  return `${days}d ${pad2(hours % 24)}h`;
}

/**
 * Format a timestamp in UTC: `YYYY-MM-DD HH:mm:ss UTC`.
 *
 * @param {unknown} value
 * @returns {string} `"—"` when the value cannot be parsed.
 */
export function formatTimestamp(value) {
  const time = toTime(value);
  if (time === null) return "—";
  const date = new Date(time);
  return (
    `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())} ` +
    `${pad2(date.getUTCHours())}:${pad2(date.getUTCMinutes())}:${pad2(date.getUTCSeconds())} UTC`
  );
}

/**
 * Format a timestamp as a UTC calendar date: `YYYY-MM-DD`.
 *
 * @param {unknown} value
 * @returns {string}
 */
export function formatDate(value) {
  const time = toTime(value);
  if (time === null) return "—";
  const date = new Date(time);
  return `${date.getUTCFullYear()}-${pad2(date.getUTCMonth() + 1)}-${pad2(date.getUTCDate())}`;
}

/**
 * Relative time such as `"just now"`, `"4m ago"`, `"in 2h"`, `"2026-11-03"`.
 * All thresholds are fixed constants so tests never depend on the locale.
 *
 * @param {unknown} value
 * @param {unknown} [now]
 * @returns {string}
 */
export function formatRelativeTime(value, now = Date.now()) {
  const time = toTime(value);
  const nowTime = toTime(now);
  if (time === null || nowTime === null) return "—";
  const difference = nowTime - time;
  const future = difference < 0;
  const absolute = Math.abs(difference);

  if (absolute < 45_000) return future ? "in moments" : "just now";
  if (absolute < 60_000) return future ? "in <1m" : "1m ago";
  if (absolute < 3_600_000) {
    const minutes = Math.floor(absolute / 60_000);
    return future ? `in ${minutes}m` : `${minutes}m ago`;
  }
  if (absolute < 86_400_000) {
    const hours = Math.floor(absolute / 3_600_000);
    return future ? `in ${hours}h` : `${hours}h ago`;
  }
  if (absolute < 7 * 86_400_000) {
    const days = Math.floor(absolute / 86_400_000);
    return future ? `in ${days}d` : `${days}d ago`;
  }
  const date = formatDate(time);
  return future ? `on ${date}` : date;
}

/**
 * Countdown text and urgency for an approval TTL or receipt undo window.
 * Red (`tone: "danger"`) is reserved for the final 60 seconds.
 *
 * @param {unknown} expiresAt
 * @param {unknown} [now]
 * @returns {{
 *   text: string,
 *   remainingMs: number | null,
 *   expired: boolean,
 *   urgent: boolean,
 *   tone: "calm" | "danger" | "expired" | "muted",
 *   missing: boolean
 * }}
 */
export function countdown(expiresAt, now = Date.now()) {
  const expiry = toTime(expiresAt);
  const nowTime = toTime(now);
  if (expiry === null || nowTime === null) {
    return {
      text: "—",
      remainingMs: null,
      expired: false,
      urgent: false,
      tone: "muted",
      missing: true,
    };
  }
  const remainingMs = expiry - nowTime;
  if (remainingMs <= 0) {
    return { text: "expired", remainingMs, expired: true, urgent: false, tone: "expired", missing: false };
  }
  const totalSeconds = Math.ceil(remainingMs / 1000);
  let text;
  if (totalSeconds < 60) {
    text = `${totalSeconds}s`;
  } else {
    const totalMinutes = Math.floor(totalSeconds / 60);
    const seconds = totalSeconds % 60;
    if (totalMinutes < 60) {
      text = `${totalMinutes}m ${pad2(seconds)}s`;
    } else {
      const hours = Math.floor(totalMinutes / 60);
      const minutes = totalMinutes % 60;
      if (hours < 48) {
        text = `${hours}h ${pad2(minutes)}m`;
      } else {
        text = `${Math.floor(hours / 24)}d ${pad2(hours % 24)}h`;
      }
    }
  }
  const urgent = remainingMs <= 60_000;
  return { text, remainingMs, expired: false, urgent, tone: urgent ? "danger" : "calm", missing: false };
}

/**
 * Group an integer with ASCII commas (`1,234`). Locale-independent.
 *
 * @param {unknown} value
 * @returns {string}
 */
export function formatCount(value) {
  const number = asNumber(value);
  if (number === null) return "0";
  const rounded = Math.trunc(number);
  const sign = rounded < 0 ? "-" : "";
  const digits = String(Math.abs(rounded));
  return `${sign}${digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",")}`;
}

/**
 * Human state label. Unknown wire values are title-cased.
 *
 * @param {unknown} state
 * @returns {string}
 */
export function formatState(state) {
  const raw = String(state ?? "").trim();
  if (raw === "") return "Unknown";
  if (STATE_LABELS[raw]) return STATE_LABELS[raw];
  return raw.replace(/_/g, " ").replace(/(^|\s)\S/g, (match) => match.toUpperCase());
}

export { isObject as isPlainObject };
