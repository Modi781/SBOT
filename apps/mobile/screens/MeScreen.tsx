// 16 · 手机 · 我 — identity, preferences and the exit door. The page does
// not carry work flow; it only surfaces the few switches the phone owns and
// keeps logout at the bottom, low and deliberate.

import { Scroll, View, signal, type JSX } from "nsh";
import {
  Badge,
  Button,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
  Toggle,
} from "../components/design";
import { Icon, type IconName } from "../components/icons";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type {
  DeviceListResult,
  InboxSummary,
  ServerInfo,
  TaskListResult,
} from "../lib/types";
import { displayFamily, palette } from "../theme";

function SettingRow(props: {
  icon: IconName;
  name: string;
  value: string;
  testID?: string;
  tone?: string;
  right?: JSX.Element;
  onPress?: () => void;
}) {
  const body = (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 11,
        paddingHorizontal: 14,
        paddingVertical: 11,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      <View
        style={{
          width: 32,
          height: 32,
          borderRadius: 8,
          backgroundColor: palette.surface2,
          alignItems: "center",
          justifyContent: "center",
          flexShrink: 0,
        }}
      >
        <Icon name={props.icon} size={16} color={props.tone ?? palette.text2} />
      </View>
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <T style={{ fontSize: 14, fontWeight: 500, color: props.tone ?? palette.text }} numberOfLines={1}>
          {props.name}
        </T>
        <T style={{ fontSize: 11, color: palette.text3 }} numberOfLines={1}>
          {props.value}
        </T>
      </View>
      {props.right ?? (
        <Icon name="chevron-right" size={15} color={palette.text3} />
      )}
    </View>
  );
  if (!props.onPress) return body;
  return (
    <Pressable
      testID={props.testID}
      label={props.name}
      onPress={props.onPress}
      style={{ minHeight: 0, minWidth: 0 }}
      hoverStyle={{ backgroundColor: palette.surface2 }}
    >
      {body}
    </Pressable>
  );
}

