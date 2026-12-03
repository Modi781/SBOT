/**
 * Event ordering, de-duplication, gap detection and normalized snapshots.
 *
 * The module is deliberately free of I/O and transport types. Feed it raw
 * `EventEnvelope` objects (or `{ event }` push wrappers) from any `ClientPort`.
 *
 * @module @sbot/ui-core/events
 */

import { toTime } from "./format.mjs";

/** Default retention for the pure `mergeEvents` helper. */
export const DEFAULT_EVENT_CAP = 1000;

const TERMINAL_TASK_STATES = new Set(["done", "failed", "cancelled", "rejected"]);
const TERMINAL_RUN_STATES = new Set(["done", "failed", "cancelled", "rejected"]);

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asNumber(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const number = Number(value);
    return Number.isFinite(number) ? number : null;
  }
  return null;
}

function asString(value) {
  return typeof value === "string" && value !== "" ? value : null;
}

function asList(value) {
  if (Array.isArray(value)) return value;
  if (value === null || value === undefined) return [];
  return [value];
}

function resolveCap(value, fallback) {
  if (value === undefined || value === null) return fallback;
  if (value === Infinity) return Infinity;
  const number = asNumber(value);
  if (number === null) return fallback;
  if (number <= 0) return 0;
  return Math.trunc(number);
}

/**
 * Normalize the two shapes seen on the wire: a raw event envelope and a
 * `{ seq, event: envelope }` push wrapper.
 *
 * @param {unknown} input
 * @returns {Object | null}
 */
function normalizeEvent(input) {
  if (!isObject(input)) return null;
  const wrapped = isObject(input.event) ? input.event : null;
  const source = wrapped ?? input;
  const kind = asString(source.kind) ?? asString(source.type) ?? asString(input.kind) ?? "event";
  const seq = asNumber(wrapped ? (input.seq ?? source.seq) : (source.seq ?? input.seq));
  return {
    ...source,
    id: asString(source.id) ?? null,
    seq: seq === null ? null : seq,
    kind,
    ts: source.ts ?? input.ts ?? null,
    aggregate_id: asString(source.aggregate_id) ?? asString(source.aggregateId) ?? null,
    payload: isObject(source.payload) ? { ...source.payload } : {},
  };
}

function cleanEvent(event) {
  return { ...event, payload: isObject(event.payload) ? event.payload : {} };
}

function eventKey(event, fallback) {
  if (event.seq !== null) return `s:${event.seq}`;
  if (event.id) return `i:${event.id}`;
  return `a:${fallback}`;
}

function compareEvents(left, right) {
  const leftSeq = left.seq;
  const rightSeq = right.seq;
  if (leftSeq !== null && rightSeq !== null && leftSeq !== rightSeq) return leftSeq - rightSeq;
  if (leftSeq !== null && rightSeq === null) return -1;
  if (leftSeq === null && rightSeq !== null) return 1;
  const leftTime = toTime(left.ts) ?? 0;
  const rightTime = toTime(right.ts) ?? 0;
  if (leftTime !== rightTime) return leftTime - rightTime;
  return String(left.id ?? "").localeCompare(String(right.id ?? ""));
}

function detectGaps(events, expectedStart) {
  const sequences = [
    ...new Set(
      events
        .map((event) => event.seq)
        .filter((seq) => typeof seq === "number" && Number.isFinite(seq)),
    ),
  ].sort((left, right) => left - right);
  const gaps = [];
  const expected = asNumber(expectedStart);
  if (expected !== null && sequences.length > 0 && sequences[0] > expected) {
    gaps.push({ from: expected, to: sequences[0] - 1 });
  }
  for (let index = 1; index < sequences.length; index += 1) {
    const previous = sequences[index - 1];
    const current = sequences[index];
    if (current > previous + 1) gaps.push({ from: previous + 1, to: current - 1 });
  }
  return gaps;
}

/**
 * Merge two event collections: order by `seq`, drop duplicate sequences, and
 * report missing sequence ranges.
 *
 * @param {unknown} existing
 * @param {unknown} incoming
 * @param {{ cap?: number, expectedStart?: number }} [options]
 * @returns {{
 *   events: Object[],
 *   gap: {from: number, to: number} | null,
 *   gaps: {from: number, to: number}[],
 *   added: number,
 *   dropped: number,
 *   truncated: number
 * }}
 */
