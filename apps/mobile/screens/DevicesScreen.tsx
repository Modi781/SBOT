// 18 · 手机 · 设备 — the execution device, paired controller sessions and
// the transport/queue notes that explain the M1 single-machine model.

import { Scroll, View, signal } from "nsh";
import {
  EmptyState,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../components/design";
import { Icon } from "../components/icons";
import { MobileHeader, MobileTitle } from "../components/shell";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import { formatAgo, stateLabel } from "../lib/labels";
import type { Device, DeviceListResult, PairedClient, TaskListResult } from "../lib/types";
import { palette } from "../theme";

function deviceCapabilities(device: Device): string[] {
  return (device.capabilities ?? []).filter(
    (item) => typeof item === "string" && item.trim() !== "",
  );
}

function deviceMeta(device: Device): string {
  const parts = [device.platform, stateLabel(device.status)];
  if (device.last_seen_at) parts.push(formatAgo(device.last_seen_at));
  return parts.join(" · ");
}

function DeviceHero(props: {
  device: Device;
  running: number;
  showQueue: boolean;
  onOpenQueue: () => void;
}) {
  return (
    <View
      style={{
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 12,
        paddingVertical: 12,
        paddingHorizontal: 13,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
        <View
          style={{
            width: 34,
            height: 34,
            borderRadius: 8,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="laptop" size={16} color={palette.text} />
        </View>
        <View style={{ flex: 1, gap: 2 }}>
          <T style={{ fontSize: 13, fontWeight: 600, numberOfLines: 1 }}>
            {props.device.name}
          </T>
          <Mono style={{ fontSize: 7.5, color: palette.text3 }}>
            {deviceMeta(props.device)}
          </Mono>
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 4,
            paddingHorizontal: 7,
            paddingVertical: 3,
            borderRadius: 4,
            backgroundColor:
              props.device.status === "online" ? palette.greenSoft : palette.surface3,
          }}
        >
          <StatusDot
            color={props.device.status === "online" ? palette.green : palette.text3}
            size={4}
          />
          <T
            style={{
              fontSize: 7.5,
              fontWeight: 600,
              color: props.device.status === "online" ? palette.green : palette.text3,
            }}
          >
            {`本机 · ${stateLabel(props.device.status)}`}
          </T>
        </View>
      </View>

      {deviceCapabilities(props.device).length > 0 ? (
        <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 4 }}>
          {deviceCapabilities(props.device).map((capability) => (
            <View
              style={{
                paddingHorizontal: 6,
                paddingVertical: 2,
                borderRadius: 4,
                backgroundColor: palette.surface3,
              }}
            >
              <T style={{ fontSize: 7.5, color: palette.text3 }}>{capability}</T>
            </View>
          ))}
        </View>
      ) : null}

      <T style={{ fontSize: 8.5, color: palette.text2 }}>
        {`${props.running} 个任务运行中`}
      </T>

      <Pressable
        testID="devices-queue"
        label="查看执行队列"
        onPress={props.onOpenQueue}
        style={{
          minHeight: 0,
          minWidth: 0,
          height: 29,
          borderWidth: 1,
          borderColor: palette.lineStrong,
          borderRadius: 6,
          alignItems: "center",
          justifyContent: "center",
        }}
        hoverStyle={{ backgroundColor: palette.surface2 }}
      >
        <T style={{ fontSize: 9, color: palette.text2 }}>查看执行队列</T>
      </Pressable>

      {props.showQueue ? (
        <T style={{ fontSize: 8, color: palette.text3 }}>
          {`本机执行队列：${props.running} 个任务运行中。`}
        </T>
      ) : null}
    </View>
  );
}

function ClientRow(props: { client: PairedClient }) {
  return (
    <View
      testID={`devices-client-${props.client.sid}`}
      style={{
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        backgroundColor: palette.surface,
        borderWidth: 1,
        borderColor: palette.line,
        borderRadius: 9,
        paddingVertical: 9,
        paddingHorizontal: 10,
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
        <Icon name="smartphone" size={13} color={palette.green} />
      </View>
      <View style={{ flex: 1, gap: 2 }}>
        <T style={{ fontSize: 10.5, fontWeight: 500, numberOfLines: 1 }}>
          {props.client.name || "浏览器会话"}
        </T>
        <T style={{ fontSize: 8, numberOfLines: 1, color: palette.text3 }}>
          {`浏览器会话 · ${formatAgo(props.client.last_seen_at)}`}
        </T>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
        <Mono style={{ fontSize: 7.5, color: palette.green }}>
          {`可审批 ${props.client.max_risk ?? "R2"}`}
        </Mono>
        <Icon name="chevron-right" size={11} color={palette.text3} />
      </View>
    </View>
  );
}

export function DevicesScreen(props: {
  rpc: RpcClient;
  onAuthRequired: () => void;
}) {
  const devices = signal<Device[]>([]);
  const clients = signal<PairedClient[]>([]);
  const running = signal(0);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const queueOpen = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [deviceResult, taskResult] = await Promise.all([
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc
          .call<TaskListResult>("task.list", { limit: 80 })
          .catch(() => null),
      ]);
      devices.set(deviceResult.devices ?? []);
      clients.set(
        (deviceResult.paired_clients ?? []).filter((client) => client.revoked !== true),
      );
      running.set(
        (taskResult?.tasks ?? []).filter((task) => task.state === "running").length,
      );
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

  return (    <View testID="devices-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeader device="MacBook Pro" />
      <MobileTitle
        title="设备"
        meta={`${devices().length} 台执行设备 · 控制端：本浏览器`}
        metaTone="green"
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingHorizontal: 20, paddingTop: 14, paddingBottom: 12, gap: 10 }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() ? <ErrorBanner message={error()!} onRetry={() => void load()} /> : null}

          {devices().length > 0 ? (
            <DeviceHero
              device={devices()[0]}
              running={running()}
              showQueue={queueOpen()}
              onOpenQueue={() => queueOpen.set(!queueOpen())}
            />
          ) : null}

          {clients().length > 0 ? (
            <View style={{ gap: 8 }}>
              {clients().map((client) => (
                <ClientRow client={client} />
              ))}
            </View>
          ) : null}

          {loaded() && devices().length === 0 ? (
            <EmptyState
              icon="monitor-smartphone"
              title="还没有执行设备"
              detail="启动 sbotd 后，设备会在心跳时注册到这里。"
            />
          ) : null}

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 7,
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              paddingVertical: 9,
              paddingHorizontal: 11,
            }}
          >
            <Icon name="shield-check" size={12} color={palette.green} />
            <T style={{ flex: 1, fontSize: 8, color: palette.text3 }}>
              出站 WebSocket + TLS · 无公网入站端口 · Cloudflare Tunnel
            </T>
          </View>

          {devices().length > 0 ? (
            <View
              style={{
                backgroundColor: palette.accentSoft,
                borderWidth: 1,
                borderColor: "#4A3A1A",
                borderRadius: 9,
                paddingVertical: 9,
                paddingHorizontal: 11,
                gap: 4,
              }}
            >
              <T
                style={{
                  fontSize: 9,
                  fontWeight: 600,
                  color:
                    devices()[0]?.status === "online" ? palette.accent : palette.text2,
                }}
              >
                {devices()[0]?.status === "online" ? "执行设备在线" : "执行设备离线"}
              </T>
              <T style={{ fontSize: 8, color: palette.text2 }}>
                M1 单机模式不支持多设备排队。
              </T>
            </View>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}
