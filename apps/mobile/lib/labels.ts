// Chinese labels and compact formatters for the mobile UI. Numeric and money
// formatting delegates to packages/ui-core so both shells agree; labels stay
// local because ui-core is intentionally locale-neutral.

import { countdown, formatCost, formatCount, formatDuration } from "../../../packages/ui-core/src/format.mjs";
import { palette } from "../theme";

export { formatCost, formatCount, formatDuration };

export function stateLabel(state: string | null | undefined): string {
  switch (state) {
    case "proposed":
      return "待开始";
    case "running":
      return "运行中";
    case "paused":
      return "已暂停";
    case "waiting_approval":
      return "等待审批";
    case "waiting_input":
      return "等待输入";
    case "blocked":
      return "受阻";
    case "done":
      return "已完成";
    case "failed":
      return "失败";
    case "cancelled":
      return "已取消";
    case "rejected":
      return "已拒绝";
    case "approved":
      return "已通过";
    case "pending":
      return "待处理";
    case "expired":
      return "已过期";
    case "revoked":
      return "已撤销";
    case "online":
      return "在线";
    case "offline":
      return "离线";
    case "available":
      return "可撤销";
    case "undone":
      return "已撤销";
    case "not_reversible":
      return "不可撤销";
    default:
      return state ? String(state) : "未知";
  }
}

export function stateColor(state: string | null | undefined): string {
  switch (state) {
    case "running":
    case "approved":
    case "online":
    case "available":
      return palette.green;
    case "waiting_approval":
    case "waiting_input":
    case "paused":
    case "blocked":
    case "pending":
      return palette.accent;
    case "failed":
    case "rejected":
    case "expired":
      return palette.red;
    case "done":
      return palette.green;
    default:
      return palette.text2;
  }
}

export function isActiveState(state: string): boolean {
  return (
    state === "proposed" ||
    state === "running" ||
    state === "paused" ||
    state === "waiting_approval" ||
    state === "waiting_input" ||
    state === "blocked"
  );
}

export function isDoneState(state: string): boolean {
  return (
    state === "done" || state === "failed" || state === "cancelled" || state === "rejected"
  );
}

export function riskLabel(risk: string | null | undefined): string {
  switch (String(risk ?? "").toUpperCase()) {
    case "R0":
      return "R0 · 只读";
    case "R1":
      return "R1 · 可逆本地写入";
    case "R2":
      return "R2 · 外部副作用";
    case "R3":
      return "R3 · 破坏性/凭据";
    default:
      return "风险未评级";
  }
}

export function riskRequiresSecondCode(risk: string | null | undefined): boolean {
  return String(risk ?? "").toUpperCase() === "R3";
}

export function riskColor(risk: string | null | undefined): string {
  return String(risk ?? "").toUpperCase() === "R3" ? palette.red : palette.riskR2;
}

export function formatAgo(timestamp: string | null | undefined, now = Date.now()): string {
  if (!timestamp) return "—";
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return "—";
  const diff = now - time;
  const future = diff < 0;
  const abs = Math.abs(diff);
  if (abs < 45_000) return future ? "片刻后" : "刚刚";
  if (abs < 3_600_000) {
    const minutes = Math.max(1, Math.floor(abs / 60_000));
    return future ? `${minutes} 分钟后` : `${minutes} 分钟前`;
  }
  if (abs < 86_400_000) {
    const hours = Math.floor(abs / 3_600_000);
    return future ? `${hours} 小时后` : `${hours} 小时前`;
  }
  if (abs < 7 * 86_400_000) {
    const days = Math.floor(abs / 86_400_000);
    return future ? `${days} 天后` : `${days} 天前`;
  }
  return formatDatePart(timestamp);
}

export function formatDatePart(timestamp: string | null | undefined): string {
  if (!timestamp) return "—";
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return "—";
  const date = new Date(time);
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

export function formatClock(timestamp: string | null | undefined): string {
  if (!timestamp) return "—";
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return "—";
  const date = new Date(time);
  return `${pad2(date.getHours())}:${pad2(date.getMinutes())}:${pad2(date.getSeconds())}`;
}

export function formatExpiry(timestamp: string | null | undefined, now = Date.now()): string {
  if (!timestamp) return "—";
  const value = countdown(timestamp, now);
  if (value.expired) return "已过期";
  if (value.missing) return "—";
  return `${value.text} 后过期`;
}

function pad2(value: number): string {
  return String(value).padStart(2, "0");
}

export function shortId(id: string | null | undefined): string {
  if (!id) return "—";
  return id.length > 14 ? `${id.slice(0, 6)}…${id.slice(-4)}` : id;
}

export function eventLabel(kind: string | null | undefined): string {
  switch (kind) {
    case "task_created":
      return "任务创建";
    case "task_state_changed":
      return "状态变化";
    case "task_reported":
      return "任务报告";
    case "run_started":
      return "运行开始";
    case "run_state_changed":
      return "运行状态";
    case "run_delta":
      return "运行增量";
    case "tool_call_started":
      return "工具调用";
    case "tool_call_finished":
      return "工具完成";
    case "approval_requested":
      return "请求审批";
    case "approval_decided":
      return "审批结果";
    case "artifact_created":
      return "产物生成";
    case "receipt_created":
      return "回执生成";
    case "receipt_updated":
      return "回执更新";
    case "notification_created":
      return "通知";
    case "notification_updated":
      return "通知更新";
    default:
      return kind ? String(kind).replace(/_/g, " ") : "事件";
  }
}

export function eventSummary(event: {
  kind?: string;
  payload?: Record<string, unknown>;
}): string {
  const payload = event.payload ?? {};
  const candidates = ["summary", "message", "reason", "tool", "state", "text", "title"];
  for (const key of candidates) {
    const value = payload[key];
    if (typeof value === "string" && value.trim()) return value.trim();
    if (value !== undefined && value !== null && typeof value !== "object") {
      return String(value);
    }
  }
  return eventLabel(event.kind);
}