export function mergeEvents(existing, incoming, options = {}) {
  const cap = resolveCap(options.cap, DEFAULT_EVENT_CAP);
  const byKey = new Map();
  let anonymous = 0;
  let added = 0;
  let dropped = 0;

  const collect = (raw, isIncoming) => {
    const event = normalizeEvent(raw);
    if (!event) return;
    const key = eventKey(event, anonymous);
    anonymous += 1;
    if (byKey.has(key)) {
      if (isIncoming) dropped += 1;
      return;
    }
    byKey.set(key, event);
    if (isIncoming) added += 1;
  };

  for (const raw of asList(existing)) collect(raw, false);
  for (const raw of asList(incoming)) collect(raw, true);

  const merged = [...byKey.values()].sort(compareEvents);
  const gaps = detectGaps(merged, options.expectedStart);
  const truncated = cap === Infinity ? 0 : Math.max(0, merged.length - cap);
  const events = truncated > 0 ? merged.slice(merged.length - cap) : merged;

  return {
    events: events.map(cleanEvent),
    gap: gaps[0] ?? null,
    gaps,
    added,
    dropped,
    truncated,
  };
}

function createState() {
  return {
    lastSeq: 0,
    tasks: [],
    runs: [],
    approvals: [],
    notifications: [],
    receipts: [],
    receiptsByTask: {},
    devices: [],
    watchdogAlerts: [],
    events: [],
    eventsByTask: {},
    deltas: {},
    gaps: [],
  };
}

function resolveTaskId(event) {
  const payload = event.payload;
  const nestedPayload = isObject(payload.payload) ? payload.payload : null;
  return (
    asString(payload.task_id) ??
    asString(payload.taskId) ??
    (isObject(payload.task) ? asString(payload.task.id) : null) ??
    (event.kind.startsWith("task_") ? asString(payload.id) : null) ??
    (nestedPayload ? asString(nestedPayload.task_id) ?? asString(nestedPayload.taskId) : null) ??
    (event.aggregate_id?.startsWith("task_") ? event.aggregate_id : null)
  );
}

function findById(list, id) {
  if (!id) return null;
  return list.find((item) => item?.id === id) ?? null;
}

function upsertById(list, entity) {
  const id = asString(entity?.id);
  if (!id) return null;
  const existing = findById(list, id);
  if (existing) {
    Object.assign(existing, entity);
    return existing;
  }
  const copy = { ...entity, id };
  list.push(copy);
  return copy;
}

function ensureTask(state, taskId, ts) {
  if (!taskId) return null;
  let task = findById(state.tasks, taskId);
  if (!task) {
    task = { id: taskId, title: "Untitled task", state: "unknown", created_at: ts ?? null };
    state.tasks.push(task);
  }
  return task;
}

function ensureRun(state, runId, taskId, ts) {
  if (!runId) return null;
  let run = findById(state.runs, runId);
  if (!run) {
    run = { id: runId, task_id: taskId ?? null, state: "unknown", started_at: ts ?? null };
    state.runs.push(run);
  } else if (run.task_id === undefined || run.task_id === null) {
    run.task_id = taskId ?? null;
  }
  return run;
}

function ensureApproval(state, approvalId, taskId, ts) {
  if (!approvalId) return null;
  let approval = findById(state.approvals, approvalId);
  if (!approval) {
    approval = {
      id: approvalId,
      task_id: taskId ?? null,
      state: "pending",
      risk: "R?",
      action: {},
      requested_at: ts ?? null,
      expires_at: null,
    };
    state.approvals.push(approval);
  }
  return approval;
}

function upsertReceipt(state, receipt) {
  const id = asString(receipt?.id);
  if (!id) return null;
  let stored = findById(state.receipts, id);
  if (stored) {
    Object.assign(stored, receipt);
  } else {
    stored = { ...receipt, id };
    state.receipts.push(stored);
  }
  const taskId = asString(stored.task_id);
  if (taskId) state.receiptsByTask[taskId] = stored;
  return stored;
}

function findReceiptByTask(state, taskId) {
  if (!taskId) return null;
  return state.receiptsByTask[taskId] ?? null;
}

function applyDecisionState(approval, payload) {
  const decision = isObject(payload.decision) ? payload.decision : null;
  const kind = decision?.kind || payload.decision_kind || payload.state;
  if (kind === "approve" || kind === "approved" || kind === "modify_approve") {
    approval.state = "approved";
  } else if (kind === "reject" || kind === "rejected") {
    approval.state = "rejected";
  } else if (typeof payload.state === "string") {
    approval.state = payload.state;
    return;
  }
  if (decision) approval.decision = decision;
  if (payload.decided_at !== undefined) approval.decided_at = payload.decided_at;
  if (payload.decided_by !== undefined) approval.decided_by = payload.decided_by;
  if (payload.second_confirmed !== undefined) approval.second_confirmed = payload.second_confirmed;
}

function looksLikeTask(value) {
  return isObject(value) && typeof value.id === "string" && (typeof value.title === "string" || typeof value.state === "string");
}

function looksLikeRun(value) {
  return isObject(value) && typeof value.id === "string" && (typeof value.task_id === "string" || typeof value.state === "string");
}

