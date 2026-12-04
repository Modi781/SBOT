import { Scroll, Text, View, signal } from "nsh";
import { ApprovalCard } from "../components/ApprovalCard";
import {
  Badge,
  Button,
  Card,
  Divider,
  ErrorState,
  KeyValueRow,
  LoadingState,
  ScreenHeader,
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
  riskLabel,
  shortId,
  stateColor,
  stateLabel,
} from "../lib/labels";
import { fontSize, monoFamily, palette, radius, space } from "../theme";

export function TaskDetailScreen(props: {
  taskId: string;
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const data = signal<TaskGetResult | null>(null);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const busy = signal(false);
  const stopArmed = signal(false);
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
      .slice()
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0))
      .slice(-60);

  return (
    <View testID="task-detail-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader
        title="任务详情"
        subtitle={data() ? `任务 ${shortId(data()!.task.id)}` : "加载中…"}
        onBack={props.onBack}
        right={<Button label="刷新" compact onPress={() => void load()} testID="detail-refresh" />}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.md }}>
          {loading() && !data() ? <LoadingState /> : null}
          {error() && !data() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && data() ? (
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.red }}>{error()}</Text>
          ) : null}

          {data() ? (
            <>
              <Card testID="task-summary">
                <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                  <Badge
                    text={stateLabel(data()!.task.state)}
                    color={stateColor(data()!.task.state)}
                    background={palette.surface3}
                  />
                  {data()!.task.mandate?.risk_ceiling ? (
                    <Badge
                      text={riskLabel(data()!.task.mandate?.risk_ceiling)}
                      color={palette.text2}
                      background={palette.surface3}
                    />
                  ) : null}
                  <Text style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3, textAlign: "right" }}>
                    创建于 {formatAgo(data()!.task.created_at)}
                  </Text>
                </View>
                <Text style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}>
                  {data()!.task.title}
                </Text>
                {data()!.task.mandate?.goal ? (
                  <Text
                    testID="task-prompt"
                    style={{ fontSize: fontSize.body + 1, color: palette.text2, lineHeight: 20 }}
                  >
                    {data()!.task.mandate?.goal}
                  </Text>
                ) : null}
                <Divider />
                <KeyValueRow label="状态" value={stateLabel(data()!.task.state)} />
                <KeyValueRow
                  label="自主级别"
                  value={String(data()!.task.mandate?.autonomy ?? "L2")}
                />
                <KeyValueRow
                  label="风险上限"
                  value={riskLabel(data()!.task.mandate?.risk_ceiling)}
                />
                {data()!.runs?.[0]?.model ? (
                  <KeyValueRow label="模型" value={String(data()!.runs[0].model)} mono />
                ) : null}
                {data()!.task.ended_at ? (
                  <KeyValueRow label="结束于" value={formatAgo(data()!.task.ended_at)} />
                ) : null}
              </Card>

              {actionError() ? (
                <View
                  testID="detail-action-error"
                  style={{
                    padding: space.md,
                    borderRadius: radius.md,
                    borderWidth: 1,
                    borderColor: palette.red,
                    backgroundColor: palette.surface,
                  }}
                >
                  <Text style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
                    {actionError()}
                  </Text>
                </View>
              ) : null}

              <View style={{ flexDirection: "row", gap: space.sm }}>
                <View style={{ flex: 1 }}>
                  <Button
                    testID="detail-refresh-now"
                    label="立即刷新"
                    onPress={() => void load()}
                    kind="secondary"
                  />
                </View>
                {!["done", "failed", "cancelled", "rejected"].includes(data()!.task.state) ? (
                  <View style={{ flex: 1 }}>
                    <Button
                      testID="detail-stop"
                      label={stopArmed() ? "确认停止任务" : "停止任务"}
                      onPress={() => void stopTask()}
                      kind="danger"
                      disabled={busy()}
                    />
                  </View>
                ) : null}
              </View>

              {pendingApprovals().length ? (
                <View testID="detail-approvals" style={{ gap: space.sm }}>
                  <Text role="header" style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}>
                    待审批
                  </Text>
                  {pendingApprovals().map((approval) => (
                    <ApprovalCard
                      approval={approval}
                      rpc={props.rpc}
                      onChanged={() => void load()}
                      onAuthRequired={props.onAuthRequired}
                    />
                  ))}
                </View>
              ) : null}

              <View testID="detail-timeline" style={{ gap: space.sm }}>
                <Text role="header" style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}>
                  时间线
                </Text>
                {events().length === 0 ? (
                  <Text style={{ fontSize: fontSize.caption + 1, color: palette.text3 }}>
                    暂无事件。
                  </Text>
                ) : (
                  <Card>
                    {events().map((event) => (
                      <View
                        style={{
                          flexDirection: "row",
                          gap: space.sm,
                          paddingVertical: 4,
                          alignItems: "flex-start",
                        }}
                      >
                        <Text
                          style={{
                            width: 56,
                            fontSize: fontSize.caption,
                            color: palette.text3,
                            fontFamily: monoFamily,
                            textAlign: "right",
                            lineHeight: 18,
                          }}
                        >
                          {formatClock(event.ts)}
                        </Text>
                        <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
                          <Text
                            style={{
                              fontSize: fontSize.caption + 1,
                              fontWeight: 600,
                              color: palette.text2,
                              lineHeight: 18,
                            }}
                          >
                            {eventLabel(event.kind)}
                          </Text>
                          <Text
                            style={{
                              fontSize: fontSize.body,
                              color: palette.text,
                              lineHeight: 18,
                            }}
                          >
                            {eventSummary(event)}
                          </Text>
                        </View>
                      </View>
                    ))}
                  </Card>
                )}
              </View>

              <View testID="detail-receipt" style={{ gap: space.sm }}>
                <Text role="header" style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}>
                  回执
                </Text>
                {!receipt() ? (
                  <Text style={{ fontSize: fontSize.caption + 1, color: palette.text3 }}>
                    任务尚未产生回执。
                  </Text>
                ) : (
                  <Card>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                      <Badge
                        text={stateLabel(receipt()!.state)}
                        color={stateColor(receipt()!.state)}
                        background={palette.surface3}
                      />
                      <Text style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                        {receipt()!.undo_expires_at
                          ? `撤销窗口：${formatExpiry(receipt()!.undo_expires_at)}`
                          : "没有撤销窗口"}
                      </Text>
                    </View>
                    {(receipt()!.actions ?? []).length === 0 ? (
                      <Text style={{ fontSize: fontSize.caption + 1, color: palette.text3 }}>
                        没有可撤销的动作。
                      </Text>
                    ) : (
                      receipt()!.actions.map((action, index) => (
                        <View
                          style={{
                            paddingVertical: space.sm,
                            borderTopWidth: index === 0 ? 0 : 1,
                            borderTopColor: palette.line,
                            gap: 4,
                          }}
                        >
                          <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                            <Text
                              style={{
                                flex: 1,
                                fontSize: fontSize.body,
                                fontWeight: 600,
                                color: palette.text,
                              }}
                            >
                              {action.summary || action.tool || "动作"}
                            </Text>
                            <Badge
                              text={
                                action.compensated
                                  ? "已撤销"
                                  : action.reversible
                                    ? "可逆"
                                    : "不可逆"
                              }
                              color={
                                action.compensated
                                  ? palette.text3
                                  : action.reversible
                                    ? palette.green
                                    : palette.red
                              }
                              background={palette.surface3}
                            />
                          </View>
                          <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                            {action.tool ?? "tool"} · {formatDuration(action.duration_ms)} ·{" "}
                            {formatCost(action.cost_micros)} · {formatAgo(action.at)}
                          </Text>
                          {action.affected ? (
                            <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                              影响：{action.affected}
                            </Text>
                          ) : null}
                          {!action.compensated && action.reversible && canUndo(receipt()) ? (
                            <Button
                              testID={`receipt-undo-${index}`}
                              label="撤销此动作"
                              compact
                              kind="secondary"
                              onPress={() => void undo(index)}
                              disabled={busy()}
                            />
                          ) : null}
                        </View>
                      ))
                    )}
                    {canUndo(receipt()) ? (
                      <Button
                        testID="receipt-undo-all"
                        label="撤销全部可逆动作"
                        kind="danger"
                        onPress={() => void undo()}
                        disabled={busy()}
                      />
                    ) : (
                      <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                        {receipt()!.state === "undone"
                          ? "所有可逆动作已撤销。"
                          : "撤销窗口已关闭或回执不可逆。"}
                      </Text>
                    )}
                  </Card>
                )}
              </View>
            </>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
