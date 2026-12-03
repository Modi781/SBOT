/**
 * Framework-free P0 components.
 *
 * Every export returns a primitive HTML string, uses semantic class names and
 * emits `data-testid` plus accessible roles/labels. Data is escaped; nested
 * components are composed with `raw()`.
 *
 * @module @sbot/ui-kit
 */

import {
  buildApprovalView,
  buildDeviceView,
  buildInboxViewModel,
  buildPairingView,
  buildReceiptView,
  buildTaskTimeline,
  formatCost,
  formatCount,
  formatDuration,
  formatRelativeTime,
  formatState,
  riskMeta,
  stateTone,
} from "../../ui-core/src/index.mjs";
import { attrs, classNames, html, raw, renderHtml } from "./html.mjs";

const render = (template) => renderHtml(template);

function isObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function text(value, fallback = "") {
  if (value === null || value === undefined) return fallback;
  const string = String(value);
  return string === "" ? fallback : string;
}

function errorMessage(error, fallback = "Something went wrong. Try again.") {
  if (typeof error === "string" && error !== "") return error;
  if (isObject(error) && typeof error.message === "string" && error.message !== "") return error.message;
  return fallback;
}

function safeId(value) {
  return String(value ?? "item")
    .trim()
    .replace(/[^A-Za-z0-9_-]+/g, "-")
    .replace(/^-+|-+$/g, "") || "item";
}

function safeHref(value) {
  const href = text(value);
  if (!href) return "";
  if (
    href.startsWith("#") ||
    href.startsWith("/") ||
    href.startsWith("./") ||
    href.startsWith("../") ||
    /^https?:\/\//i.test(href)
  ) {
    return href;
  }
  return "";
}

function jsonPreview(value, limit = 2000) {
  if (value === null || value === undefined) return "";
  let output;
  if (typeof value === "string") output = value;
  else {
    try {
      output = JSON.stringify(value, null, 2);
    } catch {
      output = String(value);
    }
  }
  return output.length > limit ? `${output.slice(0, limit - 1)}…` : output;
}

function variantName(value, allowed = ["primary", "secondary", "danger", "ghost"]) {
  return allowed.includes(value) ? value : "secondary";
}

/**
 * Shared loading/error/empty gate for components with content states.
 *
 * @param {Object} options
 * @param {{testId: string, emptyTitle?: string, emptyMessage?: string, errorTitle?: string, loadingLabel?: string}} config
 * @returns {string | null}
 */
function stateGate(options, config) {
  if (options.loading) {
    return LoadingState({
      label: options.loadingLabel || config.loadingLabel || "Loading…",
      testId: config.testId,
      ariaLabel: config.ariaLabel,
    });
  }
  if (options.error !== undefined && options.error !== null && options.error !== false) {
    return ErrorState({
      title: config.errorTitle || "Unable to load",
      message: errorMessage(options.error),
      action: options.errorAction,
      testId: config.testId,
    });
  }
  if (options.empty) {
    return EmptyState({
      title: config.emptyTitle || "Nothing here yet",
      message: config.emptyMessage || "No data was provided.",
      action: options.emptyAction,
      testId: config.testId,
    });
  }
  return null;
}

/* ------------------------------------------------------------------ primitives */

/**
 * @param {{
 *   label?: string, variant?: "primary"|"secondary"|"danger"|"ghost",
 *   disabled?: boolean, busy?: boolean, type?: string, ariaLabel?: string,
 *   testId?: string, size?: "sm"|"md", href?: string, title?: string,
 *   action?: string, icon?: string
 * }} [options]
 * @returns {string}
 */
export function Button(options = {}) {
  const {
    label = "Button",
    variant = "secondary",
    disabled = false,
    busy = false,
    type = "button",
    ariaLabel,
    testId = "sb-button",
    size,
    href,
    title,
    action,
    icon,
  } = options;
  const variantClass = variantName(variant);
  const isDisabled = disabled || busy;
  const classes = classNames("sb-button", `sb-button--${variantClass}`, size && `sb-button--${size}`, {
    "is-disabled": isDisabled,
    "is-busy": busy,
  });
  const common = attrs({
    class: classes,
    "data-testid": testId,
    "data-action": action,
    "aria-label": ariaLabel,
    "aria-busy": busy ? "true" : null,
    "aria-disabled": isDisabled ? "true" : null,
    title,
  });
  const content = html`${icon ? html`<span class="sb-button__icon" aria-hidden="true">${icon}</span>` : ""}<span class="sb-button__label">${label}</span>${busy ? html`<span class="sb-button__spinner" aria-hidden="true"></span>` : ""}`;
  const link = safeHref(href);
  if (link && !isDisabled) {
    return render(html`<a href="${link}" role="button"${common}>${raw(content)}</a>`);
  }
  return render(
    html`<button type="${text(type, "button")}"${common}${isDisabled ? raw(" disabled") : ""}>${raw(content)}</button>`,
  );
}

/**
 * @param {{label?: unknown, tone?: string, mono?: boolean, testId?: string, ariaLabel?: string, title?: string}} [options]
 * @returns {string}
 */
export function Badge(options = {}) {
  const { label, tone = "neutral", mono = false, testId = "sb-badge", ariaLabel, title } = options;
  const value = text(label, "—");
  return render(
    html`<span${attrs({
      class: classNames("sb-badge", `sb-badge--${tone}`, { "is-mono": mono }),
      "data-testid": testId,
      "data-tone": tone,
      "aria-label": ariaLabel || value,
      title,
    })}>${value}</span>`,
  );
}

