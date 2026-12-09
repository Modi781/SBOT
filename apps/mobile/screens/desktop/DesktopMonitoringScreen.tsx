// 10 · 桌面 · 监控中心 — watch rules backed by watches.*, with live hits,
// pause/enable and a natural-language rule draft the user confirms before
// watches.create is called.

import { Input } from "nsh/base";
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
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, shortId, stateLabel } from "../../lib/labels";
import type { Task, TaskListResult } from "../../lib/types";
import { displayFamily, palette } from "../../theme";

interface WatchCondition {
  channel_kinds?: string[];
  actors?: string[];
  keywords_all?: string[];
  keywords_any?: string[];
  case_insensitive?: boolean;
}

interface WatchRecord {
  id: string;
  workspace_id?: string;
  name: string;
  enabled: boolean;
  condition: WatchCondition;
  action: string;
  cooldown_secs?: number;
  max_hits_per_hour?: number;
  created_by?: string;
  created_at?: string;
  updated_at?: string;
}

interface WatchHit {
  id: string;
  watch_id: string;
  trigger_id?: string;
  matched_at: string;
  action: string;
  outcome: string;
  task_id?: string | null;
  payload?: Record<string, unknown>;
}

interface WatchListResult {
  watches: WatchRecord[];
}

interface WatchHitsResult {
  hits: WatchHit[];
}

interface WatchResult {
  watch: WatchRecord;
}

interface WatchTestResult {
  matched: boolean;
  reason: string;
}

interface WatchdogView {
  running: boolean;
  last_tick_at?: string | null;
  active_runs: number;
  alerts: number;
}

interface HealthStatus {
  generated_at?: string;
  watchdog?: WatchdogView;
  warnings?: string[];
}

type WatchFilter = "all" | "active" | "quiet" | "paused";
type DraftAction = "notify" | "auto_task" | "ignore";

interface DraftRule {
  name: string;
  channels: string[];
  keywords: string[];
  action: DraftAction;
}

const FILTERS: { key: WatchFilter; label: string }[] = [
  { key: "all", label: "全部" },
  { key: "active", label: "生效" },
  { key: "quiet", label: "静默" },
  { key: "paused", label: "已暂停" },
];

const CHANNEL_LABELS: Record<string, string> = {
  cli: "本地",
  feishu: "飞书",
  email: "邮件",
  webhook: "Webhook",
  timer: "定时",
  web: "Web",
  github: "GitHub",
};

