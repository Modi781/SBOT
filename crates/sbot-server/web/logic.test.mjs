import test from "node:test";
import assert from "node:assert/strict";
import { performance } from "node:perf_hooks";

import {
  FEEDBACK_KINDS,
  INBOX_GROUPS,
  MAX_TIMELINE,
  OFFLINE_QUEUE_MAX,
  SUBSCRIPTION_KINDS,
  WATCH_ACTIONS,
  WATCH_CHANNEL_KINDS,
  applyEventsToState,
  applyPushToState,
  backoffDelay,
  budgetPercent,
  budgetStatus,
  canBatchApprove,
  costRows,
  canMigrateTask,
  canRetryTask,
  contextPackSourceCounts,
  countdownText,
  countdownUrgency,
  diagnosticsConfirmOptions,
  enqueueOfflineCommand,
  escapeHtml,
  eventKindToPushMethod,
  feedbackCandidateNotice,
  feedbackCreatesCandidate,
  feedbackKindLabel,
  feedbackKindView,
  feedbackStateLabel,
  filterProjects,
  filterSubscriptions,
  formatBytes,
  formatCost,
  formatDuration,
  formatJson,
  formatProjectMembers,
  formatRelativeTime,
  formatRisk,
  formatState,
  graphEdges,
  graphKindLabel,
  graphNodeLabel,
  groupGraphNodes,
  groupNotifications,
  groupReportCitations,
  healthStatusView,
  isQueueableRpc,
  isTerminalTaskState,
  memoryVersionSummary,
  mergeTaskEvents,
  normalizeCategory,
  normalizeContextSourceKind,
  opsBudgetView,
  opsProviderRows,
  opsWatchdogAlerts,
  parseContextSourceRows,
  parseProjectMembers,
  parseRpcError,
  privacyStatusView,
  projectItemGroups,
  projectListSummary,
  projectOverviewStats,
  projectPolicySummary,
  projectStatusLabel,
  safeJsonParse,
  SKILL_ARGUMENT_MAX,
  skillPermissionSummary,
  skillReuseBlockReason,
  skillStateLabel,
  skillStepRows,
  sliceTimeline,
  sortInboxByNeed,
  stopAllSummary,
  subscriptionKindLabel,
  subscriptionKindView,
  subscriptionStateLabel,
  suggestTaskExportPath,
  taskActions,
  threadTaskSummary,
  threadTriggerPreview,
  truncate,
  validateContextSourceDraft,
  validateProjectDraft,
  validateSubscriptionDraft,
  watchActionLabel,
  watchConditionSummary,
  watchFeedbackLabel,
  watchHitLabel,
  WATCH_HIT_FEEDBACKS,
  withoutOfflineCommand,
  workspaceExportSummary,
  workspacePurgeReady,
  workspacePurgeSummary,
} from "./logic.mjs";

const NOW = 1_700_000_000_000;
const nowIso = new Date(NOW).toISOString();
const ago = (ms) => new Date(NOW - ms).toISOString();

function notification(overrides) {
  return {
    id: "ntf_1",
    category: "needs_input",
    priority: "normal",
    title: "Title",
    body: "Body",
    why: "Because",
    state: "delivered",
    created_at: nowIso,
    ...overrides,
  };
}

function emptyState() {
  return {
    tasks: [],
    approvals: [],
    notifications: [],
    receiptsByTask: {},
    eventsByTask: {},
    deltas: {},
    lastSeq: 0,
    watchdogAlerts: [],
  };
}

function event(seq, kind, payload, aggregateId = "task_1") {
  return {
    v: 1,
    id: `evt_${seq}`,
    workspace_id: "ws_1",
    seq,
    ts: nowIso,
    kind,
    aggregate_id: aggregateId,
    payload,
  };
}

test("groupNotifications fills all six groups in PRD order", () => {
  const groups = groupNotifications([
    notification({ id: "a", category: "completed" }),
    notification({ id: "b", category: "needs_decision", priority: "high" }),
  ]);
  assert.deepEqual(
    INBOX_GROUPS.map((group) => group.key),
    ["needs_decision", "needs_input", "pending_approval", "silenced", "completed", "anomaly"],
  );
  assert.equal(groups.needs_decision.length, 1);
  assert.equal(groups.completed.length, 1);
  assert.equal(groups.anomaly.length, 0);
});

test("groupNotifications sorts by priority then recency and ignores unknown categories", () => {
  const groups = groupNotifications([
    notification({ id: "low", category: "needs_input", priority: "low", created_at: ago(1000) }),
    notification({ id: "high-old", category: "needs_input", priority: "high", created_at: ago(60_000) }),
    notification({ id: "high-new", category: "needs_input", priority: "high", created_at: ago(5000) }),
    notification({ id: "bogus", category: "nonsense" }),
    null,
  ]);
  assert.deepEqual(
    groups.needs_input.map((item) => item.id),
    ["high-new", "high-old", "low"],
  );
});

test("normalizeCategory accepts camelCase and hyphenated categories", () => {
  assert.equal(normalizeCategory("needs_decision"), "needs_decision");
  assert.equal(normalizeCategory("needsDecision"), "needs_decision");
  assert.equal(normalizeCategory("pending-approval"), "pending_approval");
  assert.equal(normalizeCategory(" NeedsInput "), "needs_input");
  assert.equal(normalizeCategory("unknown"), null);
  assert.equal(normalizeCategory(null), null);
});

test("sortInboxByNeed puts decisions before approvals and completed work last", () => {
  const sorted = sortInboxByNeed([
    notification({ id: "completed", category: "completed" }),
    notification({ id: "approval", category: "pending_approval" }),
    notification({ id: "anomaly", category: "anomaly", priority: "high" }),
    notification({ id: "input", category: "needs_input" }),
    notification({ id: "decision", category: "needs_decision" }),
    notification({ id: "silenced", category: "silenced" }),
  ]);
  assert.deepEqual(
    sorted.map((item) => item.id),
    ["decision", "input", "anomaly", "approval", "silenced", "completed"],
  );
});

test("formatRelativeTime covers recent, future and invalid values", () => {
  assert.equal(formatRelativeTime(ago(20_000), NOW), "just now");
  assert.equal(formatRelativeTime(ago(5 * 60_000), NOW), "5m ago");
  assert.equal(formatRelativeTime(ago(2 * 3_600_000), NOW), "2h ago");
  assert.equal(formatRelativeTime(ago(3 * 86_400_000), NOW), "3d ago");
  assert.equal(formatRelativeTime(new Date(NOW + 90_000).toISOString(), NOW), "in 1m");
  assert.equal(formatRelativeTime("not-a-date", NOW), "—");
  assert.match(formatRelativeTime(ago(30 * 86_400_000), NOW), /\w{3} \d{1,2}/);
});

test("formatRisk exposes text for every level and requires second code only for R3", () => {
  for (const level of ["R0", "R1", "R2", "R3"]) {
    const risk = formatRisk(level.toLowerCase());
    assert.equal(risk.level, level);
    assert.ok(risk.label.includes(level));
    assert.equal(risk.requiresSecondCode, level === "R3");
    assert.equal(risk.requiresApproval, level === "R2" || level === "R3");
  }
  const unknown = formatRisk("RX");
  assert.equal(unknown.unknown, true);
  assert.equal(unknown.tone, "danger");
  assert.equal(unknown.requiresSecondCode, true);
});

test("countdownText formats seconds, minutes, hours and expiry", () => {
  assert.equal(countdownText(new Date(NOW + 300_000).toISOString(), NOW), "5m 00s");
  assert.equal(countdownText(new Date(NOW + 59_000).toISOString(), NOW), "59s");
  assert.equal(countdownText(new Date(NOW + 7_200_000).toISOString(), NOW), "2h 00m");
  assert.equal(countdownText(new Date(NOW - 1).toISOString(), NOW), "expired");
  assert.equal(countdownText("nope", NOW), "—");
});

test("countdownUrgency turns red only during the final 60 seconds", () => {
  const calm = countdownUrgency(new Date(NOW + 60_001).toISOString(), NOW);
  assert.equal(calm.urgent, false);
  assert.equal(calm.red, false);
  const urgent = countdownUrgency(new Date(NOW + 60_000).toISOString(), NOW);
  assert.equal(urgent.urgent, true);
  assert.equal(urgent.red, true);
  assert.equal(urgent.tone, "danger");
  const expired = countdownUrgency(new Date(NOW).toISOString(), NOW);
  assert.equal(expired.expired, true);
  assert.equal(expired.urgent, false);
  assert.equal(expired.red, false);
});

test("mergeTaskEvents dedupes by seq, sorts ascending and does not mutate inputs", () => {
  const existing = [event(2, "run_delta", { delta: "b" }), event(1, "run_delta", { delta: "a" })];
  const incoming = [event(2, "run_delta", { delta: "b2" }), event(3, "run_delta", { delta: "c" })];
  const merged = mergeTaskEvents(existing, incoming, { cap: 1000 });
  assert.deepEqual(
    merged.map((item) => item.seq),
    [1, 2, 3],
  );
  assert.equal(merged[1].payload.delta, "b2");
  assert.equal(existing.length, 2);
  assert.equal(incoming.length, 2);
  assert.deepEqual(
    existing.map((item) => item.seq),
    [2, 1],
  );
});

test("mergeTaskEvents dedupes by id when seq is absent and keeps newest cap", () => {
  const noSeq = [
    { id: "e1", ts: ago(1000), payload: { n: 1 } },
    { id: "e1", ts: ago(1000), payload: { n: 2 } },
  ];
  const merged = mergeTaskEvents([], noSeq);
  assert.equal(merged.length, 1);
  assert.equal(merged[0].payload.n, 2);

  const capped = mergeTaskEvents([event(1), event(2)], [event(3), event(4)], { cap: 3 });
  assert.deepEqual(
    capped.map((item) => item.seq),
    [2, 3, 4],
  );
});

