// 31 · 桌面 · 运维与成本 — health.status, cost.summary / cost.budget.get,
// audit.list and server.info. Backups and tunnel key rotation have no RPC, so
// those cards state the gap instead of inventing data.

import { Scroll, View, signal, windowSize } from "nsh";
import { Icon } from "../../components/icons";
import {
  Button,
  EmptyState,
  ErrorBanner,
  Fact,
  IconButton,
  LoadingState,
  ProgressBar,
  SectionHeader,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatAgo,
  formatCost,
  formatCount,
  formatDuration,
} from "../../lib/labels";
import { fontSize, palette } from "../../theme";

interface HealthStatus {
  generated_at?: string;
  server?: {
    uptime_secs?: number;
    version?: string;
    tls?: boolean;
    tunnel_mode?: string | null;
    tunnel_demo_only?: boolean;
    model_name?: string | null;
  };
  providers?: Array<{ role: string; model?: string | null }>;
  channels?: Array<{ id: string; kind: string; name?: string | null }>;
  devices?: { total?: number; online?: number; offline?: number };
  watchdog?: {
    running?: boolean;
    last_tick_at?: string | null;
    active_runs?: number;
    alerts?: number;
  };
  metrics?: {
    model_errors?: number;
    cost_micros?: number;
    tokens_input?: number;
    tokens_output?: number;
    tool_calls?: number;
  };
  storage?: {
    integrity_ok?: boolean;
    db_bytes?: number | null;
    data_dir?: string | null;
    workspace_root?: string;
  };
  warnings?: string[];
}

interface CostBucket {
  name: string;
  micros: number;
  calls: number;
}

interface CostSummary {
  total_micros: number;
  tasks: number;
  by_model: CostBucket[];
  by_task?: CostBucket[];
  by_day?: Array<{ date: string; micros: number; calls: number }>;
  budget?: BudgetStatus;
}

interface BudgetStatus {
  daily_micros?: number | null;
  monthly_micros?: number | null;
  alert_at_percent?: number;
  today_micros?: number;
  month_micros?: number;
  today_percent?: number | null;
  month_percent?: number | null;
  alert?: boolean;
}

interface CostBudgetGet {
  budget: {
    daily_micros?: number | null;
    monthly_micros?: number | null;
    alert_at_percent?: number;
  };
  status: BudgetStatus;
}

interface AuditEntryView {
  id: string;
  ts: string;
  actor: string;
  action: string;
}

interface AuditListResult {
  entries: AuditEntryView[];
}

interface ServerInfo {
  version: string;
  tls: boolean;
  tunnel?: string | null;
  tunnel_mode?: string | null;
  tunnel_demo_only?: boolean;
}

interface HealthTestResult {
  target: string;
  ok: boolean;
  latency_ms: number;
  detail: string;
}

interface DiagnosticsExportResult {
  path: string;
  bytes: number;
  generated_at: string;
  sections: string[];
}

const MODEL_COLORS = [palette.accent, palette.blue, palette.green, palette.red, palette.text2];

function formatBytes(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  return `${(value / 1024 / 1024).toFixed(1)} MB`;
}

function ratio(value: number, max: number): number {
  if (!Number.isFinite(value) || !Number.isFinite(max) || max <= 0) return 0;
  return Math.max(0, Math.min(1, value / max));
}

function percentText(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  return `${Math.round(value)}%`;
}

function modeLabel(mode: string | null | undefined): string {
  if (mode === "named") return "Named";
  if (mode === "quick") return "Quick";
  if (mode === "off") return "未启用";
  return "未知";
}

function tunnelHost(endpoint: string | null | undefined): string {
  if (!endpoint) return "—";
  const host = endpoint.replace(/^https?:\/\//i, "").replace(/\/.*$/, "");
  return host || "—";
}

function NoteLine(props: { text: string; icon?: "info" | "triangle-alert" | "shield-check" }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 7,
        paddingHorizontal: 10,
        paddingVertical: 8,
        borderRadius: 8,
        backgroundColor: palette.surface2,
      }}
    >
      <Icon name={props.icon ?? "info"} size={11} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>
        {props.text}
      </T>
    </View>
  );
}

