// 15 · 桌面 · 回执与审计 — every side effect is traceable. Reversible actions
// can be undone; undo attempts and failures are appended to the audit chain.

import { Scroll, View, effect, signal, windowSize } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatClock,
  formatCost,
  formatDatePart,
  formatDuration,
  shortId,
  stateLabel,
} from "../../lib/labels";
import type { Receipt, ReceiptUndoResult } from "../../lib/types";
import { displayFamily, fontSize, palette } from "../../theme";

interface AuditEntryView {
  id: string;
  ts: string;
  actor: string;
  action: string;
  target: string;
  detail: Record<string, unknown>;
}

interface AuditListResult {
  entries: AuditEntryView[];
}

interface AuditVerifyResult {
  ok: boolean;
}

interface ReceiptGetResult {
  receipt: Receipt | null;
}

type FilterKey = "all" | "undoable" | "undone" | "r3" | "failed";

const actionLabels: Record<string, string> = {
  task_created: "任务创建",
  task_completed: "任务完成",
  task_cancelled: "任务取消",
  tool_requested: "工具请求",
  tool_executed: "工具执行",
  tool_denied: "策略拒绝",
  tool_failed: "工具失败",
  tool_invalid_arguments: "工具参数错误",
  approval_requested: "审批请求",
  approval_decided: "审批结果",
  receipt_undo: "回执撤销",
  receipt_created: "回执生成",
  receipt_updated: "回执更新",
  device_quotas_updated: "设备配额更新",
  device_offline_blocked_task: "设备离线阻塞",
  watchdog_alert: "Watchdog 告警",
  watchdog_restart: "Watchdog 重启",
  watchdog_terminate: "Watchdog 终止",
  credential_use: "凭据使用",
  credential_error: "凭据错误",
  memory_delete: "记忆删除",
  "memory.delete": "记忆删除",
  "memory.update": "记忆更新",
  "memory.create": "记忆创建",
  budget_exhausted: "预算耗尽",
};

function detailOf(entry: AuditEntryView): Record<string, unknown> {
  return entry.detail && typeof entry.detail === "object" ? entry.detail : {};
}

function textOf(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function boolOf(value: unknown): boolean {
  return value === true;
}

function actionLabel(action: string): string {
  return actionLabels[action] ?? action.replace(/[._]/g, " ");
}

function actorLabel(actor: string): string {
  if (actor === "engine") return "Agent";
  if (actor === "local" || actor === "user" || actor === "human") return "你";
  if (actor === "system") return "系统";
  if (actor === "watchdog") return "Watchdog";
  return actor || "系统";
}

function auditTaskId(entry: AuditEntryView): string | null {
  const detail = detailOf(entry);
  const taskId = textOf(detail.task_id);
  if (taskId) return taskId;
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(entry.target)
    ? entry.target
    : null;
}

function auditTitle(entry: AuditEntryView): string {
  const detail = detailOf(entry);
  const tool = textOf(detail.tool);
  const title = textOf(detail.title);
  const summary = textOf(detail.summary);
  const base = actionLabel(entry.action);
  if (tool && summary) return `${tool} · ${summary}`;
  if (tool) return `${tool} · ${base}`;
  if (title) return `${base} · ${title}`;
  return base;
}

function auditRisk(entry: AuditEntryView): string | null {
  const risk = textOf(detailOf(entry).risk);
  return risk ? risk.toUpperCase() : null;
}

function auditReversible(entry: AuditEntryView): boolean {
  return boolOf(detailOf(entry).reversible);
}

function auditResult(entry: AuditEntryView): { label: string; color: string } {
  const detail = detailOf(entry);
  const failures = Array.isArray(detail.failures) ? detail.failures.length : 0;
  if (entry.action === "receipt_undo") {
    return failures
      ? { label: `撤销失败 ${failures}`, color: palette.red }
      : { label: "已撤销", color: palette.accent };
  }
  if (entry.action.includes("denied") || entry.action.endsWith("rejected")) {
    return { label: "已拒绝", color: palette.red };
  }
  if (
    entry.action.includes("failed") ||
    entry.action.includes("error") ||
    entry.action === "watchdog_alert"
  ) {
    return { label: "失败", color: palette.red };
  }
  if (entry.action === "tool_executed" || entry.action === "task_completed") {
    return { label: "成功", color: palette.green };
  }
  if (boolOf(detail.blocked)) return { label: "受阻", color: palette.accent };
  if (entry.action === "approval_requested") return { label: "待审批", color: palette.accent };
  return { label: "已记录", color: palette.text2 };
}

function isToday(value: string): boolean {
  const time = Date.parse(value);
  if (!Number.isFinite(time)) return false;
  const date = new Date(time);
  const now = new Date();
  return (
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  );
}

function receiptCanUndo(receipt: Receipt | null): boolean {
  if (!receipt || receipt.state !== "available") return false;
  if (!receipt.undo_expires_at) return true;
  const expiry = Date.parse(receipt.undo_expires_at);
  return !Number.isFinite(expiry) || expiry > Date.now();
}

function receiptTotals(receipt: Receipt | null): { duration: number; cost: number } {
  if (!receipt) return { duration: 0, cost: 0 };
  let duration = 0;
  let cost = 0;
  for (const action of receipt.actions ?? []) {
    duration += action.duration_ms ?? 0;
    cost += action.cost_micros ?? 0;
  }
  return { duration, cost };
}

function Note(props: { text: string; tone?: "default" | "ok" | "warn" }) {
  const color =
    props.tone === "ok" ? palette.green : props.tone === "warn" ? palette.red : palette.text3;
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
      }}
    >
      <Icon
        name={props.tone === "ok" ? "circle-check" : props.tone === "warn" ? "triangle-alert" : "info"}
        size={11}
        color={color}
      />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
    </View>
  );
}

