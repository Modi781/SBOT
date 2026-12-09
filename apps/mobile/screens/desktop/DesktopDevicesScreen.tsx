// 13 · 桌面 · 设备与 sbotd — execution stays where the data is. Devices
// connect out to Core; credentials enter model context as handles only.

import { Scroll, View, signal, windowSize } from "nsh";
import { Icon, type IconName } from "../../components/icons";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  IconButton,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, formatClock, shortId, stateLabel } from "../../lib/labels";
import { displayFamily, fontSize, palette } from "../../theme";

interface DeviceRecord {
  id: string;
  name: string;
  platform: string;
  status: string;
  last_seen_at?: string | null;
  capabilities?: string[];
  max_concurrent_tasks?: number;
  max_daily_tasks?: number;
}

interface DeviceUsage {
  device_id: string;
  active_tasks: number;
  tasks_created_today: number;
}

interface PairedClient {
  sid: string;
  name: string;
  platform: string;
  last_seen_at?: string | null;
  revoked?: boolean;
}

interface DeviceListResult {
  devices: DeviceRecord[];
  paired_clients?: PairedClient[];
  usage?: DeviceUsage[];
}

interface ServerInfo {
  version: string;
  tls: boolean;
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

interface TaskItem {
  id: string;
  title: string;
  state: string;
  created_at?: string;
}

interface TaskListResult {
  tasks: TaskItem[];
}

function deviceIcon(platform: string): IconName {
  const value = platform.toLowerCase();
  if (value.includes("mac") || value.includes("darwin")) return "laptop";
  if (value.includes("ios") || value.includes("android")) return "smartphone";
  if (value.includes("win") || value.includes("linux")) return "monitor";
  return "server";
}

function entryDetail(entry: AuditEntryView): Record<string, unknown> {
  return entry.detail && typeof entry.detail === "object" ? entry.detail : {};
}

function textOf(value: unknown): string | null {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}

function credentialLabel(handle: string): string {
  const value = handle.toLowerCase();
  if (value.includes("github")) return "GitHub · 只读仓库";
  if (value.includes("feishu")) return "飞书 · 机器人";
  if (value.includes("smtp")) return "SMTP · 邮件邮箱";
  if (value.includes("calendar")) return "日历 · 只读";
  return "本机凭据代理";
}

function eventText(entry: AuditEntryView): string {
  const detail = entryDetail(entry);
  return (
    textOf(detail.summary) ??
    textOf(detail.reason) ??
    textOf(detail.message) ??
    entry.action.replace(/_/g, " ")
  );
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

const sandboxRows: Array<{ label: string; value: string }> = [
  { label: "网络", value: "仅出站白名单 · 模型 / 信道 / 包管理" },
  { label: "文件", value: "仅工作区读取；写入需策略允许" },
  { label: "终端", value: "白名单命令；高风险命令二次确认" },
  { label: "凭据", value: "broker 注入 · 上下文只出现句柄" },
];

export function DesktopDevicesScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);
  const testResult = signal<{ ok: boolean; text: string } | null>(null);
  const devices = signal<DeviceRecord[]>([]);
  const usage = signal<DeviceUsage[]>([]);
  const paired = signal<PairedClient[]>([]);
  const server = signal<ServerInfo | null>(null);
  const entries = signal<AuditEntryView[]>([]);
  const tasks = signal<TaskItem[]>([]);
  const selected = signal<string | null>(null);
  const testing = signal(false);
  const revokeArmed = signal<string | null>(null);
  const quotaBusy = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [deviceResult, serverResult, auditResult, taskResult] = await Promise.all([
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc.call<ServerInfo>("server.info", {}).catch(() => null),
        props.rpc.call<AuditListResult>("audit.list", { limit: 200 }).catch(() => null),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }).catch(() => null),
      ]);
      const list = deviceResult.devices ?? [];
      devices.set(list);
      usage.set(deviceResult.usage ?? []);
      paired.set(deviceResult.paired_clients ?? []);
      server.set(serverResult);
      entries.set(auditResult?.entries ?? []);
      tasks.set(taskResult?.tasks ?? []);
      if (!selected() && list.length) selected.set(list[0].id);
      if (selected() && !list.some((device) => device.id === selected())) {
        selected.set(list.length ? list[0].id : null);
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

  usePolling(load, 30_000);

  const usageFor = (deviceId: string) =>
    usage().find((item) => item.device_id === deviceId) ?? {
      device_id: deviceId,
      active_tasks: 0,
      tasks_created_today: 0,
    };
  const selectedDevice = () => devices().find((device) => device.id === selected()) ?? null;
  const online = () => devices().filter((device) => device.status === "online").length;
  const offline = () => devices().filter((device) => device.status === "offline").length;

  // task_created audit entries carry the device; build the task → device map
  // once per render so the queue and credential cards can be scoped.
  const taskDeviceMap = () => {
    const map = new Map<string, string>();
    for (const entry of entries()) {
      if (entry.action !== "task_created") continue;
      const detail = entryDetail(entry);
      const taskId = textOf(detail.task_id) ?? entry.target;
      const deviceId = textOf(detail.device_id);
      if (taskId && deviceId) map.set(taskId, deviceId);
    }
    return map;
  };
  const deviceTasks = (deviceId: string) => {
    const map = taskDeviceMap();
    return tasks().filter((task) => map.get(task.id) === deviceId);
  };
  const credentialRows = () => {
    const seen = new Map<string, Set<string>>();
    for (const entry of entries()) {
      const detail = entryDetail(entry);
      const handles = detail.credentials;
      if (!Array.isArray(handles)) continue;
      const taskId = textOf(detail.task_id) ?? entry.target;
      for (const handle of handles) {
        if (typeof handle !== "string" || !handle.startsWith("cred://")) continue;
        const set = seen.get(handle) ?? new Set<string>();
        if (taskId) set.add(taskId);
        seen.set(handle, set);
      }
    }
    return Array.from(seen.entries()).map(([handle, taskSet]) => ({
      handle,
      tasks: taskSet.size,
    }));
  };
  const deviceCredentials = () => {
    const device = selectedDevice();
    if (!device) return [];
    const own = new Set(deviceTasks(device.id).map((task) => task.id));
    const seen = new Map<string, Set<string>>();
    for (const entry of entries()) {
      const detail = entryDetail(entry);
      const taskId = textOf(detail.task_id);
      if (!taskId || !own.has(taskId)) continue;
      const handles = detail.credentials;
      if (!Array.isArray(handles)) continue;
      for (const handle of handles) {
        if (typeof handle !== "string" || !handle.startsWith("cred://")) continue;
        const set = seen.get(handle) ?? new Set<string>();
        set.add(taskId);
        seen.set(handle, set);
      }
    }
    return Array.from(seen.entries()).map(([handle, taskSet]) => ({
      handle,
      tasks: taskSet.size,
    }));
  };
  const deviceEvents = () => {
    const device = selectedDevice();
    return entries()
      .filter((entry) => {
        const detail = entryDetail(entry);
        const entryDevice = textOf(detail.device_id);
        if (entryDevice && device) return entryDevice === device.id;
        return entry.action.includes("device");
      })
      .slice(0, 4);
  };

  async function testConnection() {
    const device = selectedDevice();
    if (!device || testing()) return;
    testing.set(true);
    testResult.set(null);
    try {
      const result = await props.rpc.call<HealthTestResult>("health.test", {
        target: `device:${device.id}`,
      });
      testResult.set({
        ok: result.ok,
        text: `${result.ok ? "连接正常" : "连接异常"} · ${result.latency_ms}ms · ${result.detail}`,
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

  async function revoke() {
    const device = selectedDevice();
    if (!device) return;
    if (revokeArmed() !== device.id) {
      revokeArmed.set(device.id);
      return;
    }
    try {
      await props.rpc.call("device.revoke", { device_id: device.id });
      revokeArmed.set(null);
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      notice.set(caught instanceof Error ? caught.message : String(caught));
    }
  }

  async function quotaStep(delta: number) {
    const device = selectedDevice();
    if (!device || quotaBusy()) return;
    const current = device.max_concurrent_tasks ?? 1;
    const next = Math.max(1, Math.min(64, current + delta));
    if (next === current) return;
    quotaBusy.set(true);
    try {
      await props.rpc.call("device.quotas.set", {
        device_id: device.id,
        max_concurrent_tasks: next,
        max_daily_tasks: device.max_daily_tasks ?? 0,
      });
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      notice.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      quotaBusy.set(false);
    }
  }

  const showInspector = () => windowSize().width >= 1240;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <View style={{ flex: 1, minWidth: 0, paddingHorizontal: 26, paddingVertical: 24, gap: 12 }}>
        <View style={{ flexDirection: "row", alignItems: "flex-start", justifyContent: "space-between" }}>
          <View style={{ gap: 5 }}>
            <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
              DEVICES · 07
            </Mono>
            <T
              style={{
                fontFamily: displayFamily,
                fontSize: 27,
                lineHeight: 32,
                fontWeight: 600,
              }}
            >
              设备与凭据
            </T>
            <T style={{ fontSize: 13, color: palette.text2 }}>
              执行留在数据所在处。设备出站连接 Core，凭据只以句柄进入模型上下文。
            </T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 24 }}>
            <Button
              label={testing() ? "测试中…" : "配对手机"}
              kind="secondary"
              size="md"
              icon="qr-code"
              onPress={() => notice.set("在顶部远程控制按钮生成二维码；手机扫码后在此查看会话。")}
            />
            <Button
              label="签发设备票据"
              kind="primary"
              size="md"
              icon="plus"
              onPress={() => notice.set("设备注册未通过本页开放；请在设备上运行 sbotd 并注册。")}
            />
          </View>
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
            <T style={{ fontSize: 13, fontWeight: 600 }}>{devices().length}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>已注册</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600, color: palette.green }}>{online()}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>在线</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600 }}>{offline()}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>离线</T>
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
            <T style={{ fontSize: 13, fontWeight: 600 }}>{paired().filter((item) => !item.revoked).length}</T>
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>控制端</T>
          </View>
          <View style={{ flex: 1 }} />
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <StatusDot color={server()?.tls ? palette.green : palette.text3} />
            <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
              WebSocket + TLS 出站 · 无公网入站
            </T>
          </View>
        </View>

        {loading() && !loaded() ? <LoadingState /> : null}
        {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}
        {notice() ? <Note text={notice()!} /> : null}
        {testResult() ? (
          <Note text={testResult()!.text} tone={testResult()!.ok ? "ok" : "warn"} />
        ) : null}

        <Scroll style={{ flex: 1 }}>
          <View style={{ gap: 12, paddingBottom: 16 }}>
            {devices().length ? (
              devices().map((device) => {
                const counters = usageFor(device.id);
                const active = selected() === device.id;
                return (
                  <Pressable
                    label={`查看设备 ${device.name}`}
                    onPress={() => {
                      selected.set(device.id);
                      revokeArmed.set(null);
                      testResult.set(null);
                    }}
                    style={{
                      minHeight: 0,
                      minWidth: 0,
                      borderRadius: 9,
                      borderWidth: 1,
                      borderColor: active ? "#4A3A1A" : palette.line,
                      backgroundColor: active ? palette.surface2 : palette.surface,
                      paddingHorizontal: 13,
                      paddingVertical: 12,
                      gap: 7,
                    }}
                    hoverStyle={{ backgroundColor: palette.surface2 }}
                  >
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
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
                        <Icon
                          name={deviceIcon(device.platform)}
                          size={14}
                          color={device.status === "online" ? palette.text : palette.text3}
                        />
                      </View>
                      <View style={{ flex: 1, minWidth: 0, gap: 1 }}>
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                          <T style={{ fontSize: fontSize.body, fontWeight: 600, numberOfLines: 1 }}>
                            {device.name}
                          </T>
                          <StatusDot
                            color={device.status === "online" ? palette.green : palette.text3}
                            size={4}
                          />
                        </View>
                        <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                          {`${device.platform} · ${device.last_seen_at ? `心跳 ${formatAgo(device.last_seen_at)}` : "从未连接"}${server()?.version ? ` · sbtod ${server()!.version}` : ""}`}
                        </T>
                      </View>
                      <T
                        style={{
                          fontSize: fontSize.micro,
                          color: device.status === "online" ? palette.green : palette.text3,
                        }}
                      >
                        {device.status === "online" ? "在线" : stateLabel(device.status)}
                      </T>
                    </View>

                    {(device.capabilities ?? []).length ? (
                      <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
                        {(device.capabilities ?? []).slice(0, 6).map((capability) => (
                          <Badge
                            label={capability}
                            background={palette.surface3}
                            color={palette.text2}
                            style={{ borderRadius: 4, paddingHorizontal: 5, paddingVertical: 1 }}
                          />
                        ))}
                      </View>
                    ) : null}

                    <View style={{ flexDirection: "row", alignItems: "center", gap: 14 }}>
                      <T style={{ fontSize: fontSize.meta, color: palette.text2 }}>
                        {`${counters.active_tasks} 个任务执行中`}
                      </T>
                      <T style={{ fontSize: fontSize.meta, color: palette.text3 }}>
                        {`今日 ${counters.tasks_created_today} 个任务`}
                      </T>
                      <View style={{ flex: 1 }} />
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {`并发 ${counters.active_tasks}/${device.max_concurrent_tasks ?? 1} · 每日 ${device.max_daily_tasks ? device.max_daily_tasks : "不限"}`}
                      </Mono>
                    </View>
                  </Pressable>
                );
              })
            ) : (
              <EmptyState
                icon="monitor"
                title="没有注册设备"
                detail="在设备上启动 sbotd 并注册后，任务会留在数据所在处执行。"
                action={
                  <Button
                    label="登记新设备"
                    kind="secondary"
                    size="sm"
                    onPress={() => notice.set("设备注册未通过本页开放；请在设备上运行 sbotd 并注册。")}
                  />
                }
              />
            )}

            <View style={{ gap: 7, paddingTop: 2 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                  已配对的控制端
                </T>
                <Mono style={{ fontSize: 10.5, color: palette.text3 }}>
                  {String(paired().filter((item) => !item.revoked).length)}
                </Mono>
              </View>
              <View style={{ borderTopWidth: 1, borderTopColor: palette.line }}>
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 12,
                    paddingVertical: 7,
                    paddingHorizontal: 4,
                    borderBottomWidth: 1,
                    borderBottomColor: palette.line,
                  }}
                >
                  <Mono style={{ width: 78, fontSize: 10, color: palette.text3 }}>SID</Mono>
                  <T style={{ flex: 1.4, fontSize: 10, color: palette.text3 }}>客户端</T>
                  <T style={{ flex: 1, fontSize: 10, color: palette.text3 }}>平台</T>
                  <T style={{ flex: 1, fontSize: 10, color: palette.text3 }}>角色</T>
                  <T style={{ width: 64, fontSize: 10, color: palette.text3 }}>风险上限</T>
                  <T style={{ width: 68, fontSize: 10, color: palette.text3 }}>过期</T>
                  <T style={{ width: 44, fontSize: 10, color: palette.text3, textAlign: "right" }}>操作</T>
                </View>
                {paired().length ? (
                  paired().map((client) => (
                    <View
                      key={client.sid}
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 12,
                        paddingVertical: 10,
                        paddingHorizontal: 4,
                        borderBottomWidth: 1,
                        borderBottomColor: palette.line,
                      }}
                    >
                      <Mono style={{ width: 78, fontSize: 10.5, color: palette.text3 }}>
                        {shortId(client.sid)}
                      </Mono>
                      <T style={{ flex: 1.4, fontSize: 12.5 }} numberOfLines={1}>
                        {client.name}
                      </T>
                      <T style={{ flex: 1, fontSize: 11, color: palette.text2 }} numberOfLines={1}>
                        {client.platform}
                      </T>
                      <T style={{ flex: 1, fontSize: 11, color: palette.text2 }} numberOfLines={1}>
                        {client.revoked ? "已吊销" : client.role ?? "所有者"}
                      </T>
                      <View style={{ width: 64 }}>
                        <Badge
                          label={client.max_risk ?? "R1"}
                          mono
                          textSize={10}
                          color={client.max_risk === "R3" ? palette.red : palette.text2}
                          background={client.max_risk === "R3" ? palette.redSoft : palette.surface2}
                          borderColor={client.max_risk === "R3" ? palette.redLine : palette.line}
                        />
                      </View>
                      <T style={{ width: 68, fontSize: 10.5, color: palette.text3 }}>
                        {client.expires_at ? formatAgo(client.expires_at) : "长期"}
                      </T>
                      <View style={{ width: 44, alignItems: "flex-end" }}>
                        <T style={{ fontSize: 11, color: palette.accent }}>
                          {client.revoked ? "已吊销" : "吊销"}
                        </T>
                      </View>
                    </View>
                  ))
                ) : (
                  <View style={{ paddingVertical: 14 }}>
                    <T style={{ fontSize: 11.5, color: palette.text3 }}>
                      还没有配对的控制端；在顶部远程控制里扫码配对。
                    </T>
                  </View>
                )}
              </View>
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
                  本地凭据代理
                </T>
                <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                  模型上下文只出现句柄
                </T>
              </View>
              {credentialRows().length ? (
                credentialRows()
                  .slice(0, 4)
                  .map((row) => (
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <Icon name="key-round" size={11} color={palette.accent} />
                      <Mono style={{ flex: 1, fontSize: fontSize.meta, color: palette.text, numberOfLines: 1 }}>
                        {row.handle}
                      </Mono>
                      <T style={{ fontSize: fontSize.caption, color: palette.text3, numberOfLines: 1 }}>
                        {credentialLabel(row.handle)}
                      </T>
                      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {`${row.tasks} 个任务使用`}
                      </T>
                    </View>
                  ))
              ) : (
                <EmptyState
                  icon="key-round"
                  title="没有凭据使用记录"
                  detail="凭据只在设备本地注入；审计只记录 cred:// 句柄，不记录明文。"
                  compact
                />
              )}
            </View>

            <View style={{ flexDirection: "row", gap: 10 }}>
              <View
                style={{
                  flex: 1,
                  minWidth: 0,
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
                    最近设备事件
                  </T>
                  <T style={{ fontSize: fontSize.caption, color: palette.accent }}>查看审计 →</T>
                </View>
                {deviceEvents().length ? (
                  deviceEvents().map((entry) => (
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                      <StatusDot color={palette.text3} size={4} />
                      <T style={{ flex: 1, fontSize: fontSize.meta, color: palette.text2, numberOfLines: 1 }}>
                        {eventText(entry)}
                      </T>
                      <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {formatClock(entry.ts)}
                      </Mono>
                    </View>
                  ))
                ) : (
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                    暂无设备事件；心跳、吊销与离线阻塞会写入审计。
                  </T>
                )}
              </View>

              <View
                style={{
                  flex: 1,
                  minWidth: 0,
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
                    执行环境与权限
                  </T>
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>沙箱配置</T>
                </View>
                {sandboxRows.map((row) => (
                  <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 8 }}>
                    <T style={{ width: 34, fontSize: fontSize.micro, color: palette.text3 }}>
                      {row.label}
                    </T>
                    <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text2, numberOfLines: 1 }}>
                      {row.value}
                    </T>
                  </View>
                ))}
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                  策略由本机 sbotd 强制执行；明细未通过 RPC 暴露。
                </T>
              </View>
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
            {`设备详情${selectedDevice() ? ` · ${selectedDevice()!.name}` : ""}`}
          </T>

          {selectedDevice() ? (
            <Scroll style={{ flex: 1 }}>
              <View style={{ gap: 12 }}>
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
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
                    <View
                      style={{
                        width: 30,
                        height: 30,
                        borderRadius: 8,
                        backgroundColor: palette.surface3,
                        alignItems: "center",
                        justifyContent: "center",
                      }}
                    >
                      <Icon name={deviceIcon(selectedDevice()!.platform)} size={15} color={palette.text} />
                    </View>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: fontSize.subtitle, fontWeight: 600, numberOfLines: 1 }}>
                        {selectedDevice()!.name}
                      </T>
                      <T style={{ fontSize: fontSize.micro, color: palette.text3, numberOfLines: 1 }}>
                        {`${selectedDevice()!.platform} · sbtod ${server()?.version ?? "—"} · ${selectedDevice()!.last_seen_at ? formatAgo(selectedDevice()!.last_seen_at) : "从未连接"}`}
                      </T>
                    </View>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                      <StatusDot
                        color={
                          selectedDevice()!.status === "online" ? palette.green : palette.text3
                        }
                        size={4}
                      />
                      <T
                        style={{
                          fontSize: fontSize.micro,
                          color:
                            selectedDevice()!.status === "online" ? palette.green : palette.text3,
                        }}
                      >
                        {selectedDevice()!.status === "online" ? "在线" : stateLabel(selectedDevice()!.status)}
                      </T>
                    </View>
                  </View>

                  <View style={{ flexDirection: "row", gap: 6 }}>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: 7.5, color: palette.text3 }}>并发任务</T>
                      <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>
                        {usageFor(selectedDevice()!.id).active_tasks}
                      </T>
                    </View>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: 7.5, color: palette.text3 }}>今日任务</T>
                      <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>
                        {usageFor(selectedDevice()!.id).tasks_created_today}
                      </T>
                    </View>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: 7.5, color: palette.text3 }}>并发上限</T>
                      <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>
                        {selectedDevice()!.max_concurrent_tasks ?? 1}
                      </T>
                    </View>
                    <View style={{ flex: 1, minWidth: 0 }}>
                      <T style={{ fontSize: 7.5, color: palette.text3 }}>每日上限</T>
                      <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>
                        {selectedDevice()!.max_daily_tasks ? selectedDevice()!.max_daily_tasks : "不限"}
                      </T>
                    </View>
                  </View>

                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 6,
                      borderTopWidth: 1,
                      borderTopColor: palette.line,
                      paddingTop: 8,
                    }}
                  >
                    <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>
                      调整并发配额
                    </T>
                    <IconButton
                      icon="chevron-left"
                      label="降低并发配额"
                      size={11}
                      color={palette.text2}
                      onPress={() => {
                        if (!quotaBusy()) void quotaStep(-1);
                      }}
                      style={{ width: 24, height: 24, minWidth: 24, minHeight: 24 }}
                    />
                    <Mono style={{ fontSize: fontSize.caption, color: palette.text }}>
                      {selectedDevice()!.max_concurrent_tasks ?? 1}
                    </Mono>
                    <IconButton
                      icon="chevron-right"
                      label="提高并发配额"
                      size={11}
                      color={palette.text2}
                      onPress={() => {
                        if (!quotaBusy()) void quotaStep(1);
                      }}
                      style={{ width: 24, height: 24, minWidth: 24, minHeight: 24 }}
                    />
                  </View>
                </View>

                <View style={{ gap: 6 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
                    <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                      执行队列
                    </T>
                    <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                      {`${usageFor(selectedDevice()!.id).active_tasks} 执行中 · 今日 ${usageFor(selectedDevice()!.id).tasks_created_today}`}
                    </T>
                  </View>
                  {deviceTasks(selectedDevice()!.id).length ? (
                    deviceTasks(selectedDevice()!.id)
                      .slice(0, 5)
                      .map((task) => (
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                          <StatusDot
                            color={task.state === "running" ? palette.green : palette.accent}
                            size={4}
                          />
                          <T style={{ flex: 1, fontSize: fontSize.meta, numberOfLines: 1 }}>
                            {task.title}
                          </T>
                          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                            {stateLabel(task.state)}
                          </T>
                          <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                            {shortId(task.id)}
                          </Mono>
                        </View>
                      ))
                  ) : (
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                      队列空闲；新任务会按能力与配额路由到此设备。
                    </T>
                  )}
                </View>

                <View style={{ gap: 6 }}>
                  <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text3, letterSpacing: 0.6 }}>
                    本机凭据
                  </T>
                  {deviceCredentials().length ? (
                    deviceCredentials()
                      .slice(0, 4)
                      .map((row) => (
                        <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
                          <Icon name="key-round" size={10} color={palette.accent} />
                          <Mono style={{ flex: 1, fontSize: fontSize.micro, color: palette.text, numberOfLines: 1 }}>
                            {row.handle}
                          </Mono>
                          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                            {`${row.tasks} 个任务`}
                          </T>
                        </View>
                      ))
                  ) : (
                    <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                      此设备尚未使用凭据；句柄由 broker 在本地注入。
                    </T>
                  )}
                </View>
              </View>
            </Scroll>
          ) : (
            <EmptyState icon="monitor" title="选择一台设备" detail="设备详情、队列与凭据使用会显示在这里。" compact />
          )}

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="shield-check" size={11} color={palette.green} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>
              设备只发起出站连接；吊销后立即断开并暂停队列。
            </T>
          </View>

          <View style={{ flexDirection: "row", gap: 8 }}>
            <Button
              label={revokeArmed() === selectedDevice()?.id ? "确认吊销" : "吊销设备"}
              kind="danger"
              size="md"
              disabled={!selectedDevice()}
              onPress={() => void revoke()}
              style={{ flex: 1 }}
            />
            <Button
              label={testing() ? "测试中…" : "连接测试"}
              kind="primary"
              size="md"
              disabled={!selectedDevice() || testing()}
              onPress={() => void testConnection()}
              style={{ flex: 1 }}
            />
          </View>
        </View>
      ) : null}
    </View>
  );
}
