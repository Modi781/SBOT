// 02 · 桌面 · 任务时间线 — one live task rendered from its durable trace:
// execution steps, tool calls, streamed output, approvals and deliverables.
// The inspector carries the receipt/context and the stop action.

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize, type JSX } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  Chip,
  Divider,
  EmptyState,
  ErrorBanner,
  Fact,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  RiskBadge,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatAgo,
  formatCost,
  formatCount,
  formatDuration,
  formatExpiry,
  shortId,
  stateColor,
  stateLabel,
} from "../../lib/labels";
import type {
  Approval,
  ApprovalRespondResult,
  EventEnvelope,
  Receipt,
  Task,
  TaskListResult,
} from "../../lib/types";
import { displayFamily, palette } from "../../theme";

/** Task plus the routing fields the daemon serializes on the Task entity. */
type TaskRecord = Task & {
  thread_id?: string | null;
  device_id?: string | null;
  project_id?: string | null;
  policy_version?: number;
};

interface RunRecord {
  id: string;
  state: string;
  model?: string | null;
  started_at?: string;
  ended_at?: string | null;
}

interface ArtifactRecord {
  id: string;
  task_id?: string;
  kind: string;
  uri?: string;
  name?: string;
  metadata?: Record<string, unknown>;
  created_at?: string;
}

interface TaskDetail {
  task: TaskRecord;
  runs: RunRecord[];
  artifacts: ArtifactRecord[];
  approvals: Approval[];
  receipt?: Receipt | null;
  events: EventEnvelope[];
}

interface TraceTotals {
  cost_micros: number;
  tokens: number;
  tool_calls: number;
  approvals: number;
  approval_wait_ms: number;
}

interface TraceStep {
  at: string;
  kind: string;
  summary: string;
  tool?: string;
  risk?: string;
  policy_rule_id?: string;
  approval_id?: string;
  decided_by?: string;
  status?: string;
  duration_ms?: number;
  cost_micros?: number;
  tokens?: number;
}

interface TraceRun {
  run_id: string;
  state: string;
  model?: string;
  started_at: string;
  ended_at?: string;
  duration_ms?: number;
  steps: TraceStep[];
  totals: TraceTotals;
}

interface TaskTraceResult {
  task_id: string;
  state: string;
  why: string;
  runs: TraceRun[];
  totals: TraceTotals;
}

interface ProjectRecord {
  id: string;
  name: string;
  goal?: string | null;
  status?: string;
}

interface ProjectListResult {
  projects: ProjectRecord[];
}

interface ContextSource {
  kind: string;
  uri: string;
  label?: string | null;
}

interface ContextPack {
  id: string;
  task_id?: string | null;
  name?: string | null;
  sources: ContextSource[];
  state: string;
  created_at?: string;
}

interface ContextPackListResult {
  context_packs: ContextPack[];
}

interface CostBudgetStatus {
  daily_micros?: number | null;
  monthly_micros?: number | null;
  today_micros?: number;
  month_micros?: number;
  today_percent?: number | null;
  month_percent?: number | null;
}

interface CostBudgetResult {
  status: CostBudgetStatus;
}

function errorText(caught: unknown): string {
  return caught instanceof Error ? caught.message : String(caught);
}