test("applyPushToState upserts tasks from task.updated and tracks lastSeq", () => {
  const push = {
    method: "task.updated",
    params: {
      seq: 7,
      event: event(7, "task_created", {
        task: { id: "task_1", title: "Research", state: "proposed" },
      }),
    },
  };
  const state = applyPushToState(emptyState(), push);
  assert.equal(state.tasks.length, 1);
  assert.equal(state.tasks[0].title, "Research");
  assert.equal(state.lastSeq, 7);
  assert.equal(state.eventsByTask.task_1.length, 1);

  const updated = applyPushToState(state, {
    method: "task.updated",
    params: {
      seq: 8,
      event: event(8, "task_state_changed", { task: { id: "task_1", state: "running" } }),
    },
  });
  assert.equal(updated.tasks[0].state, "running");
  assert.equal(updated.tasks.length, 1);
});

test("applyPushToState patches task state from a state-changed payload", () => {
  const initial = { ...emptyState(), tasks: [{ id: "task_1", title: "T", state: "running" }] };
  const next = applyPushToState(initial, {
    method: "task.updated",
    params: {
      seq: 2,
      event: event(2, "task_state_changed", { from: "running", to: "done" }),
    },
  });
  assert.equal(next.tasks[0].state, "done");
});

test("applyPushToState appends run deltas and dedupes their events", () => {
  const push = {
    method: "run.delta",
    params: {
      seq: 4,
      event: event(4, "run_delta", { task_id: "task_1", delta: "hello " }),
    },
  };
  const once = applyPushToState(emptyState(), push);
  assert.equal(once.deltas.task_1, "hello ");
  assert.equal(once.eventsByTask.task_1.length, 1);
  const twice = applyPushToState(once, push);
  assert.equal(twice.deltas.task_1, "hello hello ");
  assert.equal(twice.eventsByTask.task_1.length, 1);
});

test("applyPushToState upserts approvals on requested and decided pushes", () => {
  const approval = {
    id: "apr_1",
    task_id: "task_1",
    risk: "R2",
    state: "pending",
    action: { tool: "email.send", arguments: {} },
  };
  const requested = applyPushToState(emptyState(), {
    method: "approval.requested",
    params: { seq: 3, approval },
  });
  assert.equal(requested.approvals.length, 1);

  const decided = applyPushToState(requested, {
    method: "approval.decided",
    params: { seq: 4, approval: { ...approval, state: "approved" } },
  });
  assert.equal(decided.approvals.length, 1);
  assert.equal(decided.approvals[0].state, "approved");
});

test("applyPushToState upserts receipts and notifications", () => {
  const receipt = { id: "rcp_1", task_id: "task_1", actions: [], state: "available" };
  const withReceipt = applyPushToState(emptyState(), {
    method: "receipt.updated",
    params: { seq: 9, receipt },
  });
  assert.equal(withReceipt.receiptsByTask.task_1.id, "rcp_1");

  const notificationPush = {
    method: "notification.updated",
    params: {
      seq: 10,
      notification: notification({ id: "ntf_9", category: "needs_decision" }),
    },
  };
  const withNotification = applyPushToState(withReceipt, notificationPush);
  assert.equal(withNotification.notifications.length, 1);
  const replaced = applyPushToState(withNotification, {
    method: "notification.updated",
    params: {
      seq: 11,
      notification: notification({ id: "ntf_9", category: "needs_decision", state: "read" }),
    },
  });
  assert.equal(replaced.notifications.length, 1);
  assert.equal(replaced.notifications[0].state, "read");
});

test("applyPushToState heartbeat never regresses lastSeq", () => {
  const state = { ...emptyState(), lastSeq: 42 };
  const advanced = applyPushToState(state, {
    method: "heartbeat",
    params: { latest_seq: 50 },
  });
  assert.equal(advanced.lastSeq, 50);
  const stale = applyPushToState(advanced, {
    method: "heartbeat",
    params: { latest_seq: 10 },
  });
  assert.equal(stale.lastSeq, 50);
});

test("applyPushToState retains only the newest watchdog alerts", () => {
  let state = emptyState();
  for (let i = 1; i <= 55; i += 1) {
    state = applyPushToState(state, {
      method: "watchdog.alert",
      params: { seq: i, alert: { message: `alert ${i}` } },
    });
  }
  assert.equal(state.watchdogAlerts.length, 50);
  assert.equal(state.watchdogAlerts.at(-1).message, "alert 55");
  assert.equal(state.watchdogAlerts.at(-1).seq, 55);
});

test("applyEventsToState replays sync events through the same reducer", () => {
  const events = [
    event(1, "task_created", { task: { id: "task_1", title: "A", state: "proposed" } }),
    event(2, "run_delta", { task_id: "task_1", delta: "chunk" }, "run_1"),
    event(3, "approval_requested", {
      approval: {
        id: "apr_1",
        task_id: "task_1",
        risk: "R3",
        state: "pending",
        action: { tool: "shell.run" },
      },
    }),
  ];
  const state = applyEventsToState(emptyState(), events);
  assert.equal(state.lastSeq, 3);
  assert.equal(state.tasks.length, 1);
  assert.equal(state.deltas.task_1, "chunk");
  assert.equal(state.approvals.length, 1);
  assert.equal(state.eventsByTask.task_1.length, 3);
});

test("eventKindToPushMethod mirrors the documented daemon mapping", () => {
  assert.equal(eventKindToPushMethod("task_state_changed"), "task.updated");
  assert.equal(eventKindToPushMethod("run_delta"), "run.delta");
  assert.equal(eventKindToPushMethod("tool_call_finished"), "run.tool_call");
  assert.equal(eventKindToPushMethod("approval_requested"), "approval.requested");
  assert.equal(eventKindToPushMethod("receipt_updated"), "receipt.updated");
  assert.equal(eventKindToPushMethod("memory_updated"), "event");
});

test("parseRpcError maps auth, policy and local-only failures", () => {
  const expired = parseRpcError({ code: 40102, message: "token expired" });
  assert.equal(expired.kind, "token_expired");
  assert.equal(expired.authRequired, true);

  const denied = parseRpcError({ code: 40301, message: "policy_denied" });
  assert.equal(denied.kind, "policy_denied");
  assert.equal(denied.localOnly, false);

  const local = parseRpcError({ code: 40301, message: "local-only operation" });
  assert.equal(local.kind, "local_only");
  assert.equal(local.localOnly, true);
  assert.match(local.message, /local desktop console/);

  const raw = parseRpcError({ code: 50001, message: "boom", data: { why: "x" } });
  assert.equal(raw.kind, "internal");
  assert.equal(raw.retryable, true);
  assert.deepEqual(raw.data, { why: "x" });
});

test("parseRpcError handles strings, null and malformed values", () => {
  assert.equal(parseRpcError(null), null);
  assert.equal(parseRpcError(undefined), null);
  assert.equal(parseRpcError("network down").message, "network down");
  const malformed = parseRpcError({ code: "nope", message: "" });
  assert.equal(malformed.code, null);
  assert.equal(malformed.message, "Request failed.");
});

test("canBatchApprove allows only pending R2 approvals", () => {
  assert.equal(canBatchApprove({ risk: "R2", state: "pending" }), true);
  assert.equal(canBatchApprove({ risk: "r2", state: "pending" }), true);
  assert.equal(canBatchApprove({ risk: "R3", state: "pending" }), false);
  assert.equal(canBatchApprove({ risk: "R1", state: "pending" }), false);
  assert.equal(canBatchApprove({ risk: "R0", state: "pending" }), false);
  assert.equal(canBatchApprove({ risk: "R2", state: "approved" }), false);
  assert.equal(canBatchApprove(null), false);
});

test("budgetStatus reports used, remaining and overspend", () => {
  assert.deepEqual(budgetStatus(2, 5), {
    used: 2,
    budget: 5,
    remaining: 3,
    exceeded: false,
    tone: "calm",
    text: "2/5",
  });
  assert.equal(budgetStatus(5, 5).tone, "warn");
  const over = budgetStatus(6, 5);
  assert.equal(over.exceeded, true);
  assert.equal(over.tone, "danger");
  assert.equal(over.remaining, 0);
  assert.equal(budgetStatus("bad", "bad").text, "0/0");
});

test("budgetPercent reports unset, partial and over-budget usage", () => {
  assert.equal(budgetPercent(500, 2000), 25);
  assert.equal(budgetPercent(2000, 2000), 100);
  assert.equal(budgetPercent(3000, 2000), 150);
  assert.equal(budgetPercent("500", "2000"), 25);
  assert.equal(budgetPercent(0, 2000), 0);
  assert.equal(budgetPercent(-10, 2000), 0);
  assert.equal(budgetPercent(500, null), null);
  assert.equal(budgetPercent(500, 0), null);
  assert.equal(budgetPercent("bad", 2000), null);
});

test("costRows normalizes each dimension and ignores unknown sources", () => {
  const summary = {
    by_task: [{ name: "Fix bug", micros: "120", calls: "2" }],
    by_model: [{ name: "mock", micros: 5, calls: 1 }],
    by_tool: [{ name: "shell", micros: 7, calls: 1 }],
    by_workspace: [{ name: "Home", micros: 12, calls: 3 }],
    by_day: [{ date: "2026-12-04", micros: 9, calls: 1 }],
  };
  assert.deepEqual(costRows(summary, "task"), [
    { key: "task:0:Fix bug", name: "Fix bug", micros: 120, calls: 2 },
  ]);
  assert.deepEqual(costRows(summary, "day"), [
    { key: "day:0:2026-12-04", name: "2026-12-04", micros: 9, calls: 1 },
  ]);
  assert.equal(costRows(summary, "model")[0].name, "mock");
  assert.equal(costRows(summary, "tool")[0].micros, 7);
  assert.equal(costRows(summary, "workspace")[0].calls, 3);
  assert.deepEqual(costRows(summary, "unknown"), []);
  assert.deepEqual(costRows(null, "task"), []);
  assert.deepEqual(costRows({ by_task: "nope" }, "task"), []);
  assert.deepEqual(costRows({ by_task: [null] }, "task"), [
    { key: "task:0:unknown", name: "unknown", micros: 0, calls: 0 },
  ]);
});

