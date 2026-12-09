// 02 · 桌面 · 注意力收件箱 — grouped by what the user must do, not by
// conversation. The list stays broad; the right inspector carries the full
// context and the decision bar for the selected item.

import { Scroll, View, signal } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  RiskBadge,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, isDoneState, stateLabel } from "../../lib/labels";
import type {
  Approval,
  ApprovalListResult,
  ApprovalRespondResult,
  InboxSummary,
  Task,
  TaskListResult,
} from "../../lib/types";
import { displayFamily, fontSize, palette } from "../../theme";

function approvalIcon(approval: Approval): IconName {
  const tool = String(approval.action?.tool ?? "");
  if (tool.includes("mail") || tool.includes("smtp") || tool.includes("im.")) return "mail";
  if (tool.includes("git") || tool.includes("pr")) return "git-branch";
  if (tool.includes("file") || tool.includes("doc") || tool.includes("fs.")) return "file-text";
  return "circle-dot";
}

function shortId(id: string): string {
  return id.replace(/[^a-zA-Z0-9]/g, "").slice(-6).toUpperCase();
}

function groupIcon(category: "decision" | "input" | "silent" | "done" | "anomaly"): {
  icon: IconName;
  color: string;
  background: string;
  line: string;
} {
  switch (category) {
    case "decision":
      return { icon: "mail", color: palette.wait, background: palette.waitSoft, line: palette.waitLine };
    case "input":
      return { icon: "circle-help", color: palette.accent, background: palette.accentSoft, line: palette.accentLine };
    case "silent":
      return { icon: "volume-x", color: palette.text2, background: palette.surface2, line: palette.line };
    case "done":
      return { icon: "check", color: palette.green, background: palette.greenSoft, line: palette.greenLine };
    default:
      return { icon: "triangle-alert", color: palette.red, background: palette.redSoft, line: palette.redLine };
  }
}

function QueueRow(props: {
  title: string;
  sub: string;
  time: string;
  icon: IconName;
  tone: { color: string; background: string; line: string };
  selected?: boolean;
  trailing?: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      label={`打开 ${props.title}`}
      onPress={props.onPress}
      style={{
        minWidth: 0,
        minHeight: 54,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        flexDirection: "row",
        alignItems: "center",
        gap: 11,
        backgroundColor: props.selected ? palette.surface2 : "transparent",
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
      hoverStyle={{ backgroundColor: palette.surface }}
    >
      <View
        style={{
          width: 34,
          height: 34,
          borderRadius: 8,
          alignItems: "center",
          justifyContent: "center",
          backgroundColor: props.tone.background,
          borderWidth: 1,
          borderColor: props.tone.line,
          flexShrink: 0,
        }}
      >
        <Icon name={props.icon} size={16} color={props.tone.color} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
        <T style={{ fontSize: 14, fontWeight: 500, lineHeight: 19 }} numberOfLines={1}>
          {props.title}
        </T>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <T style={{ fontSize: 11.5, color: palette.text3 }} numberOfLines={1}>
            {props.sub}
          </T>
        </View>
      </View>
      {props.trailing ? (
        <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{props.trailing}</Mono>
      ) : null}
      <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{props.time}</Mono>
      <Icon name="chevron-right" size={14} color="#4C5561" />
    </Pressable>
  );
}

function Fact(props: { label: string; value: string; tone?: string; mono?: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 12 }}>
      <T style={{ width: 88, fontSize: 12, color: palette.text3 }}>{props.label}</T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: 12, color: props.tone ?? palette.text }}>
          {props.value}
        </Mono>
      ) : (
        <T style={{ flex: 1, fontSize: 12, color: props.tone ?? palette.text }}>{props.value}</T>
      )}
    </View>
  );
}