export function DesktopReceiptsScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const entries = signal<AuditEntryView[]>([]);
  const verify = signal<AuditVerifyResult | null>(null);
  const selected = signal<string | null>(null);
  const receipt = signal<Receipt | null>(null);
  const receiptTask = signal<string | null>(null);
  const receiptLoading = signal(false);
  const filter = signal<FilterKey>("all");
  const filtersOpen = signal(true);
  const undoArmed = signal<string | null>(null);
  const busy = signal(false);
  const showCompensation = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [auditResult, verifyResult] = await Promise.all([
        props.rpc.call<AuditListResult>("audit.list", { limit: 200 }),
        props.rpc.call<AuditVerifyResult>("audit.verify", {}).catch(() => null),
      ]);
      const list = auditResult.entries ?? [];
      entries.set(list);
      verify.set(verifyResult);
      if (!selected() && list.length) selected.set(list[0].id);
      if (selected() && !list.some((entry) => entry.id === selected())) {
        selected.set(list.length ? list[0].id : null);
      }
      error.set(null);
      loaded.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  usePolling(load, 30_000);

  // Receipts are per task; follow the selected audit row without blocking the
  // audit poll on a missing receipt.
  effect(() => {
    const entry = entries().find((item) => item.id === selected()) ?? null;
    const taskId = entry ? auditTaskId(entry) : null;
    if (!taskId) {
      receipt.set(null);
      receiptTask.set(null);
      return;
    }
    let cancelled = false;
    receiptLoading.set(true);
    props.rpc
      .call<ReceiptGetResult>("receipt.get", { task_id: taskId })
      .then((result) => {
        if (cancelled) return;
        receipt.set(result.receipt ?? null);
        receiptTask.set(taskId);
      })
      .catch((caught: unknown) => {
        if (cancelled) return;
        receipt.set(null);
        receiptTask.set(taskId);
        if (caught instanceof RpcError && caught.authRequired) props.onAuthRequired();
      })
      .finally(() => {
        if (!cancelled) receiptLoading.set(false);
      });
    return () => {
      cancelled = true;
    };
  });

  const selectedEntry = () => entries().find((entry) => entry.id === selected()) ?? null;
  const undoable = (entry: AuditEntryView) =>
    auditReversible(entry) && Boolean(auditTaskId(entry));
  const undoneEntries = () => entries().filter((entry) => entry.action === "receipt_undo");
  const undoneCount = () => undoneEntries().length;
  const undoFailureCount = () =>
    undoneEntries().filter((entry) => {
      const failures = detailOf(entry).failures;
      return Array.isArray(failures) && failures.length > 0;
    }).length;
  const currentFilter = () => filter();
  const filteredEntries = () => {
    const key = currentFilter();
    if (key === "undoable") return entries().filter((entry) => undoable(entry));
    if (key === "undone") return entries().filter((entry) => entry.action === "receipt_undo");
    if (key === "r3") return entries().filter((entry) => auditRisk(entry) === "R3");
    if (key === "failed") {
      return entries().filter((entry) => {
        const failures = detailOf(entry).failures;
        return Array.isArray(failures) && failures.length > 0;
      });
    }
    return entries();
  };

  async function undo(taskId: string, actionIndex?: number) {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    try {
      const result = await props.rpc.call<ReceiptUndoResult>("receipt.undo", {
        task_id: taskId,
        ...(actionIndex === undefined ? {} : { action_index: actionIndex }),
      });
      if (result?.failures?.length) {
        actionError.set(`部分撤销失败：${result.failures.join("；")}`);
      }
      undoArmed.set(null);
      showCompensation.set(false);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  function rowUndo(entry: AuditEntryView) {
    const taskId = auditTaskId(entry);
    if (!taskId) {
      notice.set("该动作没有可解析的任务；无法撤销。");
      return;
    }
    if (undoArmed() !== entry.id) {
      undoArmed.set(entry.id);
      return;
    }
    void undo(taskId);
  }

  const totals = () => receiptTotals(receipt());
  const showInspector = () => windowSize().width >= 1240;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 24, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", justifyContent: "space-between" }}>
          <View style={{ gap: 5 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
              RECEIPTS · 05
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 27,
                lineHeight: 32,
                fontWeight: 600,
              }}
            >
              回执与撤销
            </T>
            <T style={{ fontSize: 13, color: palette.text2 }}>
              {`今天 ${entries().filter((entry) => isToday(entry.ts)).length} 次有副作用动作。撤销窗口由补偿器决定，过期后只能人工处理。`}
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 24 }}>
            <Button
              label="导出审计"
              kind="secondary"
              size="md"
              icon="download"
              onPress={() => notice.set("审计导出需要目标路径；当前界面未提供路径选择。")}
            />
            <Button
              label="筛选"
              kind="secondary"
              size="md"
              icon="filter"
              onPress={() => filtersOpen.set(!filtersOpen())}
            />
          </View>
        </View>

        <View style={{ flexDirection: "row", gap: 10 }}>
          {[
            {
              value: String(entries().filter((entry) => undoable(entry)).length),
              label: "可撤销",
              tone: palette.text,
            },
            { value: String(undoneCount()), label: "今日已撤销", tone: palette.text },
            {
              value: String(entries().filter((entry) => !undoable(entry)).length),
              label: "不可撤销",
              tone: palette.text,
            },
            {
              value: `${entries().length ? Math.round((undoneCount() / entries().length) * 100) : 0}%`,
              label: "本周撤销率",
              tone: palette.text,
            },
          ].map((stat) => (
            <View
              key={stat.label}
              style={{
                flex: 1,
                minWidth: 0,
                borderRadius: 8,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 14,
                paddingVertical: 12,
                gap: 4,
              }}
            >
              <T style={{ fontFamily: displayFamily, fontSize: 22, fontWeight: 600, color: stat.tone }}>
                {stat.value}
              </T>
              <T style={{ fontSize: 10.5, color: palette.text3 }}>{stat.label}</T>
            </View>
          ))}
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 2 }}>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="shield-check" size={12} color={palette.green} />
            <T style={{ fontSize: 11, color: palette.text3 }}>只追加 · 不可篡改</T>
          </View>
          <View style={{ flex: 1 }} />
          {undoFailureCount() > 0 ? (
            <T style={{ fontSize: 11, color: palette.red }}>{`${undoFailureCount()} 次撤销失败`}</T>
          ) : null}
          {verify() ? (
            <Badge
              label={verify()!.ok ? "链校验通过" : "链校验失败"}
              color={verify()!.ok ? palette.green : palette.red}
              background={verify()!.ok ? palette.greenSoft : palette.redSoft}
              borderColor={verify()!.ok ? palette.greenLine : palette.redLine}
              dot
            />
          ) : null}
        </View>

        {filtersOpen() ? (
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Chip
              label="全部"
              count={entries().length}
              active={filter() === "all"}
              onPress={() => filter.set("all")}
            />
            <Chip
              label="可撤销"
              count={entries().filter((entry) => undoable(entry)).length}
              active={filter() === "undoable"}
              onPress={() => filter.set("undoable")}
            />
            <Chip
              label="已撤销"
              count={undoneCount()}
              active={filter() === "undone"}
              onPress={() => filter.set("undone")}
            />
            <Chip
              label="R3"
              count={entries().filter((entry) => auditRisk(entry) === "R3").length}
              tone="danger"
              active={filter() === "r3"}
              onPress={() => filter.set("r3")}
            />
            <Chip
              label="撤销失败"
              count={undoFailureCount()}
              active={filter() === "failed"}
              onPress={() => filter.set("failed")}
            />
            <View style={{ flex: 1 }} />
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>按时间倒序 ⌄</T>
          </View>
        ) : null}

        {loading() && !loaded() ? <LoadingState /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <Note text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 10, paddingBottom: 16 }}>
            <View
              style={{
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                overflow: "hidden",
              }}
            >
              <View
                style={{
                  height: 28,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 12,
                  backgroundColor: palette.surface2,
                }}
              >
                <T style={{ width: 54, fontSize: fontSize.micro, color: palette.text3 }}>时间</T>
                <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>动作</T>
                <T style={{ width: 58, fontSize: fontSize.micro, color: palette.text3 }}>任务</T>
                <T style={{ width: 36, fontSize: fontSize.micro, color: palette.text3 }}>风险</T>
                <T style={{ width: 64, fontSize: fontSize.micro, color: palette.text3 }}>执行者</T>
                <T style={{ width: 64, fontSize: fontSize.micro, color: palette.text3 }}>结果</T>
                <T style={{ width: 44, fontSize: fontSize.micro, color: palette.text3 }}>操作</T>
              </View>

              {filteredEntries().length ? (
                filteredEntries().map((entry, index) => {
                  const active = selected() === entry.id;
                  const taskId = auditTaskId(entry);
                  const risk = auditRisk(entry);
                  const result = auditResult(entry);
                  const high = risk === "R3";
                  return (
                    <Pressable
                      label={`查看审计 ${auditTitle(entry)}`}
                      onPress={() => {
                        selected.set(entry.id);
                        showCompensation.set(false);
                        undoArmed.set(null);
                      }}
                      style={{
                        minHeight: 0,
                        minWidth: 0,
                        height: 39,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 8,
                        paddingHorizontal: 12,
                        borderBottomWidth: index === filteredEntries().length - 1 ? 0 : 1,
                        borderBottomColor: palette.line,
                        backgroundColor: active ? palette.surface2 : "transparent",
                      }}
                      hoverStyle={{ backgroundColor: palette.surface2 }}
                    >
                      <Mono style={{ width: 54, fontSize: fontSize.micro, color: palette.text3 }}>
                        {formatClock(entry.ts)}
                      </Mono>
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <T style={{ fontSize: fontSize.body, fontWeight: 500, numberOfLines: 1 }}>
                          {auditTitle(entry)}
                        </T>
                        <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                          {`来源 ${actorLabel(entry.actor)} · ${shortId(entry.target)}`}
                        </T>
                      </View>
                      <Mono style={{ width: 58, fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                        {taskId ? shortId(taskId) : "—"}
                      </Mono>
                      <View style={{ width: 36 }}>
                        {risk ? (
                          <View
                            style={{
                              height: 13,
                              alignSelf: "flex-start",
                              justifyContent: "center",
                              paddingHorizontal: 4,
                              borderRadius: 3,
                              backgroundColor: high ? palette.redSoft : palette.accentSoft,
                            }}
                          >
                            <Mono
                              style={{ fontSize: 7.5, color: high ? palette.red : palette.accent }}
                            >
                              {risk}
                            </Mono>
                          </View>
                        ) : (
                          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>—</T>
                        )}
                      </View>
                      <T style={{ width: 64, fontSize: fontSize.caption, color: palette.text2, numberOfLines: 1 }}>
                        {actorLabel(entry.actor)}
                      </T>
                      <T
                        style={{ width: 64, fontSize: fontSize.caption, color: result.color, numberOfLines: 1 }}
                      >
                        {result.label}
                      </T>
                      <View style={{ width: 44 }}>
                        {undoable(entry) ? (
                          <Pressable
                            label="撤销动作"
                            onPress={() => rowUndo(entry)}
                            style={{ minHeight: 0, minWidth: 0 }}
                          >
                            <T
                              style={{
                                fontSize: fontSize.caption,
                                color:
                                  undoArmed() === entry.id ? palette.red : palette.accent,
                              }}
                            >
                              {undoArmed() === entry.id ? "确认" : "撤销"}
                            </T>
                          </Pressable>
                        ) : (
                          <Pressable
                            label="打开任务"
                            onPress={() => {
                              if (taskId) props.onOpenTask(taskId);
                            }}
                            style={{ minHeight: 0, minWidth: 0 }}
                          >
                            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                              {taskId ? "详情" : "—"}
                            </T>
                          </Pressable>
                        )}
                      </View>
                    </Pressable>
                  );
                })
              ) : loaded() ? (
                <View style={{ padding: 12 }}>
                  <EmptyState
                    icon="file-text"
                    title="没有匹配的审计事件"
                    detail="调整筛选条件，或在任务执行后回来查看。"
                    compact
                  />
                </View>
              ) : null}
            </View>

            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="lock" size={11} color={palette.text3} />
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                审计日志只追加、按工作区隔离；导出 CSV / JSON 时敏感参数自动脱敏。
              </T>
            </View>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            backgroundColor: palette.surface,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 12,
          }}
        >
          <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
            回执详情
          </T>

          {selectedEntry() ? (
            <Scroll style={{ flex: 1 }}>
              <View style={{ gap: 12 }}>
                <View
                  style={{
                    borderRadius: 10,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.surface2,
                    padding: 14,
                    gap: 9,
                  }}
                >
                  <Mono style={{ fontSize: 9, color: palette.text3, numberOfLines: 1 }}>
                    {`${isToday(selectedEntry()!.ts) ? "今天" : formatDatePart(selectedEntry()!.ts)} ${formatClock(selectedEntry()!.ts)} · ${formatDuration(totals().duration)} · ${formatCost(totals().cost)}`}
                  </Mono>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ flex: 1, fontSize: 14, fontWeight: 600, numberOfLines: 2 }}>
                      {auditTitle(selectedEntry()!)}
                    </T>
                    {auditRisk(selectedEntry()!) ? (
                      <Badge
                        label={auditRisk(selectedEntry()!)!}
                        color={auditRisk(selectedEntry()!) === "R3" ? palette.red : palette.accent}
                        background={
                          auditRisk(selectedEntry()!) === "R3"
                            ? palette.redSoft
                            : palette.accentSoft
                        }
                        mono
                      />
                    ) : null}
                  </View>
                  <View style={{ gap: 5 }}>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>任务</T>
                      <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {auditTaskId(selectedEntry()!) ? shortId(auditTaskId(selectedEntry()!)) : "—"}
                      </Mono>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>执行者</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {actorLabel(selectedEntry()!.actor)}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>来源</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {`${actionLabel(selectedEntry()!.action)} · ${shortId(selectedEntry()!.target)}`}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>结果</T>
                      <T
                        style={{
                          flex: 1,
                          fontSize: fontSize.caption,
                          color: auditResult(selectedEntry()!).color,
                        }}
                      >
                        {auditResult(selectedEntry()!).label}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>回执</T>
                      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                        {receiptLoading()
                          ? "加载中…"
                          : receipt()
                            ? stateLabel(receipt()!.state)
                            : "无回执"}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                      <T style={{ width: 74, fontSize: fontSize.caption, color: palette.text3 }}>可撤销</T>
                      <T
                        style={{
                          flex: 1,
                          fontSize: fontSize.caption,
                          color: receiptCanUndo(receipt()) ? palette.accent : palette.text3,
                        }}
                      >
                        {receiptCanUndo(receipt()) ? "窗口内可撤销" : "不可逆 / 窗口已关闭"}
                      </T>
                    </View>
                  </View>
                </View>

                <View style={{ gap: 6 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                    <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                      执行步骤
                    </T>
                    {receipt() ? (
                      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {`${(receipt()!.actions ?? []).length} 步`}
                      </T>
                    ) : null}
                  </View>
                  {receipt() && (receipt()!.actions ?? []).length ? (
                    (receipt()!.actions ?? []).slice(0, 4).map((action, index) => (
                      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 7 }}>
                        <Icon
                          name={action.compensated ? "undo-2" : "check"}
                          size={11}
                          color={action.compensated ? palette.accent : palette.green}
                        />
                        <View style={{ flex: 1, minWidth: 0 }}>
                          <T style={{ fontSize: fontSize.caption, numberOfLines: 1 }}>
                            {action.summary || action.tool || "动作"}
                          </T>
                          <Mono style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                            {`${action.tool ?? "tool"} · ${formatDuration(action.duration_ms)} · ${formatCost(action.cost_micros)}`}
                          </Mono>
                        </View>
                        <T
                          style={{
                            fontSize: fontSize.micro,
                            color: action.compensated
                              ? palette.accent
                              : action.reversible
                                ? palette.green
                                : palette.text3,
                          }}
                        >
                          {action.compensated ? "已撤销" : action.reversible ? "可逆" : "不可逆"}
                        </T>
                      </View>
                    ))
                  ) : (
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                      该任务没有回执，或回执仍在生成。
                    </T>
                  )}
                </View>

                <View
                  style={{
                    borderRadius: 8,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.bg,
                    padding: 10,
                    gap: 4,
                  }}
                >
                  <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                    为什么这样做
                  </T>
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {textOf(detailOf(selectedEntry()!).reason) ??
                      textOf(detailOf(selectedEntry()!).summary) ??
                      textOf(detailOf(selectedEntry()!).preview) ??
                      "审计未记录原因。"}
                  </T>
                </View>

                {showCompensation() ? (
                  <View
                    style={{
                      borderRadius: 8,
                      borderWidth: 1,
                      borderColor: "#43211E",
                      backgroundColor: palette.redSoft,
                      padding: 10,
                      gap: 6,
                    }}
                  >
                    <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.red }}>
                      补偿方案
                    </T>
                    {(receipt()?.actions ?? [])
                      .filter((action) => action.reversible && !action.compensated)
                      .slice(0, 4)
                      .map((action, index) => (
                        <T style={{ fontSize: fontSize.micro, color: "#F3B0AA" }}>
                          {`· ${action.summary || action.tool || "动作"}${action.affected ? `（${action.affected}）` : ""}`}
                        </T>
                      ))}
                    {(receipt()?.actions ?? []).filter((action) => action.reversible && !action.compensated)
                      .length === 0 ? (
                      <T style={{ fontSize: fontSize.micro, color: "#F3B0AA" }}>
                        没有可自动补偿的动作；需要人工恢复。
                      </T>
                    ) : (
                      <Button
                        label={busy() ? "执行中…" : "执行补偿（撤销）"}
                        kind="danger"
                        size="sm"
                        disabled={!receiptCanUndo(receipt()) || busy()}
                        onPress={() => {
                          const taskId = receiptTask() ?? (selectedEntry() ? auditTaskId(selectedEntry()!) : null);
                          if (taskId) void undo(taskId);
                        }}
                        style={{ alignSelf: "stretch" }}
                      />
                    )}
                  </View>
                ) : null}
              </View>
            </Scroll>
          ) : (
            <EmptyState icon="file-text" title="选择一条审计事件" detail="回执、执行步骤与补偿方案会显示在这里。" compact />
          )}

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <StatusDot color={palette.green} size={4} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>
              撤销与撤销失败都会追加到审计链；不可逆动作只记录，不执行补偿。
            </T>
          </View>

          <View style={{ gap: 8 }}>
            <Button
              label="查看补偿方案"
              kind="danger"
              size="md"
              onPress={() => {
                if (!receipt()) {
                  notice.set("该审计事件没有回执，无法生成补偿方案。");
                  return;
                }
                showCompensation.set(!showCompensation());
              }}
            />
            <Button
              label="导出回执"
              kind="secondary"
              size="md"
              onPress={() => notice.set("回执导出未通过 RPC 暴露；可在任务详情查看完整回执。")}
            />
          </View>
        </View>
      ) : null}
    </View>
  );
}
