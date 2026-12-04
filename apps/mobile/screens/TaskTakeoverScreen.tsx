// 07 · 手机 · 任务接管 — the paused Worker's timeline, editable plan, sync
// checkpoint and the fixed takeover controls. Chat messages and pause/resume/
// stop go through the existing task.* JSON-RPC methods.

import { Input } from "nsh/base";
import { Scroll, Text, View, signal } from "nsh";
import { Icon, type IconName } from "../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../components/design";
import { MobileHeaderBar } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { EventEnvelope, Task, TaskGetResult } from "../lib/types";
import {
  eventLabel,
  formatAgo,
  formatClock,
  formatCost,
  stateColor,
  stateLabel,
} from "../lib/labels";
import { fontSize, palette, radius } from "../theme";

interface TraceStep {
  at: string;
  kind: string;
  summary: string;
  status?: string;
}

interface TraceTotals {
  cost_micros?: number;
  tokens?: number;
  tool_calls?: number;
}

interface TraceRun {
  run_id: string;
  state: string;
  model?: string | null;
  started_at: string;
  ended_at?: string | null;
  steps?: TraceStep[];
  totals?: TraceTotals;
}

interface TraceResult {
  task_id: string;
  state: string;
  why: string;
  runs: TraceRun[];
  totals: TraceTotals;
}

type StepTone = "done" | "active" | "waiting";

interface TimelineStep {
  name: string;
  meta: string;
  tone: StepTone;
}

function isTerminal(state: string | undefined): boolean {
  return (
    state === "done" ||
    state === "failed" ||
    state === "cancelled" ||
    state === "rejected"
  );
}

function tokenText(value: number): string {
  return value >= 1000 ? `${(value / 1000).toFixed(1)}k` : String(value);
}

function MetaChip(props: { icon: IconName; label: string }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 4,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: radius.xs,
        paddingHorizontal: 6,
        paddingVertical: 3,
      }}
    >
      <Icon name={props.icon} size={10} color={palette.text3} />
      <T style={{ fontSize: 9, color: palette.text2 }}>{props.label}</T>
    </View>
  );
}

function TimelineRow(props: { step: TimelineStep }) {
  const color =
    props.step.tone === "done"
      ? palette.green
      : props.step.tone === "active"
        ? palette.accent
        : palette.text3;
  return (
    <View style={{ height: 30, flexDirection: "row", alignItems: "center", gap: 8 }}>
      <View
        style={{ width: 7, height: 7, borderRadius: 3.5, backgroundColor: color }}
      />
      <Text
        style={{
          flex: 1,
          fontSize: 10.5,
          fontWeight: props.step.tone === "active" ? 600 : 400,
          color: props.step.tone === "waiting" ? palette.text3 : palette.text,
          numberOfLines: 1,
        }}
      >
        {props.step.name}
      </Text>
      <Mono style={{ fontSize: 8.5, color }}>{props.step.meta}</Mono>
    </View>
  );
}

