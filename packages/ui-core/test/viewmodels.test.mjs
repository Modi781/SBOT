import test from "node:test";
import assert from "node:assert/strict";

import {
  buildApprovalView,
  buildDeviceView,
  buildInboxViewModel,
  buildPairingView,
  buildReceiptView,
  buildTaskTimeline,
  normalizeInboxCategory,
  riskMeta,
  whyText,
} from "../src/viewmodels.mjs";

const NOW = "2026-12-03T12:00:00Z";
const LATER = "2026-12-03T12:05:00Z";
const EARLIER = "2026-12-03T11:55:00Z";

function event(seq, kind, payload, ts = "2026-12-03T11:59:00Z") {
  return { id: `evt_${seq}`, seq, ts, kind, aggregate_id: payload?.task_id ?? payload?.id ?? "agg", payload };
}

test("normalizeInboxCategory accepts snake, camel and hyphenated categories", () => {
  assert.equal(normalizeInboxCategory("needs_decision"), "needs_decision");
  assert.equal(normalizeInboxCategory("needsDecision"), "needs_decision");
  assert.equal(normalizeInboxCategory("pending-approval"), "pending_approval");
  assert.equal(normalizeInboxCategory("Needs Input"), "needs_input");
  assert.equal(normalizeInboxCategory("bogus"), null);
  assert.equal(normalizeInboxCategory(""), null);
  assert.equal(normalizeInboxCategory(null), null);
});

test("buildInboxViewModel returns six empty groups with counts", () => {
  const view = buildInboxViewModel(null, { now: NOW });
  assert.deepEqual(Object.keys(view.groups), [
    "needsDecision",
    "needsInput",
    "silenced",
    "pendingApproval",
    "completed",
    "anomaly",
  ]);
  assert.deepEqual(view.counts, {
    needsDecision: 0,
    needsInput: 0,
    silenced: 0,
    pendingApproval: 0,
    completed: 0,
    anomaly: 0,
  });
  assert.equal(view.total, 0);
  assert.equal(view.needsYou, 0);
  assert.equal(view.empty, true);
  assert.equal(view.groupList.length, 6);
});

test("buildInboxViewModel groups, counts and orders by need", () => {
  const view = buildInboxViewModel(
    [
      { id: "n1", category: "completed", title: "Done", created_at: EARLIER },
      { id: "n2", category: "needs_decision", title: "Decide", priority: "high", created_at: NOW },
      { id: "n3", category: "needsDecision", title: "Decide old", priority: "normal", created_at: EARLIER },
      { id: "n4", category: "pending_approval", title: "Approve", priority: "urgent", created_at: NOW },
      { id: "n5", category: "silenced", title: "Quiet", created_at: EARLIER },
      { id: "n6", category: "needsInput", title: "Answer", created_at: NOW },
      { id: "n7", category: "anomaly", title: "Broken", created_at: NOW },
    ],
    { now: NOW },
  );
  assert.equal(view.total, 7);
  assert.equal(view.counts.needsDecision, 2);
  assert.equal(view.counts.needsInput, 1);
  assert.equal(view.counts.pendingApproval, 1);
  assert.equal(view.counts.silenced, 1);
  assert.equal(view.counts.completed, 1);
  assert.equal(view.counts.anomaly, 1);
  assert.equal(view.needsYou, 4);
  assert.equal(view.empty, false);
  assert.deepEqual(view.groups.needsDecision.items.map((item) => item.id), ["n2", "n3"]);
  assert.equal(view.groups.needsDecision.items[0].createdText, "just now");
});

test("buildInboxViewModel sorts equal priorities by recency", () => {
  const view = buildInboxViewModel(
    [
      { id: "old", category: "needs_decision", title: "Old", created_at: EARLIER },
      { id: "new", category: "needs_decision", title: "New", created_at: NOW },
    ],
    { now: NOW },
  );
  assert.deepEqual(view.groups.needsDecision.items.map((item) => item.id), ["new", "old"]);
});

test("buildInboxViewModel treats missing categories as anomalies", () => {
  const view = buildInboxViewModel(
    [
      { id: "n1", title: "No category", created_at: NOW },
      { id: "n2", category: "not-a-category", title: "Bad category" },
      null,
      "nope",
    ],
    { now: NOW },
  );
  assert.equal(view.total, 2);
  assert.equal(view.unclassified, 2);
  assert.equal(view.counts.anomaly, 2);
  assert.equal(view.groups.anomaly.items[0].category, "anomaly");
});

