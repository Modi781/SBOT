// 01 · 桌面 · 注意力收件箱 — the cockpit's default screen. The list is
// organised by what the user must do; the right inspector carries the full
// context and the approval actions.

import { Scroll, View, signal, windowSize } from "nsh";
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
  SectionHeader,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, isActiveState, isDoneState, stateLabel } from "../../lib/labels";
import type {
  Approval,
  ApprovalListResult,
  ApprovalRespondResult,
  InboxSummary,
  Task,
  TaskListResult,
} from "../../lib/types";
import { fontSize, monoFamily, palette, radius } from "../../theme";

function approvalIcon(approval: Approval): IconName {
  const tool = String(approval.action?.tool ?? "");
  if (tool.includes("mail") || tool.includes("smtp") || tool.includes("im.")) return "mail";
  if (tool.includes("git") || tool.includes("pr")) return "git-pull-request";
  if (tool.includes("file") || tool.includes("doc")) return "file-text";
  return "circle-dot";
}

function riskTone(risk: string) {
  return risk === "R3" || risk === "R4" ? palette.red : palette.accent;
}

function DecisionCard(props: {
  approval: Approval;
  task?: Task;
  selected: boolean;
  onSelect: () => void;
  onApprove: () => void;
  onReject: () => void;
}) {
  const summary =
    props.approval.action?.summary ||
    props.approval.action?.impact ||
    props.approval.action?.preview ||
    "等待确认后才能继续。";
  return (
    <Pressable
      label={`选择审批 ${props.task?.title ?? ""}`}
      onPress={props.onSelect}
      style={{
        minHeight: 0,
        minWidth: 0,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: props.selected ? "#4A3A1A" : palette.line,
        borderRadius: 12,
        padding: 12,
        gap: 8,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
        <View
          style={{
            width: 30,
            height: 30,
            borderRadius: 8,
            backgroundColor: palette.accentSoft,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name={approvalIcon(props.approval)} size={15} color={palette.accent} />
        </View>
        <View style={{ flex: 1, gap: 2 }}>
          <T style={{ fontSize: 14, fontWeight: 600 }} numberOfLines={1}>
            {props.task?.title ?? "待审批动作"}
          </T>
          <T style={{ fontSize: fontSize.body, color: palette.text3 }} numberOfLines={1}>
            {`${props.approval.action?.tool ?? "动作"} · ${formatAgo(props.approval.requested_at)} · ${props.task ? stateLabel(props.task.state) : "待审批"}`}
          </T>
        </View>
        <Badge
          label={`${props.approval.risk} 外部副作用`}
          color={riskTone(String(props.approval.risk))}
          background={String(props.approval.risk) === "R3" ? palette.redSoft : palette.accentSoft}
        />
        <Mono style={{ fontSize: fontSize.caption, color: palette.red }}>
          {props.approval.expires_at ? `${formatAgo(props.approval.expires_at)}失效` : ""}
        </Mono>
      </View>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          backgroundColor: palette.surface2,
          borderRadius: 7,
          paddingHorizontal: 11,
          paddingVertical: 9,
        }}
      >
        <Icon name="file-text" size={13} color={palette.text3} />
        <T style={{ flex: 1, fontSize: fontSize.body, color: palette.text2 }} numberOfLines={1}>
          {summary}
        </T>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
        <T style={{ fontSize: fontSize.meta, color: palette.text3 }} numberOfLines={1}>
          {`为什么需要你：外部副作用 · 策略 policy#${props.approval.id.replace(/[^a-zA-Z0-9]/g, "").slice(-2)}`}
        </T>
        <View style={{ flexDirection: "row", gap: 6 }}>
          <Button label="批准" kind="primary" size="sm" onPress={props.onApprove} />
          <Button label="修改后批准" kind="secondary" size="sm" onPress={props.onSelect} />
          <Button label="拒绝" kind="quiet" size="sm" onPress={props.onReject} />
        </View>
      </View>
    </Pressable>
  );
}

function SilentRow(props: { task: Task; onSelect: () => void }) {
  return (
    <Pressable
      label={`查看 ${props.task.title}`}
      onPress={props.onSelect}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 28,
        flexDirection: "row",
        alignItems: "center",
        gap: 9,
      }}
    >
      <Icon name="volume-x" size={13} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.body, color: palette.text2 }} numberOfLines={1}>
        {props.task.title}
      </T>
      <T style={{ fontSize: fontSize.meta, color: palette.text3 }}>{stateLabel(props.task.state)}</T>
      <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
        {formatAgo(props.task.created_at)}
      </Mono>
    </Pressable>
  );
}

