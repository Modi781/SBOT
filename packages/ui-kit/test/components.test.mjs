import test from "node:test";
import assert from "node:assert/strict";

import {
  ApprovalCard,
  Badge,
  Button,
  Card,
  DeviceRow,
  EmptyState,
  ErrorState,
  InboxGroup,
  LoadingState,
  NotificationCard,
  PairingCode,
  ReceiptCard,
  RiskBadge,
  TaskCard,
  TimelineStep,
} from "../src/components.mjs";
import { buildInboxViewModel } from "../../ui-core/src/viewmodels.mjs";

const NOW = "2026-12-03T12:00:00Z";
const EARLIER = "2026-12-03T11:55:00Z";
const LATER = "2026-12-03T12:05:00Z";

function openingTag(output, testId) {
  const marker = `data-testid="${testId}"`;
  const index = output.indexOf(marker);
  assert.notEqual(index, -1, `missing ${testId}`);
  const start = output.lastIndexOf("<", index);
  const end = output.indexOf(">", index);
  return output.slice(start, end + 1);
}

function approval(overrides = {}) {
  return {
    id: "apr_1",
    task_id: "task_1",
    risk: "R2",
    state: "pending",
    action: {
      tool: "email.send",
      summary: "Send the weekly report",
      impact: "Sends one email outside the workspace.",
      preview: "To: ops@example.com",
      reversible: false,
    },
    requested_at: EARLIER,
    expires_at: LATER,
    ...overrides,
  };
}

function receipt(overrides = {}) {
  return {
    id: "rec_1",
    task_id: "task_1",
    state: "available",
    created_at: EARLIER,
    undo_expires_at: LATER,
    actions: [
      { tool: "file.write", summary: "Write events", reversible: true, affected: "events.mjs", cost_micros: 1000, duration_ms: 500 },
      { tool: "file.write", summary: "Write components", reversible: true, affected: "components.mjs", cost_micros: 2000, duration_ms: 1500 },
      { tool: "git.push", summary: "Push branch", reversible: false, affected: "origin/x", cost_micros: 500, duration_ms: 100 },
    ],
    ...overrides,
  };
}

test("Button renders variants, disabled, busy and links", () => {
  const primary = Button({ label: "Approve", variant: "primary" });
  assert.match(primary, /<button type="button"/);
  assert.match(primary, /class="sb-button sb-button--primary"/);
  assert.match(primary, /data-testid="sb-button"/);
  assert.match(primary, /Approve/);

  const danger = Button({ label: "Reject", variant: "danger" });
  assert.match(danger, /sb-button--danger/);

  const disabled = Button({ label: "Nope", disabled: true });
  assert.match(disabled, / disabled/);
  assert.match(disabled, /aria-disabled="true"/);
  assert.doesNotMatch(disabled, /aria-busy/);

  const busy = Button({ label: "Working", busy: true });
  assert.match(busy, / disabled/);
  assert.match(busy, /aria-busy="true"/);
  assert.match(busy, /sb-button__spinner/);

  const link = Button({ label: "Open", href: "#/tasks/1" });
  assert.match(link, /<a href="#\/tasks\/1" role="button"/);
  assert.doesNotMatch(link, / disabled/);

  const unsafe = Button({ label: "Unsafe", href: "javascript:alert(1)" });
  assert.doesNotMatch(unsafe, /<a /);
  assert.match(unsafe, /<button /);
});

test("Button escapes labels and supports aria-label overrides", () => {
  const output = Button({ label: `<img src=x onerror="alert(1)">`, ariaLabel: `Approve "x"` });
  assert.equal(output.includes("<img"), false);
  assert.match(output, /&lt;img src=x onerror=&quot;alert\(1\)&quot;&gt;/);
  assert.match(output, /aria-label="Approve &quot;x&quot;"/);
});

test("Badge renders tones, mono and an empty fallback", () => {
  const output = Badge({ label: "done", tone: "success", mono: true });
  assert.match(output, /class="sb-badge sb-badge--success is-mono"/);
  assert.match(output, /data-tone="success"/);
  assert.match(output, /aria-label="done"/);
  assert.match(Badge({ label: "" }), />—<\/span>/);
});