function fileName(uri: string): string {
  const clean = uri.split(/[?#]/)[0] ?? uri;
  const parts = clean.split(/[\\/]/);
  return parts[parts.length - 1] || uri;
}

function stepColor(kind: string, status: string | undefined, risk: string | undefined): string {
  if (status === "failed" || kind === "error") return palette.red;
  if (status === "ok" || status === "reported" || status === "done" || status === "completed") {
    return palette.green;
  }
  if (kind === "tool" && status === "started") return palette.accent;
  if (kind === "approval") return risk === "R3" || risk === "R4" ? palette.red : palette.accent;
  return palette.accent;
}

function stepStateLabel(step: TraceStep): string {
  if (step.status) {
    if (step.status === "ok") return "完成";
    if (step.status === "started") return "进行中";
    if (step.status === "failed") return "失败";
    if (step.status === "reported") return "已汇报";
    return stateLabel(step.status);
  }
  switch (step.kind) {
    case "model":
      return "输出";
    case "report":
      return "已汇报";
    case "tool":
      return "工具";
    default:
      return "记录";
  }
}

function MetaChip(props: { label: string; mono?: boolean }) {
  return (
    <View
      style={{
        height: 18,
        flexDirection: "row",
        alignItems: "center",
        paddingHorizontal: 7,
        borderRadius: 5,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
      }}
    >
      {props.mono ? (
        <Mono style={{ fontSize: 10, color: palette.text2 }} numberOfLines={1}>
          {props.label}
        </Mono>
      ) : (
        <T style={{ fontSize: 10, color: palette.text2 }} numberOfLines={1}>
          {props.label}
        </T>
      )}
    </View>
  );
}

function Rail(props: { color: string; first?: boolean; last?: boolean }) {
  return (
    <View style={{ width: 20, alignItems: "center", flexShrink: 0 }}>
      <View
        style={{
          width: 1,
          height: 12,
          backgroundColor: props.first ? "transparent" : palette.line,
        }}
      />
      <View
        style={{
          width: 9,
          height: 9,
          borderRadius: 5,
          backgroundColor: props.color,
          borderWidth: props.color === palette.surface3 ? 1 : 0,
          borderColor: palette.lineStrong,
        }}
      />
      <View
        style={{
          width: 1,
          flex: 1,
          minHeight: 12,
          backgroundColor: props.last ? "transparent" : palette.line,
        }}
      />
    </View>
  );
}

function TimelineRow(props: {
  color: string;
  first?: boolean;
  last?: boolean;
  children?: JSX.Element;
}) {
  return (
    <View style={{ flexDirection: "row", gap: 12 }}>
      <Rail color={props.color} first={props.first} last={props.last} />
      <View style={{ flex: 1, minWidth: 0, paddingBottom: 10 }}>{props.children}</View>
    </View>
  );
}

function PlanCard(props: { goal: string; steps: TraceStep[] }) {
  const visible = props.steps.slice(0, 4);
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 10,
        paddingVertical: 10,
        paddingHorizontal: 12,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Icon name="list-checks" size={13} color={palette.accent} />
        <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }} numberOfLines={1}>
          {`已记录 ${props.steps.length} 个执行步骤 · 按时间推进`}
        </T>
        <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
          {`最近 ${visible.length} / ${props.steps.length}`}
        </T>
      </View>
      {props.goal ? (
        <T style={{ fontSize: 10.5, color: palette.text2 }} numberOfLines={2}>
          {props.goal}
        </T>
      ) : null}
      {visible.length ? (
        <View style={{ gap: 6 }}>
          {visible.map((step, index) => (
            <View
              style={{ flexDirection: "row", alignItems: "center", gap: 8 }}
            >
              <View
                style={{
                  width: 6,
                  height: 6,
                  borderRadius: 3,
                  backgroundColor: stepColor(step.kind, step.status, step.risk),
                }}
              />
              <T style={{ flex: 1, fontSize: 10.5 }} numberOfLines={1}>
                {step.summary}
              </T>
              <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
                {stepStateLabel(step)}
              </T>
            </View>
          ))}
        </View>
      ) : (
        <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={2}>
          任务已创建，等待第一段执行事件。
        </T>
      )}
    </View>
  );
}

function ToolGroup(props: { tools: TraceStep[]; cost: number }) {
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 10,
        overflow: "hidden",
      }}
    >
      <View
        style={{
          height: 34,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 12,
          borderBottomWidth: 1,
          borderBottomColor: palette.line,
        }}
      >
        <Icon name="terminal" size={13} color={palette.text3} />
        <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600, color: palette.text2 }} numberOfLines={1}>
          {`工具调用 · ${props.tools.length} 次`}
        </T>
        <Mono style={{ fontSize: 9, color: palette.text3 }}>{formatCost(props.cost)}</Mono>
      </View>
      {props.tools.map((step, index) => (
        <View
          style={{
            height: 29,
            flexDirection: "row",
            alignItems: "center",
            gap: 9,
            paddingHorizontal: 11,
            borderBottomWidth: index < props.tools.length - 1 ? 1 : 0,
            borderBottomColor: palette.line,
          }}
        >
          <Icon name={step.status === "failed" ? "circle-x" : "check"} size={11} color={step.status === "failed" ? palette.red : palette.green} />
          <Mono style={{ width: 136, fontSize: 10, color: palette.text2 }} numberOfLines={1}>
            {step.tool ?? "tool"}
          </Mono>
          <T style={{ flex: 1, fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
            {step.summary}
          </T>
          <Mono style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
            {step.duration_ms === undefined ? stepStateLabel(step) : formatDuration(step.duration_ms)}
          </Mono>
        </View>
      ))}
    </View>
  );
}

