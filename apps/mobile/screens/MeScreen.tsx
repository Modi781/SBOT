import { Scroll, Text, View, openUrl, signal } from "nsh";
import { Badge, Button, Card, EmptyState, ErrorState, KeyValueRow, LoadingState, ScreenHeader, SectionTitle } from "../components/ui";
import { clearToken, describeToken, saveToken } from "../lib/auth";
import { RpcError, daemonUrl, fetchSessionToken, resolveDaemonBase, type RpcClient } from "../lib/rpc";
import { usePolling } from "../lib/poll";
import type { DeviceListResult, ServerInfo } from "../lib/types";
import { formatAgo, shortId, stateLabel } from "../lib/labels";
import { fontSize, monoFamily, palette, radius, space } from "../theme";

export function MeScreen(props: {
  rpc: RpcClient;
  token: string | null;
  onTokenRefreshed: (token: string) => void;
  onLogout: () => void;
  onAuthRequired: () => void;
}) {
  const info = signal<ServerInfo | null>(null);
  const devices = signal<DeviceListResult | null>(null);
  const loading = signal(true);
  const loaded = signal(false);
  const error = signal<string | null>(null);
  const actionBusy = signal(false);
  const actionMessage = signal<string | null>(null);
  const actionError = signal<string | null>(null);
  const logoutArmed = signal(false);
  let inFlight = false;

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!loaded()) loading.set(true);
    try {
      const [serverInfo, deviceList] = await Promise.all([
        props.rpc.call<ServerInfo>("server.info", {}),
        props.rpc.call<DeviceListResult>("device.list", {}),
      ]);
      info.set(serverInfo);
      devices.set(deviceList);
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

  async function openConsole() {
    actionError.set(null);
    try {
      const base = resolveDaemonBase();
      const url = base ? `${base}/` : new URL("/", import.meta.url).toString();
      await openUrl(url);
    } catch (caught) {
      actionError.set(
        `无法打开桌面控制台：${caught instanceof Error ? caught.message : String(caught)}`,
      );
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

  return (
    <View testID="me-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader
        title="我的"
        subtitle="设备、会话与服务信息"
        right={<Button label="刷新" compact onPress={() => void load()} testID="me-refresh" />}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.md }}>
          {loading() && !loaded() ? <LoadingState /> : null}
          {error() && !loaded() ? <ErrorState message={error()!} onRetry={() => void load()} /> : null}

          <Card testID="me-account">
            <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
              <View style={{ flex: 1, gap: 2 }}>
                <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                  当前设备
                </Text>
                <Text style={{ fontSize: fontSize.caption, color: palette.text2, fontFamily: monoFamily }}>
                  {describeToken(props.token)}
                </Text>
              </View>
              <Badge
                text={props.token ? "已配对" : "未配对"}
                color={props.token ? palette.green : palette.red}
                background={palette.surface3}
              />
            </View>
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
            {actionMessage() ? (
              <Text testID="me-action-message" style={{ fontSize: fontSize.caption + 1, color: palette.green }}>
                {actionMessage()}
              </Text>
            ) : null}
            {actionError() ? (
              <Text testID="me-action-error" style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
                {actionError()}
              </Text>
            ) : null}
          </Card>

          {info() ? (
            <Card testID="me-server">
              <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                服务信息
              </Text>
              <KeyValueRow label="版本" value={info()!.version} mono />
              <KeyValueRow label="协议" value={String(info()!.protocol_version)} />
              <KeyValueRow label="模型" value={info()!.model ?? "未配置"} mono />
              <KeyValueRow label="工作区" value={shortId(info()!.workspace_id)} mono />
              <KeyValueRow
                label="传输"
                value={info()!.tls ? "TLS" : "本地 HTTP"}
              />
              <KeyValueRow
                label="隧道"
                value={info()!.tunnel_mode ?? info()!.tunnel ?? "关闭"}
              />
              <Button
                testID="me-open-console"
                label="打开桌面控制台"
                onPress={() => void openConsole()}
                kind="secondary"
              />
            </Card>
          ) : null}

          <View testID="me-devices">
            <SectionTitle title="执行设备" count={devices()?.devices?.length ?? 0} />
            {devices()?.devices?.length ? (
              <View style={{ gap: space.sm }}>
                {devices()!.devices.map((device) => (
                  <Card testID={`me-device-${device.id}`}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                      <Text style={{ flex: 1, fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
                        {device.name}
                      </Text>
                      <Badge
                        text={stateLabel(device.status)}
                        color={device.status === "online" ? palette.green : palette.text2}
                        background={palette.surface3}
                      />
                    </View>
                    <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                      {device.platform} · 最近心跳 {formatAgo(device.last_seen_at)}
                    </Text>
                    <Text style={{ fontSize: fontSize.caption, color: palette.text3, fontFamily: monoFamily }}>
                      {device.id}
                    </Text>
                  </Card>
                ))}
              </View>
            ) : (
              <EmptyState title="还没有执行设备" detail="运行 sbotd 后，设备会在心跳时注册到这里。" />
            )}
          </View>

          <View testID="me-paired-clients">
            <SectionTitle title="配对会话" count={devices()?.paired_clients?.length ?? 0} />
            {devices()?.paired_clients?.length ? (
              <View style={{ gap: space.sm }}>
                {devices()!.paired_clients!.map((client) => (
                  <Card testID={`me-paired-${client.sid}`}>
                    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
                      <Text style={{ flex: 1, fontSize: fontSize.body, fontWeight: 600, color: palette.text }}>
                        {client.name}
                      </Text>
                      <Badge
                        text={client.revoked ? "已撤销" : "有效"}
                        color={client.revoked ? palette.red : palette.green}
                        background={palette.surface3}
                      />
                    </View>
                    <Text style={{ fontSize: fontSize.caption, color: palette.text2 }}>
                      {client.platform} · {client.role ?? "controller"} · 最高风险 {client.max_risk ?? "R2"}
                    </Text>
                    <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                      最近使用 {formatAgo(client.last_seen_at)} · 到期 {formatAgo(client.expires_at)}
                    </Text>
                  </Card>
                ))}
              </View>
            ) : (
              <EmptyState title="没有配对会话" detail="通过 /api/session 或配对码连接后会显示在这里。" />
            )}
          </View>

          <View
            style={{
              padding: space.md,
              borderRadius: radius.md,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface2,
            }}
          >
            <Text style={{ fontSize: fontSize.caption, color: palette.text3 }}>
              移动端只与本机 daemon 通信。清除令牌后，需要重新从本机会话或配对码获取访问权限。
            </Text>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