export function DesktopInboxScreen(props: {
  rpc: RpcClient;
  onOpenApproval: (approvalId: string) => void;
  onOpenTask: (taskId: string) => void;
  onOpenReceipt: (taskId: string) => void;
  onOpenBrief: () => void;
  onOpenPairing: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const tasks = signal<Task[]>([]);
  const approvals = signal<Approval[]>([]);
  const summary = signal<InboxSummary | null>(null);
  const selectedKey = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const busy = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [taskResult, approvalResult, summaryResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }),
        props.rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
      ]);
      const pending = (approvalResult.approvals ?? []).filter((item) => item.state === "pending");
      tasks.set(taskResult.tasks ?? []);
      approvals.set(pending);
      summary.set(summaryResult);
      if (!selectedKey() && pending.length) selectedKey.set(`approval:${pending[0].id}`);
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

  const taskById = (id: string) => tasks().find((task) => task.id === id);
  const pending = () => approvals();
  const needInput = () => tasks().filter((task) => task.state === "waiting_input");
  const silent = () =>
    tasks().filter(
      (task) => task.state === "waiting_approval" && !pending().some((item) => item.task_id === task.id),
    );
  const completed = () => tasks().filter((task) => isDoneState(task.state));
  const anomalies = () => tasks().filter((task) => task.state === "failed");
  const selectedApproval = () => {
    const key = selectedKey();
    if (key?.startsWith("approval:")) {
      const id = key.slice(9);
      return pending().find((item) => item.id === id);
    }
    return undefined;
  };
  const selectedTask = () => {
    const key = selectedKey();
    if (key?.startsWith("task:")) return taskById(key.slice(5));
    const approval = selectedApproval();
    return approval ? taskById(approval.task_id) : undefined;
  };
  const selectionTitle = () => selectedTask()?.title ?? String(selectedApproval()?.action?.summary ?? "");

  async function respond(decision: "approve" | "reject") {
    const approval = selectedApproval();
    if (!approval || busy()) return;
    if (String(approval.risk) === "R3" || String(approval.risk) === "R4") {
      props.onOpenApproval(approval.id);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: approval.id,
        decision:
          decision === "approve"
            ? { kind: "approve" }
            : { kind: "reject", reason: "桌面收件箱拒绝" },
      });
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  const budget = () => summary()?.interruption_budget ?? 5;
  const used = () => summary()?.interruptions_today ?? 0;
  const dnd = () => summary()?.do_not_disturb === true;
  const risk = String(selectedApproval()?.risk ?? "R2");
  const requiresSecond = risk === "R3" || risk === "R4";
  const args = selectedApproval()?.action?.arguments;
  const argsText =
    typeof args === "object" && args !== null
      ? Object.entries(args as Record<string, unknown>)
          .slice(0, 3)
          .map(([key, value]) => `${key} ${String(value)}`)
          .join(" · ")
      : "—";

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View style={{ flex: 1, minWidth: 0, flexDirection: "column" }}>
        <View style={{ paddingHorizontal: 28, paddingTop: 22, gap: 14 }}>
          <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 16 }}>
            <View style={{ flex: 1 }}>
              <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
                ATTENTION · 02
              </Mono>
              <T
                style={{
                  marginTop: 6,
                  fontFamily: displayFamily,
                  fontSize: 27,
                  lineHeight: 32,
                  fontWeight: 600,
                }}
              >
                收件箱
              </T>
              <T style={{ marginTop: 6, fontSize: 13, lineHeight: 20, color: palette.text2, maxWidth: 620 }}>
                按你需要做的事分组，而不是按会话。已静默的内容不会出现在默认视图里。
              </T>
            </View>
            <Button label="每日简报" kind="secondary" size="md" icon="file-text" onPress={props.onOpenBrief} />
          </View>

          <View
            style={{
              paddingHorizontal: 14,
              paddingVertical: 12,
              borderRadius: 8,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              gap: 8,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
              <T style={{ fontSize: 12.5, fontWeight: 500, color: palette.text2 }}>
                {`今天打断 ${used()} / ${budget()}`}
              </T>
              <View
                style={{
                  flex: 1,
                  height: 4,
                  borderRadius: 2,
                  backgroundColor: palette.surface3,
                  overflow: "hidden",
                }}
              >
                <View
                  style={{
                    width: `${Math.min(100, Math.round((used() / Math.max(1, budget())) * 100))}%`,
                    height: 4,
                    borderRadius: 2,
                    backgroundColor: palette.wait,
                  }}
                />
              </View>
              <T style={{ fontSize: 11.5, color: palette.text3 }}>{`本次会话已用 ${used()} 次`}</T>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="bell" size={12} color={palette.text3} />
                <T style={{ fontSize: 11.5, color: palette.text3 }}>
                  {dnd() ? "免打扰 22:00 — 08:00 已开启" : "免打扰按时段生效"}
                </T>
              </View>
            </View>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Chip label="全部" count={pending().length + needInput().length + silent().length + completed().length + anomalies().length} active onPress={() => undefined} />
            <Chip label="需要你决定" count={pending().length} onPress={() => undefined} />
            <Chip label="需要你补充" count={needInput().length} onPress={() => undefined} />
            <Chip label="已静默" count={silent().length} onPress={() => undefined} />
            <Chip label="已完成" count={completed().length} onPress={() => undefined} />
            <Chip label="异常" count={anomalies().length} tone="danger" onPress={() => undefined} />
            <View style={{ flex: 1 }} />
            <T style={{ fontSize: 11.5, color: palette.text3 }}>按风险排序 ⌄</T>
          </View>
        </View>

        {error() ? (
          <View style={{ paddingHorizontal: 28, paddingTop: 12 }}>
            <ErrorBanner message={error()!} onRetry={() => void load()} />
          </View>
        ) : null}
        {loading() && !loaded() ? <LoadingState /> : null}

        <Scroll style={{ flex: 1, minHeight: 0, paddingHorizontal: 18, paddingTop: 6, paddingBottom: 16 }}>
          <View style={{ gap: 14 }}>
            {pending().length ? (
              <View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                    需要你决定
                  </T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{pending().length}</Mono>
                </View>
                {pending().map((approval) => {
                  const task = taskById(approval.task_id);
                  const tool = String(approval.action?.tool ?? "动作");
                  return (
                    <QueueRow
                      key={approval.id}
                      title={task?.title ?? String(approval.action?.summary ?? "待审批动作")}
                      sub={`${tool} · ${approval.action?.summary ?? approval.action?.impact ?? "外部副作用"} · ${shortId(approval.task_id)}`}
                      time={formatAgo(approval.requested_at)}
                      icon={approvalIcon(approval)}
                      tone={groupIcon("decision")}
                      selected={selectedKey() === `approval:${approval.id}`}
                      trailing={String(approval.risk)}
                      onPress={() => {
                        selectedKey.set(`approval:${approval.id}`);
                        actionError.set(null);
                      }}
                    />
                  );
                })}
              </View>
            ) : null}

            {needInput().length ? (
              <View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                    需要你补充
                  </T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{needInput().length}</Mono>
                </View>
                {needInput().map((task) => (
                  <QueueRow
                    key={task.id}
                    title={task.title}
                    sub={`${stateLabel(task.state)} · ${task.mandate?.goal ?? "等待补充上下文"}`}
                    time={formatAgo(task.created_at)}
                    icon={groupIcon("input").icon}
                    tone={groupIcon("input")}
                    selected={selectedKey() === `task:${task.id}`}
                    onPress={() => selectedKey.set(`task:${task.id}`)}
                  />
                ))}
              </View>
            ) : null}

            {silent().length ? (
              <View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>已静默</T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{silent().length}</Mono>
                </View>
                {silent().map((task) => (
                  <QueueRow
                    key={task.id}
                    title={task.title}
                    sub={`${stateLabel(task.state)} · 审批已静默，按打断预算合并提醒`}
                    time={formatAgo(task.created_at)}
                    icon="volume-x"
                    tone={groupIcon("silent")}
                    selected={selectedKey() === `task:${task.id}`}
                    onPress={() => selectedKey.set(`task:${task.id}`)}
                  />
                ))}
              </View>
            ) : null}

            {completed().length ? (
              <View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>已完成</T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{completed().length}</Mono>
                  <View style={{ flex: 1 }} />
                  <T style={{ fontSize: 11, color: palette.text3 }}>查看回执 ›</T>
                </View>
                {completed().slice(0, 5).map((task) => (
                  <QueueRow
                    key={task.id}
                    title={task.title}
                    sub={`${stateLabel(task.state)} · 交付物与回执已生成`}
                    time={formatAgo(task.ended_at ?? task.created_at)}
                    icon="check"
                    tone={groupIcon("done")}
                    selected={selectedKey() === `task:${task.id}`}
                    onPress={() => props.onOpenReceipt(task.id)}
                  />
                ))}
              </View>
            ) : null}

            {anomalies().length ? (
              <View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingHorizontal: 10, paddingVertical: 6 }}>
                  <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>异常</T>
                  <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{anomalies().length}</Mono>
                </View>
                {anomalies().map((task) => (
                  <QueueRow
                    key={task.id}
                    title={task.title}
                    sub="执行设备可能离线，任务已停止并保留回执"
                    time={formatAgo(task.ended_at ?? task.created_at)}
                    icon="triangle-alert"
                    tone={groupIcon("anomaly")}
                    selected={selectedKey() === `task:${task.id}`}
                    onPress={() => selectedKey.set(`task:${task.id}`)}
                  />
                ))}
              </View>
            ) : null}

            {loaded() &&
            !pending().length &&
            !needInput().length &&
            !silent().length &&
            !completed().length &&
            !anomalies().length ? (
              <EmptyState
                icon="inbox"
                title="收件箱是空的"
                detail="Agent 正在后台工作；需要你介入时会出现在这里。"
                action={
                  <Button label="远程控制" kind="secondary" size="sm" onPress={props.onOpenPairing} />
                }
              />
            ) : null}
          </View>
        </Scroll>
      </View>

      <View
        style={{
          width: 404,
          flexShrink: 0,
          borderLeftWidth: 1,
          borderLeftColor: palette.line,
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        {selectedApproval() || selectedTask() ? (
          <>
            <Scroll style={{ flex: 1, minHeight: 0 }}>
              <View style={{ paddingHorizontal: 22, paddingTop: 20, paddingBottom: 18, gap: 14 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  {selectedApproval() ? (
                    <Badge
                      label="等待你决定"
                      color={palette.wait}
                      background={palette.waitSoft}
                      borderColor={palette.waitLine}
                      dot
                    />
                  ) : (
                    <Badge
                      label={stateLabel(selectedTask()?.state)}
                      color={palette.accent}
                      background={palette.accentSoft}
                      borderColor={palette.accentLine}
                      dot
                    />
                  )}
                  {selectedApproval() ? <RiskBadge risk={risk} /> : null}
                  <View style={{ flex: 1 }} />
                  <Mono style={{ fontSize: 10, color: palette.text3 }}>
                    {selectedApproval()
                      ? `APP-${shortId(selectedApproval()!.id)}`
                      : `TASK-${shortId(selectedTask()!.id)}`}
                  </Mono>
                </View>

                <T
                  style={{
                    fontFamily: displayFamily,
                    fontSize: 20,
                    lineHeight: 27,
                    fontWeight: 600,
                  }}
                >
                  {selectionTitle()}
                </T>
                <T style={{ marginTop: -6, fontSize: 11.5, color: palette.text3 }}>
                  {selectedApproval()
                    ? `TASK-${shortId(selectedApproval()!.task_id).slice(-4)} · 来自任务线程 · ${formatAgo(selectedApproval()!.requested_at)}`
                    : `TASK-${shortId(selectedTask()!.id).slice(-4)} · ${stateLabel(selectedTask()!.state)} · ${formatAgo(selectedTask()!.created_at)}`}
                </T>

                {selectedApproval() ? (
                  <>
                    <View style={{ gap: 7 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                        待执行动作
                      </T>
                      <View
                        style={{
                          borderRadius: 8,
                          borderWidth: 1,
                          borderColor: palette.line,
                          backgroundColor: palette.surface,
                          paddingHorizontal: 13,
                          paddingVertical: 10,
                          gap: 6,
                        }}
                      >
                        <View style={{ flexDirection: "row", gap: 10 }}>
                          <Mono style={{ width: 48, fontSize: 11, color: palette.text3 }}>tool</Mono>
                          <Mono style={{ flex: 1, fontSize: 12, color: palette.text }}>
                            {String(selectedApproval()!.action?.tool ?? "—")}
                          </Mono>
                        </View>
                        <View style={{ flexDirection: "row", gap: 10 }}>
                          <Mono style={{ width: 48, fontSize: 11, color: palette.text3 }}>args</Mono>
                          <Mono style={{ flex: 1, fontSize: 11.5, color: palette.text2 }} numberOfLines={3}>
                            {argsText}
                          </Mono>
                        </View>
                      </View>
                    </View>

                    <View style={{ gap: 7 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                        消息草稿
                      </T>
                      <View
                        style={{
                          borderRadius: 8,
                          borderWidth: 1,
                          borderColor: palette.line,
                          backgroundColor: palette.surface2,
                          padding: 13,
                          gap: 6,
                        }}
                      >
                        <T style={{ fontSize: 12.5, lineHeight: 20, color: palette.text2 }}>
                          {String(
                            selectedApproval()!.action?.preview ??
                              selectedApproval()!.action?.summary ??
                              "按下批准后，该动作会立即执行。",
                          )}
                        </T>
                      </View>
                    </View>

                    <View style={{ gap: 8 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                        影响范围
                      </T>
                      <Fact label="目标" value={String(selectedApproval()!.action?.summary ?? "外部副作用")} />
                      <Fact label="可见范围" value="同一工作区内的成员与执行设备" />
                      <Fact
                        label="可逆性"
                        value={selectedApproval()!.action?.reversible === false ? "不可撤销 · 写入审计" : "可撤销 · 24 小时窗口"}
                        tone={selectedApproval()!.action?.reversible === false ? palette.red : palette.green}
                      />
                      <Fact label="预算" value="本次动作成本计入任务，超出预算先暂停" />
                    </View>

                    <View style={{ gap: 6 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                        为什么需要你
                      </T>
                      <T style={{ fontSize: 12, lineHeight: 19, color: palette.text3 }}>
                        {String(
                          selectedApproval()!.action?.impact ??
                            "这是外部可见的副作用，策略把它定为需要人工确认；批准后才会进入执行队列。",
                        )}
                      </T>
                    </View>
                  </>
                ) : (
                  <>
                    <View style={{ gap: 7 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>任务目标</T>
                      <View
                        style={{
                          borderRadius: 8,
                          borderWidth: 1,
                          borderColor: palette.line,
                          backgroundColor: palette.surface,
                          padding: 13,
                        }}
                      >
                        <T style={{ fontSize: 12.5, lineHeight: 20, color: palette.text2 }}>
                          {selectedTask()!.mandate?.goal ?? selectedTask()!.title}
                        </T>
                      </View>
                    </View>
                    <View style={{ gap: 8 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>任务事实</T>
                      <Fact label="状态" value={stateLabel(selectedTask()!.state)} />
                      <Fact label="创建" value={formatAgo(selectedTask()!.created_at)} mono />
                      <Fact label="结束" value={selectedTask()!.ended_at ? formatAgo(selectedTask()!.ended_at) : "仍在运行"} mono />
                      <Fact label="自治" value={String(selectedTask()!.mandate?.autonomy ?? "确认后执行")} />
                    </View>
                  </>
                )}
              </View>
            </Scroll>

            <View
              style={{
                borderTopWidth: 1,
                borderTopColor: palette.line,
                paddingHorizontal: 20,
                paddingVertical: 12,
                gap: 8,
              }}
            >
              {actionError() ? <ErrorBanner message={actionError()!} /> : null}
              {selectedApproval() ? (
                <View style={{ flexDirection: "row", gap: 8 }}>
                  <Button
                    label="拒绝"
                    kind="danger"
                    size="md"
                    onPress={() => void respond("reject")}
                    disabled={busy()}
                    style={{ flex: 1 }}
                  />
                  <Button
                    label="稍后"
                    kind="secondary"
                    size="md"
                    onPress={() => {
                      const current = selectedApproval();
                      const next = pending().find((item) => item.id !== current?.id);
                      selectedKey.set(next ? `approval:${next.id}` : null);
                    }}
                    disabled={busy()}
                    style={{ flex: 1, backgroundColor: "transparent" }}
                  />
                  <Button
                    label={requiresSecond ? "去审批" : "批准发送"}
                    kind="primary"
                    size="md"
                    onPress={() => (requiresSecond ? props.onOpenApproval(selectedApproval()!.id) : void respond("approve"))}
                    disabled={busy()}
                    style={{ flex: 1.4 }}
                  />
                </View>
              ) : (
                <View style={{ flexDirection: "row", gap: 8 }}>
                  <Button
                    label="查看任务"
                    kind="secondary"
                    size="md"
                    onPress={() => props.onOpenTask(selectedTask()!.id)}
                    style={{ flex: 1 }}
                  />
                  <Button
                    label="打开回执"
                    kind="primary"
                    size="md"
                    onPress={() => props.onOpenReceipt(selectedTask()!.id)}
                    style={{ flex: 1 }}
                  />
                </View>
              )}
            </View>
          </>
        ) : (
          <EmptyState icon="check-check" title="没有待处理事项" detail="Agent 在策略范围内自主执行。" />
        )}
      </View>
    </View>
  );
}
