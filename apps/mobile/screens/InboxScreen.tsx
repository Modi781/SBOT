import { Scroll, Text, View, signal } from "nsh";
import {
  ApprovalInboxCard,
  AnomalyCard,
  CompletedRow,
  NeedsInputCard,
  QuietHoursBar,
  SilentRow,
} from "../components/InboxCards";
import {
  BrandHeader,
  Button,
  Chip,
  EmptyState,
  ErrorState,
  FilterBar,
  GroupHeader,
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
import type { Approval, ApprovalListResult, InboxSummary, Task, TaskListResult } from "../lib/types";
import { formatAgo, isActiveState, isDoneState } from "../lib/labels";

type Filter = "all" | "decision" | "input" | "silent" | "completed" | "anomaly";

export function InboxScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onOpenApproval: (taskId: string, approvalId: string) => void;
  onOpenTasks: () => void;
  onOpenDevices: () => void;
  onOpenBrief: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const tasks = signal<Task[]>([]);
  const approvals = signal<Approval[]>([]);
  const summary = signal<InboxSummary | null>(null);
  const filter = signal<Filter>("all");
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [taskResult, approvalResult, summaryResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }),
        props.rpc.call<InboxSummary>("inbox.summary", {}),
      ]);
      tasks.set(taskResult.tasks ?? []);
      approvals.set(approvalResult.approvals ?? []);
      summary.set(summaryResult);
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

  const pendingApprovals = () => approvals().filter((approval) => approval.state === "pending");
  const waitingInput = () =>
    tasks().filter((task) => task.state === "waiting_input" || task.state === "blocked");
  const waitingApprovalTasks = () =>
    tasks().filter((task) => task.state === "waiting_approval" && !approvalFor(task.id));
  const paused = () => tasks().filter((task) => task.state === "paused");
  const completed = () => tasks().filter((task) => isDoneState(task.state) && task.state === "done");
  const anomalies = () =>
    tasks().filter((task) => task.state === "failed" || task.state === "rejected");
  const active = () => tasks().filter((task) => isActiveState(task.state)).length;
  const decisionCount = () => pendingApprovals().length + waitingInput().length;

  function approvalFor(taskId: string): Approval | undefined {
    return pendingApprovals().find((approval) => approval.task_id === taskId);
  }

  function taskTitle(taskId: string): string | undefined {
    return tasks().find((task) => task.id === taskId)?.title;
  }

  const show = (group: Filter) => filter() === "all" || filter() === group;
  const hasContent = () =>
    pendingApprovals().length > 0 ||
    waitingInput().length > 0 ||
    waitingApprovalTasks().length > 0 ||
    paused().length > 0 ||
    completed().length > 0 ||
    anomalies().length > 0;

  function filterChips(): { key: Filter; label: string; count?: number }[] {
    return [
      { key: "all", label: "全部" },
      { key: "decision", label: "需决定", count: pendingApprovals().length },
      { key: "input", label: "需补充", count: waitingInput().length },
      { key: "silent", label: "已静默 / 待批准", count: waitingApprovalTasks().length + paused().length },
      { key: "completed", label: "已完成", count: completed().length },
      { key: "anomaly", label: "异常", count: anomalies().length },
    ];
  }

  return (
    <View testID="inbox-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" onDevices={props.onOpenDevices} onBell={props.onOpenBrief} />
      <PageHeader
        title="收件箱"
        subtitle={
          wide
            ? "按「需要你做什么」组织，而不是按会话。"
            : `Agent 在线 · ${active()} 个任务运行中 · ${decisionCount()} 项需要你`
        }
        live={!wide}
        actions={
          <Pressable
            label="刷新收件箱"
            testID="inbox-refresh"
            onPress={() => void load()}
            style={{
              width: wide ? 32 : 40,
              height: wide ? 32 : 40,
              borderRadius: radius.md,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Icon name="refresh" size={wide ? 15 : 18} color={palette.text2} />
          </Pressable>
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 820 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 124,
            gap: wide ? space.sm : space.md,
          }}
        >
          <QuietHoursBar
            interruptions={summary()?.interruptions_today ?? 0}
            budget={summary()?.interruption_budget ?? 5}
            onPress={props.onOpenBrief}
          />

          <FilterBar>
            {filterChips().map((item) => (
              <Chip
                testID={`inbox-filter-${item.key}`}
                label={item.label}
                count={item.count}
                selected={filter() === item.key}
                onPress={() => filter.set(item.key)}
              />
            ))}
          </FilterBar>

          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && loaded() ? (
            <Text testID="inbox-error" style={{ fontSize: smallSize(wide), color: palette.red }}>
              {error()}
            </Text>
          ) : null}

          {loaded() && !hasContent() ? (
            <EmptyState
              title="收件箱是空的"
              detail="没有待决策、待审批或已完成的任务。新建任务后，进展会出现在这里。"
              action={
                <Button label="查看全部任务" onPress={props.onOpenTasks} testID="inbox-open-tasks" />
              }
            />
          ) : null}

          {show("decision") && (pendingApprovals().length > 0 || waitingApprovalTasks().length > 0) ? (
            <View testID="inbox-group-decision">
              <GroupHeader
                title="需要你决定"
                count={pendingApprovals().length + waitingApprovalTasks().length}
              />
              <View style={{ gap: wide ? space.sm : space.md }}>
                {pendingApprovals().map((approval) => (
                  <ApprovalInboxCard
                    approval={approval}
                    taskTitle={taskTitle(approval.task_id)}
                    rpc={props.rpc}
                    onOpen={() => props.onOpenApproval(approval.task_id, approval.id)}
                    onChanged={() => void load()}
                    onAuthRequired={props.onAuthRequired}
                  />
                ))}
                {waitingApprovalTasks().map((task) => (
                  <Pressable
                    testID={`inbox-waiting-approval-${task.id}`}
                    label={`打开任务：${task.title}`}
                    onPress={() => props.onOpenTask(task.id)}
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 10,
                      padding: wide ? space.md : space.lg,
                      borderRadius: wide ? radius.lg : radius.xl,
                      borderWidth: 1,
                      borderColor: color.accentLine,
                      backgroundColor: palette.surface,
                    }}
                  >
                    <Icon name="clock" size={wide ? 15 : 18} color={palette.accent} />
                    <View style={{ flex: 1, gap: 2 }}>
                      <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                        {task.title}
                      </Text>
                      <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                        等待审批 · {formatAgo(task.created_at)}
                      </Text>
                    </View>
                    <Button label="查看" compact kind="quiet" onPress={() => props.onOpenTask(task.id)} />
                  </Pressable>
                ))}
              </View>
            </View>
          ) : null}

          {show("input") && waitingInput().length > 0 ? (
            <View testID="inbox-group-input">
              <GroupHeader title="需要你补充" count={waitingInput().length} />
              <View style={{ gap: wide ? space.sm : space.md }}>
                {waitingInput().map((task) => (
                  <NeedsInputCard task={task} onOpen={() => props.onOpenTask(task.id)} />
                ))}
              </View>
            </View>
          ) : null}

          {show("silent") && (paused().length > 0 || waitingApprovalTasks().length > 0) ? (
            <View testID="inbox-group-silent">
              <GroupHeader
                title="已静默 / 待批准"
                count={paused().length + waitingApprovalTasks().length}
                color={palette.text2}
              />
              <View>
                {paused().map((task) => (
                  <SilentRow
                    icon="clock"
                    title={`${task.title} · 已暂停`}
                    meta={formatAgo(task.created_at)}
                    onPress={() => props.onOpenTask(task.id)}
                  />
                ))}
                {waitingApprovalTasks().map((task) => (
                  <SilentRow
                    icon="inbox"
                    title={task.title}
                    meta="待批准"
                    onPress={() => props.onOpenTask(task.id)}
                  />
                ))}
              </View>
            </View>
          ) : null}

          {show("completed") && completed().length > 0 ? (
            <View testID="inbox-group-completed">
              <GroupHeader
                title="已完成"
                count={completed().length}
                color={palette.text2}
                right={
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                    5 分钟内可撤销
                  </Text>
                }
              />
              <View>
                {completed()
                  .slice(0, 4)
                  .map((task) => (
                    <CompletedRow task={task} onOpen={() => props.onOpenTask(task.id)} />
                  ))}
              </View>
            </View>
          ) : null}

          {show("anomaly") && anomalies().length > 0 ? (
            <View testID="inbox-group-anomaly">
              <GroupHeader title="异常" count={anomalies().length} color={palette.red} />
              <View style={{ gap: space.sm }}>
                {anomalies().map((task) => (
                  <AnomalyCard
                    title={task.title}
                    detail={`任务${task.state === "failed" ? "执行失败" : "被拒绝"} · 需要检查执行日志`}
                    action="查看"
                    onPress={() => props.onOpenTask(task.id)}
                  />
                ))}
              </View>
            </View>
          ) : null}

          {loaded() && hasContent() ? (
            <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, marginTop: space.md }}>
              <Text style={{ flex: 1, fontSize: captionSize(wide), color: palette.text3 }}>
                活跃任务 {active()} 个 · 每 3 秒自动刷新
              </Text>
              <Button label="全部任务" compact onPress={props.onOpenTasks} testID="inbox-open-tasks-all" />
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
