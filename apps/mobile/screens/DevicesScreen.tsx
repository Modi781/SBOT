import { Scroll, Text, View, signal } from "nsh";
import {
  Badge,
  BrandHeader,
  Button,
  Card,
  Dot,
  EmptyState,
  ErrorState,
  Icon,
  IconTile,
  LoadingState,
  PageHeader,
  Pressable,
  bodySize,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  radius,
  smallSize,
  space,
} from "../components/ui";
import { RpcError, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { Device, DeviceListResult, ServerInfo, Task, TaskListResult } from "../lib/types";
import { formatAgo, isActiveState, stateLabel } from "../lib/labels";

function capabilityLabel(value: string): string {
  const key = value.toLowerCase();
  if (key.includes("pty") || key.includes("shell")) return "PTY";
  if (key.includes("file") || key.includes("fs")) return "文件";
  if (key.includes("git")) return "Git";
  if (key.includes("browser")) return "浏览器";
  if (key.includes("screen") || key.includes("shot")) return "截图";
  if (key.includes("net") || key.includes("http")) return "网络";
  return value;
}

function DeviceCard(props: {
  device: Device;
  tasks: Task[];
  version?: string;
  onOpenTasks: () => void;
  testID?: string;
}) {
  const wide = isWide();
  const active = () => props.tasks.filter((task) => isActiveState(task.state)).length;
  const online = () => props.device.status === "online";
  return (
    <Card testID={props.testID ?? `device-card-${props.device.id}`}>
      <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 11 }}>
        <IconTile
          icon="monitor"
          color={palette.accent}
          background={color.accentSurface}
          size={wide ? 34 : 46}
        />
        <View style={{ flex: 1, minWidth: 0, gap: 3 }}>
          <Text style={{ fontSize: wide ? 15 : 18, fontWeight: 600, color: palette.text }}>
            {props.device.name}
          </Text>
          <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
            {props.device.platform}
            {props.version ? ` · sbotd v${props.version}` : ""} · 心跳 {formatAgo(props.device.last_seen_at)}
          </Text>
        </View>
        <View
          style={{
            flexDirection: "row",
            alignItems: "center",
            gap: 6,
            paddingHorizontal: 9,
            paddingVertical: 4,
            borderRadius: radius.sm,
            backgroundColor: online() ? color.greenSurface : palette.surface3,
          }}
        >
          <Dot size={6} color={online() ? palette.green : palette.text3} />
          <Text
            style={{
              fontSize: captionSize(wide),
              fontWeight: 600,
              color: online() ? palette.green : palette.text2,
            }}
          >
            {online() ? "本机 · 在线" : stateLabel(props.device.status)}
          </Text>
        </View>
      </View>

      {props.device.capabilities?.length ? (
        <View style={{ flexDirection: "row", gap: 6, flexWrap: "wrap" }}>
          {props.device.capabilities.slice(0, 8).map((capability) => (
            <Badge text={capabilityLabel(capability)} />
          ))}
        </View>
      ) : null}

      <Text style={{ fontSize: smallSize(wide), color: palette.text2 }}>
        {active} 个任务运行中
        {props.tasks.length ? ` · 共 ${props.tasks.length} 个任务` : ""}
      </Text>

      <Button label="查看执行队列" kind="quiet" onPress={props.onOpenTasks} />
    </Card>
  );
}

export function DevicesScreen(props: {
  rpc: RpcClient;
  onOpenTasks: () => void;
  onAuthRequired: () => void;
}) {
  const devices = signal<Device[]>([]);
  const clients = signal<DeviceListResult["paired_clients"]>([]);
  const info = signal<ServerInfo | null>(null);
  const tasks = signal<Task[]>([]);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const wide = isWide();
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [deviceResult, serverInfo, taskResult] = await Promise.all([
        props.rpc.call<DeviceListResult>("device.list", {}),
        props.rpc.call<ServerInfo>("server.info", {}),
        props.rpc.call<TaskListResult>("task.list", { limit: 100 }),
      ]);
      devices.set(deviceResult.devices ?? []);
      clients.set(deviceResult.paired_clients ?? []);
      info.set(serverInfo);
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

  const online = () => devices().filter((device) => device.status === "online").length;
  const transport = () => {
    if (info()?.tunnel_mode || info()?.tunnel) {
      return `出站 WebSocket${info()?.tls ? " + TLS" : ""} · 无公网入站端口 · ${info()?.tunnel_mode ?? info()?.tunnel}`;
    }
    return `本地回环${info()?.tls ? " + TLS" : ""} · 无公网入站端口`;
  };

  return (
    <View testID="devices-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <BrandHeader device="本机" />
      <PageHeader
        title="设备"
        subtitle={`${online()} 台执行设备 · 控制端：本浏览器`}
        live={!wide}
        actions={
          <Pressable
            label="刷新设备"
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
            <Icon name="refresh" size={wide ? 15 : 18} color={palette.text2} />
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
            paddingBottom: wide ? 30 : 104,
            gap: wide ? space.sm : space.md,
          }}
        >
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}
          {error() && loaded() ? (
            <Text style={{ fontSize: smallSize(wide), color: palette.red }}>{error()}</Text>
          ) : null}

          {loaded() && devices().length === 0 ? (
            <EmptyState
              title="还没有执行设备"
              detail="运行 sbotd 后，心跳会把设备注册到这里；桌面窗口本身就是一个控制端。"
            />
          ) : null}

          {devices().map((device) => (
            <DeviceCard
              device={device}
              tasks={tasks().filter((task) => task.state === "running")}
              version={info()?.version}
              onOpenTasks={props.onOpenTasks}
            />
          ))}

          {clients()?.length ? (
            <Card>
              <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                配对控制端
              </Text>
              {clients()!.map((client) => (
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 10,
                    paddingVertical: 8,
                    borderTopWidth: 1,
                    borderTopColor: palette.lineSoft,
                  }}
                >
                  <IconTile icon="me" color={palette.text2} size={wide ? 26 : 32} />
                  <View style={{ flex: 1, gap: 1 }}>
                    <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                      {client.name}
                    </Text>
                    <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>
                      {client.platform} · {client.revoked ? "已撤销" : "可审批 R2"}
                      {client.last_seen_at ? ` · ${formatAgo(client.last_seen_at)}` : ""}
                    </Text>
                  </View>
                  <Badge
                    text={client.revoked ? "已撤销" : "当前控制端"}
                    color={client.revoked ? palette.red : palette.green}
                    background={client.revoked ? color.redSurface : color.greenSurface}
                  />
                </View>
              ))}
            </Card>
          ) : null}

          <Card tone="quiet">
            <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
              <Icon name="shield" size={wide ? 14 : 18} color={palette.green} />
              <Text style={{ flex: 1, fontSize: smallSize(wide), color: palette.text2 }}>
                {transport()}
              </Text>
            </View>
          </Card>

          <Card tone="accent">
            <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.accent }}>
              执行设备在线
            </Text>
            <Text style={{ fontSize: captionSize(wide), color: palette.text2 }}>
              M1 单机模式不支持多设备排队；高风险动作仍会在执行前请求审批。
            </Text>
          </Card>
        </View>
      </Scroll>
    </View>
  );
}