const STOP_PREFIX = /^(当|如果|一旦|只要|有人|有用户|用户|客户|群里|在群里|请|帮我|并|就|时|的时候|提到|说|出现|发现|收到|发来)\s*/;
const QUOTED = /[「“"]([^」”"]{1,24})[」”"]/g;
const KNOWN_TERMS = [
  "报错",
  "挂了",
  "失败",
  "修复",
  "定价",
  "合同",
  "周报",
  "PR",
  "CI",
  "退款",
  "发票",
  "招聘",
  "竞品",
  "发布",
];

function errorText(caught: unknown): string {
  return caught instanceof Error ? caught.message : String(caught);
}

function isToday(timestamp: string | null | undefined): boolean {
  if (!timestamp) return false;
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return false;
  const value = new Date(time);
  const now = new Date();
  return (
    value.getFullYear() === now.getFullYear() &&
    value.getMonth() === now.getMonth() &&
    value.getDate() === now.getDate()
  );
}

function parseDraft(text: string): DraftRule {
  const trimmed = text.trim();
  const firstLine = trimmed.split("\n")[0]?.trim() ?? "";
  const baseName = firstLine.length > 26 ? `${firstLine.slice(0, 26)}…` : firstLine || "新建监控";
  const channels: string[] = [];
  if (/飞书|客户群|群里/.test(trimmed)) channels.push("feishu");
  if (/邮件|邮箱|收件箱/.test(trimmed)) channels.push("email");
  if (/GitHub|PR|合并请求|Issue/i.test(trimmed)) channels.push("github");
  if (/日历|日程|会议/.test(trimmed)) channels.push("timer");
  if (/Webhook/i.test(trimmed)) channels.push("webhook");

  const keywords: string[] = [];
  let quoted: RegExpExecArray | null = null;
  QUOTED.lastIndex = 0;
  while ((quoted = QUOTED.exec(trimmed)) !== null) {
    const value = quoted[1]?.trim();
    if (value && value.length <= 24 && !keywords.includes(value)) keywords.push(value);
  }
  for (const term of KNOWN_TERMS) {
    if (trimmed.includes(term) && !keywords.includes(term)) keywords.push(term);
  }
  if (keywords.length < 3) {
    for (const raw of trimmed.split(/[，,。；;、\n]+/)) {
      let value = raw.trim().replace(STOP_PREFIX, "").replace(/(的时候|时)$/, "").trim();
      if (!value) continue;
      if (value.length > 18) value = value.slice(0, 18);
      if (value.length > 24) continue;
      if (value && !keywords.includes(value)) keywords.push(value);
      if (keywords.length >= 3) break;
    }
  }

  const action: DraftAction = /创建任务|建任务|准备修复|起草|修复方案|交给/.test(trimmed)
    ? "auto_task"
    : /忽略|不通知|只记录/.test(trimmed)
      ? "ignore"
      : "notify";

  const name = keywords.length ? `监控 · ${keywords[0]}` : baseName;
  return { name, channels, keywords: keywords.slice(0, 3), action };
}

function watchIcon(watch: WatchRecord): IconName {
  const channels = watch.condition.channel_kinds ?? [];
  if (channels.includes("email")) return "mail";
  if (channels.includes("github")) return "git-pull-request";
  if (channels.includes("feishu")) return "message-square";
  if (channels.includes("timer")) return "calendar";
  if (channels.includes("webhook") || channels.includes("web")) return "globe";
  const name = watch.name;
  if (/邮件|邮箱/.test(name)) return "mail";
  if (/CI|PR|合并/.test(name)) return "git-branch";
  if (/定价|价格/.test(name)) return "gauge";
  if (/日历|日程/.test(name)) return "calendar";
  if (/报表|日报/.test(name)) return "file-text";
  if (/群|客户/.test(name)) return "message-square";
  return "activity";
}

function actionLabel(action: string): string {
  if (action === "auto_task") return "自动建任务";
  if (action === "ignore") return "仅记录";
  return "通知我";
}

function outcomeLabel(outcome: string): string {
  switch (outcome) {
    case "notified":
      return "已通知";
    case "task_created":
      return "已建任务";
    case "ignored":
      return "已忽略";
    case "suppressed":
      return "已静默";
    default:
      return stateLabel(outcome);
  }
}

function conditionText(watch: WatchRecord): string {
  const parts: string[] = [];
  const condition = watch.condition;
  if (condition.keywords_any?.length) parts.push(`关键词 ${condition.keywords_any.join(" / ")}`);
  if (condition.keywords_all?.length) parts.push(`全部 ${condition.keywords_all.join(" + ")}`);
  if (condition.actors?.length) parts.push(`来自 ${condition.actors.join(" / ")}`);
  return parts.join(" · ") || "匹配任意触发";
}

function sourceText(watch: WatchRecord): string {
  const channels = watch.condition.channel_kinds ?? [];
  if (channels.length) return channels.map((kind) => CHANNEL_LABELS[kind] ?? kind).join(" · ");
  return "全部信道";
}

function SmallToggle(props: { value: boolean; disabled?: boolean; onPress: () => void }) {
  return (
    <Pressable
      label={props.value ? "暂停监控" : "启用监控"}
      disabled={props.disabled}
      onPress={props.onPress}
      style={{ minHeight: 0, minWidth: 0, width: 26, height: 14 }}
    >
      <View
        style={{
          width: 26,
          height: 14,
          borderRadius: 7,
          backgroundColor: props.value ? palette.accent : palette.surface3,
          borderWidth: 1,
          borderColor: props.value ? palette.accent : palette.lineStrong,
          justifyContent: "center",
          paddingHorizontal: 2,
          alignItems: props.value ? "flex-end" : "flex-start",
          opacity: props.disabled ? 0.45 : 1,
        }}
      >
        <View
          style={{
            width: 8,
            height: 8,
            borderRadius: 4,
            backgroundColor: props.value ? palette.accentInk : palette.text2,
          }}
        />
      </View>
    </Pressable>
  );
}

function WatchRow(props: {
  watch: WatchRecord;
  quiet: boolean;
  hitsToday: number;
  selected: boolean;
  busy: boolean;
  onSelect: () => void;
  onToggle: () => void;
}) {
  const status = props.watch.enabled ? (props.quiet ? "静默" : "生效") : "已暂停";
  const color = props.watch.enabled ? (props.quiet ? palette.accent : palette.green) : palette.text3;
  return (
    <Pressable
      label={`监控 ${props.watch.name}`}
      onPress={props.onSelect}
      style={{
        minHeight: 0,
        minWidth: 0,
        height: 44,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingHorizontal: 10,
        backgroundColor: props.selected ? palette.surface2 : palette.surface,
        borderWidth: 1,
        borderColor: props.selected ? palette.lineStrong : palette.line,
        borderRadius: 9,
      }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      <View
        style={{
          width: 28,
          height: 28,
          borderRadius: 7,
          backgroundColor: palette.surface3,
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={watchIcon(props.watch)} size={14} color={palette.text2} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <T style={{ fontSize: 10.5, fontWeight: 600 }} numberOfLines={1}>
            {props.watch.name}
          </T>
          <Badge label={sourceText(props.watch)} style={{ paddingHorizontal: 5, paddingVertical: 1 }} />
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
          <T style={{ flex: 1, fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
            {conditionText(props.watch)}
          </T>
          <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
            →
          </T>
          <T style={{ fontSize: 8.5, color: palette.text2 }} numberOfLines={1}>
            {actionLabel(props.watch.action)}
          </T>
        </View>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5, width: 60, justifyContent: "flex-end" }}>
        <View style={{ width: 5, height: 5, borderRadius: 3, backgroundColor: color }} />
        <T style={{ fontSize: 8, color }} numberOfLines={1}>
          {status}
        </T>
      </View>
      <T style={{ width: 58, fontSize: 7.5, color: palette.text3, textAlign: "right" }} numberOfLines={1}>
        {`今日触发 ${props.hitsToday} 次`}
      </T>
      <SmallToggle value={props.watch.enabled} disabled={props.busy} onPress={props.onToggle} />
      <Icon name="chevron-right" size={12} color={palette.text3} />
    </Pressable>
  );
}

function RuleLine(props: { label: string; value: string; accent?: boolean }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
      <T style={{ width: 46, fontSize: 9, color: palette.text3 }}>{props.label}</T>
      <T
        style={{ flex: 1, fontSize: 9.5, color: props.accent ? palette.accent : palette.text2 }}
        numberOfLines={2}
      >
        {props.value}
      </T>
    </View>
  );
}

export function DesktopMonitoringScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const watches = signal<WatchRecord[]>([]);
  const hits = signal<WatchHit[]>([]);
  const health = signal<HealthStatus | null>(null);
  const filter = signal<WatchFilter>("all");
  const range = signal<"1h" | "24h" | "7d">("24h");
  const busyId = signal<string | null>(null);
  const bulkBusy = signal(false);
  const selectedWatchId = signal<string | null>(null);
  const hitsOpen = signal(false);
  const draftText = signal("");
  const composerOpen = signal(false);
  const createdWatchId = signal<string | null>(null);
  const createdWatchName = signal<string | null>(null);
  const tasks = signal<Task[]>([]);
  const testResult = signal<WatchTestResult | null>(null);
  const testError = signal<string | null>(null);
  const creating = signal(false);
  const testing = signal(false);
  let inFlight = false;
  let lastHealthAt = 0;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const now = Date.now();
      const needsHealth = !health() || now - lastHealthAt > 10_000;
      const [watchResult, hitResult, healthResult, taskResult] = await Promise.all([
        props.rpc.call<WatchListResult>("watches.list", { limit: 100 }),
        props.rpc.call<WatchHitsResult>("watches.hits", { limit: 200 }).catch(() => null),
        needsHealth
          ? props.rpc.call<HealthStatus>("health.status", {}).catch(() => null)
          : Promise.resolve(null),
        props.rpc.call<TaskListResult>("task.list", { limit: 200 }).catch(() => null),
      ]);
      watches.set(watchResult.watches ?? []);
      hits.set(hitResult?.hits ?? []);
      tasks.set(taskResult?.tasks ?? []);
      if (needsHealth) {
        health.set(healthResult);
        lastHealthAt = now;
      }
      error.set(null);
      loaded.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(errorText(caught));
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  usePolling(load, 15_000);

  const latestHit = (watchId: string): WatchHit | null => {
    const list = hits().filter((hit) => hit.watch_id === watchId);
    if (!list.length) return null;
    return list.reduce((latest, hit) =>
      Date.parse(hit.matched_at) > Date.parse(latest.matched_at) ? hit : latest,
    );
  };
  const isQuiet = (watch: WatchRecord) => {
    const latest = latestHit(watch.id);
    if (!watch.enabled || !latest || latest.outcome !== "suppressed") return false;
    return Date.now() - (Date.parse(latest.matched_at) || 0) < 3_600_000;
  };
  const hitsToday = (watchId: string) =>
    hits().filter((hit) => hit.watch_id === watchId && isToday(hit.matched_at)).length;
  const todayHits = () => hits().filter((hit) => isToday(hit.matched_at));
  const notifiedToday = () =>
    todayHits().filter((hit) => hit.outcome === "notified" || hit.outcome === "task_created").length;
  const suppressedToday = () => todayHits().filter((hit) => hit.outcome === "suppressed").length;
  const activeWatches = () => watches().filter((watch) => watch.enabled && !isQuiet(watch));
  const quietWatches = () => watches().filter((watch) => isQuiet(watch));
  const pausedWatches = () => watches().filter((watch) => !watch.enabled);
  const filterCount = (key: WatchFilter) => {
    switch (key) {
      case "active":
        return activeWatches().length;
      case "quiet":
        return quietWatches().length;
      case "paused":
        return pausedWatches().length;
      default:
        return watches().length;
    }
  };
  const visible = () => {
    switch (filter()) {
      case "active":
        return activeWatches();
      case "quiet":
        return quietWatches();
      case "paused":
        return pausedWatches();
      default:
        return watches();
    }
  };
  const selectedWatch = () => watches().find((watch) => watch.id === selectedWatchId()) ?? null;
  const streamHits = () => {
    const selected = selectedWatchId();
    return selected ? hits().filter((hit) => hit.watch_id === selected) : hits();
  };
  const draft = () => parseDraft(draftText());
  const watchdogOk = () => health()?.watchdog?.running === true;
  const watchdogKnown = () => Boolean(health()?.watchdog);

  function editDraft(next: string) {
    draftText.set(next);
    createdWatchId.set(null);
    createdWatchName.set(null);
    testResult.set(null);
    testError.set(null);
  }

  async function toggleWatch(watch: WatchRecord) {
    if (busyId()) return;
    busyId.set(watch.id);
    actionError.set(null);
    try {
      await props.rpc.call<WatchResult>("watches.update", {
        watch_id: watch.id,
        enabled: !watch.enabled,
      });
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      busyId.set(null);
    }
  }

  async function pauseAll() {
    const enabled = watches().filter((watch) => watch.enabled);
    if (!enabled.length || bulkBusy()) return;
    bulkBusy.set(true);
    actionError.set(null);
    try {
      await Promise.all(
        enabled.map((watch) =>
          props.rpc.call<WatchResult>("watches.update", { watch_id: watch.id, enabled: false }),
        ),
      );
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      actionError.set(errorText(caught));
    } finally {
      bulkBusy.set(false);
    }
  }

  async function runTest(watchId: string) {
    const text = draftText().trim();
    if (!text || testing()) return;
    testing.set(true);
    testError.set(null);
    try {
      const result = await props.rpc.call<WatchTestResult>("watches.test", {
        watch_id: watchId,
        text,
        ...(draft().channels.length ? { channel_kind: draft().channels[0] } : {}),
      });
      testResult.set(result);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      testError.set(errorText(caught));
      testResult.set(null);
    } finally {
      testing.set(false);
    }
  }

  async function createWatch() {
    const rule = draft();
    const text = draftText().trim();
    if (!text) {
      testError.set("先描述你要盯的事，再创建监控。");
      return;
    }
    if (!rule.keywords.length) {
      testError.set("没有解析出关键词；请加入会出现在消息里的短语，例如「报错」。");
      return;
    }
    if (creating()) return;
    creating.set(true);
    testError.set(null);
    try {
      const result = await props.rpc.call<WatchResult>("watches.create", {
        name: rule.name,
        condition: {
          channel_kinds: rule.channels,
          actors: [],
          keywords_all: [],
          keywords_any: rule.keywords,
          case_insensitive: true,
        },
        action: rule.action,
        cooldown_secs: 300,
        max_hits_per_hour: 6,
        enabled: true,
      });
      createdWatchId.set(result.watch.id);
      createdWatchName.set(result.watch.name);
      filter.set("all");
      await load();
      await runTest(result.watch.id);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      testError.set(errorText(caught));
    } finally {
      creating.set(false);
    }
  }

  function startNew() {
    draftText.set("");
    createdWatchId.set(null);
    createdWatchName.set(null);
    testResult.set(null);
    testError.set(null);
    composerOpen.set(true);
  }

  const showInspector = () => windowSize().width >= 1240;
  const runningTasks = () => tasks().filter((task) => task.state === "running").length;
  const completedToday = () =>
    tasks().filter((task) => task.state === "done" && isToday(task.ended_at ?? task.created_at)).length;
  const alertsInRange = () => rangeHits().filter((hit) => hit.outcome !== "suppressed").length;
  const rangeHits = () => {
    const span = range() === "1h" ? 3_600_000 : range() === "7d" ? 7 * 86_400_000 : 86_400_000;
    const since = Date.now() - span;
    return hits().filter((hit) => {
      const at = Date.parse(hit.matched_at);
      return Number.isFinite(at) && at >= since;
    });
  };

  return (
    <View testID="desktop-monitoring-screen" style={{ flex: 1, flexDirection: "row", minHeight: 0, backgroundColor: palette.bg }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 18, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 16 }}>
          <View style={{ flex: 1, minWidth: 0, gap: 5 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
              MONITORING · 09
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 27,
                lineHeight: 32,
                fontWeight: 600,
              }}
            >
              监控与 Watchdog
            </T>
            <T style={{ fontSize: 13, color: palette.text2 }} numberOfLines={1}>
              没有进展也是一种状态。监控只在任务偏离预期时告警，不直接杀任务。
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingTop: 24 }}>
            {(["1h", "24h", "7d"] as const).map((value) => (
              <Pressable
                key={value}
                label={`时间范围 ${value}`}
                onPress={() => range.set(value)}
                style={{
                  minHeight: 26,
                  height: 26,
                  paddingHorizontal: 9,
                  borderRadius: 6,
                  borderWidth: 1,
                  borderColor: range() === value ? palette.lineStrong : palette.line,
                  backgroundColor: range() === value ? palette.surface2 : "transparent",
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Mono style={{ fontSize: 10.5, color: range() === value ? palette.text : palette.text3 }}>
                  {value}
                </Mono>
              </Pressable>
            ))}
            <Pressable
              role="button"
              label="刷新监控"
              onPress={() => void load()}
              style={{
                width: 28,
                height: 28,
                minWidth: 28,
                minHeight: 28,
                borderRadius: 6,
                alignItems: "center",
                justifyContent: "center",
              }}
              hoverStyle={{ backgroundColor: palette.surface2 }}
            >
              <Icon name="refresh-cw" size={14} color={palette.text3} />
            </Pressable>
            <Button
              label="全部暂停"
              kind="secondary"
              size="sm"
              disabled={bulkBusy() || !watches().some((watch) => watch.enabled)}
              onPress={() => void pauseAll()}
            />
            <Button label="新建监控" kind="primary" size="sm" onPress={startNew} />
          </View>
        </View>

        <View style={{ flexDirection: "row", gap: 10 }}>
          {[
            { value: String(runningTasks()), label: "运行中任务", tone: palette.text },
            { value: String(completedToday()), label: "今日完成", tone: palette.green },
            { value: String(alertsInRange()), label: "告警触发", tone: palette.wait },
            { value: String(activeWatches().length), label: "生效监控", tone: palette.accent },
          ].map((stat) => (
            <View
              key={stat.label}
              style={{
                flex: 1,
                minWidth: 0,
                borderRadius: 8,
                borderWidth: 1,
                borderColor: palette.line,
                backgroundColor: palette.surface,
                paddingHorizontal: 14,
                paddingVertical: 12,
                gap: 4,
              }}
            >
              <T style={{ fontFamily: displayFamily, fontSize: 22, fontWeight: 600, color: stat.tone }}>
                {stat.value}
              </T>
              <T style={{ fontSize: 10.5, color: palette.text3 }}>{stat.label}</T>
            </View>
          ))}
        </View>

        <Pressable
          label="查看事件流"
          onPress={() => hitsOpen.set(!hitsOpen())}
          style={{
            minHeight: 0,
            minWidth: 0,
            height: 28,
            flexDirection: "row",
            alignItems: "center",
            gap: 8,
            paddingHorizontal: 10,
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 8,
          }}
          hoverStyle={{ backgroundColor: palette.surface2 }}
        >
          <View
            style={{
              width: 6,
              height: 6,
              borderRadius: 3,
              backgroundColor: watchdogOk() ? palette.green : palette.accent,
            }}
          />
          <T style={{ flex: 1, fontSize: 9.5, color: palette.text2 }} numberOfLines={1}>
            {`${watchdogKnown() ? (watchdogOk() ? "Watchdog 正常" : "Watchdog 未运行") : "Watchdog 状态未知"} · ${activeWatches().length} 个监控生效 · 今日触发 ${todayHits().length} 次，静默处理 ${suppressedToday()} 次，只打断你 ${notifiedToday()} 次。`}
          </T>
          <T style={{ fontSize: 9, color: palette.accent }} numberOfLines={1}>
            {hitsOpen() ? "收起事件流 ↑" : "查看事件流 →"}
          </T>
        </Pressable>

        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {actionError() ? <ErrorBanner message={actionError()!} /> : null}

        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {FILTERS.map((item) => (
            <Chip
              label={item.label}
              count={filterCount(item.key)}
              active={filter() === item.key}
              onPress={() => filter.set(item.key)}
            />
          ))}
          <View style={{ flex: 1 }} />
          <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
            按最近触发排序 ⌄
          </T>
        </View>

        {loading() && !loaded() ? <LoadingState label="正在读取监控规则…" /> : null}

        {hitsOpen() ? (
          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              overflow: "hidden",
            }}
          >
            <View
              style={{
                height: 30,
                flexDirection: "row",
                alignItems: "center",
                gap: 8,
                paddingHorizontal: 10,
                borderBottomWidth: 1,
                borderBottomColor: palette.line,
              }}
            >
              <Icon name="activity" size={12} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 10, fontWeight: 600 }} numberOfLines={1}>
                {selectedWatch() ? `事件流 · ${selectedWatch()!.name}` : "最近事件流"}
              </T>
              <T style={{ fontSize: 8.5, color: palette.text3 }}>{`${streamHits().length} 条`}</T>
            </View>
            {streamHits().length ? (
              streamHits().slice(0, 8).map((hit, index) => {
                const watch = watches().find((item) => item.id === hit.watch_id);
                return (
                  <View
                    style={{
                      height: 28,
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                      paddingHorizontal: 10,
                      borderBottomWidth: index < Math.min(streamHits().length, 8) - 1 ? 1 : 0,
                      borderBottomColor: palette.line,
                    }}
                  >
                    <View
                      style={{
                        width: 5,
                        height: 5,
                        borderRadius: 3,
                        backgroundColor:
                          hit.outcome === "suppressed"
                            ? palette.text3
                            : hit.outcome === "ignored"
                              ? palette.text3
                              : palette.green,
                      }}
                    />
                    <T style={{ fontSize: 9, color: palette.text3 }} numberOfLines={1}>
                      {formatAgo(hit.matched_at)}
                    </T>
                    <T style={{ flex: 1, fontSize: 9, color: palette.text2 }} numberOfLines={1}>
                      {watch?.name ?? shortId(hit.watch_id)}
                    </T>
                    <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                      {outcomeLabel(hit.outcome)}
                    </T>
                    {hit.task_id ? (
                      <Mono style={{ fontSize: 8, color: palette.accent }} numberOfLines={1}>
                        {`任务 ${shortId(hit.task_id)}`}
                      </Mono>
                    ) : null}
                  </View>
                );
              })
            ) : (
              <View style={{ padding: 10 }}>
                <T style={{ fontSize: 9, color: palette.text3 }}>还没有触发记录。</T>
              </View>
            )}
          </View>
        ) : null}

        {!showInspector() && composerOpen() ? (
          <View
            style={{
              backgroundColor: palette.accentSoft,
              borderWidth: 1,
              borderColor: "#4A3A1A",
              borderRadius: 10,
              padding: 11,
              gap: 8,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Icon name="sparkles" size={13} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>用一句话描述你要盯的事</T>
              <Pressable label="关闭" onPress={() => composerOpen.set(false)} style={{ minHeight: 0, minWidth: 0 }}>
                <Icon name="x" size={12} color={palette.text3} />
              </Pressable>
            </View>
            <Input
              value={draftText()}
              onChange={(event) => editDraft(event.value)}
              multiline
              placeholder="当有人在客户群提到「报错」或「挂了」时，帮我静默复现并创建任务…"
              style={{
                minHeight: 54,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 7,
                color: palette.text,
                fontSize: 10,
                paddingHorizontal: 9,
                paddingVertical: 7,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ flex: 1, fontSize: 8.5, color: palette.text3 }} numberOfLines={1}>
                {`解析：${draft().keywords.join(" / ") || "等待关键词"} → ${actionLabel(draft().action)}`}
              </T>
              <Button
                label="试运行"
                kind="secondary"
                size="sm"
                disabled={!createdWatchId() || !draftText().trim() || testing()}
                onPress={() => {
                  if (createdWatchId()) void runTest(createdWatchId()!);
                }}
              />
              <Button
                label={createdWatchId() ? "已创建" : "创建监控"}
                kind="primary"
                size="sm"
                disabled={creating() || !draftText().trim() || Boolean(createdWatchId())}
                onPress={() => void createWatch()}
              />
            </View>
            {testError() ? <ErrorBanner message={testError()!} /> : null}
          </View>
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 5, paddingBottom: 12 }}>
            {loaded() && !watches().length ? (
              <EmptyState
                icon="activity"
                title="还没有监控"
                detail="描述你关心的消息、价格或 CI 事件；命中后 SBOT 会通知你或创建任务。"
                action={<Button label="新建监控" kind="primary" size="sm" onPress={startNew} />}
              />
            ) : null}

            {loaded() && watches().length && !visible().length ? (
              <EmptyState
                icon="filter"
                title="没有符合条件的监控"
                detail="切换筛选条件，或新建一条监控。"
                compact
              />
            ) : null}

            {visible().map((watch) => (
              <WatchRow
                watch={watch}
                quiet={isQuiet(watch)}
                hitsToday={hitsToday(watch.id)}
                selected={selectedWatchId() === watch.id}
                busy={busyId() === watch.id}
                onSelect={() =>
                  selectedWatchId.set(selectedWatchId() === watch.id ? null : watch.id)
                }
                onToggle={() => void toggleWatch(watch)}
              />
            ))}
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
            gap: 12,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <T style={{ fontSize: 11.5, fontWeight: 600, color: palette.text2 }}>新建监控</T>
            <Pressable label="清空草稿" onPress={startNew} style={{ minHeight: 0, minWidth: 0 }}>
              <Icon name="x" size={14} color={palette.text3} />
            </Pressable>
          </View>

          <View
            style={{
              backgroundColor: palette.accentSoft,
              borderWidth: 1,
              borderColor: "#4A3A1A",
              borderRadius: 10,
              padding: 11,
              gap: 7,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Icon name="sparkles" size={13} color={palette.accent} />
              <T style={{ flex: 1, fontSize: 10.5, fontWeight: 600 }}>用一句话描述你要盯的事</T>
              <Icon name="arrow-up" size={13} color={palette.accent} />
            </View>
            <Input
              value={draftText()}
              onChange={(event) => editDraft(event.value)}
              multiline
              placeholder="当有人在客户群提到「报错」或「挂了」时，帮我静默复现；确认是项目问题后，准备修复方案，交给我批准。"
              style={{
                minHeight: 82,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 7,
                color: palette.text,
                fontSize: 10,
                paddingHorizontal: 9,
                paddingVertical: 7,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={2}>
              * 试运行支持合成文本，不会产生副作用；创建监控会写入审计。
            </T>
          </View>

          <View
            style={{
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              padding: 10,
              gap: 6,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600, color: palette.text2 }}>解析结果</T>
              <Badge label={createdWatchId() ? "已创建" : "待确认"} color={createdWatchId() ? palette.green : palette.accent} />
            </View>
            <RuleLine
              label="触发源"
              value={draft().channels.length ? draft().channels.map((kind) => CHANNEL_LABELS[kind] ?? kind).join(" · ") : "全部信道"}
            />
            <RuleLine label="条件" value={draft().keywords.join(" / ") || "等待关键词"} />
            <RuleLine label="动作" value={actionLabel(draft().action)} accent={draft().action === "auto_task"} />
            <RuleLine label="打扰策略" value="冷却 5 分钟 · 每小时最多 6 次" />
          </View>

          <View
            style={{
              backgroundColor: testResult()
                ? testResult()!.matched
                  ? palette.greenSoft
                  : palette.surface2
                : palette.greenSoft,
              borderWidth: 1,
              borderColor: testResult()
                ? testResult()!.matched
                  ? "#1D3A2C"
                  : palette.line
                : "#1D3A2C",
              borderRadius: 9,
              padding: 10,
              gap: 5,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Icon
                name={testResult() && !testResult()!.matched ? "circle-x" : "check-check"}
                size={13}
                color={testResult() && !testResult()!.matched ? palette.text3 : palette.green}
              />
              <T style={{ flex: 1, fontSize: 9.5, fontWeight: 600, color: testResult() && !testResult()!.matched ? palette.text2 : palette.green }}>
                {testResult()
                  ? testResult()!.matched
                    ? "试运行命中"
                    : "试运行未命中"
                  : createdWatchId()
                    ? `${createdWatchName() ?? "规则"} · 已创建`
                    : "规则已就绪 · 创建后可试运行"}
              </T>
            </View>
            <T style={{ fontSize: 8.5, color: palette.text3 }} numberOfLines={3}>
              {testResult()
                ? testResult()!.reason || (testResult()!.matched ? "合成文本命中了规则。" : "合成文本没有命中。")
                : "创建监控后，SBOT 会用同一段文字做一次无副作用的规则校验。"}
            </T>
          </View>

          {testError() ? <ErrorBanner message={testError()!} /> : null}
          {actionError() ? <ErrorBanner message={actionError()!} /> : null}

          <View style={{ flex: 1 }} />

          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Button
              label="试运行"
              kind="secondary"
              size="md"
              disabled={!createdWatchId() || !draftText().trim() || testing()}
              onPress={() => {
                if (createdWatchId()) void runTest(createdWatchId()!);
              }}
              style={{ flex: 1 }}
            />
            <Button
              label={createdWatchId() ? "已创建" : "创建监控"}
              kind="primary"
              size="md"
              disabled={creating() || !draftText().trim() || Boolean(createdWatchId())}
              onPress={() => void createWatch()}
              style={{ flex: 1 }}
            />
          </View>
          <T style={{ fontSize: 8, color: palette.text3 }} numberOfLines={2}>
            监控创建后可在列表中随时暂停；命中记录保留在事件流中。
          </T>
        </View>
      ) : null}
    </View>
  );
}
