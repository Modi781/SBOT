// 17 · 手机 · 任务 — the task list filtered by what the user can do next.
// Filtering is local over one `task.list` snapshot so switching chips is instant.

import { Scroll, View, signal } from "nsh";
import {
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  StatusDot,
  T,
} from "../components/design";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, formatCost, isDoneState, stateColor, stateLabel } from "../lib/labels";
import type { Task, TaskListResult } from "../lib/types";
import { palette } from "../theme";

type Filter = "all" | "running" | "pending" | "done";

/** Optional enrichment: older daemons omit cost and progress. */
type TaskItem = Task & { cost_micros?: number; progress?: number };

type ActionTone = "primary" | "outline" | "receipt";

const filters: { key: Filter; label: string }[] = [
  { key: "all", label: "全部" },
  { key: "running", label: "运行中" },
  { key: "pending", label: "待审批" },
  { key: "done", label: "已完成" },
];

function isRunning(state: string): boolean {
  return state === "running";
}

function isPending(state: string): boolean {
  return state === "waiting_approval";
}

function isAttention(state: string): boolean {
  return state === "waiting_approval" || state === "waiting_input";
}

function isToday(timestamp: string | null | undefined): boolean {
  if (!timestamp) return false;
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return false;
  const date = new Date(time);
  const now = new Date();
  return (
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  );
}

/** Normalise a 0..1 or 0..100 progress value; null when the daemon has none. */
function progressRatio(value: number | undefined): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  const ratio = value > 1 ? value / 100 : value;
  return Math.max(0, Math.min(1, ratio));
}

function actionFor(state: string): { label: string; tone: ActionTone } {
  switch (state) {
    case "waiting_approval":
      return { label: "去审批", tone: "primary" };
    case "waiting_input":
      return { label: "回答", tone: "outline" };
    case "running":
      return { label: "接管", tone: "primary" };
    case "done":
      return { label: "查看回执", tone: "receipt" };
    default:
      return { label: "查看", tone: "outline" };
  }
}

function actionColors(tone: ActionTone): { background: string; color: string } {
  switch (tone) {
    case "primary":
      return { background: palette.accent, color: palette.accentInk };
    case "receipt":
      return { background: palette.surface3, color: palette.accent };
    default:
      return { background: "transparent", color: palette.text2 };
  }
}

/** Running tasks keep the design's 60% placeholder when no real progress is reported. */
function taskPercent(task: TaskItem): number {
  return progressRatio(task.progress) ?? 0.6;
}

function taskMeta(task: TaskItem): string {
  const parts = [stateLabel(task.state), formatAgo(task.ended_at ?? task.created_at)];
  if (typeof task.cost_micros === "number") parts.push(formatCost(task.cost_micros));
  return parts.join(" · ");
}

function ActionChip(props: { state: string }) {
  return (
    <View
      style={{
        paddingHorizontal: 9,
        paddingVertical: 4,
        borderRadius: 5,
        backgroundColor: actionColors(actionFor(props.state).tone).background,
        borderWidth: actionFor(props.state).tone === "outline" ? 1 : 0,
        borderColor: palette.lineStrong,
      }}
    >
      <T
        style={{
          fontSize: 8.5,
          fontWeight: 600,
          color: actionColors(actionFor(props.state).tone).color,
        }}
      >
        {actionFor(props.state).label}
      </T>
    </View>
  );
}

function StatCard(props: { value: number; label: string; color: string }) {
  return (
    <View
      style={{
        flex: 1,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingVertical: 8,
        paddingHorizontal: 10,
        gap: 1,
      }}
    >
      <T style={{ fontSize: 17, fontWeight: 600, color: props.color }}>{String(props.value)}</T>
      <T style={{ fontSize: 8, color: palette.text3 }}>{props.label}</T>
    </View>
  );
}

function FilterChip(props: {
  label: string;
  count: number;
  active: boolean;
  testID: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      testID={props.testID}
      label={`筛选：${props.label}`}
      selected={props.active}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        paddingHorizontal: 8,
        paddingVertical: 4,
        borderRadius: 5,
        borderWidth: 1,
        borderColor: props.active ? palette.lineStrong : palette.line,
        backgroundColor: props.active ? palette.surface3 : "transparent",
      }}
    >
      <T
        style={{
          fontSize: 8.5,
          fontWeight: props.active ? 600 : 400,
          color: props.active ? palette.text : palette.text3,
        }}
      >
        {`${props.label} ${props.count}`}
      </T>
    </Pressable>
  );
}

