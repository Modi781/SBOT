// 04 · 桌面 · 审批 — the risk ledger. The queue on the left keeps every
// request one click away; the detail on the right puts the tool call, impact,
// second code and expiry on one page, with the decision bar pinned at the
// bottom. R3/R4 approvals need the six-digit code shown on the desktop.

import { Input } from "nsh/base";
import { Scroll, View, signal, windowSize } from "nsh";
import { usePolling } from "../../lib/poll";
import { RpcClient, RpcError } from "../../lib/rpc";
import { formatAgo, riskRequiresSecondCode, stateLabel } from "../../lib/labels";
import type { Approval, ApprovalListResult, ApprovalRespondResult, Task, TaskListResult } from "../../lib/types";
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
  T,
} from "../../components/design";
import { displayFamily, fontSize, monoFamily, palette } from "../../theme";

type QueueFilter = "pending" | "decided" | "all";

function shortId(id: string): string {
  return id.replace(/[^a-zA-Z0-9]/g, "").slice(-6).toUpperCase();
}

function toolIcon(approval: Approval): IconName {
  const tool = String(approval.action?.tool ?? "");
  if (tool.includes("mail") || tool.includes("im.") || tool.includes("smtp")) return "mail";
  if (tool.includes("git") || tool.includes("pr")) return "git-branch";
  if (tool.includes("fs.") || tool.includes("file")) return "file-text";
  if (tool.includes("http") || tool.includes("web")) return "globe";
  return "shield";
}

function riskTone(risk: string) {
  if (risk === "R3" || risk === "R4") {
    return { color: palette.red, bg: palette.redSoft, line: palette.redLine };
  }
  if (risk === "R2") {
    return { color: palette.wait, bg: palette.waitSoft, line: palette.waitLine };
  }
  return { color: palette.text2, bg: palette.surface2, line: palette.line };
}

function stateTone(state: string) {
  if (state === "pending") {
    return { color: palette.wait, bg: palette.waitSoft, line: palette.waitLine };
  }
  if (state === "approved") {
    return { color: palette.green, bg: palette.greenSoft, line: palette.greenLine };
  }
  if (state === "rejected" || state === "expired" || state === "revoked") {
    return { color: palette.red, bg: palette.redSoft, line: palette.redLine };
  }
  return { color: palette.text2, bg: palette.surface2, line: palette.line };
}

function QueueItem(props: {
  approval: Approval;
  task?: Task;
  selected: boolean;
  onSelect: () => void;
}) {
  const risk = String(props.approval.risk);
  const tone = riskTone(risk);
  const tool = String(props.approval.action?.tool ?? "动作");
  const expired = props.approval.expires_at ? Date.parse(props.approval.expires_at) < Date.now() : false;
  return (
    <Pressable
      label={`选择审批 ${props.task?.title ?? tool}`}
      onPress={props.onSelect}
      style={{
        minHeight: 0,
        minWidth: 0,
        padding: 12,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: props.selected ? palette.line : "transparent",
        backgroundColor: props.selected ? palette.surface2 : "transparent",
        flexDirection: "row",
        alignItems: "flex-start",
        gap: 10,
        ...(props.selected ? { boxShadow: `inset 2px 0 0 ${tone.color}` } : {}),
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
          backgroundColor: tone.bg,
          borderWidth: 1,
          borderColor: tone.line,
          flexShrink: 0,
        }}
      >
        <Icon name={toolIcon(props.approval)} size={16} color={tone.color} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
        <T style={{ fontSize: 12.5, fontWeight: 500, lineHeight: 18 }} numberOfLines={2}>
          {props.task?.title ?? String(props.approval.action?.summary ?? "待审批动作")}
        </T>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
          <Mono style={{ fontSize: 10, color: palette.text3 }}>{tool}</Mono>
          <Mono style={{ fontSize: 10, color: palette.text3 }}>·</Mono>
          <Mono style={{ fontSize: 10, color: palette.text3 }}>{`TASK-${shortId(props.approval.task_id).slice(-4)}`}</Mono>
          <Mono style={{ fontSize: 10, color: palette.text3 }}>·</Mono>
          <Mono style={{ fontSize: 10, color: palette.text3 }}>
            {formatAgo(props.approval.requested_at)}
          </Mono>
        </View>
      </View>
      <View style={{ alignItems: "flex-end", gap: 5 }}>
        <Badge
          label={risk}
          color={tone.color}
          background={tone.bg}
          borderColor={tone.line}
          textSize={10}
          mono
        />
        <Mono style={{ fontSize: 10, color: expired ? palette.red : palette.text3 }}>
          {props.approval.expires_at
            ? `${formatAgo(props.approval.expires_at)}${expired ? "已过期" : "后过期"}`
            : stateLabel(props.approval.state)}
        </Mono>
      </View>
    </Pressable>
  );
}