function looksLikeApproval(value) {
  return (
    isObject(value) &&
    typeof value.id === "string" &&
    (typeof value.task_id === "string" || isObject(value.action) || typeof value.risk === "string")
  );
}

function looksLikeReceipt(value) {
  return isObject(value) && typeof value.id === "string" && typeof value.task_id === "string";
}

function looksLikeNotification(value) {
  return isObject(value) && typeof value.id === "string" && (typeof value.category === "string" || typeof value.title === "string");
}

function looksLikeDevice(value) {
  return isObject(value) && typeof value.id === "string" && (typeof value.name === "string" || typeof value.platform === "string" || typeof value.status === "string");
}

function applyEvent(state, event, options) {
  const payload = event.payload;
  const taskId = resolveTaskId(event);
  const cleaned = cleanEvent(event);

  state.events.push(cleaned);
  if (taskId) {
    if (!Array.isArray(state.eventsByTask[taskId])) state.eventsByTask[taskId] = [];
    state.eventsByTask[taskId].push(cleaned);
  }
  if (event.seq !== null && event.seq > state.lastSeq) state.lastSeq = event.seq;

  switch (event.kind) {
    case "task_created": {
      const task = isObject(payload.task) ? payload.task : looksLikeTask(payload) ? payload : null;
      if (task) {
        upsertById(state.tasks, task);
      } else if (taskId) {
        const target = ensureTask(state, taskId, event.ts);
        const title = asString(payload.title);
        const stateValue = asString(payload.state);
        if (title) target.title = title;
        if (stateValue) target.state = stateValue;
      }
      break;
    }
    case "task_state_changed": {
      if (!taskId) break;
      const target = ensureTask(state, taskId, event.ts);
      const to = asString(payload.to) ?? asString(payload.state);
      if (to) target.state = to;
      if (payload.reason !== undefined) target.state_reason = payload.reason;
      if (event.ts !== null && event.ts !== undefined) target.updated_at = event.ts;
      if (to && TERMINAL_TASK_STATES.has(to) && !target.ended_at) target.ended_at = event.ts ?? null;
      break;
    }
    case "task_reported": {
      if (!taskId) break;
      const report = isObject(payload.report) ? payload.report : null;
      const target = ensureTask(state, taskId, event.ts);
      if (report) {
        target.report = report;
        if (report.cost_micros !== undefined) target.cost_micros = report.cost_micros;
        if (report.duration_ms !== undefined) target.duration_ms = report.duration_ms;
        if (report.summary) target.summary = report.summary;
      }
      const runId = asString(payload.run_id);
      if (runId) {
        const run = ensureRun(state, runId, taskId, event.ts);
        if (report) run.report = report;
      }
      break;
    }
    case "run_started": {
      const run = isObject(payload.run) ? payload.run : looksLikeRun(payload) ? payload : null;
      if (run) {
        upsertById(state.runs, run);
      } else {
        const runId = asString(payload.run_id) ?? asString(payload.id);
        if (runId) {
          const target = ensureRun(state, runId, taskId, event.ts);
          if (typeof payload.state === "string") target.state = payload.state;
          if (typeof payload.model === "string") target.model = payload.model;
        }
      }
      break;
    }
    case "run_state_changed": {
      const runId =
        asString(payload.run_id) ??
        asString(payload.id) ??
        (event.aggregate_id?.startsWith("run_") ? event.aggregate_id : null);
      if (!runId) break;
      const target = ensureRun(state, runId, taskId, event.ts);
      const to = asString(payload.to) ?? asString(payload.state);
      if (to) target.state = to;
      if (payload.reason !== undefined) target.state_reason = payload.reason;
      if (to && TERMINAL_RUN_STATES.has(to) && !target.ended_at) target.ended_at = event.ts ?? null;
      break;
    }
    case "run_delta": {
      if (!taskId) break;
      const text =
        asString(payload.text) ??
        asString(payload.delta) ??
        asString(payload.content) ??
        asString(payload.chunk);
      if (!text) break;
      const cap = resolveCap(options.deltaCap, 200_000);
      const merged = `${state.deltas[taskId] ?? ""}${text}`;
      state.deltas[taskId] = cap === Infinity ? merged : merged.slice(-cap);
      break;
    }
    case "tool_call_started":
    case "tool_call_finished": {
      const runId = asString(payload.run_id);
      if (runId) {
        const run = ensureRun(state, runId, taskId, event.ts);
        if (event.kind === "tool_call_started") {
          run.tool_calls = (asNumber(run.tool_calls) ?? 0) + 1;
        }
        run.last_tool = asString(payload.tool) ?? run.last_tool ?? null;
      }
      break;
    }
    case "approval_requested":
    case "approval_decided": {
      const approval = isObject(payload.approval)
        ? payload.approval
        : looksLikeApproval(payload)
          ? payload
          : null;
      if (approval) {
        const stored = upsertById(state.approvals, approval);
        if (event.kind === "approval_decided" && !stored.decided_at) stored.decided_at = event.ts ?? null;
      } else {
        const approvalId =
          asString(payload.approval_id) ??
          (event.aggregate_id?.startsWith("apr_") ? event.aggregate_id : null);
        if (approvalId) {
          const stored = ensureApproval(state, approvalId, taskId, event.ts);
          if (event.kind === "approval_decided") {
            applyDecisionState(stored, payload);
            if (!stored.decided_at) stored.decided_at = event.ts ?? null;
          }
        }
      }
      break;
    }
    case "receipt_created":
    case "receipt_updated": {
      const receipt = isObject(payload.receipt)
        ? payload.receipt
        : looksLikeReceipt(payload)
          ? payload
          : null;
      if (receipt) {
        upsertReceipt(state, receipt);
      } else if (taskId) {
        const stored = findReceiptByTask(state, taskId);
        if (stored) {
          if (typeof payload.state === "string") stored.state = payload.state;
          if (payload.undo_expires_at !== undefined) stored.undo_expires_at = payload.undo_expires_at;
          if (payload.undone_at !== undefined) stored.undone_at = payload.undone_at;
        }
      }
      break;
    }
    case "notification_created":
    case "notification_updated": {
      const notification = isObject(payload.notification)
        ? payload.notification
        : looksLikeNotification(payload)
          ? payload
          : null;
      if (notification) upsertById(state.notifications, notification);
      break;
    }
    case "device_registered":
    case "device_status_changed": {
      const device = isObject(payload.device)
        ? payload.device
        : looksLikeDevice(payload)
          ? payload
          : null;
      if (device) upsertById(state.devices, device);
      break;
    }
    case "watchdog_alert": {
      const alert = isObject(payload.alert) ? payload.alert : payload;
      state.watchdogAlerts.push({ seq: event.seq ?? 0, ts: event.ts ?? null, ...alert });
      break;
    }
    default:
      break;
  }
}