function TaskCard(props: { task: TaskItem; onPress: () => void; onReceipt: () => void }) {
  return (
    <Pressable
      testID={`tasks-card-${props.task.id}`}
      label={props.task.title}
      // A finished task opens its receipt; running and waiting tasks open the
      // takeover page. The action chip is the same promise as the row.
      onPress={() => (isDoneState(props.task.state) ? props.onReceipt() : props.onPress())}
      style={{
        minHeight: 0,
        minWidth: 0,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: isAttention(props.task.state) ? "#4A3A1A" : palette.line,
        borderRadius: 11,
        paddingVertical: 10,
        paddingHorizontal: 11,
        gap: 6,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <StatusDot color={stateColor(props.task.state)} size={5} />
        <T
          style={{
            flex: 1,
            numberOfLines: 1,
            fontSize: 11.5,
            fontWeight: 600,
            color: isDoneState(props.task.state) ? palette.text2 : palette.text,
          }}
        >
          {props.task.title}
        </T>
        <ActionChip state={props.task.state} />
      </View>
      <T style={{ fontSize: 8.5, numberOfLines: 1, color: palette.text3 }}>
        {taskMeta(props.task)}
      </T>
      {isRunning(props.task.state) ? (
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <ProgressBar
            value={taskPercent(props.task)}
            height={4}
            color={palette.accent}
            style={{ flex: 1 }}
          />
          <Mono style={{ fontSize: 7.5, color: palette.accent }}>
            {`${Math.round(taskPercent(props.task) * 100)}%`}
          </Mono>
        </View>
      ) : null}
    </Pressable>
  );
}

export function TasksScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onOpenReceipt: (taskId: string) => void;
  onNewTask: () => void;
  onAuthRequired: () => void;
}) {
  const tasks = signal<TaskItem[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const filter = signal<Filter>("all");
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const result = await props.rpc.call<TaskListResult>("task.list", { limit: 80 });
      tasks.set(result.tasks ?? []);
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

  const running = () => tasks().filter((task) => isRunning(task.state));
  const pending = () => tasks().filter((task) => isPending(task.state));
  const todayDone = () =>
    tasks().filter(
      (task) => task.state === "done" && isToday(task.ended_at ?? task.created_at),
    );

  const visible = () => {
    switch (filter()) {
      case "running":
        return running();
      case "pending":
        return pending();
      case "done":
        return tasks().filter((task) => isDoneState(task.state));
      default:
        return tasks();
    }
  };

  const countFor = (key: Filter): number => {
    switch (key) {
      case "running":
        return running().length;
      case "pending":
        return pending().length;
      case "done":
        return tasks().filter((task) => isDoneState(task.state)).length;
      default:
        return tasks().length;
    }
  };

  return (
    <View testID="tasks-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader device="MacBook Pro" />
      <MobileTitle
        title="任务"
        meta={`${running().length} 运行中 · ${pending().length} 待审批 · 今日完成 ${todayDone().length}`}
        metaTone="green"
      />
      {loaded() && visible().length > 0 ? (
        <View style={{ paddingHorizontal: 20, paddingTop: 8, flexDirection: "row", justifyContent: "flex-end" }}>
          <Button
            label="新建任务"
            kind="secondary"
            size="sm"
            onPress={props.onNewTask}
            testID="tasks-new"
          />
        </View>
      ) : null}
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 14, paddingBottom: 12, gap: 10 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          {loaded() ? (
            <View style={{ flexDirection: "row", gap: 6 }}>
              <StatCard value={running().length} label="运行中" color={palette.green} />
              <StatCard value={pending().length} label="待审批" color={palette.accent} />
              <StatCard value={todayDone().length} label="今日完成" color={palette.text2} />
            </View>
          ) : null}

          {loaded() ? (
            <View style={{ flexDirection: "row", gap: 5 }}>
              {filters.map((item) => (
                <FilterChip
                  label={item.label}
                  count={countFor(item.key)}
                  active={filter() === item.key}
                  testID={`tasks-filter-${item.key}`}
                  onPress={() => filter.set(item.key)}
                />
              ))}
            </View>
          ) : null}

          {loaded() && !error() && visible().length === 0 ? (
            <EmptyState
              icon="list-checks"
              title={filter() === "all" ? "还没有任务" : "没有符合条件的任务"}
              detail={
                filter() === "all"
                  ? "创建一个任务，SBOT 会在执行高风险动作前向你确认。"
                  : "切换筛选条件，或新建一个任务。"
              }
              action={
                filter() === "all" ? (
                  <Button
                    label="新建任务"
                    kind="primary"
                    onPress={props.onNewTask}
                    testID="tasks-empty-new"
                  />
                ) : undefined
              }
            />
          ) : null}

          {visible().length > 0 ? (
            <View style={{ gap: 8 }}>
              {visible().map((task) => (
                <TaskCard
                  task={task}
                  onPress={() => props.onOpenTask(task.id)}
                  onReceipt={() => props.onOpenReceipt(task.id)}
                />
              ))}
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
