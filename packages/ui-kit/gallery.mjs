/**
 * Static gallery for the P0 component kit.
 *
 * `renderGallery()` returns a complete HTML document that can be written to a
 * file and opened without a build step. Every component is shown in its
 * default, empty, loading and error variants where the component supports them.
 *
 * @module @sbot/ui-kit/gallery
 */

import tokens from "../ui-tokens/tokens.json" with { type: "json" };
import {
  buildApprovalView,
  buildDeviceView,
  buildInboxViewModel,
  buildPairingView,
  buildReceiptView,
  buildTaskTimeline,
} from "../ui-core/src/index.mjs";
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
  ScreenApprovals,
  ScreenInbox,
  ScreenPairing,
  ScreenTask,
  TaskCard,
  TimelineStep,
} from "./src/components.mjs";
import { html, raw, renderHtml } from "./src/html.mjs";

const NOW = "2026-12-03T12:00:00Z";
const EARLIER = "2026-12-03T11:55:00Z";
const LATER = "2026-12-03T12:05:00Z";

/** Section ids rendered by the gallery, in document order. */
export const GALLERY_SECTIONS = Object.freeze([
  "button",
  "badge",
  "risk-badge",
  "card",
  "empty-state",
  "loading-state",
  "error-state",
  "approval-card",
  "receipt-card",
  "task-card",
  "inbox-group",
  "notification-card",
  "pairing-code",
  "device-row",
  "timeline-step",
  "screen-inbox",
  "screen-task",
  "screen-approvals",
  "screen-pairing",
]);

function tokenPrefix(prefix, key) {
  const segment = String(key).replace(/[^A-Za-z0-9_-]/g, "-");
  return prefix ? `${prefix}-${segment}` : segment;
}

function flattenTokens(value, prefix, output) {
  for (const [key, token] of Object.entries(value)) {
    const name = tokenPrefix(prefix, key);
    if (token !== null && typeof token === "object" && !Array.isArray(token)) {
      flattenTokens(token, name, output);
    } else {
      output.push(`--${name}: ${token};`);
    }
  }
  return output;
}

function tokenDeclarations() {
  return flattenTokens(tokens, "", []).join("\n  ");
}

