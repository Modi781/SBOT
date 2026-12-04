// 21 · 手机 · 行动回执 — what the Agent did, which actions can still be
// undone within the receipt window, and which effects are already permanent.

import { Scroll, Text, View, signal } from "nsh";
import { Icon } from "../components/icons";
import {
  Button,
  EmptyState,
  ErrorBanner,
  IconButton,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../components/design";
import { MobileHeaderBar, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type {
  ReceiptAction,
  ReceiptUndoResult,
  Task,
  TaskGetResult,
} from "../lib/types";
import {
  formatAgo,
  formatClock,
  formatCost,
  formatDuration,
  stateLabel,
} from "../lib/labels";
import { monoFamily, palette, radius } from "../theme";

function clip(value: string | undefined, max: number): string {
  const text = (value ?? "").trim();
  if (!text) return "任务";
  return text.length > max ? `${text.slice(0, max)}…` : text;
}

function remainingText(timestamp: string | null | undefined): string {
  if (!timestamp) return "24 小时内可撤销";
  const time = Date.parse(timestamp);
  if (Number.isFinite(time) && time <= Date.now()) return "撤销窗口已过期";
  const value = formatAgo(timestamp);
  if (value === "—") return "24 小时内可撤销";
  return `剩余 ${value.replace(/后$/, "")}`;
}

export function ReceiptScreen(props: {
  rpc: RpcClient;
  taskId: string;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const detail = signal<TaskGetResult | null>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const busyIndex = signal<number | null>(null);
  const busyAll = signal(false);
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

  function reportFailure(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  const task = (): Task | null => detail()?.task ?? null;
  const receipt = () => detail()?.receipt ?? null;
  const actions = (): ReceiptAction[] => receipt()?.actions ?? [];
  const totalCost = () =>
    actions().reduce((sum, action) => sum + (action.cost_micros ?? 0), 0);
  const totalDuration = () =>
    actions().reduce((sum, action) => sum + (action.duration_ms ?? 0), 0);
  const reversible = () =>
    actions()
      .map((action, index) => ({ action, index }))
      .filter((item) => item.action.reversible && !item.action.compensated);
  const irreversible = () => actions().filter((action) => !action.reversible);
  const undoWindowOpen = () => {
    const current = receipt();
    if (!current || current.state !== "available") return false;
    if (!current.undo_expires_at) return true;
    const time = Date.parse(current.undo_expires_at);
    return !Number.isFinite(time) || time > Date.now();
  };

  async function undoOne(index: number) {
    if (busyAll() || busyIndex() !== null) return;
    busyIndex.set(index);
    actionError.set(null);
    notice.set(null);
    try {
      const result = await props.rpc.call<ReceiptUndoResult>("receipt.undo", {
        task_id: props.taskId,
        action_index: index,
      });
      if (result.failures?.length) {
        actionError.set(`撤销失败：${result.failures.join("；")}`);
      } else {
        notice.set("已撤销该动作。");
      }
      await load();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busyIndex.set(null);
    }
  }

  async function undoAll() {
    if (busyAll() || busyIndex() !== null) return;
    busyAll.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      const result = await props.rpc.call<ReceiptUndoResult>("receipt.undo", {
        task_id: props.taskId,
      });
      if (result.failures?.length) {
        actionError.set(`部分撤销失败：${result.failures.join("；")}`);
      } else {
        notice.set(`已撤销 ${result.undone ?? 0} 个可逆动作。`);
      }
      await load();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busyAll.set(false);
    }
  }

  const busy = () => busyAll() || busyIndex() !== null;

  return (
    <View testID="receipt-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar
        title="行动回执"
        onBack={props.onBack}
        right={<IconButton icon="more-horizontal" label="更多回执操作" />}
      />
      <MobileTitle
        title="行动回执"
        meta={`${clip(task()?.title, 34)} · ${formatAgo(receipt()?.created_at)} · ${formatCost(totalCost())}`}
        metaTone="green"
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingTop: 10, paddingHorizontal: 20, paddingBottom: 14, gap: 11 }}>
          {loading() && !detail() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          {loaded() && !receipt() ? (
            <EmptyState
              icon="file-text"
              title="暂无回执"
              detail="任务完成后会生成回执，可在这里查看动作并撤销。"
              action={<Button label="返回" kind="secondary" onPress={props.onBack} />}
            />
          ) : null}

          {receipt() ? (
            <View style={{ gap: 11 }}>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 10,
                  padding: 10,
                }}
              >
                <View
                  style={{
                    width: 34,
                    height: 34,
                    borderRadius: radius.md,
                    backgroundColor: palette.greenSoft,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  <Icon name="circle-check" size={18} color={palette.green} />
                </View>
                <View style={{ flex: 1, gap: 2, minWidth: 0 }}>
                  <Text
                    style={{
                      fontSize: 14,
                      fontWeight: 600,
                      color: palette.text,
                      numberOfLines: 1,
                    }}
                  >
                    {`${stateLabel(receipt()!.state)} · ${actions()[0]?.summary ?? "完成动作"}`}
                  </Text>
                  <Text style={{ fontSize: 8.5, color: palette.text3, numberOfLines: 1 }}>
                    {`${actions().length} 个动作 · ${formatAgo(receipt()!.created_at)}${totalDuration() > 0 ? ` · ${formatDuration(totalDuration())}` : ""}`}
                  </Text>
                </View>
                <Mono style={{ fontSize: 10, color: palette.text2 }}>
                  {formatCost(totalCost())}
                </Mono>
              </View>

              <View style={{ gap: 7 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                  <T style={{ flex: 1, fontSize: 10, fontWeight: 600, color: palette.green }}>
                    {`可撤销动作 · ${reversible().length}`}
                  </T>
                  <T style={{ fontSize: 8, color: palette.text3 }}>24h 内可撤销</T>
                </View>
                {reversible().length === 0 ? (
                  <T style={{ fontSize: 8.5, color: palette.text3 }}>没有可撤销动作。</T>
                ) : null}
                {reversible().map((item) => (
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
                    <View style={{ flex: 1, gap: 3, minWidth: 0 }}>
                      <Text
                        style={{
                          fontSize: 9.5,
                          color: palette.text2,
                          numberOfLines: 1,
                        }}
                      >
                        {item.action.summary || item.action.tool || "动作"}
                      </Text>
                      <Mono style={{ fontSize: 7.5, color: palette.text3 }}>
                        {remainingText(receipt()!.undo_expires_at)}
                      </Mono>
                    </View>
                    <Pressable
                      testID={`receipt-undo-${item.index}`}
                      label={`撤销 ${item.action.summary ?? "动作"}`}
                      onPress={() => void undoOne(item.index)}
                      disabled={!undoWindowOpen() || busy()}
                      style={{
                        height: 26,
                        minHeight: 26,
                        minWidth: 0,
                        paddingHorizontal: 9,
                        borderRadius: radius.sm,
                        backgroundColor: palette.accentSoft,
                        alignItems: "center",
                        justifyContent: "center",
                      }}
                    >
                      <T style={{ fontSize: 8, fontWeight: 600, color: palette.accent }}>
                        {busyIndex() === item.index ? "撤销中…" : "撤销"}
                      </T>
                    </Pressable>
                  </View>
                ))}
              </View>

              {irreversible().length ? (
                <View
                  style={{
                    backgroundColor: palette.redSoft,
                    borderWidth: 1,
                    borderColor: "#43211E",
                    borderRadius: 9,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                    gap: 5,
                  }}
                >
                  <T style={{ fontSize: 9, fontWeight: 600, color: palette.red }}>
                    {`不可逆动作 · ${irreversible().length}`}
                  </T>
                  {irreversible().map((action) => (
                    <Text
                      style={{
                        fontSize: 8.5,
                        color: palette.text2,
                        numberOfLines: 2,
                      }}
                    >
                      {action.summary || action.tool || "不可逆动作"}
                    </Text>
                  ))}
                </View>
              ) : null}

              <View style={{ gap: 2 }}>
                <T style={{ fontSize: 10, fontWeight: 600, color: palette.text3 }}>
                  执行步骤
                </T>
                {actions().map((action) => (
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "flex-start",
                      gap: 7,
                      paddingVertical: 3,
                    }}
                  >
                    <Icon name="circle-check" size={10} color={palette.green} />
                    <View style={{ flex: 1, gap: 1, minWidth: 0 }}>
                      <Text
                        style={{
                          fontSize: 8.5,
                          color: palette.text2,
                          numberOfLines: 2,
                        }}
                      >
                        {action.summary || action.tool || "动作"}
                      </Text>
                      <Text
                        style={{
                          fontFamily: monoFamily,
                          fontSize: 7,
                          color: palette.text3,
                          numberOfLines: 1,
                        }}
                      >
                        {`${action.tool ?? "tool"} · ${formatClock(action.at)}`}
                      </Text>
                    </View>
                  </View>
                ))}
              </View>

              <View
                style={{ flexDirection: "row", alignItems: "flex-start", gap: 6 }}
              >
                <Icon name="lock" size={10} color={palette.text3} />
                <T style={{ flex: 1, fontSize: 8.5, color: palette.text3, lineHeight: 12 }}>
                  审计：批准记录、策略判定与执行结果均已写入审计日志 · 可导出
                </T>
              </View>
            </View>
          ) : null}
        </View>
      </Scroll>

      {receipt() ? (
        <View
          style={{
            backgroundColor: palette.surface,
            borderTopWidth: 1,
            borderTopColor: palette.line,
            paddingTop: 14,
            paddingHorizontal: 20,
            paddingBottom: 26,
            gap: 8,
          }}
        >
          {actionError() ? <ErrorBanner message={actionError()!} /> : null}
          {notice() ? <T style={{ fontSize: 8.5, color: palette.green }}>{notice()}</T> : null}
          <Button
            testID="receipt-undo-all"
            label="撤销全部可逆动作"
            kind="danger"
            size="lg"
            icon="undo-2"
            onPress={() => void undoAll()}
            disabled={!undoWindowOpen() || reversible().length === 0 || busy()}
            style={{
              height: 42,
              minHeight: 42,
              alignSelf: "stretch",
              backgroundColor: "transparent",
              borderColor: "#472523",
            }}
          />
          <Button
            testID="receipt-export"
            label="导出回执"
            kind="secondary"
            size="md"
            onPress={() => notice.set("导出与分享将在 M2 开放。")}
            style={{
              height: 34,
              minHeight: 34,
              alignSelf: "stretch",
              backgroundColor: "transparent",
              borderColor: palette.lineStrong,
            }}
          />
        </View>
      ) : null}
    </View>
  );
}
