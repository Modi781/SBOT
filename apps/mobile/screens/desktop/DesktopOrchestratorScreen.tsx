// 28 · 桌面 · 编排器与 Watchdog — Router/Worker topology from tasks, live
// watchdog incidents and a read-only diagnosis console. Worker actions use
// task.pause / task.send / task.retry; only real RPCs are called.

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  Fact,
  IconButton,
  LoadingState,
  Mono,
  Pressable,
  SectionHeader,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatAgo,
  formatClock,
  formatCount,
  formatDuration,
  stateColor,
  stateLabel,
} from "../../lib/labels";
import { fontSize, palette } from "../../theme";

interface HealthStatus {
  server?: {
    uptime_secs?: number;
    version?: string;
    tls?: boolean;
    tunnel_mode?: string | null;
  };
  providers?: Array<{ role: string; model?: string | null }>;
  metrics?: {
    queue_depth?: number;
    tool_calls?: number;
    model_errors?: number;
  };
  storage?: { data_dir?: string | null };
  warnings?: string[];
}

interface WatchdogAlert {
  run_id?: string;
  task_id?: string;
  action?: string;
  reason?: string;
  at?: string;
}

interface WatchdogStatus {
  running?: boolean;
  last_tick_at?: string | null;
  active_runs?: number;
  alerts?: WatchdogAlert[];
}

interface ControlStatus {
  role?: string;
  controller?: { name?: string } | null;
  viewers?: number;
  stale?: boolean;
}

interface TaskItem {
  id: string;
  title: string;
  state: string;
  created_at?: string;
  ended_at?: string | null;
}

interface TaskListResult {
  tasks: TaskItem[];
}

interface TraceStep {
  at: string;
  kind?: string;
  summary?: string;
  tool?: string | null;
  duration_ms?: number | null;
  tokens?: number | null;
}

interface TraceRun {
  steps?: TraceStep[];
}

interface TaskTraceResult {
  totals?: { tokens?: number; tool_calls?: number; cost_micros?: number };
  runs?: TraceRun[];
}

interface Diagnosis {
  task_id: string;
  state: string;
  generated_by: string;
  model?: string | null;
  summary: string;
  facts: string[];
  suggested_actions: string[];
}

const MAX_WORKERS = 4;

function isToday(timestamp: string | null | undefined): boolean {
  if (!timestamp) return false;
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return false;
  const value = new Date(time);
  const now = new Date();
  return (
    value.getFullYear() === now.getFullYear() &&
    value.getMonth() === now.getMonth() &&
    value.getDate() === now.getDate()
  );
}

/** Short display id for a task-backed worker, e.g. `w-3f2a`. */
function workerId(taskId: string): string {
  const tail = taskId.replace(/[^a-zA-Z0-9]/g, "").slice(-4);
  return tail ? `w-${tail}` : "w-idle";
}

function taskPriority(state: string): number {
  switch (state) {
    case "blocked":
      return 0;
    case "running":
      return 1;
    case "waiting_approval":
      return 2;
    case "waiting_input":
      return 3;
    case "paused":
      return 4;
    case "proposed":
      return 5;
    default:
      return 6;
  }
}

function alertActionLabel(action: string | undefined): string {
  switch (action) {
    case "notify":
      return "已通知";
    case "prompt_run":
      return "已提示运行";
    case "restart_run":
      return "已重启运行";
    case "terminate_run":
      return "已终止运行";
    default:
      return "已介入";
  }
}

function alertActionColor(action: string | undefined): string {
  switch (action) {
    case "prompt_run":
      return palette.blue;
    case "restart_run":
      return palette.green;
    case "terminate_run":
      return palette.red;
    default:
      return palette.accent;
  }
}

function latestStep(trace: TaskTraceResult | null): TraceStep | null {
  if (!trace) return null;
  let best: TraceStep | null = null;
  for (const run of trace.runs ?? []) {
    for (const step of run.steps ?? []) {
      if (!best || Date.parse(step.at) > Date.parse(best.at)) best = step;
    }
  }
  return best;
}