/**
 * @param {{risk?: unknown, testId?: string, showDescription?: boolean}} [options]
 * @returns {string}
 */
export function RiskBadge(options = {}) {
  const { risk, testId = "sb-risk-badge", showDescription = true } = options;
  const value = isObject(risk) ? risk.level : risk;
  const meta = riskMeta(value);
  const levelClass = meta.unknown ? "risk-unknown" : `risk-${safeId(meta.level.toLowerCase())}`;
  return render(
    html`<span${attrs({
      class: classNames("sb-risk-badge", levelClass, `tone-${meta.tone}`),
      "data-testid": testId,
      "data-risk": meta.level,
      role: "img",
      "aria-label": `Risk ${meta.label}`,
      title: meta.label,
    })}>${showDescription ? meta.label : meta.short}</span>`,
  );
}

/**
 * @param {{
 *   title?: string, subtitle?: string, body?: unknown, footer?: unknown,
 *   actions?: unknown, tone?: "default"|"danger", testId?: string,
 *   ariaLabel?: string, loading?: boolean, error?: unknown, empty?: boolean
 * }} [options]
 * @returns {string}
 */
export function Card(options = {}) {
  const testId = options.testId || "sb-card";
  const gate = stateGate(options, {
    testId,
    emptyTitle: "Nothing here yet",
    emptyMessage: "No card content was provided.",
    errorTitle: "Card unavailable",
    ariaLabel: options.title || "Card",
  });
  if (gate) return gate;
  const { title = "Details", subtitle, body, footer, actions, tone = "default", ariaLabel } = options;
  return render(
    html`<section${attrs({
      class: classNames("sb-card", `sb-card--${tone}`),
      "data-testid": testId,
      role: "group",
      "aria-label": ariaLabel || title,
    })}><header class="sb-card__head"><h2 class="sb-card__title">${title}</h2>${subtitle ? html`<p class="sb-card__subtitle">${subtitle}</p>` : ""}</header>${body ? html`<div class="sb-card__body">${raw(body)}</div>` : ""}${actions ? html`<div class="sb-card__actions">${raw(actions)}</div>` : ""}${footer ? html`<footer class="sb-card__foot">${raw(footer)}</footer>` : ""}</section>`,
  );
}

/**
 * @param {{title?: string, message?: string, action?: unknown, testId?: string, icon?: string}} [options]
 * @returns {string}
 */
export function EmptyState(options = {}) {
  const {
    title = "Nothing here yet",
    message = "No items to show.",
    action,
    testId = "sb-empty-state",
    icon = "○",
  } = options;
  return render(
    html`<section${attrs({
      class: "sb-empty",
      "data-testid": testId,
      role: "status",
      "aria-live": "polite",
      "aria-label": title,
    })}><span class="sb-empty__icon" aria-hidden="true">${icon}</span><h3 class="sb-empty__title">${title}</h3><p class="sb-empty__message">${message}</p>${action ? html`<div class="sb-empty__action">${raw(action)}</div>` : ""}</section>`,
  );
}

/**
 * @param {{label?: string, testId?: string, ariaLabel?: string}} [options]
 * @returns {string}
 */
export function LoadingState(options = {}) {
  const { label = "Loading…", testId = "sb-loading-state", ariaLabel } = options;
  return render(
    html`<div${attrs({
      class: "sb-loading",
      "data-testid": testId,
      role: "status",
      "aria-live": "polite",
      "aria-busy": "true",
      "aria-label": ariaLabel || label,
    })}><span class="sb-loading__spinner" aria-hidden="true"></span><span class="sb-loading__label">${label}</span></div>`,
  );
}

/**
 * @param {{title?: string, message?: string, action?: unknown, testId?: string}} [options]
 * @returns {string}
 */
export function ErrorState(options = {}) {
  const {
    title = "Something went wrong",
    message = "The request failed. Try again.",
    action,
    testId = "sb-error-state",
  } = options;
  return render(
    html`<div${attrs({
      class: "sb-error",
      "data-testid": testId,
      role: "alert",
      "aria-live": "assertive",
      "aria-label": title,
    })}><strong class="sb-error__title">${title}</strong><p class="sb-error__message">${message}</p>${action ? html`<div class="sb-error__action">${raw(action)}</div>` : ""}</div>`,
  );
}

/* -------------------------------------------------------------------- domain */

function isApprovalView(value) {
  return isObject(value) && isObject(value.risk) && isObject(value.actions);
}

function approvalView(value, options) {
  return isApprovalView(value) ? value : buildApprovalView(value, { now: options.now, role: options.role });
}

/**
 * @param {Object | null} approval Approval wire object or `buildApprovalView` result.
 * @param {{now?: unknown, role?: string, loading?: boolean, error?: unknown, empty?: boolean, testId?: string}} [options]
 * @returns {string}
 */