test("formatCost and formatDuration are deterministic and compact", () => {
  assert.equal(formatCost(0), "$0.00");
  assert.equal(formatCost(1234), "$0.0012");
  assert.equal(formatCost(150_000), "$0.150");
  assert.equal(formatCost(1_240_000), "$1.24");
  assert.equal(formatCost("bad"), "—");

  assert.equal(formatDuration(250), "250ms");
  assert.equal(formatDuration(1500), "1.5s");
  assert.equal(formatDuration(65_000), "1m 5s");
  assert.equal(formatDuration(3_720_000), "1h 2m");
  assert.equal(formatDuration(null), "—");
});

test("formatState humanizes task and memory states", () => {
  assert.equal(formatState("waiting_approval"), "Waiting approval");
  assert.equal(formatState("co_drive"), "Co-drive");
  assert.equal(formatState("archived"), "Archived");
  assert.equal(formatState("custom_state"), "Custom State");
  assert.equal(formatState(null), "Unknown");
});

test("text helpers truncate, escape and parse JSON safely", () => {
  assert.equal(truncate("abcdef", 4), "abc…");
  assert.equal(truncate("abc", 10), "abc");
  assert.equal(escapeHtml('<b>&"\''), "&lt;b&gt;&amp;&quot;&#39;");
  assert.deepEqual(safeJsonParse('{"a":1}'), { ok: true, value: { a: 1 }, error: null });
  assert.equal(safeJsonParse("{bad").ok, false);
  assert.equal(safeJsonParse("   ").error, "Empty input");
  assert.equal(formatJson({ a: 1 }), '{\n  "a": 1\n}');
});

test("sliceTimeline returns the newest window and hidden count", () => {
  const events = [1, 2, 3, 4, 5].map((seq) => event(seq, "run_delta", {}));
  const sliced = sliceTimeline(events, 2);
  assert.deepEqual(
    sliced.visible.map((item) => item.seq),
    [4, 5],
  );
  assert.equal(sliced.hidden, 3);
  assert.equal(sliced.total, 5);
  assert.deepEqual(sliceTimeline(null, 10), { visible: [], hidden: 0, total: 0 });
});

test("backoffDelay grows exponentially, respects max and jitter bounds", () => {
  const flat = (attempt, random) =>
    backoffDelay(attempt, { base: 1000, max: 15_000, jitter: 0.2, random: () => random });
  assert.equal(flat(0, 0.5), 1000);
  assert.equal(flat(1, 0.5), 2000);
  assert.equal(flat(2, 0.5), 4000);
  assert.equal(flat(10, 0.5), 15_000);
  assert.equal(flat(0, 0), 800);
  assert.equal(flat(0, 1), 1200);
  assert.equal(flat(10, 1), 15_000);
});

test("remote reconnect backoff stays under 2s on the first attempt and caps", () => {
  const delay = (attempt, random) =>
    backoffDelay(attempt, { base: 1000, max: 15_000, jitter: 0.2, random: () => random });
  // The first retry must land under the <2s reconnect budget even with the
  // maximum positive jitter.
  for (const random of [0, 0.5, 1]) {
    assert.ok(delay(0, random) < 2000, `first retry must be <2s (random=${random})`);
  }
  const delays = Array.from({ length: 12 }, (_, attempt) => delay(attempt, 1));
  for (let index = 1; index < delays.length; index += 1) {
    assert.ok(
      delays[index] >= delays[index - 1],
      `delay must be non-decreasing at attempt ${index}: ${delays[index - 1]} -> ${delays[index]}`,
    );
  }
  assert.equal(delays[0], 1200);
  assert.equal(delays.at(-1), 15_000);
  assert.ok(delays.every((value) => value <= 15_000));
});

test("applyEventsToState keeps a 1000-event timeline ordered and capped", () => {
  const kinds = ["run_delta", "tool_call_started", "tool_call_finished", "task_state_changed"];
  const events = Array.from({ length: MAX_TIMELINE }, (_, index) => {
    const seq = index + 1;
    const kind = kinds[index % kinds.length];
    const payload =
      kind === "run_delta"
        ? { run_id: "run_1", task_id: "task_1", delta: `chunk-${seq}` }
        : kind === "task_state_changed"
          ? { task_id: "task_1", to: "running" }
          : { run_id: "run_1", task_id: "task_1", tool: "shell.exec" };
    return event(seq, kind, payload);
  });

  const started = performance.now();
  const state = applyEventsToState(emptyState(), events);
  const elapsed = performance.now() - started;
  const timeline = state.eventsByTask.task_1;

  assert.ok(elapsed < 500, `1000-event timeline took ${elapsed.toFixed(1)}ms, budget 500ms`);
  assert.equal(MAX_TIMELINE, 1000);
  assert.equal(timeline.length, MAX_TIMELINE);
  assert.equal(timeline[0].seq, 1);
  assert.equal(timeline.at(-1).seq, MAX_TIMELINE);
  assert.ok(
    timeline.every((item, index) => index === 0 || item.seq > timeline[index - 1].seq),
    "timeline must stay in ascending seq order",
  );

  const next = applyEventsToState(state, [
    event(MAX_TIMELINE + 1, "run_delta", { run_id: "run_1", task_id: "task_1", delta: "tail" }),
  ]);
  assert.equal(next.eventsByTask.task_1.length, MAX_TIMELINE);
  assert.equal(next.eventsByTask.task_1[0].seq, 2);
  assert.equal(next.eventsByTask.task_1.at(-1).seq, MAX_TIMELINE + 1);
});

test("mergeTaskEvents handles 1000 items within a generous bound", () => {
  const events = Array.from({ length: MAX_TIMELINE + 50 }, (_, index) =>
    event(index + 1, "run_delta", {}),
  ).reverse();
  const started = performance.now();
  const merged = mergeTaskEvents([], events);
  const elapsed = performance.now() - started;

  assert.ok(elapsed < 500, `mergeTaskEvents took ${elapsed.toFixed(1)}ms, budget 500ms`);
  assert.equal(merged.length, MAX_TIMELINE);
  assert.equal(merged[0].seq, 51);
  assert.equal(merged.at(-1).seq, MAX_TIMELINE + 50);
});

test("taskActions mirrors allowed task transitions", () => {
  assert.deepEqual(taskActions("running"), {
    canPause: true,
    canResume: false,
    canStop: true,
    canSend: true,
  });
  assert.equal(taskActions("paused").canResume, true);
  assert.equal(taskActions("waiting_input").canResume, true);
  assert.equal(taskActions("done").canStop, false);
  assert.equal(taskActions("done").canSend, false);
  assert.equal(isTerminalTaskState("failed"), true);
  assert.equal(isTerminalTaskState("running"), false);
  assert.equal(canMigrateTask("blocked"), true);
  assert.equal(canMigrateTask("paused"), true);
  assert.equal(canMigrateTask("proposed"), true);
  assert.equal(canMigrateTask("waiting_input"), true);
  assert.equal(canMigrateTask("running"), false);
  assert.equal(canMigrateTask("waiting_approval"), false);
  assert.equal(canMigrateTask("done"), false);
});

test("feedback helpers expose labeled kinds and comment requirements", () => {
  assert.deepEqual(
    FEEDBACK_KINDS.map((kind) => kind.value),
    ["up", "down", "correction", "remember", "forget"],
  );
  for (const kind of FEEDBACK_KINDS) {
    assert.equal(feedbackKindView(kind.value), kind);
    assert.equal(feedbackKindLabel(kind.value), kind.label);
  }
  assert.equal(feedbackKindView("correction").requiresComment, true);
  assert.equal(feedbackKindView("remember").requiresComment, true);
  assert.equal(feedbackKindView("forget").requiresComment, true);
  assert.equal(feedbackKindView("up").requiresComment, false);
  assert.equal(feedbackKindView("down").requiresComment, false);
  assert.equal(feedbackKindLabel("up"), "Good");
  assert.equal(feedbackKindLabel("down"), "Bad");

  // Unknown or missing values degrade to a readable label instead of throwing.
  assert.equal(feedbackKindLabel("mystery"), "mystery");
  assert.equal(feedbackKindView(undefined).label, "Unknown");
  assert.equal(feedbackKindView("mystery").requiresComment, false);

  assert.equal(feedbackStateLabel("new"), "New");
  assert.equal(feedbackStateLabel("linked"), "Linked");
  assert.equal(feedbackStateLabel("processed"), "Processed");
  assert.equal(feedbackStateLabel("dismissed"), "Dismissed");
  assert.equal(feedbackStateLabel(undefined), "Unknown");
  assert.equal(feedbackStateLabel("custom"), "custom");
});

test("only actionable feedback kinds produce candidate notices", () => {
  for (const kind of FEEDBACK_KINDS) {
    assert.equal(
      feedbackCreatesCandidate(kind.value),
      kind.value === "correction" || kind.value === "remember" || kind.value === "forget",
    );
  }
  assert.equal(feedbackCreatesCandidate("up"), false);
  assert.equal(feedbackCreatesCandidate("down"), false);
  assert.equal(feedbackCreatesCandidate(undefined), false);

  const notice = feedbackCandidateNotice("mem_01");
  assert.match(notice, /mem_01/);
  assert.match(notice, /Review in Memory/);
  assert.match(feedbackCandidateNotice(undefined), /Review in Memory/);
});

