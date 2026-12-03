import test from "node:test";
import assert from "node:assert/strict";

import {
  ScreenApprovals,
  ScreenInbox,
  ScreenPairing,
  ScreenTask,
} from "../src/components.mjs";
import {
  buildApprovalView,
  buildDeviceView,
  buildInboxViewModel,
  buildPairingView,
  buildTaskTimeline,
} from "../../ui-core/src/viewmodels.mjs";

const NOW = "2026-12-03T12:00:00Z";
const EARLIER = "2026-12-03T11:55:00Z";
const LATER = "2026-12-03T12:05:00Z";

function task() {
  return {
    id: "task_1",
    title: "Ship UI",
    state: "waiting_approval",
    risk: "R2",
    device: "laptop",
    cost_micros: 1_000_000,
    duration_ms: 60_000,
  };
}

function timeline() {
  return buildTaskTimeline(
    [
      { seq: 1, ts: EARLIER, kind: "run_started", aggregate_id: "run_1", payload: { id: "run_1", task_id: "task_1", state: "running", model: "gpt" } },
      { seq: 2, ts: EARLIER, kind: "tool_call_started", aggregate_id: "call_1", payload: { task_id: "task_1", run_id: "run_1", call_id: "call_1", tool: "shell" } },
      { seq: 3, ts: NOW, kind: "tool_call_finished", aggregate_id: "call_1", payload: { task_id: "task_1", run_id: "run_1", call_id: "call_1", tool: "shell", ok: true, duration_ms: 1500, cost_micros: 2000 } },
      { seq: 4, ts: NOW, kind: "task_state_changed", aggregate_id: "task_1", payload: { task_id: "task_1", from: "running", to: "waiting_approval" } },
    ],
    { task: task() },
  );
}

function notifications() {
  return [
    { id: "n1", category: "needs_decision", title: "Pick a format", why: "Blocking", created_at: NOW },
    { id: "n2", category: "pending_approval", title: "Approve push", priority: "high", created_at: EARLIER },
    { id: "n3", category: "anomaly", title: "Stalled", created_at: EARLIER },
  ];
}

function approval(overrides = {}) {
  return {
    id: "apr_1",
    task_id: "task_1",
    risk: "R2",
    state: "pending",
    action: { tool: "email", summary: "Send report", impact: "External", reversible: false },
    expires_at: LATER,
    ...overrides,
  };
}

test("ScreenInbox composes groups and counts", () => {
  const inbox = buildInboxViewModel(notifications(), { now: NOW });
  const output = ScreenInbox({ inbox });
  assert.match(output, /data-testid="sb-screen-inbox"/);
  assert.match(output, /role="region"/);
  assert.match(output, /aria-label="Inbox"/);
  assert.match(output, /<h1 class="sb-screen__title">Inbox<\/h1>/);
  assert.match(output, /3 items · 2 need you/);
  assert.match(output, /data-group="needsDecision"/);
  assert.match(output, /data-group="pendingApproval"/);
  assert.match(output, /data-group="anomaly"/);
  assert.match(output, /data-testid="sb-notification-card"/);
});

test("ScreenInbox covers empty, loading and error states", () => {
  const empty = ScreenInbox({ notifications: [] });
  assert.match(empty, /data-testid="sb-screen-inbox"/);
  assert.match(empty, /data-testid="sb-inbox-empty"/);
  assert.match(empty, /role="status"/);

  const loading = ScreenInbox({ loading: true });
  assert.match(loading, /data-testid="sb-screen-inbox"/);
  assert.match(loading, /aria-busy="true"/);
  assert.match(loading, /data-testid="sb-inbox-loading"/);
  assert.match(loading, /role="status"/);

  const error = ScreenInbox({ error: "daemon down" });
  assert.match(error, /data-testid="sb-screen-inbox"/);
  assert.match(error, /data-testid="sb-inbox-error"/);
  assert.match(error, /role="alert"/);
  assert.match(error, /daemon down/);
});

test("ScreenTask composes the task card and timeline steps", () => {
  const output = ScreenTask({ task: task(), timeline: timeline() });
  assert.match(output, /data-testid="sb-screen-task"/);
  assert.match(output, /aria-label="Ship UI"/);
  assert.match(output, /data-testid="sb-task-card"/);
  assert.match(output, /data-testid="sb-timeline-step"/);
  assert.match(output, /data-kind="model"/);
  assert.match(output, /data-kind="tool"/);
  assert.match(output, /data-kind="state"/);
  assert.match(output, /Tool shell finished/);
  assert.match(output, /4 events/);
  assert.match(output, /cost \$1\.00/);
});