function DoneRow(props: { task: Task; onOpenReceipt: () => void }) {
  return (
    <Pressable
      label={`打开回执 ${props.task.title}`}
      onPress={props.onOpenReceipt}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 30,
        flexDirection: "row",
        alignItems: "center",
        gap: 9,
      }}
    >
      <Icon name="circle-check" size={13} color={palette.green} />
      <T style={{ flex: 1, fontSize: fontSize.body }} numberOfLines={1}>
        {props.task.title}
      </T>
      <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
        {formatAgo(props.task.ended_at ?? props.task.created_at)}
      </Mono>
      <T style={{ fontSize: fontSize.meta, color: palette.accent }}>打开回执 →</T>
    </Pressable>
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
  const selected = signal<string | null>(null);
  const actionError = signal<string | null>(null);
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
      tasks.set(taskResult.tasks ?? []);
      approvals.set(approvalResult.approvals ?? []);
      summary.set(summaryResult);
      const pending = (approvalResult.approvals ?? []).filter((item) => item.state === "pending");
      if (!selected() && pending.length) selected.set(pending[0].id);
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
  const selectedApproval = () => approvals().find((item) => item.id === selected()) ?? pending()[0];
  const taskById = (id: string) => tasks().find((task) => task.id === id);
  const selectedTask = () => {
    const approval = selectedApproval();
    return approval ? taskById(approval.task_id) : undefined;
  };
  const waitingApproval = () => tasks().filter((task) => task.state === "waiting_approval");
  const completed = () => tasks().filter((task) => isDoneState(task.state));
  const anomalies = () => tasks().filter((task) => task.state === "failed");
  const running = () => tasks().filter((task) => isActiveState(task.state));
  const groups = () => summary()?.groups ?? [];
  const groupCount = (category: string) =>
    groups().find((group) => group.category === category)?.count ?? 0;

  async function respond(decision: "approve" | "reject") {
    const approval = selectedApproval();
    if (!approval) return;
    if (String(approval.risk) === "R3" || String(approval.risk) === "R4") {
      actionError.set("R3 高风险动作需要 6 位确认码，请在手机控制端完成。");
      return;
    }
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: approval.id,
        decision: decision === "approve" ? { kind: "approve" } : { kind: "reject", reason: "桌面端拒绝" },
      });
      actionError.set(null);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(caught instanceof Error ? caught.message : String(caught));
    }
  }

  const showInspector = () => windowSize().width >= 1160;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 24, gap: 14 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-end", justifyContent: "space-between" }}>
          <View style={{ gap: 6 }}>
            <T style={{ fontSize: fontSize.screen, fontWeight: 600, letterSpacing: -0.4 }}>收件箱</T>
            <T style={{ fontSize: fontSize.subtitle, color: palette.text2 }}>
              按「需要你做什么」组织，而不是按会话。
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <Mono style={{ fontSize: fontSize.meta, color: palette.text3 }}>
              {`${pending().length} 项需要决定 · ${waitingApproval().length} 项已静默 / 待批准`}
            </Mono>
            <Button label="每日简报" kind="secondary" size="sm" onPress={props.onOpenBrief} />
          </View>
        </View>

        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Chip label="全部" active onPress={() => undefined} />
          <Chip label="需决定" count={pending().length} onPress={() => undefined} />
          <Chip label="需补充" count={groupCount("needs_input")} onPress={() => undefined} />
          <Chip label="已静默 / 待批准" count={waitingApproval().length} onPress={() => undefined} />
          <Chip label="已完成" count={completed().length} onPress={() => undefined} />
          <Chip label="异常" count={anomalies().length} tone="danger" onPress={() => undefined} />
          <View style={{ flex: 1 }} />
          <T style={{ fontSize: fontSize.body, color: palette.text3 }}>按风险排序 ⌄</T>
        </View>

        {loading() && !loaded() ? <LoadingState /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 10, paddingBottom: 12 }}>
            {pending().length ? (
              <View style={{ gap: 8 }}>
                <SectionHeader label="需要你决定" count={pending().length} tone="accent" />
                {pending().map((approval) => (
                  <DecisionCard
                    approval={approval}
                    task={taskById(approval.task_id)}
                    selected={selected() === approval.id}
                    onSelect={() => selected.set(approval.id)}
                    onApprove={() => {
                      selected.set(approval.id);
                      void respond("approve");
                    }}
                    onReject={() => {
                      selected.set(approval.id);
                      void respond("reject");
                    }}
                  />
                ))}
              </View>
            ) : null}

            {waitingApproval().length ? (
              <View style={{ gap: 7, marginTop: 4 }}>
                <SectionHeader label="已静默 / 待批准" count={waitingApproval().length} />
                {waitingApproval().map((task) => (
                  <SilentRow key={task.id} task={task} onSelect={() => props.onOpenTask(task.id)} />
                ))}
              </View>
            ) : null}

            {completed().length ? (
              <View style={{ gap: 6, marginTop: 4 }}>
                <SectionHeader label="已完成" count={completed().length} />
                {completed()
                  .slice(0, 4)
                  .map((task) => (
                    <DoneRow
                      key={task.id}
                      task={task}
                      onOpenReceipt={() => props.onOpenReceipt(task.id)}
                    />
                  ))}
              </View>
            ) : null}

            {anomalies().length ? (
              <View style={{ gap: 7, marginTop: 4 }}>
                <SectionHeader label="异常" count={anomalies().length} />
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 9,
                    backgroundColor: palette.redSoft,
                    borderWidth: 1,
                    borderColor: "#43211E",
                    borderRadius: 9,
                    paddingHorizontal: 12,
                    paddingVertical: 10,
                  }}
                >
                  <Icon name="triangle-alert" size={14} color={palette.red} />
                  <T style={{ flex: 1, fontSize: fontSize.body, color: "#F3B0AA" }}>
                    {`${anomalies().length} 个任务失败，执行设备可能离线。`}
                  </T>
                  <Pressable
                    label="查看异常"
                    onPress={() => props.onOpenTask(anomalies()[0].id)}
                    style={{ minHeight: 0, minWidth: 0 }}
                  >
                    <T style={{ fontSize: fontSize.meta, color: palette.red }}>查看设备</T>
                  </Pressable>
                </View>
              </View>
            ) : null}

            {loaded() && !pending().length && !waitingApproval().length && !completed().length ? (
              <EmptyState
                icon="inbox"
                title="收件箱是空的"
                detail="Agent 正在后台工作；需要你介入时会出现在这里。"
                action={<Button label="远程控制" kind="secondary" size="sm" onPress={props.onOpenPairing} />}
              />
            ) : null}
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            backgroundColor: palette.surface,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 14,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.8 }}>
              上下文检查器
            </T>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <StatusDot color={palette.green} />
              <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                {`${running().length} 运行中`}
              </Mono>
            </View>
          </View>

          {selectedApproval() ? (
            <Scroll style={{ flex: 1 }}>
              <View style={{ gap: 14 }}>
                <View
                  style={{
                    backgroundColor: palette.surface2,
                    borderWidth: 1,
                    borderColor: palette.line,
                    borderRadius: 12,
                    padding: 15,
                    gap: 12,
                  }}
                >
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                    <RiskBadge risk={String(selectedApproval()!.risk)} />
                    <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                      {selectedApproval()!.id.slice(-6)}
                    </Mono>
                  </View>
                  <T style={{ fontSize: fontSize.title, fontWeight: 600, letterSpacing: -0.2 }}>
                    {selectedTask()?.title ?? "待审批动作"}
                  </T>
                  <T style={{ fontSize: fontSize.body, color: palette.text2, lineHeight: 18 }}>
                    {selectedApproval()!.action?.impact ||
                      selectedApproval()!.action?.summary ||
                      "外部副作用动作，需要你的确认后才会执行。"}
                  </T>
                  <View
                    style={{
                      backgroundColor: palette.bg,
                      borderRadius: 8,
                      padding: 11,
                      gap: 6,
                    }}
                  >
                    <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>工具</Mono>
                      <Mono style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                        {String(selectedApproval()!.action?.tool ?? "—")}
                      </Mono>
                    </View>
                    <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>请求时间</Mono>
                      <Mono style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                        {formatAgo(selectedApproval()!.requested_at)}
                      </Mono>
                    </View>
                    <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>过期</Mono>
                      <Mono style={{ fontSize: fontSize.caption, color: palette.red }}>
                        {selectedApproval()!.expires_at
                          ? formatAgo(selectedApproval()!.expires_at)
                          : "—"}
                      </Mono>
                    </View>
                    <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>可撤销</Mono>
                      <Mono style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                        {selectedApproval()!.action?.reversible === false ? "不可逆 · 写审计" : "可撤销 · 24h"}
                      </Mono>
                    </View>
                  </View>
                  <View style={{ gap: 6 }}>
                    <Button
                      label="批准并继续"
                      kind="primary"
                      size="md"
                      onPress={() => void respond("approve")}
                    />
                    <Button
                      label="修改后批准"
                      kind="secondary"
                      size="md"
                      onPress={() => selected.set(selectedApproval()!.id)}
                    />
                    <Button label="拒绝" kind="quiet" size="md" onPress={() => void respond("reject")} />
                  </View>
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    批准使用独立 6 位确认码 · 命令进入审计日志
                  </T>
                </View>

                <View style={{ gap: 6 }}>
                  <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                    审批记录
                  </T>
                  <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>发起</T>
                    <Mono style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                      {formatAgo(selectedApproval()!.requested_at)}
                    </Mono>
                  </View>
                  <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>策略</T>
                    <Mono style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                      {`policy#${selectedApproval()!.id.replace(/[^a-zA-Z0-9]/g, "").slice(-2)}`}
                    </Mono>
                  </View>
                  <View style={{ flexDirection: "row", justifyContent: "space-between" }}>
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>状态</T>
                    <Mono style={{ fontSize: fontSize.caption, color: palette.accent }}>
                      {stateLabel(selectedApproval()!.state)}
                    </Mono>
                  </View>
                </View>
              </View>
            </Scroll>
          ) : (
            <EmptyState icon="check-check" title="没有待审批动作" detail="Agent 在策略范围内自主执行。" compact />
          )}
        </View>
      ) : null}
    </View>
  );
}