export function MeScreen(props: {
  rpc: RpcClient;
  token: string | null;
  onLogout: () => void;
  onOpenPairing: () => void;
  onOpenVoice?: () => void;
  onAuthRequired: () => void;
}) {
  const info = signal<ServerInfo | null>(null);
  const devices = signal<DeviceListResult | null>(null);
  const tasks = signal<TaskListResult | null>(null);
  const summary = signal<InboxSummary | null>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const busy = signal(false);
  const notice = signal<string | null>(null);
  const noticeError = signal<string | null>(null);
  const dnd = signal(true);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [serverInfo, deviceList, taskResult, inboxSummary] = await Promise.all([
        props.rpc.call<ServerInfo>("server.info", {}),
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc.call<TaskListResult>("task.list", { limit: 200 }).catch(() => null),
        props.rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
      ]);
      info.set(serverInfo);
      devices.set(deviceList);
      tasks.set(taskResult);
      summary.set(inboxSummary);
      if (inboxSummary) dnd.set(inboxSummary.do_not_disturb === true);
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

  async function stopAll() {
    if (busy()) return;
    busy.set(true);
    notice.set(null);
    noticeError.set(null);
    try {
      await props.rpc.call("task.stop_all", {});
      notice.set("已发送停止指令，运行中任务会尽快结束。");
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      noticeError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  const monthTasks = () => {
    const now = new Date();
    const monthStart = new Date(now.getFullYear(), now.getMonth(), 1).getTime();
    return (tasks()?.tasks ?? []).filter((task) => {
      if (!task.created_at) return false;
      const time = Date.parse(task.created_at);
      return Number.isFinite(time) && time >= monthStart;
    }).length;
  };
  const paired = () =>
    (devices()?.paired_clients ?? []).filter((client) => client.revoked !== true);
  const pairingValue = () => {
    const clients = paired();
    if (clients.length === 1) return `已配对 ${clients[0].name}`;
    if (clients.length > 1) return `已配对 ${clients.length} 台设备`;
    return "去配对这台电脑";
  };
  const version = () => (info() ? `sbotd ${info()!.version} · 协议 v1` : "sbotd 0.1.0 · 协议 v1");
  const budgetValue = () => {
    const value = summary();
    if (!value) return "默认 5 次/日";
    return `今日 ${value.interruptions_today} / ${value.interruption_budget} 次`;
  };

  return (
    <View testID="me-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader />
      <MobileTitle title="我" />
      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingBottom: 18, gap: 18 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 12,
              borderRadius: 12,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              padding: 13,
            }}
          >
            <View
              style={{
                width: 44,
                height: 44,
                borderRadius: 10,
                backgroundColor: palette.surface3,
                borderWidth: 1,
                borderColor: palette.lineStrong,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <T style={{ fontFamily: displayFamily, fontSize: 19, fontWeight: 600, color: palette.text2 }}>
                林
              </T>
            </View>
            <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
              <T style={{ fontSize: 16, fontWeight: 600 }}>林舟</T>
              <T style={{ fontSize: 11.5, color: palette.text3 }}>林舟的工作区 · 所有者</T>
              <Mono style={{ fontSize: 10, color: palette.text3 }}>
                {`${monthTasks()} 个本月任务 · ${paired().length} 台已配对`}
              </Mono>
            </View>
            <Badge
              label="OWNER"
              mono
              color={palette.text2}
              background={palette.surface2}
              borderColor={palette.line}
              textSize={9.5}
            />
          </View>

          <View
            style={{
              borderRadius: 12,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              overflow: "hidden",
            }}
          >
            <SettingRow
              icon="bell"
              name="通知与免打扰"
              value={dnd() ? "22:00 — 08:00 静默，只保留异常" : "免打扰已关闭 · 按打断预算提醒"}
              right={
                <Toggle
                  value={dnd()}
                  testID="me-dnd"
                  onChange={(value) => {
                    dnd.set(value);
                    notice.set("免打扰偏好已在本机切换；桌面端同步后生效。");
                  }}
                />
              }
            />
            <SettingRow
              icon="mic"
              name="语音助手"
              value="长按说话，回到同一个 Bot"
              right={<T style={{ fontSize: 10.5, color: palette.text3 }}>实验</T>}
              onPress={props.onOpenVoice}
            />
            <SettingRow
              icon="qr-code"
              name="远程配对"
              value={pairingValue()}
              onPress={props.onOpenPairing}
            />
            <SettingRow
              icon="brain"
              name="记忆"
              value="核心记忆与候选记忆都留在本机"
              onPress={() => notice.set("记忆管理在桌面控制台的「记忆」页完成。")}
            />
            <SettingRow
              icon="info"
              name="关于"
              value={version()}
              onPress={() =>
                notice.set(info() ? `SBOT ${info()!.version} · ${info()!.model ?? "默认模型"}` : "SBOT 0.1.0")
              }
            />
            <SettingRow
              icon="square"
              name="停止全部任务"
              value={`${budgetValue()} · 停止后保留回执`}
              tone={palette.red}
              onPress={() => void stopAll()}
            />
          </View>

          {notice() ? <T style={{ fontSize: 11.5, color: palette.accent }}>{notice()}</T> : null}
          {noticeError() ? <ErrorBanner message={noticeError()!} /> : null}

          <View style={{ gap: 8 }}>
            <Button
              label="退出登录并清除本地令牌"
              kind="danger"
              size="lg"
              icon="log-out"
              onPress={props.onLogout}
              style={{ alignSelf: "stretch", justifyContent: "center" }}
            />
            <T style={{ fontSize: 10.5, lineHeight: 16, color: palette.text3, textAlign: "center" }}>
              退出只清除这台设备，不影响桌面端与正在运行的任务。
            </T>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