export function ApprovalCard(approval, options = {}) {
  const testId = options.testId || "sb-approval-card";
  const view = approvalView(approval, options);
  const gate = stateGate(
    { ...options, empty: options.empty || view.empty },
    {
      testId,
      emptyTitle: "No approval selected",
      emptyMessage: "Open an approval from the inbox to review its risk and decide.",
      errorTitle: "Approval unavailable",
      loadingLabel: "Loading approval…",
      ariaLabel: "Approval",
    },
  );
  if (gate) return gate;

  const secondCodeId = `second-code-${safeId(view.id)}`;
  const ttlClasses = classNames("sb-ttl", {
    "is-urgent": view.ttl.urgent,
    "is-expired": view.ttl.expired,
  });
  const actions = view.actionList
    .map((action) =>
      Button({
        label: action.label,
        variant: action.variant,
        disabled: !action.allowed,
        ariaLabel: action.ariaLabel,
        title: action.reason || undefined,
        action: action.key,
        testId: `sb-approval-action-${action.key}`,
      }),
    )
    .join("");
  const decisionText = view.effectiveState !== "pending"
    ? `Decision: ${view.stateLabel}${view.decidedBy ? ` · ${view.decidedBy}` : ""}`
    : "";
  return render(
    html`<article${attrs({
      class: classNames("sb-approval-card", `risk-${safeId(view.risk.level.toLowerCase())}`, `state-${safeId(view.effectiveState)}`),
      "data-testid": testId,
      "data-approval-id": view.id,
      "data-state": view.effectiveState,
      "aria-label": `Approval: ${view.title}`,
    })}><header class="sb-approval-card__head"><div class="sb-approval-card__heading"><h3 class="sb-approval-card__title">${view.title}</h3><p class="sb-approval-card__subtitle"><span class="sb-mono">${view.tool}</span>${view.taskId ? html` · task <span class="sb-mono">${view.taskId}</span>` : ""}</p></div>${raw(RiskBadge({ risk: view.risk, testId: "sb-approval-risk" }))}</header>${view.impact ? html`<p class="sb-approval-card__impact">${view.impact}</p>` : ""}${view.preview ? html`<pre class="sb-approval-card__preview">${view.preview}</pre>` : ""}<div class="sb-approval-card__meta">${raw(Badge({ label: view.stateLabel, tone: view.stateTone, testId: "sb-approval-state" }))}<span${attrs({
      class: ttlClasses,
      role: "timer",
      "aria-live": "off",
      "aria-label": `Time left: ${view.ttl.text}`,
      "data-testid": "sb-approval-ttl",
      "data-expires": view.expiresAt || "",
    })}>TTL ${view.ttl.text}</span>${view.policyRuleId ? raw(Badge({ label: `policy ${view.policyRuleId}`, tone: "neutral", mono: true })) : ""}${raw(Badge({ label: view.reversible ? "reversible" : "not reversible", tone: view.reversible ? "success" : "muted", testId: "sb-approval-reversible" }))}</div>${decisionText ? html`<p class="sb-approval-card__decision" role="status">${decisionText}</p>` : ""}${!view.canAct && view.blockedReason ? html`<p class="sb-approval-card__blocked" role="note">${view.blockedReason}</p>` : ""}${view.canAct && view.actions.approve.requiresSecondCode ? html`<div class="sb-field"><label class="sb-field__label" for="${secondCodeId}">Six-digit second code (R3)</label><input${attrs({
      id: secondCodeId,
      class: "sb-input",
      type: "text",
      inputmode: "numeric",
      pattern: "[0-9]{6}",
      maxlength: "6",
      autocomplete: "one-time-code",
      spellcheck: "false",
      "aria-label": "Six-digit second code for R3 approval",
      "data-testid": "sb-approval-second-code",
      placeholder: "000000",
    })} /></div>` : ""}<div class="sb-approval-card__actions">${raw(actions)}</div></article>`,
  );
}

function isReceiptView(value) {
  return isObject(value) && isObject(value.undo) && Array.isArray(value.actions) && isObject(value.totals);
}

function receiptView(value, options) {
  return isReceiptView(value) ? value : buildReceiptView(value, { now: options.now });
}

/**
 * @param {Object | null} receipt Receipt wire object or `buildReceiptView` result.
 * @param {{now?: unknown, loading?: boolean, error?: unknown, empty?: boolean, testId?: string}} [options]
 * @returns {string}
 */