function rebuildState(events, gaps, options) {
  const state = createState();
  state.gaps = gaps.map((gap) => ({ ...gap }));
  for (const event of events) applyEvent(state, event, options);
  state.events = events.map(cleanEvent);
  state.watchdogAlerts = state.watchdogAlerts.slice(-50);
  return state;
}

function cloneState(state) {
  if (typeof structuredClone === "function") return structuredClone(state);
  return JSON.parse(JSON.stringify(state));
}

/**
 * Stateful merger. Feed it pushes or envelopes with `add()`; read a normalized
 * snapshot with `snapshot()`; clear everything with `reset()`.
 *
 * Late or out-of-order events replay in sequence order, so the snapshot is
 * deterministic regardless of arrival order. Retention is unbounded by
 * default; pass `{ cap }` to keep only the newest N events.
 */
export class EventMerger {
  /**
   * @param {{ cap?: number, expectedStart?: number, deltaCap?: number }} [options]
   */
  constructor(options = {}) {
    this.options = {
      cap: resolveCap(options.cap, Infinity),
      expectedStart: options.expectedStart ?? null,
      deltaCap: resolveCap(options.deltaCap, 200_000),
    };
    this.reset();
  }

  reset() {
    this._events = [];
    this._state = createState();
  }

  /**
   * Merge one event, an array, or a push wrapper.
   *
   * @param {unknown} input
   * @returns {{
   *   events: Object[],
   *   gap: {from: number, to: number} | null,
   *   gaps: {from: number, to: number}[],
   *   added: number,
   *   dropped: number,
   *   truncated: number,
   *   lastSeq: number
   * }}
   */
  add(input) {
    const result = mergeEvents(this._events, input, {
      cap: this.options.cap,
      expectedStart: this.options.expectedStart,
    });
    this._events = result.events;
    this._state = rebuildState(this._events, result.gaps, this.options);
    return {
      events: result.events.map(cleanEvent),
      gap: result.gap,
      gaps: result.gaps,
      added: result.added,
      dropped: result.dropped,
      truncated: result.truncated,
      lastSeq: this._state.lastSeq,
    };
  }

  /** Alias used by shells that call their stream handler `push`. */
  push(input) {
    return this.add(input);
  }

  /**
   * @returns {{
   *   lastSeq: number,
   *   tasks: Object[],
   *   runs: Object[],
   *   approvals: Object[],
   *   notifications: Object[],
   *   receipts: Object[],
   *   receiptsByTask: Record<string, Object>,
   *   devices: Object[],
   *   watchdogAlerts: Object[],
   *   events: Object[],
   *   eventsByTask: Record<string, Object[]>,
   *   deltas: Record<string, string>,
   *   gaps: {from: number, to: number}[]
   * }}
   */
  snapshot() {
    return cloneState(this._state);
  }

  get lastSeq() {
    return this._state.lastSeq;
  }
}