const STYLES = `
* { box-sizing: border-box; }
html { color-scheme: dark; }
body {
  margin: 0;
  background: var(--color-bg);
  color: var(--color-text);
  font-family: var(--font-family-sans);
  font-size: 14px;
  line-height: 1.5;
}
a { color: var(--color-accent); }
h1, h2, h3, h4, p { margin: 0; }
button, input { font: inherit; }
.sb-mono { font-family: var(--font-family-mono); }
.gallery-header {
  max-width: 1120px;
  margin: 0 auto;
  padding: var(--space-6) var(--space-4) var(--space-4);
  border-bottom: 1px solid var(--color-line);
}
.gallery-header h1 { font-size: 28px; letter-spacing: -0.02em; }
.gallery-header p { color: var(--color-text-2); margin-top: var(--space-2); }
.gallery-main { max-width: 1120px; margin: 0 auto; padding: var(--space-4) var(--space-4) var(--space-6); }
.gallery-section { padding: var(--space-5) 0; border-bottom: 1px solid var(--color-line); }
.gallery-section__head { display: flex; align-items: baseline; gap: var(--space-3); margin-bottom: var(--space-3); }
.gallery-section__head h2 { font-size: 18px; }
.gallery-section__head p { color: var(--color-text-2); font-size: 12px; }
.gallery-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(280px, 1fr)); gap: var(--space-3); }
.gallery-variant { background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); padding: var(--space-3); min-width: 0; }
.gallery-variant__label { color: var(--color-text-3); font-size: 10px; text-transform: uppercase; letter-spacing: 0.12em; margin-bottom: var(--space-2); }
.gallery-variant__preview { display: flex; flex-direction: column; gap: var(--space-2); min-width: 0; }
.gallery-note { color: var(--color-text-3); font-size: 11px; }

.sb-button {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: var(--space-2);
  min-height: 32px;
  padding: 0 var(--space-3);
  border: 1px solid var(--color-line);
  border-radius: var(--radius-sm);
  background: var(--color-surface-2);
  color: var(--color-text);
  font-weight: var(--font-weight-medium);
  cursor: pointer;
  transition: background var(--motion-duration-fast) var(--motion-ease-standard);
}
.sb-button:hover:not([disabled]) { background: var(--color-surface-3); }
.sb-button--primary { background: var(--color-accent); border-color: var(--color-accent); color: #14100a; }
.sb-button--primary:hover:not([disabled]) { background: #ffc65c; }
.sb-button--danger { background: transparent; border-color: var(--color-red); color: var(--color-red); }
.sb-button--danger:hover:not([disabled]) { background: var(--color-red); color: #1a0d0c; }
.sb-button--ghost { background: transparent; }
.sb-button--secondary { background: var(--color-surface-3); }
.sb-button--sm { min-height: 26px; font-size: 11px; }
.sb-button[disabled], .sb-button[aria-disabled="true"] { opacity: 0.45; cursor: not-allowed; }
.sb-button__icon { font-size: 12px; }
.sb-button__spinner, .sb-loading__spinner {
  width: 12px;
  height: 12px;
  border: 2px solid currentColor;
  border-right-color: transparent;
  border-radius: var(--radius-pill);
  animation: sb-spin 700ms linear infinite;
}
@keyframes sb-spin { to { transform: rotate(360deg); } }

.sb-badge {
  display: inline-flex;
  align-items: center;
  gap: var(--space-1);
  padding: 1px var(--space-2);
  border: 1px solid var(--color-line);
  border-radius: var(--radius-pill);
  background: var(--color-surface-2);
  color: var(--color-text-2);
  font-size: 10px;
  white-space: nowrap;
}
.sb-badge.is-mono { font-family: var(--font-family-mono); }
.sb-badge--accent { color: var(--color-accent); border-color: var(--color-accent); }
.sb-badge--success { color: var(--color-green); border-color: color-mix(in srgb, var(--color-green) 45%, transparent); }
.sb-badge--warn { color: var(--color-accent); border-color: color-mix(in srgb, var(--color-accent) 45%, transparent); }
.sb-badge--danger { color: var(--color-red); border-color: var(--color-red); }
.sb-badge--info { color: var(--color-text); border-color: var(--color-text-3); }
.sb-badge--muted { color: var(--color-text-3); }

.sb-risk-badge { display: inline-flex; padding: 2px var(--space-2); border-radius: var(--radius-pill); border: 1px solid; font-size: 10px; font-weight: var(--font-weight-semibold); }
.sb-risk-badge.risk-r0, .sb-risk-badge.risk-r1 { color: var(--color-green); border-color: color-mix(in srgb, var(--color-green) 50%, transparent); }
.sb-risk-badge.risk-r2 { color: var(--color-accent); border-color: color-mix(in srgb, var(--color-accent) 55%, transparent); }
.sb-risk-badge.risk-r3, .sb-risk-badge.risk-unknown { color: var(--color-red); border-color: var(--color-red); }

.sb-card { background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); padding: var(--space-3); }
.sb-card--danger { border-color: var(--color-red); }
.sb-card__head { margin-bottom: var(--space-2); }
.sb-card__title { font-size: 14px; }
.sb-card__subtitle { color: var(--color-text-2); font-size: 11px; }
.sb-card__body { color: var(--color-text-2); font-size: 12px; }
.sb-card__actions { display: flex; flex-wrap: wrap; gap: var(--space-2); margin-top: var(--space-3); }
.sb-card__foot { color: var(--color-text-3); font-size: 10px; margin-top: var(--space-2); }

.sb-empty { display: grid; justify-items: center; gap: var(--space-1); padding: var(--space-5) var(--space-3); border: 1px dashed var(--color-line); border-radius: var(--radius-md); text-align: center; }
.sb-empty__icon { color: var(--color-text-3); font-size: 24px; }
.sb-empty__title { font-size: 14px; }
.sb-empty__message { color: var(--color-text-2); font-size: 11px; max-width: 42ch; }
.sb-empty__action { margin-top: var(--space-2); }
.sb-loading { display: flex; align-items: center; gap: var(--space-2); padding: var(--space-3); color: var(--color-text-2); font-size: 12px; border: 1px solid var(--color-line); border-radius: var(--radius-md); }
.sb-error { display: grid; gap: var(--space-1); padding: var(--space-3); border: 1px solid var(--color-red); border-radius: var(--radius-md); color: var(--color-text); background: var(--color-surface); }
.sb-error__title { color: var(--color-red); font-size: 13px; }
.sb-error__message { color: var(--color-text-2); font-size: 12px; }
.sb-error__action { margin-top: var(--space-2); }

.sb-approval-card { display: grid; gap: var(--space-2); padding: var(--space-3); background: var(--color-surface); border: 1px solid var(--color-line); border-left: 3px solid var(--color-accent); border-radius: var(--radius-md); }
.sb-approval-card.risk-r3 { border-left-color: var(--color-red); }
.sb-approval-card.state-expired { opacity: 0.8; border-left-color: var(--color-text-3); }
.sb-approval-card__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-approval-card__title { font-size: 14px; }
.sb-approval-card__subtitle { color: var(--color-text-2); font-size: 11px; }
.sb-approval-card__impact { color: var(--color-text); font-size: 12px; }
.sb-approval-card__preview { margin: 0; padding: var(--space-2); background: var(--color-bg); border: 1px solid var(--color-line); border-radius: var(--radius-xs); color: var(--color-text-2); font-family: var(--font-family-mono); font-size: 11px; white-space: pre-wrap; overflow-wrap: anywhere; }
.sb-approval-card__meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
.sb-ttl { font-family: var(--font-family-mono); font-size: 11px; color: var(--color-text-2); }
.sb-ttl.is-urgent { color: var(--color-red); }
.sb-ttl.is-expired { color: var(--color-text-3); }
.sb-approval-card__decision, .sb-approval-card__blocked { color: var(--color-text-2); font-size: 11px; }
.sb-approval-card__blocked { color: var(--color-accent); }
.sb-approval-card__actions { display: flex; flex-wrap: wrap; gap: var(--space-2); }
.sb-field { display: grid; gap: var(--space-1); }
.sb-field__label { color: var(--color-text-2); font-size: 11px; }
.sb-input { min-height: 30px; padding: 0 var(--space-2); background: var(--color-bg); border: 1px solid var(--color-line); border-radius: var(--radius-xs); color: var(--color-text); font-family: var(--font-family-mono); }

.sb-receipt-card { display: grid; gap: var(--space-2); padding: var(--space-3); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); }
.sb-receipt-card__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-receipt-card__title { font-size: 14px; }
.sb-receipt-card__subtitle { color: var(--color-text-2); font-size: 11px; }
.sb-receipt-card__totals { display: flex; flex-wrap: wrap; gap: var(--space-2); }
.sb-undo { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); padding: var(--space-2); background: var(--color-surface-2); border: 1px solid var(--color-line); border-radius: var(--radius-sm); }
.sb-undo.is-expired { opacity: 0.7; }
.sb-receipt-card__undo-count { color: var(--color-text-2); font-size: 11px; }
.sb-receipt-card__note, .sb-receipt-card__warning { color: var(--color-text-2); font-size: 11px; }
.sb-receipt-card__warning { color: var(--color-red); }
.sb-receipt-actions { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--space-2); }
.sb-receipt-action { display: grid; gap: var(--space-1); padding: var(--space-2); border: 1px solid var(--color-line); border-radius: var(--radius-sm); }
.sb-receipt-action.is-irreversible { border-color: color-mix(in srgb, var(--color-red) 50%, var(--color-line)); }
.sb-receipt-action__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-receipt-action__summary { font-size: 12px; }
.sb-receipt-action__meta { display: flex; flex-wrap: wrap; gap: var(--space-2); color: var(--color-text-2); font-size: 10px; }
.sb-receipt-action__actions { display: flex; gap: var(--space-2); }
.sb-receipt-card__warnings { margin: 0; padding-left: var(--space-4); color: var(--color-text-2); font-size: 11px; }

.sb-task-card { display: grid; gap: var(--space-2); padding: var(--space-3); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); }
.sb-task-card__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-task-card__title { font-size: 14px; }
.sb-task-card__subtitle { color: var(--color-text-2); font-size: 11px; }
.sb-task-card__meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); color: var(--color-text-2); font-size: 11px; }
.sb-task-card__time { color: var(--color-text-3); font-size: 10px; }

.sb-inbox-group { display: grid; gap: var(--space-2); }
.sb-inbox-group__head { display: flex; align-items: center; gap: var(--space-2); }
.sb-inbox-group__title { font-size: 13px; }
.sb-inbox-group__list { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--space-2); }
.sb-inbox-group__empty { color: var(--color-text-3); font-size: 11px; padding: var(--space-2); border: 1px dashed var(--color-line); border-radius: var(--radius-sm); }
.sb-notification-card { display: grid; gap: var(--space-1); padding: var(--space-2); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-sm); }
.sb-notification-card.is-unread { border-left: 2px solid var(--color-accent); }
.sb-notification-card__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-notification-card__title { font-size: 12px; }
.sb-notification-card__why { color: var(--color-text-2); font-size: 11px; }
.sb-notification-card__body { color: var(--color-text-2); font-size: 11px; }
.sb-notification-card__meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); color: var(--color-text-3); font-size: 10px; }
.sb-notification-card__link { font-size: 10px; }

.sb-pairing { display: grid; gap: var(--space-2); padding: var(--space-3); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); }
.sb-pairing__head { display: flex; justify-content: space-between; align-items: center; }
.sb-pairing__title { font-size: 14px; }
.sb-pairing__code-wrap { display: flex; justify-content: center; padding: var(--space-2); }
.sb-pairing__code { font-family: var(--font-family-mono); font-size: 28px; letter-spacing: 0.18em; color: var(--color-accent); }
.sb-pairing__meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
.sb-pairing__instructions { color: var(--color-text-2); font-size: 12px; }
.sb-pairing__endpoint { color: var(--color-text-3); font-size: 10px; overflow-wrap: anywhere; }
.sb-pairing__qr-note { color: var(--color-text-3); font-size: 10px; }
.sb-pairing__actions { display: flex; flex-wrap: wrap; gap: var(--space-2); }

.sb-device-row { display: grid; gap: var(--space-2); padding: var(--space-3); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-md); }
.sb-device-row__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-device-row__title { font-size: 13px; }
.sb-device-row__subtitle { color: var(--color-text-2); font-size: 11px; }
.sb-device-row__capabilities { display: flex; flex-wrap: wrap; gap: var(--space-1); }
.sb-device-row__actions { display: flex; gap: var(--space-2); }

.sb-screen { display: grid; gap: var(--space-3); }
.sb-screen__head { display: flex; justify-content: space-between; align-items: flex-end; gap: var(--space-3); border-bottom: 1px solid var(--color-line); padding-bottom: var(--space-2); }
.sb-screen__title { font-size: 22px; letter-spacing: -0.02em; }
.sb-screen__subtitle { color: var(--color-text-2); font-size: 12px; }
.sb-screen__count { color: var(--color-text-2); font-size: 11px; font-family: var(--font-family-mono); }
.sb-screen__body { display: grid; gap: var(--space-4); }
.sb-timeline-section { display: grid; gap: var(--space-2); }
.sb-timeline-section__head { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
.sb-timeline-section__title { font-size: 15px; }
.sb-timeline { list-style: none; margin: 0; padding: 0 0 0 var(--space-3); display: grid; gap: var(--space-2); border-left: 1px solid var(--color-line); }
.sb-timeline-step { display: grid; gap: var(--space-1); padding: var(--space-2); background: var(--color-surface); border: 1px solid var(--color-line); border-radius: var(--radius-sm); }
.sb-timeline-step__head { display: flex; justify-content: space-between; gap: var(--space-2); }
.sb-timeline-step__heading { display: flex; align-items: center; gap: var(--space-2); min-width: 0; }
.sb-timeline-step__kind { color: var(--color-text-3); font-size: 9px; text-transform: uppercase; letter-spacing: 0.1em; }
.sb-timeline-step__title { font-size: 12px; }
.sb-timeline-step__meta { display: flex; align-items: center; gap: var(--space-2); color: var(--color-text-2); font-size: 10px; }
.sb-timeline-step__why { color: var(--color-text-2); font-size: 11px; }
.sb-timeline-step__text { margin: 0; padding: var(--space-2); background: var(--color-bg); border: 1px solid var(--color-line); border-radius: var(--radius-xs); font-family: var(--font-family-mono); font-size: 10px; white-space: pre-wrap; overflow-wrap: anywhere; }
.sb-timeline-step__details { font-size: 10px; color: var(--color-text-2); }
.sb-timeline-step__details pre { margin: var(--space-1) 0 0; padding: var(--space-2); background: var(--color-bg); border: 1px solid var(--color-line); border-radius: var(--radius-xs); white-space: pre-wrap; overflow-wrap: anywhere; }
.sb-approvals-list { display: grid; gap: var(--space-2); }
.sb-device-section { display: grid; gap: var(--space-2); }
.sb-device-section__head { display: flex; align-items: center; gap: var(--space-2); }
.sb-device-section__title { font-size: 15px; }
.sb-device-list { display: grid; gap: var(--space-2); }

@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after { animation-duration: 1ms !important; transition-duration: 1ms !important; }
}
`;