function StreamCard(props: { text: string; tokens: number; active: boolean; at?: string }) {
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: "#4A3A1A",
        borderRadius: 10,
        padding: 12,
        gap: 7,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Icon name="pen-line" size={13} color={palette.accent} />
        <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }} numberOfLines={1}>
          模型输出 · 当前结论
        </T>
        <Mono style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
          {`${props.active ? "streaming" : "output"} · ${formatCount(props.tokens)} tok`}
        </Mono>
      </View>
      <T style={{ fontSize: 11, color: palette.text2, lineHeight: 18 }} numberOfLines={8}>
        {props.text}
      </T>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <T style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
          推理过程默认折叠 · 仅展示可核对的输出
        </T>
        <Mono style={{ fontSize: 9.5, color: palette.text3 }}>{props.at ? formatAgo(props.at) : "—"}</Mono>
      </View>
    </View>
  );
}

function ApprovalCard(props: {
  approval: Approval;
  busy: boolean;
  onApprove: () => void;
  onReject: () => void;
}) {
  const approval = props.approval;
  const risk = String(approval.risk ?? "R2");
  const high = risk === "R3" || risk === "R4";
  const summary = approval.action?.summary || approval.action?.tool || "外部副作用动作";
  return (
    <View
      style={{
        backgroundColor: palette.accentSoft,
        borderWidth: 1,
        borderColor: "#4A3A1A",
        borderRadius: 10,
        padding: 11,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Icon name="shield" size={13} color={palette.accent} />
        <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }} numberOfLines={1}>
          {`需要确认：${summary}`}
        </T>
        <RiskBadge risk={risk} />
        <Mono style={{ fontSize: 9, color: palette.red }} numberOfLines={1}>
          {formatExpiry(approval.expires_at)}
        </Mono>
      </View>
      <T style={{ fontSize: 10.5, color: palette.text2 }} numberOfLines={2}>
        {approval.action?.impact || approval.action?.preview || "执行前需要你确认这项外部副作用。"}
      </T>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <Mono style={{ flex: 1, fontSize: 9, color: palette.text3 }} numberOfLines={1}>
          {`${approval.id} · ${high ? "需 6 位确认码" : "桌面端可直接确认"}`}
        </Mono>
        <View style={{ flexDirection: "row", gap: 6 }}>
          <Button
            label={high ? "需手机确认" : "批准"}
            kind="primary"
            size="sm"
            disabled={high || props.busy}
            onPress={props.onApprove}
            style={{ height: 23, minHeight: 23, paddingHorizontal: 10 }}
          />
          <Button
            label="拒绝"
            kind="secondary"
            size="sm"
            disabled={props.busy}
            onPress={props.onReject}
            style={{ height: 23, minHeight: 23, paddingHorizontal: 10 }}
          />
        </View>
      </View>
    </View>
  );
}

function DeliverableCard(props: {
  artifact: ArtifactRecord;
  onOpen: () => void;
}) {
  const title =
    typeof props.artifact.metadata?.name === "string"
      ? String(props.artifact.metadata.name)
      : props.artifact.name || fileName(props.artifact.uri ?? "");
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 10,
        padding: 11,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
      }}
    >
      <View
        style={{
          width: 32,
          height: 32,
          borderRadius: 8,
          backgroundColor: palette.greenSoft,
          borderWidth: 1,
          borderColor: "#1D3A2C",
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="file-text" size={15} color={palette.green} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <T style={{ fontSize: 11.5, fontWeight: 600 }} numberOfLines={1}>
          {title}
        </T>
        <T style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
          {`${props.artifact.kind} · ${formatAgo(props.artifact.created_at)} · ${shortId(props.artifact.id)}`}
        </T>
      </View>
      <Badge label="交付物" color={palette.green} background={palette.greenSoft} />
      <Button
        label="打开"
        kind="secondary"
        size="sm"
        onPress={props.onOpen}
        style={{ height: 23, minHeight: 23, paddingHorizontal: 10 }}
      />
    </View>
  );
}

function InspectorTab(props: { label: string; active: boolean; onPress: () => void }) {
  return (
    <Pressable
      label={props.label}
      selected={props.active}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        flex: 1,
        height: 24,
        alignItems: "center",
        justifyContent: "center",
        borderRadius: 5,
        backgroundColor: props.active ? palette.surface3 : "transparent",
      }}
    >
      <T style={{ fontSize: 10, fontWeight: props.active ? 600 : 400, color: props.active ? palette.text : palette.text3 }}>
        {props.label}
      </T>
    </Pressable>
  );
}

