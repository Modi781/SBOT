// 14 · 手机 · 每日简报 — the day in one page: four numbers, the work that
// moved, and the two suggestions that are worth acting on. It is the quiet
// half of the interruption budget.

import { Scroll, View, signal } from "nsh";
import { Icon, type IconName } from "../components/icons";
import {
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../components/design";
import { MobileHeaderBar } from "../components/shell";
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
import { formatAgo, formatCost } from "../lib/labels";
import { displayFamily, palette } from "../theme";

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

function dateLabel(timestamp: string | undefined): string {
  if (!timestamp) return "今天";
  const time = new Date(timestamp);
  if (!Number.isFinite(time.getTime())) return "今天";
  return `${time.getFullYear()}-${String(time.getMonth() + 1).padStart(2, "0")}-${String(time.getDate()).padStart(2, "0")}`;
}

function greeting(): string {
  const hour = new Date().getHours();
  if (hour < 6) return "夜深了";
  if (hour < 12) return "早上好";
  if (hour < 18) return "下午好";
  return "晚上好";
}

function completedAt(timestamp: string | undefined): string {
  if (!timestamp) return "";
  const time = new Date(timestamp);
  if (!Number.isFinite(time.getTime())) return "";
  return `${String(time.getHours()).padStart(2, "0")}:${String(time.getMinutes()).padStart(2, "0")}`;
}

function ProgressRow(props: {
  icon: IconName;
  title: string;
  sub: string;
  time: string;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingVertical: 10,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      <View
        style={{
          width: 30,
          height: 30,
          borderRadius: 8,
          backgroundColor: palette.surface2,
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={props.icon} size={15} color={palette.text2} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <T style={{ fontSize: 13, fontWeight: 500 }} numberOfLines={1}>
          {props.title}
        </T>
        <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
          {props.sub}
        </T>
      </View>
      <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{props.time}</Mono>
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
  const batchable = () => pending().filter((item) => String(item.risk).toUpperCase() === "R2");
  const doneTasks = () => tasks().filter((item) => item.state === "done").slice(0, 4);
  const taskFor = (id: string) => tasks().find((item) => item.id === id);
  const completedCount = () => brief()?.completed ?? doneTasks().length;
  const anomalies = () => tasks().filter((item) => item.state === "failed").length;
  const cost = () => brief()?.cost_micros ?? 0;
  const dailyBudget = () => budget()?.daily_micros ?? 0;
  const generated = () => {
    const time = brief()?.generated_at ? new Date(brief()!.generated_at) : new Date();
    return `${String(time.getHours()).padStart(2, "0")}:${String(time.getMinutes()).padStart(2, "0")}`;
  };
  const nowClock = () => {
    const time = new Date();
    return `${String(time.getHours()).padStart(2, "0")}:${String(time.getMinutes()).padStart(2, "0")}`;
  };
  const summaryText = () => {
    const raw = brief()?.summary?.trim() ?? "";
    // The daemon may emit an English one-liner for older workspaces; the phone
    // keeps the Chinese sentence so the brief reads like the rest of the shell.
    if (/[\u4e00-\u9fff]/.test(raw)) return raw;
    return `今天已有 ${completedCount()} 项进展、${pending().length} 项等你决定。Agent 在后台继续工作，超出打断预算的内容会合并进这份简报。`;
  };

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
      <MobileHeaderBar
        title="每日简报"
        onBack={props.onBack}
        right={
          <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
            {dateLabel(brief()?.generated_at)}
          </Mono>
        }
      />
      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingTop: 14, paddingBottom: 22, gap: 16 }}>
          {loading() && !brief() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
          {actionError() ? <ErrorBanner message={actionError()!} /> : null}
          {notice() ? <T style={{ fontSize: 11.5, color: palette.accent }}>{notice()}</T> : null}

          <View style={{ gap: 4 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 0.8, color: palette.text3 }}>
              {`${generated()} 生成 · ${nowClock()} 更新`}
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 28,
                lineHeight: 34,
                fontWeight: 600,
              }}
            >
              {`${greeting()}，林舟`}
            </T>
            <T style={{ fontSize: 13.5, lineHeight: 21, color: palette.text2 }}>
              {summaryText()}
            </T>
          </View>

          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 10 }}>
            {[
              { value: String(completedCount()), label: "今日完成", tone: palette.text },
              { value: String(pending().length), label: "待你决策", tone: palette.wait },
              { value: String(anomalies()), label: "异常", tone: palette.red },
              { value: formatCost(cost()), label: "今日成本", tone: palette.text },
            ].map((stat) => (
              <View
                key={stat.label}
                style={{
                  width: "47%",
                  flexGrow: 1,
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 13,
                  paddingVertical: 12,
                  gap: 3,
                }}
              >
                <T
                  style={{
                    fontFamily: displayFamily,
                    fontSize: 26,
                    fontWeight: 600,
                    color: stat.tone,
                  }}
                >
                  {stat.value}
                </T>
                <T style={{ fontSize: 11, color: palette.text3 }}>{stat.label}</T>
              </View>
            ))}
          </View>

          {doneTasks().length ? (
            <View style={{ gap: 6 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                  今天的进展
                </T>
                <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                  {String(doneTasks().length)}
                </Mono>
              </View>
              <View style={{ borderTopWidth: 1, borderTopColor: palette.line }}>
                {doneTasks().map((task) => (
                  <ProgressRow
                    key={task.id}
                    icon="file-text"
                    title={task.title}
                    sub={task.mandate?.goal ?? "交付物与回执已生成"}
                    time={completedAt(task.ended_at ?? task.created_at)}
                  />
                ))}
              </View>
            </View>
          ) : null}

          {pending().length ? (
            <View style={{ gap: 8 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                  待你决策
                </T>
                <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                  {String(pending().length)}
                </Mono>
              </View>
              {pending()
                .slice(0, 3)
                .map((approval) => (
                  <Pressable
                    key={approval.id}
                    label={`查看审批 ${approval.id}`}
                    onPress={() => props.onOpenApproval(approval.id)}
                    style={{
                      minWidth: 0,
                      borderRadius: 12,
                      borderWidth: 1,
                      borderColor:
                        String(approval.risk) === "R3" ? palette.redLine : palette.waitLine,
                      backgroundColor:
                        String(approval.risk) === "R3" ? palette.redSoft : palette.waitSoft,
                      paddingHorizontal: 13,
                      paddingVertical: 11,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 10,
                    }}
                  >
                    <Icon
                      name="shield"
                      size={16}
                      color={String(approval.risk) === "R3" ? palette.red : palette.wait}
                    />
                    <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                      <T style={{ fontSize: 13, fontWeight: 500 }} numberOfLines={1}>
                        {taskFor(approval.task_id)?.title ??
                          String(approval.action?.summary ?? "待审批动作")}
                      </T>
                      <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
                        {`${approval.risk} · ${approval.action?.tool ?? "动作"} · ${formatAgo(approval.requested_at)}`}
                      </T>
                    </View>
                    <Icon name="chevron-right" size={15} color={palette.text3} />
                  </Pressable>
                ))}
            </View>
          ) : null}

          <View style={{ gap: 8 }}>
            <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>今天建议</T>
            {batchable().length ? (
              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.accentLine,
                  backgroundColor: palette.accentSoft,
                  padding: 13,
                  gap: 6,
                }}
              >
                <T style={{ fontSize: 13, fontWeight: 600, color: palette.text }}>
                  {`先把 ${batchable().length} 项 R2 审批处理掉`}
                </T>
                <T style={{ fontSize: 11.5, lineHeight: 18, color: palette.text2 }}>
                  这些动作风险可控、可撤销；批量批准只处理 R2，R3 仍然需要桌面确认码。
                </T>
                <Button
                  label={busy() ? "处理中…" : `一键批准 ${batchable().length} 项`}
                  kind="primary"
                  size="md"
                  onPress={() => void batchApprove()}
                  disabled={busy()}
                  style={{ alignSelf: "flex-start" }}
                />
              </View>
            ) : null}
            {dailyBudget() > 0 ? (
              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  padding: 13,
                  gap: 5,
                }}
              >
                <T style={{ fontSize: 13, fontWeight: 600, color: palette.text }}>
                  {`今日预算剩余 ${formatCost(Math.max(0, dailyBudget() - cost()))}`}
                </T>
                <T style={{ fontSize: 11.5, lineHeight: 18, color: palette.text3 }}>
                  {`已完成 ${completedCount()} 件，成本 ${formatCost(cost())} / ${formatCost(dailyBudget())}。超出预算会先暂停再询问。`}
                </T>
              </View>
            ) : null}
            {!batchable().length && dailyBudget() === 0 ? (
              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  padding: 13,
                  gap: 5,
                }}
              >
                <T style={{ fontSize: 13, fontWeight: 600, color: palette.text }}>
                  今天没有需要立刻处理的事
                </T>
                <T style={{ fontSize: 11.5, lineHeight: 18, color: palette.text3 }}>
                  Agent 会继续在后台推进；超出打断预算的内容会合并进明天的简报。
                </T>
              </View>
            ) : null}
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Icon name="volume-x" size={13} color={palette.text3} />
            <T style={{ flex: 1, fontSize: 11, color: palette.text3 }}>
              {`今天已静默处理 ${summary()?.interruptions_today ?? 0} 次打断；${pending().length} 件等你批准。`}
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
    </View>
  );
}
