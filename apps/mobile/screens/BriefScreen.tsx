// 20 · 手机 · 每日简报 — the day in one screen: what the Agent finished,
// what still needs a decision, what stayed silent and how much it cost.
// Batch approval only touches pending R2 requests; R3 stays manual.

import { Scroll, Text, View, signal } from "nsh";
import { Icon } from "../components/icons";
import {
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  ProgressBar,
  SectionHeader,
  StatusDot,
  T,
} from "../components/design";
import { MobileHeaderBar, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type {
  Approval,
  ApprovalListResult,
  Brief,
  InboxSummary,
  Task,
  TaskListResult,
} from "../lib/types";
import { formatAgo, formatCost, riskColor } from "../lib/labels";
import { palette, radius } from "../theme";

interface BatchRespondResult {
  results?: unknown[];
  errors?: string[];
}

interface CostBudgetStatus {
  daily_micros?: number | null;
  today_micros?: number | null;
}

interface CostBudgetResult {
  status?: CostBudgetStatus | null;
}

const WEEKDAYS = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

function briefDate(timestamp: string | undefined): string {
  if (!timestamp) return "今天";
  const time = new Date(timestamp);
  if (!Number.isFinite(time.getTime())) return "今天";
  return `${time.getMonth() + 1} 月 ${time.getDate()} 日 · ${WEEKDAYS[time.getDay()]}`;
}

function clip(value: string, max: number): string {
  const text = value.trim();
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

function DecisionRow(props: {
  approval: Approval;
  task?: Task;
  onOpen: () => void;
}) {
  const summary =
    props.approval.action?.summary ||
    props.approval.action?.impact ||
    "等待你确认后才能继续。";
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingHorizontal: 10,
        paddingVertical: 8,
      }}
    >
      <StatusDot color={riskColor(props.approval.risk)} size={6} />
      <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
        <Text
          style={{
            fontSize: 10.5,
            fontWeight: 600,
            color: palette.text,
            numberOfLines: 1,
          }}
        >
          {props.task?.title ?? summary}
        </Text>
        <Text
          style={{ fontSize: 8.5, color: palette.text3, numberOfLines: 1 }}
        >
          {`${props.approval.risk} · ${summary}`}
        </Text>
      </View>
      <Chip label="查看" onPress={props.onOpen} />
    </View>
  );
}

function CompletedRow(props: { task: Task }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, height: 34 }}>
      <Icon name="circle-check" size={13} color={palette.green} />
      <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
        <Text style={{ fontSize: 9.5, color: palette.text, numberOfLines: 1 }}>
          {props.task.title}
        </Text>
        <Text style={{ fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
          {formatAgo(props.task.ended_at ?? props.task.created_at)}
        </Text>
      </View>
      <T style={{ fontSize: 8.5, color: palette.text3 }}>回执</T>
    </View>
  );
}