function FactRow(props: { k: string; v: string; mono?: boolean; tone?: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 14 }}>
      <T style={{ width: 92, fontSize: 12, color: palette.text3 }}>{props.k}</T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: 12, color: props.tone ?? palette.text }}>{props.v}</Mono>
      ) : (
        <T style={{ flex: 1, fontSize: 12, color: props.tone ?? palette.text }}>{props.v}</T>
      )}
    </View>
  );
}

function CodeBoxes(props: { value: string }) {
  return (
    <View style={{ flexDirection: "row", gap: 8 }}>
      {Array.from({ length: 6 }).map((_, index) => (
        <View
          key={index}
          style={{
            width: 46,
            height: 44,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: props.value.length > index ? palette.accentLine : palette.line,
            backgroundColor: palette.surface2,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Mono style={{ fontSize: 16, color: palette.text }}>{props.value[index] ?? ""}</Mono>
        </View>
      ))}
    </View>
  );
}

export function DesktopApprovalsScreen(props: {
  rpc: RpcClient;
  initialApprovalId?: string | null;
  onOpenTask?: (taskId: string) => void;
  onOpenReceipt?: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const approvals = signal<Approval[]>([]);
  const tasks = signal<Task[]>([]);
  const selected = signal<string | null>(props.initialApprovalId ?? null);
  const filter = signal<QueueFilter>("pending");
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const secondCode = signal("");
  const busy = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [approvalResult, taskResult] = await Promise.all([
        props.rpc.call<ApprovalListResult>("approval.list", { limit: 100 }),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
      ]);
      const list = approvalResult.approvals ?? [];
      approvals.set(list);
      tasks.set(taskResult.tasks ?? []);
      if (!selected()) {
        const first = list.find((item) => item.state === "pending") ?? list[0];
        if (first) selected.set(first.id);
      }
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
  const decided = () => approvals().filter((item) => item.state !== "pending");
  const visible = () => {
    const mode = filter();
    if (mode === "pending") return pending();
    if (mode === "decided") return decided();
    return approvals();
  };
  const current = () => {
    const chosen = approvals().find((item) => item.id === selected());
    if (chosen) return chosen;
    return visible()[0] ?? pending()[0];
  };
  const taskFor = (id: string | undefined) => (id ? tasks().find((task) => task.id === id) : undefined);
  const currentTask = () => taskFor(current()?.task_id);
  const requiresCode = () => riskRequiresSecondCode(current()?.risk);
  const earliest = () =>
    pending()
      .map((item) => item.expires_at)
      .filter((value): value is string => Boolean(value))
      .sort()[0];

  async function respond(kind: "approve" | "reject") {
    const approval = current();
    if (!approval || busy()) return;
    if (kind === "approve" && requiresCode() && secondCode().length !== 6) {
      actionError.set("请输入桌面端显示的 6 位确认码。");
      return;
    }
    busy.set(true);
    actionError.set(null);
    notice.set(null);
    try {
      await props.rpc.call<ApprovalRespondResult>("approval.respond", {
        approval_id: approval.id,
        decision:
          kind === "approve"
            ? { kind: "approve" }
            : { kind: "reject", reason: "桌面审批页拒绝" },
        ...(kind === "approve" && requiresCode() ? { second_code: secondCode() } : {}),
      });
      secondCode.set("");
      notice.set(kind === "approve" ? "已批准，任务继续执行。" : "已拒绝，任务保持暂停。");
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

  function defer() {
    const approval = current();
    if (!approval) return;
    selected.set(null);
    const next = pending().find((item) => item.id !== approval.id);
    if (next) selected.set(next.id);
    notice.set("已移到稍后处理；审批过期前仍会提醒。");
  }

  const risk = String(current()?.risk ?? "R2");
  const tone = riskTone(risk);
  const args = current()?.action?.arguments;
  const argsText =
    typeof args === "object" && args !== null
      ? Object.entries(args as Record<string, unknown>)
          .slice(0, 4)
          .map(([key, value]) => `${key} ${String(value)}`)
          .join(" · ")
      : args
        ? String(args)
        : "—";
  const compact = () => windowSize().width < 1080;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View
        style={{
          width: compact() ? "100%" : 392,
          flexShrink: 0,
          borderRightWidth: compact() ? 0 : 1,
          borderRightColor: palette.line,
          minHeight: 0,
          flexDirection: "column",
        }}
      >
        <View style={{ paddingHorizontal: 24, paddingTop: 22, paddingBottom: 0 }}>
          <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
            APPROVALS · 04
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
            审批
          </T>
          <T style={{ marginTop: 6, fontSize: 12.5, color: palette.text2 }}>
            {`${pending().length} 项待处理${earliest() ? ` · 最早在 ${formatAgo(earliest()!)}后过期` : ""}`}
          </T>
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingHorizontal: 24, paddingTop: 14, paddingBottom: 10 }}>
          <Chip label="待处理" count={pending().length} active={filter() === "pending"} onPress={() => filter.set("pending")} />
          <Chip label="已处理" count={decided().length} active={filter() === "decided"} onPress={() => filter.set("decided")} />
          <Chip label="全部" count={approvals().length} active={filter() === "all"} onPress={() => filter.set("all")} />
          <View style={{ flex: 1 }} />
          <Icon name="filter" size={15} color={palette.text3} />
        </View>
        {error() ? (
          <View style={{ paddingHorizontal: 24 }}>
            <ErrorBanner message={error()!} onRetry={() => void load()} />
          </View>
        ) : null}
        {loading() && !loaded() ? <LoadingState /> : null}
        <Scroll style={{ flex: 1, minHeight: 0, paddingHorizontal: 12, paddingBottom: 12 }}>
          <View style={{ gap: 2 }}>
            {visible().map((approval) => (
              <QueueItem
                key={approval.id}
                approval={approval}
                task={taskFor(approval.task_id)}
                selected={current()?.id === approval.id}
                onSelect={() => {
                  selected.set(approval.id);
                  secondCode.set("");
                  actionError.set(null);
                  notice.set(null);
                }}
              />
            ))}
            {loaded() && visible().length === 0 ? (
              <EmptyState icon="shield-check" title="没有待审批动作" detail="Agent 在策略范围内自主执行。" compact />
            ) : null}
          </View>
          <View
            style={{
              marginTop: 14,
              paddingTop: 12,
              borderTopWidth: 1,
              borderTopColor: palette.line,
              gap: 5,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="info" size={12} color={palette.text3} />
              <T style={{ fontSize: 11, color: palette.text3 }}>
                审批通过后自动生成回执；可撤销动作会保留补偿窗口。
              </T>
            </View>
          </View>
        </Scroll>
      </View>

      {compact() ? null : (
        <View style={{ flex: 1, minWidth: 0, flexDirection: "column" }}>
          {current() ? (
            <>
              <Scroll style={{ flex: 1, minHeight: 0 }}>
                <View style={{ paddingHorizontal: 26, paddingTop: 20, paddingBottom: 18, gap: 14 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <Badge
                        label={stateLabel(current()!.state)}
                        color={stateTone(current()!.state).color}
                        background={stateTone(current()!.state).bg}
                        borderColor={stateTone(current()!.state).line}
                        dot
                      />
                      <Badge
                        label={`${risk} · ${risk === "R3" || risk === "R4" ? "破坏性 / 变更" : "外部副作用"}`}
                        color={tone.color}
                        background={tone.bg}
                        borderColor={tone.line}
                        dot
                      />
                    </View>
                    <View style={{ flex: 1 }} />
                    <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                      {`APP-${shortId(current()!.id)}`}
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
                    {currentTask()?.title ?? String(current()!.action?.summary ?? "待审批动作")}
                  </T>
                  <T style={{ marginTop: -6, fontSize: 12.5, color: palette.text3 }}>
                    {`TASK-${shortId(current()!.task_id).slice(-4)} · 研究助理在 ${formatAgo(current()!.requested_at)} 发起 · 任务当前${stateLabel(currentTask()?.state ?? "waiting_approval")}`}
                  </T>

                  {(risk === "R3" || risk === "R4") ? (
                    <View
                      style={{
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: palette.redLine,
                        backgroundColor: palette.redSoft,
                        paddingHorizontal: 14,
                        paddingVertical: 12,
                        gap: 4,
                      }}
                    >
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                        <Icon name="triangle-alert" size={15} color={palette.red} />
                        <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.red }}>
                          {`${risk} · 需要 6 位确认码`}
                        </T>
                      </View>
                      <T style={{ fontSize: 12, lineHeight: 19, color: palette.red }}>
                        {current()!.action?.impact ||
                          "这是不可撤销的本地副作用。批准后立即执行，无法通过撤销补偿，只能从备份恢复。"}
                      </T>
                    </View>
                  ) : null}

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
                        paddingHorizontal: 14,
                        paddingVertical: 11,
                        gap: 7,
                      }}
                    >
                      <View style={{ flexDirection: "row", gap: 12 }}>
                        <Mono style={{ width: 56, fontSize: 11, color: palette.text3 }}>tool</Mono>
                        <Mono style={{ flex: 1, fontSize: 12.5, color: palette.text }}>
                          {String(current()!.action?.tool ?? "—")}
                        </Mono>
                      </View>
                      <View style={{ flexDirection: "row", gap: 12 }}>
                        <Mono style={{ width: 56, fontSize: 11, color: palette.text3 }}>args</Mono>
                        <Mono style={{ flex: 1, fontSize: 12, color: palette.text2 }} numberOfLines={2}>
                          {argsText}
                        </Mono>
                      </View>
                      <View style={{ flexDirection: "row", gap: 12 }}>
                        <Mono style={{ width: 56, fontSize: 11, color: palette.text3 }}>摘要</Mono>
                        <T style={{ flex: 1, fontSize: 12, color: palette.text2 }}>
                          {String(current()!.action?.summary ?? current()!.action?.preview ?? "—")}
                        </T>
                      </View>
                    </View>
                  </View>

                  <View style={{ gap: 9 }}>
                    <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                      影响范围
                    </T>
                    <FactRow k="工具" v={String(current()!.action?.tool ?? "—")} mono />
                    <FactRow k="参数" v={argsText} mono />
                    <FactRow
                      k="影响"
                      v={String(current()!.action?.impact ?? current()!.action?.summary ?? "外部可见的副作用")}
                    />
                    <FactRow
                      k="可逆性"
                      v={current()!.action?.reversible === false ? "不可撤销 · 无补偿器" : "可撤销 · 24 小时窗口"}
                      tone={current()!.action?.reversible === false ? palette.red : palette.green}
                    />
                  </View>

                  {requiresCode() ? (
                    <View style={{ gap: 8, paddingTop: 2 }}>
                      <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                        二次确认码
                      </T>
                      <View style={{ position: "relative", alignSelf: "flex-start" }}>
                        <CodeBoxes value={secondCode()} />
                        <Input
                          testID="desktop-approval-code"
                          value={secondCode()}
                          onChange={(event) =>
                            secondCode.set(event.value.replace(/\D/g, "").slice(0, 6))
                          }
                          placeholder=""
                          keyboardType="number-pad"
                          maxLength={6}
                          accessibilityLabel="6 位确认码"
                          style={{
                            position: "absolute",
                            left: 0,
                            top: 0,
                            width: 316,
                            height: 44,
                            backgroundColor: "transparent",
                            color: "transparent",
                            opacity: 0.01,
                            caretColor: "transparent",
                          }}
                        />
                      </View>
                      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                        <Icon name="lock" size={12} color={palette.text3} />
                        <T style={{ fontSize: 11, color: palette.text3 }}>
                          确认码由本机生成，只显示在桌面端；远程会话无法完成 R3 审批。
                        </T>
                      </View>
                    </View>
                  ) : null}

                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 7,
                      paddingTop: 4,
                    }}
                  >
                    <Icon name="clock" size={13} color={palette.text3} />
                    <T style={{ fontSize: 12, color: palette.text2 }}>审批有效期</T>
                    <View style={{ flex: 1 }} />
                    <Mono style={{ fontSize: 11.5, color: palette.wait }}>
                      {current()!.expires_at
                        ? `${formatAgo(current()!.expires_at)}后过期`
                        : "长期有效"}
                    </Mono>
                  </View>
                </View>
              </Scroll>

              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 26,
                  paddingVertical: 12,
                  borderTopWidth: 1,
                  borderTopColor: palette.line,
                  backgroundColor: palette.bg,
                }}
              >
                {actionError() ? (
                  <View style={{ flex: 1 }}>
                    <ErrorBanner message={actionError()!} />
                  </View>
                ) : notice() ? (
                  <T style={{ flex: 1, fontSize: 11.5, color: palette.accent }}>{notice()}</T>
                ) : (
                  <View style={{ flex: 1 }} />
                )}
                <Button
                  label="拒绝"
                  kind="danger"
                  size="md"
                  onPress={() => void respond("reject")}
                  disabled={busy() || current()!.state !== "pending"}
                  style={{ flex: 1 }}
                />
                <Button
                  label="稍后"
                  kind="secondary"
                  size="md"
                  onPress={defer}
                  disabled={busy() || current()!.state !== "pending"}
                  style={{ flex: 1, backgroundColor: "transparent" }}
                />
                <Button
                  label={requiresCode() ? "批准执行" : "批准并继续"}
                  kind="primary"
                  size="md"
                  onPress={() => void respond("approve")}
                  disabled={busy() || current()!.state !== "pending" || (requiresCode() && secondCode().length !== 6)}
                  style={{ flex: 1.4 }}
                />
              </View>
            </>
          ) : (
            <EmptyState icon="shield-check" title="没有待审批动作" detail="Agent 在策略范围内自主执行。" />
          )}
        </View>
      )}
    </View>
  );
}