export function ReceiptCard(receipt, options = {}) {
  const testId = options.testId || "sb-receipt-card";
  const view = receiptView(receipt, options);
  const gate = stateGate(
    { ...options, empty: options.empty || view.empty },
    {
      testId,
      emptyTitle: "No receipt yet",
      emptyMessage: "A receipt appears when a task finishes and records reversible actions.",
      errorTitle: "Receipt unavailable",
      loadingLabel: "Loading receipt…",
      ariaLabel: "Receipt",
    },
  );
  if (gate) return gate;

  const actionRows = view.actions.length
    ? view.actions
        .map(
          (action) =>
            html`<li${attrs({
              class: classNames("sb-receipt-action", { "is-irreversible": !action.reversible }),
              "data-testid": "sb-receipt-action",
              "data-reversible": action.reversible ? "true" : "false",
            })}><div class="sb-receipt-action__head"><span class="sb-receipt-action__summary">${action.summary}</span>${raw(Badge({
              label: action.reversible ? "reversible" : "irreversible",
              tone: action.reversible ? "success" : "danger",
              testId: "sb-receipt-action-kind",
            }))}</div><div class="sb-receipt-action__meta"><span class="sb-mono">${action.tool}</span><span>${action.costText}</span><span>${action.durationText}</span>${action.affected ? html`<span class="sb-mono">${action.affected}</span>` : ""}</div>${action.undoable ? html`<div class="sb-receipt-action__actions">${raw(
              Button({
                label: "Undo this action",
                variant: "danger",
                ariaLabel: `Undo ${action.summary}`,
                action: "undo-action",
                testId: "sb-receipt-undo-action",
              }),
            )}</div>` : ""}</li>`,
        )
        .join("")
    : `<li class="sb-receipt-action sb-receipt-action--empty" data-testid="sb-receipt-action">No actions were recorded.</li>`;
  const undoClasses = classNames("sb-undo", {
    "is-available": view.undo.available,
    "is-expired": view.undo.expired,
  });
  return render(
    html`<article${attrs({
      class: "sb-receipt-card",
      "data-testid": testId,
      "data-receipt-id": view.id,
      "data-state": view.state,
      "aria-label": `Receipt ${view.id}`,
    })}><header class="sb-receipt-card__head"><div><h3 class="sb-receipt-card__title">Receipt</h3><p class="sb-receipt-card__subtitle"><span class="sb-mono">${view.id}</span>${view.taskId ? html` · task <span class="sb-mono">${view.taskId}</span>` : ""}</p></div>${raw(Badge({ label: view.stateLabel, tone: view.stateTone, testId: "sb-receipt-state" }))}</header><div class="sb-receipt-card__totals">${raw(Badge({ label: `${formatCount(view.actionCount)} actions`, tone: "neutral", testId: "sb-receipt-total-actions" }))}${raw(Badge({ label: view.totals.costText, tone: "neutral", mono: true, testId: "sb-receipt-total-cost" }))}${raw(Badge({ label: view.totals.durationText, tone: "neutral", mono: true, testId: "sb-receipt-total-duration" }))}</div><div${attrs({
      class: undoClasses,
      "data-testid": "sb-receipt-undo",
      role: "group",
      "aria-label": "Undo window",
    })}><span${attrs({
      class: classNames("sb-ttl", { "is-urgent": view.undo.urgent, "is-expired": view.undo.expired }),
      role: "timer",
      "aria-live": "off",
      "aria-label": `Undo time left: ${view.undo.text}`,
      "data-testid": "sb-receipt-undo-ttl",
    })}>Undo window ${view.undo.text}</span><span class="sb-receipt-card__undo-count">${formatCount(view.undo.remaining)} reversible action${view.undo.remaining === 1 ? "" : "s"} remaining</span>${raw(
      Button({
        label: view.undo.buttonLabel,
        variant: "danger",
        disabled: !view.undo.canUndo,
        title: view.undo.reason || undefined,
        ariaLabel: "Undo reversible actions",
        action: "undo",
        testId: "sb-receipt-undo-button",
      }),
    )}</div>${view.undo.reason ? html`<p class="sb-receipt-card__note" role="note">${view.undo.reason}</p>` : ""}${view.irreversible.hasIrreversible ? html`<p class="sb-receipt-card__warning" role="note" data-testid="sb-receipt-irreversible">${view.irreversible.warning}</p>` : ""}<ol class="sb-receipt-actions" role="list" aria-label="Receipt actions">${raw(actionRows)}</ol>${view.warnings.length ? html`<ul class="sb-receipt-card__warnings" role="list" aria-label="Receipt warnings">${view.warnings.map((warning) => html`<li>${warning}</li>`)}</ul>` : ""}</article>`,
  );
}

/**
 * @param {{
 *   task?: Object, href?: string, now?: unknown, loading?: boolean,
 *   error?: unknown, empty?: boolean, testId?: string
 * }} [options] Task fields may also be passed at the top level.
 * @returns {string}
 */
export function TaskCard(options = {}) {
  const testId = options.testId || "sb-task-card";
  const source = isObject(options.task) ? options.task : options;
  const empty =
    options.empty ||
    !isObject(source) ||
    (!source.id && !source.title && !source.state);
  const gate = stateGate(
    { ...options, empty },
    {
      testId,
      emptyTitle: "No task selected",
      emptyMessage: "Choose a task from the inbox or task list.",
      errorTitle: "Task unavailable",
      loadingLabel: "Loading task…",
      ariaLabel: "Task",
    },
  );
  if (gate) return gate;
  const id = text(source.id, "unknown");
  const title = text(source.title, "Untitled task");
  const state = text(source.state, "unknown");
  const device =
    text(source.device) ||
    text(source.mandate?.device) ||
    text(source.notes?.device) ||
    "—";
  const costMicros = source.cost_micros ?? source.costMicros ?? source.report?.cost_micros;
  const durationMs = source.duration_ms ?? source.durationMs ?? source.report?.duration_ms;
  const updatedAt = source.updated_at ?? source.updatedAt ?? source.created_at ?? source.createdAt;
  const href = safeHref(options.href || source.href);
  return render(
    html`<article${attrs({
      class: classNames("sb-task-card", `state-${safeId(state)}`),
      "data-testid": testId,
      "data-task-id": id,
      "data-state": state,
      "aria-label": `Task ${title}`,
    })}><header class="sb-task-card__head"><div><h3 class="sb-task-card__title">${href ? html`<a href="${href}">${title}</a>` : title}</h3><p class="sb-task-card__subtitle"><span class="sb-mono">${id}</span> · device <span class="sb-mono">${device}</span></p></div>${raw(Badge({ label: formatState(state), tone: stateTone(state), testId: "sb-task-state" }))}</header><div class="sb-task-card__meta">${raw(Badge({ label: `device ${device}`, tone: "neutral", mono: true, testId: "sb-task-device" }))}${source.risk || source.mandate?.risk_ceiling ? raw(RiskBadge({ risk: source.risk ?? source.mandate?.risk_ceiling, testId: "sb-task-risk", showDescription: false })) : ""}${raw(Badge({ label: formatCost(costMicros), tone: "neutral", mono: true, testId: "sb-task-cost" }))}${raw(Badge({ label: formatDuration(durationMs), tone: "neutral", mono: true, testId: "sb-task-duration" }))}${updatedAt ? html`<span class="sb-task-card__time">${formatRelativeTime(updatedAt, options.now ?? Date.now())}</span>` : ""}</div></article>`,
  );
}