test("RiskBadge labels R0-R3 and treats unknown risk as high", () => {
  const r0 = RiskBadge({ risk: "R0" });
  assert.match(r0, /risk-r0/);
  assert.match(r0, /R0 · read-only/);
  assert.match(r0, /role="img"/);
  assert.match(r0, /aria-label="Risk R0 · read-only"/);

  assert.match(RiskBadge({ risk: "R1" }), /risk-r1/);
  assert.match(RiskBadge({ risk: "R2" }), /risk-r2/);
  assert.match(RiskBadge({ risk: "R3" }), /risk-r3/);

  const unknown = RiskBadge({ risk: undefined });
  assert.match(unknown, /risk-unknown/);
  assert.match(unknown, /Unrated risk/);
  assert.match(unknown, /data-risk="R\?"/);
});

test("Card renders content and loading, error and empty states", () => {
  const content = Card({
    title: "Summary",
    subtitle: "task_1",
    body: "<p>Body</p>",
    actions: Button({ label: "Open", testId: "card-action" }),
    footer: "Updated",
  });
  assert.match(content, /data-testid="sb-card"/);
  assert.match(content, /role="group"/);
  assert.match(content, /aria-label="Summary"/);
  assert.match(content, />Summary</);
  assert.match(content, /<p>Body<\/p>/);
  assert.match(content, /data-testid="card-action"/);

  const empty = Card({ title: "Nothing", empty: true });
  assert.match(empty, /data-testid="sb-card"/);
  assert.match(empty, /role="status"/);
  assert.match(empty, /Nothing here yet/);

  const loading = Card({ loading: true });
  assert.match(loading, /data-testid="sb-card"/);
  assert.match(loading, /aria-busy="true"/);

  const error = Card({ error: "boom" });
  assert.match(error, /data-testid="sb-card"/);
  assert.match(error, /role="alert"/);
  assert.match(error, /boom/);
});

test("EmptyState, LoadingState and ErrorState expose accessible roles", () => {
  const empty = EmptyState({ title: "No tasks", message: "Create one." });
  assert.match(empty, /role="status"/);
  assert.match(empty, /aria-live="polite"/);
  assert.match(empty, /data-testid="sb-empty-state"/);

  const loading = LoadingState({ label: "Loading tasks…" });
  assert.match(loading, /role="status"/);
  assert.match(loading, /aria-live="polite"/);
  assert.match(loading, /aria-busy="true"/);
  assert.match(loading, /aria-label="Loading tasks…"/);

  const error = ErrorState({ title: "Failed", message: `<script>x</script>` });
  assert.match(error, /role="alert"/);
  assert.match(error, /aria-live="assertive"/);
  assert.equal(error.includes("<script"), false);
  assert.match(error, /&lt;script&gt;x&lt;\/script&gt;/);
});

test("ApprovalCard renders risk, impact, preview, TTL and enabled actions for owners", () => {
  const output = ApprovalCard(approval(), { now: NOW, role: "owner" });
  assert.match(output, /data-testid="sb-approval-card"/);
  assert.match(output, /data-approval-id="apr_1"/);
  assert.match(output, /aria-label="Approval: Send the weekly report"/);
  assert.match(output, /R2 · external side effect/);
  assert.match(output, /Sends one email outside the workspace/);
  assert.match(output, /To: ops@example.com/);
  assert.match(output, /data-testid="sb-approval-ttl"/);
  assert.match(output, /TTL 5m 00s/);
  assert.match(output, /role="timer"/);
  assert.match(output, /data-testid="sb-approval-action-approve"/);
  assert.doesNotMatch(openingTag(output, "sb-approval-action-approve"), /disabled/);
  assert.doesNotMatch(openingTag(output, "sb-approval-action-reject"), /disabled/);
  assert.doesNotMatch(openingTag(output, "sb-approval-action-modify"), /disabled/);
  assert.doesNotMatch(output, /sb-approval-second-code/);
});

