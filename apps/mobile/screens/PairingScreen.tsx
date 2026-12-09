// 17 · 手机 · 远程配对 — scan once, type once. The desktop shows a six-digit
// code; the phone confirms it and exchanges the short session for a scoped
// token. Pasting a capability token stays available as a fallback.

import { Input } from "nsh/base";
import { Scroll, View, platform, signal } from "nsh";
import { Icon } from "../components/icons";
import { Button, ErrorBanner, Mono, Pressable, StatusDot, T } from "../components/design";
import {
  clearPairingQuery,
  currentAddressHost,
  currentPairing,
  isLoopbackEndpoint,
} from "../lib/pairing";
import { RpcClient, RpcError, resolveDaemonBase } from "../lib/rpc";
import type { PairingClaimResult } from "../lib/types";
import { displayFamily, monoFamily, palette } from "../theme";

function BrandMark() {
  const tiles = [palette.text3, palette.accent, palette.text2, palette.text3];
  return (
    <View
      style={{
        width: 22,
        height: 22,
        borderRadius: 6,
        backgroundColor: palette.surface2,
        borderWidth: 1,
        borderColor: palette.lineStrong,
        padding: 4,
        flexDirection: "row",
        flexWrap: "wrap",
        gap: 1.5,
        flexShrink: 0,
      }}
    >
      {tiles.map((color, index) => (
        <View key={index} style={{ width: 5.5, height: 5.5, borderRadius: 1, backgroundColor: color }} />
      ))}
    </View>
  );
}