test("applyPushToState patches an approval decision from a partial push", () => {
  const base = {
    ...emptyState(),
    approvals: [
      {
        id: "apr_1",
        task_id: "task_1",
        risk: "R3",
        state: "pending",
        action: { tool: "shell.run" },
      },
    ],
  };
  const next = applyPushToState(base, {
    method: "approval.decided",
    params: {
      seq: 12,
      event: {
        ...event(12, "approval_decided", {
          approval_id: "apr_1",
          decision: { kind: "reject", reason: "not now" },
          decided_by: "local",
          second_confirmed: true,
        }),
        aggregate_id: "apr_1",
      },
    },
  });
  assert.equal(next.approvals[0].state, "rejected");
  assert.deepEqual(next.approvals[0].decision, { kind: "reject", reason: "not now" });
  assert.equal(next.approvals[0].decided_by, "local");
  assert.equal(next.approvals[0].second_confirmed, true);
});

test("parseRpcError detects LocalOnly in data without a code", () => {
  const info = parseRpcError({ message: "rejected", data: { kind: "LocalOnly" } });
  assert.equal(info.localOnly, true);
  assert.equal(info.kind, "local_only");
});

test("applyPushToState tolerates missing or malformed pushes", () => {
  const state = emptyState();
  assert.equal(applyPushToState(state, null).lastSeq, 0);
  assert.equal(applyPushToState(undefined, { method: "heartbeat", params: {} }).lastSeq, 0);
  assert.equal(applyPushToState(state, { method: 42 }).tasks.length, 0);
});

test("canRetryTask covers failed, cancelled, rejected and blocked states", () => {
  for (const state of ["failed", "cancelled", "rejected", "blocked"]) {
    assert.equal(canRetryTask(state), true, state);
  }
  for (const state of ["done", "running", "paused", "waiting_input", "proposed"]) {
    assert.equal(canRetryTask(state), false, state);
  }
  assert.equal(canRetryTask(null), false);
});

test("suggestTaskExportPath sanitizes ids and switches extensions", () => {
  assert.equal(suggestTaskExportPath("task_01 ABC", "markdown"), "~/sbot-task-task_01-ABC.md");
  assert.equal(suggestTaskExportPath("task_01", "json"), "~/sbot-task-task_01.json");
  assert.equal(suggestTaskExportPath("", "unknown"), "~/sbot-task-task.md");
});

test("groupReportCitations deduplicates labels and counts runs", () => {
  const groups = groupReportCitations([
    { report: { citations: ["pricing.md", "  ", "pricing.md", "brief.pdf"] } },
    { report: { citations: ["brief.pdf", "notes.txt"] } },
    { report: { citations: ["brief.pdf", 42] } },
    { report: null },
  ]);
  assert.deepEqual(groups, [
    { label: "pricing.md", count: 1 },
    { label: "brief.pdf", count: 3 },
    { label: "notes.txt", count: 1 },
  ]);
  assert.deepEqual(groupReportCitations(null), []);
});

test("memoryVersionSummary formats version rows with a fallback", () => {
  const summary = memoryVersionSummary(
    {
      version: 4,
      title: "Deployment target",
      state: "active",
      edited_by: "alice",
      created_at: ago(120_000),
    },
    NOW,
  );
  assert.equal(summary.label, "v4");
  assert.equal(summary.title, "Deployment target");
  assert.equal(summary.meta, "alice · 2m ago");
  assert.equal(summary.state, "active");
  const fallback = memoryVersionSummary({}, NOW);
  assert.equal(fallback.label, "v?");
  assert.equal(fallback.title, "Untitled memory");
  assert.equal(fallback.meta, "unknown · —");
});

test("context source validation mirrors daemon path and URL rules", () => {
  assert.equal(validateContextSourceDraft("file", "docs/brief.md"), null);
  assert.equal(validateContextSourceDraft("folder", "docs/research"), null);
  assert.equal(validateContextSourceDraft("file", "/etc/passwd"), "File and folder sources must be workspace-relative.");
  assert.equal(validateContextSourceDraft("file", "../secrets"), "Parent-directory segments are not allowed.");
  assert.equal(validateContextSourceDraft("folder", "docs\\research"), "Use forward slashes in workspace-relative paths.");
  assert.equal(validateContextSourceDraft("url", "https://example.com/brief"), null);
  assert.equal(validateContextSourceDraft("url", "ftp://example.com/brief"), "Only http(s) URLs are allowed.");
  assert.equal(validateContextSourceDraft("url", "https://user:pass@example.com"), "URL credentials are not allowed.");
  assert.equal(normalizeContextSourceKind("URL"), "url");
  assert.equal(normalizeContextSourceKind("nonsense"), "file");
});

test("parseContextSourceRows skips blanks and reports labelled errors", () => {
  const parsed = parseContextSourceRows([
    { kind: "file", uri: " docs/brief.md ", label: "Brief" },
    { kind: "folder", uri: "docs/research" },
    { kind: "url", uri: "" },
    { kind: "url", uri: "", label: "Broken" },
    { kind: "url", uri: "https://example.com" },
  ]);
  assert.equal(parsed.ok, false);
  assert.equal(parsed.sources.length, 3);
  assert.deepEqual(parsed.sources[0], { kind: "file", uri: "docs/brief.md", label: "Brief" });
  assert.deepEqual(parsed.sources[1], { kind: "folder", uri: "docs/research" });
  assert.deepEqual(parsed.errors, ["Source 4: enter a URI."]);
  assert.deepEqual(parseContextSourceRows(null).ok, false);
});

test("contextPackSourceCounts counts by kind and total", () => {
  assert.deepEqual(
    contextPackSourceCounts({
      sources: [
        { kind: "file", uri: "a.md" },
        { kind: "folder", uri: "docs" },
        { kind: "url", uri: "https://example.com" },
        { kind: "file", uri: "b.md" },
      ],
    }),
    { file: 2, folder: 1, url: 1, total: 4 },
  );
  assert.deepEqual(contextPackSourceCounts(null), { file: 0, folder: 0, url: 0, total: 0 });
});

test("stopAllSummary reports stopped and failed counts", () => {
  assert.deepEqual(stopAllSummary({ stopped: ["t1", "t2"], failed: [] }), {
    stopped: 2,
    failed: 0,
    text: "Stopped 2 tasks.",
  });
  assert.deepEqual(
    stopAllSummary({
      stopped: ["t1"],
      failed: [{ task_id: "t2", error: "invalid state" }],
    }),
    { stopped: 1, failed: 1, text: "Stopped 1 task, 1 failed." },
  );
  assert.deepEqual(stopAllSummary({ stopped: [], failed: [] }), {
    stopped: 0,
    failed: 0,
    text: "No running tasks to stop.",
  });
  assert.deepEqual(stopAllSummary(null), {
    stopped: 0,
    failed: 0,
    text: "No running tasks to stop.",
  });
});

test("privacyStatusView normalizes status fields and retention labels", () => {
  const view = privacyStatusView({
    local_first: true,
    telemetry: "disabled",
    telemetry_opt_in_required: true,
    diagnostics_redacted: true,
    diagnostics_confirmation: true,
    data_retention_days: 7,
    model_data_policy: "Only run input.",
    export_targets: ["task.export", "memory.export"],
    delete_targets: ["task.purge"],
  });
  assert.equal(view.localFirst, true);
  assert.equal(view.telemetry, "disabled");
  assert.match(view.telemetryLabel, /opt-in required/);
  assert.equal(view.diagnosticsRedacted, true);
  assert.equal(view.diagnosticsConfirmation, true);
  assert.equal(view.retentionDays, 7);
  assert.equal(view.retentionLabel, "7 days");
  assert.equal(view.modelDataPolicy, "Only run input.");
  assert.deepEqual(view.exportTargets, ["task.export", "memory.export"]);
  assert.deepEqual(view.deleteTargets, ["task.purge"]);

  assert.equal(privacyStatusView({ data_retention_days: 0 }).retentionLabel, "disabled (no scheduled cleanup)");
  assert.equal(privacyStatusView({ data_retention_days: 1 }).retentionLabel, "1 day");
  assert.equal(privacyStatusView({ data_retention_days: -5 }).retentionDays, 0);
  const fallback = privacyStatusView(null);
  assert.equal(fallback.retentionDays, 30);
  assert.equal(fallback.telemetry, "disabled");
  assert.match(fallback.modelDataPolicy, /no background file uploads/);
  assert.deepEqual(fallback.exportTargets, []);
  assert.deepEqual(fallback.deleteTargets, []);
});

test("formatBytes uses binary units and bounds invalid input", () => {
  assert.equal(formatBytes(0), "0 B");
  assert.equal(formatBytes(900), "900 B");
  assert.equal(formatBytes(2048), "2.0 KiB");
  assert.equal(formatBytes(5 * 1024 * 1024), "5.0 MiB");
  assert.equal(formatBytes(20 * 1024 * 1024), "20 MiB");
  assert.equal(formatBytes(null), "—");
  assert.equal(formatBytes(-1), "—");
});