test("ApprovalCard disables actions for members and requires a second code for R3 owners", () => {
  const member = ApprovalCard(approval(), { now: NOW, role: "member" });
  assert.match(member, /role="note"/);
  assert.match(member, /cannot decide approvals/);
  assert.match(openingTag(member, "sb-approval-action-approve"), /aria-disabled="true"/);
  assert.match(openingTag(member, "sb-approval-action-approve"), / disabled/);
  assert.match(openingTag(member, "sb-approval-action-reject"), / disabled/);

  const r3 = ApprovalCard(approval({ risk: "R3", action: { ...approval().action, summary: "Read secrets" } }), {
    now: NOW,
    role: "owner",
  });
  assert.match(r3, /R3 · destructive \/ credentials/);
  assert.match(r3, /data-testid="sb-approval-second-code"/);
  assert.match(r3, /inputmode="numeric"/);
  assert.match(r3, /aria-label="Six-digit second code for R3 approval"/);
  assert.doesNotMatch(openingTag(r3, "sb-approval-action-approve"), /disabled/);
});

test("ApprovalCard marks expired approvals and escapes user text", () => {
  const expired = ApprovalCard(
    approval({
      expires_at: EARLIER,
      summary: `<script>bad</script>`,
      action: { ...approval().action, impact: `<b>impact</b>` },
    }),
    { now: NOW, role: "owner" },
  );
  assert.match(expired, /state-expired/);
  assert.match(expired, /is-expired/);
  assert.match(expired, /expired/i);
  assert.match(openingTag(expired, "sb-approval-action-approve"), / disabled/);

  const xss = ApprovalCard(
    approval({
      action: {
        tool: "x",
        summary: `<img src=x onerror="alert(1)">`,
        impact: `<script>alert(2)</script>`,
        preview: `"><svg onload="alert(3)">`,
        reversible: false,
      },
    }),
    { now: NOW },
  );
  assert.equal(xss.includes("<img"), false);
  assert.equal(xss.includes("<script"), false);
  assert.equal(xss.includes("<svg"), false);
});

test("ApprovalCard covers empty, loading and error states", () => {
  const empty = ApprovalCard(null, { empty: true });
  assert.match(empty, /data-testid="sb-approval-card"/);
  assert.match(empty, /role="status"/);

  const loading = ApprovalCard(null, { loading: true });
  assert.match(loading, /data-testid="sb-approval-card"/);
  assert.match(loading, /aria-busy="true"/);

  const error = ApprovalCard(null, { error: "not found" });
  assert.match(error, /data-testid="sb-approval-card"/);
  assert.match(error, /role="alert"/);
  assert.match(error, /not found/);
});

test("ReceiptCard renders actions, undo window and irreversible warnings", () => {
  const output = ReceiptCard(receipt(), { now: NOW });
  assert.match(output, /data-testid="sb-receipt-card"/);
  assert.match(output, /data-receipt-id="rec_1"/);
  assert.match(output, /Undo window 5m 00s/);
  assert.match(output, /role="timer"/);
  assert.equal((output.match(/data-testid="sb-receipt-action"/g) ?? []).length, 3);
  assert.equal((output.match(/data-testid="sb-receipt-undo-action"/g) ?? []).length, 2);
  assert.match(output, /data-testid="sb-receipt-irreversible"/);
  assert.match(output, /1 action cannot be undone/);
  assert.match(output, /irreversible/);
  assert.doesNotMatch(openingTag(output, "sb-receipt-undo-button"), /disabled/);
});

test("ReceiptCard disables undo when expired and covers empty/loading/error", () => {
  const expired = ReceiptCard(receipt({ undo_expires_at: EARLIER }), { now: NOW });
  assert.match(openingTag(expired, "sb-receipt-undo-button"), / disabled/);
  assert.match(expired, /The undo window has expired/);
  assert.match(expired, /is-expired/);

  const empty = ReceiptCard(null, { empty: true });
  assert.match(empty, /data-testid="sb-receipt-card"/);
  assert.match(empty, /role="status"/);

  const loading = ReceiptCard(null, { loading: true });
  assert.match(loading, /aria-busy="true"/);

  const error = ReceiptCard(null, { error: "missing" });
  assert.match(error, /role="alert"/);
});

test("TaskCard renders task identity, state, cost and duration", () => {
  const output = TaskCard({
    task: {
      id: "task_1",
      title: "Ship UI",
      state: "waiting_approval",
      risk: "R2",
      device: "laptop",
      cost_micros: 2_450_000,
      duration_ms: 184_000,
      updated_at: EARLIER,
    },
    now: NOW,
  });
  assert.match(output, /data-testid="sb-task-card"/);
  assert.match(output, /data-task-id="task_1"/);
  assert.match(output, /Ship UI/);
  assert.match(output, /Waiting approval/);
  assert.match(output, /device laptop/);
  assert.match(output, /risk-r2/);
  assert.match(output, /\$2\.45/);
  assert.match(output, /3m 04s/);
  assert.match(output, /5m ago/);
});

