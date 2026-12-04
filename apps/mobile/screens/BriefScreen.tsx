import { Scroll, Text, View, signal } from "nsh";
import {
  Badge,
  BrandHeader,
  Button,
  Card,
  ErrorState,
  Icon,
  LoadingState,
  PageHeader,
  Pressable,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  radius,
  smallSize,
  space,
} from "../components/ui";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Approval, ApprovalListResult, Brief, InboxSummary, Task, TaskListResult } from "../lib/types";
import { formatAgo, formatCost, isDoneState, shortId } from "../lib/labels";

export function BriefScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onOpenApproval: (taskId: string, approvalId: string) => void;
  onOpenTask: (taskId: string) => void;
  onOpenTasks: () => void;
  onAuthRequired: () => void;
}) {
  const brief = signal<Brief | null>(null);
  const summary = signal<InboxSummary | null>(null);
  const approvals = signal<Approval[]>([]);
  const tasks = signal<Task[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [briefResult, summaryResult, approvalResult, taskResult] = await Promise.all([
        props.rpc.call<Brief>("brief.get", {}),
        props.rpc.call<InboxSummary>("inbox.summary", {}),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
      ]);
      brief.set(briefResult);
      summary.set(summaryResult);
      approvals.set(approvalResult.approvals ?? []);
      tasks.set(taskResult.tasks ?? []);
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

  const done = () => tasks().filter((task) => isDoneState(task.state));
  const pending = () => approvals().filter((approval) => approval.state === "pending");
  const dateText = () => {
    const date = new Date();
    const week = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"][date.getDay()];
    return `${date.getMonth() + 1} 月 ${date.getDate()} 日 · ${week}`;
  };

  return (
    <View testID="brief-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" />
      <PageHeader
        title="每日简报"
        subtitle={`${dateText()} · 今天 Agent 帮你处理了 ${done().length + pending().length} 件事`}
        back={props.onBack}
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 720 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 150,
            gap: wide ? space.sm : space.md,
          }}
        >
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}

          {brief() ? (
            <>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 12,
                  padding: wide ? space.md : space.lg,
                  borderRadius: wide ? radius.lg : radius.xl,
                  borderWidth: 1,
                  borderColor: color.accentLine,
                  backgroundColor: color.accentSurface,
                }}
              >
                <Icon name="spark" size={wide ? 22 : 30} color={palette.accent} />
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: wide ? 16 : 20, fontWeight: 600, color: palette.text }}>
                    今天完成了 {brief()!.completed} 件事
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                    {brief()!.pending_decisions} 项待你决定 · 打断 {summary()?.interruptions_today ?? 0} 次
                  </Text>
                </View>
                <Text
                  style={{
                    fontSize: wide ? 34 : 46,
                    fontWeight: 600,
                    color: palette.accent,
                    lineHeight: wide ? 38 : 50,
                  }}
                >
                  {done().length + brief()!.pending_decisions}
                </Text>
              </View>

              <View style={{ marginTop: space.sm }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Text style={{ flex: 1, fontSize: smallSize(wide), fontWeight: 600, color: palette.accent }}>
                    需要你决定 · {pending().length}
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>按风险排序</Text>
                </View>
                <View style={{ gap: space.sm, marginTop: space.sm }}>
                  {pending().map((approval) => (
                    <Pressable
                      testID={`brief-approval-${approval.id}`}
                      label="打开审批"
                      onPress={() => props.onOpenApproval(approval.task_id, approval.id)}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        paddingHorizontal: space.md,
                        paddingVertical: wide ? 10 : 14,
                        borderRadius: wide ? radius.md : radius.lg,
                        borderWidth: 1,
                        borderColor: palette.line,
                        backgroundColor: palette.surface,
                      }}
                    >
                      <View
                        style={{
                          width: 8,
                          height: 8,
                          borderRadius: radius.pill,
                          backgroundColor: palette.accent,
                        }}
                      />
                      <View style={{ flex: 1, gap: 2 }}>
                        <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text, numberOfLines: 1 }}>
                          {approval.action?.summary || approval.action?.tool || "待审批动作"}
                        </Text>
                        <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                          {String(approval.risk)} · {shortId(approval.task_id)} ·{" "}
                          {formatAgo(approval.requested_at)}
                        </Text>
                      </View>
                      <Button label="查看" compact kind="quiet" onPress={() => props.onOpenApproval(approval.task_id, approval.id)} />
                    </Pressable>
                  ))}
                  {pending().length === 0 ? (
                    <Card tone="quiet">
                      <Text style={{ fontSize: smallSize(wide), color: palette.text3 }}>
                        没有待审批动作，今天的执行不需要额外确认。
                      </Text>
                    </Card>
                  ) : null}
                </View>
              </View>

              <View style={{ marginTop: space.sm }}>
                <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text2 }}>
                  已完成 · {done().length}
                </Text>
                <View style={{ marginTop: space.sm }}>
                  {done().slice(0, 6).map((task) => (
                    <Pressable
                      label={`查看回执：${task.title}`}
                      onPress={() => props.onOpenTask(task.id)}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 10,
                        paddingVertical: wide ? 8 : 12,
                        borderBottomWidth: 1,
                        borderBottomColor: palette.lineSoft,
                      }}
                    >
                      <Icon name="check" size={wide ? 13 : 16} color={palette.green} />
                      <View style={{ flex: 1, gap: 1 }}>
                        <Text style={{ fontSize: smallSize(wide), color: palette.text2, numberOfLines: 1 }}>
                          {task.title}
                        </Text>
                        <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                          {formatAgo(task.ended_at || task.created_at)}
                        </Text>
                      </View>
                      <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>回执</Text>
                    </Pressable>
                  ))}
                  {done().length === 0 ? (
                    <Text style={{ fontSize: smallSize(wide), color: palette.text3 }}>
                      今天还没有完成的任务。
                    </Text>
                  ) : null}
                </View>
              </View>

              {brief()!.summary ? (
                <Card tone="quiet">
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>已静默处理</Text>
                  <Text style={{ fontSize: smallSize(wide), lineHeight: smallSize(wide) + 6, color: palette.text2 }}>
                    {brief()!.summary}
                  </Text>
                </Card>
              ) : null}

              <Card>
                <View style={{ flexDirection: "row", alignItems: "center" }}>
                  <Text style={{ flex: 1, fontSize: smallSize(wide), color: palette.text2 }}>今日成本</Text>
                  <Text style={{ fontSize: wide ? 16 : 19, fontWeight: 600, color: palette.accent }}>
                    {formatCost(brief()!.cost_micros)}
                  </Text>
                </View>
                <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                  按任务预算累计 · 异常 {brief()!.anomalies} 项 · 审计可导出
                </Text>
              </Card>
            </>
          ) : null}
        </View>
      </Scroll>

      <View
        style={{
          paddingHorizontal: pagePadding(wide),
          paddingTop: 10,
          paddingBottom: wide ? 12 : "env(safe-area-inset-bottom, 16px)",
          borderTopWidth: 1,
          borderTopColor: palette.line,
          backgroundColor: palette.bg,
          gap: 8,
        }}
      >
        <Button label="查看全部待审批" kind="primary" onPress={props.onOpenTasks} />
        <Button label="稍后提醒" kind="quiet" onPress={props.onBack} />
      </View>
    </View>
  );
}