test("ScreenTask covers empty, loading and error states", () => {
  const empty = ScreenTask({ empty: true });
  assert.match(empty, /data-testid="sb-screen-task"/);
  assert.match(empty, /data-testid="sb-task-empty"/);
  assert.match(empty, /role="status"/);

  const noEvents = ScreenTask({ task: task(), events: [] });
  assert.match(noEvents, /data-testid="sb-timeline-empty"/);
  assert.match(noEvents, /No events yet/);

  const loading = ScreenTask({ loading: true });
  assert.match(loading, /aria-busy="true"/);
  assert.match(loading, /data-testid="sb-task-loading"/);

  const error = ScreenTask({ error: "no task" });
  assert.match(error, /role="alert"/);
  assert.match(error, /no task/);
});

test("ScreenApprovals composes role-gated approval cards", () => {
  const output = ScreenApprovals({ approvals: [approval(), approval({ id: "apr_2", risk: "R3" })], role: "owner", now: NOW });
  assert.match(output, /data-testid="sb-screen-approvals"/);
  assert.match(output, /role="list"/);
  assert.equal((output.match(/data-testid="sb-approval-card"/g) ?? []).length, 2);
  assert.match(output, /2 pending/);
  assert.match(output, /R3 · destructive/);

  const member = ScreenApprovals({ approvals: [approval()], role: "member", now: NOW });
  assert.match(member, /cannot decide approvals/);
});

test("ScreenApprovals covers empty, loading and error states", () => {
  const empty = ScreenApprovals({ approvals: [] });
  assert.match(empty, /data-testid="sb-approvals-empty"/);
  assert.match(empty, /role="status"/);

  const loading = ScreenApprovals({ loading: true });
  assert.match(loading, /aria-busy="true"/);
  assert.match(loading, /data-testid="sb-approvals-loading"/);

  const error = ScreenApprovals({ error: "approvals down" });
  assert.match(error, /role="alert"/);
  assert.match(error, /approvals down/);
});

test("ScreenPairing composes the code and device rows", () => {
  const output = ScreenPairing({
    pairing: {
      sid: "pair_1",
      code: "123456",
      endpoint: "https://sbot.example/",
      protocol_version: 1,
      expires_at: LATER,
    },
    devices: [
      { id: "dev_1", name: "Laptop", platform: "linux", status: "online", capabilities: ["pty"] },
      { id: "dev_2", name: "Phone", platform: "android", status: "offline", capabilities: ["push"] },
    ],
    now: NOW,
  });
  assert.match(output, /data-testid="sb-screen-pairing"/);
  assert.match(output, /data-testid="sb-pairing-code"/);
  assert.match(output, /123 456/);
  assert.equal((output.match(/data-testid="sb-device-row"/g) ?? []).length, 2);
  assert.match(output, /2 devices/);
});

test("ScreenPairing covers empty, loading and error states", () => {
  const empty = ScreenPairing({ empty: true });
  assert.match(empty, /data-testid="sb-pairing-empty"/);
  assert.match(empty, /role="status"/);

  const noDevices = ScreenPairing({ pairing: { code: "123456", expires_at: LATER }, devices: [], now: NOW });
  assert.match(noDevices, /data-testid="sb-device-list-empty"/);

  const loading = ScreenPairing({ loading: true });
  assert.match(loading, /aria-busy="true"/);
  assert.match(loading, /data-testid="sb-pairing-loading"/);

  const error = ScreenPairing({ error: "pairing down" });
  assert.match(error, /role="alert"/);
  assert.match(error, /pairing down/);
});

test("screens accept prebuilt ui-core view models", () => {
  const inbox = buildInboxViewModel(notifications(), { now: NOW });
  const approvals = [buildApprovalView(approval(), { now: NOW })];
  const pairing = buildPairingView({ code: "123456", endpoint: "https://sbot.example/", expires_at: LATER }, { now: NOW });
  const devices = [buildDeviceView({ id: "d", name: "Laptop", status: "online", capabilities: ["pty"] }, { now: NOW })];

  assert.match(ScreenInbox({ inbox }), /data-group="needsDecision"/);
  assert.match(ScreenApprovals({ approvals, role: "owner", now: NOW }), /data-testid="sb-approval-card"/);
  assert.match(ScreenPairing({ pairing, devices, now: NOW }), /data-testid="sb-pairing-code"/);
  assert.match(ScreenTask({ task: task(), timeline: timeline() }), /data-testid="sb-timeline-step"/);
});
