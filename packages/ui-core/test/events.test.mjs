import test from "node:test";
import assert from "node:assert/strict";

import { EventMerger, mergeEvents } from "../src/events.mjs";

const T0 = "2026-12-03T12:00:00Z";
const T1 = "2026-12-03T12:00:05Z";
const T2 = "2026-12-03T12:00:10Z";

function event(seq, kind, payload, extra = {}) {
  return { id: `evt_${seq}`, seq, ts: T0, kind, aggregate_id: payload?.task_id ?? payload?.id ?? "agg", payload, ...extra };
}

test("mergeEvents orders by seq and drops duplicate sequences", () => {
  const result = mergeEvents(
    [event(2, "run_delta", { text: "old" })],
    [event(3, "run_delta", { text: "c" }), event(1, "run_delta", { text: "a" }), event(2, "run_delta", { text: "dup" })],
  );
  assert.deepEqual(result.events.map((item) => item.seq), [1, 2, 3]);
  assert.equal(result.events[1].payload.text, "old");
  assert.equal(result.added, 2);
  assert.equal(result.dropped, 1);
  assert.equal(result.truncated, 0);
  assert.equal(result.gap, null);
});

test("mergeEvents detects all missing sequence ranges", () => {
  const result = mergeEvents([event(1, "x", {})], [event(3, "x", {}), event(5, "x", {})]);
  assert.deepEqual(result.gaps, [
    { from: 2, to: 2 },
    { from: 4, to: 4 },
  ]);
  assert.deepEqual(result.gap, { from: 2, to: 2 });
});

test("mergeEvents can report an initial expected range", () => {
  const result = mergeEvents([], [event(4, "x", {})], { expectedStart: 1 });
  assert.deepEqual(result.gaps, [{ from: 1, to: 3 }]);
});

test("mergeEvents caps retention to the newest events", () => {
  const events = [1, 2, 3, 4, 5].map((seq) => event(seq, "x", {}));
  const result = mergeEvents([], events, { cap: 2 });
  assert.deepEqual(result.events.map((item) => item.seq), [4, 5]);
  assert.equal(result.truncated, 3);
});

test("mergeEvents places events without a sequence after sequenced events", () => {
  const result = mergeEvents(
    [],
    [
      { id: "anon-b", kind: "x", ts: T1, payload: {} },
      event(2, "x", {}, { ts: T2 }),
      { id: "anon-a", kind: "x", ts: T0, payload: {} },
    ],
  );
  assert.equal(result.events[0].id, "evt_2");
  assert.deepEqual(result.events.slice(1).map((item) => item.id), ["anon-a", "anon-b"]);
});

test("mergeEvents accepts a push wrapper with a nested event", () => {
  const result = mergeEvents([], [{ seq: 7, event: { id: "evt_7", seq: 7, kind: "task_created", payload: { id: "task_1" } } }]);
  assert.equal(result.events.length, 1);
  assert.equal(result.events[0].seq, 7);
  assert.equal(result.events[0].kind, "task_created");
});

test("EventMerger merges task creation and state updates", () => {
  const merger = new EventMerger();
  merger.add(event(1, "task_created", { id: "task_1", title: "Build UI", state: "proposed" }));
  merger.add(event(2, "task_state_changed", { task_id: "task_1", from: "proposed", to: "running" }, { ts: T1 }));
  const snapshot = merger.snapshot();
  assert.equal(snapshot.tasks.length, 1);
  assert.equal(snapshot.tasks[0].id, "task_1");
  assert.equal(snapshot.tasks[0].title, "Build UI");
  assert.equal(snapshot.tasks[0].state, "running");
  assert.equal(snapshot.events.length, 2);
  assert.equal(snapshot.eventsByTask.task_1.length, 2);
  assert.equal(snapshot.lastSeq, 2);
});

test("EventMerger drops duplicate sequences without duplicating state", () => {
  const merger = new EventMerger();
  merger.add(event(1, "task_created", { id: "task_1", title: "Once", state: "proposed" }));
  const result = merger.add(event(1, "task_created", { id: "task_1", title: "Twice", state: "proposed" }));
  assert.equal(result.dropped, 1);
  assert.equal(merger.snapshot().tasks.length, 1);
  assert.equal(merger.snapshot().tasks[0].title, "Once");
});

test("EventMerger merges runs and run state changes", () => {
  const merger = new EventMerger();
  merger.add(
    event(1, "run_started", {
      id: "run_1",
      task_id: "task_1",
      state: "running",
      model: "gpt-test",
      started_at: T0,
    }),
  );
  merger.add(event(2, "run_state_changed", { run_id: "run_1", task_id: "task_1", from: "running", to: "done" }, { ts: T2 }));
  const snapshot = merger.snapshot();
  assert.equal(snapshot.runs.length, 1);
  assert.equal(snapshot.runs[0].model, "gpt-test");
  assert.equal(snapshot.runs[0].state, "done");
  assert.equal(snapshot.runs[0].ended_at, T2);
});