test("buildInboxViewModel tracks unread items and payload links", () => {
  const view = buildInboxViewModel(
    [
      {
        id: "n1",
        category: "needs_decision",
        title: "Task",
        payload: { task_id: "task_1", approval_id: "apr_1", risk: "R3" },
        read_at: null,
        state: "delivered",
      },
      { id: "n2", category: "needs_decision", title: "Read", read_at: NOW, state: "read" },
    ],
    { now: NOW },
  );
  const first = view.groups.needsDecision.items.find((item) => item.id === "n1");
  assert.equal(first.taskId, "task_1");
  assert.equal(first.approvalId, "apr_1");
  assert.equal(first.risk.level, "R3");
  assert.equal(first.unread, true);
  assert.equal(view.unread, 1);
});

test("riskMeta resolves R0-R3 and treats unknown risks as high", () => {
  assert.equal(riskMeta("R0").requiresApproval, false);
  assert.equal(riskMeta("R1").requiresApproval, false);
  assert.equal(riskMeta("r2").tone, "warn");
  assert.equal(riskMeta("R2 · external side effect").level, "R2");
  assert.equal(riskMeta("R3").requiresSecondCode, true);
  assert.equal(riskMeta(undefined).unknown, true);
  assert.equal(riskMeta(undefined).requiresApproval, true);
  assert.equal(riskMeta("R9").unknown, true);
});

test("buildTaskTimeline handles empty and malformed input", () => {
  const empty = buildTaskTimeline(null);
  assert.deepEqual(empty.steps, []);
  assert.equal(empty.empty, true);
  assert.equal(empty.totals.costText, "$0.00");
  assert.equal(empty.totals.durationText, "—");
  assert.equal(empty.lastSeq, null);

  const malformed = buildTaskTimeline([null, "x", 42, {}]);
  assert.equal(malformed.empty, true);
  assert.equal(malformed.eventCount, 1);
});

test("buildTaskTimeline merges model, tool, approval, budget and state steps", () => {
  const events = [
    event(1, "run_started", { id: "run_1", task_id: "task_1", state: "running", model: "gpt-test", started_at: "2026-12-03T11:58:00Z" }),
    event(2, "run_delta", { task_id: "task_1", run_id: "run_1", kind: "delta", text: "hello " }),
    event(3, "run_delta", { task_id: "task_1", run_id: "run_1", kind: "delta", text: "world" }),
    event(4, "tool_call_started", { task_id: "task_1", run_id: "run_1", call_id: "call_1", tool: "shell", arguments: { cmd: "ls" } }),
    event(5, "tool_call_finished", {
      task_id: "task_1",
      run_id: "run_1",
      call_id: "call_1",
      tool: "shell",
      ok: true,
      duration_ms: 1500,
      cost_micros: 2000,
      summary: "listed",
    }),
    event(6, "approval_requested", {
      task_id: "task_1",
      approval: {
        id: "apr_1",
        task_id: "task_1",
        risk: "R2",
        state: "pending",
        action: { summary: "Send email", tool: "email" },
        requested_at: "2026-12-03T11:59:10Z",
        expires_at: LATER,
      },
    }),
    event(7, "approval_decided", {
      task_id: "task_1",
      approval_id: "apr_1",
      decision: { kind: "approve" },
      decided_by: "owner",
      decided_at: "2026-12-03T11:59:20Z",
    }),
    event(8, "run_delta", { task_id: "task_1", run_id: "run_1", kind: "budget_exhausted", text: "tool-call budget exhausted (10/10)" }),
    event(9, "task_state_changed", { task_id: "task_1", from: "running", to: "done" }),
  ];
  const view = buildTaskTimeline(events);
  const types = new Set(view.steps.map((step) => step.type));
  for (const type of ["model", "tool", "approval", "budget", "state"]) {
    assert.equal(types.has(type), true, `missing ${type} step`);
  }
  const output = view.steps.find((step) => step.type === "model" && step.subtype === "output");
  assert.equal(output.text, "hello world");
  assert.equal(output.count, 2);

  const tool = view.steps.find((step) => step.type === "tool");
  assert.equal(tool.status, "finished");
  assert.equal(tool.durationMs, 1500);
  assert.equal(tool.durationText, "1.5s");
  assert.equal(tool.costText, "$0.0020");
  assert.match(tool.why, /finished/);

  const approval = view.steps.find((step) => step.type === "approval");
  assert.equal(approval.status, "approved");
  assert.equal(approval.durationMs, 10_000);
  assert.match(approval.why, /approved/);

  const budget = view.steps.find((step) => step.type === "budget");
  assert.equal(budget.used, 10);
  assert.equal(budget.ceiling, 10);
  assert.match(budget.why, /10\/10/);

  const state = view.steps.find((step) => step.type === "state");
  assert.equal(state.to, "done");
  assert.equal(view.totals.stepCostMicros, 2000);
  assert.equal(view.totals.costText, "$0.0020");
  assert.equal(view.counts.model, 2);
  assert.equal(view.lastSeq, 9);
});