test("healthStatusView summarizes health.status without trusting raw fields", () => {
  const view = healthStatusView({
    generated_at: nowIso,
    server: {
      uptime_secs: 125,
      version: "0.1.0",
      tls: false,
      tunnel_mode: "quick",
      tunnel_demo_only: true,
      model_name: "mock/test",
    },
    providers: [{ role: "worker", model: "mock/test" }, { role: "judge", model: null }],
    channels: [{ id: "ch_1", kind: "feishu", name: "Alerts", enabled: true }],
    devices: {
      total: 3,
      online: 1,
      offline: 1,
      stale: 1,
      revoked: 1,
      devices: [
        {
          id: "dev_1",
          name: "Laptop",
          status: "online",
          last_seen_at: nowIso,
          capabilities: ["shell"],
        },
      ],
    },
    watchdog: { running: true, last_tick_at: nowIso, active_runs: 2, alerts: 4 },
    storage: {
      integrity_ok: true,
      foreign_key_violations: 0,
      db_bytes: 4096,
      data_dir: "/tmp/sbot",
      workspace_root: "/tmp/work",
    },
    pairing: { role: "local", controller: null, viewers: 1, stale: false },
    warnings: ["channels unavailable"],
  });
  assert.equal(view.uptimeLabel, "2m 5s");
  assert.equal(view.version, "0.1.0");
  assert.equal(view.tlsLabel, "disabled");
  assert.equal(view.tunnelLabel, "quick (demo-only)");
  assert.equal(view.modelLabel, "mock/test");
  assert.deepEqual(view.providers, [
    { role: "worker", model: "mock/test" },
    { role: "judge", model: "not configured" },
  ]);
  assert.equal(view.channels[0].status, "enabled");
  assert.equal(view.channels[0].name, "Alerts");
  assert.equal(view.deviceCounts.total, 3);
  assert.equal(view.deviceCounts.stale, 1);
  assert.match(view.deviceSummary, /3 total · 1 online · 1 offline · 1 stale/);
  assert.equal(view.deviceItems[0].capabilities[0], "shell");
  assert.equal(view.watchdogLabel, "running");
  assert.equal(view.alertCount, 4);
  assert.equal(view.storageOk, true);
  assert.equal(view.dbBytesLabel, "4.0 KiB");
  assert.equal(view.foreignKeyViolations, 0);
  assert.equal(view.pairingController, "local");
  assert.equal(view.pairingViewers, 1);
  assert.deepEqual(view.warnings, ["channels unavailable"]);

  const fallback = healthStatusView(null);
  assert.equal(fallback.version, "—");
  assert.equal(fallback.modelLabel, "not configured");
  assert.equal(fallback.tunnelLabel, "off");
  assert.equal(fallback.storageOk, false);
  assert.equal(fallback.dbBytesLabel, "—");
  assert.deepEqual(fallback.channels, []);
  assert.equal(fallback.deviceCounts.total, 0);
});

test("diagnosticsConfirmOptions demands a review checkbox", () => {
  const options = diagnosticsConfirmOptions();
  assert.equal(options.title, "Export diagnostics bundle?");
  assert.equal(options.confirmLabel, "Export bundle");
  assert.match(options.body, /redacted/);
  assert.match(options.body, /task titles, counts and paths/);
  assert.match(options.body, /Review it before sharing/);
  assert.equal(
    options.requireCheckbox,
    "I understand the bundle may contain local metadata and will review it before sharing.",
  );
});

test("offline queue allowlist covers only safe idempotent mutations", () => {
  for (const method of [
    "task.stop",
    "task.stop_all",
    "task.pause",
    "task.resume",
    "memory.update",
    "settings.update",
  ]) {
    assert.equal(isQueueableRpc(method), true, method);
  }
  for (const method of [
    "task.create",
    "task.retry",
    "task.purge",
    "approval.respond",
    "approval.batch_respond",
    "receipt.undo",
    "pairing.create",
    "pairing.claim",
    "pairing.revoke",
    "email.send",
    "email.draft",
    "memory.delete",
    "sync.since",
    "",
  ]) {
    assert.equal(isQueueableRpc(method), false, method);
  }
  assert.equal(isQueueableRpc(null), false);
  assert.equal(isQueueableRpc(undefined), false);
  assert.equal(isQueueableRpc({ method: "task.stop" }), false);
});

test("enqueueOfflineCommand appends in FIFO order and assigns ids", () => {
  const first = enqueueOfflineCommand([], { method: "task.pause", params: { task_id: "a" } });
  assert.equal(first.accepted, true);
  assert.equal(first.dropped, false);
  assert.equal(first.queue.length, 1);
  assert.equal(first.queue[0].method, "task.pause");
  assert.equal(typeof first.queue[0].id, "string");
  assert.ok(first.queue[0].id.length > 0);
  assert.equal(Number.isNaN(Date.parse(first.queue[0].queued_at)), false);

  const second = enqueueOfflineCommand(first.queue, { method: "task.resume", params: { task_id: "a" } });
  assert.equal(second.accepted, true);
  assert.deepEqual(
    second.queue.map((entry) => entry.method),
    ["task.pause", "task.resume"],
  );
  assert.notEqual(second.queue[0].id, second.queue[1].id);
});

test("enqueueOfflineCommand does not mutate the input queue or supplied entry", () => {
  const queue = [{ id: "one", method: "task.stop", params: { task_id: "a" }, queued_at: "t0" }];
  const entry = { method: "memory.update", params: { memory_id: "b" } };
  const result = enqueueOfflineCommand(queue, entry);
  assert.equal(result.accepted, true);
  assert.equal(queue.length, 1);
  assert.equal(result.queue.length, 2);
  assert.equal(entry.id, undefined);
  assert.equal(entry.queued_at, undefined);
  assert.equal(result.queue[0].id, "one");
});

test("enqueueOfflineCommand keeps the newest intent and drops the oldest when full", () => {
  let queue = [];
  for (const taskId of ["a", "b", "c"]) {
    queue = enqueueOfflineCommand(queue, { method: "task.stop", params: { task_id: taskId } }, 2).queue;
  }
  assert.deepEqual(
    queue.map((entry) => entry.params.task_id),
    ["b", "c"],
  );

  const overflow = enqueueOfflineCommand(queue, { method: "task.pause", params: { task_id: "d" } }, 2);
  assert.equal(overflow.accepted, true);
  assert.equal(overflow.dropped, true);
  assert.deepEqual(
    overflow.queue.map((entry) => entry.params.task_id),
    ["c", "d"],
  );
  assert.equal(OFFLINE_QUEUE_MAX, 50);

  let many = [];
  for (let i = 0; i < 51; i += 1) {
    many = enqueueOfflineCommand(many, { method: "task.stop", params: { task_id: String(i) } }).queue;
  }
  assert.equal(many.length, OFFLINE_QUEUE_MAX);
  assert.equal(many[0].params.task_id, "1");
  assert.equal(many[many.length - 1].params.task_id, "50");
});

test("enqueueOfflineCommand rejects non-allowlisted methods and malformed params", () => {
  for (const entry of [
    { method: "approval.respond", params: { approval_id: "ap_1", decision: "approve" } },
    { method: "task.create", params: { title: "x" } },
    { method: "task.stop", params: null },
    { method: "task.stop", params: ["task_1"] },
    { method: "task.stop" },
    { method: "not.a.method", params: {} },
    {},
    null,
  ]) {
    const result = enqueueOfflineCommand([], entry, 5);
    assert.equal(result.accepted, false, JSON.stringify(entry));
    assert.equal(result.dropped, false);
    assert.deepEqual(result.queue, []);
  }
});

test("withoutOfflineCommand removes one id and preserves the rest", () => {
  const queue = [
    { id: "a", method: "task.stop", params: {} },
    { id: "b", method: "task.resume", params: {} },
    { id: "c", method: "memory.update", params: {} },
  ];
  const next = withoutOfflineCommand(queue, "b");
  assert.deepEqual(
    next.map((entry) => entry.id),
    ["a", "c"],
  );
  assert.equal(queue.length, 3);
  assert.deepEqual(withoutOfflineCommand(queue, "missing"), queue);
  assert.deepEqual(withoutOfflineCommand(null, "a"), []);
});

test("workspacePurgeReady requires the exact case-sensitive name and a checked box", () => {
  assert.equal(workspacePurgeReady("Personal", "Personal", true), true);
  assert.equal(workspacePurgeReady("Personal", "personal", true), false);
  assert.equal(workspacePurgeReady("Personal", "Personal ", true), false);
  assert.equal(workspacePurgeReady("Personal", "Personal", false), false);
  assert.equal(workspacePurgeReady("Personal", "Personal", undefined), false);
  assert.equal(workspacePurgeReady("", "", true), false);
  assert.equal(workspacePurgeReady(null, "", true), false);
});

test("workspacePurgeSummary reports counts only and names the replacement workspace", () => {
  const text = workspacePurgeSummary({
    workspace_id: "ws_1",
    name: "Personal",
    tasks: 2,
    runs: 2,
    approvals: 0,
    artifacts: 1,
    receipts: 1,
    memories: 3,
    context_packs: 0,
    channels: 1,
    devices: 0,
    events: 9,
    audit_entries: 4,
    new_default_workspace: "ws_2",
  });
  assert.match(text, /^Purged Personal: /);
  assert.match(text, /2 tasks/);
  assert.match(text, /3 memories/);
  assert.match(text, /4 audit entries/);
  assert.match(text, /empty default workspace ws_2/);
  assert.doesNotMatch(text, /0 approvals/);

  const empty = workspacePurgeSummary({ name: "Blank" });
  assert.equal(empty, "Purged Blank: nothing to delete.");
});

test("workspaceExportSummary reports bytes and non-zero counts", () => {
  const text = workspaceExportSummary({
    path: "/tmp/ws.json",
    bytes: 2048,
    counts: {
      tasks: 1,
      runs: 2,
      approvals: 0,
      artifacts: 0,
      receipts: 1,
      memories: 0,
      context_packs: 0,
      channels: 1,
      threads: 0,
      triggers: 3,
    },
  });
  assert.equal(
    text,
    "Wrote 2048 bytes to /tmp/ws.json: 1 tasks, 2 runs, 1 receipts, 1 channels, 3 triggers.",
  );
  assert.equal(workspaceExportSummary(null), "Wrote 0 bytes to the export path: no rows.");
});