function priorityTone(priority) {
  if (priority === "urgent") return "danger";
  if (priority === "high") return "warn";
  if (priority === "low") return "muted";
  return "neutral";
}

/**
 * @param {Object} [item] Notification view from `buildInboxViewModel`.
 * @param {{loading?: boolean, error?: unknown, empty?: boolean, testId?: string}} [options]
 * @returns {string}
 */
export function NotificationCard(item, options = {}) {
  const testId = options.testId || "sb-notification-card";
  const gate = stateGate(
    {
      ...options,
      empty: options.empty || !isObject(item) || (!item.id && !item.title),
    },
    {
      testId,
      emptyTitle: "No notification selected",
      emptyMessage: "Notifications appear here when the daemon needs you.",
      errorTitle: "Notification unavailable",
      loadingLabel: "Loading notification…",
      ariaLabel: "Notification",
    },
  );
  if (gate) return gate;
  const href = safeHref(item.href);
  return render(
    html`<article${attrs({
      class: classNames("sb-notification-card", { "is-unread": item.unread }),
      "data-testid": testId,
      "data-notification-id": item.id,
      "data-category": item.category,
      "data-unread": item.unread ? "true" : "false",
      role: "listitem",
      "aria-label": `${text(item.title, "Notification")}${item.unread ? " (unread)" : ""}`,
    })}><header class="sb-notification-card__head"><h4 class="sb-notification-card__title">${text(item.title, "Notification")}</h4>${raw(Badge({ label: text(item.priority, "normal"), tone: priorityTone(item.priority), testId: "sb-notification-priority" }))}</header><p class="sb-notification-card__why"><strong>Why you:</strong> ${text(item.why, "No rationale was recorded.")}</p>${item.body ? html`<p class="sb-notification-card__body">${item.body}</p>` : ""}<div class="sb-notification-card__meta">${raw(Badge({ label: text(item.categoryLabel ?? item.category, "anomaly"), tone: "neutral", testId: "sb-notification-category" }))}<span class="sb-notification-card__time">${text(item.createdText, "—")}</span>${item.taskId ? html`<span class="sb-mono">task ${item.taskId}</span>` : ""}${item.approvalId ? html`<span class="sb-mono">approval ${item.approvalId}</span>` : ""}${item.snoozedText ? html`<span>Snoozed · ${item.snoozedText}</span>` : ""}${href ? html`<a class="sb-notification-card__link" href="${href}">Open</a>` : ""}</div></article>`,
  );
}

/**
 * @param {{
 *   key?: string, label?: string, count?: number, items?: Object[], unread?: number,
 *   group?: Object, loading?: boolean, error?: unknown, empty?: boolean, testId?: string
 * }} [options] Group fields may also be passed at the top level.
 * @returns {string}
 */
export function InboxGroup(options = {}) {
  const testId = options.testId || "sb-inbox-group";
  const group = isObject(options.group) ? options.group : options;
  const items = Array.isArray(group.items) ? group.items : [];
  const count = Number.isFinite(Number(group.count)) ? Number(group.count) : items.length;
  const label = text(group.label, formatState(group.key));
  const gate = stateGate(
    { ...options, empty: options.empty },
    {
      testId,
      emptyTitle: "No group selected",
      emptyMessage: "Inbox groups appear when notifications arrive.",
      errorTitle: "Inbox group unavailable",
      loadingLabel: "Loading group…",
      ariaLabel: label,
    },
  );
  if (gate) return gate;
  const rows = items.length
    ? items.map((item) => html`${raw(NotificationCard(item))}`).join("")
    : `<li class="sb-inbox-group__empty" role="status" data-testid="sb-inbox-group-empty">No items in this group.</li>`;
  return render(
    html`<section${attrs({
      class: classNames("sb-inbox-group", { "is-empty": items.length === 0 }),
      "data-testid": testId,
      "data-group": group.key,
      "data-empty": items.length === 0 ? "true" : "false",
      "aria-label": `${label} (${formatCount(count)})`,
    })}><header class="sb-inbox-group__head"><h3 class="sb-inbox-group__title">${label}</h3>${raw(Badge({ label: formatCount(count), tone: count > 0 ? "accent" : "muted", mono: true, testId: "sb-inbox-group-count" }))}${group.unread ? raw(Badge({ label: `${formatCount(group.unread)} unread`, tone: "info", testId: "sb-inbox-group-unread" })) : ""}</header><ul class="sb-inbox-group__list" role="list">${raw(rows)}</ul></section>`,
  );
}

function isPairingView(value) {
  return isObject(value) && isObject(value.ttl) && typeof value.formattedCode === "string";
}

/**
 * @param {Object | null} session Pairing wire object or `buildPairingView` result.
 * @param {{now?: unknown, state?: string, error?: unknown, loading?: boolean, empty?: boolean, testId?: string}} [options]
 * @returns {string}
 */
