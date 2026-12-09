// 04 · 桌面 · 远程配对 — one QR, one 6-digit code, one phone at a time.
// The QR is served by the daemon and opens `/m/?sid=...` on the phone.

import { Image, Scroll, View, signal } from "nsh";
import { Icon } from "../../components/icons";
import {
  Badge,
  Button,
  ErrorBanner,
  LoadingState,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import {
  formatPairingCode,
  isLoopbackEndpoint,
  pairingLink,
  pairingQrUrl,
} from "../../lib/pairing";
import type {
  PairingCreateResult,
  PairingStatusResult,
  ServerInfo,
} from "../../lib/types";
import { fontSize, monoFamily, palette } from "../../theme";

function Step(props: { index: string; title: string; detail: string }) {
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
      <View
        style={{
          width: 22,
          height: 22,
          borderRadius: 6,
          backgroundColor: palette.surface3,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Mono style={{ fontSize: 9, color: palette.accent }}>{props.index}</Mono>
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: fontSize.body + 0.5, fontWeight: 500 }}>{props.title}</T>
        <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>{props.detail}</T>
      </View>
    </View>
  );
}

function remaining(expiresAt: string | undefined): string {
  if (!expiresAt) return "05:00";
  const ms = new Date(expiresAt).getTime() - Date.now();
  if (!Number.isFinite(ms) || ms <= 0) return "00:00";
  const total = Math.floor(ms / 1000);
  return `${String(Math.floor(total / 60)).padStart(2, "0")}:${String(total % 60).padStart(2, "0")}`;
}