function HealthTile(props: { label: string; value: string; color: string }) {
  return (
    <View
      style={{
        width: 135,
        height: 38,
        borderRadius: 8,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
        paddingHorizontal: 9,
        paddingVertical: 6,
        gap: 2,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <T numberOfLines={1} style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
          {props.label}
        </T>
        <StatusDot color={props.color} size={5} />
      </View>
      <T numberOfLines={1} style={{ fontSize: 9.5, fontWeight: 600 }}>{props.value}</T>
    </View>
  );
}

function BudgetCard(props: {
  label: string;
  value: string;
  detail: string;
  percent: number;
  color: string;
}) {
  return (
    <View
      style={{
        flex: 1,
        minWidth: 0,
        height: 63,
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
        paddingHorizontal: 11,
        paddingVertical: 8,
        gap: 4,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <T numberOfLines={1} style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
          {props.label}
        </T>
        <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>{props.detail}</T>
      </View>
      <T style={{ fontSize: 16, fontWeight: 600, color: props.color }}>{props.value}</T>
      <ProgressBar value={props.percent} max={100} height={4} color={props.color} />
    </View>
  );
}

function CostRow(props: {
  name: string;
  calls: number;
  micros: number;
  max: number;
  color: string;
}) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 22 }}>
      <T numberOfLines={1} style={{ flex: 1, fontSize: 8, color: palette.text2 }}>
        {props.name || "未标注模型"}
      </T>
      <T numberOfLines={1} style={{ width: 86, fontSize: 7.5, color: palette.text3 }}>
        {`${formatCount(props.calls)} 次调用`}
      </T>
      <View style={{ width: 140 }}>
        <ProgressBar value={ratio(props.micros, props.max)} height={4} color={props.color} />
      </View>
      <T
        numberOfLines={1}
        style={{
          width: 58,
          fontSize: 7.5,
          color: palette.text2,
          textAlign: "right",
        }}
      >
        {formatCost(props.micros)}
      </T>
    </View>
  );
}

function DiagRow(props: {
  label: string;
  value: string;
  ok: boolean | null;
}) {
  const color = props.ok === null ? palette.text3 : props.ok ? palette.green : palette.red;
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6, minHeight: 24 }}>
      <Icon
        name={props.ok === null ? "circle-dot" : props.ok ? "circle-check" : "circle-alert"}
        size={10}
        color={color}
      />
      <T numberOfLines={1} style={{ flex: 1, fontSize: 8.5, color: palette.text2 }}>
        {props.label}
      </T>
      <T style={{ fontSize: 7.5, color: props.ok === false ? palette.red : palette.text3 }}>
        {props.value}
      </T>
    </View>
  );
}

