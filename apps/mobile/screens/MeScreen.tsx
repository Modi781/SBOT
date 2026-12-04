// 19 · 手机 · 我 — profile, server facts, settings rows and the global
// stop control. Values come from `server.info`, `device.list`, `task.list`
// and `inbox.summary`; absent optional data falls back to product defaults.

import { Scroll, View, signal } from "nsh";
import {
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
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
import { palette } from "../theme";

function SettingRow(props: {
  icon: IconName;
  name: string;
  value: string;
  testID?: string;
  onPress?: () => void;
}) {
  const row = (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingVertical: 9,
        paddingHorizontal: 11,
      }}
    >
      <Icon name={props.icon} size={12} color={palette.text3} />
      <T style={{ flex: 1, fontSize: 10, numberOfLines: 1, color: palette.text2 }}>
        {props.name}
      </T>
      <Mono style={{ fontSize: 7.5, color: palette.text3 }}>{props.value}</Mono>
      <Icon name="chevron-right" size={11} color={palette.text3} />
    </View>
  );
  if (!props.onPress) return row;
  return (
    <Pressable
      testID={props.testID}
      label={props.name}
      onPress={props.onPress}
      style={{ minHeight: 0, minWidth: 0 }}
      hoverStyle={{ opacity: 0.9 }}
    >
      {row}
    </Pressable>
  );
}

function ProfileStat(props: { value: number; label: string }) {
  return (
    <View style={{ flex: 1, gap: 1 }}>
      <T style={{ fontSize: 14, fontWeight: 600 }}>{String(props.value)}</T>
      <T style={{ fontSize: 7.5, color: palette.text3 }}>{props.label}</T>
    </View>
  );
}

export function MeScreen(props: {
  rpc: RpcClient;
  token: string | null;
  onLogout: () => void;
  onOpenPairing: () => void;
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

  const settings = () => {
    const budget = summary();
    const server = info();
    const budgetValue = budget
      ? `${budget.interruptions_today}/${budget.interruption_budget}${budget.do_not_disturb ? " · 免打扰 22:00" : ""}`
      : "默认 5 次/日";
    const clients = (devices()?.paired_clients ?? []).filter(
      (client) => client.revoked !== true,
    );
    const pairingValue =
      clients.length === 1 ? clients[0].name : clients.length > 0 ? `${clients.length} 台已配对` : "去配对";
    return { budgetValue, pairingValue, version: server ? `v${server.version}` : "—" };
  };

  return (
    <View testID="me-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader device="MacBook Pro" />
      <MobileTitle title="我" meta="个人工作区 · Pro · 默认 L2 审批执行" metaTone="green" />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 14, paddingBottom: 12, gap: 10 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 12,
              paddingVertical: 12,
              paddingHorizontal: 12,
              gap: 10,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <View
                style={{
                  width: 36,
                  height: 36,
                  borderRadius: 18,
                  backgroundColor: palette.surface3,
                  borderWidth: 1,
                  borderColor: palette.lineStrong,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <T style={{ fontSize: 14, fontWeight: 600 }}>M</T>
              </View>
              <View style={{ flex: 1, gap: 2 }}>
                <T style={{ fontSize: 14, fontWeight: 600 }}>Modi</T>
                <T style={{ fontSize: 8.5, color: palette.text3 }}>
                  Pro · 续费 12 月 18 日
                </T>
              </View>
              <View
                style={{
                  paddingHorizontal: 7,
                  paddingVertical: 3,
                  borderRadius: 5,
                  backgroundColor: palette.surface3,
                }}
              >
                <T style={{ fontSize: 8, color: palette.text2 }}>管理</T>
              </View>
            </View>
            <View style={{ flexDirection: "row", gap: 8 }}>
              <ProfileStat value={devices()?.devices?.length ?? 0} label="设备" />
              <ProfileStat value={1} label="控制端" />
              <ProfileStat value={monthTasks()} label="本月任务" />
            </View>
          </View>

          <View style={{ gap: 7 }}>
            <SettingRow icon="timer" name="注意力预算" value={settings().budgetValue} />
            <SettingRow icon="hand" name="默认自治等级" value="L2 审批执行" />
            <SettingRow
              icon="bell"
              name="通知与语音"
              value="推送 (M2) + 摘要播报"
            />
            <SettingRow icon="lock" name="隐私与记忆" value="本地优先 · 可删除" />
            <SettingRow
              icon="smartphone"
              name="已配对设备"
              value={settings().pairingValue}
              testID="me-paired-devices"
              onPress={props.onOpenPairing}
            />
            <SettingRow icon="palette" name="外观与语言" value="深色 · 中文" />
            <SettingRow
              icon="circle-help"
              name="帮助与关于"
              value={settings().version}
            />
          </View>

          <Pressable
            testID="me-stop-all"
            label="一键停止全部任务"
            onPress={() => void stopAll()}
            disabled={busy()}
            style={{
              minHeight: 0,
              minWidth: 0,
              height: 33,
              flexDirection: "row",
              alignItems: "center",
              justifyContent: "center",
              gap: 6,
              borderWidth: 1,
              borderColor: "#472523",
              borderRadius: 8,
            }}
            hoverStyle={{ backgroundColor: palette.redSoft }}
          >
            <Icon name="square" size={10} color={palette.red} />
            <T style={{ fontSize: 9.5, color: palette.red }}>一键停止全部任务</T>
          </Pressable>

          {notice() ? (
            <T style={{ fontSize: 8, color: palette.green }}>{notice()!}</T>
          ) : null}
          {noticeError() ? (
            <T style={{ fontSize: 8, color: palette.red }}>{noticeError()!}</T>
          ) : null}

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 2,
              paddingTop: 2,
            }}
          >
            <StatusDot
              color={props.token ? palette.green : palette.text3}
              size={5}
            />
            <Mono style={{ flex: 1, fontSize: 7.5, color: palette.text3 }}>
              {props.token ? "已配对 · 令牌有效" : "未配对 · 本机模式"}
            </Mono>
            <Pressable
              testID="me-logout"
              label="退出登录"
              onPress={props.onLogout}
              style={{
                minHeight: 0,
                minWidth: 0,
                paddingHorizontal: 4,
                paddingVertical: 2,
              }}
            >
              <T style={{ fontSize: 8.5, color: palette.red }}>退出登录</T>
            </Pressable>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
