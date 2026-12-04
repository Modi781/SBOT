// 27 · 桌面 · 信道 — one inbound/outbound surface per integration. Channels
// are read-only over RPC: `health.status` exposes id, kind, name and enabled.

import { Scroll, View, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatClock, shortId } from "../../lib/labels";
import { fontSize, palette } from "../../theme";

interface HealthChannelView {
  id: string;
  kind: string;
  name?: string | null;
  enabled: boolean;
  status: string;
}

interface HealthStatusResult {
  channels: HealthChannelView[];
}

interface HealthTestResult {
  target: string;
  ok: boolean;
  latency_ms: number;
  detail: string;
}

interface AuditEntryView {
  id: string;
  ts: string;
  actor: string;
  action: string;
  target: string;
  detail: Record<string, unknown>;
}

interface AuditListResult {
  entries: AuditEntryView[];
}

interface ChannelCard {
  kind: string;
  label: string;
  icon: IconName;
  fallback: string;
  rules: string;
  ruleRows: string[];
}

const channelCards: ChannelCard[] = [
  {
    kind: "feishu",
    label: "飞书",
    icon: "message-square",
    fallback: "未连接 · 未配置",
    rules: "白名单群 · @ 触发 · 线程映射",
    ruleRows: [
      "仅白名单群触发；@SBOT 或私聊",
      "外部群只读；发送需审批",
      "回复回到原 Thread；卡片审批",
    ],
  },
  {
    kind: "email",
    label: "邮件",
    icon: "mail",
    fallback: "未连接 · IMAP / SMTP",
    rules: "白名单发件人 · 草稿审批",
    ruleRows: ["仅白名单发件人触发", "外发邮件先生成草稿", "回复保留原主题与引用"],
  },
  {
    kind: "cli",
    label: "CLI",
    icon: "terminal",
    fallback: "未连接 · 本地会话",
    rules: "本地会话 · 只读模式",
    ruleRows: ["本地会话直接执行", "只读命令免审批", "高风险命令二次确认"],
  },
  {
    kind: "github",
    label: "GitHub",
    icon: "git-pull-request",
    fallback: "未连接 · Webhook 入站",
    rules: "PR 事件 · 只读",
    ruleRows: ["仅 PR / issue 事件入站", "评论需审批后发送", "仓库白名单"],
  },
  {
    kind: "timer",
    label: "日历 (M2)",
    icon: "calendar",
    fallback: "未连接 · M2 日历事件",
    rules: "定时触发 · 冲突检查",
    ruleRows: ["M2 · 日历事件 → 任务", "冲突检查后触发", "只读日历"],
  },
  {
    kind: "webhook",
    label: "Webhook",
    icon: "globe",
    fallback: "未连接 · 内部系统接入",
    rules: "HMAC 校验 · 只读入站",
    ruleRows: ["HMAC 校验入站请求", "只读接收，不自动外发", "可接入内部系统"],
  },
];

function channelName(kind: string): string {
  return channelCards.find((card) => card.kind === kind)?.label ?? kind;
}

function entryDetail(entry: AuditEntryView): Record<string, unknown> {
  return entry.detail && typeof entry.detail === "object" ? entry.detail : {};
}

function textOf(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function eventText(entry: AuditEntryView): string {
  const detail = entryDetail(entry);
  return (
    textOf(detail.summary) ??
    textOf(detail.message) ??
    textOf(detail.reason) ??
    textOf(detail.title) ??
    textOf(detail.text) ??
    entry.action.replace(/_/g, " ")
  );
}

function todayKey(value: string): string {
  const time = Date.parse(value);
  if (!Number.isFinite(time)) return "";
  const date = new Date(time);
  return `${date.getFullYear()}-${date.getMonth() + 1}-${date.getDate()}`;
}

function Note(props: { text: string; tone?: "default" | "ok" | "warn" }) {
  const color =
    props.tone === "ok" ? palette.green : props.tone === "warn" ? palette.red : palette.text3;
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
      }}
    >
      <Icon
        name={props.tone === "ok" ? "circle-check" : props.tone === "warn" ? "triangle-alert" : "info"}
        size={11}
        color={color}
      />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
    </View>
  );
}