function AppBar() {
  return (
    <View
      style={{
        minHeight: 52,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingLeft: 6,
        paddingRight: 10,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
        backgroundColor: palette.bg,
      }}
    >
      <View
        style={{
          width: 44,
          height: 44,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="menu" size={20} color={palette.text2} />
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <BrandMark />
        <T style={{ fontFamily: displayFamily, fontSize: 12, fontWeight: 700, letterSpacing: 1.4 }}>
          SBOT
        </T>
      </View>
      <T
        style={{
          fontSize: 12.5,
          color: palette.text2,
          paddingLeft: 9,
          borderLeftWidth: 1,
          borderLeftColor: palette.line,
        }}
      >
        远程配对
      </T>
      <View style={{ flex: 1 }} />
      <T style={{ fontSize: 10.5, color: palette.text3 }}>林舟</T>
      <View style={{ width: 44, height: 44, alignItems: "center", justifyContent: "center" }}>
        <Icon name="search" size={18} color={palette.text3} />
      </View>
    </View>
  );
}

export function PairingScreen(props: {
  rpc: RpcClient;
  notice?: string | null;
  onPaired: (token: string) => void;
}) {
  const query = currentPairing();
  const code = signal("");
  const token = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const endpoint = resolveDaemonBase() || currentAddressHost() || "当前页面地址";
  const shortSid = query?.sid ? query.sid.slice(0, 4) + "…" + query.sid.slice(-4) : "未生成";

  async function claim() {
    if (!query) return;
    if (code().length !== 6) {
      error.set("请输入桌面端显示的 6 位确认码。");
      return;
    }
    if (busy()) return;
    busy.set(true);
    error.set(null);
    try {
      const result = await props.rpc.call<PairingClaimResult>("pairing.claim", {
        sid: query.sid,
        code: code(),
        device_name: `浏览器 · ${platform.idiom}`,
        platform: "web",
      });
      if (!result.token) throw new Error("daemon 未返回配对令牌。");
      clearPairingQuery();
      props.onPaired(result.token);
    } catch (caught) {
      if (caught instanceof RpcError) {
        error.set(caught.message);
      } else {
        error.set(caught instanceof Error ? caught.message : String(caught));
      }
    } finally {
      busy.set(false);
    }
  }

  function useToken() {
    const value = token().trim();
    if (!value) {
      error.set("请粘贴桌面端提供的令牌。");
      return;
    }
    props.onPaired(value);
  }

  return (
    <View style={{ flex: 1, backgroundColor: palette.bg, minHeight: 0 }}>
      <AppBar />
      <View
        style={{
          minHeight: 52,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 12,
          borderBottomWidth: 1,
          borderBottomColor: palette.line,
        }}
      >
        <Pressable
          role="button"
          label="返回"
          onPress={() => {
            clearPairingQuery();
            code.set("");
            error.set(null);
          }}
          style={{ width: 44, height: 44, minWidth: 44, minHeight: 44, borderRadius: 10, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="chevron-left" size={20} color={palette.text2} />
        </Pressable>
        <T style={{ flex: 1, fontSize: 14, fontWeight: 600 }}>远程配对</T>
        <View style={{ width: 44, height: 44, alignItems: "center", justifyContent: "center" }}>
          <Icon name="more-horizontal" size={18} color={palette.text3} />
        </View>
      </View>

      <Scroll style={{ flex: 1, minHeight: 0 }}>
        <View style={{ paddingHorizontal: 18, paddingTop: 18, paddingBottom: 20, gap: 14 }}>
          <Mono style={{ fontSize: 10.5, letterSpacing: 1.4, color: palette.text3 }}>
            PAIRING · 17
          </Mono>
          <T
            style={{
              fontFamily: displayFamily,
              fontSize: 28,
              lineHeight: 34,
              fontWeight: 600,
            }}
          >
            连接这台电脑
          </T>
          <T style={{ fontSize: 13.5, lineHeight: 21, color: palette.text2 }}>
            扫码后输入桌面端显示的 6 位配对码。连接令牌 15 分钟有效，过期后需要重新配对。
          </T>

          <View
            style={{
              alignSelf: "center",
              width: 200,
              height: 200,
              borderRadius: 12,
              borderWidth: 1,
              borderStyle: "dashed",
              borderColor: palette.lineStrong,
              backgroundColor: palette.surface2,
              alignItems: "center",
              justifyContent: "center",
              gap: 8,
            }}
          >
            <Icon name="qr-code" size={38} color={palette.text3} />
            <T style={{ fontSize: 10.5, color: palette.text3 }}>
              {query ? "二维码已由桌面端生成" : "二维码占位 · 由桌面端生成"}
            </T>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <T style={{ fontSize: 11, color: palette.text3 }}>{`会话 ${shortSid} · 未领取`}</T>
            <View style={{ flex: 1 }} />
            <Mono style={{ fontSize: 10.5, color: palette.wait }}>
              {query ? "15 分钟内有效" : "等待桌面端"}
            </Mono>
          </View>

          {isLoopbackEndpoint(endpoint) && query ? (
            <ErrorBanner message="当前端点仅本机可访问。请用 sbotd --tunnel 启动隧道后重新生成二维码。" />
          ) : null}
          {props.notice ? <ErrorBanner message={props.notice} /> : null}
          {error() ? <ErrorBanner message={error()!} /> : null}

          {query ? (
            <View style={{ gap: 8 }}>
              <T style={{ fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                输入配对码 6 位
              </T>
              <View style={{ position: "relative" }}>
                <View style={{ flexDirection: "row", gap: 8 }}>
                  {Array.from({ length: 6 }).map((_, index) => (
                    <View
                      key={index}
                      style={{
                        flex: 1,
                        height: 48,
                        borderRadius: 8,
                        borderWidth: 1,
                        borderColor: code().length > index ? palette.accentLine : palette.line,
                        backgroundColor: palette.surface2,
                        alignItems: "center",
                        justifyContent: "center",
                      }}
                    >
                      <Mono style={{ fontSize: 18, color: palette.text }}>
                        {code()[index] ?? ""}
                      </Mono>
                    </View>
                  ))}
                </View>
                <Input
                  testID="pairing-code"
                  value={code()}
                  onChange={(event) => code.set(event.value.replace(/\D/g, "").slice(0, 6))}
                  onSubmit={claim}
                  placeholder=""
                  keyboardType="number-pad"
                  maxLength={6}
                  accessibilityLabel="6 位配对码"
                  style={{
                    position: "absolute",
                    left: 0,
                    top: 0,
                    right: 0,
                    height: 48,
                    backgroundColor: "transparent",
                    color: "transparent",
                    opacity: 0.01,
                    caretColor: "transparent",
                  }}
                />
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Icon name="lock" size={12} color={palette.text3} />
                <T style={{ fontSize: 10.5, color: palette.text3 }}>
                  码只在桌面端显示；服务器只保存短会话，不保存配对码。
                </T>
              </View>
              <Button
                label={busy() ? "正在连接…" : "连接"}
                kind="primary"
                size="lg"
                onPress={claim}
                disabled={busy() || code().length !== 6}
                testID="pairing-submit"
                style={{ alignSelf: "stretch", justifyContent: "center" }}
              />
            </View>
          ) : (
            <View style={{ gap: 8 }}>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <T style={{ flex: 1, fontSize: 12.5, fontWeight: 600, color: palette.text2 }}>
                  或粘贴配对令牌
                </T>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
                  <StatusDot color={palette.green} size={5} />
                  <Mono style={{ fontSize: 9.5, color: palette.green }}>
                    {endpoint.replace(/^https?:\/\//, "")}
                  </Mono>
                </View>
              </View>
              <Input
                value={token()}
                onChange={(event) => token.set(event.value)}
                placeholder="粘贴 capability token"
                masked
                accessibilityLabel="配对令牌"
                style={{
                  height: 44,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 8,
                  color: palette.text,
                  fontFamily: monoFamily,
                  fontSize: 12,
                  paddingHorizontal: 10,
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
              <Button
                label="使用令牌连接"
                kind="primary"
                size="lg"
                onPress={useToken}
                style={{ alignSelf: "stretch", justifyContent: "center" }}
              />
            </View>
          )}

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
              当前为 TLS 1.3 + 短期令牌；端到端加密在后续版本提供。连接后可以在「设备」里随时吊销。
            </T>
          </View>
        </View>
      </Scroll>
    </View>
  );
}
