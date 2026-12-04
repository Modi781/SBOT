// Pure, DOM-free logic for the SBOT M1 web console.
// Every function here is safe to run under Node's built-in test runner.

export const INBOX_GROUPS = Object.freeze([
  Object.freeze({ key: "needs_decision", label: "Needs decision" }),
  Object.freeze({ key: "needs_input", label: "Needs input" }),
  Object.freeze({ key: "pending_approval", label: "Pending approval" }),
  Object.freeze({ key: "silenced", label: "Silenced" }),
  Object.freeze({ key: "completed", label: "Completed" }),
  Object.freeze({ key: "anomaly", label: "Anomaly" }),
]);

export const INBOX_GROUP_KEYS = Object.freeze(INBOX_GROUPS.map((group) => group.key));

export const INBOX_GROUP_LABELS = Object.freeze(
  Object.fromEntries(INBOX_GROUPS.map((group) => [group.key, group.label])),
);

export const PRIORITY_RANK = Object.freeze({
  low: 0,
  normal: 1,
  high: 2,
  urgent: 3,
});

/** Bounded FIFO of user intents accepted while the daemon is unreachable. */
export const OFFLINE_QUEUE_MAX = 50;
export const OFFLINE_QUEUE_KEY = "sbot.offline.queue";

/** Per-task timeline bound shared by merge and push reducers. */
export const MAX_TIMELINE = 1000;

// Deliberately small allowlist: idempotent or server-state-guarded mutations that
// are safe to repeat after a reconnect. Approvals, receipts/undo, email, pairing,
// task creation/retry and purge are never queued: a timed-out retry could create
// a second task even though the first request was already applied.
const QUEUEABLE_RPC_METHODS = Object.freeze([
  "task.stop",
  "task.stop_all",
  "task.pause",
  "task.resume",
  "memory.update",
  "settings.update",
]);

const NEED_RANK = Object.freeze({
  needs_decision: 0,
  needs_input: 1,
  anomaly: 2,
  pending_approval: 3,
  silenced: 4,
  completed: 5,
});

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
});

const RISK_TABLE = Object.freeze({
  R0: Object.freeze({
    level: "R0",
    label: "R0 · read-only",
    short: "R0",
    description: "Read-only",
    tone: "calm",
    requiresApproval: false,
    requiresSecondCode: false,
  }),
  R1: Object.freeze({
    level: "R1",
    label: "R1 · reversible local write",
    short: "R1",
    description: "Reversible local write",
    tone: "calm",
    requiresApproval: false,
    requiresSecondCode: false,
  }),
  R2: Object.freeze({
    level: "R2",
    label: "R2 · external side effect",
    short: "R2",
    description: "External side effect",
    tone: "warn",
    requiresApproval: true,
    requiresSecondCode: false,
  }),
  R3: Object.freeze({
    level: "R3",
    label: "R3 · destructive / credentials",
    short: "R3",
    description: "Destructive or credential access",
    tone: "danger",
    requiresApproval: true,
    requiresSecondCode: true,
  }),
});

const CODE_META = Object.freeze({
  [-32700]: { kind: "parse_error", message: "The daemon returned malformed JSON." },
  [-32600]: { kind: "invalid_request", message: "The request was rejected as invalid." },
  [-32601]: { kind: "method_not_found", message: "This daemon does not implement that method." },
  [-32602]: { kind: "invalid_params", message: "The request parameters were invalid." },
  [-32603]: { kind: "internal", message: "The daemon hit an internal error." },
  40001: { kind: "bad_params", message: "The request parameters were invalid." },
  40101: {
    kind: "unauthenticated",
    message: "Session token missing or invalid. Enter a pairing token to continue.",
    authRequired: true,
  },
  40102: {
    kind: "token_expired",
    message: "Session token expired. Enter a fresh pairing token to continue.",
    authRequired: true,
  },
  40301: { kind: "policy_denied", message: "This action was denied by policy.", policyDenied: true },
  40401: { kind: "not_found", message: "The requested object was not found." },
  40901: { kind: "conflict", message: "The request conflicts with the current state." },
  40902: { kind: "invalid_transition", message: "That state transition is not allowed." },
  42901: { kind: "rate_limited", message: "Too many requests. Wait a moment and retry.", retryable: true },
  50001: { kind: "internal", message: "The daemon reported an internal error.", retryable: true },
});

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asNumber(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const n = Number(value);
    if (Number.isFinite(n)) return n;
  }
  return null;
}

function asString(value) {
  return typeof value === "string" && value.length > 0 ? value : null;
}

function toTime(value) {
  if (value instanceof Date) {
    const t = value.getTime();
    return Number.isFinite(t) ? t : null;
  }
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const t = Date.parse(value);
    return Number.isFinite(t) ? t : null;
  }
  return null;
}

function compareNotifications(a, b) {
  const ap = PRIORITY_RANK[String(a?.priority || "normal").toLowerCase()] ?? 1;
  const bp = PRIORITY_RANK[String(b?.priority || "normal").toLowerCase()] ?? 1;
  if (ap !== bp) return bp - ap;
  const at = toTime(a?.created_at) ?? 0;
  const bt = toTime(b?.created_at) ?? 0;
  if (at !== bt) return bt - at;
  return String(a?.id || "").localeCompare(String(b?.id || ""));
}

/** Convert camelCase / hyphenated notification categories to wire snake_case. */
export function normalizeCategory(value) {
  const raw = String(value ?? "").trim();
  if (raw === "") return null;
  const snake = raw
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/[\s-]+/g, "_")
    .toLowerCase();
  const aliases = {
    needsdecision: "needs_decision",
    needsinput: "needs_input",
    pendingapproval: "pending_approval",
    needs__decision: "needs_decision",
  };
  const normalized = aliases[snake] || snake;
  return INBOX_GROUP_KEYS.includes(normalized) ? normalized : null;
}

/** Group notifications into the six PRD categories, sorted by priority then recency. */
export function groupNotifications(notifications) {
  const groups = Object.fromEntries(INBOX_GROUP_KEYS.map((key) => [key, []]));
  if (!Array.isArray(notifications)) return groups;
  for (const notification of notifications) {
    const key = normalizeCategory(notification?.category);
    if (key) groups[key].push(notification);
  }
  for (const key of INBOX_GROUP_KEYS) groups[key].sort(compareNotifications);
  return groups;
}

/**
 * Flatten notifications in "what needs you first" order.
 * Unread decisions lead; anomalies interrupt; completed work sinks.
 */
export function sortInboxByNeed(notifications) {
  if (!Array.isArray(notifications)) return [];
  return notifications
    .filter((notification) => normalizeCategory(notification?.category) !== null)
    .slice()
    .sort((a, b) => {
      const ak = normalizeCategory(a.category);
      const bk = normalizeCategory(b.category);
      const ar = NEED_RANK[ak] ?? 99;
      const br = NEED_RANK[bk] ?? 99;
      if (ar !== br) return ar - br;
      return compareNotifications(a, b);
    });
}

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** Compact relative time such as "just now", "4m ago", "in 2h", "Nov 3". */
export function formatRelativeTime(value, now = Date.now()) {
  const t = toTime(value);
  if (t === null) return "—";
  const nowMs = toTime(now);
  if (nowMs === null) return "—";
  const diff = nowMs - t;
  const future = diff < 0;
  const abs = Math.abs(diff);

  if (abs < 45_000) return future ? "in moments" : "just now";
  if (abs < 60_000) return future ? "in <1m" : "1m ago";
  if (abs < 3_600_000) {
    const minutes = Math.floor(abs / 60_000);
    return future ? `in ${minutes}m` : `${minutes}m ago`;
  }
  if (abs < 86_400_000) {
    const hours = Math.floor(abs / 3_600_000);
    return future ? `in ${hours}h` : `${hours}h ago`;
  }
  if (abs < 7 * 86_400_000) {
    const days = Math.floor(abs / 86_400_000);
    return future ? `in ${days}d` : `${days}d ago`;
  }
  const date = new Date(t);
  const label = `${MONTHS[date.getMonth()]} ${date.getDate()}`;
  return future ? `on ${label}` : label;
}

/** Local timestamp for dense, mono-spaced UI labels. */
export function formatTimestamp(value) {
  const t = toTime(value);
  if (t === null) return "—";
  const d = new Date(t);
  const pad = (n) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(
    d.getHours(),
  )}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/** Human risk descriptor; text is always present so colour is never the only signal. */
export function formatRisk(risk) {
  const key = String(risk ?? "").toUpperCase();
  if (RISK_TABLE[key]) return { ...RISK_TABLE[key] };
  return {
    level: key || "?",
    label: "Unrated risk · treat as high",
    short: key || "?",
    description: "Unrated risk",
    tone: "danger",
    requiresApproval: true,
    requiresSecondCode: true,
    unknown: true,
  };
}

function remainingMs(expiresAt, now) {
  const expires = toTime(expiresAt);
  const nowMs = toTime(now);
  if (expires === null || nowMs === null) return null;
  return expires - nowMs;
}

/** Countdown text used by approval TTLs and receipt undo windows. */
export function countdownText(expiresAt, now = Date.now()) {
  const ms = remainingMs(expiresAt, now);
  if (ms === null) return "—";
  if (ms <= 0) return "expired";
  const totalSeconds = Math.ceil(ms / 1000);
  if (totalSeconds < 60) return `${totalSeconds}s`;
  const totalMinutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (totalMinutes < 60) return `${totalMinutes}m ${String(seconds).padStart(2, "0")}s`;
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours < 48) return `${hours}h ${String(minutes).padStart(2, "0")}m`;
  const days = Math.floor(hours / 24);
  return `${days}d ${hours % 24}h`;
}