test("opsBudgetView formats totals, limits, percentages and alerts", () => {
  const view = opsBudgetView({
    total_micros: 1_240_000,
    budget: {
      today_micros: 90_000,
      month_micros: 500_000,
      daily_micros: 100_000,
      monthly_micros: 1_000_000,
      alert_at_percent: 80,
      alert: true,
    },
  });
  assert.equal(view.totalLabel, "$1.24");
  assert.equal(view.todayLabel, "$0.090");
  assert.equal(view.monthLabel, "$0.500");
  assert.equal(view.dailyPercent, 90);
  assert.equal(view.monthlyPercent, 50);
  assert.equal(view.dailyPercentLabel, "90.0%");
  assert.equal(view.monthlyPercentLabel, "50.0%");
  assert.equal(view.dailyBudgetLabel, "90.0% · $0.090 / $0.100");
  assert.equal(view.monthlyBudgetLabel, "50.0% · $0.500 / $1.00");
  assert.equal(view.alert, true);
  assert.equal(
    view.alertText,
    "Budget alert: daily 90.0% of the configured budget (alert at 80%).",
  );

  const unset = opsBudgetView({ total_micros: 0, budget: { alert: false } });
  assert.equal(unset.totalLabel, "$0.00");
  assert.equal(unset.dailyBudgetLabel, "unset");
  assert.equal(unset.monthlyBudgetLabel, "unset");
  assert.equal(unset.dailyPercentLabel, "—");
  assert.equal(unset.monthlyPercentLabel, "—");
  assert.equal(unset.alertAtPercent, 80);
  assert.equal(unset.alertText, null);

  const empty = opsBudgetView(null);
  assert.equal(empty.totalLabel, "—");
  assert.equal(empty.todayLabel, "—");
  assert.equal(empty.alert, false);
});

test("opsProviderRows fills the five known roles and appends extras", () => {
  assert.deepEqual(
    opsProviderRows([
      { role: "worker", model: "worker-model" },
      { role: "default", model: "main-model" },
      { role: "judge", model: "" },
      { role: "custom", model: "custom-model" },
      { role: "worker", model: "worker-v2" },
      { role: "", model: "ignored" },
    ]),
    [
      { role: "default", model: "main-model" },
      { role: "worker", model: "worker-v2" },
      { role: "router", model: "not configured" },
      { role: "utility", model: "not configured" },
      { role: "judge", model: "not configured" },
      { role: "custom", model: "custom-model" },
    ],
  );
  assert.deepEqual(
    opsProviderRows(null).map((row) => row.model),
    ["not configured", "not configured", "not configured", "not configured", "not configured"],
  );
});

test("opsWatchdogAlerts returns the newest alerts first with fallbacks", () => {
  const alerts = opsWatchdogAlerts(
    {
      alerts: [
        { action: "no_progress", reason: "first", at: "2026-12-04T00:00:00Z", task_id: "task_1" },
        { action: "loop_detected", reason: "second", at: "2026-12-04T00:01:00Z" },
        { action: "provider_error", at: "2026-12-04T00:02:00Z", run_id: "run_1" },
        { action: "backlog", reason: "fourth", at: "2026-12-04T00:03:00Z", task_id: "task_4" },
      ],
    },
    3,
  );
  assert.deepEqual(alerts, [
    {
      action: "backlog",
      reason: "fourth",
      at: "2026-12-04T00:03:00Z",
      taskId: "task_4",
      runId: null,
    },
    {
      action: "provider error",
      reason: "No reason recorded.",
      at: "2026-12-04T00:02:00Z",
      taskId: null,
      runId: "run_1",
    },
    {
      action: "loop detected",
      reason: "second",
      at: "2026-12-04T00:01:00Z",
      taskId: null,
      runId: null,
    },
  ]);
  assert.deepEqual(opsWatchdogAlerts({ alerts }, 0), []);
  assert.deepEqual(opsWatchdogAlerts(null), []);
});

test("groupGraphNodes groups present depths in order and applies canonical kind order", () => {
  const grouped = groupGraphNodes([
    { id: "memory:mem_2", kind: "memory", title: "Deploy target", depth: 1 },
    { id: "artifact:art_1", kind: "artifact", title: "build.log", depth: 2 },
    { id: "task:task_root", kind: "task", title: "Deploy", depth: 0 },
    { id: "run:run_2", kind: "run", title: null, depth: 1 },
    { id: "run:run_1", kind: "run", title: "gpt", depth: 1 },
  ]);
  assert.deepEqual(
    grouped.depths.map((group) => group.depth),
    [0, 1, 2],
  );
  assert.deepEqual(
    grouped.depths.map((group) => group.nodes.map((node) => node.id)),
    [
      ["task:task_root"],
      ["run:run_1", "run:run_2", "memory:mem_2"],
      ["artifact:art_1"],
    ],
  );
  assert.deepEqual(grouped.countsByKind, { task: 1, run: 2, artifact: 1, memory: 1 });
  assert.equal(grouped.depths[1].nodes[1].title, null);
});

test("groupGraphNodes drops malformed nodes, dedupes ids and keeps unknown kinds last", () => {
  const grouped = groupGraphNodes([
    { id: " task:task_1 ", kind: " TASK ", title: " Root ", depth: "0" },
    { id: "task:task_1", kind: "task", title: "Duplicate", depth: 0 },
    { id: "zeta:z_1", kind: "zeta", depth: 0 },
    { id: "alpha:a_1", kind: "alpha", depth: 0 },
    { id: "run:run_1", kind: "run", depth: 1.5 },
    { id: "run:run_2", kind: "run", depth: -1 },
    { id: "run:run_3", kind: "run", depth: "nope" },
    { id: "run:run_4", kind: "run" },
    { id: "", kind: "run", depth: 0 },
    { id: "run:run_5", kind: "", depth: 0 },
    null,
    42,
    ["task:task_2", "task", 0],
    {},
  ]);
  assert.deepEqual(grouped.depths, [
    {
      depth: 0,
      nodes: [
        { id: "task:task_1", kind: "task", title: "Root", depth: 0 },
        { id: "alpha:a_1", kind: "alpha", title: null, depth: 0 },
        { id: "zeta:z_1", kind: "zeta", title: null, depth: 0 },
      ],
    },
  ]);
  assert.deepEqual(grouped.countsByKind, { task: 1, alpha: 1, zeta: 1 });
  assert.deepEqual(groupGraphNodes(null), { depths: [], countsByKind: {} });
  assert.deepEqual(groupGraphNodes("nope"), { depths: [], countsByKind: {} });
});

test("graphEdges filters malformed edges, dedupes triples and sorts deterministically", () => {
  const edges = graphEdges([
    { from: " task:task_1 ", to: " run:run_2 ", relation: " has_run " },
    { from: "task:task_1", to: "run:run_1", relation: "has_run" },
    { from: "task:task_1", to: "run:run_1", relation: "has_run" },
    { from: "", to: "run:run_1", relation: "has_run" },
    { from: "task:task_1", to: "run:run_1" },
    { from: "task:task_1", to: "run:run_1", relation: "" },
    { from: "run:run_1", to: "memory:mem_1", relation: "derived_memory" },
    null,
    "nope",
    [],
  ]);
  assert.deepEqual(edges, [
    { from: "run:run_1", to: "memory:mem_1", relation: "derived_memory" },
    { from: "task:task_1", to: "run:run_1", relation: "has_run" },
    { from: "task:task_1", to: "run:run_2", relation: "has_run" },
  ]);
  assert.deepEqual(graphEdges(null), []);
  assert.deepEqual(graphEdges([]), []);
});

test("graphNodeLabel prefers a trimmed title and falls back to the id", () => {
  assert.equal(graphNodeLabel({ id: "task:task_1", title: "  Deploy  " }), "Deploy");
  assert.equal(graphNodeLabel({ id: "task:task_1", title: "   " }), "task:task_1");
  assert.equal(graphNodeLabel({ id: " run:run_1 " }), "run:run_1");
  assert.equal(graphNodeLabel(null), "");
  assert.equal(graphNodeLabel("nope"), "");
});

test("graphKindLabel labels known kinds and degrades unknown or empty kinds", () => {
  assert.equal(graphKindLabel("task"), "Task");
  assert.equal(graphKindLabel(" APPROVAL "), "Approval");
  assert.equal(graphKindLabel("custom"), "custom");
  assert.equal(graphKindLabel(""), "Node");
  assert.equal(graphKindLabel(null), "Node");
});

test("groupGraphNodes keeps prototype-like unknown kinds as own count keys", () => {
  const grouped = groupGraphNodes([
    { id: "__proto__:p_1", kind: "__proto__", depth: 0 },
    { id: "constructor:c_1", kind: "constructor", depth: 0 },
  ]);
  assert.deepEqual(Object.keys(grouped.countsByKind), ["__proto__", "constructor"]);
  assert.equal(Object.getOwnPropertyDescriptor(grouped.countsByKind, "__proto__").value, 1);
  assert.equal(grouped.countsByKind.constructor, 1);
});

test("subscription kinds and states label known values and degrade safely", () => {
  assert.equal(SUBSCRIPTION_KINDS.length, 4);
  assert.equal(subscriptionKindLabel("email_thread"), "Email thread");
  assert.equal(subscriptionKindLabel(" PR "), "PR");
  assert.equal(subscriptionKindLabel("custom"), "custom");
  assert.equal(subscriptionKindLabel(""), "Unknown");
  assert.equal(subscriptionKindLabel(null), "Unknown");
  assert.equal(subscriptionKindView("group_topic").hint, "A group chat topic");
  assert.equal(subscriptionStateLabel("active"), "Active");
  assert.equal(subscriptionStateLabel("muted"), "Muted");
  assert.equal(subscriptionStateLabel("archived"), "Archived");
  assert.equal(subscriptionStateLabel("deleted"), "deleted");
  assert.equal(subscriptionStateLabel(null), "Unknown");
});

