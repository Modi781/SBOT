// 26 · 桌面 · 首次启动 — when the shell could not find local.token, the
// cockpit stays closed and this screen offers the two supported ways in:
// read the loopback session from a running daemon, or paste a token.

import { Input } from "nsh/base";
import { View, signal } from "nsh";
import { Icon } from "../../components/icons";
import { Button, ErrorBanner, Mono, Pressable, StatusDot, T } from "../../components/design";
import { fetchSessionToken } from "../../lib/rpc";
import { fontSize, monoFamily, palette } from "../../theme";

export function DesktopConnectScreen(props: { onPaired: (token: string) => void }) {
  const token = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const notice = signal<string | null>(null);

  async function discover() {
    if (busy()) return;
    busy.set(true);
    error.set(null);
    try {
      const value = await fetchSessionToken();
      if (!value) {
        error.set("daemon 未授权本机会话。请确认 sbotd 正在运行且允许 loopback。");
        return;
      }
      props.onPaired(value);
    } catch (caught) {
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  function useToken() {
    const value = token().trim();
    if (!value) {
      error.set("请粘贴 local.token 或 capability token。");
      return;
    }
    props.onPaired(value);
  }

  return (
    <View style={{ flex: 1, flexDirection: "row", backgroundColor: palette.bg }}>
      <View
        style={{
          width: 460,
          flexShrink: 0,
          backgroundColor: palette.surface,
          borderRightWidth: 1,
          borderRightColor: palette.line,
          padding: 44,
          gap: 16,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View
            style={{
              width: 30,
              height: 30,
              borderRadius: 8,
              backgroundColor: palette.accent,
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <Icon name="hexagon" size={15} color={palette.accentInk} />
          </View>
          <T style={{ fontSize: 17, fontWeight: 700 }}>SBOT</T>
        </View>
        <Mono style={{ fontSize: 9, color: palette.accent, letterSpacing: 1 }}>
          FIRST RUN · CONNECT CORE
        </Mono>
        <T style={{ fontSize: 30, fontWeight: 600, letterSpacing: -0.5 }}>让 Agent 开始替你工作。</T>
        <T style={{ fontSize: fontSize.body + 0.5, color: palette.text2, lineHeight: 18 }}>
          桌面端通过本机 daemon 控制 Agent。启动 `sbotd` 后会自动发现
          `~/.local/share/sbot/local.token`；也可以手动粘贴令牌。
        </T>

        <View style={{ gap: 12 }}>
          {[
            ["01", "启动本地 Core", "sbotd 或 sbot up，默认监听 127.0.0.1:8787"],
            ["02", "选择预设与信道", "在桌面驾驶舱里接入飞书、邮件与 CLI"],
            ["03", "配对手机", "打开远程控制，扫码即可接管"],
          ].map(([index, title, detail]) => (
            <View key={index} style={{ flexDirection: "row", alignItems: "center", gap: 10 }}>
              <View
                style={{
                  width: 26,
                  height: 26,
                  borderRadius: 13,
                  backgroundColor: index === "01" ? palette.greenSoft : index === "02" ? palette.accentSoft : palette.surface3,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                {index === "01" ? (
                  <Icon name="check" size={12} color={palette.green} />
                ) : (
                  <Mono style={{ fontSize: 9, color: index === "02" ? palette.accent : palette.text3 }}>
                    {index}
                  </Mono>
                )}
              </View>
              <View style={{ flex: 1 }}>
                <T style={{ fontSize: fontSize.body, fontWeight: index === "02" ? 600 : 500 }}>{title}</T>
                <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>{detail}</T>
              </View>
            </View>
          ))}
        </View>
        <View style={{ flex: 1 }} />
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="shield-check" size={11} color={palette.text3} />
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
            本地优先 · 凭据进 Keychain · 可随时删除
          </T>
        </View>
      </View>

      <View style={{ flex: 1, padding: 44, gap: 16 }}>
        <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
          <T style={{ fontSize: fontSize.body, color: palette.text2 }}>步骤 1 / 3 · 连接 Core</T>
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 5,
              backgroundColor: palette.greenSoft,
              borderRadius: 5,
              paddingHorizontal: 8,
              paddingVertical: 4,
            }}
          >
            <StatusDot color={palette.green} />
            <Mono style={{ fontSize: fontSize.micro, color: palette.green }}>127.0.0.1:8787</Mono>
          </View>
        </View>

        <T style={{ fontSize: fontSize.screen, fontWeight: 600 }}>连接本机 SBOT Core</T>
        <T style={{ fontSize: fontSize.body + 0.5, color: palette.text2 }}>
          优先读取 `GET /api/session`；跨机或远程场景使用配对令牌。
        </T>

        <View
          style={{
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 12,
            padding: 16,
            gap: 12,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <Icon name="server" size={16} color={palette.accent} />
            <View style={{ flex: 1 }}>
              <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>本机 daemon</T>
              <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                http://127.0.0.1:8787
              </Mono>
            </View>
            <Button
              label={busy() ? "正在连接…" : "自动发现"}
              kind="primary"
              size="md"
              onPress={discover}
              disabled={busy()}
            />
          </View>
          {notice() ? (
            <T style={{ fontSize: fontSize.caption, color: palette.accent }}>{notice()!}</T>
          ) : null}
        </View>

        <View
          style={{
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 12,
            padding: 16,
            gap: 10,
          }}
        >
          <T style={{ fontSize: fontSize.body, fontWeight: 600 }}>粘贴令牌</T>
          <Input
            value={token()}
            onChange={(event) => token.set(event.value)}
            placeholder="local.token 或配对令牌"
            masked
            accessibilityLabel="访问令牌"
            style={{
              height: 36,
              backgroundColor: palette.bg,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 6,
              color: palette.text,
              fontFamily: monoFamily,
              fontSize: fontSize.caption,
              paddingHorizontal: 9,
              placeholderColor: palette.text3,
              caretColor: palette.accent,
            }}
          />
          <Button label="使用令牌进入" kind="secondary" size="md" onPress={useToken} />
        </View>

        {error() ? <ErrorBanner message={error()!} /> : null}

        <Pressable
          label="打开配对说明"
          onPress={() => notice.set("在已登录的桌面驾驶舱打开「远程控制」即可生成手机二维码。")}
          style={{ minHeight: 0, minWidth: 0 }}
        >
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
            没有令牌？先启动 daemon，或用 CLI 运行 `sbot doctor` 检查数据目录。
          </T>
        </Pressable>
      </View>
    </View>
  );
}