test("TaskCard covers empty, loading, error and escaping", () => {
  const empty = TaskCard({ empty: true });
  assert.match(empty, /data-testid="sb-task-card"/);
  assert.match(empty, /role="status"/);

  const loading = TaskCard({ loading: true });
  assert.match(loading, /aria-busy="true"/);

  const error = TaskCard({ error: "gone" });
  assert.match(error, /role="alert"/);

  const xss = TaskCard({ task: { id: "t", title: `<script>x</script>`, state: "running" } });
  assert.equal(xss.includes("<script"), false);
});

test("InboxGroup renders counts, rows and its empty state", () => {
  const inbox = buildInboxViewModel(
    [
      { id: "n1", category: "needs_decision", title: "Pick one", why: "Blocking", created_at: NOW },
      { id: "n2", category: "needs_decision", title: "Pick two", priority: "high", created_at: EARLIER },
    ],
    { now: NOW },
  );
  const group = inbox.groups.needsDecision;
  const output = InboxGroup(group);
  assert.match(output, /data-testid="sb-inbox-group"/);
  assert.match(output, /data-group="needsDecision"/);
  assert.match(output, /aria-label="Needs decision \(2\)"/);
  assert.match(output, /role="list"/);
  assert.equal((output.match(/data-testid="sb-notification-card"/g) ?? []).length, 2);
  assert.match(output, /data-empty="false"/);

  const empty = InboxGroup({ key: "completed", label: "Completed", count: 0, items: [] });
  assert.match(empty, /No items in this group/);
  assert.match(empty, /data-empty="true"/);

  const loading = InboxGroup({ loading: true });
  assert.match(loading, /data-testid="sb-inbox-group"/);
  assert.match(loading, /aria-busy="true"/);

  const error = InboxGroup({ error: "broken" });
  assert.match(error, /role="alert"/);
});

test("NotificationCard renders why-you rationale and unread state", () => {
  const inbox = buildInboxViewModel(
    [
      {
        id: "n1",
        category: "needs_decision",
        priority: "urgent",
        title: "Decide",
        why: "Only you can choose.",
        body: "Pick a format.",
        created_at: NOW,
        payload: { task_id: "task_1" },
      },
    ],
    { now: NOW },
  );
  const output = NotificationCard(inbox.groups.needsDecision.items[0]);
  assert.match(output, /data-testid="sb-notification-card"/);
  assert.match(output, /role="listitem"/);
  assert.match(output, /data-unread="true"/);
  assert.match(output, /Why you:<\/strong> Only you can choose\./);
  assert.match(output, /urgent/);
  assert.match(output, /task task_1/);
});

test("NotificationCard covers empty, loading, error and escaping", () => {
  assert.match(NotificationCard(null, { empty: true }), /role="status"/);
  assert.match(NotificationCard(null, { loading: true }), /aria-busy="true"/);
  assert.match(NotificationCard(null, { error: "nope" }), /role="alert"/);

  const xss = NotificationCard({ id: "n", title: `<script>x</script>`, why: `<img onerror="x">`, href: "javascript:alert(1)" });
  assert.equal(xss.includes("<script"), false);
  assert.equal(xss.includes("<img"), false);
  assert.equal(xss.includes("javascript:"), false);
});

