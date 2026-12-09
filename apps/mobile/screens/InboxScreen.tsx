// 11 · 手机 · 收件箱 — the phone's attention surface. Only what needs a
// decision or missing input is listed first; completed work sits below.
// The layout follows the OpenDesign "attention inbox" board.

import { Scroll, View, signal } from "nsh";
import { Icon, type IconName } from "../components/icons";
import {
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../components/design";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcClient, RpcError } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, isDoneState } from "../lib/labels";
import type {
  Approval,
  ApprovalListResult,
  InboxSummary,
  Task,
  TaskListResult,
} from "../lib/types";
import { displayFamily, monoFamily, palette } from "../theme";

function approvalIcon(approval: Approval): IconName {
  const tool = String(approval.action?.tool ?? "");
  if (tool.includes("mail") || tool.includes("smtp") || tool.includes("im.")) return "mail";
  if (tool.includes("git") || tool.includes("pr")) return "git-branch";
  if (tool.includes("file") || tool.includes("doc") || tool.includes("fs.")) return "file-text";
  return "shield";
}

function shortTitle(task: Task): string {
  return task.title.length > 44 ? `${task.title.slice(0, 44)}…` : task.title;
}

function SectionHead(props: {
  label: string;
  count: number;
  action?: string;
  onAction?: () => void;
}) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingVertical: 2 }}>
      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>{props.label}</T>
      <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{String(props.count)}</Mono>
      <View style={{ flex: 1 }} />
      {props.action ? (
        <Pressable
          label={props.action}
          onPress={props.onAction}
          style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 2 }}
        >
          <T style={{ fontSize: 11, color: palette.text3 }}>{props.action}</T>
          <Icon name="chevron-right" size={12} color={palette.text3} />
        </Pressable>
      ) : null}
    </View>
  );
}