export function PairingCode(session, options = {}) {
  const testId = options.testId || "sb-pairing-code";
  const view = isPairingView(session)
    ? session
    : buildPairingView(session, { now: options.now, state: options.state, error: options.error });
  const gate = stateGate(
    { ...options, empty: options.empty || view.empty },
    {
      testId,
      emptyTitle: "No pairing session",
      emptyMessage: "Create a pairing code to connect a phone or another device.",
      errorTitle: "Pairing unavailable",
      loadingLabel: "Loading pairing…",
      ariaLabel: "Pairing code",
    },
  );
  if (gate) return gate;
  return render(
    html`<section${attrs({
      class: classNames("sb-pairing", `state-${safeId(view.state)}`),
      "data-testid": testId,
      "data-state": view.state,
      "aria-label": "Pairing code",
    })}><header class="sb-pairing__head"><h3 class="sb-pairing__title">Pairing code</h3>${raw(Badge({ label: view.stateLabel, tone: view.stateTone, testId: "sb-pairing-state" }))}</header><div class="sb-pairing__code-wrap"><code${attrs({
      class: "sb-pairing__code",
      "data-testid": "sb-pairing-digits",
      "aria-label": "Six-digit pairing code",
    })}>${view.formattedCode}</code></div><div class="sb-pairing__meta"><span${attrs({
      class: classNames("sb-ttl", { "is-urgent": view.ttl.urgent, "is-expired": view.ttl.expired }),
      role: "timer",
      "aria-live": "off",
      "aria-label": `Pairing code time left: ${view.ttl.text}`,
      "data-testid": "sb-pairing-ttl",
    })}>Expires in ${view.ttl.text}</span>${raw(Badge({ label: `protocol ${view.protocolVersion ?? "?"}`, tone: "neutral", mono: true }))}${raw(Badge({ label: view.connectionMode, tone: "neutral", mono: true }))}</div><p class="sb-pairing__instructions" aria-live="polite">${view.instructions}</p>${view.endpoint ? html`<p class="sb-pairing__endpoint"><span class="sb-mono">${view.endpoint}</span></p>` : ""}<p class="sb-pairing__qr-note">${view.qrNote}</p><div class="sb-pairing__actions">${raw(
      Button({
        label: "Copy code",
        variant: "secondary",
        disabled: view.ttl.expired || view.state === "claimed" || view.state === "revoked",
        ariaLabel: "Copy pairing code",
        action: "copy-pairing-code",
        testId: "sb-pairing-copy",
      }),
    )}${raw(
      Button({
        label: "Cancel pairing",
        variant: "danger",
        disabled: !view.canCancel,
        ariaLabel: "Cancel pairing session",
        action: "cancel-pairing",
        testId: "sb-pairing-cancel",
      }),
    )}</div></section>`,
  );
}

function isDeviceView(value) {
  return isObject(value) && Array.isArray(value.capabilities) && typeof value.online === "boolean";
}

/**
 * @param {Object | null} device Device wire object or `buildDeviceView` result.
 * @param {{now?: unknown, role?: string, loading?: boolean, error?: unknown, empty?: boolean, testId?: string}} [options]
 * @returns {string}
 */
export function DeviceRow(device, options = {}) {
  const testId = options.testId || "sb-device-row";
  const view = isDeviceView(device)
    ? device
    : buildDeviceView(device, { now: options.now, role: options.role });
  const gate = stateGate(
    { ...options, empty: options.empty || view.empty },
    {
      testId,
      emptyTitle: "No device selected",
      emptyMessage: "Paired execution devices appear here.",
      errorTitle: "Device unavailable",
      loadingLabel: "Loading device…",
      ariaLabel: "Device",
    },
  );
  if (gate) return gate;
  const capabilities = view.capabilities.length
    ? view.capabilities
        .map((capability) => raw(Badge({ label: capability, tone: "neutral", mono: true, testId: "sb-device-capability" })))
        .join("")
    : raw(Badge({ label: "no capabilities", tone: "muted", testId: "sb-device-capability-empty" }));
  return render(
    html`<article${attrs({
      class: classNames("sb-device-row", `state-${safeId(view.status)}`),
      "data-testid": testId,
      "data-device-id": view.id,
      "data-status": view.status,
      role: "listitem",
      "aria-label": `Device ${view.name}, ${view.statusLabel}`,
    })}><header class="sb-device-row__head"><div><h3 class="sb-device-row__title">${view.name}</h3><p class="sb-device-row__subtitle"><span class="sb-mono">${view.id}</span> · ${view.platform}${view.lastSeenAt ? html` · last seen ${view.lastSeenText}` : ""}</p></div>${raw(Badge({ label: view.statusLabel, tone: view.stateTone, testId: "sb-device-state" }))}</header><div class="sb-device-row__capabilities" aria-label="Capabilities">${raw(capabilities)}</div><div class="sb-device-row__actions">${raw(
      Button({
        label: "Revoke device",
        variant: "danger",
        disabled: !view.canRevoke,
        title: view.canRevoke ? undefined : "Revoking requires an owner or approver, and a live device.",
        ariaLabel: `Revoke device ${view.name}`,
        action: "revoke-device",
        testId: "sb-device-revoke",
      }),
    )}</div></article>`,
  );
}