test("EventMerger accumulates run deltas per task", () => {
  const merger = new EventMerger();
  merger.add(event(1, "run_delta", { task_id: "task_1", run_id: "run_1", text: "hello " }));
  merger.add(event(2, "run_delta", { task_id: "task_1", run_id: "run_1", text: "world" }));
  assert.equal(merger.snapshot().deltas.task_1, "hello world");
});

test("EventMerger applies approval decisions to an existing approval", () => {
  const merger = new EventMerger();
  merger.add(
    event(1, "approval_requested", {
      id: "apr_1",
      task_id: "task_1",
      risk: "R2",
      state: "pending",
      action: { summary: "Send email", tool: "email" },
      requested_at: T0,
      expires_at: T2,
    }),
  );
  merger.add(
    event(2, "approval_decided", {
      approval_id: "apr_1",
      task_id: "task_1",
      decision: { kind: "approve" },
      decided_by: "owner",
      decided_at: T1,
    }),
  );
  const approval = merger.snapshot().approvals[0];
  assert.equal(approval.state, "approved");
  assert.equal(approval.decided_by, "owner");
  assert.deepEqual(approval.decision, { kind: "approve" });
});

test("EventMerger indexes receipts by task and updates notifications and devices", () => {
  const merger = new EventMerger();
  merger.add(
    event(1, "receipt_created", {
      id: "rec_1",
      task_id: "task_1",
      state: "available",
      actions: [],
      undo_expires_at: T2,
    }),
  );
  merger.add(event(2, "notification_created", { id: "ntf_1", category: "needs_decision", title: "Decide" }));
  merger.add(event(3, "device_registered", { id: "dev_1", name: "Laptop", status: "online", capabilities: ["pty"] }));
  merger.add(event(4, "receipt_updated", { id: "rec_1", task_id: "task_1", state: "undone" }));
  const snapshot = merger.snapshot();
  assert.equal(snapshot.receipts.length, 1);
  assert.equal(snapshot.receiptsByTask.task_1.state, "undone");
  assert.equal(snapshot.notifications.length, 1);
  assert.equal(snapshot.devices[0].name, "Laptop");
});

test("EventMerger keeps watchdog alerts and caps them", () => {
  const merger = new EventMerger();
  for (let seq = 1; seq <= 55; seq += 1) {
    merger.add(event(seq, "watchdog_alert", { alert: { message: `alert ${seq}` } }));
  }
  const alerts = merger.snapshot().watchdogAlerts;
  assert.equal(alerts.length, 50);
  assert.equal(alerts[0].message, "alert 6");
  assert.equal(alerts[49].message, "alert 55");
});

test("EventMerger is deterministic for out-of-order arrival", () => {
  const merger = new EventMerger();
  merger.add(event(3, "task_state_changed", { task_id: "task_1", from: "running", to: "done" }, { ts: T2 }));
  merger.add(event(1, "task_created", { id: "task_1", title: "Late", state: "proposed" }));
  merger.add(event(2, "task_state_changed", { task_id: "task_1", from: "proposed", to: "running" }, { ts: T1 }));
  const task = merger.snapshot().tasks[0];
  assert.equal(task.title, "Late");
  assert.equal(task.state, "done");
  assert.equal(merger.snapshot().lastSeq, 3);
});

test("EventMerger reports and then clears gaps", () => {
  const merger = new EventMerger();
  merger.add(event(1, "task_created", { id: "task_1", title: "Gap", state: "proposed" }));
  const first = merger.add(event(3, "task_state_changed", { task_id: "task_1", to: "running" }));
  assert.deepEqual(first.gap, { from: 2, to: 2 });
  assert.deepEqual(merger.snapshot().gaps, [{ from: 2, to: 2 }]);
  const second = merger.add(event(2, "run_delta", { task_id: "task_1", text: "filled" }));
  assert.equal(second.gap, null);
  assert.deepEqual(merger.snapshot().gaps, []);
});

test("EventMerger reset clears events and state", () => {
  const merger = new EventMerger();
  merger.add(event(1, "task_created", { id: "task_1", title: "Reset", state: "proposed" }));
  merger.reset();
  const snapshot = merger.snapshot();
  assert.equal(snapshot.tasks.length, 0);
  assert.equal(snapshot.events.length, 0);
  assert.equal(snapshot.lastSeq, 0);
  assert.deepEqual(snapshot.gaps, []);
});

test("EventMerger snapshots are isolated from later mutation", () => {
  const merger = new EventMerger();
  merger.add(event(1, "task_created", { id: "task_1", title: "Safe", state: "proposed" }));
  const snapshot = merger.snapshot();
  snapshot.tasks[0].title = "Mutated";
  assert.equal(merger.snapshot().tasks[0].title, "Safe");
});

test("EventMerger.push is an alias for add", () => {
  const merger = new EventMerger();
  const result = merger.push({ seq: 1, event: { seq: 1, kind: "run_delta", payload: { task_id: "task_1", text: "x" } } });
  assert.equal(result.added, 1);
  assert.equal(merger.snapshot().deltas.task_1, "x");
});