function sampleData() {
  const task = {
    id: "task_01HZX",
    title: "Ship the M1-P foundation",
    state: "waiting_approval",
    risk: "R2",
    device: "laptop",
    cost_micros: 2_450_000,
    duration_ms: 184_000,
    updated_at: EARLIER,
    report: { cost_micros: 2_450_000, duration_ms: 184_000 },
  };

  const approval = {
    id: "apr_01HQ1",
    task_id: task.id,
    risk: "R2",
    state: "pending",
    action: {
      tool: "git.push",
      summary: "Push feat/ui-core-kit",
      impact: "Writes one branch to the remote repository.",
      preview: "git push origin feat/ui-core-kit",
      reversible: false,
    },
    requested_at: EARLIER,
    expires_at: LATER,
  };

  const receipt = {
    id: "rec_01HR2",
    task_id: task.id,
    state: "available",
    created_at: EARLIER,
    undo_expires_at: LATER,
    actions: [
      {
        tool: "file.write",
        summary: "Write packages/ui-core/src/events.mjs",
        reversible: true,
        affected: "packages/ui-core/src/events.mjs",
        cost_micros: 120_000,
        duration_ms: 250,
      },
      {
        tool: "file.write",
        summary: "Write packages/ui-kit/src/components.mjs",
        reversible: true,
        affected: "packages/ui-kit/src/components.mjs",
        cost_micros: 320_000,
        duration_ms: 400,
      },
      {
        tool: "git.push",
        summary: "Push feat/ui-core-kit",
        reversible: false,
        affected: "origin/feat/ui-core-kit",
        cost_micros: 80_000,
        duration_ms: 900,
      },
    ],
  };

  const notifications = [
    {
      id: "ntf_1",
      category: "needs_decision",
      priority: "high",
      title: "Choose the audit export format",
      why: "Two formats are allowed and the task cannot continue without a choice.",
      body: "Markdown is human-readable; JSON is machine-readable.",
      created_at: EARLIER,
      state: "delivered",
      payload: { task_id: task.id, approval_id: approval.id, risk: "R2" },
    },
    {
      id: "ntf_2",
      category: "pending_approval",
      priority: "urgent",
      title: "R2 push awaiting approval",
      why: "External side effects require a decision.",
      created_at: "2026-12-03T11:58:00Z",
      payload: { task_id: task.id, approval_id: approval.id },
    },
    {
      id: "ntf_3",
      category: "completed",
      title: "UI foundation tests passed",
      why: "The task reached a terminal state.",
      created_at: "2026-12-03T11:50:00Z",
      state: "read",
      read_at: NOW,
    },
    {
      id: "ntf_4",
      category: "anomaly",
      title: "Watchdog saw a stalled run",
      why: "No heartbeat arrived for 45 seconds.",
      created_at: "2026-12-03T11:40:00Z",
    },
  ];

  const inbox = buildInboxViewModel(notifications, { now: NOW });
  const approvalView = buildApprovalView(approval, { now: NOW, role: "owner" });
  const approvalR3 = buildApprovalView(
    {
      ...approval,
      id: "apr_01HQ2",
      risk: "R3",
      action: {
        tool: "secret.read",
        summary: "Read production credentials",
        impact: "Credential access is destructive and requires the second code.",
        preview: "vault read prod/*",
        reversible: false,
      },
    },
    { now: NOW, role: "member" },
  );
  const approvalExpired = buildApprovalView(
    { ...approval, id: "apr_01HQ3", expires_at: EARLIER },
    { now: NOW, role: "owner" },
  );
  const receiptView = buildReceiptView(receipt, { now: NOW });
  const irreversibleReceipt = buildReceiptView(
    {
      id: "rec_01HR3",
      task_id: task.id,
      state: "available",
      created_at: EARLIER,
      undo_expires_at: LATER,
      actions: [
        {
          tool: "git.push",
          summary: "Force-push a protected branch",
          reversible: false,
          affected: "origin/main",
          cost_micros: 50_000,
          duration_ms: 900,
        },
      ],
    },
    { now: NOW },
  );
  const pairing = buildPairingView(
    {
      sid: "pair_01HS",
      code: "123456",
      endpoint: "https://sbot.example/",
      connection_mode: "named",
      protocol_version: 1,
      expires_at: LATER,
    },
    { now: NOW },
  );
  const pairingClaimed = buildPairingView(
    { sid: "pair_01HT", code: "654321", endpoint: "https://sbot.example/", claimed: true, expires_at: LATER },
    { now: NOW },
  );
  const pairingExpired = buildPairingView(
    { sid: "pair_01HU", code: "000000", endpoint: "https://sbot.example/", expires_at: EARLIER },
    { now: NOW },
  );
  const devices = [
    buildDeviceView(
      {
        id: "dev_laptop",
        name: "Studio laptop",
        platform: "linux",
        status: "online",
        capabilities: ["pty", "file", "git", "browser"],
        last_seen_at: "2026-12-03T11:59:30Z",
      },
      { now: NOW },
    ),
    buildDeviceView(
      { id: "dev_phone", name: "Pixel", platform: "android", status: "offline", capabilities: ["push"], last_seen_at: EARLIER },
      { now: NOW },
    ),
  ];

  const events = [
    { seq: 1, ts: "2026-12-03T11:57:00Z", kind: "run_started", aggregate_id: "run_1", payload: { id: "run_1", task_id: task.id, state: "running", model: "gpt-test", started_at: "2026-12-03T11:57:00Z" } },
    { seq: 2, ts: "2026-12-03T11:57:10Z", kind: "run_delta", aggregate_id: "run_1", payload: { task_id: task.id, run_id: "run_1", kind: "delta", text: "Inspecting the plan… " } },
    { seq: 3, ts: "2026-12-03T11:57:20Z", kind: "run_delta", aggregate_id: "run_1", payload: { task_id: task.id, run_id: "run_1", kind: "delta", text: "building the packages." } },
    { seq: 4, ts: "2026-12-03T11:57:30Z", kind: "tool_call_started", aggregate_id: "call_1", payload: { task_id: task.id, run_id: "run_1", call_id: "call_1", tool: "shell", arguments: { cmd: "node --test" } } },
    { seq: 5, ts: "2026-12-03T11:57:32Z", kind: "tool_call_finished", aggregate_id: "call_1", payload: { task_id: task.id, run_id: "run_1", call_id: "call_1", tool: "shell", ok: true, duration_ms: 1500, cost_micros: 2000, summary: "48 tests passed" } },
    { seq: 6, ts: "2026-12-03T11:57:40Z", kind: "approval_requested", aggregate_id: approval.id, payload: { task_id: task.id, approval } },
    { seq: 7, ts: "2026-12-03T11:58:00Z", kind: "approval_decided", aggregate_id: approval.id, payload: { task_id: task.id, approval_id: approval.id, decision: { kind: "approve" }, decided_by: "owner", decided_at: "2026-12-03T11:58:00Z" } },
    { seq: 8, ts: "2026-12-03T11:58:10Z", kind: "run_delta", aggregate_id: "run_1", payload: { task_id: task.id, run_id: "run_1", kind: "budget_exhausted", text: "tool-call budget exhausted (10/10)" } },
    { seq: 9, ts: "2026-12-03T11:58:20Z", kind: "task_state_changed", aggregate_id: task.id, payload: { task_id: task.id, from: "running", to: "waiting_approval" } },
  ];
  const timeline = buildTaskTimeline(events, { task });

  return {
    task,
    approvalView,
    approvalR3,
    approvalExpired,
    receipt,
    receiptView,
    irreversibleReceipt,
    inbox,
    pairing,
    pairingClaimed,
    pairingExpired,
    devices,
    timeline,
    timelineEmpty: buildTaskTimeline([], { task: null }),
  };
}

