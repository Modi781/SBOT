import { Scroll, Text, View, signal } from "nsh";
import {
  Badge,
  BrandHeader,
  Button,
  Card,
  KeyValueRow,
  LoadingState,
  PageHeader,
  Pressable,
  SettingRow,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  radius,
  smallSize,
  space,
} from "../components/ui";
import { clearToken, describeToken, saveToken } from "../lib/auth";
import { RpcError, fetchSessionToken, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type {
  DeviceListResult,
  InboxSummary,
  ServerInfo,
  Task,
  TaskListResult,
} from "../lib/types";
import { isActiveState, shortId } from "../lib/labels";

export function MeScreen(props: {
  rpc: RpcClient;
  token: string | null;
  onTokenRefreshed: (token: string) => void;
  onLogout: () => void;
  onOpenDevices: () => void;
  onOpenBrief: () => void;
  onAuthRequired: () => void;
}) {
  const info = signal<ServerInfo | null>(null);
  const devices = signal<DeviceListResult | null>(null);
  const summary = signal<InboxSummary | null>(null);
  const tasks = signal<Task[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionBusy = signal(false);
  const actionMessage = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const logoutArmed = signal(false);
  const stopArmed = signal(false);
  const notice = signal<string | null>(null);
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [serverInfo, deviceList, summaryResult, taskResult] = await Promise.all([
        props.rpc.call<ServerInfo>("server.info", {}),
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc.call<InboxSummary>("inbox.summary", {}),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
      ]);
      info.set(serverInfo);
      devices.set(deviceList);
      summary.set(summaryResult);
      tasks.set(taskResult.tasks ?? []);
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

  async function refreshToken() {
    if (actionBusy()) return;
    actionBusy.set(true);
    actionError.set(null);
    actionMessage.set(null);
    try {
      const token = await fetchSessionToken();
      if (!token) {
        actionError.set("本机会话不可用：请从本机浏览器访问，或粘贴新的能力令牌重新配对。");
        return;
      }
      await saveToken(token);
      props.onTokenRefreshed(token);
      actionMessage.set("已刷新本地令牌。");
      await load();
    } catch (caught) {
      actionError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      actionBusy.set(false);
    }
  }

  async function logout() {
    if (!logoutArmed()) {
      logoutArmed.set(true);
      return;
    }
    actionBusy.set(true);
    try {
      await clearToken();
      props.onLogout();
    } finally {
      actionBusy.set(false);
    }
  }

  async function stopAll() {
    if (!stopArmed()) {
      stopArmed.set(true);
      return;
    }
    const active = tasks().filter((task) => isActiveState(task.state));
    if (!active.length) {
      notice.set("当前没有运行中的任务。");
      stopArmed.set(false);
      return;
    }
    actionBusy.set(true);
    actionError.set(null);
    let stopped = 0;
    try {
      for (const task of active) {
        try {
          await props.rpc.call("task.stop", { task_id: task.id });
          stopped += 1;
        } catch {
          // Keep stopping the rest; report the count below.
        }
      }
      actionMessage.set(`已停止 ${stopped} / ${active.length} 个任务，回执保留。`);
      stopArmed.set(false);
      await load();
    } finally {
      actionBusy.set(false);
    }
  }

  const deviceCount = () => devices()?.devices?.length ?? 0;
  const clientCount = () => devices()?.paired_clients?.length ?? 0;
  const monthTasks = () => {
    const now = new Date();
    return tasks().filter((task) => {
      if (!task.created_at) return false;
      const date = new Date(task.created_at);
      return date.getMonth() === now.getMonth() && date.getFullYear() === now.getFullYear();
    }).length;
  };
  const interruptions = () =>
    `${summary()?.interruptions_today ?? 0}/${summary()?.interruption_budget ?? 5}`;
  const version = () => info()?.version ?? "0.4.0";

  return (
    <View testID="me-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" onDevices={props.onOpenDevices} />
      <PageHeader
        title="我"
        subtitle={`个人工作区 · 本机 · 默认 L2 审批执行`}
        live={!wide}
        actions={
          <Pressable
            label="刷新"
            testID="me-refresh"
            onPress={() => void load()}
            style={{
              width: wide ? 32 : 40,
              height: wide ? 32 : 40,
              borderRadius: radius.md,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Text style={{ fontSize: wide ? 15 : 18, color: palette.text2 }}>↻</Text>
          </Pressable>
        }
      />
      <Scroll style={{ flex: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: wide ? 760 : undefined,
            alignSelf: "center",
            paddingHorizontal: pagePadding(wide),
            paddingBottom: wide ? 30 : 140,
            gap: wide ? space.sm : space.md,
          }}
        >
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? (
            <Card tone="danger">
              <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{error()}</Text>
              <Button label="重试" onPress={() => void load()} />
            </Card>
          ) : null}

          <Card testID="me-account">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 12 }}>
              <View
                style={{
                  width: wide ? 44 : 58,
                  height: wide ? 44 : 58,
                  borderRadius: radius.pill,
                  backgroundColor: palette.surface3,
                  borderWidth: 1,
                  borderColor: palette.line,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Text style={{ fontSize: wide ? 18 : 24, fontWeight: 600, color: palette.text }}>
                  M
                </Text>
              </View>
              <View style={{ flex: 1, gap: 2 }}>
                <Text style={{ fontSize: wide ? 16 : 19, fontWeight: 600, color: palette.text }}>
                  个人工作区
                </Text>
                <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                  本机 · 默认 L2 审批执行
                </Text>
              </View>
              <Badge
                text={props.token ? "已配对" : "未配对"}
                color={props.token ? palette.green : palette.red}
                background={props.token ? color.greenSurface : color.redSurface}
              />
            </View>
            <View style={{ flexDirection: "row", alignItems: "center" }}>
              {[
                { value: deviceCount(), label: "设备" },
                { value: clientCount(), label: "控制端" },
                { value: monthTasks(), label: "本月任务" },
              ].map((item, index) => (
                <View
                  style={{
                    flex: 1,
                    gap: 2,
                    paddingLeft: index === 0 ? 0 : 14,
                    borderLeftWidth: index === 0 ? 0 : 1,
                    borderLeftColor: palette.line,
                  }}
                >
                  <Text style={{ fontSize: wide ? 18 : 22, fontWeight: 600, color: palette.text }}>
                    {item.value}
                  </Text>
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                    {item.label}
                  </Text>
                </View>
              ))}
            </View>
          </Card>

          <SettingRow
            icon="clock"
            label="注意力预算"
            value={`${interruptions()} · 免打扰 22:00`}
            onPress={props.onOpenBrief}
          />
          <SettingRow
            icon="shield"
            label="默认自治等级"
            value="L2 审批执行"
            onPress={() => notice.set("默认自治等级由任务策略决定；可在新建任务时选择。")}
          />
          <SettingRow
            icon="bell"
            label="通知与语音"
            value="推送 M2 · 摘要播报 M2"
            onPress={() => notice.set("推送与语音播报将在 M2 开放；当前使用应用内收件箱。")}
          />
          <SettingRow
            icon="memory"
            label="隐私与记忆"
            value="本地优先 · 可删除"
            onPress={() => notice.set("记忆管理目前在桌面 Web 控制台提供；移动端将在 M2 补齐。")}
          />
          <SettingRow
            icon="devices"
            label="已配对设备"
            value={`${deviceCount()} 台`}
            onPress={props.onOpenDevices}
          />
          <SettingRow
            icon="thread"
            label="外观与语言"
            value="深色 · 中文"
            onPress={() => notice.set("当前固定为深色驾驶舱；浅色主题与多语言将在后续版本提供。")}
          />
          <SettingRow
            icon="doc"
            label="帮助与关于"
            value={`v${version()}`}
            onPress={() => notice.set(`SBOT ${version()} · 本地优先的常驻 Agent 工作区。`)}
          />

          {notice() ? (
            <Card tone="quiet">
              <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>{notice()}</Text>
              <Button label="知道了" compact kind="ghost" onPress={() => notice.set(null)} />
            </Card>
          ) : null}

          <Pressable
            testID="me-stop-all"
            label="一键停止全部任务"
            onPress={() => void stopAll()}
            disabled={actionBusy()}
            style={{
              height: wide ? 40 : 52,
              borderRadius: wide ? radius.md : radius.lg,
              borderWidth: 1,
              borderColor: stopArmed() ? palette.red : "rgba(242,114,106,0.45)",
              backgroundColor: color.redSurface,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.red }}>
              {stopArmed() ? "再次点击确认停止全部任务" : "一键停止全部任务"}
            </Text>
          </Pressable>
          {actionMessage() ? (
            <Text testID="me-action-message" style={{ fontSize: smallSize(wide), color: palette.green }}>
              {actionMessage()}
            </Text>
          ) : null}
          {actionError() ? (
            <Text testID="me-action-error" style={{ fontSize: smallSize(wide), color: palette.red }}>
              {actionError()}
            </Text>
          ) : null}

          <Card tone="quiet">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Text style={{ flex: 1, fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                本机会话
              </Text>
              <Badge
                text={describeToken(props.token)}
                color={palette.text3}
                background={palette.surface3}
              />
            </View>
            <KeyValueRow label="模型" value={info()?.model ?? "未配置"} mono />
            <KeyValueRow label="工作区" value={shortId(info()?.workspace_id)} mono />
            <KeyValueRow label="传输" value={info()?.tls ? "TLS" : "本地 HTTP"} />
            <View style={{ flexDirection: "row", gap: space.sm }}>
              <View style={{ flex: 1 }}>
                <Button
                  testID="me-refresh-token"
                  label={actionBusy() ? "处理中…" : "刷新本地令牌"}
                  onPress={() => void refreshToken()}
                  kind="secondary"
                  disabled={actionBusy()}
                />
              </View>
              <View style={{ flex: 1 }}>
                <Button
                  testID="me-logout"
                  label={logoutArmed() ? "确认退出并清除" : "退出登录"}
                  onPress={() => void logout()}
                  kind="danger"
                  disabled={actionBusy()}
                />
              </View>
            </View>
          </Card>
        </View>
      </Scroll>
    </View>
  );
}