test("PairingCode renders the code, TTL and pairing actions", () => {
  const output = PairingCode(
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
  assert.match(output, /data-testid="sb-pairing-code"/);
  assert.match(output, /data-testid="sb-pairing-digits"/);
  assert.match(output, /123 456/);
  assert.match(output, /aria-label="Six-digit pairing code"/);
  assert.match(output, /Expires in 5m 00s/);
  assert.match(output, /role="timer"/);
  assert.match(output, /protocol 1/);
  assert.match(output, /named/);
  assert.match(output, /https:\/\/sbot\.example\//);
  assert.doesNotMatch(openingTag(output, "sb-pairing-copy"), /disabled/);
  assert.doesNotMatch(openingTag(output, "sb-pairing-cancel"), /disabled/);
});

test("PairingCode handles claimed, expired, empty, loading and error states", () => {
  const claimed = PairingCode({ code: "123456", claimed: true, expires_at: LATER }, { now: NOW });
  assert.match(claimed, /state-claimed/);
  assert.match(openingTag(claimed, "sb-pairing-cancel"), / disabled/);

  const expired = PairingCode({ code: "123456", expires_at: EARLIER }, { now: NOW });
  assert.match(expired, /state-expired/);
  assert.match(openingTag(expired, "sb-pairing-cancel"), / disabled/);
  assert.match(openingTag(expired, "sb-pairing-copy"), / disabled/);

  assert.match(PairingCode(null, { empty: true }), /role="status"/);
  assert.match(PairingCode(null, { loading: true }), /aria-busy="true"/);
  assert.match(PairingCode(null, { error: "down" }), /role="alert"/);
});

test("DeviceRow renders status, capabilities and role-gated revoke", () => {
  const online = DeviceRow(
    {
      id: "dev_1",
      name: "Laptop",
      platform: "linux",
      status: "online",
      capabilities: ["pty", "git"],
      last_seen_at: EARLIER,
    },
    { now: NOW, role: "owner" },
  );
  assert.match(online, /data-testid="sb-device-row"/);
  assert.match(online, /role="listitem"/);
  assert.match(online, /aria-label="Device Laptop, Online"/);
  assert.match(online, /data-testid="sb-device-capability"/);
  assert.match(online, /last seen 5m ago/);
  assert.doesNotMatch(openingTag(online, "sb-device-revoke"), /disabled/);

  const offline = DeviceRow({ id: "dev_2", name: "Phone", status: "offline" }, { now: NOW, role: "member" });
  assert.match(offline, /state-offline/);
  assert.match(openingTag(offline, "sb-device-revoke"), / disabled/);

  assert.match(DeviceRow(null, { empty: true }), /role="status"/);
  assert.match(DeviceRow(null, { loading: true }), /aria-busy="true"/);
  assert.match(DeviceRow(null, { error: "gone" }), /role="alert"/);
});

test("TimelineStep renders type, status, why, duration, cost and IO", () => {
  const step = {
    type: "tool",
    title: "shell",
    tool: "shell",
    status: "finished",
    durationMs: 1500,
    durationText: "1.5s",
    costMicros: 2000,
    costText: "$0.0020",
    why: "Tool shell finished in 1.5s.",
    stateTone: "success",
    arguments: { cmd: "ls" },
    output: "file.txt",
  };
  const output = TimelineStep(step);
  assert.match(output, /^<li/);
  assert.match(output, /data-testid="sb-timeline-step"/);
  assert.match(output, /data-kind="tool"/);
  assert.match(output, /data-status="finished"/);
  assert.match(output, /1\.5s/);
  assert.match(output, /\$0\.0020/);
  assert.match(output, /Tool shell finished/);
  assert.match(output, /<details/);
  assert.match(output, /file\.txt/);

  const empty = TimelineStep(null);
  assert.match(empty, /is-empty/);
  assert.match(empty, /No step data/);
});

test("every component output carries a data-testid", () => {
  const inbox = buildInboxViewModel([{ id: "n", category: "anomaly", title: "x", created_at: NOW }], { now: NOW });
  const outputs = [
    Button({ label: "x" }),
    Badge({ label: "x" }),
    RiskBadge({ risk: "R2" }),
    Card({ title: "x", body: "y" }),
    EmptyState({}),
    LoadingState({}),
    ErrorState({}),
    ApprovalCard(approval(), { now: NOW }),
    ReceiptCard(receipt(), { now: NOW }),
    TaskCard({ task: { id: "t", title: "x", state: "running" } }),
    InboxGroup(inbox.groups.anomaly),
    NotificationCard(inbox.groups.anomaly.items[0]),
    PairingCode({ code: "123456", expires_at: LATER }, { now: NOW }),
    DeviceRow({ id: "d", name: "d", status: "online" }, { now: NOW }),
    TimelineStep({ type: "event", title: "x", status: "info" }),
  ];
  for (const output of outputs) {
    assert.match(output, /data-testid="/);
  }
});