/** Red only during the final 60 seconds; expired is muted, not red. */
export function countdownUrgency(expiresAt, now = Date.now()) {
  const ms = remainingMs(expiresAt, now);
  if (ms === null) {
    return { remainingMs: null, expired: false, urgent: false, red: false, tone: "calm", text: "—" };
  }
  const expired = ms <= 0;
  const urgent = !expired && ms <= 60_000;
  return {
    remainingMs: ms,
    expired,
    urgent,
    red: urgent,
    tone: urgent ? "danger" : expired ? "expired" : "calm",
    text: countdownText(expiresAt, now),
  };
}

function eventKey(event, fallback) {
  const seq = asNumber(event?.seq);
  if (seq !== null) return `s:${seq}`;
  if (typeof event?.id === "string" && event.id !== "") return `i:${event.id}`;
  return `a:${fallback}`;
}

/** Deduplicate by seq, sort ascending, and retain at most `cap` newest events. */
export function mergeTaskEvents(existing, incoming, options = {}) {
  const cap = Math.max(0, Math.trunc(asNumber(options.cap) ?? MAX_TIMELINE));
  const all = [];
  if (Array.isArray(existing)) all.push(...existing);
  if (Array.isArray(incoming)) all.push(...incoming);
  else if (incoming && typeof incoming === "object") all.push(incoming);

  const byKey = new Map();
  let anonymous = 0;
  for (const event of all) {
    if (!isObject(event)) continue;
    byKey.set(eventKey(event, anonymous++), event);
  }

  const merged = Array.from(byKey.values());
  merged.sort((a, b) => {
    const as = asNumber(a.seq);
    const bs = asNumber(b.seq);
    if (as !== null && bs !== null && as !== bs) return as - bs;
    if (as !== null && bs === null) return -1;
    if (as === null && bs !== null) return 1;
    const at = toTime(a.ts) ?? 0;
    const bt = toTime(b.ts) ?? 0;
    if (at !== bt) return at - bt;
    return String(a.id || "").localeCompare(String(b.id || ""));
  });
  if (merged.length > cap) merged.splice(0, merged.length - cap);
  return merged;
}

function findEntity(params, envelope, key, predicate) {
  const payload = isObject(envelope?.payload) ? envelope.payload : null;
  const candidates = [
    params?.[key],
    isObject(params?.payload) ? params.payload[key] : null,
    payload?.[key],
    payload,
    isObject(payload?.data) ? payload.data[key] : null,
    isObject(params?.data) ? params.data[key] : null,
    isObject(params?.data) ? params.data : null,
  ];
  for (const candidate of candidates) {
    if (isObject(candidate) && predicate(candidate)) return candidate;
  }
  return null;
}

function looksLikeTask(value) {
  return typeof value.id === "string" && (typeof value.title === "string" || typeof value.state === "string");
}

function looksLikeApproval(value) {
  return (
    typeof value.id === "string" &&
    typeof value.task_id === "string" &&
    (typeof value.risk === "string" || isObject(value.action))
  );
}

function looksLikeReceipt(value) {
  return typeof value.id === "string" && typeof value.task_id === "string";
}

function looksLikeNotification(value) {
  return typeof value.id === "string" && typeof value.category === "string";
}

function upsertById(list, entity) {
  const index = list.findIndex((item) => item?.id === entity.id);
  if (index >= 0) list[index] = { ...list[index], ...entity };
  else list.push(entity);
}

function upsertReceipt(receiptsByTask, receipt) {
  const taskId = asString(receipt?.task_id);
  if (!taskId) return;
  const previous = isObject(receiptsByTask[taskId]) ? receiptsByTask[taskId] : null;
  receiptsByTask[taskId] = previous ? { ...previous, ...receipt } : receipt;
}

function addEventToTask(next, taskId, event, cap) {
  if (!taskId || !isObject(event)) return;
  const existing = Array.isArray(next.eventsByTask[taskId]) ? next.eventsByTask[taskId] : [];
  next.eventsByTask[taskId] = mergeTaskEvents(existing, [event], { cap });
}

function pickString(...values) {
  for (const value of values) {
    if (typeof value === "string" && value.length > 0) return value;
  }
  return null;
}

function payloadOf(envelope) {
  return isObject(envelope?.payload) ? envelope.payload : {};
}

/** Apply one server push to an immutable-ish client state, returning a new state. */
export function applyPushToState(state, push, options = {}) {
  const cap = Math.max(0, Math.trunc(asNumber(options.cap) ?? MAX_TIMELINE));
  const base = isObject(state) ? state : {};
  const next = {
    ...base,
    tasks: Array.isArray(base.tasks) ? base.tasks.slice() : [],
    approvals: Array.isArray(base.approvals) ? base.approvals.slice() : [],
    notifications: Array.isArray(base.notifications) ? base.notifications.slice() : [],
    receiptsByTask: isObject(base.receiptsByTask) ? { ...base.receiptsByTask } : {},
    eventsByTask: isObject(base.eventsByTask) ? { ...base.eventsByTask } : {},
    deltas: isObject(base.deltas) ? { ...base.deltas } : {},
    lastSeq: Math.max(0, Math.trunc(asNumber(base.lastSeq) ?? 0)),
    watchdogAlerts: Array.isArray(base.watchdogAlerts) ? base.watchdogAlerts.slice() : [],
  };

  if (!isObject(push) || typeof push.method !== "string") return next;
  const method = push.method;
  const params = isObject(push.params) ? push.params : {};
  const envelope = isObject(params.event) ? params.event : null;
  const payload = payloadOf(envelope);

  const seq = asNumber(params.seq) ?? asNumber(envelope?.seq);
  if (seq !== null) next.lastSeq = Math.max(next.lastSeq, seq);

  const aggregateId = asString(envelope?.aggregate_id) ?? asString(params.aggregate_id);
  const taskId =
    pickString(
      params.task_id,
      payload.task_id,
      payload.taskId,
      isObject(payload.task) ? payload.task.id : null,
      isObject(payload.approval) ? payload.approval.task_id : null,
      isObject(payload.receipt) ? payload.receipt.task_id : null,
      isObject(payload.artifact) ? payload.artifact.task_id : null,
      aggregateId && aggregateId.startsWith("task_") ? aggregateId : null,
    ) || null;

  switch (method) {
    case "heartbeat": {
      const latest = asNumber(params.latest_seq);
      if (latest !== null) next.lastSeq = Math.max(next.lastSeq, latest);
      break;
    }
    case "task.updated": {
      const task = findEntity(params, envelope, "task", looksLikeTask);
      if (task) {
        upsertById(next.tasks, task);
      } else {
        const to = pickString(payload.to, payload.state, params.state);
        if (to && taskId) {
          const index = next.tasks.findIndex((item) => item?.id === taskId);
          if (index >= 0) next.tasks[index] = { ...next.tasks[index], state: to };
        }
      }
      if (envelope) addEventToTask(next, taskId, envelope, cap);
      break;
    }
    case "run.delta": {
      if (envelope) addEventToTask(next, taskId, envelope, cap);
      const delta = pickString(
        payload.delta,
        payload.text,
        payload.content,
        payload.chunk,
        params.delta,
        params.text,
      );
      if (delta && taskId) {
        const merged = `${next.deltas[taskId] || ""}${delta}`;
        next.deltas[taskId] = merged.length > 200_000 ? merged.slice(-200_000) : merged;
      }
      break;
    }
    case "run.tool_call": {
      if (envelope) addEventToTask(next, taskId, envelope, cap);
      break;
    }
    case "approval.requested":
    case "approval.decided": {
      const approval = findEntity(params, envelope, "approval", looksLikeApproval);
      if (approval) {
        upsertById(next.approvals, approval);
      } else {
        const approvalId =
          asString(params.approval_id) ||
          asString(payload.approval_id) ||
          (aggregateId && aggregateId.startsWith("apr_") ? aggregateId : null);
        if (approvalId) {
          const index = next.approvals.findIndex((item) => item?.id === approvalId);
          if (index >= 0) {
            const patch = { ...next.approvals[index] };
            const linkedTaskId = patch.task_id;
            const decision = isObject(payload.decision) ? payload.decision : null;
            const decisionKind = decision?.kind || payload.decision_kind;
            if (typeof payload.state === "string") patch.state = payload.state;
            else if (decisionKind === "approve" || decisionKind === "modify_approve") {
              patch.state = "approved";
            } else if (decisionKind === "reject") {
              patch.state = "rejected";
            }
            if (decision) patch.decision = decision;
            if (payload.decided_at !== undefined) patch.decided_at = payload.decided_at;
            if (payload.decided_by !== undefined) patch.decided_by = payload.decided_by;
            if (payload.second_confirmed !== undefined) patch.second_confirmed = payload.second_confirmed;
            next.approvals[index] = patch;
            if (envelope) addEventToTask(next, taskId || linkedTaskId, envelope, cap);
          }
        }
      }
      const task = findEntity(params, envelope, "task", looksLikeTask);
      if (task) upsertById(next.tasks, task);
      if (envelope && approval) addEventToTask(next, taskId || approval.task_id, envelope, cap);
      break;
    }
    case "receipt.updated": {
      const receipt = findEntity(params, envelope, "receipt", looksLikeReceipt);
      if (receipt) upsertReceipt(next.receiptsByTask, receipt);
      if (envelope) addEventToTask(next, taskId || receipt?.task_id, envelope, cap);
      break;
    }
    case "notification.updated": {
      const notification = findEntity(params, envelope, "notification", looksLikeNotification);
      if (notification) upsertById(next.notifications, notification);
      if (envelope) addEventToTask(next, taskId, envelope, cap);
      break;
    }
    case "watchdog.alert": {
      const alert = isObject(params.alert) ? params.alert : payload;
      next.watchdogAlerts = [
        ...next.watchdogAlerts,
        { seq: seq ?? 0, ts: params.ts ?? envelope?.ts ?? null, ...alert },
      ].slice(-50);
      if (envelope) addEventToTask(next, taskId, envelope, cap);
      break;
    }
    case "event":
    default: {
      if (envelope) addEventToTask(next, taskId || aggregateId, envelope, cap);
      break;
    }
  }

  return next;
}

