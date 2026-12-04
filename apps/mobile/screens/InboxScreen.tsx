// 05 · 手机 · 收件箱 — attention feed organised by what the user must do,
// not by conversation. Sections mirror the design: decisions, missing input,
// silenced/pending approvals, completed work and anomalies.

import { Scroll, View, signal } from "nsh";
import { Icon, type IconName } from "../components/icons";
import {
  Badge,
  Button,
  Chip,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Pressable,
  SectionHeader,
  T,
} from "../components/design";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcClient, RpcError } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, formatCost, isActiveState, isDoneState } from "../lib/labels";
import type {
  Approval,
  ApprovalListResult,
  Brief,
  InboxSummary,
  Task,
  TaskListResult,
} from "../lib/types";
import { fontSize, monoFamily, palette, radius } from "../theme";

function approvalIcon(approval: Approval): IconName {
  const tool = String(approval.action?.tool ?? "");
  if (tool.includes("mail") || tool.includes("smtp") || tool.includes("im.")) return "mail";
  if (tool.includes("git") || tool.includes("pr")) return "git-pull-request";
  if (tool.includes("file") || tool.includes("doc")) return "file-text";
  return "circle-dot";
}

function shortTitle(task: Task): string {
  return task.title.length > 44 ? `${task.title.slice(0, 44)}…` : task.title;
}

