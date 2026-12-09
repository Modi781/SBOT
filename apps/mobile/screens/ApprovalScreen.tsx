// 06 · 手机 · 审批详情 — one external-side-effect request explained in full:
// policy reason, action preview, impact, approve flow and the fixed decision
// bar. R3 requests additionally require the daemon's six-digit second code.

import { Input } from "nsh/base";
import { Scroll, Text, View, signal } from "nsh";
import { Icon } from "../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  IconButton,
  LoadingState,
  Mono,
  StatusDot,
  T,
} from "../components/design";
import { MobileHeaderBar } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type {
  ActionRequest,
  Approval,
  ApprovalListResult,
  EventEnvelope,
  Task,
  TaskGetResult,
} from "../lib/types";
import { eventLabel, formatAgo, riskRequiresSecondCode, shortId } from "../lib/labels";
import { monoFamily, palette, radius } from "../theme";

/** The wire approval carries the policy rule; older daemons may omit it. */
type ApprovalWithPolicy = Approval & { policy_rule_id?: string | null };

type Decision = { kind: "approve" } | { kind: "reject"; reason?: string };

function jsonish(value: unknown): string {
  if (value === undefined || value === null) return "";
  try {
    const text = JSON.stringify(value, null, 2);
    return text.length > 320 ? `${text.slice(0, 320)}…` : text;
  } catch {
    return String(value);
  }
}

/** Preview text capped at six readable lines so the card is not a raw dump. */
function previewLines(action: ActionRequest | undefined): string[] {
  if (!action) return ["无动作预览"];
  const preferred = (action.preview ?? "").trim() || (action.summary ?? "").trim();
  const source = preferred || jsonish(action.arguments) || "无动作预览";
  const lines = source
    .split("\n")
    .map((line) => line.trimEnd())
    .filter((line) => line.trim() !== "")
    .slice(0, 6)
    .map((line) => (line.length > 88 ? `${line.slice(0, 88)}…` : line));
  return lines.length ? lines : ["无动作预览"];
}

function HistoryRow(props: { label: string; meta: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
      <T style={{ flex: 1, fontSize: 9.5, color: palette.text2, numberOfLines: 1 }}>
        {props.label}
      </T>
      <Mono style={{ fontSize: 8, color: palette.text3 }}>{props.meta}</Mono>
    </View>
  );
}

