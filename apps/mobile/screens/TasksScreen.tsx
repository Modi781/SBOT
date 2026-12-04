import { Scroll, Text, View, signal } from "nsh";
import {
  BrandHeader,
  Button,
  Chip,
  EmptyState,
  ErrorState,
  FilterBar,
  Icon,
  LoadingState,
  PageHeader,
  Pressable,
  StatCard,
  bodySize,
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
import type { Approval, ApprovalListResult, Task, TaskListResult } from "../lib/types";
import { formatAgo, isDoneState, shortId, stateColor, stateLabel } from "../lib/labels";

type Filter = "all" | "active" | "approval" | "input" | "done";

function actionLabel(task: Task): string {
  switch (task.state) {
    case "running":
      return "接管";
    case "waiting_approval":
      return "去审批";
    case "waiting_input":
    case "blocked":
      return "回答";
    case "paused":
      return "恢复";
    case "done":
      return "查看回执";
    default:
      return "查看";
  }
}

function TaskCard(props: {
  task: Task;
  onPress: () => void;
  onApprove?: () => void;
  testID?: string;
}) {
  const wide = isWide();
  const accent =
    props.task.state === "running"
      ? palette.green
      : props.task.state === "waiting_approval" || props.task.state === "waiting_input"
        ? palette.accent
        : props.task.state === "failed" || props.task.state === "rejected"
          ? palette.red
          : palette.text3;
  return (
    <View
      testID={props.testID ?? `task-row-${props.task.id}`}
      style={{
        borderRadius: wide ? radius.lg : radius.xl,
        borderWidth: 1,
        borderColor:
          props.task.state === "waiting_approval" || props.task.state === "waiting_input"
            ? color.accentLine
            : palette.line,
        backgroundColor: palette.surface,
        padding: wide ? space.md : space.lg,
        gap: wide ? 6 : 9,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
        <View
          style={{
            width: wide ? 6 : 8,
            height: wide ? 6 : 8,
            borderRadius: radius.pill,
            backgroundColor: accent,
          }}
        />
        <Text
          style={{
            flex: 1,
            fontSize: wide ? 14 : 17,
            lineHeight: wide ? 19 : 23,
            fontWeight: 600,
            color: palette.text,
            numberOfLines: 2,
          }}
        >
          {props.task.title}
        </Text>
        <Button
          label={actionLabel(props.task)}
          compact
          kind={
            props.task.state === "waiting_approval" || props.task.state === "running"
              ? "primary"
              : "quiet"
          }
          onPress={
            props.task.state === "waiting_approval" && props.onApprove
              ? props.onApprove
              : props.onPress
          }
          testID={`task-action-${props.task.id}`}
        />
      </View>
      <Text
        style={{
          fontSize: smallSize(wide),
          color: palette.text2,
          numberOfLines: 2,
          paddingLeft: wide ? 15 : 17,
        }}
      >
        {stateLabel(props.task.state)} · {formatAgo(props.task.created_at)} ·{" "}
        {shortId(props.task.id)}
      </Text>
      {props.task.mandate?.goal ? (
        <Text
          style={{
            fontSize: captionSize(wide),
            color: palette.text3,
            paddingLeft: wide ? 15 : 17,
            numberOfLines: 2,
          }}
        >
          {String(props.task.mandate.goal)}
        </Text>
      ) : null}
    </View>
  );
}

export function TasksScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onOpenApproval: (taskId: string, approvalId: string) => void;
  onNewTask: () => void;
  onOpenDevices: () => void;
  onAuthRequired: () => void;
}) {
  const tasks = signal<Task[]>([]);
  const approvals = signal<Approval[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const refreshing = signal(false);
  const error = signal<string | null>(null);
  const filter = signal<Filter>("all");
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    refreshing.set(true);
    try {
      const [result, approvalResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }),
      ]);
      tasks.set(result.tasks ?? []);
      approvals.set(approvalResult.approvals ?? []);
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
      refreshing.set(false);
    }
  }

  usePolling(load);

  const running = () => tasks().filter((task) => task.state === "running").length;
  const awaiting = () =>
    tasks().filter((task) => task.state === "waiting_approval" || task.state === "waiting_input").length;
  const completedToday = () => {
    const today = new Date().toDateString();
    return tasks().filter((task) => {
      if (!isDoneState(task.state)) return false;
      const stamp = task.ended_at || task.created_at;
      return stamp ? new Date(stamp).toDateString() === today : false;
    }).length;
  };

  const visible = () => {
    const all = tasks();
    switch (filter()) {
      case "active":
        return all.filter((task) => task.state === "running");
      case "approval":
        return all.filter((task) => task.state === "waiting_approval");
      case "input":
        return all.filter((task) => task.state === "waiting_input" || task.state === "blocked");
      case "done":
        return all.filter((task) => isDoneState(task.state));
      default:
        return all;
    }
  };

  function filterChips(): { key: Filter; label: string; count: number }[] {
    return [
      { key: "all", label: "全部", count: tasks().length },
      { key: "active", label: "运行中", count: tasks().filter((task) => task.state === "running").length },
      { key: "approval", label: "待审批", count: tasks().filter((task) => task.state === "waiting_approval").length },
      { key: "done", label: "已完成", count: tasks().filter((task) => isDoneState(task.state)).length },
    ];
  }

  return (
    <View testID="tasks-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" onDevices={props.onOpenDevices} onBell={props.onNewTask} />
      <PageHeader
        title="任务"
        subtitle={`${running()} 运行中 · ${awaiting()} 待处理 · 今日完成 ${completedToday()}`}
        live={!wide}
        actions={
          <Button
            label="新建"
            compact
            kind="primary"
            onPress={props.onNewTask}
            testID="tasks-new"
          />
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
          <View style={{ flexDirection: "row", gap: space.sm }}>
            <StatCard value={running()} label="运行中" tone={palette.green} />
            <StatCard value={awaiting()} label="待审批" tone={palette.accent} />
            <StatCard value={completedToday()} label="今日完成" />
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <View style={{ flex: 1, minWidth: 0 }}>
              <FilterBar>
                {filterChips().map((item) => (
                  <Chip
                    testID={`tasks-filter-${item.key}`}
                    label={item.label}
                    count={item.count}
                    selected={filter() === item.key}
                    onPress={() => filter.set(item.key)}
                  />
                ))}
              </FilterBar>
            </View>
            <Pressable
              label="刷新任务"
              testID="tasks-refresh"
              onPress={() => void load()}
              style={{ width: 32, height: 32, alignItems: "center", justifyContent: "center" }}
            >
              <Icon name="refresh" size={15} color={palette.text3} />
            </Pressable>
          </View>

          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && loaded() ? (
            <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{error()}</Text>
          ) : null}

          {loaded() && visible().length === 0 ? (
            <EmptyState
              title={filter() === "all" ? "还没有任务" : "没有符合条件的任务"}
              detail={
                filter() === "all"
                  ? "创建一个任务，SBOT 会在执行前向你确认高风险动作。"
                  : "切换筛选条件，或新建一个任务。"
              }
              action={<Button label="新建任务" onPress={props.onNewTask} testID="tasks-empty-new" />}
            />
          ) : null}

          {visible().length > 0 ? (
            <View style={{ gap: wide ? space.sm : space.md }}>
              {visible().map((task) => {
                const approval = approvals().find(
                  (item) => item.task_id === task.id && item.state === "pending",
                );
                return (
                  <TaskCard
                    task={task}
                    onPress={() => props.onOpenTask(task.id)}
                    onApprove={
                      approval
                        ? () => props.onOpenApproval(task.id, approval.id)
                        : undefined
                    }
                    testID={`tasks-row-${task.id}`}
                  />
                );
              })}
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
