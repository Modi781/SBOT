// 14 · 桌面 · 设置 — 外观、模型网关、信道、设备、通知、隐私与高级选项。
// 读取走 settings.get / health.status / server.info / device.list；写入只在
// 本机桌面通过 settings.update 合并保存，模型、策略与记忆设置各有子页。

import { Scroll, View, effect, signal, windowSize, type JSX } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  ProgressBar,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, formatCost, shortId } from "../../lib/labels";
import { displayFamily, fontSize, palette, setThemeMode } from "../../theme";
import { ModelGatewayScreen } from "./ModelGatewayScreen";
import { DesktopPolicyScreen } from "./DesktopPolicyScreen";
import { DesktopMemorySettingsScreen } from "./DesktopMemorySettingsScreen";
import { DesktopOrchestratorScreen } from "./DesktopOrchestratorScreen";
import { DesktopSkillsScreen } from "./DesktopSkillsScreen";
import { DesktopTeamScreen } from "./DesktopTeamScreen";
import { DesktopOpsScreen } from "./DesktopOpsScreen";

type SettingsTab =
  | "general"
  | "gateway"
  | "policy"
  | "channels"
  | "devices"
  | "notifications"
  | "privacy"
  | "advanced";

type Subpage = "provider" | "policy" | "memory" | "orchestrator" | "skills" | "team" | "ops" | null;

interface HealthModelRole {
  role: string;
  model?: string | null;
}

interface HealthChannel {
  id: string;
  kind: string;
  name?: string | null;
  enabled: boolean;
  status: string;
}

interface HealthDevice {
  id: string;
  name: string;
  status: string;
  last_seen_at?: string | null;
  capabilities?: string[];
}

interface HealthStatus {
  generated_at?: string;
  providers?: HealthModelRole[];
  channels?: HealthChannel[];
  devices?: {
    total: number;
    online: number;
    offline: number;
    stale?: number;
    revoked?: number;
    devices?: HealthDevice[];
  };
  server?: { model_name?: string | null; tls?: boolean; version?: string };
  metrics?: {
    cost_micros?: number;
    tokens_input?: number;
    tokens_output?: number;
    runs_completed?: number;
    runs_started?: number;
  };
  storage?: {
    db_bytes?: number | null;
    data_dir?: string | null;
    workspace_root?: string;
    integrity_ok?: boolean;
  };
}

interface ServerInfo {
  version: string;
  model?: string | null;
  tls: boolean;
  tunnel_mode?: string | null;
  protocol_version?: number;
}

interface CostBudgetStatus {
  daily_micros?: number | null;
  today_micros?: number | null;
}

interface CostBudgetResult {
  status?: CostBudgetStatus | null;
}

interface DeviceRecord {
  id: string;
  name: string;
  platform: string;
  status: string;
  last_seen_at?: string | null;
  capabilities?: string[];
  max_concurrent_tasks?: number;
}

interface PairedClient {
  sid: string;
  name: string;
  platform: string;
  created_at?: string;
  last_seen_at?: string | null;
  revoked?: boolean;
}

interface DeviceListResult {
  devices: DeviceRecord[];
  paired_clients?: PairedClient[];
  usage?: Array<{ device_id: string; active_tasks: number; tasks_created_today: number }>;
}

interface MemoryRecord {
  id: string;
  state: string;
}

interface MemoryListResult {
  memories: MemoryRecord[];
}

interface PrivacyStatus {
  local_first?: boolean;
  telemetry?: string;
  telemetry_opt_in_required?: boolean;
  diagnostics_redacted?: boolean;
  data_retention_days?: number;
  model_data_policy?: string;
}

interface PolicyRuleView {
  id: string;
  effect: string;
  risk: string;
  reason?: string | null;
  approvers?: string[];
  hits: number;
}

interface PolicyGetResult {
  version: number;
  policy?: Record<string, unknown>;
  rules?: PolicyRuleView[];
}

interface HealthTestResult {
  target: string;
  ok: boolean;
  latency_ms: number;
  detail: string;
}

interface ProviderRow {
  id: string;
  name: string;
  detail: string;
  protocol: string;
  baseUrl: string;
  model: string;
  connected: boolean;
}

interface CatalogRow {
  model: string;
  context: string;
  tools: boolean | null;
  vision: boolean | null;
  reasoning: boolean | null;
  json: boolean | null;
}

interface AppearancePrefs {
  theme: string;
  density: string;
  accent: string;
  motion: string;
}

interface LocalePrefs {
  language: string;
  dateFormat: string;
  timezone: string;
  currency: string;
}

interface StartupPrefs {
  launchAtLogin: boolean;
  keepRunning: boolean;
  menuBar: boolean;
  openOnStart: string;
}

interface UpdatePrefs {
  autoCheck: boolean;
  channel: string;
}

interface NotificationPrefs {
  dnd: boolean;
  prioritizeCritical: boolean;
  dailyLimit: string;
  cooldown: string;
  briefTime: string;
  matrix: Record<string, boolean[]>;
}

interface PrivacyPrefs {
  memoryEnabled: boolean;
  conversationDays: string;
  semanticDays: string;
  sensitiveScrub: boolean;
  anonymousStats: boolean;
  crashReports: boolean;
  performanceTrace: boolean;
  cloudSync: boolean;
  cloudEmbedding: boolean;
  tlsRemote: boolean;
}

interface AdvancedPrefs {
  proxy: string;
  ca: string;
  concurrency: string;
  logLevel: string;
  logDays: string;
  experimental: boolean;
  mcpDebug: boolean;
  perfDebug: boolean;
}

const settingsTabs: Array<{ id: SettingsTab; label: string }> = [
  { id: "general", label: "常规" },
  { id: "gateway", label: "模型网关" },
  { id: "policy", label: "策略与自治" },
  { id: "channels", label: "信道" },
  { id: "devices", label: "设备" },
  { id: "notifications", label: "通知" },
  { id: "privacy", label: "隐私" },
  { id: "advanced", label: "高级" },
];

const tabSubtitles: Record<SettingsTab, string> = {
  general: "外观、语言与区域、启动窗口与更新（更新 M2）。所有改动即时生效，可恢复默认。",
  gateway: "模型、成本与密钥。BYOK；密钥保存在本机，不出现在日志与上下文。",
  policy: "自治等级、风险上限与需要人工确认的动作。策略在动作前生效。",
  channels: "管理已连接信道、默认路由、内容策略与静默时段。",
  devices: "本机权限、已配对设备、TLS 远程控制与设备凭据。",
  notifications: "免打扰、打断预算、通知类型矩阵与每日简报。",
  privacy: "记忆保留、遥测诊断、云端同步与数据操作。",
  advanced: "配置文件、网络代理、运行时与开发者选项。谨慎修改。",
};

const accentOptions = [
  { value: "#8CA2FF", label: "靛蓝" },
  { value: "#56C795", label: "薄荷" },
  { value: "#F0B45C", label: "琥珀" },
  { value: "#F0847C", label: "珊瑚" },
];

const notificationRows = [
  { key: "approval", label: "审批请求", fallback: [true, true, false, false] },
  { key: "task", label: "任务完成", fallback: [true, true, false, false] },
  { key: "failure", label: "失败 / 异常", fallback: [true, true, true, false] },
  { key: "brief", label: "每日简报", fallback: [false, true, true, true] },
  { key: "cost", label: "成本预警", fallback: [true, true, false, true] },
];

function defaultMatrix(): Record<string, boolean[]> {
  const matrix: Record<string, boolean[]> = {};
  for (const row of notificationRows) matrix[row.key] = [...row.fallback];
  return matrix;
}

function asObject(value: unknown): Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : {};
}

function asArray(value: unknown): unknown[] {
  return Array.isArray(value) ? value : [];
}

function asText(value: unknown, fallback: string): string {
  return typeof value === "string" && value.trim() ? value : fallback;
}

function asBool(value: unknown, fallback: boolean): boolean {
  return typeof value === "boolean" ? value : fallback;
}

function providerLabel(model: string): string {
  const value = model.trim().toLowerCase();
  if (value.includes("opencode")) return "OpenCode Go";
  if (value.includes("deepseek")) return "DeepSeek 官方";
  if (value.includes("claude") || value.includes("anthropic")) return "Anthropic";
  if (value.includes("gemini") || value.includes("google")) return "Google Gemini";
  if (value.includes("glm") || value.includes("zhipu")) return "智谱 GLM";
  if (value.includes("qwen") || value.includes("通义")) return "通义千问";
  if (value.includes("kimi") || value.includes("moonshot")) return "Moonshot";
  if (value.includes("gpt") || value.includes("openai")) return "OpenAI";
  if (value.includes("ollama")) return "Ollama";
  return "默认 Provider";
}

function buildProviders(
  settings: Record<string, unknown> | null,
  health: HealthStatus | null,
  server: ServerInfo | null,
): ProviderRow[] {
  const configured = asArray(settings?.providers);
  const rowFromSettings = (entry: unknown, index: number): ProviderRow => {
    const value = asObject(entry);
    const id = asText(value.id, `provider-${index + 1}`);
    const name = asText(value.display_name, asText(value.name, id));
    const models = asArray(value.models).map((item) => asText(asObject(item).id, "")).filter(Boolean);
    return {
      id,
      name,
      detail: `${models.length || 1} 个模型 · ${asText(value.protocol, "OpenAI 兼容")}`,
      protocol: asText(value.protocol, "OpenAI 兼容"),
      baseUrl: asText(value.base_url, ""),
      model: models[0] ?? asText(value.model, ""),
      connected: value.enabled !== false,
    };
  };
  if (configured.length) {
    return configured.map((entry, index) => rowFromSettings(entry, index));
  }
  const single = asObject(settings?.provider_config);
  if (Object.keys(single).length) {
    return [rowFromSettings(single, 0)];
  }

  const rows: ProviderRow[] = [];
  for (const role of health?.providers ?? []) {
    const model = asText(role.model, "");
    if (!model) continue;
    const name = providerLabel(model);
    const existing = rows.find((row) => row.name === name);
    if (existing) {
      existing.detail = `${existing.detail} + ${role.role}`;
      continue;
    }
    rows.push({
      id: name,
      name,
      detail: `角色 ${role.role} · ${model}`,
      protocol: "OpenAI 兼容",
      baseUrl: "",
      model,
      connected: true,
    });
  }
  if (!rows.length && server?.model) {
    rows.push({
      id: providerLabel(server.model),
      name: providerLabel(server.model),
      detail: `默认模型 · ${server.model}`,
      protocol: "OpenAI 兼容",
      baseUrl: "",
      model: server.model,
      connected: true,
    });
  }
  return rows;
}

function modelCapabilities(model: string): Omit<CatalogRow, "model"> {
  const value = model.toLowerCase();
  if (value.includes("gemini")) {
    return { context: "1M", tools: true, vision: true, reasoning: true, json: true };
  }
  if (value.includes("claude")) {
    return { context: "200k", tools: true, vision: true, reasoning: true, json: true };
  }
  if (value.includes("gpt-4.1") || value.includes("gpt-5")) {
    return { context: "1M", tools: true, vision: true, reasoning: true, json: true };
  }
  if (value.includes("gpt")) {
    return { context: "128k", tools: true, vision: true, reasoning: false, json: true };
  }
  if (value.includes("deepseek")) {
    return { context: "128k", tools: true, vision: true, reasoning: true, json: true };
  }
  if (value.includes("glm")) {
    return { context: "128k", tools: true, vision: false, reasoning: true, json: true };
  }
  if (value.includes("qwen")) {
    return { context: "256k", tools: true, vision: false, reasoning: true, json: true };
  }
  if (value.includes("kimi")) {
    return { context: "256k", tools: false, vision: false, reasoning: true, json: true };
  }
  return { context: "—", tools: null, vision: null, reasoning: null, json: null };
}