function Row(props: {
  title: string;
  sub: string;
  icon: IconName;
  tone: { color: string; background: string; line: string };
  trailing?: string;
  testID?: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      testID={props.testID}
      label={`打开 ${props.title}`}
      onPress={props.onPress}
      style={{
        minWidth: 0,
        borderRadius: 12,
        borderWidth: 1,
        borderColor: props.tone.line,
        backgroundColor: palette.surface,
        paddingHorizontal: 13,
        paddingVertical: 12,
        flexDirection: "row",
        alignItems: "center",
        gap: 11,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View
        style={{
          width: 34,
          height: 34,
          borderRadius: 9,
          backgroundColor: props.tone.background,
          borderWidth: 1,
          borderColor: props.tone.line,
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={props.icon} size={17} color={props.tone.color} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
        <T style={{ fontSize: 14, fontWeight: 500, lineHeight: 19 }} numberOfLines={1}>
          {props.title}
        </T>
        <T style={{ fontSize: 11, color: palette.text3 }} numberOfLines={1}>
          {props.sub}
        </T>
      </View>
      {props.trailing ? (
        <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{props.trailing}</Mono>
      ) : null}
      <Icon name="chevron-right" size={15} color="#4C5561" />
    </Pressable>
  );
}

const toneWait = { color: palette.wait, background: palette.waitSoft, line: palette.waitLine };
const toneRisk = { color: palette.red, background: palette.redSoft, line: palette.redLine };
const toneInfo = { color: palette.accent, background: palette.accentSoft, line: palette.accentLine };
const toneDone = { color: palette.green, background: palette.greenSoft, line: palette.greenLine };
const toneIdle = { color: palette.text2, background: palette.surface2, line: palette.line };

export function InboxScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onOpenApproval: (approvalId: string) => void;
  onOpenBrief: () => void;
  onOpenReceipt: (taskId: string) => void;
  onOpenVoice: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const tasks = signal<Task[]>([]);
  const approvals = signal<Approval[]>([]);
  const summary = signal<InboxSummary | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [taskResult, approvalResult, summaryResult] = await Promise.all([
        props.rpc.call<TaskListResult>("task.list", { limit: 80 }),
        props.rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 30 }),
        props.rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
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

  const pending = () => approvals().filter((item) => item.state === "pending");
  const taskById = (id: string) => tasks().find((task) => task.id === id);
  const needInput = () => tasks().filter((task) => task.state === "waiting_input");
  const silent = () =>
    tasks().filter(
      (task) =>
        task.state === "waiting_approval" && !pending().some((item) => item.task_id === task.id),
    );
  const completed = () => tasks().filter((task) => isDoneState(task.state));
  const anomalies = () => tasks().filter((task) => task.state === "failed");
  const decisionCount = () => pending().length + needInput().length;
  const used = () => summary()?.interruptions_today ?? 0;
  const max = () => summary()?.interruption_budget ?? 5;
  const dnd = () => summary()?.do_not_disturb === true;
  const isEmpty = () =>
    !pending().length && !needInput().length && !silent().length && !completed().length && !anomalies().length;

  return (
    <View testID="inbox-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader onBell={props.onOpenBrief} />
      <MobileTitle
        title="收件箱"
        meta={`${decisionCount()} 项等你决定 · 今天已打断 ${used()} 次`}
      />
      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingBottom: 18, gap: 16 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          <View
            style={{
              borderRadius: 10,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 12,
              paddingVertical: 10,
              gap: 6,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <T style={{ fontSize: 12, fontWeight: 500, color: palette.text2 }}>
                {`打断 ${used()} / ${max()}`}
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
                    width: `${Math.min(100, Math.round((used() / Math.max(1, max())) * 100))}%`,
                    height: 4,
                    borderRadius: 2,
                    backgroundColor: palette.wait,
                  }}
                />
              </View>
              <Pressable
                testID="inbox-brief-button"
                label="打开每日简报"
                onPress={props.onOpenBrief}
                style={{
                  minHeight: 24,
                  height: 24,
                  minWidth: 0,
                  paddingHorizontal: 4,
                  borderRadius: 4,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 2,
                }}
              >
                <T style={{ fontSize: 11, color: palette.text2 }}>简报</T>
                <Icon name="chevron-right" size={12} color={palette.text3} />
              </Pressable>
            </View>
            <T style={{ fontSize: 10.5, color: palette.text3 }}>
              {dnd() ? "免打扰 22:00 — 08:00 已开启 · 超预算合并进简报" : "免打扰未开启 · 超预算合并进简报"}
            </T>
          </View>

          {pending().length || needInput().length ? (
            <View style={{ gap: 8 }}>
              <SectionHead label="需要你决定" count={pending().length + needInput().length} action="全部" onAction={props.onOpenBrief} />
              {pending().map((approval) => {
                const task = taskById(approval.task_id);
                const risk = String(approval.risk);
                return (
                  <Row
                    key={approval.id}
                    title={task?.title ?? String(approval.action?.summary ?? "待审批动作")}
                    sub={`${risk} · 外部副作用 · ${approval.expires_at ? `${formatAgo(approval.expires_at)}过期` : "等待确认"} · ${approval.action?.reversible === false ? "不可撤销" : "可撤销"}`}
                    icon={approvalIcon(approval)}
                    tone={risk === "R3" || risk === "R4" ? toneRisk : toneWait}
                    trailing={formatAgo(approval.requested_at)}
                    testID={`inbox-approval-${approval.id}`}
                    onPress={() => props.onOpenApproval(approval.id)}
                  />
                );
              })}
              {needInput().map((task) => (
                <Row
                  key={task.id}
                  title={shortTitle(task)}
                  sub={`${task.mandate?.goal ?? "等待你补充上下文"} · ${formatAgo(task.created_at)}`}
                  icon="circle-help"
                  tone={toneInfo}
                  onPress={() => props.onOpenTask(task.id)}
                />
              ))}
            </View>
          ) : null}

          {silent().length ? (
            <View style={{ gap: 8 }}>
              <SectionHead label="已静默" count={silent().length} />
              {silent().slice(0, 3).map((task) => (
                <Row
                  key={task.id}
                  title={shortTitle(task)}
                  sub={`等待审批 · 已按打断预算静默 · ${formatAgo(task.created_at)}`}
                  icon="volume-x"
                  tone={toneIdle}
                  onPress={() => props.onOpenTask(task.id)}
                />
              ))}
            </View>
          ) : null}

          {completed().length ? (
            <View style={{ gap: 8 }}>
              <SectionHead label="已完成" count={completed().length} action="查看" onAction={props.onOpenBrief} />
              {completed()
                .slice(0, 4)
                .map((task) => (
                  <Row
                    key={task.id}
                    title={shortTitle(task)}
                    sub={`交付物与回执已生成 · ${task.mandate?.goal ?? "后台任务"}`}
                    icon="check"
                    tone={toneDone}
                    trailing={formatAgo(task.ended_at ?? task.created_at)}
                    onPress={() => props.onOpenReceipt(task.id)}
                  />
                ))}
            </View>
          ) : null}

          {anomalies().length ? (
            <View style={{ gap: 8 }}>
              <SectionHead label="异常" count={anomalies().length} />
              {anomalies().slice(0, 3).map((task) => (
                <Row
                  key={task.id}
                  title={shortTitle(task)}
                  sub="执行设备可能离线 · 任务已停止并保留回执"
                  icon="triangle-alert"
                  tone={toneRisk}
                  trailing={formatAgo(task.ended_at ?? task.created_at)}
                  onPress={() => props.onOpenTask(task.id)}
                />
              ))}
            </View>
          ) : null}

          {loaded() && isEmpty() ? (
            <EmptyState
              icon="inbox"
              title="收件箱是空的"
              detail="Agent 正在后台工作；需要你介入时会出现在这里。"
            />
          ) : null}

          <Pressable
            label="打开语音助手"
            onPress={props.onOpenVoice}
            style={{
              minHeight: 0,
              minWidth: 0,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
              paddingVertical: 2,
            }}
          >
            <Icon name="mic" size={13} color={palette.text3} />
            <T style={{ fontSize: 11, color: palette.text3 }}>语音助手 · 长按说话</T>
          </Pressable>
        </View>
      </Scroll>
    </View>
  );
}