const EVENT_PUSH_METHOD = Object.freeze({
  task_created: "task.updated",
  task_state_changed: "task.updated",
  task_reported: "task.updated",
  run_started: "run.delta",
  run_state_changed: "run.delta",
  run_delta: "run.delta",
  tool_call_started: "run.tool_call",
  tool_call_finished: "run.tool_call",
  approval_requested: "approval.requested",
  approval_decided: "approval.decided",
  artifact_created: "artifact.created",
  receipt_created: "receipt.updated",
  receipt_updated: "receipt.updated",
  notification_created: "notification.updated",
  notification_updated: "notification.updated",
  watchdog_alert: "watchdog.alert",
});

/** Mirror the daemon's documented event-kind → push-method mapping. */
export function eventKindToPushMethod(kind) {
  return EVENT_PUSH_METHOD[kind] || "event";
}

/** Replay a batch of raw event envelopes (sync.since) through the push reducer. */
export function applyEventsToState(state, events, options = {}) {
  let next = isObject(state) ? state : {};
  if (!Array.isArray(events)) return next;
  for (const event of events) {
    if (!isObject(event)) continue;
    next = applyPushToState(
      next,
      {
        jsonrpc: "2.0",
        method: eventKindToPushMethod(event.kind),
        params: {
          seq: event.seq,
          kind: event.kind,
          aggregate_id: event.aggregate_id,
          ts: event.ts,
          event,
        },
      },
      options,
    );
  }
  return next;
}

function stringifyData(data) {
  if (data === undefined || data === null) return "";
  if (typeof data === "string") return data;
  try {
    return JSON.stringify(data);
  } catch {
    return String(data);
  }
}

/** Normalize JSON-RPC / app error shapes into UI-safe descriptors. */
export function parseRpcError(error) {
  if (error === null || error === undefined) return null;
  if (typeof error === "string") {
    return {
      code: null,
      kind: "unknown",
      message: error || "Request failed.",
      rawMessage: error,
      localOnly: false,
      authRequired: false,
      policyDenied: false,
      retryable: false,
    };
  }
  if (!isObject(error)) {
    return {
      code: null,
      kind: "unknown",
      message: "Request failed.",
      rawMessage: "",
      localOnly: false,
      authRequired: false,
      policyDenied: false,
      retryable: false,
    };
  }

  const code = asNumber(error.code);
  const rawMessage =
    typeof error.message === "string" && error.message !== "" ? error.message : "Request failed.";
  const dataText = stringifyData(error.data);
  const meta = code !== null && CODE_META[code] ? CODE_META[code] : {};
  const localOnly = /local[\s_-]*only/i.test(`${rawMessage} ${dataText}`);

  if (localOnly) {
    return {
      code: code ?? 40301,
      kind: "local_only",
      message: "This action is available only from the local desktop console.",
      rawMessage,
      localOnly: true,
      authRequired: false,
      policyDenied: false,
      retryable: false,
    };
  }

  const authRequired = meta.authRequired === true || code === 40101 || code === 40102;
  return {
    code: code ?? null,
    kind: meta.kind || "unknown",
    message: meta.message || rawMessage,
    rawMessage,
    localOnly: false,
    authRequired,
    policyDenied: meta.policyDenied === true,
    retryable: meta.retryable === true,
    data: error.data,
  };
}

/** Batch approval is intentionally limited to pending R2 cards; R3 is never batchable. */
export function canBatchApprove(approval) {
  return (
    isObject(approval) &&
    approval.state === "pending" &&
    String(approval.risk ?? "").toUpperCase() === "R2"
  );
}

/** Interruption budget status for the inbox header. */
export function budgetStatus(used, budget) {
  const u = Math.max(0, Math.trunc(asNumber(used) ?? 0));
  const b = Math.max(0, Math.trunc(asNumber(budget) ?? 0));
  const remaining = Math.max(0, b - u);
  const exceeded = u > b;
  const tone = exceeded ? "danger" : b > 0 && remaining === 0 ? "warn" : "calm";
  return { used: u, budget: b, remaining, exceeded, tone, text: `${u}/${b}` };
}

export function formatCost(micros) {
  const n = asNumber(micros);
  if (n === null) return "—";
  const dollars = n / 1_000_000;
  if (dollars === 0) return "$0.00";
  if (dollars < 0.01) return `$${dollars.toFixed(4)}`;
  if (dollars < 1) return `$${dollars.toFixed(3)}`;
  return `$${dollars.toFixed(2)}`;
}

/** Percentage of a configured cost budget used; null when unset/invalid. */
export function budgetPercent(used, limit) {
  const usedMicros = asNumber(used);
  const limitMicros = asNumber(limit);
  if (usedMicros === null || limitMicros === null || limitMicros <= 0) return null;
  return (Math.max(0, usedMicros) / limitMicros) * 100;
}

const COST_DIMENSION_SOURCES = Object.freeze({
  task: "by_task",
  model: "by_model",
  tool: "by_tool",
  workspace: "by_workspace",
  day: "by_day",
});

/**
 * Normalize one cost-summary dimension into `{key, name, micros, calls}` rows.
 * Task/model/tool/workspace rows use `name`; day rows use `date`.
 */
export function costRows(summary, dimension) {
  const sourceKey = COST_DIMENSION_SOURCES[dimension];
  if (!sourceKey) return [];
  const source = summary?.[sourceKey];
  if (!Array.isArray(source)) return [];
  return source.map((row, index) => {
    const label = String(row?.date ?? row?.name ?? "unknown");
    return {
      key: `${dimension}:${index}:${label}`,
      name: label,
      micros: Math.max(0, Math.trunc(asNumber(row?.micros) ?? 0)),
      calls: Math.max(0, Math.trunc(asNumber(row?.calls) ?? 0)),
    };
  });
}

export function formatDuration(ms) {
  const n = asNumber(ms);
  if (n === null) return "—";
  if (n < 1000) return `${Math.round(n)}ms`;
  if (n < 60_000) return `${(n / 1000).toFixed(n < 10_000 ? 1 : 0)}s`;
  const minutes = Math.floor(n / 60_000);
  const seconds = Math.round((n % 60_000) / 1000);
  if (n < 3_600_000) return `${minutes}m ${seconds}s`;
  const hours = Math.floor(n / 3_600_000);
  return `${hours}h ${minutes % 60}m`;
}

export function formatState(state) {
  const raw = String(state ?? "").trim();
  if (raw === "") return "Unknown";
  return STATE_LABELS[raw] || raw.replace(/_/g, " ").replace(/(^|\s)\S/g, (s) => s.toUpperCase());
}

export function truncate(value, maxLength = 48) {
  const text = String(value ?? "");
  const limit = Math.max(0, Math.trunc(asNumber(maxLength) ?? 48));
  if (text.length <= limit) return text;
  if (limit <= 1) return "…".slice(0, limit);
  return `${text.slice(0, limit - 1)}…`;
}