function section(id, title, description, variants) {
  return html`<section class="gallery-section" data-gallery-section="${id}" aria-label="${title}"><header class="gallery-section__head"><h2>${title}</h2><p>${description}</p></header><div class="gallery-grid">${variants.map(
    (variant) => html`<div class="gallery-variant" data-variant="${variant.name}"><div class="gallery-variant__label">${variant.name}</div><div class="gallery-variant__preview">${raw(variant.content)}</div></div>`,
  )}</div></section>`;
}

/**
 * Render the complete gallery document.
 *
 * @returns {string}
 */
export function renderGallery() {
  const data = sampleData();
  const emptyInbox = buildInboxViewModel([], { now: NOW });
  const emptyGroup = { ...data.inbox.groups.completed, items: [], count: 0, unread: 0, empty: true };

  const sections = [
    section(
      "button",
      "Button",
      "Primary, secondary, danger, disabled and busy states.",
      [
        { name: "primary", content: Button({ label: "Approve", variant: "primary", testId: "gallery-button-primary" }) },
        { name: "secondary", content: Button({ label: "Cancel", variant: "secondary", testId: "gallery-button-secondary" }) },
        { name: "danger", content: Button({ label: "Reject", variant: "danger", testId: "gallery-button-danger" }) },
        { name: "disabled", content: Button({ label: "Disabled", disabled: true, testId: "gallery-button-disabled" }) },
        { name: "busy", content: Button({ label: "Working", busy: true, testId: "gallery-button-busy" }) },
      ],
    ),
    section(
      "badge",
      "Badge",
      "Semantic tones and empty fallback.",
      [
        { name: "neutral", content: Badge({ label: "neutral", testId: "gallery-badge-neutral" }) },
        { name: "success", content: Badge({ label: "done", tone: "success", testId: "gallery-badge-success" }) },
        { name: "warn", content: Badge({ label: "waiting", tone: "warn", testId: "gallery-badge-warn" }) },
        { name: "danger", content: Badge({ label: "failed", tone: "danger", testId: "gallery-badge-danger" }) },
        { name: "empty", content: Badge({ label: "", testId: "gallery-badge-empty" }) },
      ],
    ),
    section(
      "risk-badge",
      "RiskBadge",
      "R0-R3 are colour-coded and always labelled in text; unknown risk is treated as high.",
      [
        { name: "R0", content: RiskBadge({ risk: "R0", testId: "gallery-risk-r0" }) },
        { name: "R1", content: RiskBadge({ risk: "R1", testId: "gallery-risk-r1" }) },
        { name: "R2", content: RiskBadge({ risk: "R2", testId: "gallery-risk-r2" }) },
        { name: "R3", content: RiskBadge({ risk: "R3", testId: "gallery-risk-r3" }) },
        { name: "unknown", content: RiskBadge({ risk: undefined, testId: "gallery-risk-unknown" }) },
      ],
    ),
    section(
      "card",
      "Card",
      "Default, empty, loading and error containers.",
      [
        { name: "default", content: Card({ title: "Task summary", subtitle: "task_01HZX", body: html`<p>One task, two tool calls and one approval.</p>`, footer: "Updated just now" }) },
        { name: "empty", content: Card({ title: "Empty card", empty: true, emptyAction: Button({ label: "Add item", variant: "primary", testId: "gallery-card-empty-action" }) }) },
        { name: "loading", content: Card({ title: "Loading card", loading: true }) },
        { name: "error", content: Card({ title: "Error card", error: "The daemon returned an error." }) },
      ],
    ),
    section("empty-state", "EmptyState", "Empty content with an optional action.", [
      { name: "default", content: EmptyState({ title: "Nothing yet", message: "New items will appear here." }) },
      { name: "action", content: EmptyState({ title: "Inbox is clear", message: "Create a task to get started.", action: Button({ label: "New task", variant: "primary", testId: "gallery-empty-action" }) }) },
    ]),
    section("loading-state", "LoadingState", "Polite status with aria-busy.", [
      { name: "default", content: LoadingState({ label: "Loading inbox…" }) },
    ]),
    section("error-state", "ErrorState", "Assertive alert with an optional retry action.", [
      { name: "default", content: ErrorState({ title: "Inbox unavailable", message: "The daemon is unreachable." }) },
      { name: "action", content: ErrorState({ title: "Inbox unavailable", message: "Retry when the connection returns.", action: Button({ label: "Retry", variant: "primary", testId: "gallery-error-retry" }) }) },
    ]),
    section(
      "approval-card",
      "ApprovalCard",
      "Risk, impact, preview, TTL and role-gated actions.",
      [
        { name: "R2 owner", content: ApprovalCard(data.approvalView) },
        { name: "R3 member disabled", content: ApprovalCard(data.approvalR3) },
        { name: "expired", content: ApprovalCard(data.approvalExpired) },
        { name: "empty", content: ApprovalCard(null, { empty: true }) },
        { name: "loading", content: ApprovalCard(null, { loading: true }) },
        { name: "error", content: ApprovalCard(null, { error: "Approval not found." }) },
      ],
    ),
    section(
      "receipt-card",
      "ReceiptCard",
      "Actions, undo window and irreversible warnings.",
      [
        { name: "default", content: ReceiptCard(data.receiptView) },
        { name: "irreversible", content: ReceiptCard(data.irreversibleReceipt) },
        { name: "expired", content: ReceiptCard({ ...data.receipt, undo_expires_at: EARLIER }, { now: NOW }) },
        { name: "empty", content: ReceiptCard(null, { empty: true }) },
        { name: "loading", content: ReceiptCard(null, { loading: true }) },
        { name: "error", content: ReceiptCard(null, { error: "Receipt not found." }) },
      ],
    ),
    section(
      "task-card",
      "TaskCard",
      "Task identity, state, device, risk, cost and duration.",
      [
        { name: "default", content: TaskCard({ task: data.task, now: NOW }) },
        { name: "failed", content: TaskCard({ task: { ...data.task, id: "task_failed", state: "failed", title: "Failed build" }, now: NOW }) },
        { name: "empty", content: TaskCard({ empty: true }) },
        { name: "loading", content: TaskCard({ loading: true }) },
        { name: "error", content: TaskCard({ error: "Task not found." }) },
      ],
    ),
    section(
      "inbox-group",
      "InboxGroup",
      "Group heading, count, empty state and notification rows.",
      [
        { name: "default", content: InboxGroup({ ...data.inbox.groups.needsDecision, testId: "gallery-inbox-group-default" }) },
        { name: "empty", content: InboxGroup({ ...emptyGroup, testId: "gallery-inbox-group-empty" }) },
        { name: "loading", content: InboxGroup({ loading: true, label: "Needs decision" }) },
        { name: "error", content: InboxGroup({ error: "Group unavailable." }) },
      ],
    ),
    section(
      "notification-card",
      "NotificationCard",
      "Why-you rationale, priority and links.",
      [
        { name: "default", content: NotificationCard(data.inbox.groups.needsDecision.items[0]) },
        { name: "unread", content: NotificationCard(data.inbox.groups.pendingApproval.items[0]) },
        { name: "empty", content: NotificationCard(null, { empty: true }) },
        { name: "loading", content: NotificationCard(null, { loading: true }) },
        { name: "error", content: NotificationCard(null, { error: "Notification not found." }) },
      ],
    ),
    section(
      "pairing-code",
      "PairingCode",
      "Six-digit code, TTL and pending/claimed/expired states.",
      [
        { name: "pending", content: PairingCode(data.pairing) },
        { name: "claimed", content: PairingCode(data.pairingClaimed) },
        { name: "expired", content: PairingCode(data.pairingExpired) },
        { name: "empty", content: PairingCode(null, { empty: true }) },
        { name: "loading", content: PairingCode(null, { loading: true }) },
        { name: "error", content: PairingCode(null, { error: "Pairing service unavailable." }) },
      ],
    ),
    section(
      "device-row",
      "DeviceRow",
      "Online/offline state, capabilities and revoke action.",
      [
        { name: "online", content: DeviceRow(data.devices[0]) },
        { name: "offline", content: DeviceRow(data.devices[1]) },
        { name: "empty", content: DeviceRow(null, { empty: true }) },
        { name: "loading", content: DeviceRow(null, { loading: true }) },
        { name: "error", content: DeviceRow(null, { error: "Device not found." }) },
      ],
    ),
    section(
      "timeline-step",
      "TimelineStep",
      "Model, tool, approval, budget and state rows.",
      [
        { name: "default", content: html`<ol class="sb-timeline" role="list" aria-label="Timeline example">${data.timeline.steps.map((step) => raw(TimelineStep(step)))}</ol>` },
        { name: "empty", content: html`<ol class="sb-timeline" role="list" aria-label="Empty timeline example">${raw(TimelineStep(null))}</ol>` },
      ],
    ),
    section(
      "screen-inbox",
      "ScreenInbox",
      "Composed inbox screen with groups and counts.",
      [
        { name: "default", content: ScreenInbox({ inbox: data.inbox }) },
        { name: "empty", content: ScreenInbox({ inbox: emptyInbox }) },
        { name: "loading", content: ScreenInbox({ loading: true }) },
        { name: "error", content: ScreenInbox({ error: "Inbox unavailable." }) },
      ],
    ),
    section(
      "screen-task",
      "ScreenTask",
      "Task header, task card and merged timeline.",
      [
        { name: "default", content: ScreenTask({ task: data.task, timeline: data.timeline }) },
        { name: "empty", content: ScreenTask({ empty: true }) },
        { name: "loading", content: ScreenTask({ loading: true }) },
        { name: "error", content: ScreenTask({ error: "Task unavailable." }) },
      ],
    ),
    section(
      "screen-approvals",
      "ScreenApprovals",
      "Pending approval list with role-aware cards.",
      [
        { name: "default", content: ScreenApprovals({ approvals: [data.approvalView, data.approvalR3], role: "owner" }) },
        { name: "empty", content: ScreenApprovals({ approvals: [] }) },
        { name: "loading", content: ScreenApprovals({ loading: true }) },
        { name: "error", content: ScreenApprovals({ error: "Approvals unavailable." }) },
      ],
    ),
    section(
      "screen-pairing",
      "ScreenPairing",
      "Pairing code plus execution devices.",
      [
        { name: "default", content: ScreenPairing({ pairing: data.pairing, devices: data.devices }) },
        { name: "empty", content: ScreenPairing({ empty: true }) },
        { name: "loading", content: ScreenPairing({ loading: true }) },
        { name: "error", content: ScreenPairing({ error: "Pairing unavailable." }) },
      ],
    ),
  ];

  return renderHtml(
    html`<!doctype html><html lang="en"><head><meta charset="utf-8" /><meta name="viewport" content="width=device-width, initial-scale=1" /><title>SBOT UI Kit Gallery</title><style>:root {
  ${raw(tokenDeclarations())}
  --color-danger: var(--color-red);
  --color-ok: var(--color-green);
  --color-warn: var(--color-accent);
  --color-border: var(--color-line);
  --color-focus: var(--color-accent);
}
${raw(STYLES)}</style></head><body><header class="gallery-header"><h1>SBOT UI Kit Gallery</h1><p>Framework-free P0 components rendered from the same view models used by the Web, GPUI and NSH shells. Tokens come from <span class="sb-mono">packages/ui-tokens/tokens.json</span>.</p></header><main class="gallery-main">${sections}</main></body></html>`,
  );
}