function TunnelDetail(props: {
  mode: string;
  status: string;
  statusColor: string;
  endpoint: string;
  latency: string;
  tls: boolean;
  tunnelDemoOnly: boolean;
}) {
  return (
    <View
      style={{
        borderRadius: 10,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 12,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <T numberOfLines={1} style={{ flex: 1, fontSize: 13, fontWeight: 600 }}>
          {props.mode === "未知" ? "Tunnel" : `${props.mode} Tunnel`}
        </T>
        <StatusDot color={props.statusColor} size={5} />
        <T numberOfLines={1} style={{ fontSize: 8, color: props.statusColor }}>
          {props.status}
        </T>
      </View>
      <Fact label="模式" value={props.mode} />
      <Fact label="状态" value={props.status} />
      <Fact label="端点" value={props.endpoint} mono />
      <Fact label="延迟" value={props.latency} mono />
      <Fact label="TLS" value={props.tls ? "TLS 已启用" : "本机明文"} />
      <Fact label="cloudflared" value="未提供" />
      {props.tunnelDemoOnly ? (
        <T numberOfLines={2} style={{ fontSize: 7.5, color: palette.accent }}>
          Quick Tunnel 仅用于演示；Named Tunnel 才能用于长期远程访问。
        </T>
      ) : null}
    </View>
  );
}

function DiagnosticsList(props: {
  auditAvailable: boolean;
  auditCount: number;
  tunnelTest: HealthTestResult | null;
  modelErrors: number;
  budgetAlert: boolean;
  todayPercent: number | null;
}) {
  return (
    <View
      style={{
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 10,
        gap: 4,
      }}
    >
      <T style={{ fontSize: 9.5, fontWeight: 600, color: palette.text2 }}>诊断包</T>
      <DiagRow
        label="事件日志（脱敏）"
        value={props.auditAvailable ? `${props.auditCount} 条最近` : "不可用"}
        ok={props.auditAvailable}
      />
      <DiagRow
        label="连接与心跳"
        value={
          props.tunnelTest
            ? `${props.tunnelTest.ok ? "正常" : "异常"} · ${props.tunnelTest.latency_ms}ms`
            : "未运行"
        }
        ok={props.tunnelTest ? props.tunnelTest.ok : null}
      />
      <DiagRow
        label="Provider 错误摘要"
        value={`${props.modelErrors} 次模型错误`}
        ok={props.modelErrors === 0}
      />
      <DiagRow
        label="成本与预算"
        value={props.budgetAlert ? "预算告警" : `今日 ${percentText(props.todayPercent)}`}
        ok={!props.budgetAlert}
      />
    </View>
  );
}

export function DesktopOpsScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const health = signal<HealthStatus | null>(null);
  const cost = signal<CostSummary | null>(null);
  const budget = signal<CostBudgetGet | null>(null);
  const audit = signal<AuditListResult | null>(null);
  const server = signal<ServerInfo | null>(null);
  const tunnelTest = signal<HealthTestResult | null>(null);
  const testing = signal(false);
  const exporting = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [healthResult, costResult, budgetResult, auditResult, serverResult] =
        await Promise.all([
          props.rpc.call<HealthStatus>("health.status", {}),
          props.rpc.call<CostSummary>("cost.summary", {}).catch(() => null),
          props.rpc.call<CostBudgetGet>("cost.budget.get", {}).catch(() => null),
          props.rpc.call<AuditListResult>("audit.list", { limit: 50 }).catch(() => null),
          props.rpc.call<ServerInfo>("server.info", {}).catch(() => null),
        ]);
      health.set(healthResult);
      cost.set(costResult);
      budget.set(budgetResult);
      audit.set(auditResult);
      server.set(serverResult);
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

  usePolling(load, 60_000);

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行。");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  const budgetStatus = (): BudgetStatus | null =>
    budget()?.status ?? cost()?.budget ?? null;
  const todayMicros = () => Number(budgetStatus()?.today_micros ?? 0);
  const monthMicros = () => Number(budgetStatus()?.month_micros ?? 0);
  const todayLimit = () =>
    budget()?.budget.daily_micros ?? budgetStatus()?.daily_micros ?? null;
  const monthLimit = () =>
    budget()?.budget.monthly_micros ?? budgetStatus()?.monthly_micros ?? null;
  const todayPercent = () => {
    const value = budgetStatus()?.today_percent;
    if (typeof value === "number" && Number.isFinite(value)) return value;
    return todayLimit() ? (todayMicros() / Number(todayLimit())) * 100 : 0;
  };
  const monthPercent = () => {
    const value = budgetStatus()?.month_percent;
    if (typeof value === "number" && Number.isFinite(value)) return value;
    return monthLimit() ? (monthMicros() / Number(monthLimit())) * 100 : 0;
  };
  const taskCount = () => Number(cost()?.tasks ?? 0);
  const perTaskMicros = () =>
    taskCount() > 0 ? Number(cost()?.total_micros ?? 0) / taskCount() : 0;
  const topTaskMicros = () => Number(cost()?.by_task?.[0]?.micros ?? 0);
  const configuredProviders = () =>
    (health()?.providers ?? []).filter((role) => Boolean(role.model)).length;
  const tunnelMode = () =>
    server()?.tunnel_mode ?? health()?.server?.tunnel_mode ?? "";
  const tunnelEndpoint = () => server()?.tunnel ?? "";
  const tunnelDemoOnly = () =>
    server()?.tunnel_demo_only === true || health()?.server?.tunnel_demo_only === true;
  const tunnelStatus = () => {
    if (!loaded()) return "读取中…";
    const mode = tunnelMode();
    if (!mode || mode === "off") return "未启用";
    if (tunnelTest()) return tunnelTest()!.ok ? "healthy" : "异常";
    return "已配置";
  };
  const tunnelStatusColor = () => {
    const mode = tunnelMode();
    if (!loaded()) return palette.text3;
    if (!mode || mode === "off") return palette.text3;
    if (tunnelTest()) return tunnelTest()!.ok ? palette.green : palette.red;
    return palette.green;
  };
  const tunnelLatency = () => (tunnelTest() ? `${tunnelTest()!.latency_ms}ms` : "—");
  const auditEntries = () => audit()?.entries ?? [];
  const modelErrors = () => Number(health()?.metrics?.model_errors ?? 0);
  const budgetAlert = () => budgetStatus()?.alert === true;

  async function runTunnelDiagnostic() {
    if (testing()) return;
    testing.set(true);
    actionError.set(null);
    try {
      const result = await props.rpc.call<HealthTestResult>("health.test", {
        target: "tunnel",
      });
      tunnelTest.set(result);
      notice.set(
        result.ok
          ? `隧道探测正常 · ${result.latency_ms}ms`
          : `隧道探测失败：${result.detail || "未响应"}`,
      );
    } catch (caught) {
      report(caught);
    } finally {
      testing.set(false);
    }
  }

  async function exportDiagnostics() {
    const dataDir = health()?.storage?.data_dir;
    if (!dataDir) {
      actionError.set("daemon 未报告数据目录，无法确定诊断包路径。");
      return;
    }
    if (exporting()) return;
    exporting.set(true);
    actionError.set(null);
    try {
      const stamp = new Date().toISOString().replace(/[:.]/g, "-");
      const path = `${dataDir.replace(/[\\/]+$/, "")}/diagnostics-${stamp}.json`;
      const result = await props.rpc.call<DiagnosticsExportResult>("diagnostics.export", {
        path,
      });
      notice.set(
        `诊断包已写入 ${result.path}（${formatBytes(result.bytes)}，${result.sections.length} 个分区）。`,
      );
    } catch (caught) {
      report(caught);
    } finally {
      exporting.set(false);
    }
  }

  function rotateTunnelKey() {
    actionError.set("daemon 未提供 tunnel.* RPC；隧道密钥轮换需要在部署侧完成。");
  }

  const showInspector = () => windowSize().width >= 1240;
  const ready = () => loaded() && health() !== null;

  function TunnelCard() {
    return (
      <TunnelDetail
        mode={modeLabel(tunnelMode())}
        status={tunnelStatus()}
        statusColor={tunnelStatusColor()}
        endpoint={tunnelHost(tunnelEndpoint())}
        latency={tunnelLatency()}
        tls={health()?.server?.tls === true}
        tunnelDemoOnly={tunnelDemoOnly()}
      />
    );
  }

  function TunnelButtons() {
    return (
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <Button
          label="轮换密钥"
          kind="secondary"
          size="md"
          onPress={rotateTunnelKey}
          style={{ flex: 1 }}
        />
        <Button
          label={testing() ? "诊断中…" : "运行诊断"}
          kind="primary"
          size="md"
          disabled={testing()}
          onPress={() => void runTunnelDiagnostic()}
          style={{ flex: 1 }}
        />
      </View>
    );
  }

  function TunnelGapNote() {
    return (
      <NoteLine
        text="tunnel.* RPC 与 cloudflared 版本未提供；模式/端点来自 server.info，延迟来自 health.test(tunnel)。"
        icon="info"
      />
    );
  }

  const byModel = cost()?.by_model ?? [];
  const maxModelCost = byModel.reduce((max, item) => Math.max(max, item.micros), 1);

  return (
    <View
      testID="desktop-ops-screen"
      style={{
        flex: 1,
        flexDirection: "row",
        minHeight: 0,
        backgroundColor: palette.bg,
      }}
    >
      <View
        style={{
          flex: 1,
          minWidth: 0,
          paddingHorizontal: 24,
          paddingVertical: 20,
          gap: 12,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <IconButton
            icon="arrow-left"
            label="返回设置"
            size={14}
            onPress={props.onBack}
          />
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>设置 › 运维与成本</T>
        </View>

        <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 10 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 4 }}>
            <T role="header" style={{ fontSize: 25, fontWeight: 600, letterSpacing: -0.4 }}>
              运维与成本
            </T>
            <T numberOfLines={1} style={{ fontSize: 11, color: palette.text2 }}>
              健康、预算、备份与诊断；异常可定位，成本可追溯。
            </T>
          </View>
          <Button
            label={exporting() ? "导出中…" : "导出诊断包"}
            kind="secondary"
            size="sm"
            icon="download"
            disabled={exporting()}
            onPress={() => void exportDiagnostics()}
          />
        </View>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} icon="info" /> : null}
        {health()?.warnings?.length ? (
          <NoteLine
            text={`健康检查提示：${health()!.warnings!.join(" · ")}`}
            icon="triangle-alert"
          />
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {loading() && !loaded() ? <LoadingState label="正在读取运维状态…" /> : null}

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                flexDirection: "row",
                flexWrap: "wrap",
                gap: 8,
              }}
            >
              <HealthTile
                label="Core"
                value={
                  ready()
                    ? `在线 · ${formatDuration(Number(health()?.server?.uptime_secs ?? 0) * 1000)}`
                    : "—"
                }
                color={ready() ? palette.green : palette.text3}
              />
              <HealthTile
                label="Tunnel"
                value={ready() ? tunnelStatus() : "—"}
                color={ready() ? tunnelStatusColor() : palette.text3}
              />
              <HealthTile
                label="Providers"
                value={ready() ? `${configuredProviders()} 个已配置` : "—"}
                color={ready() ? (configuredProviders() ? palette.green : palette.accent) : palette.text3}
              />
              <HealthTile
                label="Channels"
                value={ready() ? `${health()?.channels?.length ?? 0} 个信道` : "—"}
                color={
                  ready()
                    ? (health()?.channels?.length ?? 0)
                      ? palette.green
                      : palette.text3
                    : palette.text3
                }
              />
              <HealthTile
                label="Devices"
                value={
                  ready()
                    ? `${health()?.devices?.online ?? 0} 在线 · ${health()?.devices?.offline ?? 0} 离线`
                    : "—"
                }
                color={
                  ready()
                    ? (health()?.devices?.online ?? 0)
                      ? palette.green
                      : palette.accent
                    : palette.text3
                }
              />
              <HealthTile
                label="Watchdog"
                value={
                  ready()
                    ? health()?.watchdog?.running
                      ? `正常 · ${formatAgo(health()?.watchdog?.last_tick_at)}`
                      : "未运行"
                    : "—"
                }
                color={
                  ready()
                    ? health()?.watchdog?.running
                      ? palette.green
                      : palette.red
                    : palette.text3
                }
              />
            </View>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                flexDirection: "row",
                alignItems: "stretch",
                gap: 7,
              }}
            >
              <BudgetCard
                label="今日"
                value={budgetStatus() ? formatCost(todayMicros()) : "—"}
                detail={
                  ready()
                    ? todayLimit()
                      ? `上限 ${formatCost(todayLimit())}`
                      : "未设上限"
                    : "—"
                }
                percent={todayPercent()}
                color={palette.accent}
              />
              <BudgetCard
                label="本月"
                value={budgetStatus() ? formatCost(monthMicros()) : "—"}
                detail={
                  ready()
                    ? monthLimit()
                      ? `上限 ${formatCost(monthLimit())}`
                      : "未设上限"
                    : "—"
                }
                percent={monthPercent()}
                color={palette.green}
              />
              <BudgetCard
                label="单任务均值"
                value={cost() ? formatCost(perTaskMicros()) : "—"}
                detail={loaded() ? `基于 ${taskCount()} 个任务` : "—"}
                percent={ratio(perTaskMicros(), topTaskMicros()) * 100}
                color={palette.green}
              />
            </View>
            <T numberOfLines={1} style={{ fontSize: 7, color: palette.text3 }}>
              cost.summary 未提供单任务中位与按模型 token 数；此处以均值、调用次数替代。
            </T>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                padding: 12,
                gap: 7,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600, color: palette.text2 }}>
                  成本构成 · 按模型
                </T>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>
                  {`${byModel.length} 个模型`}
                </T>
              </View>
              {!loaded() ? null : byModel.length ? (
                byModel.map((bucket, index) => (
                  <CostRow
                    name={bucket.name}
                    calls={bucket.calls}
                    micros={bucket.micros}
                    max={maxModelCost}
                    color={MODEL_COLORS[index % MODEL_COLORS.length]}
                  />
                ))
              ) : (
                <EmptyState
                  icon="dollar-sign"
                  title="还没有模型成本"
                  detail="完成运行并生成回执后，按模型成本会显示在这里。"
                  compact
                />
              )}
              <T numberOfLines={2} style={{ fontSize: 7, color: palette.text3 }}>
                最近 500 个任务的 receipt 动作；接口未返回按模型 token 数，因此显示调用次数。
              </T>
            </View>

            <View
              style={{
                width: "100%",
                maxWidth: 852,
                minHeight: 57,
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 12,
                paddingVertical: 10,
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
              }}
            >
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
                <Icon name="hard-drive" size={14} color={palette.text2} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <T style={{ fontSize: 9.5, fontWeight: 600 }}>备份与恢复</T>
                <T numberOfLines={1} style={{ fontSize: 7.5, color: palette.text3 }}>
                  最近备份 — · daemon 未提供 backup.*；可用诊断包与工作区导出做本机快照。
                </T>
              </View>
              <Button
                label="恢复…"
                kind="secondary"
                size="sm"
                onPress={() =>
                  actionError.set("未提供 backup.* / 恢复 RPC；请从离线备份恢复本机数据。")
                }
              />
            </View>

            {!showInspector() && loaded() ? (
              <View style={{ width: "100%", maxWidth: 852, gap: 8 }}>
                <SectionHeader label="隧道与 Core" />
                {TunnelCard()}
                <DiagnosticsList
                  auditAvailable={audit() !== null}
                  auditCount={auditEntries().length}
                  tunnelTest={tunnelTest()}
                  modelErrors={modelErrors()}
                  budgetAlert={budgetAlert()}
                  todayPercent={todayPercent()}
                />
                {TunnelButtons()}
                {TunnelGapNote()}
              </View>
            ) : null}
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
            gap: 12,
          }}
        >
          <T
            style={{
              fontSize: fontSize.body,
              fontWeight: 600,
              color: palette.text2,
              letterSpacing: 0.6,
            }}
          >
            隧道与 Core
          </T>

          <Scroll style={{ flex: 1 }}>
            <View style={{ gap: 12, paddingBottom: 12 }}>
              {TunnelCard()}
              <DiagnosticsList
                auditAvailable={audit() !== null}
                auditCount={auditEntries().length}
                tunnelTest={tunnelTest()}
                modelErrors={modelErrors()}
                budgetAlert={budgetAlert()}
                todayPercent={todayPercent()}
              />
              {TunnelGapNote()}
              <View
                style={{
                  borderRadius: 9,
                  borderWidth: 1,
                  borderColor: "#4A3A1A",
                  backgroundColor: palette.accentSoft,
                  padding: 10,
                  flexDirection: "row",
                  alignItems: "flex-start",
                  gap: 7,
                }}
              >
                <Icon name="shield-check" size={12} color={palette.accent} />
                <T style={{ flex: 1, fontSize: 8, color: palette.text2 }}>
                  诊断包与审计日志在导出前脱敏；隧道密钥与 token 不会进入前端。
                </T>
              </View>
            </View>
          </Scroll>

          {TunnelButtons()}
        </View>
      ) : null}
    </View>
  );
}