export function DesktopPairingScreen(props: {
  rpc: RpcClient;
  endpoint: string;
  onClose: () => void;
  onAuthRequired: () => void;
}) {
  const pairing = signal<PairingCreateResult | null>(null);
  const error = signal<string | null>(null);
  const claimed = signal(false);
  const busy = signal(false);
  const tick = signal(0);
  const tunnel = signal<string | null>(null);
  const started = signal(false);
  let creating = false;

  async function create() {
    if (creating) return;
    creating = true;
    busy.set(true);
    try {
      const result = await props.rpc.call<PairingCreateResult>("pairing.create", {
        connection_mode: "quick",
      });
      pairing.set(result);
      claimed.set(false);
      error.set(null);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      creating = false;
      busy.set(false);
    }
  }

  async function revoke() {
    const current = pairing();
    if (!current) return;
    try {
      await props.rpc.call("pairing.revoke", { sid: current.sid });
      pairing.set(null);
      claimed.set(false);
    } catch (caught) {
      error.set(caught instanceof Error ? caught.message : String(caught));
    }
  }

  async function status() {
    if (!pairing()) {
      await create();
      return;
    }
    const current = pairing();
    if (!current || claimed()) return;
    tick.set(tick() + 1);
    try {
      const result = await props.rpc.call<PairingStatusResult>("pairing.status", { sid: current.sid });
      if (result.claimed) claimed.set(true);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
      }
    }
    try {
      const info = await props.rpc.call<ServerInfo>("server.info", {});
      tunnel.set(info.tunnel ?? info.tunnel_mode ?? null);
    } catch {
      // Optional context only.
    }
  }

  usePolling(status, 2_000);

  // Reads inside JSX stay reactive: `pairing()` is re-read whenever it is
  // rendered, while locals computed once in the component body would go stale.
  const current = () => pairing();
  const qrUrl = () => {
    const value = pairing();
    return value ? pairingQrUrl(value.endpoint, value.sid) : "";
  };
  const link = () => {
    const value = pairing();
    return value ? pairingLink(value.endpoint, value.sid, value.protocol_version) : "";
  };
  const loopback = () => {
    const value = pairing();
    return value ? isLoopbackEndpoint(value.endpoint) : false;
  };
  const expiry = () => {
    tick();
    return remaining(pairing()?.expires_at);
  };
  // Creating a pairing session is the screen's one bootstrap side effect; do
  // it on first render as well as from the poll, so it does not depend on the
  // window regaining focus to start.
  if (!pairing() && !started()) {
    started.set(true);
    void create();
  }

  return (
    <Scroll style={{ flex: 1, backgroundColor: palette.bg }}>
      <View style={{ padding: 24, alignItems: "center", justifyContent: "center", flexGrow: 1 }}>
        <View
          style={{
            width: "100%",
            maxWidth: 980,
            minHeight: 620,
            flexDirection: "row",
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.lineStrong,
            borderRadius: 16,
            overflow: "hidden",
          }}
        >
          <View style={{ flex: 1, minWidth: 0, padding: 34, gap: 16 }}>
            <Mono style={{ fontSize: fontSize.label, color: palette.accent, letterSpacing: 1 }}>
              REMOTE ACCESS · PAIRING
            </Mono>
            <T style={{ fontSize: 30, fontWeight: 600, letterSpacing: -0.6 }}>
              从手机接管这个工作区。
            </T>
            <T style={{ fontSize: fontSize.subtitle, color: palette.text2, lineHeight: 19 }}>
              桌面窗口可以关闭，任务仍在跑。手机通过 Cloudflare Tunnel 的 HTTPS 地址访问 Core；
              扫码后输入右侧 6 位码即可建立 TLS 会话。
            </T>

            <View style={{ gap: 10 }}>
              <Step index="01" title="扫码打开远程端" detail="相机扫描右侧二维码，打开 /m/ 控制页" />
              <Step index="02" title="比对 6 位确认码" detail="确认码只显示在这台桌面，5 分钟内有效" />
              <Step index="03" title="建立 TLS 会话" detail="TLS 1.3 + 配对令牌；E2EE 在 M2" />
            </View>

            <View style={{ height: 1, backgroundColor: palette.line }} />

            <View style={{ gap: 6 }}>
              <T style={{ fontSize: fontSize.body, fontWeight: 600, color: palette.text2 }}>
                连接方式
              </T>
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                当前由 daemon 的隧道配置决定；Quick Tunnel 适合演示，Named Tunnel 适合日常使用。
              </T>
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: "#4A3A1A",
                  borderRadius: 8,
                  paddingHorizontal: 10,
                  paddingVertical: 8,
                }}
              >
                <StatusDot color={tunnel() && tunnel() !== "off" ? palette.green : palette.text3} />
                <View style={{ flex: 1 }}>
                  <T style={{ fontSize: fontSize.body, fontWeight: 500 }}>
                    {tunnel() === "named" ? "Cloudflare Named Tunnel" : tunnel() === "quick" ? "Cloudflare Quick Tunnel" : "仅本机回环"}
                  </T>
                  <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                    {tunnel() && tunnel() !== "off" ? "healthy · TLS 1.3" : "运行 sbotd --tunnel 后重新生成二维码"}
                  </Mono>
                </View>
                {tunnel() === "named" ? <Badge label="推荐 · 稳定" color={palette.accent} background={palette.accentSoft} /> : null}
              </View>
            </View>

            <View style={{ flex: 1 }} />
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <Icon name="shield-check" size={11} color={palette.green} />
              <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                单工作区 · 单控制端 · 可随时吊销 · 命令进入审计日志
              </T>
            </View>
          </View>

          <View
            style={{
              width: 396,
              flexShrink: 0,
              backgroundColor: palette.surface2,
              borderLeftWidth: 1,
              borderLeftColor: palette.line,
              padding: 26,
              gap: 12,
              alignItems: "center",
            }}
          >
            <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
              <Badge
                label={claimed() ? "手机已连接" : "等待手机确认"}
                color={claimed() ? palette.green : palette.accent}
                background={claimed() ? palette.greenSoft : palette.accentSoft}
              />
              <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                {claimed() ? "TLS 会话已建立" : `${expiry()} 后失效`}
              </Mono>
            </View>

            {error() ? <ErrorBanner message={error()!} /> : null}
            {busy() && !current() ? <LoadingState compact label="正在创建配对会话…" /> : null}

            {current() ? (
              <>
                <View
                  style={{
                    width: 188,
                    height: 188,
                    backgroundColor: "#FFFFFF",
                    borderRadius: 12,
                    padding: 10,
                    alignItems: "center",
                    justifyContent: "center",
                  }}
                >
                  {claimed() ? (
                    <View style={{ alignItems: "center", gap: 8 }}>
                      <Icon name="check-check" size={42} color={palette.green} />
                      <T style={{ fontSize: fontSize.caption, color: palette.accentInk }}>已配对</T>
                    </View>
                  ) : (
                    <Image src={qrUrl()} style={{ width: 168, height: 168 }} />
                  )}
                </View>

                <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>配对码</T>
                <T
                  style={{
                    fontFamily: monoFamily,
                    fontSize: 34,
                    fontWeight: 600,
                    color: palette.text,
                    letterSpacing: 2,
                  }}
                >
                  {formatPairingCode(current()!.code)}
                </T>
                <T style={{ fontSize: fontSize.caption, color: palette.text3, textAlign: "center" }}>
                  在手机上输入这 6 位码；它不会出现在二维码里。
                </T>

                <View
                  style={{
                    width: "100%",
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 7,
                    backgroundColor: palette.bg,
                    borderRadius: 7,
                    paddingHorizontal: 10,
                    paddingVertical: 8,
                  }}
                >
                  <Icon name="link-2" size={11} color={palette.text3} />
                  <Mono style={{ flex: 1, fontSize: fontSize.micro, color: palette.text2 }} numberOfLines={1}>
                    {link().replace(/^https?:\/\//, "")}
                  </Mono>
                </View>

                {loopback() ? (
                  <T style={{ fontSize: fontSize.micro, color: palette.accent, textAlign: "center" }}>
                    该地址仅本机可访问。启动 `sbotd --tunnel` 后重新生成二维码，手机才能打开。
                  </T>
                ) : null}

                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <StatusDot color={claimed() ? palette.green : palette.accent} />
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                    {claimed()
                      ? "手机已获得任务级控制权限，可随时吊销。"
                      : "隧道已就绪 · 等待手机扫码…"}
                  </T>
                </View>

                <Button
                  label={busy() ? "正在重新生成…" : "重新生成"}
                  kind="secondary"
                  size="md"
                  icon="refresh-cw"
                  onPress={() => {
                    void revoke();
                    void create();
                  }}
                  style={{ width: "100%" }}
                />
                <Button
                  label="取消配对"
                  kind="quiet"
                  size="md"
                  onPress={() => {
                    void revoke();
                    props.onClose();
                  }}
                  style={{ width: "100%" }}
                />
              </>
            ) : null}

            <T style={{ fontSize: 8.5, color: palette.text3, textAlign: "center" }}>
              单工作区 · 单控制端 · 可随时吊销
            </T>
          </View>
        </View>
      </View>
    </Scroll>
  );
}