export function TaskTakeoverScreen(props: {
  rpc: RpcClient;
  taskId: string;
  onBack: () => void;
  onOpenReceipt: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const detail = signal<TaskGetResult | null>(null);
  const trace = signal<TraceResult | null>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const busy = signal(false);
  const message = signal("");
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const result = await props.rpc.call<TaskGetResult>("task.get", {
        task_id: props.taskId,
      });
      detail.set(result);
      error.set(null);
      try {
        const traced = await props.rpc.call<TraceResult>("task.trace", {
          task_id: props.taskId,
        });
        trace.set(traced);
      } catch {
        // Trace is an inspector extra; keep the task usable without it.
        trace.set(null);
      }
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

  usePolling(load, 15_000, { streaming: true });

  function reportFailure(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  const task = (): Task | null => detail()?.task ?? null;
  const runs = () => detail()?.runs ?? [];
  const events = (): EventEnvelope[] => detail()?.events ?? [];
  const terminal = () => isTerminal(task()?.state);
  const traceSteps = () => {
    const result = trace();
    if (!result) return [];
    return result.runs
      .flatMap((run) => run.steps ?? [])
      .slice()
      .sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
  };
  const toolCalls = () => {
    const totals = trace()?.totals.tool_calls ?? 0;
    if (totals > 0) return totals;
    return events().filter((event) => event.kind === "tool_call_finished").length;
  };
  const costMicros = () => {
    const traced = trace()?.totals.cost_micros ?? 0;
    if (traced > 0) return traced;
    return (detail()?.receipt?.actions ?? []).reduce(
      (sum, action) => sum + (action.cost_micros ?? 0),
      0,
    );
  };
  const tokens = () => trace()?.totals.tokens ?? 0;

  /** Prefer real trace steps, then events, then runs, then the design sample. */
  const timeline = (): TimelineStep[] => {
    const traced = traceSteps();
    if (traced.length) {
      return traced.slice(-4).map((step, index, list) => ({
        name: step.summary || eventLabel(step.kind),
        meta: formatAgo(step.at),
        tone: index === list.length - 1 ? (terminal() ? "done" : "active") : "done",
      }));
    }
    const recentEvents = events()
      .slice()
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0))
      .slice(-4);
    if (recentEvents.length) {
      return recentEvents.map((event, index, list) => ({
        name: eventLabel(event.kind),
        meta: formatAgo(event.ts),
        tone: index === list.length - 1 ? (terminal() ? "done" : "active") : "done",
      }));
    }
    const recentRuns = runs().slice(-4);
    if (recentRuns.length) {
      return recentRuns.map((run, index) => ({
        name: `运行阶段 ${index + 1}`,
        meta: `${stateLabel(run.state)} · ${formatAgo(run.started_at)}`,
        tone:
          run.state === "completed" || run.state === "failed"
            ? "done"
            : index === recentRuns.length - 1
              ? "active"
              : "done",
      }));
    }
    return [
      {
        name: String(task()?.mandate?.goal ?? "等待 Agent 拆解任务"),
        meta: "等待执行事件",
        tone: terminal() ? "done" : "waiting",
      },
    ];
  };

  // The plan is the real trace we have, not a canned demo. When the trace is
  // still empty the single fallback item is the task's own goal.
  const planItems = () => timeline().map((step) => step.name);
  const planDoneCount = () => timeline().filter((step) => step.tone === "done").length;
  const editingIndex = () =>
    terminal() ? -1 : Math.min(planDoneCount(), Math.max(0, planItems().length - 1));
  const checkpointTime = () => {
    const latest = runs().slice(-1)[0];
    return latest?.started_at ?? task()?.created_at;
  };
  const checkpointMeta = () => {
    const parts: string[] = [];
    if (tokens() > 0) parts.push(`${tokenText(tokens())} token`);
    parts.push(formatCost(costMicros()));
    parts.push(`${toolCalls()} 次工具调用`);
    return parts.join(" · ");
  };

  async function sendMessage() {
    const text = message().trim();
    if (!text || busy()) return;
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call("task.send", { task_id: props.taskId, message: text });
      message.set("");
      notice.set("留言已发送给 Worker。");
      await load();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  async function resumeTask() {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call("task.resume", { task_id: props.taskId });
      notice.set("已通知 Agent 继续执行。");
      await load();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  async function handBack() {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("task.resume", { task_id: props.taskId });
      props.onBack();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  async function stopTask() {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call("task.stop", { task_id: props.taskId });
      props.onOpenReceipt(props.taskId);
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="task-takeover-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar
        title="任务"
        onBack={props.onBack}
        right={
          <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 4,
                paddingHorizontal: 7,
                paddingVertical: 3,
                borderRadius: radius.xs + 1,
                backgroundColor: terminal() ? palette.surface3 : palette.accentSoft,
              }}
            >
              <Icon
                name={terminal() ? "circle-check" : "hand"}
                size={10}
                color={terminal() ? palette.text2 : palette.accent}
              />
              <T
                style={{
                  fontSize: 9,
                  fontWeight: 600,
                  color: terminal() ? palette.text2 : palette.accent,
                }}
              >
                {terminal() ? "已结束" : task()?.state === "running" ? "接管中" : "等待接管"}
              </T>
            </View>
            <View
              style={{
                width: 26,
                height: 26,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <Icon name="more-horizontal" size={15} color={palette.text2} />
            </View>
          </View>
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingTop: 4, paddingHorizontal: 20, paddingBottom: 14, gap: 11 }}>
          {loading() && !detail() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
          {loaded() && !task() ? (
            <EmptyState
              icon="list-checks"
              title="任务不存在"
              detail="该任务可能已被清理，或不属于当前工作区。"
              action={<Button label="返回" kind="secondary" onPress={props.onBack} />}
            />
          ) : null}

          {task() ? (
            <View style={{ gap: 11 }}>
              <Text
                style={{
                  fontSize: 20,
                  fontWeight: 600,
                  color: palette.text,
                  lineHeight: 26,
                  numberOfLines: 2,
                }}
              >
                {task()!.title}
              </Text>

              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <StatusDot color={stateColor(task()!.state)} size={6} />
                <Text
                  style={{ fontSize: 9.5, color: palette.text2, numberOfLines: 1 }}
                >
                  {`${stateLabel(task()!.state)} · 上下文与工具句柄保留`}
                </Text>
              </View>

              <View style={{ flexDirection: "row", alignItems: "center", gap: 4, flexWrap: "wrap" }}>
                <MetaChip icon="laptop" label="MacBook Pro" />
                <MetaChip icon="message-square" label="会话" />
                <MetaChip icon="clock" label={formatAgo(task()!.created_at)} />
                <MetaChip icon="dollar-sign" label={formatCost(costMicros())} />
              </View>

              <View
                style={{
                  flexDirection: "row",
                  alignItems: "flex-start",
                  gap: 7,
                  backgroundColor: palette.accentSoft,
                  borderWidth: 1,
                  borderColor: "#4A3A1A",
                  borderRadius: 9,
                  paddingHorizontal: 10,
                  paddingVertical: 9,
                }}
              >
                <Icon name="pause" size={12} color="#E8C98A" />
                <T style={{ flex: 1, fontSize: 10, color: "#E8C98A", lineHeight: 15 }}>
                  {terminal()
                    ? "任务已结束。执行记录与回执仍然保留，可查看轨迹。"
                    : "你已接管运行。可以直接修改计划、给 Worker 留言，随时交还。"}
                </T>
              </View>

              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: radius.lg,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                }}
              >
                {timeline().map((step) => (
                  <TimelineRow step={step} />
                ))}
              </View>

              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 10,
                  paddingHorizontal: 8,
                  paddingVertical: 8,
                  gap: 3,
                }}
              >
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    paddingHorizontal: 2,
                    paddingBottom: 3,
                  }}
                >
                  <T style={{ flex: 1, fontSize: 10, fontWeight: 600, color: palette.text2 }}>
                    当前计划
                  </T>
                  <Pressable
                    label="编辑计划"
                    onPress={() => notice.set("计划编辑将在 M2 开放。")}
                    style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 2 }}
                  >
                    <T style={{ fontSize: 8.5, fontWeight: 600, color: palette.accent }}>编辑</T>
                  </Pressable>
                </View>
                {planItems().map((item, index) => {
                  const done = index < planDoneCount();
                  const editing = index === editingIndex();
                  return (
                    <View
                      style={{
                        height: 30,
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 7,
                        paddingHorizontal: 6,
                        borderRadius: 6,
                        backgroundColor: editing ? palette.surface2 : "transparent",
                      }}
                    >
                      <View
                        style={{
                          width: 2,
                          height: 14,
                          borderRadius: 1,
                          backgroundColor: editing ? palette.accent : "transparent",
                        }}
                      />
                      <View
                        style={{
                          width: 14,
                          height: 14,
                          borderRadius: radius.xs,
                          borderWidth: 1,
                          borderColor: done ? palette.green : palette.lineStrong,
                          backgroundColor: done ? palette.greenSoft : "transparent",
                          alignItems: "center",
                          justifyContent: "center",
                        }}
                      >
                        {done ? <Icon name="check" size={9} color={palette.green} /> : null}
                      </View>
                      <Text
                        style={{
                          flex: 1,
                          fontSize: 9.5,
                          color: done ? palette.text2 : palette.text,
                          fontWeight: editing ? 600 : 400,
                          numberOfLines: 1,
                        }}
                      >
                        {item}
                      </Text>
                      {editing ? (
                        <Badge
                          label="编辑中"
                          color={palette.accent}
                          background={palette.accentSoft}
                          style={{ paddingHorizontal: 5, paddingVertical: 1 }}
                        />
                      ) : null}
                    </View>
                  );
                })}
              </View>

              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <Icon name="refresh-cw" size={10} color={palette.text3} />
                <Text
                  style={{ fontSize: 8.5, color: palette.text3, numberOfLines: 1 }}
                >
                  状态已同步桌面 · 其他控制端只读 · 高风险动作仍需审批
                </Text>
              </View>

              <Pressable
                label="查看任务轨迹"
                onPress={() => notice.set("完整轨迹将在桌面控制台打开。")}
                style={{
                  minHeight: 0,
                  minWidth: 0,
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
                <Icon name="flag" size={12} color={palette.text3} />
                <View style={{ flex: 1, gap: 3 }}>
                  <Text
                    style={{ fontSize: 9.5, color: palette.text2, numberOfLines: 1 }}
                  >
                    {`检查点 ${formatClock(checkpointTime()).slice(0, 5)} · ${planDoneCount()} / ${planItems().length} 个执行事件`}
                  </Text>
                  <Mono style={{ fontSize: 8, color: palette.text3 }}>{checkpointMeta()}</Mono>
                </View>
                <T style={{ fontSize: 8.5, color: palette.text3 }}>查看轨迹</T>
              </Pressable>
            </View>
          ) : null}
        </View>
      </Scroll>

      <View
        style={{
          backgroundColor: palette.surface,
          borderTopWidth: 1,
          borderTopColor: palette.line,
          paddingTop: 12,
          paddingHorizontal: 20,
          paddingBottom: 26,
          gap: 8,
        }}
      >
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <T style={{ fontSize: 8.5, color: palette.text2 }}>{notice()}</T> : null}

        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <Input
            testID="takeover-message"
            value={message()}
            onChange={(event) => message.set(event.value)}
            onSubmit={() => void sendMessage()}
            placeholder="给 Worker 留言，或修改计划…"
            accessibilityLabel="给 Worker 留言"
            style={{
              flex: 1,
              height: 42,
              backgroundColor: palette.bg,
              borderWidth: 1,
              borderColor: palette.lineStrong,
              borderRadius: 9,
              color: palette.text,
              fontSize: fontSize.body,
              paddingHorizontal: 11,
              placeholderColor: palette.text3,
              caretColor: palette.accent,
            }}
          />
          <Pressable
            label="语音留言"
            onPress={() => notice.set("语音留言将在 M2 开放。")}
            style={{ width: 30, height: 30, minWidth: 30, minHeight: 30, alignItems: "center", justifyContent: "center" }}
          >
            <Icon name="mic" size={14} color={palette.text3} />
          </Pressable>
          <Pressable
            testID="takeover-send"
            label="发送留言"
            onPress={() => void sendMessage()}
            disabled={!message().trim() || busy()}
            style={{
              width: 30,
              height: 30,
              minWidth: 30,
              minHeight: 30,
              borderRadius: 15,
              backgroundColor: palette.accent,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Icon name="send" size={14} color={palette.accentInk} />
          </Pressable>
        </View>

        <View style={{ flexDirection: "row", gap: 8 }}>
          <Pressable
            testID="takeover-resume"
            label="继续执行"
            onPress={() => void resumeTask()}
            disabled={busy() || !task() || terminal()}
            style={{
              flex: 1,
              height: 42,
              minHeight: 42,
              borderRadius: radius.md,
              borderWidth: 1,
              borderColor: palette.green,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
            }}
          >
            <Icon name="play" size={12} color={palette.green} />
            <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.green }}>
              继续执行
            </T>
          </Pressable>
          <Button
            testID="takeover-hand-back"
            label="交还 Agent"
            kind="primary"
            size="md"
            icon="hand"
            onPress={() => void handBack()}
            disabled={busy() || !task() || terminal()}
            style={{ flex: 1, height: 42, minHeight: 42 }}
          />
        </View>

        <Pressable
          testID="takeover-stop"
          label="停止任务并保留回执"
          onPress={() => void stopTask()}
          disabled={busy() || !task() || terminal()}
          style={{
            minHeight: 26,
            flexDirection: "row",
            alignItems: "center",
            justifyContent: "center",
            gap: 5,
          }}
        >
          <Icon name="square" size={9} color={palette.red} />
          <T style={{ fontSize: 9.5, color: palette.red }}>停止任务并保留回执</T>
        </Pressable>
      </View>
    </View>
  );
}