test("filterSubscriptions keeps well-formed rows and filters by state", () => {
  const rows = [
    { id: "sub_1", state: "active" },
    { id: "sub_2", state: "muted" },
    { id: "sub_3", state: "archived" },
    { id: "sub_4", state: "unknown" },
    { id: " ", state: "active" },
    { state: "active" },
    null,
    42,
    "nope",
  ];
  assert.deepEqual(
    filterSubscriptions(rows, "all").map((row) => row.id),
    ["sub_1", "sub_2", "sub_3", "sub_4"],
  );
  assert.deepEqual(
    filterSubscriptions(rows, "muted").map((row) => row.id),
    ["sub_2"],
  );
  assert.deepEqual(
    filterSubscriptions(rows, " ACTIVE ").map((row) => row.id),
    ["sub_1"],
  );
  assert.deepEqual(filterSubscriptions(null), []);
  assert.deepEqual(filterSubscriptions("nope"), []);
});

test("validateSubscriptionDraft accepts valid input and rejects bad drafts", () => {
  const threadId = "th_01J8Z9V6R6A0M2N4P6Q8S0T2V0";
  assert.equal(
    validateSubscriptionDraft({
      kind: "pr",
      target: "acme/repo#42",
      thread_id: "",
      label: "Release PR",
    }),
    null,
  );
  assert.equal(
    validateSubscriptionDraft({
      kind: "email_thread",
      target: "mail/thread-1",
      thread_id: threadId,
    }),
    null,
  );
  assert.equal(validateSubscriptionDraft({ kind: "issue", target: "x" }), "Choose a subscription kind.");
  assert.equal(validateSubscriptionDraft({ kind: "pr", target: "  " }), "Enter a target key.");
  assert.equal(
    validateSubscriptionDraft({ kind: "pr", target: "x".repeat(2049) }),
    "Target must be 2048 characters or fewer.",
  );
  assert.equal(
    validateSubscriptionDraft({ kind: "pr", target: "x", label: "l".repeat(201) }),
    "Label must be 200 characters or fewer.",
  );
  assert.equal(
    validateSubscriptionDraft({ kind: "pr", target: "x", thread_id: "thread-1" }),
    "Thread id must look like th_ followed by 26 characters.",
  );
  assert.equal(
    validateSubscriptionDraft({ kind: "pr", target: "x", thread_id: "th_01J8Z9V6R6A0M2N4P6Q8S0T2V" }),
    "Thread id must look like th_ followed by 26 characters.",
  );
  assert.equal(validateSubscriptionDraft(), "Choose a subscription kind.");
  assert.equal(validateSubscriptionDraft(null), "Choose a subscription kind.");
  assert.equal(validateSubscriptionDraft("pr"), "Choose a subscription kind.");
});

test("threadTaskSummary counts active and terminal tasks and ignores malformed rows", () => {
  assert.deepEqual(threadTaskSummary(null, NOW), {
    total: 0,
    active: 0,
    terminal: 0,
    latestLabel: "No tasks",
  });
  assert.deepEqual(threadTaskSummary("nope", NOW), {
    total: 0,
    active: 0,
    terminal: 0,
    latestLabel: "No tasks",
  });
  assert.deepEqual(
    threadTaskSummary(
      [
        { id: "t1", state: "running", created_at: ago(10 * 60_000) },
        { id: "t2", state: "done", created_at: ago(60_000) },
        { id: "t3", state: "cancelled", created_at: ago(5 * 60_000) },
        { id: "", state: "running", created_at: nowIso },
        null,
        42,
      ],
      NOW,
    ),
    { total: 3, active: 1, terminal: 2, latestLabel: "1m ago" },
  );
  assert.deepEqual(
    threadTaskSummary([{ id: "t1", state: "blocked", created_at: "not-a-date" }], NOW),
    { total: 1, active: 1, terminal: 0, latestLabel: "No tasks" },
  );
});

test("threadTriggerPreview clips text, labels actors and keeps the clipped flag", () => {
  const preview = threadTriggerPreview(
    {
      id: "trg_1",
      external_id: "comment-7",
      actor: " alice ",
      received_at: ago(90_000),
      text: "x".repeat(300),
      clipped: false,
    },
    100,
    NOW,
  );
  assert.equal(preview.actor, "alice");
  assert.equal(preview.externalId, "comment-7");
  assert.equal(preview.timeLabel, "1m ago");
  assert.equal(preview.excerpt.length, 100);
  assert.equal(preview.clipped, true);

  const serverClipped = threadTriggerPreview(
    { actor: "", text: "short", clipped: true, received_at: null },
    240,
    NOW,
  );
  assert.equal(serverClipped.actor, "unknown actor");
  assert.equal(serverClipped.externalId, "");
  assert.equal(serverClipped.timeLabel, "—");
  assert.equal(serverClipped.clipped, true);
  assert.equal(serverClipped.excerpt, "short");

  const empty = threadTriggerPreview(null, 240, NOW);
  assert.equal(empty.excerpt, "(no text content)");
  assert.equal(empty.clipped, false);
  assert.equal(empty.actor, "unknown actor");

  // The display limit is clamped to 1..500 characters.
  const clamped = threadTriggerPreview({ text: "y".repeat(600) }, 10_000, NOW);
  assert.equal(clamped.excerpt.length, 500);
  assert.equal(clamped.clipped, true);
  const tiny = threadTriggerPreview({ text: "abc" }, 0, NOW);
  assert.equal(tiny.excerpt.length, 1);
  assert.equal(tiny.clipped, true);
});

test("watch channel and action constants mirror the backend wire values", () => {
  assert.deepEqual(
    WATCH_CHANNEL_KINDS.map((kind) => kind.value),
    ["cli", "feishu", "email", "webhook", "timer", "web", "github"],
  );
  assert.deepEqual(
    WATCH_ACTIONS.map((action) => action.value),
    ["notify", "auto_task", "ignore"],
  );
  assert.equal(WATCH_ACTIONS[1].label, "Auto task");
});

test("watchConditionSummary describes empty, full and malformed conditions", () => {
  assert.equal(watchConditionSummary(), "any channel · any actor · any text");
  assert.equal(watchConditionSummary(null), "any channel · any actor · any text");
  assert.equal(watchConditionSummary([]), "any channel · any actor · any text");
  assert.equal(
    watchConditionSummary({
      channel_kinds: ["cli", "feishu", "cli"],
      actors: [" Alice ", "", "Alice", 42],
      keywords_all: ["deploy", " release "],
      keywords_any: ["failed", "error"],
      case_insensitive: false,
    }),
    'channels: CLI, Feishu · actors: Alice · all: "deploy", "release" · any: "failed", "error" · case-sensitive',
  );
  assert.equal(
    watchConditionSummary({
      channel_kinds: ["custom"],
      keywords_any: ["x"],
      case_insensitive: true,
    }),
    'channels: custom · any actor · any: "x" · case-insensitive',
  );
  // A non-array field is ignored rather than iterated as a string.
  assert.equal(
    watchConditionSummary({ channel_kinds: "cli", keywords_all: "deploy" }),
    "any channel · any actor · any text",
  );
  assert.equal(
    watchConditionSummary({ actors: ["alice"], case_insensitive: false }),
    "any channel · actors: alice · any text",
  );
  // Prototype-like channel names are labels, not inherited object members.
  assert.equal(
    watchConditionSummary({ channel_kinds: ["toString"] }),
    "channels: toString · any actor · any text",
  );
});

test("watchActionLabel and watchHitLabel label known values and pass through unknowns", () => {
  assert.equal(watchActionLabel("notify"), "Notify");
  assert.equal(watchActionLabel(" AUTO_TASK "), "Auto task");
  assert.equal(watchActionLabel("ignore"), "Ignore");
  assert.equal(watchActionLabel("escalate"), "escalate");
  assert.equal(watchActionLabel("constructor"), "constructor");
  assert.equal(watchActionLabel(""), "Unknown");
  assert.equal(watchActionLabel(null), "Unknown");

  assert.equal(watchHitLabel("notified"), "Notified");
  assert.equal(watchHitLabel("task_created"), "Task created");
  assert.equal(watchHitLabel("ignored"), "Ignored");
  assert.equal(watchHitLabel("suppressed"), "Suppressed");
  assert.equal(watchHitLabel("cooldown"), "cooldown");
  assert.equal(watchHitLabel("__proto__"), "__proto__");
  assert.equal(watchHitLabel(undefined), "Unknown");
});

test("watchFeedbackLabel and WATCH_HIT_FEEDBACKS mirror the backend verdicts", () => {
  assert.deepEqual(
    WATCH_HIT_FEEDBACKS.map((option) => option.value),
    ["useful", "false_positive"],
  );
  assert.equal(watchFeedbackLabel("useful"), "Useful");
  assert.equal(watchFeedbackLabel(" FALSE_POSITIVE "), "False positive");
  assert.equal(watchFeedbackLabel("needs_review"), "needs_review");
  assert.equal(watchFeedbackLabel("constructor"), "constructor");
  assert.equal(watchFeedbackLabel(null), null);
  assert.equal(watchFeedbackLabel(""), null);
});

test("project helpers label status and summarize policy defaults", () => {
  assert.equal(projectStatusLabel("active"), "Active");
  assert.equal(projectStatusLabel(" ARCHIVED "), "Archived");
  assert.equal(projectStatusLabel("deleted"), "deleted");
  assert.equal(projectStatusLabel(""), "Unknown");
  assert.equal(projectStatusLabel(null), "Unknown");

  assert.equal(projectPolicySummary({}), "No defaults");
  assert.equal(projectPolicySummary(null), "No defaults");
  assert.equal(
    projectPolicySummary({ autonomy: "L3", risk_ceiling: "R1", memory_scope: "project" }),
    "autonomy L3 · risk R1 · memory project",
  );
  assert.equal(projectPolicySummary({ risk_ceiling: "R0" }), "risk R0");
  assert.equal(projectPolicySummary({ autonomy: "  " }), "No defaults");
});