test("buildTaskTimeline keeps running and failed tool states", () => {
  const running = buildTaskTimeline([
    event(1, "tool_call_started", { task_id: "task_1", call_id: "c1", tool: "shell" }),
  ]);
  assert.equal(running.steps[0].status, "running");
  assert.match(running.steps[0].why, /has not arrived/);

  const failed = buildTaskTimeline([
    event(1, "tool_call_started", { task_id: "task_1", call_id: "c1", tool: "shell" }),
    event(2, "tool_call_finished", { task_id: "task_1", call_id: "c1", tool: "shell", ok: false, error: "boom", duration_ms: 500 }),
  ]);
  assert.equal(failed.steps[0].status, "failed");
  assert.match(failed.steps[0].why, /boom/);
});

test("buildTaskTimeline falls back to the reported task cost", () => {
  const view = buildTaskTimeline([], { task: { report: { cost_micros: 5_000_000 } } });
  assert.equal(view.totals.costMicros, 5_000_000);
  assert.equal(view.totals.costText, "$5.00");
});

test("whyText explains every step type and tolerates null", () => {
  assert.match(whyText(null), /No extra rationale/);
  assert.match(whyText({ type: "model", model: "m1" }), /Model m1/);
  assert.match(whyText({ type: "model", subtype: "output", count: 2 }), /2 chunks/);
  assert.match(whyText({ type: "tool", tool: "shell", status: "running" }), /running/);
  assert.match(whyText({ type: "tool", tool: "shell", status: "failed", error: "x" }), /failed: x/);
  assert.match(whyText({ type: "approval", status: "pending", risk: riskMeta("R2") }), /human decision/);
  assert.match(whyText({ type: "approval", status: "rejected", risk: riskMeta("R3") }), /rejected/);
  assert.match(whyText({ type: "budget", limit: "run", used: 3, ceiling: 3 }), /3\/3/);
  assert.match(whyText({ type: "state", from: "running", to: "done" }), /Running to Done/);
  assert.match(whyText({ type: "event", summary: "Something" }), /Something/);
});

test("buildApprovalView exposes risk, TTL and role-gated actions", () => {
  const view = buildApprovalView(
    {
      id: "apr_1",
      task_id: "task_1",
      risk: "R2",
      state: "pending",
      action: { tool: "email", summary: "Send email", impact: "External", preview: "To: a@b.c", reversible: false },
      requested_at: EARLIER,
      expires_at: LATER,
    },
    { now: NOW, role: "owner" },
  );
  assert.equal(view.risk.label, "R2 · external side effect");
  assert.equal(view.ttl.text, "5m 00s");
  assert.equal(view.canAct, true);
  assert.deepEqual(view.allowedActions, ["approve", "reject", "modify"]);
  assert.equal(view.batchApprove.allowed, true);
  assert.equal(view.impact, "External");
  assert.equal(view.preview, "To: a@b.c");
  assert.equal(view.actions.approve.requiresSecondCode, false);
  assert.equal(view.empty, false);
});

test("buildApprovalView denies members and unknown roles", () => {
  const approval = { id: "apr_1", task_id: "task_1", risk: "R2", state: "pending", expires_at: LATER };
  const member = buildApprovalView(approval, { now: NOW, role: "member" });
  assert.equal(member.canAct, false);
  assert.deepEqual(member.allowedActions, []);
  assert.match(member.blockedReason, /role \(member\)/);
  assert.equal(member.actions.approve.disabled, true);

  const approver = buildApprovalView(approval, { now: NOW, role: "approver" });
  assert.equal(approver.canAct, true);

  const unknown = buildApprovalView(approval, { now: NOW, role: "guest" });
  assert.equal(unknown.role, "member");
  assert.equal(unknown.canAct, false);
});