export function ApprovalScreen(props: {
  rpc: RpcClient;
  approvalId: string;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const approval = signal<ApprovalWithPolicy | null>(null);
  const task = signal<Task | null>(null);
  const events = signal<EventEnvelope[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const detailError = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const busy = signal(false);
  const secondCode = signal("");
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const list = await props.rpc.call<ApprovalListResult>("approval.list", {
        state: "pending",
        limit: 80,
      });
      const found =
        (list.approvals ?? []).find((item) => item.id === props.approvalId) ?? null;
      approval.set(found);
      error.set(null);
      if (!found) {
        task.set(null);
        events.set([]);
        loaded.set(true);
        return;
      }
      try {
        const detail = await props.rpc.call<TaskGetResult>("task.get", {
          task_id: found.task_id,
        });
        task.set(detail.task);
        events.set(detail.events ?? []);
        detailError.set(null);
      } catch (caught) {
        if (caught instanceof RpcError && caught.authRequired) {
          props.onAuthRequired();
          return;
        }
        detailError.set(caught instanceof Error ? caught.message : String(caught));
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

  usePolling(load);

  function reportFailure(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  async function respond(decision: Decision) {
    const current = approval();
    if (!current || busy()) return;
    if (
      decision.kind === "approve" &&
      riskRequiresSecondCode(current.risk) &&
      secondCode().length !== 6
    ) {
      actionError.set("请输入桌面端显示的 6 位确认码。");
      return;
    }
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call("approval.respond", {
        approval_id: current.id,
        decision,
        ...(decision.kind === "approve" && riskRequiresSecondCode(current.risk)
          ? { second_code: secondCode() }
          : {}),
      });
      props.onBack();
    } catch (caught) {
      reportFailure(caught);
    } finally {
      busy.set(false);
    }
  }

  const requiresCode = () => riskRequiresSecondCode(approval()?.risk);
  const title = () =>
    task()?.title ?? approval()?.action?.summary ?? "待审批动作";
  const actionTool = () => approval()?.action?.tool ?? "动作";
  const policyRule = () => approval()?.policy_rule_id ?? "42";
  const ttl = () => {
    const expires = approval()?.expires_at;
    if (!expires) return "稍后自动拒绝";
    const time = Date.parse(expires);
    if (!Number.isFinite(time)) return "稍后自动拒绝";
    if (time <= Date.now()) return "已过期";
    return `${formatAgo(expires)}自动拒绝`;
  };
  const impactText = () =>
    approval()?.action?.impact ||
    approval()?.action?.summary ||
    "该动作会离开工作区并产生外部副作用。";
  const flowStepTwo = () =>
    approval()?.action?.reversible
      ? "动作可撤销，24 小时内可从回执回退"
      : "发送后不可撤销，回执与审计可追溯";
  const history = () => {
    const recent = (events() ?? [])
      .slice()
      .sort((a, b) => (a.seq ?? 0) - (b.seq ?? 0))
      .slice(-2);
    if (recent.length) {
      return recent.map((event) => ({
        label: eventLabel(event.kind),
        meta: formatAgo(event.ts),
      }));
    }
    const current = approval();
    return [
      { label: "请求审批", meta: formatAgo(current?.requested_at) },
      {
        label: "本次由 Worker 发起",
        meta: `${String(current?.risk ?? "—")} · 待处理`,
      },
    ];
  };

  return (
    <View testID="approval-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar
        title="审批"
        onBack={props.onBack}
        right={<IconButton icon="more-horizontal" label="更多审批操作" />}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingTop: 2, paddingHorizontal: 20, paddingBottom: 16, gap: 9 }}>
          {loading() && !approval() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
          {detailError() ? <ErrorBanner message={detailError()!} /> : null}

          {loaded() && !approval() ? (
            <EmptyState
              icon="badge-check"
              title="审批已处理或已过期"
              detail="这条审批不在待处理列表中，可能已被批准、拒绝或自动过期。"
              action={<Button label="返回" kind="secondary" onPress={props.onBack} />}
            />
          ) : null}

          {approval() ? (
            <View style={{ gap: 11 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                <Badge
                  label="待处理"
                  color={palette.red}
                  background={palette.redSoft}
                  borderColor={palette.redLine}
                  dot
                />
                <Badge
                  label={`${approval()!.risk} · ${riskRequiresSecondCode(approval()!.risk) ? "破坏性" : "外部副作用"}`}
                  color={riskRequiresSecondCode(approval()!.risk) ? palette.red : palette.wait}
                  background={riskRequiresSecondCode(approval()!.risk) ? palette.redSoft : palette.waitSoft}
                  borderColor={riskRequiresSecondCode(approval()!.risk) ? palette.redLine : palette.waitLine}
                  dot
                />
                <View style={{ flex: 1 }} />
                <Mono style={{ fontSize: 10, color: palette.text3 }}>
                  {`APP-${props.approvalId.slice(-4).toUpperCase()}`}
                </Mono>
              </View>

              <Text
                style={{
                  fontSize: 23,
                  fontWeight: 600,
                  color: palette.text,
                  lineHeight: 30,
                  numberOfLines: 2,
                }}
              >
                {title()}
              </Text>
              <Text
                style={{ fontSize: 12, color: palette.text3, numberOfLines: 1 }}
              >
                {`${task()?.id ? `TASK-${shortId(task()!.id).slice(-4).toUpperCase()} · ` : ""}${actionTool()} · ${formatAgo(approval()!.requested_at)}`}
              </Text>

              <View
                style={{
                  backgroundColor: riskRequiresSecondCode(approval()!.risk)
                    ? palette.redSoft
                    : palette.waitSoft,
                  borderWidth: 1,
                  borderColor: riskRequiresSecondCode(approval()!.risk)
                    ? palette.redLine
                    : palette.waitLine,
                  borderRadius: 10,
                  paddingHorizontal: 12,
                  paddingVertical: 10,
                  gap: 4,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Icon
                    name={riskRequiresSecondCode(approval()!.risk) ? "triangle-alert" : "timer"}
                    size={14}
                    color={riskRequiresSecondCode(approval()!.risk) ? palette.red : palette.wait}
                  />
                  <T
                    style={{
                      flex: 1,
                      fontSize: 12.5,
                      fontWeight: 600,
                      color: riskRequiresSecondCode(approval()!.risk) ? palette.red : palette.wait,
                    }}
                  >
                    {riskRequiresSecondCode(approval()!.risk)
                      ? `${approval()!.risk} · 批准后立即执行，无法撤销`
                      : ttl()}
                  </T>
                </View>
                <T
                  style={{
                    fontSize: 11,
                    lineHeight: 17,
                    color: riskRequiresSecondCode(approval()!.risk) ? palette.red : palette.text2,
                  }}
                >
                  {riskRequiresSecondCode(approval()!.risk)
                    ? "本地删除不生成补偿器；只能从备份恢复。"
                    : "超时不会发送，也不会产生副作用。"}
                </T>
              </View>

              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 10,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                  gap: 4,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <Icon name="shield" size={12} color={palette.text3} />
                  <T style={{ fontSize: 10, fontWeight: 600, color: palette.text2, flex: 1 }}>
                    为什么需要你
                  </T>
                  <Mono style={{ fontSize: 8.5, color: palette.text3 }}>
                    {`policy#${policyRule()}`}
                  </Mono>
                </View>
                <Text style={{ fontSize: 10.5, color: palette.text2, lineHeight: 16 }}>
                  {impactText()}
                </Text>
              </View>

              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: "#353A44",
                  borderRadius: 11,
                  padding: 10,
                  gap: 5,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <T style={{ flex: 1, fontSize: 10, fontWeight: 600, color: palette.text3 }}>
                    动作预览
                  </T>
                  <Mono style={{ fontSize: 8.5, color: palette.text3 }}>{actionTool()}</Mono>
                </View>
                {previewLines(approval()!.action).map((line) => (
                  <Mono
                    style={{ fontSize: 9, color: palette.text2, lineHeight: 14 }}
                  >
                    {line}
                  </Mono>
                ))}
              </View>

              <View style={{ gap: 7 }}>
                <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                  <T style={{ width: 82, fontSize: 9.5, color: palette.text3 }}>影响</T>
                  <Text
                    style={{
                      flex: 1,
                      fontSize: 10,
                      color: palette.text2,
                      textAlign: "right",
                      numberOfLines: 2,
                    }}
                  >
                    {impactText()}
                  </Text>
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <T style={{ flex: 1, fontSize: 9.5, color: palette.text3 }}>发送后状态</T>
                  <T style={{ fontSize: 10, color: palette.text2 }}>
                    {approval()!.action?.reversible ? "可撤销" : "不可逆 · 进入审计"}
                  </T>
                </View>
              </View>

              <View
                style={{
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 10,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                  gap: 6,
                }}
              >
                <T style={{ fontSize: 10, fontWeight: 600, color: palette.text2 }}>
                  批准后会发生什么
                </T>
                <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                  <Mono style={{ fontSize: 9, color: palette.accent }}>01</Mono>
                  <T style={{ flex: 1, fontSize: 10, color: palette.text2 }}>
                    立即执行该动作，并记录执行结果
                  </T>
                </View>
                <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                  <Mono style={{ fontSize: 9, color: palette.accent }}>02</Mono>
                  <T style={{ flex: 1, fontSize: 10, color: palette.text2 }}>{flowStepTwo()}</T>
                </View>
                <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                  <Mono style={{ fontSize: 9, color: palette.accent }}>03</Mono>
                  <T style={{ flex: 1, fontSize: 10, color: palette.text2 }}>
                    {`成本与结果计入任务 #${shortId(task()?.id ?? approval()!.task_id)}`}
                  </T>
                </View>
              </View>

              <View style={{ gap: 5, paddingTop: 2 }}>
                <T style={{ fontSize: 9, fontWeight: 600, color: palette.text3 }}>审批历史</T>
                {history().map((row) => (
                  <HistoryRow label={row.label} meta={row.meta} />
                ))}
              </View>
            </View>
          ) : null}
        </View>
      </Scroll>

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
        {notice() ? <T style={{ fontSize: 8.5, color: palette.accent }}>{notice()}</T> : null}
        {requiresCode() ? (
          <View style={{ gap: 4 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
              <Icon name="key-round" size={11} color={palette.red} />
              <T style={{ fontSize: 9, fontWeight: 600, color: palette.red }}>
                需要 6 位独立确认码
              </T>
            </View>
            <Input
              testID="approval-second-code"
              value={secondCode()}
              onChange={(event) =>
                secondCode.set(event.value.replace(/\D/g, "").slice(0, 6))
              }
              placeholder="000000"
              keyboardType="number-pad"
              maxLength={6}
              accessibilityLabel="6 位确认码"
              style={{
                height: 38,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.lineStrong,
                borderRadius: radius.md,
                color: palette.text,
                fontFamily: monoFamily,
                fontSize: 13,
                letterSpacing: 5,
                textAlign: "center",
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
          </View>
        ) : null}
        <Button
          testID="approval-approve"
          label="批准并发送"
          kind="primary"
          size="lg"
          icon="check"
          onPress={() => void respond({ kind: "approve" })}
          disabled={!approval() || busy() || (requiresCode() && secondCode().length !== 6)}
          style={{ height: 46, minHeight: 46, alignSelf: "stretch" }}
        />
        <View style={{ flexDirection: "row", gap: 8 }}>
          <Button
            testID="approval-modify"
            label="修改后批准"
            kind="secondary"
            size="md"
            onPress={() => notice.set("修改参数需要在桌面控制台完成后再批准。")}
            disabled={!approval() || busy()}
            style={{
              flex: 1,
              height: 36,
              backgroundColor: "transparent",
              borderColor: palette.lineStrong,
            }}
          />
          <Button
            testID="approval-reject"
            label="拒绝"
            kind="secondary"
            size="md"
            onPress={() => void respond({ kind: "reject", reason: "从移动端拒绝" })}
            disabled={!approval() || busy()}
            style={{
              flex: 1,
              height: 36,
              backgroundColor: "transparent",
              borderColor: palette.lineStrong,
            }}
          />
        </View>
        <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 5 }}>
          <Icon name="shield-check" size={10} color={palette.text3} />
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text3, lineHeight: 12 }}>
            批准使用独立 6 位确认码 · TLS 传输 · 命令进入审计日志
          </T>
        </View>
      </View>
    </View>
  );
}
