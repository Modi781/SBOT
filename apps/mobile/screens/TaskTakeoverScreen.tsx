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
  formatCount,
  formatDuration,
  stateColor,
  stateLabel,
} from "../lib/labels";
import { displayFamily, fontSize, palette, radius } from "../theme";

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
  const inputOpen = signal(false);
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

  async function pauseTask() {
    if (busy()) return;
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call("task.pause", { task_id: props.taskId });
      notice.set("已暂停任务；上下文与工具句柄保留。");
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

  const elapsedMs = () => {
    const start = Date.parse(task()?.created_at ?? "") || Date.now();
    const end = terminal() ? Date.parse(task()?.ended_at ?? "") || Date.now() : Date.now();
    return Math.max(0, end - start);
  };
  const timeBudget = 45 * 60_000;
  const tokenBudget = 120_000;
  const stepTone = (index: number) => {
    if (terminal()) return "done";
    if (index < 2) return "done";
    if (index === 2) return "now";
    return "wait";
  };
  const pauseLabel = () =>
    ["paused", "blocked", "waiting_input"].includes(task()?.state ?? "") ? "继续" : "暂停";

  return (
    <View testID="task-takeover-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar
        title="任务"
        onBack={props.onBack}
        right={
          <View style={{ flexDirection: "row", alignItems: "center", gap: 2 }}>
            <Badge
              label={terminal() ? "已结束" : "进行中"}
              color={terminal() ? palette.text2 : palette.green}
              background={terminal() ? palette.surface2 : palette.greenSoft}
              borderColor={terminal() ? palette.line : palette.greenLine}
              dot
            />
            <View
              style={{
                width: 44,
                height: 44,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <Icon name="more-horizontal" size={18} color={palette.text2} />
            </View>
          </View>
        }
      />
      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingTop: 14, paddingBottom: 18, gap: 14 }}>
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
            <View style={{ gap: 14 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <Badge
                  label={stateLabel(task()!.state)}
                  color={stateColor(task()!.state)}
                  background={palette.greenSoft}
                  borderColor={palette.greenLine}
                  dot
                />
                <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                  {`TASK-${task()!.id.slice(-8).toUpperCase()}`}
                </Mono>
                <View style={{ flex: 1 }} />
                <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                  {formatDuration(elapsedMs())}
                </Mono>
              </View>

              <T
                style={{
                  fontFamily: displayFamily,
                  fontSize: 22,
                  lineHeight: 30,
                  fontWeight: 600,
                }}
              >
                {task()!.title}
              </T>
              <T style={{ marginTop: -8, fontSize: 12, color: palette.text3 }}>
                {`${task()!.mandate?.autonomy ?? "研究助理"} · ${runs().length || 1} 个 Worker · 风险上限 ${String(task()!.mandate?.risk_ceiling ?? "R2")}`}
              </T>

              <View style={{ flexDirection: "row", alignItems: "flex-start", paddingVertical: 2 }}>
                {["评估", "派工", "执行", "汇总"].map((label, index) => {
                  const tone = stepTone(index);
                  const lineColor = tone === "done" ? palette.greenLine : palette.line;
                  return (
                    <View
                      key={label}
                      style={{ flex: 1, alignItems: "center", gap: 6, minWidth: 0 }}
                    >
                      <View
                        style={{
                          flexDirection: "row",
                          alignItems: "center",
                          width: "100%",
                        }}
                      >
                        <View
                          style={{
                            flex: 1,
                            height: 1,
                            backgroundColor: index === 0 ? "transparent" : lineColor,
                          }}
                        />
                        <View
                          style={{
                            width: 10,
                            height: 10,
                            borderRadius: 5,
                            backgroundColor:
                              tone === "done"
                                ? palette.green
                                : tone === "now"
                                  ? palette.accent
                                  : palette.surface3,
                            borderWidth: tone === "wait" ? 1 : 0,
                            borderColor: palette.lineStrong,
                            ...(tone === "now" ? { boxShadow: `0 0 0 3px ${palette.accentSoft}` } : {}),
                          }}
                        />
                        <View
                          style={{
                            flex: 1,
                            height: 1,
                            backgroundColor: index === 3 ? "transparent" : lineColor,
                          }}
                        />
                      </View>
                      <T
                        style={{
                          fontSize: 10,
                          color: tone === "now" ? palette.text : palette.text3,
                        }}
                      >
                        {label}
                      </T>
                    </View>
                  );
                })}
              </View>

              <View style={{ flexDirection: "row", gap: 8 }}>
                {[
                  { value: formatDuration(elapsedMs()), unit: "", label: "已运行" },
                  { value: String(toolCalls()), unit: "", label: "工具调用" },
                  { value: formatCost(costMicros()), unit: "", label: "本次成本" },
                ].map((stat) => (
                  <View
                    key={stat.label}
                    style={{
                      flex: 1,
                      borderRadius: 12,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface,
                      paddingHorizontal: 12,
                      paddingVertical: 11,
                      gap: 3,
                    }}
                  >
                    <T style={{ fontFamily: displayFamily, fontSize: 20, fontWeight: 600 }}>
                      {stat.value}
                      {stat.unit ? (
                        <T style={{ fontSize: 11, color: palette.text3 }}>{stat.unit}</T>
                      ) : null}
                    </T>
                    <T style={{ fontSize: 10.5, color: palette.text3 }}>{stat.label}</T>
                  </View>
                ))}
              </View>

              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 13,
                  paddingVertical: 11,
                  gap: 10,
                }}
              >
                <View style={{ gap: 5 }}>
                  <View style={{ flexDirection: "row", alignItems: "center" }}>
                    <T style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>时间预算</T>
                    <Mono style={{ fontSize: 11, color: palette.text }}>
                      {`${formatDuration(elapsedMs())} / 45m`}
                    </Mono>
                  </View>
                  <View
                    style={{
                      height: 4,
                      borderRadius: 2,
                      backgroundColor: palette.surface3,
                      overflow: "hidden",
                    }}
                  >
                    <View
                      style={{
                        width: `${Math.min(100, Math.round((elapsedMs() / timeBudget) * 100))}%`,
                        height: 4,
                        borderRadius: 2,
                        backgroundColor: palette.accent,
                      }}
                    />
                  </View>
                </View>
                <View style={{ gap: 5 }}>
                  <View style={{ flexDirection: "row", alignItems: "center" }}>
                    <T style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>Token</T>
                    <Mono style={{ fontSize: 11, color: palette.text }}>
                      {`${formatCount(tokens())} / 120k`}
                    </Mono>
                  </View>
                  <View
                    style={{
                      height: 4,
                      borderRadius: 2,
                      backgroundColor: palette.surface3,
                      overflow: "hidden",
                    }}
                  >
                    <View
                      style={{
                        width: `${Math.min(100, Math.round((tokens() / tokenBudget) * 100))}%`,
                        height: 4,
                        borderRadius: 2,
                        backgroundColor: palette.accent,
                      }}
                    />
                  </View>
                </View>
              </View>

              <View style={{ gap: 6 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                    最近事件
                  </T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                    {String(timeline().length)}
                  </Mono>
                </View>
                <View style={{ borderTopWidth: 1, borderTopColor: palette.line }}>
                  {timeline()
                    .slice(0, 3)
                    .map((step, index) => (
                      <View
                        key={`${step.name}-${index}`}
                        style={{
                          flexDirection: "row",
                          alignItems: "flex-start",
                          gap: 9,
                          paddingVertical: 9,
                          borderBottomWidth: 1,
                          borderBottomColor: palette.line,
                        }}
                      >
                        <Mono style={{ width: 46, fontSize: 10, color: palette.text3, paddingTop: 1 }}>
                          {step.meta}
                        </Mono>
                        <View
                          style={{
                            width: 8,
                            height: 8,
                            borderRadius: 4,
                            marginTop: 4,
                            backgroundColor:
                              step.tone === "active"
                                ? palette.accent
                                : step.tone === "done"
                                  ? palette.green
                                  : palette.surface3,
                            borderWidth: step.tone === "waiting" ? 1 : 0,
                            borderColor: palette.lineStrong,
                          }}
                        />
                        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                          <T style={{ fontSize: 12.5, color: palette.text }} numberOfLines={2}>
                            {step.name}
                          </T>
                          <T style={{ fontSize: 10.5, color: palette.text3 }}>
                            {step.tone === "active" ? "执行中 · 上下文保留" : "已完成 · 写入回执"}
                          </T>
                        </View>
                      </View>
                    ))}
                </View>
              </View>

              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  borderRadius: 10,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 12,
                  paddingVertical: 10,
                }}
              >
                <Icon name="pause" size={13} color={palette.text3} />
                <T style={{ flex: 1, fontSize: 11, lineHeight: 17, color: palette.text3 }}>
                  外部动作会暂停等待审批；暂停不会丢失当前上下文。
                </T>
              </View>

              {inputOpen() ? (
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    borderRadius: 10,
                    borderWidth: 1,
                    borderColor: palette.lineStrong,
                    backgroundColor: palette.surface,
                    padding: 8,
                  }}
                >
                  <Input
                    testID="takeover-message"
                    value={message()}
                    onChange={(event) => message.set(event.value)}
                    onSubmit={() => void sendMessage()}
                    placeholder="给 Worker 留言，或修改计划…"
                    accessibilityLabel="给 Worker 留言"
                    style={{
                      flex: 1,
                      height: 34,
                      backgroundColor: "transparent",
                      color: palette.text,
                      fontSize: 13,
                      paddingHorizontal: 4,
                      placeholderColor: palette.text3,
                      caretColor: palette.accent,
                    }}
                  />
                  <Pressable
                    testID="takeover-send"
                    label="发送留言"
                    onPress={() => void sendMessage()}
                    disabled={!message().trim() || busy()}
                    style={{
                      width: 32,
                      height: 32,
                      minWidth: 32,
                      minHeight: 32,
                      borderRadius: 16,
                      backgroundColor: palette.accentFill,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <Icon name="send" size={14} color="#FFFFFF" />
                  </Pressable>
                </View>
              ) : null}
            </View>
          ) : null}
        </View>
      </Scroll>

      <View
        style={{
          borderTopWidth: 1,
          borderTopColor: palette.line,
          backgroundColor: palette.bg,
          paddingTop: 10,
          paddingHorizontal: 16,
          paddingBottom: 24,
          gap: 8,
        }}
      >
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <T style={{ fontSize: 11, color: palette.accent }}>{notice()}</T> : null}
        <View style={{ flexDirection: "row", gap: 8 }}>
          <Button
            testID="takeover-pause"
            label={pauseLabel()}
            kind="secondary"
            size="lg"
            icon={pauseLabel() === "继续" ? "play" : "pause"}
            onPress={() =>
              pauseLabel() === "继续" ? void resumeTask() : void pauseTask()
            }
            disabled={busy() || !task() || terminal()}
            style={{ flex: 1, justifyContent: "center" }}
          />
          <Button
            testID="takeover-input"
            label="接管输入"
            kind="primary"
            size="lg"
            icon="hand"
            onPress={() => inputOpen.set(!inputOpen())}
            disabled={busy() || !task() || terminal()}
            style={{ flex: 1, justifyContent: "center" }}
          />
          <Button
            testID="takeover-stop"
            label="停止"
            kind="danger"
            size="lg"
            icon="square"
            onPress={() => void stopTask()}
            disabled={busy() || !task() || terminal()}
            style={{ flex: 1, justifyContent: "center" }}
          />
        </View>
      </View>
    </View>
  );
}