test("buildApprovalView marks expired and decided approvals as blocked", () => {
  const expired = buildApprovalView(
    { id: "apr_1", task_id: "task_1", risk: "R3", state: "pending", expires_at: EARLIER },
    { now: NOW },
  );
  assert.equal(expired.effectiveState, "expired");
  assert.equal(expired.ttl.expired, true);
  assert.equal(expired.canAct, false);
  assert.match(expired.blockedReason, /expired/i);
  assert.equal(expired.risk.requiresSecondCode, true);
  assert.equal(expired.actions.approve.requiresSecondCode, true);

  const decided = buildApprovalView(
    { id: "apr_2", task_id: "task_1", risk: "R2", state: "approved", decided_by: "owner", decision: { kind: "approve" } },
    { now: NOW },
  );
  assert.equal(decided.canAct, false);
  assert.match(decided.blockedReason, /already approved/);
  assert.equal(decided.decisionKind, "approve");
});

test("buildApprovalView handles missing and empty data", () => {
  const empty = buildApprovalView(null, { now: NOW });
  assert.equal(empty.empty, true);
  assert.equal(empty.id, "unknown");
  assert.equal(empty.risk.unknown, true);
  assert.equal(empty.ttl.missing, true);
  assert.equal(empty.canAct, false);
  assert.equal(buildApprovalView({}).empty, true);
});

test("buildReceiptView exposes actions, undo window and irreversible warnings", () => {
  const view = buildReceiptView(
    {
      id: "rec_1",
      task_id: "task_1",
      state: "available",
      created_at: EARLIER,
      undo_expires_at: LATER,
      actions: [
        { tool: "write", summary: "Write file", reversible: true, cost_micros: 1000, duration_ms: 500 },
        { tool: "move", summary: "Move file", reversible: true, compensated: false, cost_micros: 2000, duration_ms: 1500 },
        { tool: "delete", summary: "Delete remote", reversible: false, cost_micros: 500, duration_ms: 100 },
      ],
    },
    { now: NOW },
  );
  assert.equal(view.state, "available");
  assert.equal(view.actionCount, 3);
  assert.equal(view.reversibleCount, 2);
  assert.equal(view.irreversibleCount, 1);
  assert.equal(view.remainingReversible, 2);
  assert.equal(view.undo.canUndo, true);
  assert.equal(view.undo.text, "5m 00s");
  assert.equal(view.totals.costText, "$0.0035");
  assert.equal(view.totals.durationText, "2.1s");
  assert.equal(view.actions[0].undoable, true);
  assert.equal(view.actions[2].undoable, false);
  assert.equal(view.irreversible.hasIrreversible, true);
  assert.match(view.irreversible.warning, /1 action cannot be undone/);
  assert.deepEqual(view.warnings, ["1 action cannot be undone."]);
});

test("buildReceiptView blocks undo for expired, failed, undone and not-reversible receipts", () => {
  const expired = buildReceiptView(
    { id: "r1", task_id: "t1", state: "available", undo_expires_at: EARLIER, actions: [{ tool: "x", reversible: true }] },
    { now: NOW },
  );
  assert.equal(expired.undo.canUndo, false);
  assert.equal(expired.undo.reason, "The undo window has expired.");

  const failed = buildReceiptView(
    { id: "r2", task_id: "t1", state: "failed", actions: [{ tool: "x", reversible: true }] },
    { now: NOW },
  );
  assert.match(failed.undo.reason, /Undo failed/);
  assert.match(failed.warnings.join(" "), /manual repair/);

  const undone = buildReceiptView({ id: "r3", task_id: "t1", state: "undone" }, { now: NOW });
  assert.match(undone.undo.reason, /already undone/);

  const notReversible = buildReceiptView({ id: "r4", task_id: "t1", state: "not_reversible" }, { now: NOW });
  assert.match(notReversible.undo.reason, /no reversible actions/i);

  const missingWindow = buildReceiptView(
    { id: "r5", task_id: "t1", state: "available", actions: [{ tool: "x", reversible: true }] },
    { now: NOW },
  );
  assert.equal(missingWindow.undo.canUndo, false);
  assert.match(missingWindow.undo.reason, /No undo window/);
});

