import { Scroll, Text, View, signal } from "nsh";
import { Button, Card, EmptyState, ErrorState, LoadingState, Pressable, ScreenHeader, SectionTitle } from "../components/ui";
import { TaskRow } from "../components/TaskRow";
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
import { formatAgo, formatCost, isActiveState, isDoneState, stateColor, stateLabel } from "../lib/labels";
import { fontSize, palette, radius, space } from "../theme";

export function InboxScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onOpenTasks: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const tasks = signal<Task[]>([]);
  const approvals = signal<Approval[]>([]);
  const summary = signal<InboxSummary | null>(null);
  const brief = signal<Brief | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [taskResult, approvalResult, summaryResult, briefResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 80 }),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 30 }),
        props.rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
        props.rpc.call<Brief>("brief.get", {}).catch(() => null),
      ]);
      tasks.set(taskResult.tasks ?? []);
      approvals.set(approvalResult.approvals ?? []);
      summary.set(summaryResult);
      brief.set(briefResult);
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
  const needsDecision = () =>
    tasks().filter((task) => task.state === "waiting_input" || task.state === "blocked");
  const pendingApprovalTasks = () =>
    tasks().filter((task) => task.state === "waiting_approval");
  const completed = () => tasks().filter((task) => isDoneState(task.state)).slice(0, 5);
  const activeCount = () => tasks().filter((task) => isActiveState(task.state)).length;
  const isEmpty = () =>
    !needsDecision().length &&
    !pendingApprovals().length &&
    !pendingApprovalTasks().length &&
    !completed().length;

  return (
    <View testID="inbox-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader
        title="收件箱"
        subtitle={
          summary()
            ? `今日打断 ${summary()!.interruptions_today}/${summary()!.interruption_budget}`
            : "需要你关注的任务与审批"
        }
        right={
          <Button label="刷新" compact onPress={() => void load()} testID="inbox-refresh" />
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.sm }}>
          {brief() ? (
            <Card testID="inbox-brief">
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                  今日简报
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                  {formatAgo(brief()!.generated_at)}
                </Text>
              </View>
              <View style={{ flexDirection: "row", gap: space.md, flexWrap: "wrap" }}>
                <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                  完成 {brief()!.completed}
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                  待决策 {brief()!.pending_decisions}
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                  异常 {brief()!.anomalies}
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                  成本 {formatCost(brief()!.cost_micros)}
                </Text>
              </View>
            </Card>
          ) : null}

          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && loaded() ? (
            <Text testID="inbox-error" style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
              {error()}
            </Text>
          ) : null}

          {loaded() && isEmpty() ? (
            <EmptyState
              title="收件箱是空的"
              detail="没有待决策、待审批或已完成的任务。新建任务后，进展会出现在这里。"
              action={<Button label="查看全部任务" onPress={props.onOpenTasks} testID="inbox-open-tasks" />}
            />
          ) : null}

          {needsDecision().length ? (
            <View testID="inbox-group-decision">
              <SectionTitle title="需要决策" count={needsDecision().length} />
              <View style={{ gap: space.sm }}>
                {needsDecision().slice(0, 5).map((task) => (
                  <TaskRow task={task} onPress={() => props.onOpenTask(task.id)} />
                ))}
              </View>
            </View>
          ) : null}

          {pendingApprovals().length || pendingApprovalTasks().length ? (
            <View testID="inbox-group-approval">
              <SectionTitle
                title="等待审批"
                count={pendingApprovals().length + pendingApprovalTasks().length}
              />
              <View style={{ gap: space.sm }}>
                {pendingApprovals().slice(0, 5).map((approval) => (
                  <Pressable
                    testID={`inbox-approval-${approval.id}`}
                    label={`打开审批任务 ${approval.id}`}
                    onPress={() => props.onOpenTask(approval.task_id)}
                    style={{
                      padding: space.md,
                      borderRadius: radius.md,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface,
                      gap: 4,
                    }}
                  >
                    <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                      {approval.action?.summary || approval.action?.tool || "待审批动作"}
                    </Text>
                    <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                      {stateLabel(approval.risk)} · {formatAgo(approval.requested_at)}
                    </Text>
                  </Pressable>
                ))}
                {pendingApprovalTasks().slice(0, 5).map((task) => (
                  <TaskRow task={task} onPress={() => props.onOpenTask(task.id)} />
                ))}
              </View>
            </View>
          ) : null}

          {completed().length ? (
            <View testID="inbox-group-completed">
              <SectionTitle title="已完成" count={completed().length} />
              <View style={{ gap: space.sm }}>
                {completed().map((task) => (
                  <TaskRow task={task} onPress={() => props.onOpenTask(task.id)} />
                ))}
              </View>
            </View>
          ) : null}

          {loaded() && !isEmpty() ? (
            <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm, marginTop: space.md }}>
              <Text style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                活跃任务 {activeCount()} 个 · 每 3 秒自动刷新
              </Text>
              <Button label="全部任务" compact onPress={props.onOpenTasks} testID="inbox-open-tasks-all" />
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