export function BriefScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onOpenApproval: (id: string) => void;
  onAuthRequired: () => void;
}) {
  const brief = signal<Brief | null>(null);
  const approvals = signal<Approval[]>([]);
  const tasks = signal<Task[]>([]);
  const summary = signal<InboxSummary | null>(null);
  const budget = signal<CostBudgetStatus | null>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const busy = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [briefResult, approvalResult, taskResult, summaryResult, budgetResult] =
        await Promise.all([
          props.rpc.call<Brief>("brief.get", {}),
          props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 80 }),
          props.rpc.call<TaskListResult>("task.list", { limit: 80 }),
          props.rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
          props.rpc.call<CostBudgetResult>("cost.budget.get", {}).catch(() => null),
        ]);
      brief.set(briefResult);
      approvals.set(approvalResult.approvals ?? []);
      tasks.set(taskResult.tasks ?? []);
      summary.set(summaryResult);
      budget.set(budgetResult?.status ?? null);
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

  usePolling(load);

  function reportFailure(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  const pending = () => approvals().filter((item) => item.state === "pending");
  const batchable = () =>
    pending().filter((item) => String(item.risk).toUpperCase() === "R2");
  const doneTasks = () => tasks().filter((item) => item.state === "done").slice(0, 5);
  const taskFor = (id: string) => tasks().find((item) => item.id === id);
  const completedCount = () => brief()?.completed ?? doneTasks().length;
  const interruptions = () => summary()?.interruptions_today ?? 0;
  const groupCount = (category: string) =>
    (summary()?.groups ?? []).find((group) => String(group.category) === category)?.count ??
    0;
  const silentCount = () => groupCount("silenced");
  const pendingApprovalCount = () => groupCount("pending_approval") || pending().length;
  const cost = () => brief()?.cost_micros ?? 0;
  const dailyBudget = () => budget()?.daily_micros ?? 0;

  async function batchApprove() {
    const eligible = batchable();
    if (!eligible.length || busy()) return;
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      const result = await props.rpc.call<BatchRespondResult>("approval.batch_respond", {
        approvals: eligible.map((item) => ({
          approval_id: item.id,
          decision: { kind: "approve" },
        })),
      });
      if (result.errors?.length) {
        actionError.set(`部分审批失败：${result.errors.join("；")}`);
      } else {
        notice.set(`已批准 ${eligible.length} 项审批。`);
      }
      await load();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="brief-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar title="每日简报" onBack={props.onBack} />
      <MobileTitle
        title="每日简报"
        meta={`${briefDate(brief()?.generated_at)} · ${clip(brief()?.summary ?? "今天 Agent 的工作摘要", 56)}`}
        metaTone="green"
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingTop: 10, paddingHorizontal: 20, paddingBottom: 14, gap: 12 }}>
          {loading() && !brief() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 10,
              backgroundColor: palette.accentSoft,
              borderWidth: 1,
              borderColor: "#4A3A1A",
              borderRadius: radius.lg,
              paddingHorizontal: 13,
              paddingVertical: 12,
            }}
          >
            <Icon name="sparkles" size={18} color={palette.accent} />
            <View style={{ flex: 1, gap: 3 }}>
              <T style={{ fontSize: 17, fontWeight: 600, color: palette.text }}>
                {`今天完成了 ${completedCount()} 件事`}
              </T>
              <T style={{ fontSize: 9, color: palette.text2 }}>
                {`为你省下时间 · 只打断你 ${interruptions()} 次`}
              </T>
            </View>
            <T style={{ fontSize: 30, fontWeight: 600, color: palette.accent }}>
              {completedCount()}
            </T>
          </View>

          {pending().length ? (
            <View style={{ gap: 7 }}>
              <SectionHeader
                label={`需要你决定 · ${pending().length}`}
                tone="accent"
                right={
                  <T style={{ fontSize: 8.5, color: palette.text3 }}>批量批准仅含 R2</T>
                }
              />
              {pending()
                .slice(0, 5)
                .map((approval) => (
                  <DecisionRow
                    approval={approval}
                    task={taskFor(approval.task_id)}
                    onOpen={() => props.onOpenApproval(approval.id)}
                  />
                ))}
            </View>
          ) : null}

          {doneTasks().length ? (
            <View style={{ gap: 4 }}>
              <SectionHeader label={`已完成 · ${doneTasks().length}`} />
              {doneTasks().map((task) => (
                <CompletedRow task={task} />
              ))}
            </View>
          ) : null}

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              paddingHorizontal: 10,
              paddingVertical: 9,
            }}
          >
            <Icon name="volume-x" size={12} color={palette.text3} />
            <Text
              style={{
                flex: 1,
                fontSize: 9,
                color: palette.text2,
                numberOfLines: 1,
              }}
            >
              {`已静默处理 ${silentCount()} 件；${pendingApprovalCount()} 件待你批准`}
            </Text>
          </View>

          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 10,
              paddingHorizontal: 10,
              paddingVertical: 9,
              gap: 7,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ flex: 1, fontSize: 10, fontWeight: 600, color: palette.text2 }}>
                今日成本
              </T>
              <Mono style={{ fontSize: 10, color: palette.text }}>
                {`${formatCost(cost())} / ${dailyBudget() > 0 ? formatCost(dailyBudget()) : "未配置"}`}
              </Mono>
            </View>
            <ProgressBar
              value={cost()}
              max={dailyBudget() > 0 ? dailyBudget() : 1}
              color={palette.accent}
            />
            <T style={{ fontSize: 8.5, color: palette.text3 }}>
              {dailyBudget() > 0
                ? `${completedCount()} 件已完成 · 每日预算 ${formatCost(dailyBudget())} · 剩余 ${formatCost(Math.max(0, dailyBudget() - cost()))}`
                : `${completedCount()} 件已完成 · 未配置每日预算`}
            </T>
          </View>

          {loaded() && !pending().length && !doneTasks().length && completedCount() === 0 ? (
            <EmptyState
              icon="sun"
              title="今天还没有需要关注的事"
              detail="Agent 完成工作后会在这里汇总；需要你决定时才会打断你。"
            />
          ) : null}
        </View>
      </Scroll>

      <View
        style={{
          backgroundColor: palette.surface,
          borderTopWidth: 1,
          borderTopColor: palette.line,
          paddingTop: 14,
          paddingHorizontal: 20,
          paddingBottom: 26,
          gap: 8,
        }}
      >
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <T style={{ fontSize: 8.5, color: palette.accent }}>{notice()}</T> : null}
        <Button
          testID="brief-batch-approve"
          label={`一键处理 ${batchable().length} 项审批`}
          kind="primary"
          size="lg"
          icon="check"
          onPress={() => void batchApprove()}
          disabled={busy() || batchable().length === 0}
          style={{ height: 42, minHeight: 42, alignSelf: "stretch" }}
        />
        <Button
          testID="brief-share"
          label="分享简报"
          kind="secondary"
          size="md"
          onPress={() => notice.set("分享将在 M2 开放。")}
          style={{
            height: 34,
            minHeight: 34,
            alignSelf: "stretch",
            backgroundColor: "transparent",
            borderColor: palette.lineStrong,
          }}
        />
      </View>
    </View>
  );
}