test("filterProjects keeps well-formed rows and respects status", () => {
  const rows = [
    { id: "prj_a", status: "active" },
    { id: "prj_b", status: "archived" },
    { id: "", status: "active" },
    { status: "active" },
    null,
    "prj_c",
  ];
  assert.deepEqual(
    filterProjects(rows, "all").map((row) => row.id),
    ["prj_a", "prj_b"],
  );
  assert.deepEqual(
    filterProjects(rows, "active").map((row) => row.id),
    ["prj_a"],
  );
  assert.deepEqual(
    filterProjects(rows, "archived").map((row) => row.id),
    ["prj_b"],
  );
  assert.deepEqual(filterProjects("not an array"), []);
});

test("validateProjectDraft enforces names, policy enums and member bounds", () => {
  assert.equal(validateProjectDraft({ name: "Release 2.0" }), null);
  assert.equal(validateProjectDraft({ name: "  " }), "Project name is required.");
  assert.equal(
    validateProjectDraft({ name: "x".repeat(201) }),
    "Project name must be 200 characters or fewer.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", goal: "x".repeat(8001) }),
    "Goal must be 8000 characters or fewer.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", autonomy: "L9" }),
    "Autonomy must be L0-L4.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", risk_ceiling: "R9" }),
    "Risk ceiling must be R0-R3.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", memory_scope: "x".repeat(65) }),
    "Memory scope must be 64 characters or fewer.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", members: Array.from({ length: 101 }, (_, i) => `u${i}`) }),
    "A project can have at most 100 members.",
  );
  assert.equal(
    validateProjectDraft({ name: "ok", autonomy: "L3", risk_ceiling: "R1", members: ["alice"] }),
    null,
  );
});

test("parseProjectMembers trims, splits and deduplicates user ids", () => {
  assert.deepEqual(parseProjectMembers("alice, bob; alice\ncarol"), ["alice", "bob", "carol"]);
  assert.deepEqual(parseProjectMembers(["alice", " bob ", "alice"]), ["alice", "bob"]);
  assert.deepEqual(parseProjectMembers("   , ; \n"), []);
  assert.deepEqual(parseProjectMembers(null), []);
});

test("formatProjectMembers round-trips the editor value", () => {
  assert.equal(formatProjectMembers(["alice", "bob"]), "alice, bob");
  assert.equal(formatProjectMembers("alice, alice; carol"), "alice, carol");
  assert.equal(formatProjectMembers(null), "");
});

test("projectItemGroups normalizes and deduplicates overview attribution", () => {
  const groups = projectItemGroups({
    items_by_kind: {
      task: ["tsk_a", " tsk_b ", "tsk_a", null],
      artifact: ["art_a"],
      decision: ["apr_a", ""],
      thread: ["thr_a"],
      context_pack: ["ctx_a"],
    },
    items: [
      { kind: "artifact", item_id: "art_a" },
      { kind: "artifact", item_id: "art_b" },
      { kind: "decision", item_id: "apr_b" },
      { kind: "unknown", item_id: "mystery" },
      { kind: "thread", item_id: 7 },
      null,
    ],
  });
  assert.deepEqual(groups, {
    task: ["tsk_a", "tsk_b"],
    artifact: ["art_a", "art_b"],
    decision: ["apr_a", "apr_b"],
    thread: ["thr_a"],
    context_pack: ["ctx_a"],
  });
});

test("projectItemGroups tolerates missing or malformed overview payloads", () => {
  const empty = { task: [], artifact: [], decision: [], thread: [], context_pack: [] };
  assert.deepEqual(projectItemGroups(null), empty);
  assert.deepEqual(projectItemGroups("bad"), empty);
  assert.deepEqual(projectItemGroups({ items_by_kind: "bad", items: "bad" }), empty);
  assert.deepEqual(
    projectItemGroups({ itemsByKind: { task: ["tsk_a"] } }).task,
    ["tsk_a"],
  );
});

test("projectOverviewStats returns stable cockpit cells", () => {
  const stats = projectOverviewStats({
    tasks: [{ id: "tsk_a" }, { id: "tsk_b" }, { id: "" }, null],
    items_by_kind: {
      artifact: ["art_a"],
      decision: ["apr_a"],
      thread: ["thr_a", "thr_b"],
      context_pack: ["ctx_a"],
      task: ["tsk_a", "tsk_b"],
    },
    memories: [{ id: "mem_a" }, { id: "mem_b" }, { id: "" }],
  });
  assert.deepEqual(
    stats.map((cell) => [cell.key, cell.label, cell.value]),
    [
      ["tasks", "Tasks", 2],
      ["artifacts", "Deliverables", 1],
      ["decisions", "Decisions", 1],
      ["threads", "Threads", 2],
      ["context_packs", "Context packs", 1],
      ["memories", "Project memories", 2],
    ],
  );
  const fallback = projectOverviewStats({
    items_by_kind: { task: ["tsk_a", "tsk_b"] },
    memories: [],
  });
  assert.equal(fallback[0].value, 0);
  assert.equal(fallback[5].value, 0);
});

test("projectListSummary counts active, archived, members and policy defaults", () => {
  const summary = projectListSummary([
    { id: "prj_a", status: "active", members: ["alice", "bob"], policy: { autonomy: "L2" } },
    { id: "prj_b", status: "archived", members: ["carol", ""] },
    { id: "prj_c", members: ["dave"], policy: { memory_scope: "project" } },
    { id: "", status: "active" },
    null,
  ]);
  assert.deepEqual(summary, {
    total: 3,
    active: 2,
    archived: 1,
    members: 4,
    withDefaults: 2,
  });
  assert.deepEqual(projectListSummary("bad"), {
    total: 0,
    active: 0,
    archived: 0,
    members: 0,
    withDefaults: 0,
  });
});


test("skillStateLabel maps review states and falls back safely", () => {
  assert.equal(skillStateLabel("draft"), "Draft");
  assert.equal(skillStateLabel(" active "), "Active");
  assert.equal(skillStateLabel("ARCHIVED"), "Archived");
  assert.equal(skillStateLabel("review"), "review");
  assert.equal(skillStateLabel(""), "Unknown");
  assert.equal(skillStateLabel(null), "Unknown");
});

test("skillReuseBlockReason allows only active reviewed versions", () => {
  assert.equal(skillReuseBlockReason({ state: "active" }), null);
  assert.equal(skillReuseBlockReason({ state: " Active " }), null);
  assert.equal(
    skillReuseBlockReason({ state: "archived" }),
    "Only active skill versions can start tasks. This version is archived.",
  );
  assert.equal(
    skillReuseBlockReason({ state: "draft" }),
    "Only active skill versions can start tasks. This version is draft.",
  );
  assert.equal(
    skillReuseBlockReason(null),
    "Only active skill versions can start tasks. This version has no state.",
  );
});

test("skillPermissionSummary summarizes tools, risk and approval", () => {
  assert.equal(
    skillPermissionSummary({
      tools: ["shell.exec", "fs.read", "shell.exec", "", 7],
      max_risk: "r2",
      requires_approval: true,
    }),
    "2 tools · max R2 · approval required",
  );
  assert.equal(
    skillPermissionSummary({ tools: ["fs.read"], requires_approval: false }),
    "1 tool · no approval required",
  );
  assert.equal(
    skillPermissionSummary({ tools: [], max_risk: "R0" }),
    "0 tools · max R0 · no approval required",
  );
  assert.equal(skillPermissionSummary(null), "0 tools · no approval required");
  assert.equal(
    skillPermissionSummary({
      permissions: { tools: ["fs.write"], max_risk: "R1", requires_approval: true },
      tools: ["ignored"],
    }),
    "1 tool · max R1 · approval required",
  );
});

test("skillStepRows validates, normalizes and clips step arguments", () => {
  const longString = "x".repeat(SKILL_ARGUMENT_MAX + 20);
  const rows = skillStepRows([
    null,
    "bad",
    { tool: "" },
    {
      tool: " shell.exec ",
      risk: "r2",
      approved: true,
      arguments: { command: "cargo test" },
      summary: "  run tests  ",
    },
    {
      tool: "fs.read",
      approved: false,
      arguments: "{\"path\":\"README.md\"}",
      summary: "",
    },
    {
      tool: "http.post",
      arguments: longString,
      summary: "large payload",
    },
    {
      tool: "memory.write",
      arguments: undefined,
    },
  ]);
  assert.equal(rows.length, 4);
  assert.deepEqual(
    rows.map((row) => [row.index, row.tool, row.risk, row.approved]),
    [
      [1, "shell.exec", "R2", true],
      [2, "fs.read", null, false],
      [3, "http.post", null, null],
      [4, "memory.write", null, null],
    ],
  );
  assert.equal(rows[0].summary, "run tests");
  assert.equal(rows[0].clipped, false);
  assert.equal(
    rows[0].argumentsText,
    JSON.stringify({ command: "cargo test" }, null, 2),
  );
  assert.equal(rows[1].argumentsText, "{\"path\":\"README.md\"}");
  assert.equal(rows[2].clipped, true);
  assert.equal(rows[2].argumentsText.length, SKILL_ARGUMENT_MAX);
  assert.ok(rows[2].argumentsText.endsWith("…"));
  assert.equal(rows[3].argumentsText, "null");
});

test("skillStepRows tolerates missing or malformed step lists", () => {
  assert.deepEqual(skillStepRows(null), []);
  assert.deepEqual(skillStepRows("bad"), []);
  assert.deepEqual(skillStepRows([{}, [], 3]), []);
});