function latestToolStep(trace: TaskTraceResult | null): TraceStep | null {
  if (!trace) return null;
  let best: TraceStep | null = null;
  for (const run of trace.runs ?? []) {
    for (const step of run.steps ?? []) {
      if (!step.tool) continue;
      if (!best || Date.parse(step.at) > Date.parse(best.at)) best = step;
    }
  }
  return best;
}

function totalSteps(trace: TaskTraceResult | null): number {
  if (!trace) return 0;
  let count = 0;
  for (const run of trace.runs ?? []) count += (run.steps ?? []).length;
  return count;
}

function stateTextColor(state: string): string {
  if (state === "blocked") return palette.red;
  return stateColor(state);
}

function QueueStat(props: { value: number; label: string; color: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
      <T style={{ fontSize: 10.5, fontWeight: 600, color: props.color }}>{props.value}</T>
      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>{props.label}</T>
    </View>
  );
}

function RouterNode(props: { model: string; activeRuns: number }) {
  return (
    <View
      style={{
        width: 150,
        height: 70,
        borderRadius: 9,
        borderWidth: 1,
        borderColor: "#4A3A1A",
        backgroundColor: palette.surface2,
        paddingHorizontal: 10,
        paddingVertical: 9,
        gap: 2,
        justifyContent: "center",
      }}
    >
      <Mono style={{ fontSize: fontSize.micro, color: palette.accent }}>router</Mono>
      <T numberOfLines={1} style={{ fontSize: 9.5, fontWeight: 500 }}>Router · 编排器</T>
      <T numberOfLines={1} style={{ fontSize: fontSize.micro, color: palette.text3 }}>
        {props.model || "未配置模型"}
      </T>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <StatusDot color={palette.green} size={5} />
        <T numberOfLines={1} style={{ fontSize: 7, color: palette.green }}>
          {`在线 · ${props.activeRuns} 运行中`}
        </T>
      </View>
    </View>
  );
}

function WorkerNode(props: {
  task: TaskItem | null;
  slot: number;
  selected: boolean;
  onSelect: (taskId: string) => void;
}) {
  const task = props.task;
  const blocked = task?.state === "blocked";
  const color = task ? stateTextColor(task.state) : palette.text3;
  return (
    <Pressable
      label={task ? `选择 Worker ${task.title}` : `Worker ${props.slot + 1} 空闲`}
      onPress={() => {
        if (task) props.onSelect(task.id);
      }}
      style={{
        width: 170,
        height: 72,
        borderRadius: 9,
        borderWidth: 1,
        borderColor: blocked
          ? "#43211E"
          : props.selected
            ? palette.accent
            : palette.line,
        backgroundColor: palette.surface2,
        paddingHorizontal: 10,
        paddingVertical: 8,
        gap: 3,
        justifyContent: "center",
        minHeight: 0,
        minWidth: 0,
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      <Mono numberOfLines={1} style={{ fontSize: 8, color: palette.text3 }}>
        {task ? workerId(task.id) : "w-idle"}
      </Mono>
      <T numberOfLines={1} style={{ fontSize: 9.5, fontWeight: 500 }}>
        {task ? task.title : "空闲 Worker"}
      </T>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <StatusDot color={color} size={5} />
        <T
          numberOfLines={1}
          style={{
            flex: 1,
            fontSize: 7,
            color: blocked ? palette.red : palette.text3,
          }}
        >
          {task ? stateLabel(task.state) : "等待任务"}
        </T>
        {task ? (
          <T style={{ fontSize: 7, color: palette.text3 }}>
            {formatAgo(task.created_at)}
          </T>
        ) : null}
      </View>
    </Pressable>
  );
}

/** Trunk + bus connecting the router to the two worker rows. */
function Connector() {
  return (
    <View style={{ flex: 1, height: 190, minWidth: 48 }}>
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          top: 95,
          height: 1,
          backgroundColor: palette.lineStrong,
        }}
      />
      <View
        style={{
          position: "absolute",
          right: 28,
          top: 46,
          width: 1,
          height: 98,
          backgroundColor: palette.lineStrong,
        }}
      />
      <View
        style={{
          position: "absolute",
          right: 0,
          top: 46,
          width: 28,
          height: 1,
          backgroundColor: palette.lineStrong,
        }}
      />
      <View
        style={{
          position: "absolute",
          right: 0,
          top: 144,
          width: 28,
          height: 1,
          backgroundColor: palette.lineStrong,
        }}
      />
    </View>
  );
}

