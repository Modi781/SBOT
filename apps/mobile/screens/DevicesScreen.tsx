// 15 · 手机 · 设备 — what this phone is allowed to do, and which desktop
// execution hosts it is paired with. The phone never edits policy here; the
// page only reports the current capability envelope.

import { Scroll, View, signal } from "nsh";
import {
  Badge,
  Button,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  T,
} from "../components/design";
import { Icon } from "../components/icons";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, stateLabel } from "../lib/labels";
import type { Device, DeviceListResult, TaskListResult } from "../lib/types";
import { monoFamily, palette } from "../theme";

function deviceIcon(platform: string) {
  const value = platform.toLowerCase();
  if (value.includes("windows") || value.includes("linux") || value.includes("mac")) return "monitor";
  return "laptop";
}

export function DevicesScreen(props: {
  rpc: RpcClient;
  onOpenPairing?: () => void;
  onAuthRequired: () => void;
}) {
  const devices = signal<Device[]>([]);
  const running = signal(0);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [deviceResult, taskResult] = await Promise.all([
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc.call<TaskListResult>("task.list", { limit: 80 }).catch(() => null),
      ]);
      devices.set(deviceResult.devices ?? []);
      running.set((taskResult?.tasks ?? []).filter((task) => task.state === "running").length);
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

  const onlineCount = () => devices().filter((device) => device.status === "online").length;
  const offlineCount = () => devices().filter((device) => device.status !== "online").length;

  return (
    <View testID="devices-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader />
      <MobileTitle
        title="设备"
        meta={`${onlineCount()} 台在线 · ${offlineCount()} 台离线 · ${running()} 个任务运行中`}
        metaTone="green"
      />
      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingBottom: 18, gap: 16 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          <View
            style={{
              borderRadius: 12,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              padding: 13,
              gap: 10,
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 11 }}>
              <View
                style={{
                  width: 34,
                  height: 34,
                  borderRadius: 9,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                  alignItems: "center",
                  justifyContent: "center",
                  flexShrink: 0,
                }}
              >
                <Icon name="smartphone" size={17} color={palette.text2} />
              </View>
              <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                <T style={{ fontSize: 15, fontWeight: 600 }}>这台手机</T>
                <T style={{ fontSize: 11, color: palette.text3 }}>
                  浏览器 · 已配对 · 仅远程控制
                </T>
              </View>
              <Badge
                label="在线"
                color={palette.green}
                background={palette.greenSoft}
                borderColor={palette.greenLine}
                dot
              />
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <T style={{ fontSize: 11.5, color: palette.text3 }}>令牌剩余</T>
              <View style={{ flex: 1 }} />
              <Mono style={{ fontSize: 11.5, color: palette.wait }}>有效</Mono>
            </View>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <T style={{ fontSize: 11.5, color: palette.text3 }}>风险上限</T>
              <View style={{ flex: 1 }} />
              <Mono style={{ fontSize: 11.5, color: palette.text2 }}>R2 · 远程审批</Mono>
            </View>
            <View
              style={{
                borderTopWidth: 1,
                borderTopColor: palette.line,
                paddingTop: 9,
              }}
            >
              <Mono style={{ fontSize: 10, lineHeight: 16, color: palette.text3 }}>
                inbox · approval:read · task:read · receipt · pairing:no
              </Mono>
            </View>
          </View>

          <View style={{ gap: 8 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>配对的桌面</T>
              <Mono style={{ fontSize: 10.5, color: palette.text3 }}>{String(devices().length)}</Mono>
            </View>
            {devices().length ? (
              devices().map((device) => (
                <Pressable
                  key={device.id}
                  label={`查看设备 ${device.name}`}
                  onPress={() => undefined}
                  style={{
                    minWidth: 0,
                    borderRadius: 12,
                    borderWidth: 1,
                    borderColor: palette.line,
                    backgroundColor: palette.surface,
                    paddingHorizontal: 13,
                    paddingVertical: 11,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 11,
                  }}
                  hoverStyle={{ backgroundColor: palette.surface2 }}
                >
                  <View
                    style={{
                      width: 34,
                      height: 34,
                      borderRadius: 9,
                      backgroundColor: palette.surface2,
                      borderWidth: 1,
                      borderColor: palette.line,
                      alignItems: "center",
                      justifyContent: "center",
                      flexShrink: 0,
                    }}
                  >
                    <Icon
                      name={deviceIcon(device.platform)}
                      size={17}
                      color={device.status === "online" ? palette.text2 : palette.text3}
                    />
                  </View>
                  <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
                    <T style={{ fontSize: 14, fontWeight: 500 }} numberOfLines={1}>
                      {device.name}
                    </T>
                    <T style={{ fontSize: 11, color: palette.text3 }} numberOfLines={1}>
                      {`${device.platform} · ${device.status === "online" ? "Core + 执行器" : "远程执行器"} · ${device.last_seen_at ? `心跳 ${formatAgo(device.last_seen_at)}` : "从未连接"}`}
                    </T>
                  </View>
                  <Badge
                    label={device.status === "online" ? "在线" : stateLabel(device.status)}
                    color={device.status === "online" ? palette.green : palette.red}
                    background={device.status === "online" ? palette.greenSoft : palette.redSoft}
                    borderColor={device.status === "online" ? palette.greenLine : palette.redLine}
                    dot
                  />
                  <Icon name="chevron-right" size={15} color={palette.text3} />
                </Pressable>
              ))
            ) : (
              <View
                style={{
                  borderRadius: 12,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface,
                  paddingHorizontal: 13,
                  paddingVertical: 14,
                  gap: 4,
                }}
              >
                <T style={{ fontSize: 12.5, color: palette.text2 }}>还没有配对的桌面</T>
                <T style={{ fontSize: 11, color: palette.text3 }}>
                  在桌面端打开「远程配对」，扫码后会把执行设备列在这里。
                </T>
              </View>
            )}
          </View>

          <View
            style={{
              flexDirection: "row",
              alignItems: "flex-start",
              gap: 8,
              borderRadius: 12,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              paddingHorizontal: 13,
              paddingVertical: 11,
            }}
          >
            <Icon name="shield" size={14} color={palette.text3} />
            <T style={{ flex: 1, fontSize: 11, lineHeight: 17, color: palette.text3 }}>
              手机不能修改策略、设备或配对，也不能批准 R3。需要更多能力请回到桌面端。
            </T>
          </View>

          <Button
            label="添加或重新配对"
            kind="secondary"
            size="lg"
            icon="qr-code"
            onPress={() => props.onOpenPairing?.()}
            style={{ alignSelf: "stretch", justifyContent: "center" }}
          />
        </View>
      </Scroll>
    </View>
  );
}