export function DesktopTasksScreen(props: {
  rpc: RpcClient;
  initialTaskId?: string | null;
  onOpenTask: (id: string) => void;
  onNewTask: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const tasks = signal<TaskRecord[]>([]);
  const detail = signal<TaskDetail | null>(null);
  const trace = signal<TaskTraceResult | null>(null);
  const projects = signal<ProjectRecord[]>([]);
  const contextPacks = signal<ContextPack[]>([]);
  const budget = signal<CostBudgetStatus | null>(null);
  const selectedId = signal<string | null>(null);
  const taskFilter = signal<"all" | "active" | "waiting" | "done">("all");
  const tab = signal<"receipt" | "context">("receipt");
  const message = signal("");
  const busy = signal(false);
  const stopArmed = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const list = await props.rpc.call<TaskListResult>("task.list", { limit: 100 });
      tasks.set(list.tasks ?? []);
      const all = list.tasks ?? [];
      const preferred = props.initialTaskId
        ? all.find((task) => task.id === props.initialTaskId)
        : undefined;
      const running = all.filter((task) => task.state === "running");
      const target =
        preferred ??
        running.find((task) => task.id === selectedId()) ??
        running[0] ??
        all.find((task) => task.id === selectedId()) ??
        all[0];
      if (!target) {
        selectedId.set(null);
        detail.set(null);
        trace.set(null);
        error.set(null);
        loaded.set(true);
        return;
      }
      if (selectedId() !== target.id) {
        selectedId.set(target.id);
        detail.set(null);
        trace.set(null);
      }
      const [detailResult, traceResult, projectResult, budgetResult, packResult] =
        await Promise.all([
          props.rpc.call<TaskDetail>("task.get", { task_id: target.id }),
          props.rpc.call<TaskTraceResult>("task.trace", { task_id: target.id }),
          props.rpc.call<ProjectListResult>("projects.list", { limit: 50 }).catch(() => null),
          props.rpc.call<CostBudgetResult>("cost.budget.get", {}).catch(() => null),
          props.rpc
            .call<ContextPackListResult>("context_pack.list", {})
            .catch(() => null),
        ]);
      detail.set(detailResult);
      trace.set(traceResult);
      projects.set(projectResult?.projects ?? []);
      budget.set(budgetResult?.status ?? null);
      contextPacks.set(packResult?.context_packs ?? []);
      error.set(null);
      loaded.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(errorText(caught));
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  usePolling(load, 15_000, { streaming: true });

  const task = () => detail()?.task ?? tasks().find((item) => item.id === selectedId()) ?? null;
  const totals = () => trace()?.totals ?? { cost_micros: 0, tokens: 0, tool_calls: 0, approvals: 0, approval_wait_ms: 0 };
  const steps = () => (trace()?.runs ?? []).flatMap((run) => run.steps ?? []);
  const toolSteps = () => steps().filter((step) => step.kind === "tool");
  const projectName = () => {
    const selected = task();
    if (!selected) return "—";
    const project = projects().find((item) => item.id === selected.project_id);
    return project?.name ?? "未归属项目";
  };
  const pendingApproval = () => (detail()?.approvals ?? []).find((approval) => approval.state === "pending");
  const receipt = () => detail()?.receipt ?? null;
  const contextPack = () =>
    contextPacks().find((pack) => pack.task_id && pack.task_id === task()?.id) ?? null;
  const model = () => detail()?.runs?.[0]?.model ?? "auto";

  const latestStream = () => {
    // `task.get` returns every run delta. Showing only the last one loses the
    // model's actual answer, so keep the latest run and concatenate its text
    // chunks in sequence order.
    const deltas = (detail()?.events ?? [])
      .filter(
        (event) =>
          event.kind === "run_delta" &&
          event.payload?.kind === "text" &&
          typeof event.payload?.text === "string",
      )
      .slice()
      .sort((left, right) => (left.seq ?? 0) - (right.seq ?? 0));
    const last = deltas[deltas.length - 1];
    const runId = last?.payload?.run_id;
    const text = deltas
      .filter((event) => event.payload?.run_id === runId)
      .map((event) => String(event.payload?.text ?? ""))
      .join("");
    return { text, at: last?.ts };
  };

  const canResume = () =>
    ["paused", "blocked", "waiting_input"].includes(task()?.state ?? "");

  const riskForTool = (tool: string): string | undefined => {
    const approval = (detail()?.approvals ?? []).find((item) => item.action?.tool === tool);
    return approval ? String(approval.risk) : undefined;
  };

  async function stopTask() {
    const selected = task();
    if (!selected) return;
    if (!stopArmed()) {
      stopArmed.set(true);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("task.stop", { task_id: selected.id });
      stopArmed.set(false);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  async function resumeTask() {
    const selected = task();
    if (!selected || busy()) return;
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("task.resume", { task_id: selected.id });
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  async function respond(decision: "approve" | "reject") {
    const approval = pendingApproval();
    if (!approval) return;
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: approval.id,
        decision:
          decision === "approve"
            ? { kind: "approve" }
            : { kind: "reject", reason: "桌面时间线拒绝" },
      });
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  async function sendMessage() {
    const selected = task();
    const text = message().trim();
    if (!selected || !text || busy()) return;
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("task.send", { task_id: selected.id, message: text });
      message.set("");
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busy.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1500;
  const activeCount = () =>
    tasks().filter((item) => ["running", "proposed", "paused", "blocked"].includes(item.state)).length;
  const waitingCount = () =>
    tasks().filter((item) => ["waiting_approval", "waiting_input"].includes(item.state)).length;
  const doneCount = () => tasks().filter((item) => item.state === "done").length;
  const visibleTasks = () => {
    const mode = taskFilter();
    if (mode === "active") {
      return tasks().filter((item) => ["running", "proposed", "paused", "blocked"].includes(item.state));
    }
    if (mode === "waiting") {
      return tasks().filter((item) => ["waiting_approval", "waiting_input"].includes(item.state));
    }
    if (mode === "done") return tasks().filter((item) => item.state === "done");
    return tasks();
  };

  return (
    <View testID="desktop-tasks-screen" style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View
        style={{
          width: 264,
          flexShrink: 0,
          borderRightWidth: 1,
          borderRightColor: palette.line,
          paddingHorizontal: 14,
          paddingTop: 18,
          paddingBottom: 12,
          gap: 10,
        }}
      >
        <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
          TASKS · 03
        </Mono>
        <T
          style={{
            fontFamily: displayFamily,
            fontSize: 27,
            lineHeight: 32,
            fontWeight: 600,
          }}
        >
          任务
        </T>
        <T style={{ marginTop: -4, fontSize: 11.5, color: palette.text3 }}>
          {`${activeCount()} 进行中 · ${waitingCount()} 等待 · ${doneCount()} 已完成`}
        </T>
        <View style={{ flexDirection: "row", gap: 4, flexWrap: "wrap" }}>
          <Chip label="全部" count={tasks().length} active={taskFilter() === "all"} onPress={() => taskFilter.set("all")} />
          <Chip label="运行" count={activeCount()} active={taskFilter() === "active"} onPress={() => taskFilter.set("active")} />
          <Chip label="等待" count={waitingCount()} active={taskFilter() === "waiting"} onPress={() => taskFilter.set("waiting")} />
          <Chip label="完成" count={doneCount()} active={taskFilter() === "done"} onPress={() => taskFilter.set("done")} />
        </View>
        <Scroll style={{ flex: 1, minHeight: 0 }}>
          <View style={{ gap: 2, paddingBottom: 10 }}>
            {visibleTasks().map((item) => {
              const active = task()?.id === item.id;
              return (
                <Pressable
                  key={item.id}
                  label={`打开任务 ${item.title}`}
                  onPress={() => {
                    selectedId.set(item.id);
                    void load();
                  }}
                  style={{
                    minWidth: 0,
                    paddingHorizontal: 9,
                    paddingVertical: 8,
                    borderRadius: 7,
                    backgroundColor: active ? palette.surface2 : "transparent",
                    gap: 3,
                    ...(active ? { boxShadow: `inset 2px 0 0 ${palette.accent}` } : {}),
                  }}
                  hoverStyle={{ backgroundColor: palette.surface }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                    <StatusDot color={stateColor(item.state)} size={6} />
                    <T
                      style={{ flex: 1, fontSize: 12.5, fontWeight: active ? 500 : 400 }}
                      numberOfLines={1}
                    >
                      {item.title}
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingLeft: 13 }}>
                    <T style={{ fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
                      {`${stateLabel(item.state)} · ${formatAgo(item.created_at)}`}
                    </T>
                  </View>
                </Pressable>
              );
            })}
            {loaded() && visibleTasks().length === 0 ? (
              <T style={{ padding: 10, fontSize: 11.5, color: palette.text3 }}>
                这个筛选下没有任务。
              </T>
            ) : null}
          </View>
        </Scroll>
        <Button
          label="新建任务"
          kind="primary"
          size="md"
          icon="plus"
          onPress={props.onNewTask}
          style={{ alignSelf: "stretch", justifyContent: "center" }}
        />
      </View>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 18, gap: 12 }}>
        {loading() && !loaded() ? <LoadingState label="正在读取任务时间线…" /> : null}
        {error() && !task() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

        {!loading() && loaded() && !task() ? (
          <EmptyState
            icon="list-checks"
            title="没有运行中的任务"
            detail="启动或接管一个任务后，这里会展开它的实时执行时间线。"
            action={
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Button label="刷新" kind="secondary" size="sm" onPress={() => void load()} />
                <Button label="新建任务" kind="primary" size="sm" onPress={props.onNewTask} />
              </View>
            }
          />
        ) : null}

        {task() ? (
          <View style={{ flex: 1, minHeight: 0, gap: 12 }}>
            <View style={{ gap: 4 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ flex: 1, fontSize: 10.5, color: palette.text3 }} numberOfLines={1}>
                  {`任务 › ${projectName()} / ${task()!.title}`}
                </T>
                <Button
                  label="新建任务"
                  kind="secondary"
                  size="sm"
                  onPress={props.onNewTask}
                  style={{ height: 23, minHeight: 23 }}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T
                  style={{ flex: 1, fontSize: 21, fontWeight: 600, letterSpacing: -0.3 }}
                  numberOfLines={1}
                >
                  {task()!.title}
                </T>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 5,
                    paddingHorizontal: 8,
                    paddingVertical: 3,
                    borderRadius: 5,
                    backgroundColor: palette.greenSoft,
                    borderWidth: 1,
                    borderColor: "#1D3A2C",
                  }}
                >
                  <StatusDot color={stateColor(task()!.state)} size={5} />
                  <T style={{ fontSize: 10, fontWeight: 600, color: stateColor(task()!.state) }} numberOfLines={1}>
                    {`${stateLabel(task()!.state)} · ${steps().length} 条事件`}
                  </T>
                </View>
                {canResume() ? (
                  <Button
                    label="继续"
                    kind="primary"
                    size="sm"
                    disabled={busy()}
                    onPress={() => void resumeTask()}
                    style={{ width: 59, height: 23, minHeight: 23, paddingHorizontal: 0 }}
                  />
                ) : null}
                <Button
                  label={stopArmed() ? "确认" : "停止"}
                  kind="danger"
                  size="sm"
                  disabled={busy()}
                  onPress={() => void stopTask()}
                  style={{
                    width: 59,
                    height: 23,
                    minHeight: 23,
                    paddingHorizontal: 0,
                    borderColor: "#472523",
                  }}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
                <MetaChip
                  label={`来源 ${task()!.thread_id ? shortId(String(task()!.thread_id)) : "本地"}`}
                  mono
                />
                <MetaChip
                  label={`设备 ${task()!.device_id ? shortId(String(task()!.device_id)) : "自动调度"}`}
                  mono
                />
                <MetaChip label={`项目 ${projectName()}`} />
                <MetaChip label={`开始 ${formatAgo(task()!.created_at)}`} />
                <MetaChip label={`成本 ${formatCost(totals().cost_micros)}`} mono />
              </View>
            </View>

            {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
            {actionError() ? <ErrorBanner message={actionError()!} /> : null}

            <Scroll style={{ flex: 1 }}>
              <View style={{ gap: 0, paddingBottom: 10 }}>
                <TimelineRow color={palette.accent} first>
                  <PlanCard goal={String(task()!.mandate?.goal ?? "")} steps={steps()} />
                </TimelineRow>

                {toolSteps().length ? (
                  <TimelineRow color={palette.green}>
                    <ToolGroup
                      tools={toolSteps()}
                      cost={toolSteps().reduce((sum, step) => sum + (step.cost_micros ?? 0), 0)}
                    />
                  </TimelineRow>
                ) : null}

                {latestStream().text ? (
                  <TimelineRow color={palette.accent}>
                    <StreamCard
                      text={latestStream().text}
                      tokens={totals().tokens}
                      active={task()!.state === "running"}
                      at={latestStream().at}
                    />
                  </TimelineRow>
                ) : null}

                {pendingApproval() ? (
                  <TimelineRow color={palette.accent}>
                    <ApprovalCard
                      approval={pendingApproval()!}
                      busy={busy()}
                      onApprove={() => void respond("approve")}
                      onReject={() => void respond("reject")}
                    />
                  </TimelineRow>
                ) : null}

                {(detail()?.artifacts ?? []).slice(0, 4).map((artifact, index) => (
                  <TimelineRow
                    color={palette.green}
                    last={index === Math.min((detail()?.artifacts ?? []).length, 4) - 1}
                  >
                    <DeliverableCard
                      artifact={artifact}
                      onOpen={() => props.onOpenTask(artifact.task_id || task()!.id)}
                    />
                  </TimelineRow>
                ))}

                {steps().length === 0 && !pendingApproval() && !(detail()?.artifacts ?? []).length ? (
                  <TimelineRow color={palette.surface3} last>
                    <View
                      style={{
                        backgroundColor: palette.surface,
                        borderWidth: 1,
                        borderColor: palette.line,
                        borderRadius: 10,
                        padding: 12,
                      }}
                    >
                      <T style={{ fontSize: 10.5, color: palette.text3 }}>
                        暂无执行事件；任务可能刚创建，等待引擎写入第一条 trace。
                      </T>
                    </View>
                  </TimelineRow>
                ) : null}
              </View>
            </Scroll>

            <View
              style={{
                height: 50,
                flexDirection: "row",
                alignItems: "center",
                gap: 7,
                paddingHorizontal: 10,
                backgroundColor: palette.surface,
                borderWidth: 1,
                borderColor: palette.lineStrong,
                borderRadius: 11,
              }}
            >
              <Icon name="plus" size={16} color={palette.text3} />
              <Input
                testID="desktop-task-composer"
                value={message()}
                onChange={(event) => message.set(event.value)}
                onSubmit={() => void sendMessage()}
                submitBehavior="submit"
                placeholder="补充要求，或 @设备 / @技能 指定执行位置…"
                style={{
                  flex: 1,
                  minHeight: 30,
                  backgroundColor: "transparent",
                  borderWidth: 0,
                  color: palette.text,
                  fontSize: 11.5,
                  paddingHorizontal: 0,
                  paddingVertical: 0,
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
              <Mono style={{ fontSize: 9.5, color: palette.text3 }} numberOfLines={1}>
                {`${model()} · 执行`}
              </Mono>
              <View style={{ opacity: 0.55 }}>
                <Icon name="mic" size={15} color={palette.text2} />
              </View>
              <Pressable
                label="发送"
                onPress={() => void sendMessage()}
                disabled={busy() || !message().trim()}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  width: 30,
                  height: 30,
                  borderRadius: 15,
                  backgroundColor: palette.accent,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="arrow-up" size={15} color={palette.accentInk} />
              </Pressable>
            </View>
          </View>
        ) : null}
      </View>

      {showInspector() && task() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            backgroundColor: palette.surface,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 12,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <T style={{ fontSize: 11.5, fontWeight: 600, color: palette.text2 }}>任务检查器</T>
            <Icon name="more-horizontal" size={16} color={palette.text3} />
          </View>

          <View
            style={{
              height: 30,
              flexDirection: "row",
              alignItems: "center",
              gap: 4,
              padding: 3,
              borderRadius: 7,
              backgroundColor: palette.surface2,
            }}
          >
            <InspectorTab
              label="回执"
              active={tab() === "receipt"}
              onPress={() => tab.set("receipt")}
            />
            <InspectorTab
              label="上下文"
              active={tab() === "context"}
              onPress={() => tab.set("context")}
            />
          </View>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 8 }}>
              {tab() === "receipt" ? (
                <View style={{ gap: 10 }}>
                  {receipt() ? (
                    <View
                      style={{
                        backgroundColor: palette.surface2,
                        borderWidth: 1,
                        borderColor: palette.line,
                        borderRadius: 12,
                        padding: 12,
                        gap: 9,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                        <Icon name="file-text" size={13} color={palette.accent} />
                        <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }} numberOfLines={1}>
                          行动回执
                        </T>
                        <Badge
                          label={stateLabel(receipt()!.state)}
                          color={receipt()!.state === "available" ? palette.green : palette.text2}
                          background={palette.surface3}
                        />
                      </View>
                      <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
                        {`${receipt()!.actions.length} 个动作 · ${formatExpiry(receipt()!.undo_expires_at)}`}
                      </T>
                      {(receipt()!.actions ?? []).slice(0, 5).map((action, index) => {
                        const risk = riskForTool(String(action.tool ?? ""));
                        return (
                          <View
                            style={{ flexDirection: "row", alignItems: "flex-start", gap: 7 }}
                          >
                            <Mono style={{ width: 24, fontSize: 8.5, color: risk ? palette.accent : palette.text3 }}>
                              {risk ?? `#${index + 1}`}
                            </Mono>
                            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                              <Mono style={{ fontSize: 9.5, color: palette.text2 }} numberOfLines={1}>
                                {String(action.tool ?? "action")}
                              </Mono>
                              <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={2}>
                                {action.summary || action.affected || "已执行"}
                              </T>
                            </View>
                            <Mono style={{ fontSize: 8.5, color: palette.text3 }}>
                              {formatCost(action.cost_micros)}
                            </Mono>
                          </View>
                        );
                      })}
                      <Divider />
                      <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={2}>
                        审计记录：工具调用与回执已写入本地审计链。
                      </T>
                    </View>
                  ) : (
                    <EmptyState
                      icon="file-text"
                      title="还没有回执"
                      detail="任务产生外部动作后会生成可撤销回执。"
                      compact
                    />
                  )}

                  <View
                    style={{
                      backgroundColor: palette.surface2,
                      borderWidth: 1,
                      borderColor: palette.line,
                      borderRadius: 12,
                      padding: 12,
                      gap: 8,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center" }}>
                      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>
                        任务预算
                      </T>
                      <Mono style={{ fontSize: 11, color: palette.accent }}>
                        {formatCost(totals().cost_micros)}
                      </Mono>
                    </View>
                    <ProgressBar
                      value={budget()?.today_percent ?? 0}
                      max={100}
                      height={4}
                      color={palette.accent}
                    />
                    <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                      <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                        {budget()?.daily_micros
                          ? `今日 ${formatCost(budget()!.today_micros ?? 0)} / ${formatCost(budget()!.daily_micros)}`
                          : "未配置每日预算"}
                      </T>
                      <Mono style={{ fontSize: 8.5, color: palette.text3 }}>
                        {`${formatCount(totals().tokens)} tok`}
                      </Mono>
                    </View>
                    <Divider />
                    <Fact label="工具调用" value={`${totals().tool_calls}`} mono />
                    <Fact label="审批" value={`${totals().approvals}`} mono />
                    <Fact label="等待审批" value={formatDuration(totals().approval_wait_ms)} mono />
                  </View>
                </View>
              ) : (
                <View style={{ gap: 10 }}>
                  <View
                    style={{
                      backgroundColor: palette.surface2,
                      borderWidth: 1,
                      borderColor: palette.line,
                      borderRadius: 12,
                      padding: 12,
                      gap: 8,
                    }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                      <Icon name="layers" size={13} color={palette.accent} />
                      <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600, color: palette.text2 }} numberOfLines={1}>
                        {contextPack()?.name ?? "任务上下文包"}
                      </T>
                      {contextPack() ? <Badge label={stateLabel(contextPack()!.state)} /> : null}
                    </View>
                    {contextPack() ? (
                      (contextPack()!.sources ?? []).slice(0, 6).map((source, index) => (
                        <View
                          style={{ flexDirection: "row", alignItems: "center", gap: 7 }}
                        >
                          <Icon
                            name={source.kind === "url" ? "globe" : source.kind === "folder" ? "folder" : "file-text"}
                            size={12}
                            color={palette.text3}
                          />
                          <T style={{ flex: 1, fontSize: 9.5, color: palette.text2 }} numberOfLines={1}>
                            {source.label || fileName(source.uri)}
                          </T>
                          <Mono style={{ fontSize: 8.5, color: palette.text3 }}>{source.kind}</Mono>
                        </View>
                      ))
                    ) : (
                      <EmptyState
                        icon="layers"
                        title="未附加上下文包"
                        detail="创建任务时选择 context pack 后，来源会显示在这里。"
                        compact
                      />
                    )}
                  </View>

                  <View
                    style={{
                      backgroundColor: palette.surface2,
                      borderWidth: 1,
                      borderColor: palette.line,
                      borderRadius: 12,
                      padding: 12,
                      gap: 8,
                    }}
                  >
                    <T style={{ fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>任务目标</T>
                    <T style={{ fontSize: 10.5, color: palette.text2, lineHeight: 16 }} numberOfLines={5}>
                      {String(task()!.mandate?.goal ?? "未记录目标")}
                    </T>
                    <Divider />
                    <Fact label="自主级别" value={String(task()!.mandate?.autonomy ?? "L2")} mono />
                    <Fact label="风险上限" value={String(task()!.mandate?.risk_ceiling ?? "R2")} mono />
                    <Fact label="策略版本" value={`v${String(task()!.policy_version ?? "—")}`} mono />
                  </View>
                </View>
              )}
            </View>
          </Scroll>

          <Button
            label={stopArmed() ? "确认停止并保留回执" : "停止任务并保留回执"}
            kind="danger"
            size="md"
            disabled={busy()}
            onPress={() => void stopTask()}
            style={{ alignSelf: "stretch", height: 34, minHeight: 34 }}
          />
        </View>
      ) : null}
    </View>
  );
}
