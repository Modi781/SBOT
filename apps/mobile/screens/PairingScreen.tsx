import { Scroll, Text, View, effect, signal } from "nsh";
import { Button, Card, FieldLabel, ScreenHeader, TextField } from "../components/ui";
import { saveToken } from "../lib/auth";
import { fetchSessionToken } from "../lib/rpc";
import { fontSize, palette, radius, space } from "../theme";

export function PairingScreen(props: {
  notice?: string | null;
  onPaired: (token: string) => void;
}) {
  const autoState = signal<"checking" | "ready" | "unavailable" | "error">("checking");
  const autoError = signal<string | null>(null);
  const pasted = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);

  effect(() => {
    let stopped = false;
    (async () => {
      autoState.set("checking");
      autoError.set(null);
      try {
        const token = await fetchSessionToken();
        if (stopped) return;
        if (token) {
          await saveToken(token);
          if (stopped) return;
          autoState.set("ready");
          props.onPaired(token);
        } else {
          autoState.set("unavailable");
        }
      } catch (caught) {
        if (stopped) return;
        autoState.set("error");
        autoError.set(caught instanceof Error ? caught.message : String(caught));
      }
    })();
    return () => {
      stopped = true;
    };
  });

  async function submit() {
    const value = pasted().trim();
    if (!value) {
      error.set("请输入配对令牌。");
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      await saveToken(value);
      props.onPaired(value);
    } catch (caught) {
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="pairing-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <ScreenHeader title="连接 SBOT" subtitle="配对这台设备后即可查看任务与审批" />
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: space.lg, gap: space.lg }}>
          {props.notice ? (
            <View
              style={{
                padding: space.md,
                borderRadius: radius.md,
                borderWidth: 1,
                borderColor: palette.accent,
                backgroundColor: palette.accentSoft,
              }}
            >
              <Text style={{ fontSize: fontSize.caption + 1, color: palette.text }}>
                {props.notice}
              </Text>
            </View>
          ) : null}

          <Card testID="pairing-auto">
            <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
              本机会话自动配对
            </Text>
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
              从同一台电脑的浏览器打开时，移动端会读取 daemon 的本地令牌（/api/session）。
            </Text>
            <View testID="pairing-auto-state">
              <Text
                style={{
                  fontSize: fontSize.caption + 1,
                  color:
                    autoState() === "ready"
                      ? palette.green
                      : autoState() === "error"
                        ? palette.red
                        : palette.text2,
                }}
              >
                {autoState() === "checking"
                  ? "正在读取本机会话…"
                  : autoState() === "ready"
                    ? "已获取本机会话令牌。"
                    : autoState() === "unavailable"
                      ? "本机会话不可用（可能不是从本机访问，或浏览器阻止了请求）。"
                      : `读取失败：${autoError() ?? "未知错误"}`}
              </Text>
            </View>
            {autoState() === "unavailable" || autoState() === "error" ? (
              <Button
                label="重新读取本机会话"
                onPress={() => {
                  autoState.set("checking");
                  autoError.set(null);
                  fetchSessionToken()
                    .then(async (token) => {
                      if (token) {
                        await saveToken(token);
                        autoState.set("ready");
                        props.onPaired(token);
                      } else {
                        autoState.set("unavailable");
                      }
                    })
                    .catch((caught: unknown) => {
                      autoState.set("error");
                      autoError.set(caught instanceof Error ? caught.message : String(caught));
                    });
                }}
                kind="secondary"
                testID="pairing-retry-session"
              />
            ) : null}
          </Card>

          <Card>
            <Text style={{ fontSize: fontSize.body + 1, fontWeight: 600, color: palette.text }}>
              使用配对码
            </Text>
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
              1. 在电脑上打开 SBOT 桌面控制台（或运行 sbotd）。
            </Text>
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
              2. 打开「设置 → 设备配对」，生成一次性配对码。
            </Text>
            <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>
              3. 在下方粘贴控制台给出的能力令牌（capability token）。配对码有效期很短，请勿分享。
            </Text>
            <View style={{ gap: space.xs, marginTop: space.sm }}>
              <FieldLabel text="能力令牌" hint="只保存在本机 NSH Storage / localStorage 中。" />
              <TextField
                testID="pairing-token-input"
                value={pasted()}
                onChange={(value) => pasted.set(value)}
                placeholder="粘贴 token…"
                multiline
                masked
                accessibilityLabel="能力令牌"
              />
            </View>
            {error() ? (
              <Text testID="pairing-error" style={{ fontSize: fontSize.caption + 1, color: palette.red }}>
                {error()}
              </Text>
            ) : null}
            <Button
              testID="pairing-submit"
              label={busy() ? "正在保存…" : "使用此令牌"}
              onPress={submit}
              kind="primary"
              disabled={busy()}
            />
          </Card>

          <Text style={{ fontSize: fontSize.caption, color: palette.text3, textAlign: "center" }}>
            移动端与桌面端共用同一 daemon；令牌失效后需要重新配对。
          </Text>
        </View>
      </Scroll>
    </View>
  );
}