/** Escape helper for any future templating; DOM code must still prefer textContent. */
export function escapeHtml(value) {
  return String(value ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function safeJsonParse(text) {
  const raw = String(text ?? "");
  if (raw.trim() === "") return { ok: false, error: "Empty input", value: null };
  try {
    return { ok: true, value: JSON.parse(raw), error: null };
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : "Invalid JSON", value: null };
  }
}

export function formatJson(value) {
  if (value === undefined) return "null";
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

/** Return the newest `visibleCount` events plus how many older entries remain. */
export function sliceTimeline(events, visibleCount = 200) {
  const list = Array.isArray(events) ? events : [];
  const count = Math.max(0, Math.trunc(asNumber(visibleCount) ?? 200));
  const take = Math.min(list.length, count);
  return {
    visible: list.slice(list.length - take),
    hidden: list.length - take,
    total: list.length,
  };
}

/** Exponential reconnect backoff with bounded jitter (20-30s heartbeat tolerance). */
export function backoffDelay(attempt, options = {}) {
  const base = Math.max(1, asNumber(options.base) ?? 1000);
  const max = Math.max(base, asNumber(options.max) ?? 15_000);
  const jitter = Math.min(1, Math.max(0, asNumber(options.jitter) ?? 0.2));
  const random = typeof options.random === "function" ? options.random : Math.random;
  const n = Math.max(0, Math.trunc(asNumber(attempt) ?? 0));
  const raw = Math.min(max, base * 2 ** Math.min(n, 10));
  const spread = raw * jitter;
  const value = raw - spread + random() * spread * 2;
  return Math.round(Math.min(max, Math.max(base * 0.5, value)));
}

/** True only for the small set of safe, idempotent mutations we may replay. */
export function isQueueableRpc(method) {
  return typeof method === "string" && QUEUEABLE_RPC_METHODS.includes(method);
}

let offlineCommandSeq = 0;

function offlineCommandId() {
  offlineCommandSeq += 1;
  return `offline-${Date.now().toString(36)}-${offlineCommandSeq}-${Math.random().toString(36).slice(2, 6)}`;
}

/**
 * Append a command to the offline queue without mutating the input queue.
 * Invalid methods/params are rejected; a full queue drops its oldest entry so
 * the most recent user intent survives. Returns `{queue, accepted, dropped}`.
 */
export function enqueueOfflineCommand(queue, entry, max = OFFLINE_QUEUE_MAX) {
  const base = Array.isArray(queue) ? queue.slice() : [];
  const rejected = { queue: base, accepted: false, dropped: false };
  if (!entry || typeof entry !== "object" || !isQueueableRpc(entry.method)) return rejected;
  if (!isObject(entry.params)) return rejected;

  const limit = Number.isFinite(max) && max >= 1 ? Math.trunc(max) : OFFLINE_QUEUE_MAX;
  const next = base;
  let dropped = false;
  while (next.length >= limit) {
    next.shift();
    dropped = true;
  }
  next.push({
    ...entry,
    method: entry.method,
    params: entry.params,
    id:
      typeof entry.id === "string" && entry.id.length > 0
        ? entry.id
        : offlineCommandId(),
    queued_at:
      typeof entry.queued_at === "string" && entry.queued_at.length > 0
        ? entry.queued_at
        : new Date().toISOString(),
  });
  return { queue: next, accepted: true, dropped };
}

/** Return a copy of the queue with one command id removed; never mutates. */
export function withoutOfflineCommand(queue, id) {
  const list = Array.isArray(queue) ? queue : [];
  if (id === undefined || id === null) return list.slice();
  return list.filter((entry) => entry?.id !== id);
}

const TERMINAL_TASK_STATES = new Set(["done", "failed", "cancelled", "rejected"]);

export function isTerminalTaskState(state) {
  return TERMINAL_TASK_STATES.has(String(state ?? ""));
}

/** Which task controls are valid for a state (mirrors domain transitions). */
export function taskActions(state) {
  const s = String(state ?? "");
  const terminal = TERMINAL_TASK_STATES.has(s);
  return {
    canPause: s === "running",
    canResume: s === "paused" || s === "blocked" || s === "waiting_input",
    canStop: !terminal,
    canSend: !terminal,
  };
}

const RETRYABLE_TASK_STATES = new Set(["failed", "cancelled", "rejected", "blocked"]);

/** Retry creates a fresh task from a failed, cancelled, rejected or blocked one. */
export function canRetryTask(state) {
  return RETRYABLE_TASK_STATES.has(String(state ?? ""));
}

const MIGRATABLE_TASK_STATES = new Set(["proposed", "paused", "waiting_input", "blocked"]);

/**
 * Device migration is allowed only when no worker is actively running.
 * Running tasks must be paused or stopped first; approvals stay bound to the
 * run that requested them.
 */
export function canMigrateTask(state) {
  return MIGRATABLE_TASK_STATES.has(String(state ?? ""));
}

/* ----------------------------------------------------------------- skills */

const SKILL_STATE_LABELS = Object.freeze({
  draft: "Draft",
  active: "Active",
  archived: "Archived",
});

/** Human label for a skill review state; unknown values are shown verbatim. */
export function skillStateLabel(value) {
  const key = String(value ?? "").trim().toLowerCase();
  return SKILL_STATE_LABELS[key] || (key || "Unknown");
}

/**
 * Why a skill cannot start a guided task, or `null` when it can.
 *
 * Only an active reviewed version may be reused. The server enforces the same
 * rule; this helper keeps the modal's disabled state and message consistent.
 */
export function skillReuseBlockReason(skill) {
  const state = String(skill?.state ?? "").trim().toLowerCase();
  if (state === "active") return null;
  if (!state) {
    return "Only active skill versions can start tasks. This version has no state.";
  }
  return `Only active skill versions can start tasks. This version is ${state}.`;
}

/** Maximum characters shown for one step's arguments in the console. */
export const SKILL_ARGUMENT_MAX = 2000;

function skillToolList(permissions) {
  const list = Array.isArray(permissions?.tools) ? permissions.tools : [];
  const tools = [];
  for (const tool of list) {
    if (typeof tool !== "string") continue;
    const name = tool.trim();
    if (name && !tools.includes(name)) tools.push(name);
  }
  return tools;
}

/**
 * Compact permission envelope such as
 * `2 tools · max R2 · approval required`.
 *
 * Accepts either a permissions object or a whole skill (the nested
 * `permissions` object wins). This is declarative review metadata only; it
 * never means a step or a future skill run is pre-approved.
 */
export function skillPermissionSummary(input) {
  const source = input && typeof input === "object" ? input : {};
  const permissions =
    source.permissions && typeof source.permissions === "object"
      ? source.permissions
      : source;
  const tools = skillToolList(permissions);
  const risk =
    typeof permissions.max_risk === "string" ? permissions.max_risk.trim().toUpperCase() : "";
  const parts = [`${tools.length} tool${tools.length === 1 ? "" : "s"}`];
  if (risk) parts.push(`max ${risk}`);
  parts.push(permissions.requires_approval === true ? "approval required" : "no approval required");
  return parts.join(" · ");
}

/**
 * Normalize skill steps for display.
 *
 * Malformed entries (non-objects or a missing/blank tool name) are dropped.
 * Arguments are returned as text for a read-only `<pre>`: objects are pretty
 * printed, string payloads (the extractor stores clipped, unparsable JSON as a
 * string) are shown as-is. Text longer than `SKILL_ARGUMENT_MAX` is clipped and
 * flagged so the caller can render a "preview clipped" note. The extractor
 * already redacted credentials; this helper never recovers raw values.
 */
export function skillStepRows(steps) {
  const list = Array.isArray(steps) ? steps : [];
  const rows = [];
  for (const step of list) {
    if (!step || typeof step !== "object" || Array.isArray(step)) continue;
    const tool = typeof step.tool === "string" ? step.tool.trim() : "";
    if (!tool) continue;
    const risk = typeof step.risk === "string" ? step.risk.trim().toUpperCase() : "";
    const summary = typeof step.summary === "string" ? step.summary.trim() : "";
    const rawArguments =
      typeof step.arguments === "string" ? step.arguments : formatJson(step.arguments);
    const clipped = rawArguments.length > SKILL_ARGUMENT_MAX;
    rows.push({
      index: rows.length + 1,
      tool,
      risk: risk || null,
      approved:
        step.approved === true ? true : step.approved === false ? false : null,
      summary,
      argumentsText: clipped
        ? `${rawArguments.slice(0, SKILL_ARGUMENT_MAX - 1)}…`
        : rawArguments,
      clipped,
    });
  }
  return rows;
}

/**
 * Feedback capture choices surfaced on the task screen.
 *
 * `correction`, `remember` and `forget` open a comment dialog; `up`/`down` are
 * one-tap signals. Nothing here mutates policy or memory.
 */
export const FEEDBACK_KINDS = Object.freeze([
  Object.freeze({
    value: "up",
    icon: "👍",
    label: "Good",
    hint: "This outcome worked",
    requiresComment: false,
  }),
  Object.freeze({
    value: "down",
    icon: "👎",
    label: "Bad",
    hint: "This outcome missed",
    requiresComment: false,
  }),
  Object.freeze({
    value: "correction",
    icon: "✏️",
    label: "Correct",
    hint: "What should have happened instead?",
    requiresComment: true,
  }),
  Object.freeze({
    value: "remember",
    icon: "📌",
    label: "Remember this",
    hint: "What should SBOT remember next time?",
    requiresComment: true,
  }),
  Object.freeze({
    value: "forget",
    icon: "🚫",
    label: "Don't do this again",
    hint: "What should SBOT stop doing?",
    requiresComment: true,
  }),
]);

export const FEEDBACK_KIND_KEYS = Object.freeze(FEEDBACK_KINDS.map((kind) => kind.value));

const FEEDBACK_KIND_BY_VALUE = new Map(
  FEEDBACK_KINDS.map((kind) => [kind.value, kind]),
);

/** Look up a feedback choice; unknown values degrade to a safe label. */
export function feedbackKindView(value) {
  const key = String(value ?? "");
  return (
    FEEDBACK_KIND_BY_VALUE.get(key) || {
      value: key || "unknown",
      icon: "•",
      label: key || "Unknown",
      hint: "",
      requiresComment: false,
    }
  );
}

export function feedbackKindLabel(value) {
  return feedbackKindView(value).label;
}

const FEEDBACK_STATE_LABELS = Object.freeze({
  new: "New",
  linked: "Linked",
  processed: "Processed",
  dismissed: "Dismissed",
});

export function feedbackStateLabel(value) {
  const key = String(value ?? "");
  return FEEDBACK_STATE_LABELS[key] || (key || "Unknown");
}

/**
 * Kinds that `feedback.process` can turn into a candidate memory. Ratings are
 * inert signals and are not actionable.
 */
export const FEEDBACK_CANDIDATE_KINDS = Object.freeze([
  "correction",
  "remember",
  "forget",
]);

/** Whether a feedback kind produces a memory candidate for review. */
export function feedbackCreatesCandidate(value) {
  return FEEDBACK_CANDIDATE_KINDS.includes(String(value ?? ""));
}

/** Notice text shown after processing; candidates never take effect silently. */
export function feedbackCandidateNotice(candidateId) {
  const id = String(candidateId ?? "").trim();
  return id
    ? `Candidate ${id} created. Review in Memory before it takes effect.`
    : "Candidate created. Review in Memory before it takes effect.";
}

/**
 * Followable surfaces. Subscriptions never poll these providers; the label is
 * only used to render the kind badge and create form.
 */
export const SUBSCRIPTION_KINDS = Object.freeze([
  Object.freeze({ value: "thread", label: "Thread", hint: "A chat or work thread" }),
  Object.freeze({ value: "pr", label: "PR", hint: "A pull request" }),
  Object.freeze({
    value: "email_thread",
    label: "Email thread",
    hint: "A mail conversation",
  }),
  Object.freeze({
    value: "group_topic",
    label: "Group topic",
    hint: "A group chat topic",
  }),
]);

export const SUBSCRIPTION_KIND_KEYS = Object.freeze(
  SUBSCRIPTION_KINDS.map((kind) => kind.value),
);

const SUBSCRIPTION_KIND_BY_VALUE = new Map(
  SUBSCRIPTION_KINDS.map((kind) => [kind.value, kind]),
);

const SUBSCRIPTION_STATE_LABELS = Object.freeze({
  active: "Active",
  muted: "Muted",
  archived: "Archived",
});

/** Look up a subscription kind; unknown values degrade to a safe label. */
export function subscriptionKindView(value) {
  const key = String(value ?? "").trim();
  return (
    SUBSCRIPTION_KIND_BY_VALUE.get(key) || {
      value: key || "unknown",
      label: key || "Unknown",
      hint: "",
    }
  );
}

export function subscriptionKindLabel(value) {
  return subscriptionKindView(value).label;
}

export function subscriptionStateLabel(value) {
  const key = String(value ?? "").trim();
  return SUBSCRIPTION_STATE_LABELS[key] || (key || "Unknown");
}

export const PROJECT_STATUSES = Object.freeze(["active", "archived"]);
export const PROJECT_AUTONOMY_LEVELS = Object.freeze(["L0", "L1", "L2", "L3", "L4"]);
export const PROJECT_RISK_LEVELS = Object.freeze(["R0", "R1", "R2", "R3"]);
export const PROJECT_NAME_MAX = 200;
export const PROJECT_GOAL_MAX = 8000;
export const PROJECT_MEMBERS_MAX = 100;

const PROJECT_STATUS_LABELS = Object.freeze({
  active: "Active",
  archived: "Archived",
});

export function projectStatusLabel(value) {
  const key = String(value ?? "").trim().toLowerCase();
  return PROJECT_STATUS_LABELS[key] || (key || "Unknown");
}

/**
 * Human summary of the defaults a project policy applies to tasks that omit
 * autonomy or risk. Empty policy reads as "No defaults".
 */
export function projectPolicySummary(policy) {
  const input = policy && typeof policy === "object" ? policy : {};
  const parts = [];
  const autonomy = String(input.autonomy ?? "").trim();
  if (autonomy) parts.push(`autonomy ${autonomy}`);
  const risk = String(input.risk_ceiling ?? "").trim();
  if (risk) parts.push(`risk ${risk}`);
  const memory = String(input.memory_scope ?? "").trim();
  if (memory) parts.push(`memory ${memory}`);
  return parts.length ? parts.join(" · ") : "No defaults";
}

/** Keep only well-formed projects matching `status` (`all` keeps everything). */
export function filterProjects(items, status = "all") {
  const list = Array.isArray(items) ? items : [];
  const wanted = String(status ?? "all").trim().toLowerCase();
  return list.filter((item) => {
    if (!item || typeof item !== "object") return false;
    if (typeof item.id !== "string" || !item.id.trim()) return false;
    if (wanted === "all") return true;
    return String(item.status ?? "").trim().toLowerCase() === wanted;
  });
}

/** Validate the project create form before sending it. */
export function validateProjectDraft(draft = {}) {
  const input = draft && typeof draft === "object" ? draft : {};
  const name = String(input.name ?? "").trim();
  if (!name) return "Project name is required.";
  if (name.length > PROJECT_NAME_MAX) {
    return `Project name must be ${PROJECT_NAME_MAX} characters or fewer.`;
  }
  const goal = String(input.goal ?? "").trim();
  if (goal.length > PROJECT_GOAL_MAX) {
    return `Goal must be ${PROJECT_GOAL_MAX} characters or fewer.`;
  }
  const autonomy = String(input.autonomy ?? "").trim();
  if (autonomy && !PROJECT_AUTONOMY_LEVELS.includes(autonomy)) {
    return "Autonomy must be L0-L4.";
  }
  const risk = String(input.risk_ceiling ?? "").trim();
  if (risk && !PROJECT_RISK_LEVELS.includes(risk)) {
    return "Risk ceiling must be R0-R3.";
  }
  const memory = String(input.memory_scope ?? "").trim();
  if (memory.length > 64) return "Memory scope must be 64 characters or fewer.";
  const members = Array.isArray(input.members) ? input.members : [];
  if (members.length > PROJECT_MEMBERS_MAX) {
    return `A project can have at most ${PROJECT_MEMBERS_MAX} members.`;
  }
  return null;
}

/** Parse a comma/newline separated member list into unique user ids. */
export function parseProjectMembers(value) {
  const text = Array.isArray(value) ? value.join(",") : String(value ?? "");
  const out = [];
  for (const part of text.split(/[,;\n]+/)) {
    const member = part.trim();
    if (member && !out.includes(member)) out.push(member);
  }
  return out;
}

/** Render a member list back into the comma-separated editor input. */
export function formatProjectMembers(value) {
  return parseProjectMembers(value).join(", ");
}

/**
 * Normalize the item attribution returned by `projects.overview` (or a plain
 * `projects.get` item list) into the five documented groups. `items_by_kind`
 * is the primary source; `items` fills gaps and keeps the helper useful for
 * older daemons that only return raw rows. Unknown kinds, empty ids and
 * duplicates are dropped without throwing.
 */
export function projectItemGroups(overview) {
  const source = isObject(overview) ? overview : {};
  const byKind = isObject(source.items_by_kind)
    ? source.items_by_kind
    : isObject(source.itemsByKind)
      ? source.itemsByKind
      : {};
  const groups = {
    task: [],
    artifact: [],
    decision: [],
    thread: [],
    context_pack: [],
  };
  const push = (kind, value) => {
    if (!Array.isArray(groups[kind])) return;
    if (typeof value !== "string") return;
    const id = value.trim();
    if (!id || groups[kind].includes(id)) return;
    groups[kind].push(id);
  };
  for (const kind of Object.keys(groups)) {
    const list = Array.isArray(byKind[kind]) ? byKind[kind] : [];
    for (const id of list) push(kind, id);
  }
  const items = Array.isArray(source.items) ? source.items : [];
  for (const item of items) {
    if (!isObject(item)) continue;
    push(String(item.kind ?? "").trim(), item.item_id);
  }
  return groups;
}

/**
 * Stat-row cells for the project cockpit. Counts come from the same normalized
 * groups rendered by the sections so a missing overview group can never show a
 * number that disagrees with its list.
 */
export function projectOverviewStats(overview) {
  const source = isObject(overview) ? overview : {};
  const groups = projectItemGroups(source);
  const tasks = Array.isArray(source.tasks) ? source.tasks : [];
  const taskCount = tasks.filter(
    (task) => isObject(task) && typeof task.id === "string" && task.id.trim() !== "",
  ).length;
  const memories = Array.isArray(source.memories) ? source.memories : [];
  const memoryCount = memories.filter(
    (memory) => isObject(memory) && typeof memory.id === "string" && memory.id.trim() !== "",
  ).length;
  return [
    { key: "tasks", label: "Tasks", value: taskCount, hint: "latest loaded" },
    { key: "artifacts", label: "Deliverables", value: groups.artifact.length, hint: "artifact ids" },
    { key: "decisions", label: "Decisions", value: groups.decision.length, hint: "approval ids" },
    { key: "threads", label: "Threads", value: groups.thread.length, hint: "thread ids" },
    {
      key: "context_packs",
      label: "Context packs",
      value: groups.context_pack.length,
      hint: "pack ids",
    },
    { key: "memories", label: "Project memories", value: memoryCount, hint: "project scope" },
  ];
}

/**
 * Aggregate card values for the project list. The list RPC has no per-project
 * counts, so this intentionally summarizes only fields already present and
 * never triggers a per-project overview request (no N+1).
 */
export function projectListSummary(items) {
  const rows = filterProjects(items, "all");
  let active = 0;
  let archived = 0;
  let members = 0;
  let withDefaults = 0;
  for (const row of rows) {
    const status = String(row.status ?? "active").trim().toLowerCase();
    if (status === "archived") archived += 1;
    else active += 1;
    if (Array.isArray(row.members)) {
      members += row.members.filter(
        (member) => typeof member === "string" && member.trim() !== "",
      ).length;
    }
    if (projectPolicySummary(row.policy) !== "No defaults") withDefaults += 1;
  }
  return { total: rows.length, active, archived, members, withDefaults };
}

/**
 * Keep only well-formed subscription views matching `state` (`all` keeps
 * everything). Rows without an id are ignored so corrupted responses cannot
 * create duplicate action targets.
 */
export function filterSubscriptions(items, state = "all") {
  const list = Array.isArray(items) ? items : [];
  const wanted = String(state ?? "all").trim().toLowerCase();
  return list.filter((item) => {
    if (!item || typeof item !== "object") return false;
    if (typeof item.id !== "string" || !item.id.trim()) return false;
    if (wanted === "all") return true;
    return String(item.state ?? "").trim().toLowerCase() === wanted;
  });
}

/**
 * Validate the create form before sending it. Returns an error string or null.
 * The daemon enforces the same limits; this is only fast local feedback.
 */
export function validateSubscriptionDraft(draft = {}) {
  const input = draft && typeof draft === "object" ? draft : {};
  const kind = String(input.kind ?? "").trim();
  if (!SUBSCRIPTION_KIND_KEYS.includes(kind)) return "Choose a subscription kind.";
  const target = String(input.target ?? "").trim();
  if (!target) return "Enter a target key.";
  if (target.length > 2048) return "Target must be 2048 characters or fewer.";
  const label = String(input.label ?? "").trim();
  if (label.length > 200) return "Label must be 200 characters or fewer.";
  const thread = String(input.thread_id ?? "").trim();
  if (thread && !/^th_[0-9a-hjkmnp-tv-z]{26}$/i.test(thread)) {
    return "Thread id must look like th_ followed by 26 characters.";
  }
  return null;
}

/**
 * Aggregate the task section of a thread detail view.
 *
 * Only rows with a non-empty id are counted, so a malformed response cannot
 * inflate the header. Active means any non-terminal state; the latest label
 * uses task creation time (ended tasks keep their created_at).
 */
export function threadTaskSummary(tasks, now = Date.now()) {
  const list = Array.isArray(tasks)
    ? tasks.filter(
        (task) =>
          task && typeof task === "object" && typeof task.id === "string" && task.id.trim() !== "",
      )
    : [];
  let active = 0;
  let terminal = 0;
  let latest = null;
  for (const task of list) {
    if (isTerminalTaskState(task.state)) terminal += 1;
    else active += 1;
    const created = toTime(task.created_at);
    if (created !== null && (latest === null || created > latest)) latest = created;
  }
  return {
    total: list.length,
    active,
    terminal,
    latestLabel: latest === null ? "No tasks" : formatRelativeTime(latest, now),
  };
}

/**
 * Format one thread trigger for a chronological list.
 *
 * Trigger text is untrusted and already clipped by the server (500 chars);
 * this helper applies a smaller display limit and reports clipping either from
 * the server flag or from the local limit so the UI can label the excerpt.
 */
export function threadTriggerPreview(trigger, maxChars = 240, now = Date.now()) {
  const source = trigger && typeof trigger === "object" ? trigger : {};
  const text = String(source.text ?? "");
  const limit = Math.max(1, Math.min(500, Math.trunc(asNumber(maxChars) ?? 240)));
  const clipped = source.clipped === true || text.length > limit;
  const excerpt = text === "" ? "(no text content)" : truncate(text, limit);
  const actor =
    typeof source.actor === "string" && source.actor.trim() !== ""
      ? source.actor.trim()
      : "unknown actor";
  return {
    actor,
    externalId: typeof source.external_id === "string" ? source.external_id : "",
    receivedAt: source.received_at ?? null,
    timeLabel: formatRelativeTime(source.received_at, now),
    excerpt,
    clipped,
  };
}

/**
 * Channel kinds accepted by a watch condition. The order mirrors the backend
 * `ChannelKind` wire values so the form and `watches.test` stay in sync.
 */
export const WATCH_CHANNEL_KINDS = Object.freeze([
  Object.freeze({ value: "cli", label: "CLI" }),
  Object.freeze({ value: "feishu", label: "Feishu" }),
  Object.freeze({ value: "email", label: "Email" }),
  Object.freeze({ value: "webhook", label: "Webhook" }),
  Object.freeze({ value: "timer", label: "Timer" }),
  Object.freeze({ value: "web", label: "Web" }),
  Object.freeze({ value: "github", label: "GitHub" }),
]);

/** Watch actions; hints explain the side effect without implying NL support. */
export const WATCH_ACTIONS = Object.freeze([
  Object.freeze({
    value: "notify",
    label: "Notify",
    hint: "Create an inbox notification while normal routing continues.",
  }),
  Object.freeze({
    value: "auto_task",
    label: "Auto task",
    hint: "Create a task and skip thread-direct and router routing.",
  }),
  Object.freeze({
    value: "ignore",
    label: "Ignore",
    hint: "Record the hit and drop the trigger without routing.",
  }),
]);

const WATCH_CHANNEL_LABELS = Object.freeze(
  Object.fromEntries(WATCH_CHANNEL_KINDS.map((kind) => [kind.value, kind.label])),
);

const WATCH_ACTION_LABELS = Object.freeze(
  Object.fromEntries(WATCH_ACTIONS.map((action) => [action.value, action.label])),
);

const WATCH_HIT_LABELS = Object.freeze({
  notified: "Notified",
  task_created: "Task created",
  ignored: "Ignored",
  suppressed: "Suppressed",
});

/** Operator verdicts accepted by `watches.hit_feedback`. */
export const WATCH_HIT_FEEDBACKS = Object.freeze([
  Object.freeze({ value: "useful", label: "Useful" }),
  Object.freeze({ value: "false_positive", label: "False positive" }),
]);

const WATCH_FEEDBACK_LABELS = Object.freeze(
  Object.fromEntries(WATCH_HIT_FEEDBACKS.map((option) => [option.value, option.label])),
);

function watchList(values) {
  if (!Array.isArray(values)) return [];
  const out = [];
  for (const raw of values) {
    if (typeof raw !== "string") continue;
    const value = raw.trim();
    if (!value || out.includes(value)) continue;
    out.push(value);
  }
  return out;
}

function watchOwnLabel(table, key) {
  return Object.prototype.hasOwnProperty.call(table, key) ? table[key] : null;
}

/**
 * One-line explanation of a watch condition.
 *
 * Empty filter lists mean "any", keywords are shown quoted, and the case
 * sensitivity is only mentioned when a keyword filter is present. Malformed
 * responses degrade to the empty ("any") summary instead of throwing.
 */
export function watchConditionSummary(condition) {
  const source =
    condition && typeof condition === "object" && !Array.isArray(condition) ? condition : {};
  const channelLabels = [];
  for (const kind of watchList(source.channel_kinds)) {
    const label = watchOwnLabel(WATCH_CHANNEL_LABELS, kind.toLowerCase()) || kind;
    if (!channelLabels.includes(label)) channelLabels.push(label);
  }
  const actors = watchList(source.actors);
  const keywordsAll = watchList(source.keywords_all);
  const keywordsAny = watchList(source.keywords_any);
  const quoted = (terms) => terms.map((term) => `"${term}"`).join(", ");
  const parts = [
    channelLabels.length ? `channels: ${channelLabels.join(", ")}` : "any channel",
    actors.length ? `actors: ${actors.join(", ")}` : "any actor",
  ];
  if (keywordsAll.length) parts.push(`all: ${quoted(keywordsAll)}`);
  if (keywordsAny.length) parts.push(`any: ${quoted(keywordsAny)}`);
  if (!keywordsAll.length && !keywordsAny.length) parts.push("any text");
  if (keywordsAll.length || keywordsAny.length) {
    parts.push(source.case_insensitive === false ? "case-sensitive" : "case-insensitive");
  }
  return parts.join(" · ");
}

/** Human label for `watch.action`; unknown wire values pass through. */
export function watchActionLabel(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return "Unknown";
  return watchOwnLabel(WATCH_ACTION_LABELS, raw.toLowerCase()) || raw;
}

/** Human label for `watch_hits.outcome`; unknown wire values pass through. */
export function watchHitLabel(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return "Unknown";
  return watchOwnLabel(WATCH_HIT_LABELS, raw.toLowerCase()) || raw;
}

/** Human label for `watch_hits.feedback`; unrated hits return `null`. */
export function watchFeedbackLabel(value) {
  const raw = String(value ?? "").trim();
  if (!raw) return null;
  return watchOwnLabel(WATCH_FEEDBACK_LABELS, raw.toLowerCase()) || raw;
}

/**
 * Summarize a `task.stop_all` result for the inline status/toast.
 * @param {{stopped?: string[], failed?: {task_id?: string, error?: string}[]}} result
 */
export function stopAllSummary(result) {
  const stopped = Array.isArray(result?.stopped) ? result.stopped.length : 0;
  const failed = Array.isArray(result?.failed) ? result.failed.length : 0;
  if (!stopped && !failed) {
    return { stopped, failed, text: "No running tasks to stop." };
  }
  const stoppedText = `stopped ${stopped} task${stopped === 1 ? "" : "s"}`;
  const failedText = failed ? `, ${failed} failed` : "";
  return {
    stopped,
    failed,
    text: `${stoppedText.charAt(0).toUpperCase()}${stoppedText.slice(1)}${failedText}.`,
  };
}

/** Suggested local destination for a task export; the user can edit it. */
export function suggestTaskExportPath(taskId, format) {
  const safe = String(taskId ?? "")
    .trim()
    .replace(/[^A-Za-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "task";
  const extension = String(format ?? "").toLowerCase() === "json" ? "json" : "md";
  return `~/sbot-task-${safe}.${extension}`;
}

/**
 * Group report citation labels across runs, counting how many runs cited each
 * label while preserving first-seen order.
 */
export function groupReportCitations(items) {
  const groups = new Map();
  for (const item of Array.isArray(items) ? items : []) {
    const citations = Array.isArray(item?.report?.citations)
      ? item.report.citations
      : Array.isArray(item?.citations)
        ? item.citations
        : [];
    const seen = new Set();
    for (const raw of citations) {
      if (typeof raw !== "string") continue;
      const label = raw.trim();
      if (!label || seen.has(label)) continue;
      seen.add(label);
      const entry = groups.get(label) || { label, count: 0 };
      entry.count += 1;
      groups.set(label, entry);
    }
  }
  return Array.from(groups.values());
}

/** Label helpers for one row in the memory version history. */
export function memoryVersionSummary(version, now = Date.now()) {
  const number = Math.trunc(asNumber(version?.version) ?? 0);
  const label = number > 0 ? `v${number}` : "v?";
  const title =
    typeof version?.title === "string" && version.title.trim() !== ""
      ? version.title.trim()
      : String(version?.id || "Untitled memory");
  const editedBy =
    typeof version?.edited_by === "string" && version.edited_by.trim() !== ""
      ? version.edited_by.trim()
      : "unknown";
  const state = String(version?.state || "unknown");
  return {
    label,
    title,
    editedBy,
    state,
    meta: `${editedBy} · ${formatRelativeTime(version?.created_at, now)}`,
  };
}

/** Normalize a context-pack source kind to the three wire values. */
export function normalizeContextSourceKind(value) {
  const kind = String(value ?? "").trim().toLowerCase();
  return kind === "folder" || kind === "url" ? kind : "file";
}

/** Validate one context source before sending it to the daemon. */
export function validateContextSourceDraft(kind, uri) {
  const value = String(uri ?? "").trim();
  if (!value) return "Enter a source path or URL.";
  if (normalizeContextSourceKind(kind) === "url") {
    let url;
    try {
      url = new URL(value);
    } catch {
      return "Enter a valid HTTP(S) URL.";
    }
    if (url.protocol !== "http:" && url.protocol !== "https:") {
      return "Only http(s) URLs are allowed.";
    }
    if (!url.hostname) return "The URL needs a host.";
    if (url.username || url.password) return "URL credentials are not allowed.";
    return null;
  }
  if (value.startsWith("/") || value.startsWith("\\")) {
    return "File and folder sources must be workspace-relative.";
  }
  if (value.includes("\\")) return "Use forward slashes in workspace-relative paths.";
  if (value.split("/").includes("..")) return "Parent-directory segments are not allowed.";
  return null;
}

/**
 * Turn repeated source rows from the form into `ContextSource` wire objects.
 * Completely blank rows are ignored; labelled rows without a URI are errors.
 */
export function parseContextSourceRows(rows) {
  const sources = [];
  const errors = [];
  if (!Array.isArray(rows)) {
    return { sources, errors: ["Sources must be a list."], ok: false };
  }
  rows.forEach((row, index) => {
    const uri = String(row?.uri ?? "").trim();
    const label = String(row?.label ?? "").trim();
    if (!uri) {
      if (label) errors.push(`Source ${index + 1}: enter a URI.`);
      return;
    }
    const kind = normalizeContextSourceKind(row?.kind);
    const problem = validateContextSourceDraft(kind, uri);
    if (problem) {
      errors.push(`Source ${index + 1}: ${problem}`);
      return;
    }
    sources.push(label ? { kind, uri, label } : { kind, uri });
  });
  return { sources, errors, ok: errors.length === 0 };
}

/** Counts used by the context-pack list ("2 files · 1 URL"). */
export function contextPackSourceCounts(pack) {
  const counts = { file: 0, folder: 0, url: 0, total: 0 };
  for (const source of Array.isArray(pack?.sources) ? pack.sources : []) {
    counts[normalizeContextSourceKind(source?.kind)] += 1;
    counts.total += 1;
  }
  return counts;
}

/** Confirmation copy shown before a diagnostics bundle leaves the form. */
export function diagnosticsConfirmOptions() {
  return {
    title: "Export diagnostics bundle?",
    body: "The bundle is redacted (tokens and secrets are removed), but it may still contain local metadata such as task titles, counts and paths. Review it before sharing it with anyone.",
    confirmLabel: "Export bundle",
    requireCheckbox:
      "I understand the bundle may contain local metadata and will review it before sharing.",
  };
}

/**
 * Purge stays disabled until the operator types the exact workspace name
 * (case-sensitive) and checks the second confirmation box.
 */
export function workspacePurgeReady(workspaceName, typedName, confirmed) {
  if (confirmed !== true) return false;
  const expected = typeof workspaceName === "string" ? workspaceName : "";
  return expected.length > 0 && typedName === expected;
}

function countLabel(value) {
  const n = Number(value);
  return Number.isFinite(n) && n >= 0 ? Math.trunc(n) : 0;
}

/** Counts-only summary of a `workspace.purge` report for the Settings UI. */
export function workspacePurgeSummary(report) {
  const counts = [
    ["tasks", countLabel(report?.tasks)],
    ["runs", countLabel(report?.runs)],
    ["approvals", countLabel(report?.approvals)],
    ["artifacts", countLabel(report?.artifacts)],
    ["receipts", countLabel(report?.receipts)],
    ["memories", countLabel(report?.memories)],
    ["context packs", countLabel(report?.context_packs)],
    ["channels", countLabel(report?.channels)],
    ["devices", countLabel(report?.devices)],
    ["events", countLabel(report?.events)],
    ["audit entries", countLabel(report?.audit_entries)],
  ]
    .filter(([, value]) => value > 0)
    .map(([label, value]) => `${value} ${label}`);
  const name = String(report?.name || "workspace");
  const detail = counts.length ? counts.join(", ") : "nothing to delete";
  const fresh = report?.new_default_workspace
    ? ` A new empty default workspace ${report.new_default_workspace} was created.`
    : "";
  return `Purged ${name}: ${detail}.${fresh}`;
}

/** Counts-only summary of a `workspace.export` result for the Settings UI. */
export function workspaceExportSummary(result) {
  const counts = [
    ["tasks", countLabel(result?.counts?.tasks)],
    ["runs", countLabel(result?.counts?.runs)],
    ["approvals", countLabel(result?.counts?.approvals)],
    ["artifacts", countLabel(result?.counts?.artifacts)],
    ["receipts", countLabel(result?.counts?.receipts)],
    ["memories", countLabel(result?.counts?.memories)],
    ["context packs", countLabel(result?.counts?.context_packs)],
    ["channels", countLabel(result?.counts?.channels)],
    ["threads", countLabel(result?.counts?.threads)],
    ["triggers", countLabel(result?.counts?.triggers)],
  ]
    .filter(([, value]) => value > 0)
    .map(([label, value]) => `${value} ${label}`);
  const detail = counts.length ? counts.join(", ") : "no rows";
  return `Wrote ${countLabel(result?.bytes)} bytes to ${result?.path || "the export path"}: ${detail}.`;
}

/** Human-readable byte count for storage health facts. */
export function formatBytes(value) {
  const n = asNumber(value);
  if (n === null || n < 0) return "—";
  if (n < 1024) return `${Math.round(n)} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let size = n / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size.toFixed(size < 10 ? 1 : 0)} ${units[unit]}`;
}

const DEFAULT_MODEL_DATA_POLICY =
  "Only task input, selected context/memory and tool results needed for a run are sent to the configured model provider; no background file uploads.";

const DEFAULT_RETENTION_DAYS = 30;

/** Normalize `privacy.status` into labels the Settings screen can render. */
export function privacyStatusView(status) {
  const source = status && typeof status === "object" ? status : {};
  const rawDays = asNumber(source.data_retention_days);
  const retentionDays =
    rawDays === null ? DEFAULT_RETENTION_DAYS : Math.max(0, Math.trunc(rawDays));
  const retentionLabel =
    retentionDays === 0
      ? "disabled (no scheduled cleanup)"
      : retentionDays === 1
        ? "1 day"
        : `${retentionDays} days`;
  const asList = (value) =>
    Array.isArray(value) ? value.map((item) => String(item)).filter(Boolean) : [];
  return {
    localFirst: source.local_first === true,
    telemetry: asString(source.telemetry) || "disabled",
    telemetryOptInRequired: source.telemetry_opt_in_required === true,
    telemetryLabel:
      source.telemetry === "disabled"
        ? "Disabled · no telemetry code ships · opt-in required"
        : `${asString(source.telemetry) || "unknown"} · opt-in required`,
    diagnosticsRedacted: source.diagnostics_redacted === true,
    diagnosticsConfirmation: source.diagnostics_confirmation === true,
    diagnosticsLabel: `${source.diagnostics_redacted === true ? "Redacted" : "Not redacted"} · ${
      source.diagnostics_confirmation === true ? "confirmation required" : "no confirmation"
    }`,
    retentionDays,
    retentionLabel,
    modelDataPolicy: asString(source.model_data_policy) || DEFAULT_MODEL_DATA_POLICY,
    exportTargets: asList(source.export_targets),
    deleteTargets: asList(source.delete_targets),
  };
}

const DEFAULT_DEVICE_STALE_SECS = 90;

/** Normalize `health.status` into labels the Health screen can render. */
export function healthStatusView(status) {
  const source = status && typeof status === "object" ? status : {};
  const server = source.server && typeof source.server === "object" ? source.server : {};
  const devices = source.devices && typeof source.devices === "object" ? source.devices : {};
  const watchdog = source.watchdog && typeof source.watchdog === "object" ? source.watchdog : {};
  const storage = source.storage && typeof source.storage === "object" ? source.storage : {};
  const pairing = source.pairing && typeof source.pairing === "object" ? source.pairing : {};
  const count = (value) => {
    const n = asNumber(value);
    return n === null ? 0 : Math.max(0, Math.trunc(n));
  };
  const list = (value) => (Array.isArray(value) ? value : []);
  const uptimeSecs = count(server.uptime_secs);
  const tunnelMode = asString(server.tunnel_mode) || "off";
  const tunnelDemo = server.tunnel_demo_only === true || tunnelMode === "quick";
  const controller =
    pairing.controller && typeof pairing.controller === "object" ? pairing.controller : null;
  const controllerName = controller ? asString(controller.name) || "controller" : "local";
  const deviceCounts = {
    total: count(devices.total),
    online: count(devices.online),
    offline: count(devices.offline),
    stale: count(devices.stale),
    revoked: count(devices.revoked),
  };
  return {
    generatedAt: asString(source.generated_at) || null,
    uptimeLabel: formatDuration(uptimeSecs * 1000),
    version: asString(server.version) || "—",
    tlsLabel: server.tls === true ? "enabled" : "disabled",
    tunnelLabel: `${tunnelMode}${tunnelDemo ? " (demo-only)" : ""}`,
    tunnelDemo,
    modelLabel: asString(server.model_name) || "not configured",
    providers: list(source.providers).map((role) => ({
      role: String(role?.role || "unknown"),
      model: asString(role?.model) || "not configured",
    })),
    channels: list(source.channels).map((channel) => ({
      id: String(channel?.id || ""),
      kind: String(channel?.kind || "unknown"),
      name: asString(channel?.name) || String(channel?.kind || "channel"),
      enabled: channel?.enabled === true,
      status: String(channel?.status || (channel?.enabled === true ? "enabled" : "disabled")),
    })),
    deviceCounts,
    deviceSummary: `${deviceCounts.total} total · ${deviceCounts.online} online · ${deviceCounts.offline} offline · ${deviceCounts.stale} stale`,
    deviceItems: list(devices.devices).map((device) => ({
      id: String(device?.id || ""),
      name: asString(device?.name) || "device",
      status: String(device?.status || "unknown"),
      lastSeenAt: asString(device?.last_seen_at) || null,
      capabilities: list(device?.capabilities).map((capability) => String(capability)),
    })),
    staleAfterSecs: DEFAULT_DEVICE_STALE_SECS,
    watchdogRunning: watchdog.running === true,
    watchdogLabel: watchdog.running === true ? "running" : "stopped",
    watchdogLastTick: asString(watchdog.last_tick_at) || null,
    activeRuns: count(watchdog.active_runs),
    alertCount: count(watchdog.alerts),
    storageOk: storage.integrity_ok === true,
    storageLabel: storage.integrity_ok === true ? "ok" : "needs attention",
    foreignKeyViolations: count(storage.foreign_key_violations),
    dbBytes: asNumber(storage.db_bytes),
    dbBytesLabel: formatBytes(storage.db_bytes),
    dataDir: asString(storage.data_dir) || "—",
    workspaceRoot: asString(storage.workspace_root) || "—",
    pairingRole: String(pairing.role || "unknown"),
    pairingController: controllerName,
    pairingViewers: count(pairing.viewers),
    pairingStale: pairing.stale === true,
    warnings: list(source.warnings).map((warning) => String(warning)),
  };
}

/** Roles the Operations overview renders in a stable order. */
export const OPS_PROVIDER_ROLES = Object.freeze([
  "default",
  "worker",
  "router",
  "utility",
  "judge",
]);

function opsPercentLabel(value) {
  const n = asNumber(value);
  if (n === null) return "—";
  return `${n >= 100 ? n.toFixed(0) : n.toFixed(1)}%`;
}

function opsMicros(value) {
  const n = asNumber(value);
  return n === null ? null : Math.max(0, Math.trunc(n));
}

function opsBudgetLimit(value) {
  const n = asNumber(value);
  return n === null || n <= 0 ? null : Math.trunc(n);
}

/**
 * Normalize `cost.summary` into compact labels for the Operations overview.
 * Percentages are relative to the configured daily/monthly limits and may
 * exceed 100; unset limits render as "unset" or "—".
 */
export function opsBudgetView(summary) {
  const source = summary && typeof summary === "object" ? summary : {};
  const budget = source.budget && typeof source.budget === "object" ? source.budget : {};
  const totalMicros = opsMicros(source.total_micros);
  const todayMicros = opsMicros(budget.today_micros);
  const monthMicros = opsMicros(budget.month_micros);
  const dailyLimitMicros = opsBudgetLimit(budget.daily_micros);
  const monthlyLimitMicros = opsBudgetLimit(budget.monthly_micros);
  const dailyPercent = budgetPercent(todayMicros, dailyLimitMicros);
  const monthlyPercent = budgetPercent(monthMicros, monthlyLimitMicros);
  const rawThreshold = asNumber(budget.alert_at_percent);
  const alertAtPercent =
    rawThreshold !== null &&
    Number.isInteger(rawThreshold) &&
    rawThreshold >= 1 &&
    rawThreshold <= 100
      ? rawThreshold
      : 80;
  const alert = budget.alert === true;
  const dailyPercentLabel = opsPercentLabel(dailyPercent);
  const monthlyPercentLabel = opsPercentLabel(monthlyPercent);
  const budgetLabel = (used, limit, percentLabel) =>
    limit === null
      ? "unset"
      : `${percentLabel} · ${formatCost(used)} / ${formatCost(limit)}`;
  const reached = [];
  if (dailyPercent !== null && dailyPercent >= alertAtPercent) {
    reached.push(`daily ${dailyPercentLabel}`);
  }
  if (monthlyPercent !== null && monthlyPercent >= alertAtPercent) {
    reached.push(`monthly ${monthlyPercentLabel}`);
  }
  return {
    totalMicros,
    todayMicros,
    monthMicros,
    totalLabel: formatCost(totalMicros),
    todayLabel: formatCost(todayMicros),
    monthLabel: formatCost(monthMicros),
    dailyLimitMicros,
    monthlyLimitMicros,
    dailyPercent,
    monthlyPercent,
    dailyPercentLabel,
    monthlyPercentLabel,
    dailyBudgetLabel: budgetLabel(todayMicros, dailyLimitMicros, dailyPercentLabel),
    monthlyBudgetLabel: budgetLabel(monthMicros, monthlyLimitMicros, monthlyPercentLabel),
    alertAtPercent,
    alert,
    alertText: alert
      ? `Budget alert: ${
          reached.length ? reached.join(" and ") : "threshold reached"
        } of the configured budget (alert at ${alertAtPercent}%).`
      : null,
  };
}

/**
 * Order provider roles as default/worker/router/utility/judge, filling missing
 * roles with "not configured" so the overview always shows all five.
 */
export function opsProviderRows(providers) {
  const source = Array.isArray(providers) ? providers : [];
  const found = new Map();
  for (const row of source) {
    const role = typeof row?.role === "string" ? row.role.trim().toLowerCase() : "";
    if (!role) continue;
    found.set(role, asString(row?.model) || "not configured");
  }
  const rows = OPS_PROVIDER_ROLES.map((role) => ({
    role,
    model: found.has(role) ? found.get(role) : "not configured",
  }));
  for (const [role, model] of found) {
    if (!OPS_PROVIDER_ROLES.includes(role)) rows.push({ role, model });
  }
  return rows;
}

/** Normalize the newest watchdog alerts for the compact Operations list. */
export function opsWatchdogAlerts(watchdog, limit = 3) {
  const alerts = Array.isArray(watchdog?.alerts) ? watchdog.alerts : [];
  const rawLimit = asNumber(limit);
  const max = rawLimit === null ? 3 : Math.max(0, Math.trunc(rawLimit));
  return alerts
    .slice(Math.max(0, alerts.length - max))
    .reverse()
    .map((alert) => ({
      action: String(alert?.action || "alert").replace(/_/g, " "),
      reason: String(alert?.reason || "No reason recorded."),
      at: asString(alert?.at),
      taskId: asString(alert?.task_id),
      runId: asString(alert?.run_id),
    }));
}

/* ---------------------------------------------------------- context graph */

/**
 * Canonical display order and labels for chained-recall node kinds. The order
 * is also the tie-break order used by `groupGraphNodes`, so the graph renders
 * the same way for the same input on every client.
 */
export const GRAPH_NODE_KINDS = Object.freeze([
  Object.freeze({ kind: "task", label: "Task" }),
  Object.freeze({ kind: "run", label: "Run" }),
  Object.freeze({ kind: "thread", label: "Thread" }),
  Object.freeze({ kind: "trigger", label: "Trigger" }),
  Object.freeze({ kind: "artifact", label: "Artifact" }),
  Object.freeze({ kind: "approval", label: "Approval" }),
  Object.freeze({ kind: "memory", label: "Memory" }),
]);

const GRAPH_KIND_RANK = Object.freeze(
  Object.fromEntries(GRAPH_NODE_KINDS.map((entry, index) => [entry.kind, index])),
);

function compareText(a, b) {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

function graphKindRank(kind) {
  return Object.prototype.hasOwnProperty.call(GRAPH_KIND_RANK, kind)
    ? GRAPH_KIND_RANK[kind]
    : GRAPH_NODE_KINDS.length;
}

function normalizeGraphNode(node) {
  if (!node || typeof node !== "object" || Array.isArray(node)) return null;
  const id = asString(node.id)?.trim();
  const kind = asString(node.kind)?.trim().toLowerCase();
  if (!id || !kind) return null;
  const depth = asNumber(node.depth);
  if (depth === null || !Number.isInteger(depth) || depth < 0) return null;
  const title = asString(node.title)?.trim() || null;
  return { id, kind, title, depth };
}

function compareGraphNodes(a, b) {
  const rankDiff = graphKindRank(a.kind) - graphKindRank(b.kind);
  if (rankDiff !== 0) return rankDiff;
  const kindDiff = compareText(a.kind, b.kind);
  if (kindDiff !== 0) return kindDiff;
  return compareText(a.id, b.id);
}

/** Human label for a graph node kind, falling back to the raw kind. */
export function graphKindLabel(kind) {
  const key = asString(kind)?.trim().toLowerCase();
  if (!key) return "Node";
  const found = GRAPH_NODE_KINDS.find((entry) => entry.kind === key);
  return found ? found.label : key;
}

/** Preferred display label: title when present, otherwise the stable id. */
export function graphNodeLabel(node) {
  if (!node || typeof node !== "object" || Array.isArray(node)) return "";
  const title = asString(node.title)?.trim();
  if (title) return title;
  return asString(node.id)?.trim() || "";
}

/**
 * Validate and group chain nodes by depth.
 *
 * Malformed nodes (missing id/kind, non-integer or negative depth) are dropped,
 * duplicate ids keep their first occurrence, and each depth's nodes are ordered
 * by canonical kind then id. `countsByKind` only contains kinds that are
 * present, in canonical order followed by unknown kinds alphabetically.
 */
export function groupGraphNodes(nodes) {
  const source = Array.isArray(nodes) ? nodes : [];
  const byId = new Map();
  for (const raw of source) {
    const node = normalizeGraphNode(raw);
    if (!node || byId.has(node.id)) continue;
    byId.set(node.id, node);
  }
  const sorted = [...byId.values()].sort(compareGraphNodes);
  const byDepth = new Map();
  const countsByKind = new Map();
  for (const node of sorted) {
    if (!byDepth.has(node.depth)) byDepth.set(node.depth, []);
    byDepth.get(node.depth).push(node);
    countsByKind.set(node.kind, (countsByKind.get(node.kind) || 0) + 1);
  }
  const depths = [...byDepth.entries()]
    .sort((a, b) => a[0] - b[0])
    .map(([depth, group]) => ({ depth, nodes: group }));
  const orderedCounts = {};
  for (const entry of GRAPH_NODE_KINDS) {
    if (countsByKind.has(entry.kind)) orderedCounts[entry.kind] = countsByKind.get(entry.kind);
  }
  const unknownKinds = [...countsByKind.keys()]
    .filter((kind) => !Object.prototype.hasOwnProperty.call(GRAPH_KIND_RANK, kind))
    .sort(compareText);
  for (const kind of unknownKinds) {
    Object.defineProperty(orderedCounts, kind, {
      value: countsByKind.get(kind),
      enumerable: true,
      configurable: true,
      writable: true,
    });
  }
  return { depths, countsByKind: orderedCounts };
}

/**
 * Validate and dedupe chain edges. Edges missing `from`, `to` or `relation`
 * are dropped; duplicates are collapsed by (from, to, relation). The result is
 * sorted by from, relation, then to so the table is stable.
 */
export function graphEdges(edges) {
  const source = Array.isArray(edges) ? edges : [];
  const seen = new Set();
  const result = [];
  for (const raw of source) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) continue;
    const from = asString(raw.from)?.trim();
    const to = asString(raw.to)?.trim();
    const relation = asString(raw.relation)?.trim();
    if (!from || !to || !relation) continue;
    const key = `${from}\u0000${to}\u0000${relation}`;
    if (seen.has(key)) continue;
    seen.add(key);
    result.push({ from, to, relation });
  }
  return result.sort(
    (a, b) =>
      compareText(a.from, b.from) ||
      compareText(a.relation, b.relation) ||
      compareText(a.to, b.to),
  );
}
