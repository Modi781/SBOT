// 22 · Web / phone pairing. The desktop QR opens `/m/?sid=...`; the phone
// confirms the 6-digit code shown on the desktop and exchanges it for a
// scoped capability token. A pasted token remains available as a fallback.

import { Input } from "nsh/base";
import { Scroll, View, platform, signal } from "nsh";
import { Icon } from "../components/icons";
import {
  Button,
  ErrorBanner,
  Field,
  Mono,
  Pressable,
  StatusDot,
  T,
} from "../components/design";
import {
  clearPairingQuery,
  currentAddressHost,
  currentPairing,
  isLoopbackEndpoint,
} from "../lib/pairing";
import { RpcClient, RpcError, resolveDaemonBase } from "../lib/rpc";
import type { PairingClaimResult } from "../lib/types";
import { fontSize, monoFamily, palette, radius } from "../theme";

const STEPS = [
  ["01", "桌面端显示 6 位确认码", "5 分钟内有效，过期自动作废"],
  ["02", "在此输入并确认", "防止中间人替换端点"],
  ["03", "建立 TLS 会话", "TLS 1.3 + 配对令牌；E2EE 在 M2"],
] as const;

function CodeInput(props: {
  value: string;
  onChange: (value: string) => void;
  onSubmit: () => void;
}) {
  return (
    <Input
      testID="pairing-code"
      value={props.value}
      onChange={(event) => props.onChange(event.value.replace(/\D/g, "").slice(0, 6))}
      onSubmit={() => props.onSubmit()}
      placeholder="482913"
      keyboardType="number-pad"
      maxLength={6}
      accessibilityLabel="6 位配对码"
      style={{
        height: 56,
        backgroundColor: palette.bg,
        borderWidth: 1,
        borderColor: "#4A3A1A",
        borderRadius: 8,
        color: palette.text,
        fontFamily: monoFamily,
        fontSize: 22,
        fontWeight: 600,
        letterSpacing: 8,
        textAlign: "center",
        placeholderColor: palette.text3,
        caretColor: palette.accent,
      }}
    />
  );
}

function StepRow(props: { index: string; title: string; detail: string }) {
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
        <Mono style={{ fontSize: 8.5, color: palette.accent }}>{props.index}</Mono>
      </View>
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: fontSize.label, color: palette.text2 }}>{props.title}</T>
        <T style={{ fontSize: 8, color: palette.text3 }}>{props.detail}</T>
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
        device_name: `Browser · ${platform.idiom}`,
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
    <Scroll style={{ flex: 1, backgroundColor: palette.bg }}>
      <View style={{ flexGrow: 1, alignItems: "center", justifyContent: "center", padding: 20, gap: 14 }}>
        <View
          style={{
            width: "100%",
            maxWidth: 440,
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.lineStrong,
            borderRadius: 18,
            padding: 26,
            gap: 14,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <View
              style={{
                width: 26,
                height: 26,
                borderRadius: 6,
                backgroundColor: palette.accent,
                alignItems: "center",
                justifyContent: "center",
              }}
            >
              <Icon name="hexagon" size={13} color={palette.accentInk} />
            </View>
            <T style={{ fontSize: fontSize.wordmark, fontWeight: 700 }}>SBOT</T>
            <View
              style={{
                backgroundColor: palette.surface3,
                borderRadius: radius.xs,
                paddingHorizontal: 5,
                paddingVertical: 2,
              }}
            >
              <Mono style={{ fontSize: 7.5, color: palette.accent }}>REMOTE</Mono>
            </View>
          </View>

          <Mono style={{ fontSize: fontSize.caption, color: palette.accent }}>
            PAIRING · STEP 1 OF 3
          </Mono>
          <T style={{ fontSize: 27, fontWeight: 600, letterSpacing: -0.4 }}>
            确认配对这台设备。
          </T>
          <T style={{ fontSize: fontSize.body, color: palette.text2, lineHeight: 18 }}>
            {query
              ? "你刚刚扫描了桌面端的二维码。确认 6 位码后，这个浏览器将获得该工作区的任务级控制权限。"
              : "在桌面端打开「远程控制」，用手机扫描二维码即可开始配对。也可以在下方粘贴桌面端提供的令牌。"}
          </T>

          <View style={{ gap: 7 }}>
            {STEPS.map(([index, title, detail]) => (
              <StepRow index={index} title={title} detail={detail} />
            ))}
          </View>

          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 7,
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 8,
              paddingHorizontal: 10,
              paddingVertical: 9,
            }}
          >
            <Icon name="globe" size={11} color={palette.text3} />
            <Mono style={{ flex: 1, fontSize: 8.5, color: palette.text2 }} numberOfLines={1}>
              {endpoint.replace(/^https?:\/\//, "")}
            </Mono>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 4 }}>
              <StatusDot color={palette.green} />
              <Mono style={{ fontSize: 7.5, color: palette.green }}>Core 在线</Mono>
            </View>
          </View>

          {isLoopbackEndpoint(endpoint) && query ? (
            <ErrorBanner message="当前端点仅本机可访问。请用 sbotd --tunnel 启动隧道后重新生成二维码。" />
          ) : null}
          {props.notice ? <ErrorBanner message={props.notice} /> : null}
          {error() ? <ErrorBanner message={error()!} /> : null}

          {query ? (
            <View style={{ gap: 8 }}>
              <Field label="输入桌面上的 6 位码">
                <CodeInput value={code()} onChange={(value) => code.set(value)} onSubmit={claim} />
              </Field>
              <Button
                label={busy() ? "正在配对…" : "确认并配对"}
                kind="primary"
                size="lg"
                icon="check"
                onPress={claim}
                disabled={busy()}
                testID="pairing-submit"
              />
            </View>
          ) : (
            <View style={{ gap: 8 }}>
              <Field label="配对令牌" hint="从桌面端「远程控制」或本机 local.token 获取。">
                <Input
                  value={token()}
                  onChange={(event) => token.set(event.value)}
                  placeholder="粘贴 capability token"
                  masked
                  accessibilityLabel="配对令牌"
                  style={{
                    height: 40,
                    backgroundColor: palette.bg,
                    borderWidth: 1,
                    borderColor: palette.line,
                    borderRadius: 8,
                    color: palette.text,
                    fontFamily: monoFamily,
                    fontSize: fontSize.caption + 1,
                    paddingHorizontal: 10,
                    placeholderColor: palette.text3,
                    caretColor: palette.accent,
                  }}
                />
              </Field>
              <Button
                label="使用令牌连接"
                kind="primary"
                size="lg"
                icon="key-round"
                onPress={useToken}
              />
            </View>
          )}

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="lock" size={10} color={palette.green} />
            <T style={{ fontSize: 8, color: palette.text3 }}>
              密钥只存在于浏览器与 Core；中继只见密文。
            </T>
          </View>
        </View>

        <T style={{ fontSize: 8.5, color: palette.text3, textAlign: "center" }}>
          此页面为端到端加密的远程控制端 · 不镜像桌面 · 5 分钟内有效
        </T>
      </View>
    </Scroll>
  );
}