/**
 * @param {Object} step Step from `buildTaskTimeline`.
 * @param {{testId?: string}} [options]
 * @returns {string}
 */
export function TimelineStep(step, options = {}) {
  const testId = options.testId || "sb-timeline-step";
  if (!isObject(step)) {
    return render(
      html`<li class="sb-timeline-step is-empty" data-testid="${testId}" aria-label="Empty timeline step"><span class="sb-timeline-step__title">No step data</span></li>`,
    );
  }
  const details = [];
  if (step.arguments !== null && step.arguments !== undefined) {
    details.push(
      html`<details class="sb-timeline-step__details"><summary>Input</summary><pre>${jsonPreview(step.arguments)}</pre></details>`,
    );
  }
  if (step.output !== null && step.output !== undefined) {
    details.push(
      html`<details class="sb-timeline-step__details"><summary>Output</summary><pre>${jsonPreview(step.output)}</pre></details>`,
    );
  }
  return render(
    html`<li${attrs({
      class: classNames("sb-timeline-step", `kind-${safeId(step.type || "event")}`),
      "data-testid": testId,
      "data-kind": step.type || "event",
      "data-status": step.status || "unknown",
      "aria-label": `Timeline step: ${text(step.title, step.type || "event")}`,
    })}><div class="sb-timeline-step__head"><div class="sb-timeline-step__heading"><span class="sb-timeline-step__kind">${text(step.type, "event")}</span><span class="sb-timeline-step__title">${text(step.title, "Step")}</span>${step.risk ? raw(RiskBadge({ risk: step.risk, testId: "sb-timeline-risk", showDescription: false })) : ""}</div><div class="sb-timeline-step__meta">${raw(Badge({ label: formatState(step.status), tone: step.stateTone || "neutral", testId: "sb-timeline-status" }))}<span class="sb-mono">${text(step.durationText, "—")}</span>${step.costMicros ? html`<span class="sb-mono">${text(step.costText, "—")}</span>` : ""}</div></div><p class="sb-timeline-step__why">${text(step.why, "No extra rationale was recorded.")}</p>${step.text ? html`<pre class="sb-timeline-step__text">${step.text}</pre>` : ""}${details.length ? html`<div class="sb-timeline-step__io">${details}</div>` : ""}</li>`,
  );
}

/* -------------------------------------------------------------------- screens */

function screenFrame({ testId, ariaLabel, title, subtitle, countText, body, busy = false }) {
  return render(
    html`<section${attrs({
      class: "sb-screen",
      "data-testid": testId,
      role: "region",
      "aria-label": ariaLabel || title,
      "aria-busy": busy ? "true" : "false",
    })}><header class="sb-screen__head"><div><h1 class="sb-screen__title">${title}</h1>${subtitle ? html`<p class="sb-screen__subtitle">${subtitle}</p>` : ""}</div>${countText ? html`<div class="sb-screen__count">${raw(countText)}</div>` : ""}</header><div class="sb-screen__body">${raw(body)}</div></section>`,
  );
}

/**
 * @param {{
 *   inbox?: Object, notifications?: Object[], title?: string, subtitle?: string,
 *   loading?: boolean, error?: unknown, empty?: boolean, now?: unknown,
 *   testId?: string
 * }} [options]
 * @returns {string}
 */
export function ScreenInbox(options = {}) {
  const testId = options.testId || "sb-screen-inbox";
  const title = options.title || "Inbox";
  const view = options.inbox || buildInboxViewModel(options.notifications, { now: options.now });
  const subtitle = options.subtitle || "Decisions, approvals and anomalies that need you first.";
  if (options.loading) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      busy: true,
      body: LoadingState({ label: "Loading inbox…", testId: "sb-inbox-loading" }),
    });
  }
  if (options.error) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: ErrorState({ title: "Inbox unavailable", message: errorMessage(options.error), testId: "sb-inbox-error" }),
    });
  }
  if (options.empty || view.empty) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: EmptyState({
        title: "Inbox is clear",
        message: "New decisions, approvals and anomalies will appear here.",
        testId: "sb-inbox-empty",
      }),
    });
  }
  const groups = view.groupList.map((group) => raw(InboxGroup(group))).join("");
  return screenFrame({
    testId,
    ariaLabel: title,
    title,
    subtitle,
    countText: html`${formatCount(view.total)} items · ${formatCount(view.needsYou)} need you`,
    body: groups,
  });
}

/**
 * @param {{
 *   task?: Object, timeline?: Object, events?: Object[], title?: string, subtitle?: string,
 *   loading?: boolean, error?: unknown, empty?: boolean, now?: unknown,
 *   testId?: string
 * }} [options]
 * @returns {string}
 */