function TopologyCard(props: {
  routerModel: string;
  activeRuns: number;
  workers: TaskItem[];
  selectedTaskId: string | null;
  onSelect: (taskId: string) => void;
}) {
  const slots: Array<TaskItem | null> = [];
  for (let index = 0; index < MAX_WORKERS; index += 1) {
    slots.push(props.workers[index] ?? null);
  }
  return (
    <View
      style={{
        width: "100%",
        maxWidth: 852,
        height: 190,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
        paddingHorizontal: 22,
        flexDirection: "row",
        alignItems: "center",
        gap: 0,
      }}
    >
      <RouterNode model={props.routerModel} activeRuns={props.activeRuns} />
      <Connector />
      <View style={{ width: 360, height: 170, gap: 26, justifyContent: "center" }}>
        <View style={{ flexDirection: "row", gap: 20 }}>
          <WorkerNode
            task={slots[0]}
            slot={0}
            selected={slots[0]?.id === props.selectedTaskId}
            onSelect={props.onSelect}
          />
          <WorkerNode
            task={slots[1]}
            slot={1}
            selected={slots[1]?.id === props.selectedTaskId}
            onSelect={props.onSelect}
          />
        </View>
        <View style={{ flexDirection: "row", gap: 20 }}>
          <WorkerNode
            task={slots[2]}
            slot={2}
            selected={slots[2]?.id === props.selectedTaskId}
            onSelect={props.onSelect}
          />
          <WorkerNode
            task={slots[3]}
            slot={3}
            selected={slots[3]?.id === props.selectedTaskId}
            onSelect={props.onSelect}
          />
        </View>
      </View>
    </View>
  );
}

function IncidentRow(props: {
  alert: WatchdogAlert;
  taskTitle: string;
  last: boolean;
}) {
  const color = alertActionColor(props.alert.action);
  return (
    <View
      style={{
        height: 44,
        flexDirection: "row",
        alignItems: "center",
        gap: 9,
        paddingHorizontal: 12,
        borderBottomWidth: props.last ? 0 : 1,
        borderBottomColor: palette.line,
      }}
    >
      <StatusDot color={color} size={5} />
      <Mono style={{ width: 40, fontSize: 8, color: palette.text3 }}>
        {formatClock(props.alert.at).slice(0, 5)}
      </Mono>
      <T numberOfLines={1} style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
        {props.alert.reason || alertActionLabel(props.alert.action)}
      </T>
      <T numberOfLines={1} style={{ width: 150, fontSize: 7.5, color: palette.text3 }}>
        {`${props.alert.task_id ? workerId(props.alert.task_id) : "—"} ${props.taskTitle}`}
      </T>
      <T
        numberOfLines={1}
        style={{
          width: 76,
          fontSize: 7.5,
          color,
          textAlign: "right",
        }}
      >
        {alertActionLabel(props.alert.action)}
      </T>
    </View>
  );
}

function NoteLine(props: { text: string; icon?: IconName }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        backgroundColor: palette.surface2,
      }}
    >
      <Icon name={props.icon ?? "info"} size={11} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
        {props.text}
      </T>
    </View>
  );
}

