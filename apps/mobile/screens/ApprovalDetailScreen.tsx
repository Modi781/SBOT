import { Scroll, Text, View, signal } from "nsh";
import {
  Badge,
  Button,
  Card,
  ErrorState,
  FieldLabel,
  Icon,
  IconTile,
  KeyValueRow,
  LoadingState,
  PageHeader,
  Pressable,
  TextField,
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
import type { Approval, ApprovalRespondResult, TaskGetResult } from "../lib/types";
import {
  formatAgo,
  formatExpiry,
  riskColor,
  riskLabel,
  riskRequiresSecondCode,
  shortId,
} from "../lib/labels";

export function ApprovalDetailScreen(props: {
  taskId: string;
  approvalId: string;
  rpc: RpcClient;
  onBack: () => void;
  onChanged: () => void;
  onAuthRequired: () => void;
}) {
  const data = signal<TaskGetResult | null>(null);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const done = signal<"approved" | "rejected" | null>(null);
  const confirmReject = signal(false);
  const code = signal("");
  const actionError = signal<string | null>(null);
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

  const approval = (): Approval | undefined =>
    (data()?.approvals ?? []).find((item) => item.id === props.approvalId);
  const requiresCode = () => riskRequiresSecondCode(approval()?.risk);
  const action = () => approval()?.action ?? {};
  const title = () => action().summary || action().tool || data()?.task.title || "审批请求";

  async function respond(kind: "approve" | "reject") {
    const current = approval();
    if (!current || busy()) return;
    if (kind === "reject" && !confirmReject()) {
      confirmReject.set(true);
      return;
    }
    const second = code().replace(/\D/g, "");
    if (kind === "approve" && requiresCode() && second.length !== 6) {
      actionError.set("R3 审批需要输入 6 位二次确认码。");
      return;
    }
    busy.set(true);
    actionError.set(null);
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: current.id,
        decision: kind === "approve" ? { kind: "approve" } : { kind: "reject", reason: null },
        decided_by: "mobile-web",
        ...(requiresCode() ? { second_code: second } : {}),
      });
      done.set(kind === "approve" ? "approved" : "rejected");
      props.onChanged();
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

  const steps = [
    "按批准的动作立即执行，并在任务时间线中记录结果。",
    "写入回执与审计日志；可逆动作仍保留撤销窗口。",
    "成本与产出归入该任务，其他控制端只读同步。",
  ];

  return (
    <View testID="approval-detail-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <PageHeader
        compact
        title="审批请求"
        subtitle={approval() ? `APPROVAL / ${shortId(approval()!.id)}` : "加载中…"}
        back={props.onBack}
        actions={
          <Pressable
            label="更多"
            onPress={() => void load()}
            style={{ width: 40, height: 40, alignItems: "center", justifyContent: "center" }}
          >
            <Icon name="more" size={20} color={palette.text2} />
          </Pressable>
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 720 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 160,
            gap: wide ? space.sm : space.md,
          }}
        >
          {loading() && !data() ? <LoadingState /> : null}
          {error() && !data() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && data() ? (
            <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{error()}</Text>
          ) : null}

          {data() && !approval() ? (
            <Card>
              <Text style={{ fontSize: bodySize(wide), color: palette.text2 }}>
                这个审批已经处理或已过期。
              </Text>
            </Card>
          ) : null}

          {approval() ? (
            <>
              <View style={{ gap: 8, paddingTop: wide ? 4 : 8 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Badge
                    text={riskLabel(approval()!.risk)}
                    color={riskColor(approval()!.risk)}
                    background={color.accentSurface}
                  />
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                    需要审批 · 不可静默执行
                  </Text>
                </View>
                <Text
                  style={{
                    fontSize: wide ? 24 : 30,
                    lineHeight: wide ? 30 : 37,
                    fontWeight: 600,
                    color: palette.text,
                    letterSpacing: -0.4,
                  }}
                >
                  {title()}
                </Text>
                <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>
                  任务「{data()!.task.title}」 · {shortId(data()!.task.id)} ·{" "}
                  {formatAgo(approval()!.requested_at)}
                </Text>
              </View>

              <View
                style={{
                  padding: wide ? space.md : space.lg,
                  borderRadius: wide ? radius.md : radius.lg,
                  borderWidth: 1,
                  borderColor: "rgba(242,114,106,0.5)",
                  backgroundColor: color.redSurface,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                }}
              >
                <Icon name="clock" size={wide ? 16 : 20} color={palette.red} />
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.red }}>
                    {formatExpiry(approval()!.expires_at)} · 超时不会执行
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                    超时不会产生副作用，也不会自动批准。
                  </Text>
                </View>
              </View>

              <Card>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <Icon name="shield" size={wide ? 15 : 18} color={palette.accent} />
                  <Text style={{ flex: 1, fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                    为什么需要你
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                    {String(approval()!.risk)} · policy
                  </Text>
                </View>
                <Text style={{ fontSize: smallSize(wide), lineHeight: smallSize(wide) + 6, color: palette.text2 }}>
                  {action().impact
                    ? String(action().impact)
                    : "该动作可能产生外部副作用，策略要求执行前由你确认。"}
                </Text>
              </Card>

              <Card>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                  <IconTile
                    icon={
                      String(action().tool ?? "").includes("mail")
                        ? "mail"
                        : String(action().tool ?? "").includes("git")
                          ? "git"
                          : String(action().tool ?? "").includes("shell")
                            ? "terminal"
                            : "doc"
                    }
                    color={palette.accent}
                    background={color.accentSurface}
                    size={wide ? 28 : 34}
                  />
                  <View style={{ flex: 1 }}>
                    <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                      动作预览
                    </Text>
                    <Text style={{ fontSize: captionSize(wide), color: palette.text3, fontFamily: "monospace" }}>
                      {String(action().tool ?? "tool")}
                    </Text>
                  </View>
                </View>
                {action().preview ? (
                  <View
                    style={{
                      padding: space.md,
                      borderRadius: radius.md,
                      borderWidth: 1,
                      borderColor: palette.line,
                      backgroundColor: palette.surface2,
                    }}
                  >
                    <Text
                      style={{
                        fontSize: captionSize(wide) + 1,
                        lineHeight: captionSize(wide) + 8,
                        color: palette.text2,
                        fontFamily: "monospace",
                        numberOfLines: 14,
                      }}
                    >
                      {String(action().preview)}
                    </Text>
                  </View>
                ) : (
                  <Text style={{ fontSize: smallSize(wide), color: palette.text3 }}>
                    该动作没有提供预览内容。
                  </Text>
                )}
              </Card>

              <Card>
                <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                  影响与预算
                </Text>
                <KeyValueRow label="动作" value={String(action().tool ?? "—")} mono />
                <KeyValueRow label="可撤销" value={action().reversible === false ? "不可逆 · 进入审计" : "可逆"} />
                <KeyValueRow label="任务" value={shortId(data()!.task.id)} mono />
                <KeyValueRow label="请求时间" value={formatAgo(approval()!.requested_at)} />
              </Card>

              <Card>
                <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                  批准后会发生什么
                </Text>
                {steps.map((step, index) => (
                  <View style={{ flexDirection: "row", gap: 9, alignItems: "flex-start" }}>
                    <Text
                      style={{
                        width: 20,
                        fontSize: captionSize(wide),
                        fontWeight: 600,
                        color: palette.accent,
                      }}
                    >
                      {String(index + 1).padStart(2, "0")}
                    </Text>
                    <Text style={{ flex: 1, fontSize: smallSize(wide), lineHeight: smallSize(wide) + 6, color: palette.text2 }}>
                      {step}
                    </Text>
                  </View>
                ))}
              </Card>

              {requiresCode() && !done() ? (
                <Card tone="accent">
                  <FieldLabel
                    text="6 位二次确认码（R3）"
                    hint="由本机桌面控制台显示；缺失或错误时不会执行。"
                  />
                  <TextField
                    testID={`approval-code-${approval()!.id}`}
                    value={code()}
                    onChange={(value) => code.set(value.replace(/\D/g, "").slice(0, 6))}
                    placeholder="000000"
                    keyboardType="number-pad"
                    maxLength={6}
                    accessibilityLabel="R3 六位二次确认码"
                  />
                </Card>
              ) : null}

              {actionError() ? (
                <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{actionError()}</Text>
              ) : null}

              {done() ? (
                <Card tone={done() === "approved" ? "green" : "danger"}>
                  <Text style={{ fontSize: bodySize(wide), fontWeight: 600, color: palette.text }}>
                    {done() === "approved" ? "已批准并提交执行" : "已拒绝该动作"}
                  </Text>
                  <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>
                    任务时间线会继续同步结果；可返回任务详情查看回执。
                  </Text>
                  <Button label="返回任务" onPress={props.onBack} kind="secondary" />
                </Card>
              ) : null}
            </>
          ) : null}
        </View>
      </Scroll>

      {approval() && !done() ? (
        <View
          style={{
            paddingHorizontal: pagePadding(wide),
            paddingTop: 10,
            paddingBottom: wide ? 12 : "env(safe-area-inset-bottom, 16px)",
            borderTopWidth: 1,
            borderTopColor: palette.line,
            backgroundColor: palette.bg,
            gap: 8,
          }}
        >
          <Button
            testID={`approval-approve-${approval()!.id}`}
            label={
              busy()
                ? "处理中…"
                : requiresCode() && code().length !== 6
                  ? "输入确认码后批准"
                  : "批准并执行"
            }
            kind="primary"
            onPress={() => void respond("approve")}
            disabled={busy() || (requiresCode() && code().length !== 6)}
          />
          <Button
            testID={`approval-reject-${approval()!.id}`}
            label={confirmReject() ? "确认拒绝" : "拒绝"}
            kind="danger"
            onPress={() => void respond("reject")}
            disabled={busy()}
          />
          <Text style={{ fontSize: captionSize(wide), color: palette.text3, textAlign: "center" }}>
            批准使用独立确认 · 动作进入审计日志
          </Text>
        </View>
      ) : null}
    </View>
  );
}