test("buildReceiptView handles empty and compensated actions", () => {
  const empty = buildReceiptView(null, { now: NOW });
  assert.equal(empty.empty, true);
  assert.equal(empty.actionCount, 0);
  assert.equal(buildReceiptView({}).empty, true);

  const compensated = buildReceiptView(
    {
      id: "r1",
      task_id: "t1",
      state: "available",
      undo_expires_at: LATER,
      actions: [{ tool: "x", reversible: true, compensated: true }],
    },
    { now: NOW },
  );
  assert.equal(compensated.remainingReversible, 0);
  assert.equal(compensated.undo.canUndo, false);
  assert.match(compensated.undo.reason, /No reversible actions remain/);
  assert.match(compensated.warnings.join(" "), /already compensated/);
});

test("buildPairingView formats the code and lifecycle state", () => {
  const pending = buildPairingView(
    {
      sid: "pair_1",
      code: "123456",
      endpoint: "https://sbot.example/",
      connection_mode: "named",
      protocol_version: 1,
      expires_at: LATER,
    },
    { now: NOW },
  );
  assert.equal(pending.code, "123456");
  assert.equal(pending.formattedCode, "123 456");
  assert.equal(pending.state, "pending");
  assert.equal(pending.ttl.text, "5m 00s");
  assert.equal(pending.canCancel, true);
  assert.equal(pending.connectionMode, "named");
  assert.equal(pending.protocolVersion, 1);
  assert.match(pending.instructions, /123 456/);
  assert.match(pending.instructions, /sbot\.example/);

  const claimed = buildPairingView({ sid: "p", code: "123456", claimed: true, expires_at: LATER }, { now: NOW });
  assert.equal(claimed.state, "claimed");
  assert.equal(claimed.canCancel, false);

  const expired = buildPairingView({ sid: "p", code: "123456", expires_at: EARLIER }, { now: NOW });
  assert.equal(expired.state, "expired");
  assert.match(expired.instructions, /expired/);

  const revoked = buildPairingView({ sid: "p", code: "123456", revoked: true }, { now: NOW });
  assert.equal(revoked.state, "revoked");
});

test("buildPairingView handles errors and empty data", () => {
  const failed = buildPairingView({ sid: "p", code: "123456", expires_at: LATER }, { now: NOW, error: "tunnel down" });
  assert.equal(failed.state, "error");
  assert.equal(failed.error, "tunnel down");
  assert.match(failed.instructions, /tunnel down/);

  const empty = buildPairingView(null, { now: NOW });
  assert.equal(empty.empty, true);
  assert.equal(empty.code, "——————");
  assert.equal(empty.state, "pending");
  assert.equal(empty.ttl.missing, true);
  assert.equal(buildPairingView({}).empty, true);
});

test("buildDeviceView maps online, offline, revoked and capabilities", () => {
  const online = buildDeviceView(
    { id: "dev_1", name: "Laptop", platform: "linux", status: "online", capabilities: ["pty", "git"], last_seen_at: EARLIER },
    { now: NOW },
  );
  assert.equal(online.online, true);
  assert.equal(online.offline, false);
  assert.equal(online.capabilityCount, 2);
  assert.equal(online.capabilityText, "pty, git");
  assert.equal(online.lastSeenText, "5m ago");
  assert.equal(online.canRevoke, true);

  const offline = buildDeviceView({ id: "dev_2", status: "offline" }, { now: NOW, role: "member" });
  assert.equal(offline.online, false);
  assert.equal(offline.offline, true);
  assert.equal(offline.canRevoke, false);

  const revoked = buildDeviceView({ id: "dev_3", status: "revoked" }, { now: NOW });
  assert.equal(revoked.revoked, true);
  assert.equal(revoked.canRevoke, false);

  const noCaps = buildDeviceView({ id: "dev_4", name: "Phone", status: "online", capabilities: ["", 42, "fs"] }, { now: NOW });
  assert.deepEqual(noCaps.capabilities, ["fs"]);
});

test("buildDeviceView handles empty data", () => {
  const empty = buildDeviceView(null, { now: NOW });
  assert.equal(empty.empty, true);
  assert.equal(empty.name, "Unknown device");
  assert.equal(empty.online, false);
  assert.deepEqual(empty.capabilities, []);
  assert.equal(buildDeviceView({}).empty, true);
});