export function ScreenTask(options = {}) {
  const testId = options.testId || "sb-screen-task";
  const title = options.title || options.task?.title || "Task";
  const subtitle = options.subtitle || "Timeline, tool calls, approvals and spend for this task.";
  const timeline = options.timeline || buildTaskTimeline(options.events, { task: options.task, now: options.now });
  if (options.loading) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      busy: true,
      body: LoadingState({ label: "Loading task…", testId: "sb-task-loading" }),
    });
  }
  if (options.error) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: ErrorState({ title: "Task unavailable", message: errorMessage(options.error), testId: "sb-task-error" }),
    });
  }
  if (options.empty || (!options.task && timeline.empty)) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: EmptyState({ title: "No task selected", message: "Choose a task to see its timeline.", testId: "sb-task-empty" }),
    });
  }
  const steps = timeline.steps.map((step) => raw(TimelineStep(step))).join("");
  const taskCard = options.task ? raw(TaskCard({ task: options.task, now: options.now })) : "";
  const body = html`${taskCard}<section class="sb-timeline-section" aria-label="Task timeline"><header class="sb-timeline-section__head"><h2 class="sb-timeline-section__title">Timeline</h2>${raw(Badge({ label: `${formatCount(timeline.eventCount)} events`, tone: "neutral", mono: true }))}${raw(Badge({ label: `cost ${timeline.totals.costText}`, tone: "neutral", mono: true }))}${raw(Badge({ label: `duration ${timeline.totals.durationText}`, tone: "neutral", mono: true }))}</header>${timeline.empty ? raw(EmptyState({ title: "No events yet", message: "Streaming output, tool calls and approvals will appear here.", testId: "sb-timeline-empty" })) : html`<ol class="sb-timeline" role="list" aria-label="Task timeline">${raw(steps)}</ol>`}</section>`;
  return screenFrame({
    testId,
    ariaLabel: title,
    title,
    subtitle,
    countText: html`${formatCount(timeline.totals.stepCount)} steps · ${timeline.totals.costText}`,
    body,
  });
}

/**
 * @param {{
 *   approvals?: Object[], title?: string, subtitle?: string, role?: string,
 *   loading?: boolean, error?: unknown, empty?: boolean, now?: unknown,
 *   testId?: string
 * }} [options]
 * @returns {string}
 */
export function ScreenApprovals(options = {}) {
  const testId = options.testId || "sb-screen-approvals";
  const title = options.title || "Approvals";
  const subtitle = options.subtitle || "Approve, reject or modify before the TTL expires.";
  const approvals = Array.isArray(options.approvals) ? options.approvals : [];
  const views = approvals
    .map((approval) => approvalView(approval, options))
    .filter((view) => !view.empty);
  if (options.loading) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      busy: true,
      body: LoadingState({ label: "Loading approvals…", testId: "sb-approvals-loading" }),
    });
  }
  if (options.error) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: ErrorState({ title: "Approvals unavailable", message: errorMessage(options.error), testId: "sb-approvals-error" }),
    });
  }
  if (options.empty || views.length === 0) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: EmptyState({
        title: "No pending approvals",
        message: "New R2 and R3 requests appear here. Expired requests are rejected automatically.",
        testId: "sb-approvals-empty",
      }),
    });
  }
  const cards = views
    .map((view) => html`<div class="sb-approvals-list__item" role="listitem">${raw(ApprovalCard(view, { role: options.role, now: options.now }))}</div>`)
    .join("");
  return screenFrame({
    testId,
    ariaLabel: title,
    title,
    subtitle,
    countText: html`${formatCount(views.length)} pending`,
    body: html`<div class="sb-approvals-list" role="list" aria-label="Pending approvals">${raw(cards)}</div>`,
  });
}

/**
 * @param {{
 *   pairing?: Object, devices?: Object[], state?: string, title?: string, subtitle?: string,
 *   role?: string, loading?: boolean, error?: unknown, empty?: boolean, now?: unknown,
 *   testId?: string
 * }} [options]
 * @returns {string}
 */
export function ScreenPairing(options = {}) {
  const testId = options.testId || "sb-screen-pairing";
  const title = options.title || "Pair devices";
  const subtitle = options.subtitle || "Create a short-lived code, then confirm the device appears online.";
  const pairing = options.pairing
    ? isPairingView(options.pairing)
      ? options.pairing
      : buildPairingView(options.pairing, { now: options.now, state: options.state, error: options.error })
    : null;
  const hasPairing = Boolean(pairing && !pairing.empty);
  const devices = Array.isArray(options.devices)
    ? options.devices.map((device) => (isDeviceView(device) ? device : buildDeviceView(device, { now: options.now, role: options.role })))
    : [];
  if (options.loading) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      busy: true,
      body: LoadingState({ label: "Loading devices…", testId: "sb-pairing-loading" }),
    });
  }
  if (options.error) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: ErrorState({ title: "Pairing unavailable", message: errorMessage(options.error), testId: "sb-pairing-error" }),
    });
  }
  if (options.empty || (!hasPairing && devices.length === 0)) {
    return screenFrame({
      testId,
      ariaLabel: title,
      title,
      subtitle,
      body: EmptyState({
        title: "No pairing session",
        message: "Create a pairing code to connect a phone or another execution device.",
        testId: "sb-pairing-empty",
      }),
    });
  }
  const deviceRows = devices.length
    ? devices.map((device) => raw(DeviceRow(device))).join("")
    : raw(EmptyState({ title: "No devices yet", message: "Paired devices appear here after they claim a code.", testId: "sb-device-list-empty" }));
  const body = html`${hasPairing ? raw(PairingCode(pairing)) : ""}<section class="sb-device-section" aria-label="Execution devices"><header class="sb-device-section__head"><h2 class="sb-device-section__title">Execution devices</h2>${raw(Badge({ label: `${formatCount(devices.length)} devices`, tone: "neutral", mono: true }))}</header><div class="sb-device-list" role="list" aria-label="Execution devices">${raw(deviceRows)}</div></section>`;
  return screenFrame({
    testId,
    ariaLabel: title,
    title,
    subtitle,
    countText: html`${formatCount(devices.length)} devices`,
    body,
  });
}
