/**
 * Pure view-model builders. No DOM, no transport, no timers.
 *
 * Every builder tolerates `null`, missing fields and wire values that use
 * camelCase instead of snake_case. View models contain both raw values and
 * ready-to-render labels so shells and the shared component kit stay dumb.
 *
 * @module @sbot/ui-core/viewmodels
 */

import {
  countdown,
  formatCost,
  formatCount,
  formatDuration,
  formatRelativeTime,
  formatState,
  formatTimestamp,
  toTime,
} from "./format.mjs";

/** Canonical risk descriptors. Text is always present so colour is never the only signal. */
export const RISK_LEVELS = Object.freeze({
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

const UNKNOWN_RISK = Object.freeze({
  level: "R?",
  label: "Unrated risk · treat as high",
  short: "R?",
  description: "Unrated risk",
  tone: "danger",
  requiresApproval: true,
  requiresSecondCode: true,
  unknown: true,
});

/**
 * Resolve a risk string (`"R2"`, `"r3"`, `"R2 · ..."`) to a descriptor.
 *
 * @param {unknown} risk
 * @returns {typeof RISK_LEVELS.R0 & { unknown?: boolean }}
 */
export function riskMeta(risk) {
  const key = String(risk ?? "").trim().toUpperCase();
  const short = key.split(/[\s·]/)[0];
  if (RISK_LEVELS[short]) return { ...RISK_LEVELS[short] };
  return { ...UNKNOWN_RISK, level: short || "R?", short: short || "R?" };
}

/** Ordered inbox groups. The order is "what needs you first". */
export const INBOX_GROUPS = Object.freeze([
  Object.freeze({ key: "needsDecision", wire: "needs_decision", label: "Needs decision" }),
  Object.freeze({ key: "needsInput", wire: "needs_input", label: "Needs input" }),
  Object.freeze({ key: "silenced", wire: "silenced", label: "Silenced" }),
  Object.freeze({ key: "pendingApproval", wire: "pending_approval", label: "Pending approval" }),
  Object.freeze({ key: "completed", wire: "completed", label: "Completed" }),
  Object.freeze({ key: "anomaly", wire: "anomaly", label: "Anomaly" }),
]);

export const INBOX_GROUP_KEYS = Object.freeze(INBOX_GROUPS.map((group) => group.key));

const GROUP_BY_WIRE = Object.freeze(
  Object.fromEntries(INBOX_GROUPS.map((group) => [group.wire, group.key])),
);

const CATEGORY_ALIASES = Object.freeze({
  needsdecision: "needs_decision",
  needsinput: "needs_input",
  pendingapproval: "pending_approval",
  decision: "needs_decision",
  input: "needs_input",
  approval: "pending_approval",
  done: "completed",
  error: "anomaly",
  unknown: "anomaly",
});

const PRIORITY_RANK = Object.freeze({ low: 0, normal: 1, high: 2, urgent: 3 });

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function asString(value) {
  return typeof value === "string" && value !== "" ? value : null;
}

function asNumber(value) {
  if (typeof value === "number" && Number.isFinite(value)) return value;
  if (typeof value === "string" && value.trim() !== "") {
    const number = Number(value);
    return Number.isFinite(number) ? number : null;
  }
  return null;
}

function asArray(value) {
  return Array.isArray(value) ? value.filter((item) => isObject(item)) : [];
}

function normalizePriority(value) {
  const key = String(value ?? "normal").toLowerCase();
  return PRIORITY_RANK[key] !== undefined ? key : "normal";
}

function priorityRank(value) {
  return PRIORITY_RANK[normalizePriority(value)] ?? 1;
}

/**
 * Normalize camelCase, hyphenated or snake_case notification categories to a
 * canonical wire category. Unknown values return `null`.
 *
 * @param {unknown} value
 * @returns {string | null}
 */
export function normalizeInboxCategory(value) {
  const raw = String(value ?? "").trim();
  if (raw === "") return null;
  const snake = raw
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/[\s-]+/g, "_")
    .toLowerCase();
  const canonical = CATEGORY_ALIASES[snake] ?? snake;
  return GROUP_BY_WIRE[canonical] ? canonical : null;
}

function compareNotifications(left, right) {
  const priority = priorityRank(right.priority) - priorityRank(left.priority);
  if (priority !== 0) return priority;
  const leftTime = toTime(left.created_at ?? left.createdAt) ?? 0;
  const rightTime = toTime(right.created_at ?? right.createdAt) ?? 0;
  if (leftTime !== rightTime) return rightTime - leftTime;
  return String(left.id ?? "").localeCompare(String(right.id ?? ""));
}

function firstString(...values) {
  for (const value of values) {
    if (typeof value === "string" && value !== "") return value;
  }
  return null;
}

function notificationTaskId(notification) {
  const payload = isObject(notification.payload) ? notification.payload : {};
  return (
    firstString(notification.task_id, notification.taskId, payload.task_id, payload.taskId) ??
    (isObject(payload.task) ? firstString(payload.task.id) : null)
  );
}

function notificationApprovalId(notification) {
  const payload = isObject(notification.payload) ? notification.payload : {};
  return (
    firstString(notification.approval_id, notification.approvalId, payload.approval_id, payload.approvalId) ??
    (isObject(payload.approval) ? firstString(payload.approval.id) : null)
  );
}

function buildNotificationView(notification, groupKey, now, index) {
  const id = firstString(notification.id) ?? `notification-${index + 1}`;
  const group = INBOX_GROUPS.find((item) => item.key === groupKey);
  const createdAt = notification.created_at ?? notification.createdAt ?? null;
  const snoozedUntil = notification.snoozed_until ?? notification.snoozedUntil ?? null;
  const taskId = notificationTaskId(notification);
  const approvalId = notificationApprovalId(notification);
  const state = firstString(notification.state) ?? "queued";
  const payload = isObject(notification.payload) ? notification.payload : {};
  const risk = payload.risk ? riskMeta(payload.risk) : null;
  return {
    id,
    title: firstString(notification.title) ?? "Notification",
    body: firstString(notification.body) ?? "",
    why: firstString(notification.why) ?? "No rationale was recorded.",
    category: groupKey,
    categoryLabel: group?.label ?? formatState(groupKey),
    group: groupKey,
    priority: normalizePriority(notification.priority),
    state,
    unread: !notification.read_at && state !== "read" && state !== "dismissed",
    createdAt,
    createdText: formatRelativeTime(createdAt, now),
    createdTimestamp: formatTimestamp(createdAt),
    snoozedUntil,
    snoozedText: snoozedUntil ? formatRelativeTime(snoozedUntil, now) : null,
    taskId,
    approvalId,
    href: firstString(notification.href),
    risk,
    batchId: firstString(notification.batch_id, notification.batchId),
  };
}

/**
 * Group notifications into the six M1 inbox buckets with counts.
 * Missing or unknown categories fall back to `anomaly` rather than vanishing.
 *
 * @param {unknown} notifications
 * @param {{ now?: unknown }} [options]
 * @returns {{
 *   groups: Record<string, {key: string, wire: string, label: string, items: Object[], count: number, empty: boolean, unread: number}>,
 *   groupList: Object[],
 *   counts: Record<string, number>,
 *   total: number,
 *   unread: number,
 *   needsYou: number,
 *   unclassified: number,
 *   empty: boolean
 * }}
 */
export function buildInboxViewModel(notifications, options = {}) {
  const now = options.now ?? Date.now();
  const groups = Object.fromEntries(
    INBOX_GROUPS.map((group) => [
      group.key,
      { key: group.key, wire: group.wire, label: group.label, items: [], count: 0, empty: true, unread: 0 },
    ]),
  );
  let unclassified = 0;
  const list = Array.isArray(notifications) ? notifications : [];

  list.forEach((notification, index) => {
    if (!isObject(notification)) return;
    let category = normalizeInboxCategory(notification.category ?? notification.group);
    if (!category) {
      category = "anomaly";
      unclassified += 1;
    }
    const groupKey = GROUP_BY_WIRE[category];
    const view = buildNotificationView(notification, groupKey, now, index);
    groups[groupKey].items.push(view);
  });

  for (const group of INBOX_GROUPS) {
    const bucket = groups[group.key];
    bucket.items.sort(compareNotifications);
    bucket.count = bucket.items.length;
    bucket.empty = bucket.count === 0;
    bucket.unread = bucket.items.filter((item) => item.unread).length;
  }

  const counts = Object.fromEntries(INBOX_GROUPS.map((group) => [group.key, groups[group.key].count]));
  const total = INBOX_GROUPS.reduce((sum, group) => sum + counts[group.key], 0);
  const unread = INBOX_GROUPS.reduce((sum, group) => sum + groups[group.key].unread, 0);
  const needsYou = counts.needsDecision + counts.needsInput + counts.pendingApproval;

  return {
    groups,
    groupList: INBOX_GROUPS.map((group) => groups[group.key]),
    counts,
    total,
    unread,
    needsYou,
    unclassified,
    empty: total === 0,
  };
}

function stateTone(state) {
  const value = String(state ?? "").toLowerCase();
  if (["done", "completed", "approved", "online", "available", "active", "ok", "claimed", "read"].includes(value)) {
    return "success";
  }
  if (["failed", "cancelled", "rejected", "revoked", "error", "expired", "undone", "deleted"].includes(value)) {
    return "danger";
  }
  if (["waiting_approval", "waiting_input", "blocked", "paused", "pending", "snoozed", "queued"].includes(value)) {
    return "warn";
  }
  if (["running", "starting", "connecting", "delivered", "co_drive"].includes(value)) return "info";
  return "neutral";
}

function compareTimelineEvents(left, right) {
  const leftSeq = asNumber(left.seq);
  const rightSeq = asNumber(right.seq);
  if (leftSeq !== null && rightSeq !== null && leftSeq !== rightSeq) return leftSeq - rightSeq;
  if (leftSeq !== null && rightSeq === null) return -1;
  if (leftSeq === null && rightSeq !== null) return 1;
  const leftTime = toTime(left.ts) ?? 0;
  const rightTime = toTime(right.ts) ?? 0;
  if (leftTime !== rightTime) return leftTime - rightTime;
  return String(left.id ?? "").localeCompare(String(right.id ?? ""));
}

function parseBudget(text, payload) {
  const match = /([A-Za-z][A-Za-z-]*)\s+budget exhausted\s*\((\d+)\s*\/\s*(\d+)\)/i.exec(text ?? "");
  const limit = match?.[1] ?? firstString(payload.limit) ?? "run";
  const used = asNumber(match?.[2]) ?? asNumber(payload.used) ?? null;
  const ceiling = asNumber(match?.[3]) ?? asNumber(payload.limit_value) ?? asNumber(payload.ceiling) ?? null;
  return { limit, used, ceiling };
}

function finishDuration(step) {
  if (typeof step.durationMs === "number" && Number.isFinite(step.durationMs)) return step.durationMs;
  const start = toTime(step.startedAt);
  const end = toTime(step.endedAt);
  if (start !== null && end !== null && end >= start) return end - start;
  return null;
}

/**
 * Explain a timeline step in plain language. Used by every shell so the
 * rationale text is identical on desktop, mobile and web.
 *
 * @param {Object | null | undefined} step
 * @returns {string}
 */
export function whyText(step) {
  if (!isObject(step)) return "No extra rationale was recorded.";
  const type = step.type;
  if (type === "model") {
    if (step.subtype === "output") {
      return step.count > 1
        ? `Streaming model output (${formatCount(step.count)} chunks).`
        : "Streaming model output.";
    }
    if (step.model) return `Model ${step.model} recorded this step.`;
    return "Model step recorded by the daemon.";
  }
  if (type === "tool") {
    const tool = step.tool || "tool";
    if (step.status === "running") return `Tool ${tool} is running; the result has not arrived yet.`;
    if (step.status === "failed") {
      return step.error ? `Tool ${tool} failed: ${step.error}` : `Tool ${tool} failed.`;
    }
    const duration = formatDuration(step.durationMs);
    const cost = formatCost(step.costMicros);
    const details = [];
    if (duration !== "—") details.push(`in ${duration}`);
    if (cost !== "$0.00" && cost !== "—") details.push(`cost ${cost}`);
    return `Tool ${tool} finished${details.length ? ` ${details.join(", ")}` : ""}.`;
  }
  if (type === "approval") {
    const risk = step.risk;
    const prefix = risk ? `Risk ${risk.level} (${String(risk.description).toLowerCase()}) ` : "Approval ";
    if (step.status === "pending") return `${prefix}requires a human decision before the task can continue.`;
    if (step.status === "approved") return `${prefix}was approved.`;
    if (step.status === "rejected") return `${prefix}was rejected.`;
    if (step.status === "expired") return `${prefix}expired before a decision was made.`;
    return `${prefix}was decided.`;
  }
  if (type === "budget") {
    const used = step.used === null ? "?" : formatCount(step.used);
    const ceiling = step.ceiling === null ? "?" : formatCount(step.ceiling);
    return `The ${step.limit || "run"} budget was exhausted at ${used}/${ceiling}; the task is waiting for you to continue.`;
  }
  if (type === "state") {
    if (step.from && step.to) return `State changed from ${formatState(step.from)} to ${formatState(step.to)}.`;
    if (step.to) return `State changed to ${formatState(step.to)}.`;
    return "State update recorded.";
  }
  if (type === "receipt") {
    return step.summary || `Receipt ${step.state || "updated"}.`;
  }
  if (type === "artifact") {
    return step.title ? `${step.title} was produced by this run.` : "An artifact was produced by this run.";
  }
  return step.summary || step.text || "Event recorded.";
}

function enrichStep(step) {
  const durationMs = finishDuration(step);
  const enriched = {
    ...step,
    durationMs,
    durationText: formatDuration(durationMs),
    costMicros: asNumber(step.costMicros) ?? 0,
  };
  enriched.costText = formatCost(enriched.costMicros);
  enriched.why = whyText(enriched);
  enriched.stateTone = stateTone(step.status ?? step.to);
  return enriched;
}

/**
 * Build a task timeline from raw event envelopes. Tool start/finish pairs,
 * approval request/decision pairs and streaming model deltas are merged.
 *
 * @param {unknown} events
 * @param {{ task?: Object, now?: unknown, maxDeltaChars?: number }} [options]
 * @returns {{
 *   steps: Object[],
 *   counts: Record<string, number>,
 *   totals: Object,
 *   empty: boolean,
 *   lastSeq: number | null,
 *   eventCount: number
 * }}
 */
export function buildTaskTimeline(events, options = {}) {
  const list = Array.isArray(events) ? events.filter((event) => isObject(event)).slice().sort(compareTimelineEvents) : [];
  const maxDeltaChars = Math.max(200, Math.trunc(asNumber(options.maxDeltaChars) ?? 4000));
  const steps = [];
  const tools = new Map();
  const approvals = new Map();
  const lastStateAt = new Map();

  let deltaBuffer = null;
  const flushDelta = () => {
    if (!deltaBuffer || !deltaBuffer.text) {
      deltaBuffer = null;
      return;
    }
    const start = toTime(deltaBuffer.startedAt);
    const end = toTime(deltaBuffer.endedAt);
    const text =
      deltaBuffer.text.length > maxDeltaChars
        ? `${deltaBuffer.text.slice(0, maxDeltaChars - 1)}…`
        : deltaBuffer.text;
    steps.push(
      enrichStep({
        type: "model",
        subtype: "output",
        id: `model-output:${deltaBuffer.index}`,
        runId: deltaBuffer.runId,
        title: "Model output",
        status: "streaming",
        startedAt: deltaBuffer.startedAt,
        endedAt: deltaBuffer.endedAt,
        durationMs: start !== null && end !== null ? Math.max(0, end - start) : null,
        costMicros: 0,
        text,
        count: deltaBuffer.count,
      }),
    );
    deltaBuffer = null;
  };

  const pushStateStep = (kind, from, to, ts, runId, index) => {
    const key = `${kind}:${runId ?? "task"}`;
    const previous = lastStateAt.get(key) ?? null;
    const startTime = toTime(previous);
    const endTime = toTime(ts);
    const durationMs = startTime !== null && endTime !== null && endTime >= startTime ? endTime - startTime : null;
    if (ts !== null && ts !== undefined) lastStateAt.set(key, ts);
    steps.push(
      enrichStep({
        type: "state",
        id: `state:${kind}:${index}`,
        runId: runId ?? null,
        title: from ? `${formatState(from)} → ${formatState(to)}` : `State → ${formatState(to)}`,
        status: to ?? "unknown",
        from: from ?? null,
        to: to ?? null,
        startedAt: previous,
        endedAt: ts,
        durationMs,
        costMicros: 0,
      }),
    );
  };

  list.forEach((event, index) => {
    const kind = String(event.kind ?? event.type ?? "event");
    const payload = isObject(event.payload) ? event.payload : {};
    const ts = event.ts ?? payload.ts ?? null;
    const aggregateId = asString(event.aggregate_id) ?? null;

    if (kind !== "run_delta") flushDelta();

    if (kind === "run_started") {
      const run = isObject(payload.run) ? payload.run : payload;
      const runId = firstString(run.run_id, run.id, payload.run_id, aggregateId);
      const model = firstString(run.model, payload.model);
      steps.push(
        enrichStep({
          type: "model",
          id: `model-run:${runId ?? index}`,
          runId,
          model,
          title: model ? `Model ${model}` : "Model run",
          status: firstString(run.state, payload.state) ?? "started",
          startedAt: run.started_at ?? ts,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
        }),
      );
      return;
    }

    if (kind === "run_state_changed") {
      const runId = firstString(payload.run_id, payload.id, aggregateId);
      const from = firstString(payload.from);
      const to = firstString(payload.to, payload.state);
      if (to) pushStateStep("run", from, to, ts, runId, index);
      return;
    }

    if (kind === "task_state_changed") {
      const from = firstString(payload.from);
      const to = firstString(payload.to, payload.state);
      if (to) pushStateStep("task", from, to, ts, firstString(payload.task_id), index);
      return;
    }

    if (kind === "run_delta") {
      const text =
        firstString(payload.text, payload.delta, payload.content, payload.chunk) ?? "";
      const runId = firstString(payload.run_id, aggregateId);
      const isBudget = /budget/i.test(String(payload.kind ?? "")) || /budget exhausted/i.test(text);
      if (isBudget) {
        flushDelta();
        const budget = parseBudget(text, payload);
        steps.push(
          enrichStep({
            type: "budget",
            id: `budget:${index}`,
            runId,
            title: "Budget exhausted",
            status: "exhausted",
            limit: budget.limit,
            used: budget.used,
            ceiling: budget.ceiling,
            text,
            startedAt: ts,
            endedAt: null,
            durationMs: null,
            costMicros: 0,
          }),
        );
        return;
      }
      if (!text) return;
      if (!deltaBuffer || deltaBuffer.runId !== runId) {
        if (deltaBuffer) flushDelta();
        deltaBuffer = { runId, text: "", count: 0, startedAt: ts, endedAt: ts, index };
      }
      deltaBuffer.text += text;
      deltaBuffer.count += 1;
      deltaBuffer.endedAt = ts;
      return;
    }

    if (kind === "tool_call_started" || kind === "tool_call_finished") {
      const callId = firstString(payload.call_id, payload.callId, aggregateId) ?? `call-${index}`;
      const tool = firstString(payload.tool, payload.name, payload.tool_name) ?? "tool";
      let step = tools.get(callId);
      if (!step) {
        step = enrichStep({
          type: "tool",
          id: `tool:${callId}`,
          callId,
          tool,
          title: tool,
          status: "running",
          startedAt: ts,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
          arguments: payload.arguments ?? payload.args ?? null,
        });
        tools.set(callId, step);
        steps.push(step);
      }
      if (kind === "tool_call_finished") {
        step.status = payload.ok === false ? "failed" : "finished";
        step.endedAt = ts;
        step.durationMs = asNumber(payload.duration_ms ?? payload.duration);
        step.costMicros = asNumber(payload.cost_micros) ?? 0;
        step.summary = firstString(payload.summary);
        step.affected = firstString(payload.affected);
        step.error = firstString(payload.error);
        step.output = payload.output ?? payload.result ?? null;
        Object.assign(step, enrichStep(step));
      }
      return;
    }

    if (kind === "approval_requested") {
      const approval = isObject(payload.approval) ? payload.approval : payload;
      const approvalId = firstString(payload.approval_id, approval.id, aggregateId) ?? `approval-${index}`;
      let step = approvals.get(approvalId);
      if (!step) {
        const action = isObject(approval.action) ? approval.action : {};
        step = enrichStep({
          type: "approval",
          id: `approval:${approvalId}`,
          approvalId,
          title: firstString(action.summary, action.tool, payload.summary) ?? "Approval requested",
          summary: firstString(action.summary, payload.summary),
          risk: riskMeta(approval.risk ?? payload.risk),
          status: "pending",
          tool: firstString(action.tool),
          startedAt: approval.requested_at ?? ts,
          expiresAt: approval.expires_at ?? payload.expires_at ?? null,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
        });
        approvals.set(approvalId, step);
        steps.push(step);
      }
      return;
    }

    if (kind === "approval_decided") {
      const approval = isObject(payload.approval) ? payload.approval : payload;
      const approvalId = firstString(payload.approval_id, approval.id, aggregateId) ?? `approval-${index}`;
      let step = approvals.get(approvalId);
      if (!step) {
        step = enrichStep({
          type: "approval",
          id: `approval:${approvalId}`,
          approvalId,
          title: "Approval decision",
          risk: riskMeta(approval.risk ?? payload.risk),
          status: "pending",
          startedAt: approval.requested_at ?? ts,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
        });
        approvals.set(approvalId, step);
        steps.push(step);
      }
      const decision = isObject(payload.decision) ? payload.decision : null;
      const decisionKind = firstString(decision?.kind, payload.decision_kind, payload.state);
      if (decisionKind === "approve" || decisionKind === "approved" || decisionKind === "modify_approve") {
        step.status = "approved";
      } else if (decisionKind === "reject" || decisionKind === "rejected") {
        step.status = "rejected";
      } else if (decisionKind) {
        step.status = decisionKind;
      }
      step.decidedBy = firstString(payload.decided_by, approval.decided_by);
      step.decision = decisionKind ?? null;
      step.endedAt = payload.decided_at ?? approval.decided_at ?? ts;
      step.durationMs = null;
      Object.assign(step, enrichStep(step));
      return;
    }

    if (kind === "receipt_created" || kind === "receipt_updated") {
      const receipt = isObject(payload.receipt) ? payload.receipt : payload;
      steps.push(
        enrichStep({
          type: "receipt",
          id: `receipt:${firstString(receipt.id, aggregateId) ?? index}`,
          title: "Receipt updated",
          status: firstString(receipt.state) ?? "recorded",
          state: firstString(receipt.state),
          costMicros: asNumber(receipt.cost_micros) ?? 0,
          startedAt: receipt.created_at ?? ts,
          endedAt: null,
          durationMs: null,
        }),
      );
      return;
    }

    if (kind === "artifact_created") {
      const artifact = isObject(payload.artifact) ? payload.artifact : payload;
      const artifactKind = firstString(artifact.kind, artifact.type) ?? "Artifact";
      steps.push(
        enrichStep({
          type: "artifact",
          id: `artifact:${firstString(artifact.id, aggregateId) ?? index}`,
          title: artifactKind,
          status: "created",
          uri: firstString(artifact.uri),
          startedAt: ts,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
        }),
      );
      return;
    }

    const summary = firstString(payload.summary, payload.message, payload.text);
    if (summary) {
      steps.push(
        enrichStep({
          type: "event",
          id: `event:${firstString(event.id, aggregateId) ?? index}`,
          title: kind.replace(/_/g, " "),
          status: kind,
          summary,
          text: summary,
          startedAt: ts,
          endedAt: null,
          durationMs: null,
          costMicros: 0,
        }),
      );
    }
  });
  flushDelta();

  const counts = { model: 0, tool: 0, approval: 0, budget: 0, state: 0, receipt: 0, artifact: 0, event: 0 };
  let stepCostMicros = 0;
  let toolDurationMs = 0;
  let approvalWaitMs = 0;
  let earliest = null;
  let latest = null;
  for (const step of steps) {
    if (counts[step.type] !== undefined) counts[step.type] += 1;
    stepCostMicros += step.costMicros ?? 0;
    if (step.type === "tool" && typeof step.durationMs === "number") toolDurationMs += step.durationMs;
    if (step.type === "approval" && typeof step.durationMs === "number") approvalWaitMs += step.durationMs;
    const start = toTime(step.startedAt);
    const end = toTime(step.endedAt) ?? start;
    if (start !== null && (earliest === null || start < earliest)) earliest = start;
    if (end !== null && (latest === null || end > latest)) latest = end;
  }
  const reportedCostMicros =
    asNumber(options.task?.report?.cost_micros) ??
    asNumber(options.task?.costMicros) ??
    asNumber(options.task?.cost_micros) ??
    0;
  const durationMs = earliest !== null && latest !== null && latest >= earliest ? latest - earliest : null;
  const lastSeq = list.reduce((max, event) => {
    const seq = asNumber(event.seq);
    return seq !== null && seq > max ? seq : max;
  }, 0);

  return {
    steps,
    counts,
    totals: {
      costMicros: Math.max(stepCostMicros, reportedCostMicros),
      stepCostMicros,
      reportedCostMicros,
      costText: formatCost(Math.max(stepCostMicros, reportedCostMicros)),
      durationMs,
      durationText: formatDuration(durationMs),
      toolDurationMs,
      toolDurationText: formatDuration(toolDurationMs),
      approvalWaitMs,
      approvalWaitText: formatDuration(approvalWaitMs),
      stepCount: steps.length,
    },
    empty: steps.length === 0,
    lastSeq: lastSeq > 0 ? lastSeq : null,
    eventCount: list.length,
  };
}

function normalizeRole(role) {
  const raw = String(role ?? "owner").trim().toLowerCase();
  return raw === "owner" || raw === "approver" || raw === "member" ? raw : "member";
}

/**
 * Build an approval card view. `role` defaults to `owner` for the local
 * desktop console; unknown roles are treated as `member` (deny).
 *
 * @param {unknown} approval
 * @param {{ now?: unknown, role?: string }} [options]
 * @returns {Object}
 */
export function buildApprovalView(approval, options = {}) {
  const now = options.now ?? Date.now();
  const role = normalizeRole(options.role);
  const roleCanDecide = role === "owner" || role === "approver";
  const source = isObject(approval) ? approval : {};
  const action = isObject(source.action) ? source.action : {};
  const id = firstString(source.id) ?? "unknown";
  const taskId = firstString(source.task_id, source.taskId);
  const risk = riskMeta(source.risk);
  const ttl = countdown(source.expires_at ?? source.expiresAt, now);
  const empty =
    !isObject(approval) || (!source.id && !source.risk && !action.summary && !source.task_id);
  const rawState = firstString(source.state) ?? "pending";
  const effectiveState = rawState === "pending" && ttl.expired ? "expired" : rawState;
  const title = firstString(action.summary, action.tool, source.summary) ?? `Approval ${id}`;
  const canAct = !empty && effectiveState === "pending" && roleCanDecide;
  let blockedReason = null;
  if (empty) {
    blockedReason = "No approval data was provided.";
  } else if (!roleCanDecide) {
    blockedReason = `Your role (${role}) cannot decide approvals.`;
  } else if (effectiveState !== "pending") {
    blockedReason = effectiveState === "expired"
      ? "The approval TTL has expired; the daemon rejects it automatically."
      : `This approval is already ${formatState(effectiveState).toLowerCase()}.`;
  }
  const base = {
    allowed: canAct,
    disabled: !canAct,
    reason: blockedReason,
  };
  const actions = {
    approve: {
      ...base,
      key: "approve",
      label: "Approve",
      variant: "primary",
      requiresSecondCode: risk.requiresSecondCode,
      ariaLabel: `Approve ${title}`,
    },
    reject: {
      ...base,
      key: "reject",
      label: "Reject",
      variant: "danger",
      ariaLabel: `Reject ${title}`,
    },
    modify: {
      ...base,
      key: "modify",
      label: "Modify & approve",
      variant: "secondary",
      requiresSecondCode: risk.requiresSecondCode,
      ariaLabel: `Modify and approve ${title}`,
    },
  };
  const actionList = [actions.approve, actions.reject, actions.modify];
  const decision = isObject(source.decision) ? source.decision : null;
  return {
    id,
    taskId,
    runId: firstString(source.run_id, source.runId),
    title,
    summary: firstString(action.summary, source.summary),
    tool: firstString(action.tool) ?? "unknown tool",
    impact: firstString(action.impact, source.impact) ?? "",
    preview: firstString(action.preview, source.preview),
    risk,
    state: rawState,
    effectiveState,
    stateLabel: formatState(effectiveState),
    stateTone: stateTone(effectiveState),
    requestedAt: source.requested_at ?? source.requestedAt ?? null,
    requestedText: formatRelativeTime(source.requested_at ?? source.requestedAt, now),
    expiresAt: source.expires_at ?? source.expiresAt ?? null,
    expiresText: formatTimestamp(source.expires_at ?? source.expiresAt),
    decidedAt: source.decided_at ?? source.decidedAt ?? null,
    decidedText: formatTimestamp(source.decided_at ?? source.decidedAt),
    decidedBy: firstString(source.decided_by, source.decidedBy),
    decision,
    decisionKind: firstString(decision?.kind, source.decision_kind, source.decisionKind) ?? null,
    ttl,
    role,
    roleCanDecide,
    canAct,
    canDecide: canAct,
    blockedReason,
    actions,
    actionList,
    allowedActions: actionList.filter((item) => item.allowed).map((item) => item.key),
    batchApprove: {
      allowed: canAct && risk.level === "R2",
      reason: canAct && risk.level !== "R2" ? "Batch approval is limited to R2." : blockedReason,
    },
    policyRuleId: firstString(source.policy_rule_id, source.policyRuleId),
    reversible: action.reversible === true,
    secondConfirmed: source.second_confirmed === true,
    empty,
  };
}

function receiptActionView(action, index, canUndo) {
  const costMicros = asNumber(action.cost_micros ?? action.costMicros) ?? 0;
  const durationMs = asNumber(action.duration_ms ?? action.durationMs);
  const reversible = action.reversible === true;
  const compensated = action.compensated === true;
  return {
    index,
    id: firstString(action.id) ?? `action-${index}`,
    tool: firstString(action.tool) ?? "tool",
    summary: firstString(action.summary) ?? firstString(action.tool) ?? `Action ${index + 1}`,
    reversible,
    compensated,
    undoable: canUndo && reversible && !compensated,
    affected: firstString(action.affected),
    preview: firstString(action.preview),
    result: firstString(action.result),
    costMicros,
    costText: formatCost(costMicros),
    durationMs,
    durationText: formatDuration(durationMs),
    at: action.at ?? null,
    atText: formatTimestamp(action.at),
    tone: reversible ? "calm" : "danger",
  };
}

/**
 * Build a receipt view: per-action audit rows, the undo countdown and
 * irreversible warnings.
 *
 * @param {unknown} receipt
 * @param {{ now?: unknown }} [options]
 * @returns {Object}
 */
export function buildReceiptView(receipt, options = {}) {
  const now = options.now ?? Date.now();
  const source = isObject(receipt) ? receipt : {};
  const state = firstString(source.state) ?? "not_reversible";
  const ttl = countdown(source.undo_expires_at ?? source.undoExpiresAt, now);
  const reversibleCount = asArray(source.actions).filter((action) => action.reversible === true).length;
  const compensatedCount = asArray(source.actions).filter((action) => action.compensated === true).length;
  const irreversibleActions = asArray(source.actions).filter((action) => action.reversible !== true);
  const remainingReversible = asArray(source.actions).filter(
    (action) => action.reversible === true && action.compensated !== true,
  ).length;
  const canUndo = state === "available" && !ttl.expired && !ttl.missing && remainingReversible > 0;
  let undoReason = null;
  if (state === "failed") {
    undoReason = "Undo failed; some changes may remain. Review the affected paths.";
  } else if (state === "undone") {
    undoReason = "This receipt was already undone.";
  } else if (state === "expired" || ttl.expired) {
    undoReason = "The undo window has expired.";
  } else if (state === "not_reversible") {
    undoReason = "This receipt records no reversible actions.";
  } else if (state !== "available") {
    undoReason = `Undo is ${formatState(state).toLowerCase()}.`;
  } else if (remainingReversible === 0) {
    undoReason = "No reversible actions remain.";
  } else if (ttl.missing) {
    undoReason = "No undo window was recorded.";
  }
  const actions = asArray(source.actions).map((action, index) => receiptActionView(action, index, canUndo));
  const costMicros = actions.reduce((sum, action) => sum + action.costMicros, 0);
  const durationMs = actions.reduce((sum, action) => sum + (action.durationMs ?? 0), 0);
  const irreversibleCount = irreversibleActions.length;
  const irreversibleWarning = irreversibleCount
    ? `${irreversibleCount} action${irreversibleCount === 1 ? "" : "s"} cannot be undone.`
    : null;
  const warnings = [];
  if (irreversibleWarning) warnings.push(irreversibleWarning);
  if (state === "failed") warnings.push("Undo failed; manual repair may be required.");
  if (state === "expired" || ttl.expired) warnings.push("The undo window has expired.");
  if (compensatedCount) warnings.push(`${compensatedCount} action${compensatedCount === 1 ? "" : "s"} already compensated.`);

  return {
    id: firstString(source.id) ?? "unknown",
    taskId: firstString(source.task_id, source.taskId),
    state,
    stateLabel: formatState(state),
    stateTone: stateTone(state),
    createdAt: source.created_at ?? source.createdAt ?? null,
    createdText: formatTimestamp(source.created_at ?? source.createdAt),
    undoExpiresAt: source.undo_expires_at ?? source.undoExpiresAt ?? null,
    undoExpiresText: formatTimestamp(source.undo_expires_at ?? source.undoExpiresAt),
    undoneAt: source.undone_at ?? source.undoneAt ?? null,
    undoneText: formatTimestamp(source.undone_at ?? source.undoneAt),
    actions,
    actionCount: actions.length,
    reversibleCount,
    irreversibleCount,
    compensatedCount,
    remainingReversible,
    totals: {
      costMicros,
      costText: formatCost(costMicros),
      durationMs,
      durationText: formatDuration(durationMs),
      actionCount: actions.length,
    },
    undo: {
      ...ttl,
      available: canUndo,
      canUndo,
      reason: undoReason,
      remaining: remainingReversible,
      windowStart: source.created_at ?? source.createdAt ?? null,
      windowStartText: formatTimestamp(source.created_at ?? source.createdAt),
      buttonLabel: remainingReversible > 0
        ? `Undo ${remainingReversible} reversible action${remainingReversible === 1 ? "" : "s"}`
        : "Undo receipt",
    },
    irreversible: {
      count: irreversibleCount,
      actions: irreversibleActions.map((action, index) =>
        receiptActionView(action, index, false),
      ),
      hasIrreversible: irreversibleCount > 0,
      warning: irreversibleWarning,
    },
    warnings,
    empty:
      !isObject(receipt) ||
      (!source.id &&
        !source.task_id &&
        !source.created_at &&
        asArray(source.actions).length === 0),
  };
}

/**
 * Build a pairing view: 6-digit code, TTL and lifecycle state.
 *
 * @param {unknown} session
 * @param {{ now?: unknown, state?: string, error?: unknown }} [options]
 * @returns {Object}
 */
export function buildPairingView(session, options = {}) {
  const now = options.now ?? Date.now();
  const source = isObject(session) ? session : {};
  const ttl = countdown(source.expires_at ?? source.expiresAt, now);
  const code = firstString(source.code) ?? "——————";
  const formattedCode = /^\d{6}$/.test(code) ? `${code.slice(0, 3)} ${code.slice(3)}` : code;
  let state = firstString(options.state, source.state) ?? null;
  if (!state) {
    if (source.revoked === true) state = "revoked";
    else if (source.claimed === true) state = "claimed";
    else if (ttl.expired) state = "expired";
    else state = "pending";
  }
  if (state === "pending" && ttl.expired) state = "expired";
  if (options.error) state = "error";
  const error = options.error
    ? typeof options.error === "string"
      ? options.error
      : firstString(options.error.message) ?? "Pairing failed."
    : null;
  const endpoint = firstString(source.endpoint, source.url);
  const hasQr = Boolean(source.qr_svg || source.qrSvg);
  const empty =
    !isObject(session) || (!source.sid && !source.code && !source.endpoint && !source.expires_at);
  let instructions;
  if (state === "claimed") {
    instructions = "Paired. The client can now use its capability token.";
  } else if (state === "expired") {
    instructions = "This pairing code expired. Create a new pairing session.";
  } else if (state === "revoked") {
    instructions = "This pairing session was revoked.";
  } else if (state === "error") {
    instructions = error ?? "Pairing failed.";
  } else if (endpoint) {
    instructions = `Open ${endpoint} on your phone and enter code ${formattedCode}.`;
  } else {
    instructions = `Enter code ${formattedCode} on the device you want to pair.`;
  }
  return {
    sid: firstString(source.sid, source.id),
    code,
    formattedCode,
    endpoint,
    connectionMode: firstString(source.connection_mode, source.connectionMode) ?? "quick",
    protocolVersion: asNumber(source.protocol_version ?? source.protocolVersion),
    createdAt: source.created_at ?? source.createdAt ?? null,
    expiresAt: source.expires_at ?? source.expiresAt ?? null,
    expiresText: formatTimestamp(source.expires_at ?? source.expiresAt),
    ttl,
    state,
    stateLabel: formatState(state),
    stateTone: stateTone(state),
    canCancel: !empty && state === "pending" && !ttl.expired,
    hasQr,
    qrNote: hasQr
      ? "QR code available on the desktop console."
      : "QR unavailable. Open the link and enter the 6-digit code shown here.",
    instructions,
    error,
    empty,
  };
}

/**
 * Build a device row view: online/offline state and capabilities.
 *
 * @param {unknown} device
 * @param {{ now?: unknown, role?: string }} [options]
 * @returns {Object}
 */
export function buildDeviceView(device, options = {}) {
  const now = options.now ?? Date.now();
  const role = normalizeRole(options.role);
  const source = isObject(device) ? device : {};
  const status = (firstString(source.status, source.state) ?? "offline").toLowerCase();
  const online = status === "online";
  const revoked = status === "revoked" || source.revoked === true;
  const offline = !online;
  const capabilities = Array.isArray(source.capabilities)
    ? source.capabilities.filter((item) => typeof item === "string" && item !== "")
    : [];
  const lastSeenAt = source.last_seen_at ?? source.lastSeenAt ?? null;
  const empty =
    !isObject(device) || (!source.id && !source.name && !source.platform && !source.status);
  return {
    id: firstString(source.id) ?? "unknown",
    name: firstString(source.name) ?? firstString(source.id) ?? "Unknown device",
    platform: firstString(source.platform) ?? "—",
    status,
    statusLabel: formatState(status),
    stateTone: stateTone(status),
    online,
    offline,
    revoked,
    capabilities,
    capabilityCount: capabilities.length,
    capabilityText: capabilities.length ? capabilities.join(", ") : "No capabilities reported",
    lastSeenAt,
    lastSeenText: formatRelativeTime(lastSeenAt, now),
    canRevoke: !empty && !revoked && (role === "owner" || role === "approver"),
    empty,
  };
}

/** @returns {string} A UI-safe tone for a state string. */
export { stateTone };