export function DesktopChannelsScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const testResult = signal<{ ok: boolean; text: string } | null>(null);
  const channels = signal<HealthChannelView[]>([]);
  const entries = signal<AuditEntryView[]>([]);
  const selectedKind = signal<string>("feishu");
  const testing = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [healthResult, auditResult] = await Promise.all([
        props.rpc.call<HealthStatusResult>("health.status", {}),
        props.rpc.call<AuditListResult>("audit.list", { limit: 120 }).catch(() => null),
      ]);
      channels.set(healthResult.channels ?? []);
      entries.set(auditResult?.entries ?? []);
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

  usePolling(load, 5_000);

  const channelFor = (kind: string) =>
    channels().find((channel) => channel.kind === kind) ?? null;
  const selectedChannel = () => channelFor(selectedKind());
  const selectedCard = () =>
    channelCards.find((card) => card.kind === selectedKind()) ?? channelCards[0];
  const connected = () =>
    channelCards.filter((card) => channelFor(card.kind)?.enabled).length;
  const eventRows = () => {
    const today = todayKey(new Date().toISOString());
    return entries()
      .filter((entry) => {
        const detail = entryDetail(entry);
        return typeof detail.channel === "string" || entry.action.startsWith("watch");
      })
      .filter((entry) => todayKey(entry.ts) === today);
  };
  const displayEvents = () => {
    const today = eventRows();
    return (today.length ? today : entries().filter((entry) => typeof entryDetail(entry).channel === "string")).slice(0, 3);
  };

  async function testConnection() {
    const channel = selectedChannel();
    if (!channel || testing()) return;
    testing.set(true);
    testResult.set(null);
    try {
      const result = await props.rpc.call<HealthTestResult>("health.test", {
        target: `channel:${channel.id}`,
      });
      testResult.set({
        ok: result.ok,
        text: `${result.ok ? "连接正常" : "连接失败"} · ${result.latency_ms}ms · ${result.detail}`,
      });
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      testResult.set({
        ok: false,
        text: caught instanceof Error ? caught.message : String(caught),
      });
    } finally {
      testing.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 24, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-end", justifyContent: "space-between" }}>
          <View style={{ gap: 6 }}>
            <T style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.4 }}>信道</T>
            <T style={{ fontSize: fontSize.subtitle, color: palette.text2 }}>
              统一接入事件来源与回复出口；白名单、只读模式与线程映射。
            </T>
          </View>
          <Button
            label="添加信道"
            kind="primary"
            size="md"
            icon="plus"
            onPress={() => notice.set("没有 channel.* RPC；请在本机配置文件中添加信道。")}
          />
        </View>

        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 18,
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: palette.line,
            backgroundColor: palette.surface,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600 }}>{connected()}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>已连接</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600 }}>{channelCards.length - connected()}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>未连接</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600 }}>—</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>线程</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600, color: palette.accent }}>
              {eventRows().length}
            </T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>今日事件</T>
          </View>
          <View style={{ flex: 1 }} />
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>只读接入 · 统一出口</T>
        </View>

        {loading() && !loaded() ? <LoadingState /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {notice() ? <Note text={notice()!} /> : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 10, paddingBottom: 16 }}>
            <View style={{ gap: 10 }}>
              {[0, 3].map((start) => (
                <View key={String(start)} style={{ flexDirection: "row", gap: 10 }}>
                  {channelCards.slice(start, start + 3).map((card) => {
                    const channel = channelFor(card.kind);
                    const active = selectedKind() === card.kind;
                    const enabled = Boolean(channel?.enabled);
                    return (
                      <Pressable
                        key={card.kind}
                        label={`查看 ${card.label} 信道`}
                        onPress={() => {
                          selectedKind.set(card.kind);
                          testResult.set(null);
                        }}
                        style={{
                          flex: 1,
                          minWidth: 0,
                          height: 95,
                          paddingHorizontal: 11,
                          paddingVertical: 10,
                          borderRadius: 9,
                          borderWidth: 1,
                          borderColor: active ? "#4A3A1A" : palette.line,
                          backgroundColor: active ? palette.surface2 : palette.surface,
                          gap: 4,
                        }}
                        hoverStyle={{ backgroundColor: palette.surface2 }}
                      >
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                          <View
                            style={{
                              width: 26,
                              height: 26,
                              borderRadius: 6,
                              backgroundColor: palette.surface3,
                              alignItems: "center",
                              justifyContent: "center",
                            }}
                          >
                            <Icon
                              name={card.icon}
                              size={13}
                              color={enabled ? palette.text2 : palette.text3}
                            />
                          </View>
                          <View style={{ flex: 1 }} />
                          <StatusDot color={enabled ? palette.green : palette.text3} />
                          <T
                            style={{
                              fontSize: 7.5,
                              color: enabled ? palette.green : palette.text3,
                            }}
                          >
                            {channel ? (enabled ? "已连接" : "已停用") : "未连接"}
                          </T>
                        </View>
                        <T style={{ fontSize: fontSize.body, fontWeight: 600, numberOfLines: 1 }}>
                          {card.label}
                        </T>
                        <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                          {channel
                            ? `${enabled ? "已连接" : "已停用"} · ${channel.name ?? card.label}`
                            : card.fallback}
                        </T>
                        <T style={{ fontSize: 7.5, color: palette.accent, numberOfLines: 1 }}>
                          {card.rules}
                        </T>
                      </Pressable>
                    );
                  })}
                </View>
              ))}
            </View>

            <View
              style={{
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 13,
                paddingVertical: 11,
                gap: 7,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2 }}>
                  最近信道事件
                </T>
                <Pressable
                  label="查看审计"
                  onPress={() => notice.set("信道事件同样写入审计；可在「回执与审计」查看。")}
                  style={{ minHeight: 0, minWidth: 0 }}
                >
                  <T style={{ fontSize: fontSize.caption, color: palette.accent }}>查看审计 →</T>
                </Pressable>
              </View>
              {displayEvents().length ? (
                displayEvents().map((entry) => {
                  const detail = entryDetail(entry);
                  const channel = textOf(detail.channel);
                  return (
                    <View key={entry.id} style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <StatusDot color={palette.text3} size={4} />
                      <T style={{ flex: 1, fontSize: fontSize.meta, color: palette.text2, numberOfLines: 1 }}>
                        {`${channel ? channelName(channel) : "Watch"} · ${eventText(entry)}`}
                      </T>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {formatClock(entry.ts)}
                      </Mono>
                    </View>
                  );
                })
              ) : (
                <EmptyState
                  icon="radio"
                  title="暂无信道事件"
                  detail="收到入站消息或触发 Watch 后会写入审计，并显示在这里。"
                  compact
                />
              )}
            </View>
          </View>
        </Scroll>
      </View>

      {showInspector() ? (
        <View
          style={{
            width: 324,
            flexShrink: 0,
            borderLeftWidth: 1,
            borderLeftColor: palette.line,
            backgroundColor: palette.surface,
            paddingHorizontal: 18,
            paddingVertical: 20,
            gap: 14,
          }}
        >
          <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
            {`信道详情 · ${selectedCard().label}`}
          </T>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 14 }}>
              <View
                style={{
                  borderRadius: 11,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface2,
                  padding: 14,
                  gap: 10,
                }}
              >
                <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
                  <View
                    style={{
                      width: 28,
                      height: 28,
                      borderRadius: 7,
                      backgroundColor: palette.surface3,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <Icon name={selectedCard().icon} size={14} color={palette.text2} />
                  </View>
                  <View style={{ flex: 1, minWidth: 0 }}>
                    <T style={{ fontSize: fontSize.subtitle, fontWeight: 600, numberOfLines: 1 }}>
                      {`${selectedCard().label} · ${selectedChannel()?.name ?? "机器人"}`}
                    </T>
                    <Mono style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                      {selectedChannel()?.id ?? "未配置"}
                    </Mono>
                  </View>
                  <Badge
                    label={selectedChannel()?.enabled ? "已连接" : "未连接"}
                    color={selectedChannel()?.enabled ? palette.green : palette.text3}
                    background={selectedChannel()?.enabled ? palette.greenSoft : palette.surface3}
                  />
                </View>
                <View style={{ gap: 5 }}>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>App ID</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                      未暴露（本机配置）
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>信道 ID</T>
                    <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                      {selectedChannel() ? shortId(selectedChannel()!.id) : "—"}
                    </Mono>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>机器人</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text }}>
                      {selectedChannel()?.name ?? "—"}
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>白名单</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                      未暴露（本机配置）
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>只读群</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                      未暴露（本机配置）
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>线程映射</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                      自动 · 未暴露
                    </T>
                  </View>
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 78, fontSize: fontSize.caption, color: palette.text3 }}>审批卡片</T>
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
                      策略管理 · 未暴露
                    </T>
                  </View>
                </View>
              </View>

              <View style={{ gap: 6 }}>
                <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                  接入规则
                </T>
                {selectedCard().ruleRows.map((rule) => (
                  <View key={rule} style={{ flexDirection: "row", alignItems: "flex-start", gap: 7 }}>
                    <Icon name="check" size={11} color={palette.green} />
                    <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{rule}</T>
                  </View>
                ))}
              </View>

              {testResult() ? (
                <Note
                  text={testResult()!.text}
                  tone={testResult()!.ok ? "ok" : "warn"}
                />
              ) : null}

              <Note text="配置与密钥不会通过 RPC 序列化；仅暴露 id、类型、名称与启用状态。停用请在本机配置。" />
            </View>
          </Scroll>

          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              label="停用"
              kind="secondary"
              size="md"
              onPress={() => notice.set("没有 channel.* RPC；停用请在本机配置文件中完成。")}
              style={{ flex: 1 }}
            />
            <Button
              label={testing() ? "测试中…" : "测试连接"}
              kind="primary"
              size="md"
              disabled={!selectedChannel() || testing()}
              onPress={() => void testConnection()}
              style={{ flex: 1 }}
            />
          </View>
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
            测试为只读配置探针，不发送消息。
          </T>
        </View>
      ) : null}
    </View>
  );
}
