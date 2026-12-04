import { Scroll, Text, View, signal } from "nsh";
import { ApprovalInboxCard } from "../components/InboxCards";
import {
  Badge,
  Button,
  Card,
  ErrorState,
  Icon,
  IconTile,
  KeyValueRow,
  LoadingState,
  PageHeader,
  Pressable,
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
import type { Receipt, ReceiptUndoResult, TaskGetResult } from "../lib/types";
import {
  eventLabel,
  eventSummary,
  formatAgo,
  formatClock,
  formatCost,
  formatDuration,
  formatExpiry,
  shortId,
  stateColor,
  stateLabel,
} from "../lib/labels";

const QUIET_EVENTS = new Set(["run_delta", "notification_created", "notification_updated"]);

export function TaskDetailScreen(props: {
  taskId: string;
  rpc: RpcClient;
  onBack: () => void;
  onOpenApproval: (taskId: string, approvalId: string) => void;
  onAuthRequired: () => void;
}) {
  const data = signal<TaskGetResult | null>(null);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const busy = signal(false);
  const stopArmed = signal(false);
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!data()) loading.set(true);
    try {
      const result = await props.rpc.call<TaskGetResult>("task.get", { task_id: props.taskId });
      data.set(result);
      error.set(null);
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

  async function stopTask() {
    if (!stopArmed()) {
      stopArmed.set(true);
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call("task.stop", { task_id: props.taskId });
      stopArmed.set(false);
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

  async function undo(index?: number) {
    busy.set(true);
    actionError.set(null);
    try {
      const result = await props.rpc.call<ReceiptUndoResult>("receipt.undo", {
        task_id: props.taskId,
        ...(index === undefined ? {} : { action_index: index }),
      });
      if (result?.failures?.length) {
        actionError.set(`部分撤销失败：${result.failures.join("；")}`);
      }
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

  const pendingApprovals = () => (data()?.approvals ?? []).filter((item) => item.state === "pending");
  const receipt = () => data()?.receipt ?? null;
  const canUndo = (value: Receipt | null) => {
    if (!value || value.state !== "available") return false;
    return !value.undo_expires_at || Date.parse(value.undo_expires_at) > Date.now();
  };
  const events = () =>
    (data()?.events ?? [])
      .filter((event) => !QUIET_EVENTS.has(String(event.kind)))
      .slice()
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0))
      .slice(-50);
  const totalCost = () =>
    (receipt()?.actions ?? []).reduce((total, action) => total + Number(action.cost_micros ?? 0), 0);
  const finished = () =>
    data() ? ["done", "failed", "cancelled", "rejected"].includes(data()!.task.state) : false;

  function eventTone(kind: string): string {
    if (kind === "tool_call_finished" || kind === "artifact_created" || kind === "receipt_created") {
      return palette.green;
    }
    if (kind === "approval_requested") return palette.accent;
    if (kind === "approval_decided") return palette.accent;
    if (kind === "task_state_changed") return palette.text2;
    return palette.text3;
  }

  function eventIcon(
    kind: string,
  ): "check" | "alert" | "terminal" | "mail" | "doc" | "clock" | "spark" | "shield" | "play" {
    if (kind === "tool_call_finished") return "check";
    if (kind === "approval_requested") return "alert";
    if (kind === "approval_decided") return "shield";
    if (kind === "artifact_created" || kind === "receipt_created") return "doc";
    if (kind === "tool_call_started") return "terminal";
    if (kind === "run_started") return "play";
    return "clock";
  }

  return (
    <View testID="task-detail-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <PageHeader
        compact
        title="任务"
        subtitle={data() ? `${shortId(data()!.task.id)} · ${formatAgo(data()!.task.created_at)}` : "加载中…"}
        back={props.onBack}
        actions={
          <>
            <Pressable
              label="刷新任务"
              testID="detail-refresh"
              onPress={() => void load()}
              style={{
                width: 40,
                height: 40,
                borderRadius: radius.md,
                borderWidth: 1,
                borderColor: palette.line,
                alignItems: "center",
                justifyContent: "center",
                backgroundColor: palette.surface,
              }}
            >
              <Icon name="refresh" size={17} color={palette.text2} />
            </Pressable>
            {!finished() ? (
              <Pressable
                label="更多"
                testID="detail-stop"
                onPress={() => void stopTask()}
                style={{
                  width: 40,
                  height: 40,
                  borderRadius: radius.md,
                  borderWidth: 1,
                  borderColor: stopArmed() ? "rgba(242,114,106,0.6)" : palette.line,
                  alignItems: "center",
                  justifyContent: "center",
                  backgroundColor: stopArmed() ? color.redSurface : palette.surface,
                }}
              >
                <Icon name="stop" size={13} color={palette.red} />
              </Pressable>
            ) : null}
          </>
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 760 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 40,
            gap: wide ? space.sm : space.md,
          }}
        >
          {loading() && !data() ? <LoadingState /> : null}
          {error() && !data() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && data() ? (
            <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{error()}</Text>
          ) : null}

          {data() ? (
            <>
              <View style={{ gap: 7, paddingTop: wide ? 2 : 8 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                  <View
                    style={{
                      width: 8,
                      height: 8,
                      borderRadius: radius.pill,
                      backgroundColor: stateColor(data()!.task.state),
                    }}
                  />
                  <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                    {stateLabel(data()!.task.state)}
                  </Text>
                  {stopArmed() ? (
                    <Text style={{ fontSize: captionSize(wide), color: palette.red }}>
                      再次点击停止并保留回执
                    </Text>
                  ) : null}
                </View>
                <Text
                  style={{
                    fontSize: wide ? 24 : 29,
                    lineHeight: wide ? 31 : 36,
                    fontWeight: 600,
                    color: palette.text,
                    letterSpacing: -0.4,
                  }}
                >
                  {data()!.task.title}
                </Text>
                <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
                  <Badge text={String(data()!.task.mandate?.autonomy ?? "L2")} color={palette.text2} />
                  <Badge text={`风险上限 ${data()!.task.mandate?.risk_ceiling ?? "R2"}`} />
                  {data()!.runs?.[0]?.model ? (
                    <Badge text={String(data()!.runs[0].model)} color={palette.text3} />
                  ) : null}
                </View>
              </View>

              {pendingApprovals().length ? (
                <View testID="detail-approvals" style={{ gap: space.sm }}>
                  {pendingApprovals().map((approval) => (
                    <ApprovalInboxCard
                      approval={approval}
                      rpc={props.rpc}
                      onOpen={() => props.onOpenApproval(props.taskId, approval.id)}
                      onChanged={() => void load()}
                      onAuthRequired={props.onAuthRequired}
                    />
                  ))}
                </View>
              ) : null}

              {data()!.task.mandate?.goal ? (
                <Card>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>任务目标</Text>
                  <Text
                    testID="task-prompt"
                    style={{
                      fontSize: smallSize(wide),
                      lineHeight: smallSize(wide) + 7,
                      color: palette.text2,
                    }}
                  >
                    {String(data()!.task.mandate?.goal)}
                  </Text>
                </Card>
              ) : null}

              <View testID="detail-timeline" style={{ gap: wide ? 6 : 9 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8, marginTop: space.sm }}>
                  <Text style={{ flex: 1, fontSize: sectionSizeLocal(wide), fontWeight: 600, color: palette.text }}>
                    执行步骤
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                    {events().length} 个事件
                  </Text>
                </View>
                {events().length === 0 ? (
                  <Text style={{ fontSize: smallSize(wide), color: palette.text3 }}>暂无事件。</Text>
                ) : (
                  <View style={{ gap: 0 }}>
                    {events().map((event, index) => (
                      <View
                        style={{ flexDirection: "row", gap: 10, alignItems: "flex-start" }}
                      >
                        <View style={{ width: 20, alignItems: "center" }}>
                          <View
                            style={{
                              width: wide ? 18 : 22,
                              height: wide ? 18 : 22,
                              borderRadius: radius.pill,
                              borderWidth: 1,
                              borderColor: eventTone(event.kind),
                              backgroundColor: palette.bg,
                              alignItems: "center",
                              justifyContent: "center",
                              marginTop: 2,
                            }}
                          >
                            <Icon name={eventIcon(event.kind)} size={wide ? 10 : 12} color={eventTone(event.kind)} />
                          </View>
                          {index < events().length - 1 ? (
                            <View
                              style={{
                                width: 1,
                                flex: 1,
                                minHeight: wide ? 18 : 24,
                                backgroundColor: palette.line,
                              }}
                            />
                          ) : null}
                        </View>
                        <View style={{ flex: 1, paddingBottom: wide ? 10 : 14, gap: 2, minWidth: 0 }}>
                          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                            <Text
                              style={{
                                flex: 1,
                                fontSize: smallSize(wide),
                                fontWeight: 600,
                                color: palette.text,
                                numberOfLines: 2,
                              }}
                            >
                              {eventSummary(event)}
                            </Text>
                            <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                              {formatClock(event.ts)}
                            </Text>
                          </View>
                          <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                            {eventLabel(event.kind)}
                          </Text>
                        </View>
                      </View>
                    ))}
                  </View>
                )}
              </View>

              <View testID="detail-receipt" style={{ gap: space.sm, marginTop: space.sm }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Text style={{ flex: 1, fontSize: sectionSizeLocal(wide), fontWeight: 600, color: palette.text }}>
                    行动回执
                  </Text>
                  {receipt() ? (
                    <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                      {receipt()!.actions.length} 个动作 · {formatCost(totalCost())}
                    </Text>
                  ) : null}
                </View>
                {!receipt() ? (
                  <Card>
                    <Text style={{ fontSize: smallSize(wide), color: palette.text3 }}>
                      任务尚未产生回执；执行工具后会记录可撤销动作。
                    </Text>
                  </Card>
                ) : (
                  <Card>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
                      <View
                        style={{
                          width: 34,
                          height: 34,
                          borderRadius: 10,
                          backgroundColor: color.greenSurface,
                          borderWidth: 1,
                          borderColor: "rgba(95,217,168,0.4)",
                          alignItems: "center",
                          justifyContent: "center",
                        }}
                      >
                        <Icon name="check" size={17} color={palette.green} />
                      </View>
                      <View style={{ flex: 1, gap: 1 }}>
                        <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                          {receipt()!.state === "available"
                            ? "可撤销窗口内"
                            : receipt()!.state === "undone"
                              ? "已撤销"
                              : receipt()!.state === "expired"
                                ? "撤销窗口已关闭"
                                : "回执已记录"}
                        </Text>
                        <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                          {receipt()!.undo_expires_at
                            ? `${formatExpiry(receipt()!.undo_expires_at)} · 审计可追溯`
                            : "不可逆动作已写入审计日志"}
                        </Text>
                      </View>
                    </View>

                    <View style={{ gap: 0 }}>
                      {receipt()!.actions.map((action, index) => (
                        <View
                          style={{
                            flexDirection: "row",
                            alignItems: "center",
                            gap: 9,
                            paddingVertical: wide ? 7 : 10,
                            borderTopWidth: index === 0 ? 0 : 1,
                            borderTopColor: palette.lineSoft,
                          }}
                        >
                          <Icon
                            name={
                              action.compensated
                                ? "check"
                                : action.reversible
                                  ? "undo"
                                  : "alert"
                            }
                            size={wide ? 13 : 15}
                            color={
                              action.compensated
                                ? palette.green
                                : action.reversible
                                  ? palette.accent
                                  : palette.red
                            }
                          />
                          <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                            <Text
                              style={{
                                fontSize: smallSize(wide),
                                fontWeight: 500,
                                color: palette.text,
                                numberOfLines: 2,
                              }}
                            >
                              {action.summary || action.tool || "动作"}
                            </Text>
                            <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                              {action.tool ?? "tool"} · {formatDuration(action.duration_ms)} ·{" "}
                              {formatCost(action.cost_micros)}
                            </Text>
                          </View>
                          {action.compensated ? (
                            <Badge text="已撤销" color={palette.text3} />
                          ) : action.reversible === false ? (
                            <Badge text="不可逆" color={palette.red} background={color.redSurface} />
                          ) : canUndo(receipt()) ? (
                            <Button
                              testID={`receipt-undo-${index}`}
                              label="撤销"
                              compact
                              kind="quiet"
                              onPress={() => void undo(index)}
                              disabled={busy()}
                            />
                          ) : null}
                        </View>
                      ))}
                    </View>

                    {canUndo(receipt()) ? (
                      <Button
                        testID="receipt-undo-all"
                        label="撤销全部可逆动作"
                        kind="danger"
                        onPress={() => void undo()}
                        disabled={busy()}
                      />
                    ) : (
                      <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                        {receipt()!.state === "undone"
                          ? "所有可逆动作已撤销。"
                          : "撤销窗口已关闭或回执不可逆。"}
                      </Text>
                    )}
                  </Card>
                )}
              </View>

              <Card tone="quiet">
                <KeyValueRow label="任务 ID" value={data()!.task.id} mono />
                <KeyValueRow label="创建" value={formatAgo(data()!.task.created_at)} />
                {data()!.task.ended_at ? (
                  <KeyValueRow label="结束" value={formatAgo(data()!.task.ended_at)} />
                ) : null}
                <KeyValueRow label="运行次数" value={String(data()!.runs?.length ?? 0)} />
              </Card>

              {actionError() ? (
                <Text
                  testID="detail-action-error"
                  style={{ fontSize: smallSize(wide), color: palette.red }}
                >
                  {actionError()}
                </Text>
              ) : null}

              <View style={{ flexDirection: "row", gap: space.sm }}>
                <View style={{ flex: 1 }}>
                  <Button label="立即刷新" onPress={() => void load()} kind="secondary" />
                </View>
                {!finished() ? (
                  <View style={{ flex: 1 }}>
                    <Button
                      label={stopArmed() ? "确认停止任务" : "停止任务"}
                      onPress={() => void stopTask()}
                      kind="danger"
                      disabled={busy()}
                    />
                  </View>
                ) : null}
              </View>
            </>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}

function sectionSizeLocal(wide: boolean): number {
  return wide ? 14 : 16.5;
}