export function DesktopOrchestratorScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const health = signal<HealthStatus | null>(null);
  const watchdog = signal<WatchdogStatus | null>(null);
  const control = signal<ControlStatus | null>(null);
  const tasks = signal<TaskItem[]>([]);
  const trace = signal<TaskTraceResult | null>(null);
  const traceError = signal(false);
  const selectedTaskId = signal<string | null>(null);
  const diagnosis = signal<Diagnosis | null>(null);
  const diagnosing = signal(false);
  const pausing = signal(false);
  const promptText = signal("");
  let inFlight = false;

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行。");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  async function loadTrace(taskId: string) {
    try {
      const result = await props.rpc.call<TaskTraceResult>("task.trace", { task_id: taskId });
      if (selectedTaskId() === taskId) {
        trace.set(result);
        traceError.set(false);
      }
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      if (selectedTaskId() === taskId) {
        trace.set(null);
        traceError.set(true);
      }
    }
  }

  function orderedWorkers(list: TaskItem[]): TaskItem[] {
    const sorted = [...list];
    sorted.sort((left, right) => {
      const byState = taskPriority(left.state) - taskPriority(right.state);
      if (byState !== 0) return byState;
      return Date.parse(right.created_at ?? "") - Date.parse(left.created_at ?? "");
    });
    return sorted.slice(0, MAX_WORKERS);
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [healthResult, watchdogResult, taskResult, controlResult] = await Promise.all([
        props.rpc.call<HealthStatus>("health.status", {}).catch(() => null),
        props.rpc.call<WatchdogStatus>("watchdog.status", {}).catch(() => null),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
        props.rpc.call<ControlStatus>("control.status", {}).catch(() => null),
      ]);
      const list = taskResult.tasks ?? [];
      tasks.set(list);
      health.set(healthResult);
      watchdog.set(watchdogResult);
      control.set(controlResult);

      const visible = orderedWorkers(list);
      let current = selectedTaskId();
      if (!current || !visible.some((task) => task.id === current)) {
        const next = visible[0] ?? null;
        current = next?.id ?? null;
        selectedTaskId.set(current);
        diagnosis.set(null);
        trace.set(null);
      }
      if (current) await loadTrace(current);
      else trace.set(null);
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

  usePolling(load, 15_000);

  function selectTask(taskId: string) {
    if (selectedTaskId() === taskId) return;
    selectedTaskId.set(taskId);
    diagnosis.set(null);
    trace.set(null);
    traceError.set(false);
    actionError.set(null);
    void loadTrace(taskId);
  }

  const workers = () => orderedWorkers(tasks());
  const selectedTask = () => tasks().find((task) => task.id === selectedTaskId()) ?? null;
  const runningTasks = () => tasks().filter((task) => task.state === "running");
  const routerModel = () => {
    const role = (health()?.providers ?? []).find((item) => item.role === "router");
    return role?.model ?? health()?.providers?.find((item) => item.model)?.model ?? "";
  };
  const alerts = () =>
    [...(watchdog()?.alerts ?? [])].sort(
      (left, right) => Date.parse(right.at ?? "") - Date.parse(left.at ?? ""),
    );
  const alertsToday = () => alerts().filter((alert) => isToday(alert.at)).length;
  const taskTitle = (taskId: string | undefined): string => {
    if (!taskId) return "";
    return tasks().find((task) => task.id === taskId)?.title ?? "";
  };
  const queueDepth = () => Number(health()?.metrics?.queue_depth ?? 0);
  const toolCalls = () => Number(health()?.metrics?.tool_calls ?? 0);
  const failedCount = () => tasks().filter((task) => task.state === "failed").length;

  async function runDiagnose() {
    const task = selectedTask();
    if (!task) {
      actionError.set("请先选择一个 Worker 任务，再运行 Watchdog 诊断。");
      return;
    }
    if (diagnosing()) return;
    diagnosing.set(true);
    actionError.set(null);
    try {
      const result = await props.rpc.call<Diagnosis>("watchdog.diagnose", {
        task_id: task.id,
      });
      diagnosis.set(result);
      notice.set(`已生成诊断 · ${result.generated_by === "model" ? "模型解读" : "规则摘要"}`);
    } catch (caught) {
      report(caught);
    } finally {
      diagnosing.set(false);
    }
  }

  async function sendHint() {
    const task = selectedTask();
    const message = promptText().trim();
    if (!task) {
      actionError.set("请先选择一个 Worker 任务。");
      return;
    }
    if (!message) {
      actionError.set("先输入要发给 Worker 的提示内容。");
      return;
    }
    actionError.set(null);
    try {
      await props.rpc.call("task.send", { task_id: task.id, message });
      notice.set(`提示已发送至 ${workerId(task.id)}。`);
      await load();
    } catch (caught) {
      report(caught);
    }
  }

  async function restartWorker() {
    const task = selectedTask();
    if (!task) {
      actionError.set("请先选择一个 Worker 任务。");
      return;
    }
    if (!["failed", "cancelled", "rejected", "blocked"].includes(task.state)) {
      actionError.set("运行中的 Worker 不能手动重启；Watchdog 会在无进展时自动重启。");
      return;
    }
    actionError.set(null);
    try {
      await props.rpc.call("task.retry", { task_id: task.id });
      notice.set("已创建重试任务，可在任务时间线继续跟踪。");
      await load();
    } catch (caught) {
      report(caught);
    }
  }

  function markFailed() {
    actionError.set("daemon 未提供手动标记失败的 RPC；请使用提示、重启或等待 Watchdog 处理。");
  }

  async function pauseAll() {
    const running = runningTasks();
    if (!running.length || pausing()) return;
    pausing.set(true);
    actionError.set(null);
    let paused = 0;
    let failed = 0;
    try {
      for (const task of running) {
        try {
          await props.rpc.call("task.pause", { task_id: task.id });
          paused += 1;
        } catch (caught) {
          if (caught instanceof RpcError && caught.authRequired) {
            props.onAuthRequired();
            return;
          }
          failed += 1;
        }
      }
      await load();
      notice.set(
        failed
          ? `已暂停 ${paused} 个，${failed} 个未能暂停。`
          : `已暂停 ${paused} 个运行中任务。`,
      );
    } finally {
      pausing.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;
  const diagnosisStep = () => latestStep(trace());
  const diagnosisTool = () => latestToolStep(trace());

  function WorkerDetail() {
    const task = selectedTask();
    if (!task) {
      return (
        <EmptyState
          icon="cpu"
          title="没有可查看的 Worker"
          detail="daemon 尚未报告任务。创建任务后，Router 与 Worker 拓扑会显示在这里。"
          compact
        />
      );
    }
    const step = diagnosisStep();
    const tool = diagnosisTool();
    return (
      <View
        style={{
          borderRadius: 10,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
          padding: 12,
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
          <StatusDot color={stateTextColor(task.state)} size={5} />
          <T numberOfLines={1} style={{ flex: 1, fontSize: 13, fontWeight: 600 }}>
            {task.title}
          </T>
          <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
            {workerId(task.id)}
          </Mono>
        </View>
        <Fact label="状态" value={stateLabel(task.state)} />
        <Fact label="心跳" value={step ? formatAgo(step.at) : traceError() ? "轨迹不可用" : "—"} />
        <Fact
          label="上下文"
          value={traceError() ? "—" : `${formatCount(trace()?.totals?.tokens ?? 0)} tokens`}
          mono
        />
        <Fact
          label="最近工具"
          value={
            tool
              ? `${tool.tool}${tool.duration_ms ? ` · ${formatDuration(tool.duration_ms)}` : ""}`
              : "—"
          }
          mono
        />
        <Fact
          label="检查点"
          value={traceError() ? "—" : `${totalSteps(trace())} 步 · 轨迹可回放`}
        />
      </View>
    );
  }

  function DiagnosisPanel() {
    if (!diagnosis()) {
      return (
        <NoteLine text="运行诊断后，Watchdog 会给出卡住原因、证据与下一步建议。" icon="activity" />
      );
    }
    const result = diagnosis()!;
    return (
      <View
        style={{
          borderRadius: 9,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
          padding: 10,
          gap: 6,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
          <Badge
            label={result.generated_by === "model" ? "模型解读" : "规则摘要"}
            color={result.generated_by === "model" ? palette.accent : palette.text2}
            background={result.generated_by === "model" ? palette.accentSoft : palette.surface3}
          />
          <T numberOfLines={1} style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
            {stateLabel(result.state)}
          </T>
        </View>
        <T style={{ fontSize: 8.5, color: palette.text2 }}>{result.summary}</T>
        <View style={{ gap: 3 }}>
          {(result.facts ?? []).slice(0, 4).map((fact) => (
            <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 5 }}>
              <StatusDot color={palette.text3} size={4} />
              <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>{fact}</T>
            </View>
          ))}
        </View>
        <View style={{ gap: 3 }}>
          {(result.suggested_actions ?? []).slice(0, 3).map((action) => (
            <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 5 }}>
              <Icon name="arrow-right" size={9} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 7.5, color: palette.accent }}>{action}</T>
            </View>
          ))}
        </View>
      </View>
    );
  }

  function ActionRow() {
    return (
      <View style={{ flexDirection: "row", gap: 6 }}>
        <Button
          label="提示"
          kind="secondary"
          size="sm"
          style={{ flex: 1 }}
          onPress={() => void sendHint()}
        />
        <Button
          label="重启"
          kind="secondary"
          size="sm"
          style={{ flex: 1 }}
          onPress={() => void restartWorker()}
        />
        <Button
          label="标记失败"
          kind="danger"
          size="sm"
          style={{ flex: 1 }}
          onPress={markFailed}
        />
      </View>
    );
  }

  function ChatBox() {
    return (
      <View
        style={{
          borderRadius: 10,
          borderWidth: 1,
          borderColor: palette.line,
          backgroundColor: palette.surface2,
          padding: 11,
          gap: 8,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
          <Icon name="sparkles" size={13} color={palette.accent} />
          <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>与 Watchdog 对话诊断</T>
          <Icon name="arrow-up" size={13} color={palette.accent} />
        </View>
        <Input
          value={promptText()}
          onChange={(event) => promptText.set(event.value)}
          multiline
          placeholder="这个 Worker 为什么被暂停？下一步建议？"
          style={{
            minHeight: 62,
            backgroundColor: palette.surface2,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 7,
            color: palette.text,
            fontSize: 10,
            paddingHorizontal: 9,
            paddingVertical: 7,
            placeholderColor: palette.text3,
            caretColor: palette.accent,
          }}
        />
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <T numberOfLines={1} style={{ flex: 1, fontSize: 8, color: palette.text3 }}>
            只读取运行轨迹与日志
          </T>
          <Button
            label={diagnosing() ? "诊断中…" : "运行诊断"}
            kind="primary"
            size="sm"
            disabled={diagnosing() || !selectedTask()}
            onPress={() => void runDiagnose()}
          />
        </View>
      </View>
    );
  }

  const diagnosisCard = (
    <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
      <SectionHeader label="Watchdog 诊断" />
      {DiagnosisPanel()}
    </View>
  );
  const incidentRows = alerts().slice(0, 8);

  return (
    <View
      testID="desktop-orchestrator-screen"
      style={{
        flex: 1,
        flexDirection: "row",
        minHeight: 0,
        backgroundColor: palette.bg,
      }}
    >
      <View
        style={{
          flex: 1,
          minWidth: 0,
          paddingHorizontal: 24,
          paddingVertical: 20,
          gap: 12,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <IconButton
            icon="arrow-left"
            label="返回设置"
            size={14}
            onPress={props.onBack}
          />
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
            设置 › 编排器与 Watchdog
          </T>
        </View>

        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <T role="header" style={{ fontSize: 24, fontWeight: 600, letterSpacing: -0.4 }}>
              编排器与 Watchdog
            </T>
            <T numberOfLines={1} style={{ fontSize: 11, color: palette.text2 }}>
              常驻 Router + 隔离 Worker；Watchdog 独立于主循环，发现卡死并恢复。
            </T>
          </View>
          <Button
            label={diagnosing() ? "诊断中…" : "运行诊断"}
            kind="secondary"
            size="sm"
            icon="activity"
            disabled={diagnosing() || !selectedTask()}
            onPress={() => void runDiagnose()}
          />
          <Button
            label="暂停全部"
            kind="primary"
            size="sm"
            icon="pause"
            disabled={pausing() || !runningTasks().length}
            onPress={() => void pauseAll()}
          />
        </View>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} icon="check-check" /> : null}
        {health()?.warnings?.length ? (
          <NoteLine text={`健康检查提示：${health()!.warnings!.join(" · ")}`} icon="triangle-alert" />
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {loading() && !loaded() ? <LoadingState label="正在读取编排器状态…" /> : null}

            {loaded() ? (
              <TopologyCard
                routerModel={routerModel()}
                activeRuns={runningTasks().length}
                workers={workers()}
                selectedTaskId={selectedTaskId()}
                onSelect={selectTask}
              />
            ) : null}

            <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ fontSize: fontSize.label + 0.5, fontWeight: 600, color: palette.text3 }}>
                  Watchdog 事件
                </T>
                <View style={{ flex: 1 }} />
                <T numberOfLines={1} style={{ fontSize: 7.5, color: palette.text3 }}>
                  {`默认 60s 巡检 · 今日 ${alertsToday()} 次介入`}
                </T>
              </View>
              <View
                style={{
                  borderRadius: 9,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  overflow: "hidden",
                }}
              >
                {incidentRows.length ? (
                  incidentRows.map((alert, index) => (
                    <IncidentRow
                      alert={alert}
                      taskTitle={taskTitle(alert.task_id)}
                      last={index === incidentRows.length - 1}
                    />
                  ))
                ) : loaded() ? (
                  <View style={{ padding: 10 }}>
                    <EmptyState
                      icon="shield-check"
                      title="暂无 Watchdog 事件"
                      detail="任务无进展、循环调用或 provider 连续失败时，Watchdog 会在这里记录介入。"
                      compact
                    />
                  </View>
                ) : null}
              </View>
            </View>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                minHeight: 38,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 12,
                flexDirection: "row",
                alignItems: "center",
                gap: 16,
              }}
            >
              <QueueStat value={runningTasks().length} label="运行中" color={palette.green} />
              <QueueStat value={queueDepth()} label="排队" color={palette.accent} />
              <QueueStat value={failedCount()} label="失败" color={palette.text} />
              <QueueStat value={toolCalls()} label="工具调用" color={palette.text} />
              <View style={{ flex: 1 }} />
              <View style={{ alignItems: "flex-end", gap: 1 }}>
                <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
                  {`控制端 ${control()?.role ?? "未知"}${control()?.controller?.name ? ` · ${control()!.controller!.name}` : ""} · ${control()?.viewers ?? 0} 会话`}
                </T>
                <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
                  失败按最近 100 个任务；工具调用为 daemon 启动以来累计
                </T>
              </View>
            </View>

            {!showInspector() ? diagnosisCard : null}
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
          <T
            style={{
              fontSize: fontSize.body,
              fontWeight: 600,
              color: palette.text2,
              letterSpacing: 0.6,
            }}
          >
            {selectedTask() ? `Worker · ${workerId(selectedTask()!.id)}` : "Worker"}
          </T>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 12 }}>
              {WorkerDetail()}
              {ActionRow()}
              {ChatBox()}
              {diagnosis() ? (
                <View style={{ gap: 6 }}>
                  <T style={{ fontSize: 8.5, fontWeight: 600, color: palette.text2 }}>诊断结果</T>
                  {DiagnosisPanel()}
                </View>
              ) : null}
              <View
                style={{
                  borderRadius: 9,
                  borderWidth: 1,
                  borderColor: "#4A3A1A",
                  backgroundColor: palette.accentSoft,
                  padding: 10,
                  flexDirection: "row",
                  alignItems: "flex-start",
                  gap: 7,
                }}
              >
                <Icon name="shield" size={12} color={palette.accent} />
                <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>
                  Watchdog 独立于主循环；发现卡死会提示、重启或终止运行，并写入审计。
                </T>
              </View>
            </View>
          </Scroll>
        </View>
      ) : null}
    </View>
  );
}