function DecisionCard(props: {
  approval: Approval;
  task?: Task;
  onOpen: () => void;
  onApprove: () => void;
}) {
  const summary =
    props.approval.action?.summary ||
    props.approval.action?.impact ||
    props.approval.action?.preview ||
    "等待你确认后才能继续。";
  return (
    <Pressable
      testID={`inbox-approval-${props.approval.id}`}
      label={`处理 ${props.task?.title ?? "审批"}`}
      onPress={props.onOpen}
      style={{
        minHeight: 0,
        minWidth: 0,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: "#4A3A1A",
        borderRadius: radius.lg,
        padding: 12,
        gap: 8,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <View
          style={{
            width: 28,
            height: 28,
            borderRadius: 7,
            backgroundColor: palette.accentSoft,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name={approvalIcon(props.approval)} size={14} color={palette.accent} />
        </View>
        <View style={{ flex: 1, gap: 2 }}>
          <T style={{ fontSize: 13.5, fontWeight: 600 }} numberOfLines={1}>
            {props.task?.title ?? "待审批动作"}
          </T>
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }} numberOfLines={1}>
            {`${props.approval.action?.tool ?? "动作"} · ${formatAgo(props.approval.requested_at)}`}
          </T>
        </View>
        <Badge
          label={String(props.approval.risk)}
          mono
          color={palette.accent}
          background={palette.accentSoft}
        />
      </View>
      <T style={{ fontSize: fontSize.meta, color: palette.text2, lineHeight: 16 }}>
        {summary}
      </T>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
        <T style={{ fontSize: fontSize.micro, color: palette.red }}>
          {props.approval.expires_at ? `${formatAgo(props.approval.expires_at)}失效` : "外部副作用"}
        </T>
        <View style={{ flexDirection: "row", gap: 6 }}>
          <Button label="查看" kind="secondary" size="sm" onPress={props.onOpen} />
          <Button label="批准" kind="primary" size="sm" onPress={props.onApprove} />
        </View>
      </View>
    </Pressable>
  );
}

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

  const pending = () => approvals().filter((item) => item.state === "pending");
  const taskById = (id: string) => tasks().find((task) => task.id === id);
  const needsDecision = () =>
    tasks().filter((task) => task.state === "waiting_input" || task.state === "blocked");
  const waitingApproval = () => tasks().filter((task) => task.state === "waiting_approval");
  const completed = () => tasks().filter((task) => isDoneState(task.state));
  const running = () => tasks().filter((task) => isActiveState(task.state));
  const anomalies = () => tasks().filter((task) => task.state === "failed");
  const decisionCount = () => pending().length + needsDecision().length;
  const isEmpty = () =>
    !pending().length && !needsDecision().length && !waitingApproval().length && !completed().length;

  const budgetNow = () => summary()?.interruptions_today ?? 0;
  const budgetMax = () => summary()?.interruption_budget ?? 5;

  return (
    <View testID="inbox-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader device="MacBook Pro" onBell={props.onOpenBrief} />
      <MobileTitle
        title="收件箱"
        meta={`Agent 在线 · ${running().length} 个任务运行中 · ${decisionCount()} 项需要你`}
        metaTone="green"
      />
      <View style={{ paddingHorizontal: 20, paddingTop: 10 }}>
        <View
          style={{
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
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>今日打断</T>
          <View style={{ flex: 1, flexDirection: "row", gap: 3 }}>
            {Array.from({ length: budgetMax() }).map((_, index) => (
              <View
                style={{
                  flex: 1,
                  height: 3,
                  borderRadius: 2,
                  backgroundColor: index < budgetNow() ? palette.accent : palette.surface3,
                }}
              />
            ))}
          </View>
          <T style={{ fontFamily: monoFamily, fontSize: fontSize.micro, color: palette.accent }}>
            {`${budgetNow()} / ${budgetMax()}`}
          </T>
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>免打扰 22:00</T>
        </View>
      </View>

      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 16, paddingBottom: 12, gap: 12 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          {pending().length || needsDecision().length ? (
            <View style={{ gap: 8 }}>
              <SectionHeader label="需要你决定" count={decisionCount()} tone="accent" />
              {pending()
                .slice(0, 3)
                .map((approval) => (
                  <DecisionCard
                    approval={approval}
                    task={taskById(approval.task_id)}
                    onOpen={() => props.onOpenApproval(approval.id)}
                    onApprove={() => props.onOpenApproval(approval.id)}
                  />
                ))}
              {needsDecision()
                .filter((task) => task.state === "waiting_input")
                .slice(0, 2)
                .map((task) => (
                  <Pressable
                    key={task.id}
                    label={`回答 ${task.title}`}
                    onPress={() => props.onOpenTask(task.id)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                      backgroundColor: palette.surface,
                      borderWidth: 1,
                      borderColor: palette.line,
                      borderRadius: radius.md + 2,
                      paddingHorizontal: 11,
                      paddingVertical: 9,
                    }}
                  >
                    <Icon name="circle-dot" size={13} color={palette.accent} />
                    <View style={{ flex: 1, gap: 2 }}>
                      <T style={{ fontSize: fontSize.body }} numberOfLines={1}>
                        {shortTitle(task)}
                      </T>
                      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {`等待输入 · ${formatAgo(task.created_at)}`}
                      </T>
                    </View>
                    <Chip label="去回答" onPress={() => props.onOpenTask(task.id)} />
                  </Pressable>
                ))}
            </View>
          ) : null}

          {waitingApproval().length ? (
            <View style={{ gap: 7 }}>
              <SectionHeader label="已静默 / 待批准" count={waitingApproval().length} />
              {waitingApproval()
                .slice(0, 4)
                .map((task) => (
                  <Pressable
                    key={task.id}
                    label={`查看 ${task.title}`}
                    onPress={() => props.onOpenTask(task.id)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 28,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 7,
                    }}
                  >
                    <Icon name="volume-x" size={12} color={palette.text3} />
                    <T style={{ flex: 1, fontSize: fontSize.label, color: palette.text2 }} numberOfLines={1}>
                      {shortTitle(task)}
                    </T>
                    <T style={{ fontFamily: monoFamily, fontSize: fontSize.micro, color: palette.text3 }}>
                      {formatAgo(task.created_at)}
                    </T>
                  </Pressable>
                ))}
            </View>
          ) : null}

          {completed().length ? (
            <View style={{ gap: 6 }}>
              <SectionHeader label="已完成" count={completed().length} />
              {completed()
                .slice(0, 2)
                .map((task) => (
                  <Pressable
                    key={task.id}
                    label={`查看回执 ${task.title}`}
                    onPress={() => props.onOpenReceipt(task.id)}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      height: 30,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 7,
                    }}
                  >
                    <Icon name="circle-check" size={13} color={palette.green} />
                    <T style={{ flex: 1, fontSize: fontSize.label + 0.5 }} numberOfLines={1}>
                      {`${shortTitle(task)} · ${formatAgo(task.ended_at ?? task.created_at)}`}
                    </T>
                    <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>查看回执</T>
                  </Pressable>
                ))}
              {completed().length > 2 ? (
                <Pressable
                  label="查看全部完成"
                  onPress={props.onOpenBrief}
                  style={{ minHeight: 0, minWidth: 0, flexDirection: "row", gap: 5, paddingLeft: 2 }}
                >
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                    {`还有 ${completed().length - 2} 项已完成`}
                  </T>
                  <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>查看全部 →</T>
                </Pressable>
              ) : null}
            </View>
          ) : null}

          {anomalies().length ? (
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 7,
                backgroundColor: palette.redSoft,
                borderWidth: 1,
                borderColor: "#43211E",
                borderRadius: 8,
                paddingHorizontal: 10,
                paddingVertical: 8,
              }}
            >
              <Icon name="triangle-alert" size={12} color={palette.red} />
              <T style={{ flex: 1, fontSize: fontSize.label, color: "#F3B0AA" }} numberOfLines={1}>
                {`${anomalies().length} 个任务失败，需要查看`}
              </T>
              <Pressable
                label="查看异常任务"
                onPress={() => props.onOpenTask(anomalies()[0].id)}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: fontSize.caption, color: palette.red }}>查看</T>
              </Pressable>
            </View>
          ) : null}

          {loaded() && isEmpty() ? (
            <EmptyState
              icon="inbox"
              title="收件箱是空的"
              detail="没有待决策、待审批或已完成的任务。新建任务后，进展会出现在这里。"
            />
          ) : null}

          {brief() ? (
            <Pressable
              testID="inbox-brief"
              label="打开每日简报"
              onPress={props.onOpenBrief}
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
              <Icon name="sparkles" size={13} color={palette.accent} />
              <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text2 }}>
                {`今日简报 · 完成 ${brief()!.completed} · 待决策 ${brief()!.pending_decisions} · 成本 ${formatCost(brief()!.cost_micros)}`}
              </T>
              <Icon name="chevron-right" size={12} color={palette.text3} />
            </Pressable>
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
              paddingVertical: 4,
            }}
          >
            <Icon name="mic" size={12} color={palette.text3} />
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>语音助手 · 长按说话</T>
          </Pressable>
        </View>
      </Scroll>
    </View>
  );
}