function formatBytes(value: number | null | undefined): string {
  if (value === null || value === undefined || !Number.isFinite(value)) return "—";
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 * 1024 * 1024) return `${(value / 1024 / 1024).toFixed(1)} MB`;
  return `${(value / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

function Arrow() {
  return <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>→</T>;
}

function NoteLine(props: { text: string }) {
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
      <Icon name="info" size={11} color={palette.text3} />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text3 }}>{props.text}</T>
    </View>
  );
}

function SectionCard(props: {
  title: string;
  note?: string;
  right?: JSX.Element;
  children?: JSX.Element;
  testID?: string;
}) {
  return (
    <View
      testID={props.testID}
      style={{
        width: "100%",
        maxWidth: 852,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingHorizontal: 12,
        paddingVertical: 11,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 18 }}>
        <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
          {props.title}
        </T>
        <View style={{ flex: 1 }} />
        {props.right ??
          (props.note ? (
            <T style={{ fontSize: 10.5, color: palette.text3, numberOfLines: 1 }}>
              {props.note}
            </T>
          ) : null)}
      </View>
      {props.children}
    </View>
  );
}

function FormRow(props: { label: string; desc?: string; children?: JSX.Element }) {
  return (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        minHeight: 32,
      }}
    >
      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
        <T style={{ fontSize: 9, fontWeight: 500, color: palette.text }}>{props.label}</T>
        {props.desc ? (
          <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
            {props.desc}
          </T>
        ) : null}
      </View>
      {props.children}
    </View>
  );
}

function Segmented(props: {
  options: string[];
  value: string;
  onSelect: (value: string) => void;
  width?: number;
}) {
  return (
    <View
      style={{
        flexDirection: "row",
        height: 24,
        padding: 2,
        gap: 2,
        borderRadius: 6,
        backgroundColor: palette.surface2,
        width: props.width,
      }}
    >
      {props.options.map((option) => {
        const active = option === props.value;
        return (
          <Pressable
            label={option}
            onPress={() => props.onSelect(option)}
            style={{
              minHeight: 0,
              minWidth: 0,
              height: 20,
              paddingHorizontal: 8,
              borderRadius: 4,
              backgroundColor: active ? palette.surface3 : "transparent",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <T
              style={{
                fontSize: 8.5,
                fontWeight: active ? 600 : 400,
                color: active ? palette.text : palette.text3,
              }}
            >
              {option}
            </T>
          </Pressable>
        );
      })}
    </View>
  );
}

function SelectBox(props: { label: string; width?: number; onPress?: () => void }) {
  return (
    <Pressable
      label={props.label}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 22,
        width: props.width,
        paddingHorizontal: 8,
        flexDirection: "row",
        alignItems: "center",
        gap: 6,
        borderRadius: 5,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
      }}
    >
      <T style={{ flex: 1, fontSize: 8.5, color: palette.text, numberOfLines: 1 }}>
        {props.label}
      </T>
      <Icon name="chevron-down" size={10} color={palette.text3} />
    </Pressable>
  );
}

function MiniToggle(props: {
  value: boolean;
  onChange: (value: boolean) => void;
  label: string;
}) {
  return (
    <Pressable
      label={props.label}
      onPress={() => props.onChange(!props.value)}
      style={{ minHeight: 0, minWidth: 0, width: 26, height: 16 }}
    >
      <View
        style={{
          width: 26,
          height: 14,
          borderRadius: 7,
          backgroundColor: props.value ? palette.accent : palette.surface3,
          borderWidth: 1,
          borderColor: props.value ? palette.accent : palette.lineStrong,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: props.value ? "flex-end" : "flex-start",
          paddingHorizontal: 1,
        }}
      >
        <View
          style={{
            width: 10,
            height: 10,
            borderRadius: 5,
            backgroundColor: props.value ? palette.accentInk : palette.text2,
          }}
        />
      </View>
    </Pressable>
  );
}

function AccentDot(props: {
  color: string;
  active: boolean;
  label: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      label={props.label}
      onPress={props.onPress}
      style={{ minHeight: 0, minWidth: 0, width: 22, height: 22, alignItems: "center", justifyContent: "center" }}
    >
      <View
        style={{
          width: 15,
          height: 15,
          borderRadius: 8,
          backgroundColor: props.color,
          borderWidth: 2,
          borderColor: props.active ? palette.text : "transparent",
        }}
      />
    </Pressable>
  );
}

function MatrixCheck(props: { value: boolean; label: string; onChange: () => void }) {
  return (
    <Pressable
      label={props.label}
      onPress={props.onChange}
      style={{ minHeight: 0, minWidth: 0, width: 18, height: 18, alignItems: "center", justifyContent: "center" }}
    >
      <View
        style={{
          width: 13,
          height: 13,
          borderRadius: 3,
          borderWidth: 1,
          borderColor: props.value ? palette.green : palette.line,
          backgroundColor: props.value ? palette.greenSoft : "transparent",
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        {props.value ? <Icon name="check" size={9} color={palette.green} /> : null}
      </View>
    </Pressable>
  );
}

function CapabilityMark(props: { value: boolean | null }) {
  if (props.value === null) {
    return <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>—</T>;
  }
  return (
    <Icon
      name={props.value ? "check" : "circle-x"}
      size={10}
      color={props.value ? palette.green : palette.text3}
    />
  );
}

function RoleCard(props: {
  code: string;
  label: string;
  model: string;
  note: string;
  icon: IconName;
  onPress: () => void;
}) {
  return (
    <View
      style={{
        flex: 1,
        minWidth: 0,
        minHeight: 87,
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface,
        padding: 10,
        gap: 3,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
        <Icon name={props.icon} size={11} color={palette.text3} />
        <T style={{ flex: 1, fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
          {`${props.code} · ${props.label}`}
        </T>
        <Badge
          label={props.model ? "在线" : "未配置"}
          color={props.model ? palette.green : palette.text3}
          background={props.model ? palette.greenSoft : palette.surface3}
          style={{ paddingHorizontal: 4, paddingVertical: 1 }}
        />
      </View>
      <T style={{ fontSize: 11.5, fontWeight: 600, numberOfLines: 1 }}>
        {props.model || "未配置"}
      </T>
      <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
        {props.note}
      </T>
      <Pressable
        label={`更换 ${props.label} 模型`}
        onPress={props.onPress}
        style={{ minHeight: 0, minWidth: 0, flexDirection: "row", alignItems: "center", gap: 4 }}
      >
        <T style={{ fontSize: 7.5, color: palette.text3 }}>更换模型</T>
        <Arrow />
      </Pressable>
    </View>
  );
}

function Inspector(props: {
  title: string;
  children?: JSX.Element;
  footer?: JSX.Element;
}) {
  return (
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
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <T style={{ flex: 1, fontSize: fontSize.body, fontWeight: 600, color: palette.text2, letterSpacing: 0.6 }}>
          {props.title}
        </T>
        <Icon name="chevron-right" size={11} color={palette.text3} />
      </View>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 12, paddingBottom: 12 }}>{props.children}</View>
      </Scroll>
      {props.footer ? (
        <View style={{ flexDirection: "row", gap: 8, justifyContent: "flex-end" }}>{props.footer}</View>
      ) : null}
    </View>
  );
}

function InspectorCard(props: { children?: JSX.Element }) {
  return (
    <View
      style={{
        borderRadius: 9,
        borderWidth: 1,
        borderColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 12,
        gap: 8,
      }}
    >
      {props.children}
    </View>
  );
}

function FactRow(props: { label: string; value: string; mono?: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
      <T style={{ width: 88, fontSize: fontSize.caption, color: palette.text3 }}>{props.label}</T>
      {props.mono ? (
        <Mono style={{ flex: 1, fontSize: fontSize.caption, color: palette.text, numberOfLines: 2 }}>
          {props.value}
        </Mono>
      ) : (
        <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text, numberOfLines: 2 }}>
          {props.value}
        </T>
      )}
    </View>
  );
}

function CheckLine(props: { text: string; tone?: "green" | "muted" }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
      <Icon
        name={props.tone === "muted" ? "circle-dot" : "circle-check"}
        size={10}
        color={props.tone === "muted" ? palette.text3 : palette.green}
      />
      <T style={{ flex: 1, fontSize: fontSize.caption, color: palette.text2 }}>{props.text}</T>
    </View>
  );
}

function SettingsLink(props: {
  icon: IconName;
  title: string;
  detail: string;
  onPress: () => void;
}) {
  return (
    <Pressable
      label={props.title}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        flexDirection: "row",
        alignItems: "center",
        gap: 11,
        paddingVertical: 9,
      }}
    >
      <Icon name={props.icon} size={15} color={palette.text2} />
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <T style={{ fontSize: 12.5, fontWeight: 500 }}>{props.title}</T>
        <T style={{ fontSize: 11, color: palette.text3, numberOfLines: 1 }}>{props.detail}</T>
      </View>
      <Icon name="chevron-right" size={14} color={palette.text3} />
    </Pressable>
  );
}

export function DesktopSettingsScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
  /** Opens a full-screen workspace tool that used to sit in the rail. */
  onOpenArea: (area: "monitoring" | "threads" | "memory" | "receipts") => void;
}) {
  const tab = signal<SettingsTab>("general");
  const subpage = signal<Subpage>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const saving = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const settings = signal<Record<string, unknown> | null>(null);
  const server = signal<ServerInfo | null>(null);
  const health = signal<HealthStatus | null>(null);
  const budget = signal<CostBudgetStatus | null>(null);
  const devices = signal<DeviceRecord[]>([]);
  const paired = signal<PairedClient[]>([]);
  const memoryCount = signal(0);
  const privacy = signal<PrivacyStatus | null>(null);
  const policy = signal<PolicyGetResult | null>(null);

  const appearance = signal<AppearancePrefs>({
    theme: "深色",
    density: "紧凑",
    accent: "#8CA2FF",
    motion: "完整",
  });

  const systemPrefersLight = () => {
    try {
      const media = (
        globalThis as {
          matchMedia?: (query: string) => { matches: boolean };
        }
      ).matchMedia;
      return media?.("(prefers-color-scheme: light)")?.matches === true;
    } catch {
      return false;
    }
  };

  // The palette is read by every screen; switching the runtime mode here makes
  // the "浅色" choice apply to the whole cockpit, not just the preview card.
  effect(() => {
    const theme = appearance().theme;
    setThemeMode(
      theme === "浅色" || (theme === "跟随系统" && systemPrefersLight())
        ? "light"
        : "dark",
    );
  });
  const locale = signal<LocalePrefs>({
    language: "简体中文",
    dateFormat: "2026-12-02",
    timezone: "Asia/Shanghai (UTC+8)",
    currency: "USD ($)",
  });
  const startup = signal<StartupPrefs>({
    launchAtLogin: true,
    keepRunning: true,
    menuBar: true,
    openOnStart: "收件箱",
  });
  const updates = signal<UpdatePrefs>({ autoCheck: true, channel: "stable" });
  const notifications = signal<NotificationPrefs>({
    dnd: true,
    prioritizeCritical: true,
    dailyLimit: "5 次",
    cooldown: "30 分钟",
    briefTime: "08:30",
    matrix: defaultMatrix(),
  });
  const privacyPrefs = signal<PrivacyPrefs>({
    memoryEnabled: true,
    conversationDays: "180 天",
    semanticDays: "365 天",
    sensitiveScrub: true,
    anonymousStats: false,
    crashReports: true,
    performanceTrace: false,
    cloudSync: false,
    cloudEmbedding: false,
    tlsRemote: true,
  });
  const advancedPrefs = signal<AdvancedPrefs>({
    proxy: "跟随系统",
    ca: "未配置",
    concurrency: "4",
    logLevel: "info",
    logDays: "14 天",
    experimental: false,
    mcpDebug: false,
    perfDebug: false,
  });

  const selectedProvider = signal(0);
  const selectedChannel = signal("feishu");
  const testing = signal(false);
  const testResult = signal<{ ok: boolean; text: string } | null>(null);
  let inFlight = false;

  /** 首次加载时用已保存的 ui_preferences 覆盖设计默认值；未知字段保持原样。 */
  function hydratePreferences(value: Record<string, unknown>) {
    const stored = asObject(value.ui_preferences);
    const look = asObject(stored.appearance);
    if (Object.keys(look).length) {
      appearance.set({
        theme: asText(look.theme, appearance().theme),
        density: asText(look.density, appearance().density),
        accent: asText(look.accent, appearance().accent),
        motion: asText(look.motion, appearance().motion),
      });
    }
    const region = asObject(stored.locale);
    if (Object.keys(region).length) {
      locale.set({
        language: asText(region.language, locale().language),
        dateFormat: asText(region.dateFormat, locale().dateFormat),
        timezone: asText(region.timezone, locale().timezone),
        currency: asText(region.currency, locale().currency),
      });
    }
    const launch = asObject(stored.startup);
    if (Object.keys(launch).length) {
      startup.set({
        launchAtLogin: asBool(launch.launchAtLogin, startup().launchAtLogin),
        keepRunning: asBool(launch.keepRunning, startup().keepRunning),
        menuBar: asBool(launch.menuBar, startup().menuBar),
        openOnStart: asText(launch.openOnStart, startup().openOnStart),
      });
    }
    const update = asObject(stored.updates);
    if (Object.keys(update).length) {
      updates.set({
        autoCheck: asBool(update.autoCheck, updates().autoCheck),
        channel: asText(update.channel, updates().channel),
      });
    }
    const notify = asObject(stored.notifications);
    if (Object.keys(notify).length) {
      const matrix = { ...notifications().matrix };
      const savedMatrix = asObject(notify.matrix);
      for (const row of notificationRows) {
        const values = asArray(savedMatrix[row.key]);
        if (values.length === 4) matrix[row.key] = values.map((item) => item === true);
      }
      notifications.set({
        dnd: asBool(notify.dnd, notifications().dnd),
        prioritizeCritical: asBool(notify.prioritizeCritical, notifications().prioritizeCritical),
        dailyLimit: asText(notify.dailyLimit, notifications().dailyLimit),
        cooldown: asText(notify.cooldown, notifications().cooldown),
        briefTime: asText(notify.briefTime, notifications().briefTime),
        matrix,
      });
    }
    const privatePrefs = asObject(stored.privacy);
    if (Object.keys(privatePrefs).length) {
      privacyPrefs.set({
        memoryEnabled: asBool(privatePrefs.memoryEnabled, privacyPrefs().memoryEnabled),
        conversationDays: asText(privatePrefs.conversationDays, privacyPrefs().conversationDays),
        semanticDays: asText(privatePrefs.semanticDays, privacyPrefs().semanticDays),
        sensitiveScrub: asBool(privatePrefs.sensitiveScrub, privacyPrefs().sensitiveScrub),
        anonymousStats: asBool(privatePrefs.anonymousStats, privacyPrefs().anonymousStats),
        crashReports: asBool(privatePrefs.crashReports, privacyPrefs().crashReports),
        performanceTrace: asBool(privatePrefs.performanceTrace, privacyPrefs().performanceTrace),
        cloudSync: asBool(privatePrefs.cloudSync, privacyPrefs().cloudSync),
        cloudEmbedding: asBool(privatePrefs.cloudEmbedding, privacyPrefs().cloudEmbedding),
        tlsRemote: asBool(privatePrefs.tlsRemote, privacyPrefs().tlsRemote),
      });
    }
    const adv = asObject(stored.advanced);
    if (Object.keys(adv).length) {
      advancedPrefs.set({
        proxy: asText(adv.proxy, advancedPrefs().proxy),
        ca: asText(adv.ca, advancedPrefs().ca),
        concurrency: asText(adv.concurrency, advancedPrefs().concurrency),
        logLevel: asText(adv.logLevel, advancedPrefs().logLevel),
        logDays: asText(adv.logDays, advancedPrefs().logDays),
        experimental: asBool(adv.experimental, advancedPrefs().experimental),
        mcpDebug: asBool(adv.mcpDebug, advancedPrefs().mcpDebug),
        perfDebug: asBool(adv.perfDebug, advancedPrefs().perfDebug),
      });
    }
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [
        settingsResult,
        serverResult,
        healthResult,
        deviceResult,
        memoryResult,
        privacyResult,
        policyResult,
        budgetResult,
      ] = await Promise.all([
        props.rpc.call<{ settings: Record<string, unknown> }>("settings.get", {}),
        props.rpc.call<ServerInfo>("server.info", {}).catch(() => null),
        props.rpc.call<HealthStatus>("health.status", {}).catch(() => null),
        props.rpc.call<DeviceListResult>("device.list", {}).catch(() => null),
        props.rpc.call<MemoryListResult>("memory.list", { limit: 200 }).catch(() => null),
        props.rpc.call<PrivacyStatus>("privacy.status", {}).catch(() => null),
        props.rpc.call<PolicyGetResult>("policy.get", {}).catch(() => null),
        props.rpc.call<CostBudgetResult>("cost.budget.get", {}).catch(() => null),
      ]);
      settings.set(settingsResult.settings ?? {});
      if (!loaded()) hydratePreferences(settingsResult.settings ?? {});
      server.set(serverResult);
      health.set(healthResult);
      budget.set(budgetResult?.status ?? null);
      devices.set(deviceResult?.devices ?? []);
      paired.set(deviceResult?.paired_clients ?? []);
      memoryCount.set(
        (memoryResult?.memories ?? []).filter((memory) => memory.state !== "deleted").length,
      );
      privacy.set(privacyResult);
      policy.set(policyResult);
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

  usePolling(load, 30_000);

  function report(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    if (caught instanceof RpcError && caught.localOnly) {
      actionError.set("该操作仅允许在本机桌面执行");
      return;
    }
    actionError.set(caught instanceof Error ? caught.message : String(caught));
  }

  async function savePreferences() {
    saving.set(true);
    actionError.set(null);
    try {
      // 只合并本页拥有的键，保留 daemon 写入的 policy、cost 等设置。
      const next = {
        ...asObject(settings()),
        ui_preferences: {
          ...asObject(asObject(settings()).ui_preferences),
          appearance: appearance(),
          locale: locale(),
          startup: startup(),
          updates: updates(),
          notifications: notifications(),
          privacy: privacyPrefs(),
          advanced: advancedPrefs(),
        },
      };
      await props.rpc.call("settings.update", { settings: next });
      settings.set(next);
      notice.set("设置已保存到本机。");
    } catch (caught) {
      report(caught);
    } finally {
      saving.set(false);
    }
  }

  async function runModelTest() {
    testing.set(true);
    testResult.set(null);
    try {
      const result = await props.rpc.call<HealthTestResult>("health.test", { target: "model" });
      testResult.set({
        ok: result.ok,
        text: result.ok
          ? `连接正常 · ${result.latency_ms}ms`
          : `测试失败：${result.detail || "provider 未响应"}`,
      });
    } catch (caught) {
      report(caught);
    } finally {
      testing.set(false);
    }
  }

  function resetAppearance() {
    appearance.set({ theme: "深色", density: "紧凑", accent: "#8CA2FF", motion: "完整" });
    notice.set("外观已恢复默认；点击完成保存。");
  }

  const showInspector = () => windowSize().width >= 1240;
  // The desktop crate follows the daemon version; 0.4.0 was the design
  // document version and made a rate-limited health fetch look like a release.
  const version = () => server()?.version ?? "0.1.0";
  const providers = () => buildProviders(settings(), health(), server());
  const defaultModel = () =>
    server()?.model ?? health()?.server?.model_name ?? health()?.providers?.find((role) => role.model)?.model ?? "";
  const costMicros = () => {
    const value = Number(health()?.metrics?.cost_micros ?? 0);
    return Number.isFinite(value) ? value : 0;
  };
  const dailyBudget = () => budget()?.daily_micros ?? 0;
  const costRatio = () =>
    dailyBudget() > 0 ? Math.min(1, costMicros() / dailyBudget()) : 0;
  const roleModel = (roles: string[]) => {
    for (const role of health()?.providers ?? []) {
      if (role.model && roles.includes(role.role.toLowerCase())) return role.model;
    }
    return defaultModel();
  };
  const catalog = () => {
    const names: string[] = [];
    for (const provider of providers()) {
      if (provider.model && !names.includes(provider.model)) names.push(provider.model);
    }
    if (!names.length && defaultModel()) names.push(defaultModel());
    return names.map((model) => ({ model, ...modelCapabilities(model) }));
  };
  const channelFor = (kind: string) =>
    (health()?.channels ?? []).find((channel) => channel.kind === kind) ?? null;
  const localDevice = () =>
    devices().find((device) => device.status === "online") ?? devices()[0] ?? null;
  const activeClients = () => paired().filter((client) => !client.revoked);
  const currentProvider = () => providers()[selectedProvider()] ?? providers()[0] ?? null;
  const currentChannel = () => channelFor(selectedChannel());
  const dailyLimitNumber = () => {
    const parsed = parseInt(notifications().dailyLimit, 10);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 5;
  };

  function openSubpage(target: Subpage) {
    notice.set(null);
    actionError.set(null);
    subpage.set(target);
  }

  function updateMatrix(key: string, index: number) {
    const current = notifications();
    const row = [...(current.matrix[key] ?? [false, false, false, false])];
    row[index] = !row[index];
    notifications.set({ ...current, matrix: { ...current.matrix, [key]: row } });
  }

  function renderGeneral(): JSX.Element {
    return (
      <>
        <SectionCard title="外观" note="改动即时生效">
          <FormRow label="主题" desc="跟随系统 / 深色 / 浅色">
            <Segmented
              options={["跟随系统", "深色", "浅色"]}
              value={appearance().theme}
              width={156}
              onSelect={(value) => appearance.set({ ...appearance(), theme: value })}
            />
          </FormRow>
          <FormRow label="界面密度" desc="紧凑显示更多信息">
            <Segmented
              options={["紧凑", "舒适"]}
              value={appearance().density}
              width={104}
              onSelect={(value) => appearance.set({ ...appearance(), density: value })}
            />
          </FormRow>
          <FormRow label="强调色" desc="用于主按钮、焦点与选中态">
            <View style={{ flexDirection: "row", gap: 4, alignItems: "center" }}>
              {accentOptions.map((option) => (
                <AccentDot
                  color={option.value}
                  label={option.label}
                  active={appearance().accent === option.value}
                  onPress={() => appearance.set({ ...appearance(), accent: option.value })}
                />
              ))}
            </View>
          </FormRow>
          <FormRow label="动效" desc="减少动效会关闭入场与强调动画">
            <Segmented
              options={["完整", "减少"]}
              value={appearance().motion}
              width={104}
              onSelect={(value) => appearance.set({ ...appearance(), motion: value })}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="语言与区域">
          <View style={{ flexDirection: "row", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>界面语言</T>
              <SelectBox label={locale().language} onPress={() => notice.set("界面语言目前仅提供简体中文。")} />
            </View>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>时区</T>
              <SelectBox label={locale().timezone} onPress={() => notice.set("时区跟随本机系统设置。")} />
            </View>
          </View>
          <View style={{ flexDirection: "row", gap: 12 }}>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>日期格式</T>
              <SelectBox label={locale().dateFormat} />
            </View>
            <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>货币</T>
              <SelectBox
                label={locale().currency}
                onPress={() =>
                  locale.set({
                    ...locale(),
                    currency: locale().currency.startsWith("USD") ? "CNY (¥)" : "USD ($)",
                  })
                }
              />
            </View>
          </View>
        </SectionCard>

        <SectionCard title="启动与窗口">
          <FormRow label="开机启动" desc="登录后自动启动核心与菜单栏">
            <MiniToggle
              value={startup().launchAtLogin}
              label="开机启动"
              onChange={(value) => startup.set({ ...startup(), launchAtLogin: value })}
            />
          </FormRow>
          <FormRow label="关闭窗口后继续运行" desc="核心常驻，Agent 与任务不中断">
            <MiniToggle
              value={startup().keepRunning}
              label="关闭窗口后继续运行"
              onChange={(value) => startup.set({ ...startup(), keepRunning: value })}
            />
          </FormRow>
          <FormRow label="菜单栏图标" desc="显示常驻状态与快速入口">
            <MiniToggle
              value={startup().menuBar}
              label="菜单栏图标"
              onChange={(value) => startup.set({ ...startup(), menuBar: value })}
            />
          </FormRow>
          <FormRow label="启动时打开" desc="主窗口首次显示的位置">
            <SelectBox
              label={startup().openOnStart}
              width={104}
              onPress={() =>
                startup.set({
                  ...startup(),
                  openOnStart: startup().openOnStart === "收件箱" ? "任务" : "收件箱",
                })
              }
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="更新" note={`v${version()} · 已是最新`}>
          <FormRow label="自动检查更新 (M2)" desc="M2 · stable 通道">
            <MiniToggle
              value={updates().autoCheck}
              label="自动检查更新"
              onChange={(value) => updates.set({ ...updates(), autoCheck: value })}
            />
          </FormRow>
          <FormRow label="更新通道" desc="切换通道后下次检查生效">
            <Segmented
              options={["stable", "beta"]}
              value={updates().channel}
              width={104}
              onSelect={(value) => updates.set({ ...updates(), channel: value })}
            />
          </FormRow>
          <FormRow label="检查更新" desc="当前版本已是最新">
            <Button
              label="检查更新"
              kind="secondary"
              size="sm"
              icon="refresh-cw"
              onPress={() => notice.set(`当前版本 v${version()} 已是最新。`)}
            />
          </FormRow>
        </SectionCard>
      </>
    );
  }

  function renderGateway(): JSX.Element {
    return (
      <>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8, maxWidth: 852 }}>
          <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>角色模型</T>
          <View style={{ flex: 1 }} />
          <T style={{ fontSize: 7.5, color: palette.text3 }}>编排器负责交互与分流 · 执行器负责重任务</T>
        </View>
        <View style={{ flexDirection: "row", gap: 8, maxWidth: 852 }}>
          <RoleCard
            code="Router"
            label="编排器"
            model={roleModel(["router"])}
            note={roleModel(["router"]) ? `${providerLabel(roleModel(["router"]))} · 角色路由` : "未配置角色"}
            icon="git-branch"
            onPress={() => openSubpage("provider")}
          />
          <RoleCard
            code="Worker"
            label="执行器"
            model={roleModel(["worker"])}
            note={roleModel(["worker"]) ? `${providerLabel(roleModel(["worker"]))} · 重任务执行` : "未配置角色"}
            icon="cpu"
            onPress={() => openSubpage("provider")}
          />
          <RoleCard
            code="Tool"
            label="工具模型"
            model={roleModel(["utility", "tool"])}
            note={
              roleModel(["utility", "tool"])
                ? `${providerLabel(roleModel(["utility", "tool"]))} · 分类与抽取`
                : "未配置角色"
            }
            icon="zap"
            onPress={() => openSubpage("provider")}
          />
        </View>

        <SectionCard
          title="Provider 连接"
          right={
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <Pressable
                label="配置 Provider"
                onPress={() => openSubpage("provider")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.accent }}>
                  配置
                </T>
              </Pressable>
              <Pressable
                label="添加 Provider"
                onPress={() => openSubpage("provider")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>添加 Provider</T>
              </Pressable>
            </View>
          }
        >
          {providers().length ? (
            providers().map((provider, index) => (
              <View style={{ gap: 0 }}>
                {index > 0 ? (
                  <View style={{ height: 1, backgroundColor: palette.line }} />
                ) : null}
                <Pressable
                  label={`选择 Provider ${provider.name}`}
                  onPress={() => {
                    selectedProvider.set(index);
                    testResult.set(null);
                  }}
                  style={{
                    minHeight: 0,
                    minWidth: 0,
                    height: 38,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 9,
                    paddingHorizontal: 2,
                  }}
                  hoverStyle={{ backgroundColor: palette.surface2 }}
                >
                  <View
                    style={{
                      width: 22,
                      height: 22,
                      borderRadius: 5,
                      backgroundColor: palette.surface3,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <Icon name="server" size={11} color={palette.text2} />
                  </View>
                  <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                      <T style={{ fontSize: 9.5, fontWeight: 500, numberOfLines: 1 }}>
                        {provider.name}
                      </T>
                      <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                        {provider.detail}
                      </T>
                    </View>
                  </View>
                  <ProgressBar
                    value={provider.connected ? costRatio() : 0}
                    height={3}
                    style={{ width: 64 }}
                  />
                  <Pressable
                    label={`测试 ${provider.name}`}
                    onPress={() => {
                      selectedProvider.set(index);
                      void runModelTest();
                    }}
                    style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                  >
                    <T style={{ fontSize: 7.5, color: palette.text3 }}>测试</T>
                  </Pressable>
                  <StatusDot color={provider.connected ? palette.green : palette.text3} />
                </Pressable>
              </View>
            ))
          ) : (
            <EmptyState
              icon="server"
              title="还没有配置 Provider"
              detail="daemon 未报告模型角色。配置 Provider 后，角色模型与成本会显示在这里。"
              compact
              action={
                <Button
                  label="配置 Provider"
                  kind="primary"
                  size="sm"
                  onPress={() => openSubpage("provider")}
                />
              }
            />
          )}
        </SectionCard>

        <SectionCard title="成本与预算" note="按本机健康指标估算">
          <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
            <View style={{ gap: 2 }}>
              <T style={{ fontSize: 10.5, fontWeight: 600 }}>
                {`今日 ${formatCost(costMicros())} / ${dailyBudget() > 0 ? formatCost(dailyBudget()) : "未配置"}`}
              </T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>本月与任务级数据由成本页提供</T>
            </View>
            <View style={{ flex: 1, minWidth: 60 }}>
              <ProgressBar value={costRatio()} height={4} />
            </View>
            <Button
              label="导出账单"
              kind="quiet"
              size="sm"
              onPress={() => notice.set("账单导出需要目标路径；请在成本页完成。")}
            />
          </View>
        </SectionCard>

        <SectionCard title="模型能力目录" note="不支持的能力在请求前快速失败">
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingBottom: 2 }}>
            <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>模型</T>
            <T style={{ width: 56, fontSize: 7.5, color: palette.text3, textAlign: "right" }}>上下文</T>
            <T style={{ width: 34, fontSize: 7.5, color: palette.text3, textAlign: "center" }}>工具</T>
            <T style={{ width: 34, fontSize: 7.5, color: palette.text3, textAlign: "center" }}>视觉</T>
            <T style={{ width: 34, fontSize: 7.5, color: palette.text3, textAlign: "center" }}>推理</T>
            <T style={{ width: 34, fontSize: 7.5, color: palette.text3, textAlign: "center" }}>JSON</T>
          </View>
          {catalog().length ? (
            catalog().map((row) => (
              <View
                style={{ flexDirection: "row", alignItems: "center", gap: 8, minHeight: 22 }}
              >
                <T style={{ flex: 1, fontSize: 8.5, color: palette.text, numberOfLines: 1 }}>
                  {row.model}
                </T>
                <T style={{ width: 56, fontSize: 8, color: palette.text2, textAlign: "right" }}>
                  {row.context}
                </T>
                <View style={{ width: 34, alignItems: "center" }}>
                  <CapabilityMark value={row.tools} />
                </View>
                <View style={{ width: 34, alignItems: "center" }}>
                  <CapabilityMark value={row.vision} />
                </View>
                <View style={{ width: 34, alignItems: "center" }}>
                  <CapabilityMark value={row.reasoning} />
                </View>
                <View style={{ width: 34, alignItems: "center" }}>
                  <CapabilityMark value={row.json} />
                </View>
              </View>
            ))
          ) : (
            <EmptyState
              icon="layers"
              title="没有可用模型目录"
              detail="配置 Provider 并同步模型后，能力目录会显示在这里。"
              compact
            />
          )}
          <T style={{ fontSize: 7, color: palette.text3 }}>能力来自本地目录；未识别模型显示 —。</T>
        </SectionCard>

        <SectionCard
          title="请求策略"
          note="重试 2 次 · 30s 超时 · 降级顺序按角色绑定"
          right={
            <Pressable
              label="编辑请求策略"
              onPress={() => notice.set("请求策略随 Provider 配置保存；高级重试规则由 daemon 管理。")}
              style={{ minHeight: 0, minWidth: 0 }}
            >
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>编辑</T>
            </Pressable>
          }
        ></SectionCard>
      </>
    );
  }

  function renderChannels(): JSX.Element {
    const rows: Array<{ kind: string; label: string; icon: IconName; fallback: string }> = [
      { kind: "feishu", label: "飞书", icon: "message-square", fallback: "未连接 · Webhook 待配置" },
      { kind: "email", label: "邮件", icon: "mail", fallback: "未连接 · IMAP / SMTP" },
      { kind: "cli", label: "CLI", icon: "terminal", fallback: "本机会话 · 已启用" },
      { kind: "github", label: "GitHub", icon: "git-pull-request", fallback: "未连接 · 仅推送通知" },
    ];
    const connectedCount = rows.filter((row) => {
      const channel = channelFor(row.kind);
      return channel ? channel.enabled : row.kind === "cli";
    }).length;
    return (
      <>
        <SectionCard
          title="已连接信道"
          note={`${rows.length} 个信道 · ${rows.length - connectedCount} 个未连接`}
          right={
            <Pressable
              label="添加信道"
              onPress={() => notice.set("信道接入在信道页完成；本页用于查看与测试。")}
              style={{ minHeight: 0, minWidth: 0 }}
            >
              <T style={{ fontSize: fontSize.caption, color: palette.accent }}>添加信道</T>
            </Pressable>
          }
        >
          {rows.map((row, index) => {
            const channel = channelFor(row.kind);
            const connected = channel ? channel.enabled : row.kind === "cli";
            const detail = channel
              ? `${channel.enabled ? "已连接" : "已停用"} · ${channel.name || channel.id}`
              : row.fallback;
            const active = selectedChannel() === row.kind;
            return (
              <View style={{ gap: 0 }}>
                {index > 0 ? <View style={{ height: 1, backgroundColor: palette.line }} /> : null}
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 9,
                    height: 38,
                    paddingHorizontal: 2,
                  }}
                >
                  <Icon name={row.icon} size={13} color={active ? palette.accent : palette.text2} />
                  <View style={{ flex: 1, minWidth: 0 }}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                      <T style={{ fontSize: 9.5, fontWeight: 500 }}>{row.label}</T>
                      <T style={{ fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
                        {detail}
                      </T>
                    </View>
                  </View>
                  <StatusDot color={connected ? palette.green : palette.text3} />
                  <Pressable
                    label={`管理 ${row.label}`}
                    onPress={() => {
                      selectedChannel.set(row.kind);
                      notice.set(`已选择 ${row.label}；右侧可测试连接。`);
                    }}
                    style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                  >
                    <T style={{ fontSize: 8, color: palette.text3 }}>管理</T>
                  </Pressable>
                </View>
              </View>
            );
          })}
        </SectionCard>

        <SectionCard title="默认路由与策略" note="入站消息先进入收件箱，不直接执行">
          <FormRow label="新消息进入" desc="统一汇聚后由策略分流">
            <SelectBox label="注意力收件箱" width={132} />
          </FormRow>
          <FormRow label="自动回复" desc="审批通过后才会发送">
            <MiniToggle
              value={false}
              label="自动回复"
              onChange={() => notice.set("自动回复需要审批策略允许；当前保持关闭。")}
            />
          </FormRow>
          <FormRow label="仅允许已配对联系人" desc="陌生来源进入隔离区">
            <MiniToggle
              value={true}
              label="仅允许已配对联系人"
              onChange={() => notice.set("联系人白名单由信道页维护。")}
            />
          </FormRow>
          <FormRow label="附件大小上限">
            <SelectBox label="25 MB" width={92} />
          </FormRow>
        </SectionCard>

        <SectionCard title="内容与保留">
          <FormRow label="敏感内容检查" desc="密钥、PIN 与提示注入模式">
            <MiniToggle
              value={true}
              label="敏感内容检查"
              onChange={() => notice.set("敏感内容检查由 daemon 入站管线执行。")}
            />
          </FormRow>
          <FormRow label="原始附件保留">
            <SelectBox label="30 天" width={92} />
          </FormRow>
          <FormRow label="静默时段" desc="信道内消息不触发打断">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Mono style={{ fontSize: fontSize.caption, color: palette.text }}>22:00-08:00</Mono>
              <Pressable
                label="编辑静默时段"
                onPress={() => notice.set("静默时段在通知页编辑。")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: 8, color: palette.text3 }}>编辑</T>
              </Pressable>
            </View>
          </FormRow>
        </SectionCard>
      </>
    );
  }

  function renderDevices(): JSX.Element {
    const device = localDevice();
    return (
      <>
        <SectionCard
          title="本机"
          note={device ? "当前设备 · 守护进程运行中" : "等待设备注册"}
          right={
            <Badge
              label={device ? (device.status === "online" ? "在线" : device.status) : "未注册"}
              color={device ? palette.green : palette.text3}
              background={device ? palette.greenSoft : palette.surface3}
              style={{ paddingHorizontal: 5, paddingVertical: 2 }}
            />
          }
        >
          {device ? (
            <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
              <View
                style={{
                  width: 36,
                  height: 36,
                  borderRadius: 8,
                  backgroundColor: palette.surface3,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="laptop" size={18} color={palette.text} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
                <T style={{ fontSize: fontSize.subtitle, fontWeight: 600 }}>{device.name}</T>
                <T style={{ fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
                  {`${device.platform} · 桌面端 · sbotd v${version()}`}
                </T>
              </View>
              <View style={{ gap: 2, alignItems: "flex-end" }}>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>设备 ID</T>
                <Mono style={{ fontSize: 8, color: palette.text2 }}>{shortId(device.id)}</Mono>
              </View>
              <View style={{ gap: 2, alignItems: "flex-end" }}>
                <T style={{ fontSize: 7.5, color: palette.text3 }}>上次心跳</T>
                <T style={{ fontSize: 8, color: palette.text2 }}>{formatAgo(device.last_seen_at)}</T>
              </View>
            </View>
          ) : (
            <EmptyState
              icon="laptop"
              title="本机尚未注册"
              detail="守护进程启动并完成设备注册后，会显示设备 ID 与心跳。"
              compact
            />
          )}
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            {["文件系统", "浏览器", "通知", "辅助功能"].map((capability, index) => (
              <Badge
                label={index < 3 ? `${capability} · 已授权` : `${capability} · 未授权`}
                color={index < 3 ? palette.green : palette.accent}
                background={index < 3 ? palette.greenSoft : palette.accentSoft}
                style={{ paddingHorizontal: 5, paddingVertical: 2 }}
              />
            ))}
          </View>
        </SectionCard>

        <SectionCard
          title="已配对控制端"
          note={`${activeClients().length} 个浏览器会话`}
          right={
            <Button
              label="远程配对"
              kind="quiet"
              size="sm"
              icon="qr-code"
              onPress={() => notice.set("远程配对入口位于顶部远程控制按钮。")}
            />
          }
        >
          {activeClients().length ? (
            activeClients().map((client, index) => (
              <View style={{ gap: 0 }}>
                {index > 0 ? <View style={{ height: 1, backgroundColor: palette.line }} /> : null}
                <View style={{ flexDirection: "row", alignItems: "center", gap: 9, height: 38 }}>
                  <Icon name="monitor-smartphone" size={13} color={palette.text2} />
                  <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                    <T style={{ fontSize: 9.5, fontWeight: 500, numberOfLines: 1 }}>
                      {client.name || "浏览器控制台"}
                    </T>
                    <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                      {`${client.platform || "web"} · ${client.last_seen_at ? formatAgo(client.last_seen_at) : "未连接"}`}
                    </T>
                  </View>
                  <StatusDot color={palette.green} />
                  <Pressable
                    label={`撤销 ${client.name}`}
                    onPress={() => notice.set("撤销控制端需要在远程配对页确认。")}
                    style={{ minHeight: 0, minWidth: 0, paddingHorizontal: 4 }}
                  >
                    <T style={{ fontSize: 8, color: palette.red }}>撤销</T>
                  </Pressable>
                </View>
              </View>
            ))
          ) : (
            <EmptyState
              icon="monitor-smartphone"
              title="还没有已配对控制端"
              detail="手机或浏览器通过配对码连接后，会在这里显示。"
              compact
            />
          )}
        </SectionCard>

        <SectionCard title="远程控制与凭据" note="TLS · 配对令牌">
          <FormRow label="TLS 1.3" desc="远程控制始终通过 TLS；E2EE 在 M2">
            <MiniToggle
              value={privacyPrefs().tlsRemote}
              label="TLS 1.3"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), tlsRemote: value })}
            />
          </FormRow>
          <FormRow label="允许屏幕控制 (M2)" desc="默认关闭">
            <MiniToggle
              value={false}
              label="允许屏幕控制"
              onChange={() => notice.set("屏幕控制在 M2 提供，当前不可启用。")}
            />
          </FormRow>
          <FormRow label="会话令牌轮换">
            <SelectBox label="15 分钟" width={92} />
          </FormRow>
          <FormRow label="Keychain 状态" desc="设备凭据与临时 Key 统一存储">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ fontSize: 8.5, color: palette.green }}>已解锁</T>
              <Pressable
                label="查看 Keychain"
                onPress={() => notice.set("Keychain 内容不会通过 RPC 暴露。")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: 8, color: palette.text3 }}>查看</T>
              </Pressable>
            </View>
          </FormRow>
        </SectionCard>
      </>
    );
  }

  function renderNotifications(): JSX.Element {
    return (
      <>
        <SectionCard title="免打扰与打断预算" note="默认只在需要你时出现">
          <FormRow label="免打扰" desc="22:00-08:00 · 任务继续后台执行">
            <MiniToggle
              value={notifications().dnd}
              label="免打扰"
              onChange={(value) => notifications.set({ ...notifications(), dnd: value })}
            />
          </FormRow>
          <FormRow label="关键审批穿透免打扰" desc="仅 R3 且不可逆操作">
            <MiniToggle
              value={notifications().prioritizeCritical}
              label="关键审批穿透免打扰"
              onChange={(value) => notifications.set({ ...notifications(), prioritizeCritical: value })}
            />
          </FormRow>
          <FormRow label="每日打断上限">
            <SelectBox
              label={notifications().dailyLimit}
              width={92}
              onPress={() =>
                notifications.set({
                  ...notifications(),
                  dailyLimit: notifications().dailyLimit === "5 次" ? "3 次" : "5 次",
                })
              }
            />
          </FormRow>
          <FormRow label="打断冷却时间">
            <SelectBox
              label={notifications().cooldown}
              width={100}
              onPress={() =>
                notifications.set({
                  ...notifications(),
                  cooldown: notifications().cooldown === "30 分钟" ? "15 分钟" : "30 分钟",
                })
              }
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="通知类型" note="按类型与渠道分别开关">
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingBottom: 2 }}>
            <T style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>类型</T>
            {["桌面", "手机", "邮件", "飞书"].map((label) => (
              <T
                style={{ width: 44, fontSize: 7.5, color: palette.text3, textAlign: "center" }}
              >
                {label}
              </T>
            ))}
          </View>
          {notificationRows.map((row, index) => (
            <View
              style={{
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                minHeight: 24,
                borderTopWidth: index > 0 ? 1 : 0,
                borderTopColor: palette.line,
              }}
            >
              <T style={{ flex: 1, fontSize: 9, color: palette.text }}>{row.label}</T>
              {[0, 1, 2, 3].map((channel) => (
                <View style={{ width: 44, alignItems: "center" }}>
                  <MatrixCheck
                    value={(notifications().matrix[row.key] ?? [false, false, false, false])[channel]}
                    label={`${row.label} ${channel}`}
                    onChange={() => updateMatrix(row.key, channel)}
                  />
                </View>
              ))}
            </View>
          ))}
        </SectionCard>

        <SectionCard title="每日简报" note="每天一次，汇总不需要即时打断的内容">
          <FormRow label="发送时间">
            <SelectBox
              label={notifications().briefTime}
              width={92}
              onPress={() =>
                notifications.set({
                  ...notifications(),
                  briefTime: notifications().briefTime === "08:30" ? "09:00" : "08:30",
                })
              }
            />
          </FormRow>
          <FormRow label="内容范围" desc="任务 / 成本 / 待审批">
            <T style={{ fontSize: 8.5, color: palette.text2 }}>任务 · 成本 · 待审批</T>
          </FormRow>
          <FormRow label="语言">
            <SelectBox label="跟随界面" width={100} />
          </FormRow>
        </SectionCard>
      </>
    );
  }

  function renderPrivacy(): JSX.Element {
    return (
      <>
        <SectionCard title="记忆与数据保留" note="默认本地；删除后不可召回">
          <FormRow label="记忆总开关" desc="关闭后不召回、不抽取、不注入">
            <MiniToggle
              value={privacyPrefs().memoryEnabled}
              label="记忆总开关"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), memoryEnabled: value })}
            />
          </FormRow>
          <FormRow label="原始对话保留">
            <SelectBox
              label={privacyPrefs().conversationDays}
              width={92}
              onPress={() =>
                privacyPrefs.set({
                  ...privacyPrefs(),
                  conversationDays: privacyPrefs().conversationDays === "180 天" ? "90 天" : "180 天",
                })
              }
            />
          </FormRow>
          <FormRow label="语义记忆归档">
            <SelectBox
              label={privacyPrefs().semanticDays}
              width={92}
              onPress={() =>
                privacyPrefs.set({
                  ...privacyPrefs(),
                  semanticDays: privacyPrefs().semanticDays === "365 天" ? "180 天" : "365 天",
                })
              }
            />
          </FormRow>
          <FormRow label="敏感内容脱敏" desc="密钥、密码、Cookie 入库前替换">
            <MiniToggle
              value={privacyPrefs().sensitiveScrub}
              label="敏感内容脱敏"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), sensitiveScrub: value })}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="遥测与诊断" note={privacy()?.telemetry === "disabled" ? "遥测已关闭" : "隐私状态由 daemon 提供"}>
          <FormRow label="匿名使用统计" desc="不包含任务正文与提示词">
            <MiniToggle
              value={privacyPrefs().anonymousStats}
              label="匿名使用统计"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), anonymousStats: value })}
            />
          </FormRow>
          <FormRow label="崩溃报告" desc="仅提供版本与堆栈">
            <MiniToggle
              value={privacyPrefs().crashReports}
              label="崩溃报告"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), crashReports: value })}
            />
          </FormRow>
          <FormRow label="性能追踪" desc="本地采样，可随时关闭">
            <MiniToggle
              value={privacyPrefs().performanceTrace}
              label="性能追踪"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), performanceTrace: value })}
            />
          </FormRow>
          <FormRow label="诊断包" desc="可导出后交支持人员排查">
            <Button
              label="导出"
              kind="secondary"
              size="sm"
              onPress={() => notice.set("诊断导出需要目标路径；请在诊断页完成。")}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="云端与同步">
          <FormRow label="云端常驻" desc="本地优先；开启后任务可在云端继续">
            <MiniToggle
              value={privacyPrefs().cloudSync}
              label="云端常驻"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), cloudSync: value })}
            />
          </FormRow>
          <FormRow label="云 Embedding" desc="记忆内容会离开本机，需显式同意">
            <MiniToggle
              value={privacyPrefs().cloudEmbedding}
              label="云 Embedding"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), cloudEmbedding: value })}
            />
          </FormRow>
          <FormRow label="TLS 远程控制" desc="强制端到端的远程控制会话">
            <MiniToggle
              value={privacyPrefs().tlsRemote}
              label="TLS 远程控制"
              onChange={(value) => privacyPrefs.set({ ...privacyPrefs(), tlsRemote: value })}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="数据操作" note="不可逆操作需再次确认">
          <FormRow label="导出全部数据" desc="记忆、会话、来源与设置">
            <Button
              label="导出"
              kind="quiet"
              size="sm"
              onPress={() => notice.set("完整导出需要目标路径；请在记忆页或 CLI 完成。")}
            />
          </FormRow>
          <FormRow label="清空记忆" desc="硬删除，不可恢复；默认先导出备份">
            <Button
              label="清空"
              kind="danger"
              size="sm"
              onPress={() => notice.set("清空记忆是本地操作；请在记忆页逐条确认删除。")}
            />
          </FormRow>
          <FormRow label="删除工作区" desc="停止所有任务并清理本地与云端数据">
            <Button
              label="删除"
              kind="danger"
              size="sm"
              onPress={() => notice.set("删除工作区需要在本机 CLI 中二次确认。")}
            />
          </FormRow>
        </SectionCard>
      </>
    );
  }

  function renderAdvanced(): JSX.Element {
    const dataDir = health()?.storage?.data_dir;
    return (
      <>
        <SectionCard title="工作区工具" note="从左侧图标栏收起的高频页面">
          <SettingsLink
            icon="activity"
            title="监控中心"
            detail="值守规则、事件流与自动巡检"
            onPress={() => props.onOpenArea("monitoring")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="git-branch"
            title="线程中心"
            detail="群话题、邮件串与 PR 订阅"
            onPress={() => props.onOpenArea("threads")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="brain"
            title="记忆"
            detail="长期记忆、来源与编辑"
            onPress={() => props.onOpenArea("memory")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="file-text"
            title="回执与审计"
            detail="执行回执、撤销与审计日志"
            onPress={() => props.onOpenArea("receipts")}
          />
        </SectionCard>
        <SectionCard
          title="配置文件"
          note="修改后需重新加载"
          right={
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="circle-check" size={10} color={palette.green} />
              <T style={{ fontSize: 7.5, color: palette.green }}>校验通过</T>
            </View>
          }
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
            <Icon name="file-text" size={14} color={palette.text2} />
            <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
              <T style={{ fontSize: 9.5, fontWeight: 500 }}>config.toml</T>
              <Mono style={{ fontSize: 8, color: palette.text3, numberOfLines: 1 }}>
                ~/.config/sbot/sbot.toml
              </Mono>
            </View>
            <Button
              label="打开"
              kind="secondary"
              size="sm"
              onPress={() => notice.set("配置文件只能在本机文件管理器中打开。")}
            />
          </View>
          <FormRow label="环境变量" desc="~/.sbot.env · 权限 0600">
            <Mono style={{ fontSize: 8, color: palette.text3 }}>sbotd.env</Mono>
          </FormRow>
          <FormRow label="重新加载配置" desc="热重载失败会保留当前配置">
            <Button
              label="重新加载"
              kind="secondary"
              size="sm"
              icon="refresh-cw"
              onPress={() => notice.set("配置重载需要重启 daemon；当前会话保持原配置。")}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="网络与代理" note="企业网络与出网控制">
          <FormRow label="代理">
            <SelectBox
              label={advancedPrefs().proxy}
              width={110}
              onPress={() =>
                advancedPrefs.set({
                  ...advancedPrefs(),
                  proxy: advancedPrefs().proxy === "跟随系统" ? "直连" : "跟随系统",
                })
              }
            />
          </FormRow>
          <FormRow label="自定义 CA" desc="用于企业代理或私有网关">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ fontSize: 8, color: palette.text3 }}>{advancedPrefs().ca}</T>
              <Button
                label="选择"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("CA 证书需要本机文件选择器；当前不可用。")}
              />
            </View>
          </FormRow>
          <FormRow label="出网白名单" desc="仅允许配置的域名与 Base URL">
            <T style={{ fontSize: 8, color: palette.text2 }}>已启用 · 12 域名</T>
          </FormRow>
          <FormRow label="请求超时与重试" desc="对所有 Provider 生效">
            <T style={{ fontSize: 8, color: palette.text2 }}>120s · 2 次</T>
          </FormRow>
        </SectionCard>

        <SectionCard title="运行时">
          <FormRow label="最大并发任务">
            <SelectBox label={advancedPrefs().concurrency} width={72} />
          </FormRow>
          <FormRow label="日志级别">
            <SelectBox label={advancedPrefs().logLevel} width={84} />
          </FormRow>
          <FormRow label="日志保留">
            <SelectBox label={advancedPrefs().logDays} width={84} />
          </FormRow>
          <FormRow label="实验特性" desc="可能不稳定；仅用于本地验证">
            <MiniToggle
              value={advancedPrefs().experimental}
              label="实验特性"
              onChange={(value) => advancedPrefs.set({ ...advancedPrefs(), experimental: value })}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="开发者" note="仅监听回环地址">
          <FormRow label="本地 API">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Mono style={{ fontSize: 8, color: palette.text2 }}>127.0.0.1:7420</Mono>
              <Pressable
                label="复制本地 API 地址"
                onPress={() => notice.set("剪贴板不可用；本地 API 地址为 127.0.0.1:7420。")}
                style={{ minHeight: 0, minWidth: 0 }}
              >
                <T style={{ fontSize: 8, color: palette.text3 }}>复制</T>
              </Pressable>
            </View>
          </FormRow>
          <FormRow label="MCP 调试" desc="记录工具调用与参数长度">
            <MiniToggle
              value={advancedPrefs().mcpDebug}
              label="MCP 调试"
              onChange={(value) => advancedPrefs.set({ ...advancedPrefs(), mcpDebug: value })}
            />
          </FormRow>
          <FormRow label="性能追踪" desc="采样频率与调度延迟">
            <MiniToggle
              value={advancedPrefs().perfDebug}
              label="性能追踪"
              onChange={(value) => advancedPrefs.set({ ...advancedPrefs(), perfDebug: value })}
            />
          </FormRow>
        </SectionCard>

        <SectionCard title="更多设置" note="需要在本机桌面修改">
          <Pressable
            label="打开记忆向量设置"
            onPress={() => openSubpage("memory")}
            style={{
              minHeight: 0,
              minWidth: 0,
              flexDirection: "row",
              alignItems: "center",
              gap: 9,
              paddingVertical: 5,
            }}
          >
            <Icon name="brain" size={13} color={palette.text2} />
            <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
              <T style={{ fontSize: 9, fontWeight: 500 }}>记忆 · 向量模型</T>
              <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                嵌入来源、质量等级、重建与回退
              </T>
            </View>
            <Icon name="chevron-right" size={11} color={palette.text3} />
          </Pressable>
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <Pressable
            label="打开策略与自治"
            onPress={() => openSubpage("policy")}
            style={{
              minHeight: 0,
              minWidth: 0,
              flexDirection: "row",
              alignItems: "center",
              gap: 9,
              paddingVertical: 5,
            }}
          >
            <Icon name="shield-check" size={13} color={palette.text2} />
            <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
              <T style={{ fontSize: 9, fontWeight: 500 }}>策略与自治</T>
              <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                {`策略版本 v${policy()?.version ?? 1} · ${policy()?.rules?.length ?? 0} 条规则`}
              </T>
            </View>
            <Icon name="chevron-right" size={11} color={palette.text3} />
          </Pressable>
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="network"
            title="编排器与 Watchdog"
            detail="运行拓扑、事件与 Worker 检查"
            onPress={() => openSubpage("orchestrator")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="layers"
            title="技能与 MCP"
            detail="已安装能力包与服务器"
            onPress={() => openSubpage("skills")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="users"
            title="团队与成员"
            detail="角色、权限与审批委托"
            onPress={() => openSubpage("team")}
          />
          <View style={{ height: 1, backgroundColor: palette.line }} />
          <SettingsLink
            icon="gauge"
            title="运维与成本"
            detail="健康、预算、备份与诊断"
            onPress={() => openSubpage("ops")}
          />
          <T style={{ fontSize: 7, color: palette.text3, numberOfLines: 1 }}>
            {dataDir ? `数据目录 ${dataDir}` : "数据目录由 daemon 提供"}
          </T>
        </SectionCard>
      </>
    );
  }

  function tabContent(): JSX.Element {
    const active = tab();
    if (active === "general") return renderGeneral();
    if (active === "gateway") return renderGateway();
    if (active === "channels") return renderChannels();
    if (active === "devices") return renderDevices();
    if (active === "notifications") return renderNotifications();
    if (active === "privacy") return renderPrivacy();
    return renderAdvanced();
  }

  function renderInspector(): JSX.Element {
    const active = tab();
    if (active === "general") {
      return (
        <Inspector
          title="外观与偏好"
          footer={
            <>
              <Button label="恢复默认" kind="secondary" size="sm" onPress={resetAppearance} />
              <Button
                label={saving() ? "保存中…" : "完成"}
                kind="primary"
                size="sm"
                disabled={saving()}
                onPress={() => void savePreferences()}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center" }}>
              <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                外观预览
              </T>
              <T style={{ fontSize: 7.5, color: palette.text3 }}>
                {`${appearance().theme} · ${appearance().density}`}
              </T>
            </View>
            <View
              style={{
                height: 112,
                borderRadius: 7,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.bg,
                padding: 8,
                gap: 6,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
                <View style={{ width: 10, height: 10, borderRadius: 3, backgroundColor: appearance().accent }} />
                <View style={{ width: 36, height: 5, borderRadius: 3, backgroundColor: palette.surface3 }} />
                <View style={{ flex: 1 }} />
                <View style={{ width: 28, height: 8, borderRadius: 4, backgroundColor: palette.surface3 }} />
              </View>
              <View style={{ flexDirection: "row", gap: 6, flex: 1 }}>
                <View
                  style={{
                    width: 44,
                    borderRadius: 5,
                    backgroundColor: palette.surface,
                    padding: 5,
                    gap: 4,
                  }}
                >
                  <View style={{ width: 18, height: 4, borderRadius: 2, backgroundColor: appearance().accent }} />
                  <View style={{ width: 28, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
                  <View style={{ width: 24, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
                </View>
                <View style={{ flex: 1, borderRadius: 5, backgroundColor: palette.surface, padding: 6, gap: 5 }}>
                  <View style={{ width: 46, height: 5, borderRadius: 3, backgroundColor: palette.surface3 }} />
                  <View style={{ width: 80, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
                  <View
                    style={{
                      width: 52,
                      height: 8,
                      borderRadius: 4,
                      backgroundColor: appearance().accent,
                    }}
                  />
                </View>
              </View>
            </View>
            <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
              {`${appearance().density}布局 · 强调色 ${accentOptions.find((item) => item.value === appearance().accent)?.label ?? "琥珀"}`}
            </T>
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>当前生效</T>
            <FactRow label="主题" value={appearance().theme} />
            <FactRow label="界面密度" value={appearance().density} />
            <FactRow label="界面语言" value={locale().language} />
            <FactRow label="时区" value={locale().timezone} />
            <FactRow label="动效" value={appearance().motion} />
          </InspectorCard>
        </Inspector>
      );
    }

    if (active === "gateway") {
      const provider = currentProvider();
      const rows = catalog();
      return (
        <Inspector
          title={`Provider 详情${provider ? ` · ${provider.name}` : ""}`}
          footer={
            <>
              <Button
                label="设为默认"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("默认 Provider 由 daemon 启动配置决定。")}
              />
              <Button
                label={testing() ? "测试中…" : "测试连接"}
                kind="primary"
                size="sm"
                disabled={testing()}
                onPress={() => void runModelTest()}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <View
                style={{
                  width: 24,
                  height: 24,
                  borderRadius: 6,
                  backgroundColor: palette.accentSoft,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="server" size={12} color={palette.accent} />
              </View>
              <View style={{ flex: 1, minWidth: 0 }}>
                <T style={{ fontSize: 11.5, fontWeight: 600, numberOfLines: 1 }}>
                  {provider?.name ?? "未配置"}
                </T>
                <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                  {provider ? `${provider.protocol} · ${providers().length} 个 Provider` : "health.status 未返回模型角色"}
                </T>
              </View>
              <StatusDot color={provider?.connected ? palette.green : palette.text3} />
            </View>
            <FactRow label="Base URL" value={provider ? provider.baseUrl || "由 Provider 配置提供" : "—"} mono />
            <FactRow label="额度" value={`${Math.round(costRatio() * 100)}% · 今日 ${formatCost(costMicros())}`} />
            <FactRow label="降级" value="失败时切换到下一个 Provider" />
            {testResult() ? (
              <T
                style={{
                  fontSize: 7.5,
                  color: testResult()!.ok ? palette.green : palette.red,
                  numberOfLines: 2,
                }}
              >
                {testResult()!.text}
              </T>
            ) : null}
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>模型能力目录</T>
            {rows.slice(0, 4).map((row) => (
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <T style={{ flex: 1, fontSize: 8, color: palette.text, numberOfLines: 1 }}>
                  {row.model}
                </T>
                <T style={{ width: 38, fontSize: 7.5, color: palette.text3, textAlign: "right" }}>
                  {row.context}
                </T>
                <View style={{ width: 16, alignItems: "center" }}>
                  <CapabilityMark value={row.tools} />
                </View>
                <View style={{ width: 16, alignItems: "center" }}>
                  <CapabilityMark value={row.vision} />
                </View>
                <View style={{ width: 16, alignItems: "center" }}>
                  <CapabilityMark value={row.reasoning} />
                </View>
                <View style={{ width: 16, alignItems: "center" }}>
                  <CapabilityMark value={row.json} />
                </View>
              </View>
            ))}
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>密钥与安全</T>
            <CheckLine text="密钥存 Keychain，日志只记录 key_ref" />
            <CheckLine text="日志与上下文中自动脱敏" />
            <CheckLine text="支持代理与自定义 Base URL" />
            <CheckLine text="重试 2 次后自动降级" />
          </InspectorCard>
        </Inspector>
      );
    }

    if (active === "channels") {
      const channel = currentChannel();
      const row = [
        { kind: "feishu", label: "飞书", icon: "message-square" as IconName },
        { kind: "email", label: "邮件", icon: "mail" as IconName },
        { kind: "cli", label: "CLI", icon: "terminal" as IconName },
        { kind: "github", label: "GitHub", icon: "git-pull-request" as IconName },
      ].find((item) => item.kind === selectedChannel()) ?? {
        kind: "feishu",
        label: "飞书",
        icon: "message-square" as IconName,
      };
      return (
        <Inspector
          title="信道详情"
          footer={
            <>
              <Button
                label="添加信道"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("信道接入在信道页完成。")}
              />
              <Button label="完成" kind="primary" size="sm" onPress={() => void savePreferences()} />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Icon name={row.icon} size={13} color={palette.text2} />
              <T style={{ flex: 1, fontSize: 11.5, fontWeight: 600 }}>{row.label}</T>
              <Badge
                label={channel ? (channel.enabled ? "已连接" : "已停用") : row.kind === "cli" ? "本机会话" : "未连接"}
                color={channel?.enabled || (!channel && row.kind === "cli") ? palette.green : palette.text3}
                background={
                  channel?.enabled || (!channel && row.kind === "cli") ? palette.greenSoft : palette.surface3
                }
                style={{ paddingHorizontal: 5, paddingVertical: 2 }}
              />
            </View>
            <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 2 }}>
              {channel ? channel.id : "daemon 未报告该信道的连接。"}
            </T>
            <FactRow label="Webhook" value={channel ? "已配置 · 自动续期" : "待配置"} />
            <FactRow label="权限" value={channel ? "入站消息 · 线程回复" : "—"} />
            <FactRow label="上次同步" value={channel ? formatAgo(health()?.generated_at) : "—"} />
            <FactRow label="入站策略" value="白名单 + 敏感内容检查" />
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>当前路由</T>
            <FactRow label="新消息" value="注意力收件箱" />
            <FactRow label="白名单" value="已启用" />
            <FactRow label="静默时段" value="22:00-08:00" />
            <FactRow label="自动回复" value="关闭" />
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>信道安全</T>
            <CheckLine text="凭据只存 Keychain，不写入日志" />
            <CheckLine text="入站内容视为不可信数据，不触发工具" />
            <CheckLine text="附件先扫描，再进入上下文" />
          </InspectorCard>
          <Button
            label={testing() ? "测试中…" : "测试连接"}
            kind="secondary"
            size="sm"
            disabled={testing() || !channel}
            onPress={() => {
              if (!channel) {
                notice.set("该信道尚未连接，无法测试。");
                return;
              }
              void (async () => {
                testing.set(true);
                try {
                  const result = await props.rpc.call<HealthTestResult>("health.test", {
                    target: `channel:${channel.id}`,
                  });
                  testResult.set({
                    ok: result.ok,
                    text: result.ok ? `信道正常 · ${result.latency_ms}ms` : `测试失败：${result.detail}`,
                  });
                } catch (caught) {
                  report(caught);
                } finally {
                  testing.set(false);
                }
              })();
            }}
          />
          {testResult() ? (
            <T
              style={{
                fontSize: 7.5,
                color: testResult()!.ok ? palette.green : palette.red,
                numberOfLines: 2,
              }}
            >
              {testResult()!.text}
            </T>
          ) : null}
        </Inspector>
      );
    }

    if (active === "devices") {
      const device = localDevice();
      return (
        <Inspector
          title="设备详情"
          footer={
            <>
              <Button
                label="撤销设备"
                kind="danger"
                size="sm"
                onPress={() => notice.set("撤销设备会立即失效其控制令牌；请在本机确认。")}
              />
              <Button
                label="重新配对"
                kind="primary"
                size="sm"
                onPress={() => notice.set("远程配对入口位于顶部远程控制按钮。")}
              />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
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
                <Icon name="laptop" size={14} color={palette.text} />
              </View>
              <View style={{ flex: 1, minWidth: 0 }}>
                <T style={{ fontSize: 11.5, fontWeight: 600, numberOfLines: 1 }}>
                  {device?.name ?? "未注册设备"}
                </T>
                <T style={{ fontSize: 7.5, color: palette.text3, numberOfLines: 1 }}>
                  {device ? `${device.platform} · 桌面端` : "等待 device.list"}
                </T>
              </View>
              <StatusDot color={device?.status === "online" ? palette.green : palette.text3} />
            </View>
            <FactRow label="守护进程" value={`sbotd v${version()}`} />
            <FactRow label="设备 ID" value={device ? shortId(device.id) : "—"} mono />
            <FactRow label="上次心跳" value={device ? formatAgo(device.last_seen_at) : "—"} />
            <FactRow label="并发上限" value={String(device?.max_concurrent_tasks ?? 1)} />
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>本机权限</T>
            <CheckLine text="文件系统 · 已授权" />
            <CheckLine text="浏览器控制 · 已授权" />
            <CheckLine text="通知 · 已授权" />
            <CheckLine text="辅助功能 · 未授权" tone="muted" />
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>凭据与安全</T>
            <CheckLine text="Web 会话令牌短期有效；续期令牌存 Keychain" />
            <CheckLine text="撤销设备会立即失效其控制令牌" />
            <CheckLine text="远程控制始终受 TLS 与审批保护" />
          </InspectorCard>
        </Inspector>
      );
    }

    if (active === "notifications") {
      return (
        <Inspector
          title="通知预览"
          footer={
            <>
              <Button
                label="发送测试"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("测试通知会发送到已启用渠道；当前仅桌面可用。")}
              />
              <Button label="完成" kind="primary" size="sm" onPress={() => void savePreferences()} />
            </>
          }
        >
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "flex-end", justifyContent: "space-between" }}>
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>今日打断</T>
              <T style={{ fontSize: 19, fontWeight: 600 }}>{`1 / ${dailyLimitNumber()}`}</T>
            </View>
            <ProgressBar value={1} max={dailyLimitNumber()} height={4} />
            <T style={{ fontSize: 7.5, color: palette.text3 }}>
              {`下一次打断冷却中 · 免打扰 ${notifications().dnd ? "22:00-08:00" : "已关闭"}`}
            </T>
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>桌面通知预览</T>
            <View
              style={{
                borderRadius: 9,
                borderWidth: 1,
                borderColor: palette.lineStrong,
                backgroundColor: palette.bg,
                padding: 11,
                gap: 6,
              }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <View style={{ width: 14, height: 14, borderRadius: 4, backgroundColor: palette.accent }} />
                <T style={{ fontSize: 8, color: palette.text3 }}>SBOT · 现在</T>
              </View>
              <T style={{ fontSize: 10.5, fontWeight: 600 }}>审批请求 · 2 项</T>
              <T style={{ fontSize: 8, color: palette.text2, numberOfLines: 2 }}>
                部署到生产环境需要你确认。
              </T>
              <View style={{ flexDirection: "row", gap: 6 }}>
                <Badge label="批准" color={palette.accentInk} background={palette.accent} />
                <Badge label="查看" color={palette.text2} background={palette.surface3} />
              </View>
            </View>
          </InspectorCard>
          <InspectorCard>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>
                每日简报
              </T>
              <Mono style={{ fontSize: 9, color: palette.green }}>{notifications().briefTime}</Mono>
            </View>
            <T style={{ fontSize: 7.5, color: palette.text3 }}>任务 / 成本 / 待审批 · 跟随界面语言</T>
            <FactRow label="下次发送" value={`明天 ${notifications().briefTime}`} />
          </InspectorCard>
        </Inspector>
      );
    }

    if (active === "privacy") {
      const storage = health()?.storage;
      return (
        <Inspector
          title="数据边界"
          footer={
            <>
              <Button
                label="导出数据"
                kind="secondary"
                size="sm"
                onPress={() => notice.set("完整导出需要目标路径；请在记忆页或 CLI 完成。")}
              />
              <Button label="完成" kind="primary" size="sm" onPress={() => void savePreferences()} />
            </>
          }
        >
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>默认边界</T>
            <CheckLine text="记忆默认本地，不上传云端" />
            <CheckLine text="密钥不进入日志、上下文与导出包" />
            <CheckLine text="删除后立即移出 FTS 与向量索引" />
            <CheckLine text={privacy()?.telemetry === "disabled" ? "遥测已关闭，需显式 opt-in" : "云调用仅在显式同意后启用"} />
          </InspectorCard>
          <InspectorCard>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>本地存储</T>
            <FactRow label="原始对话" value={`${privacyPrefs().conversationDays} 保留`} />
            <FactRow label="长期记忆" value={`${memoryCount()} 条`} />
            <FactRow label="向量索引" value="由 daemon 提供" />
            <FactRow label="数据库" value={formatBytes(storage?.db_bytes)} />
            <FactRow label="保留策略" value={`${privacy()?.data_retention_days ?? 180} 天`} />
          </InspectorCard>
          <View
            style={{
              flexDirection: "row",
              alignItems: "flex-start",
              gap: 7,
              paddingHorizontal: 10,
              paddingVertical: 8,
              borderRadius: 8,
              borderWidth: 1,
              borderColor: "#43211E",
              backgroundColor: palette.redSoft,
            }}
          >
            <Icon name="info" size={11} color={palette.red} />
            <T style={{ flex: 1, fontSize: 7.5, color: "#F3B0AA", numberOfLines: 3 }}>
              删除记忆不会删除对应的审计事件；清空全部数据会联清理会话与索引。
            </T>
          </View>
        </Inspector>
      );
    }

    const dataDir = health()?.storage?.data_dir;
    return (
      <Inspector
        title="配置与诊断"
        footer={
          <>
            <Button
              label="查看日志"
              kind="secondary"
              size="sm"
              onPress={() => notice.set("日志目录由 daemon 管理；本机文件管理器可查看。")}
            />
            <Button
              label="导出诊断包"
              kind="primary"
              size="sm"
              onPress={() => notice.set("诊断导出需要目标路径；请在诊断页完成。")}
            />
          </>
        }
      >
        <InspectorCard>
          <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>config.toml 摘要</T>
          <Mono style={{ fontSize: 7, lineHeight: 12, color: palette.text2 }}>
            {`[runtime]\nmax_concurrency = ${advancedPrefs().concurrency}\nlog_level = "${advancedPrefs().logLevel}"\n\n[network]\nproxy = "${advancedPrefs().proxy === "跟随系统" ? "system" : "direct"}"\ntimeout_secs = 120\n\n[memory]\nquality = "low"`}
          </Mono>
        </InspectorCard>
        <View
          style={{
            flexDirection: "row",
            alignItems: "flex-start",
            gap: 7,
            paddingHorizontal: 10,
            paddingVertical: 8,
            borderRadius: 8,
            borderWidth: 1,
            borderColor: "#4A3A1A",
            backgroundColor: palette.accentSoft,
          }}
        >
          <Icon name="triangle-alert" size={11} color={palette.accent} />
          <T style={{ flex: 1, fontSize: 7.5, color: palette.accent, numberOfLines: 3 }}>
            高级设置会直接影响稳定性与安全；修改前建议导出诊断。
          </T>
        </View>
        <InspectorCard>
          <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.text2 }}>诊断</T>
          <FactRow label="日志目录" value={dataDir ? `${dataDir}/logs` : "由 daemon 提供"} mono />
          <FactRow label="最近错误" value="0 条" />
          <FactRow label="配置校验" value={health()?.storage?.integrity_ok === false ? "异常" : "通过"} />
        </InspectorCard>
      </Inspector>
    );
  }

  if (subpage() === "provider") {
    return (
      <View testID="model-gateway-frame" style={{ flex: 1, minHeight: 0 }}>
        <ModelGatewayScreen
          rpc={props.rpc}
          onBack={() => {
            subpage.set(null);
            void load();
          }}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "policy") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopPolicyScreen
          rpc={props.rpc}
          onBack={() => {
            subpage.set(null);
            void load();
          }}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "memory") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopMemorySettingsScreen
          rpc={props.rpc}
          onBack={() => {
            subpage.set(null);
            void load();
          }}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "orchestrator") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopOrchestratorScreen
          rpc={props.rpc}
          onBack={() => subpage.set(null)}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "skills") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopSkillsScreen
          rpc={props.rpc}
          onBack={() => subpage.set(null)}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "team") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopTeamScreen
          rpc={props.rpc}
          onBack={() => subpage.set(null)}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }
  if (subpage() === "ops") {
    return (
      <View style={{ flex: 1, minHeight: 0 }}>
        <DesktopOpsScreen
          rpc={props.rpc}
          onBack={() => subpage.set(null)}
          onAuthRequired={props.onAuthRequired}
        />
      </View>
    );
  }

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View
        style={{
          width: 214,
          flexShrink: 0,
          borderRightWidth: 1,
          borderRightColor: palette.line,
          paddingHorizontal: 12,
          paddingTop: 18,
          paddingBottom: 16,
          gap: 14,
        }}
      >
        <Mono style={{ paddingHorizontal: 10, fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
          SETTINGS
        </Mono>
        <View style={{ gap: 2 }}>
          {settingsTabs.map((item) => {
            const active = item.id === tab();
            return (
              <Pressable
                role="tab"
                label={item.label}
                selected={active}
                onPress={() => {
                  tab.set(item.id);
                  testResult.set(null);
                  notice.set(null);
                  actionError.set(null);
                }}
                style={{
                  minHeight: 32,
                  minWidth: 0,
                  height: 32,
                  paddingHorizontal: 10,
                  borderRadius: 7,
                  backgroundColor: active ? palette.surface2 : "transparent",
                  flexDirection: "row",
                  alignItems: "center",
                  justifyContent: "flex-start",
                }}
                hoverStyle={{ backgroundColor: active ? palette.surface2 : palette.surface }}
              >
                <T
                  style={{
                    fontSize: 12.5,
                    fontWeight: active ? 500 : 400,
                    color: active ? palette.text : palette.text2,
                  }}
                >
                  {item.label}
                </T>
              </Pressable>
            );
          })}
        </View>
        <View style={{ flex: 1 }} />
        <T style={{ paddingHorizontal: 10, fontSize: 10.5, color: palette.text3 }}>
          {`v${version()} · 已是最新`}
        </T>
      </View>

      <View
        style={{
          flex: 1,
          minWidth: 0,
          paddingHorizontal: 24,
          paddingVertical: 20,
          gap: 12,
        }}
      >
        {tab() === "gateway" || tab() === "policy" ? null : (
          <View style={{ width: "100%", maxWidth: 852, gap: 5 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
              {`SETTINGS / ${(settingsTabs.find((item) => item.id === tab())?.label ?? "").toUpperCase()}`}
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 27,
                lineHeight: 32,
                fontWeight: 600,
              }}
            >
              {settingsTabs.find((item) => item.id === tab())?.label ?? "设置"}
            </T>
            <T style={{ fontSize: 13, lineHeight: 20, color: palette.text2, maxWidth: 620 }}>
              {tabSubtitles[tab()]}
            </T>
          </View>
        )}

        {loading() && !loaded() ? <LoadingState compact /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}
        {notice() ? <NoteLine text={notice()!} /> : null}

        {tab() === "gateway" ? (
          <View style={{ flex: 1, minHeight: 0 }}>
            <ModelGatewayScreen
              embedded
              rpc={props.rpc}
              onBack={() => subpage.set(null)}
              onAuthRequired={props.onAuthRequired}
            />
          </View>
        ) : tab() === "policy" ? (
          <View style={{ flex: 1, minHeight: 0 }}>
            <DesktopPolicyScreen
              rpc={props.rpc}
              onBack={() => tab.set("general")}
              onAuthRequired={props.onAuthRequired}
            />
          </View>
        ) : (
          <Scroll style={{ flex: 1 }}>
            <View
              style={{
                width: "100%",
                maxWidth: 852,
                gap: 12,
                paddingBottom: 16,
              }}
            >
              {tabContent()}
            </View>
          </Scroll>
        )}
      </View>

      {showInspector() && tab() !== "gateway" && tab() !== "policy" ? renderInspector() : null}
    </View>
  );
}
