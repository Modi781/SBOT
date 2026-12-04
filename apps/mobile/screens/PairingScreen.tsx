import { Scroll, Text, View, effect, host, signal } from "nsh";
import {
  Badge,
  BrandMark,
  Button,
  Card,
  FieldLabel,
  Icon,
  TextField,
  captionSize,
  color,
  isWide,
  pagePadding,
  palette,
  radius,
  smallSize,
  space,
} from "../components/ui";
import { saveToken } from "../lib/auth";
import { RpcClient, fetchSessionToken, resolveDaemonBase } from "../lib/rpc";

interface PairingClaimResult {
  token: string;
  workspace_id?: string;
  max_risk?: string;
  expires_at?: string;
}

/** The pairing session id from `?sid=` (or a host param). The QR code on the
 * desktop opens this page with it; the six-digit code still comes from the
 * desktop, so a screenshot of the QR alone cannot pair. */
function resolveSid(): string | null {
  try {
    const params = host.params;
    const hosted = params["sid"];
    if (typeof hosted === "string" && hosted.trim()) return hosted.trim();
  } catch {
    // No host: fall through to the URL.
  }
  try {
    const search = (globalThis as { location?: { search?: string } }).location?.search ?? "";
    for (const part of search.replace(/^\?/, "").split("&")) {
      const [key, value] = part.split("=");
      if (key === "sid" && value) return decodeURIComponent(value);
    }
  } catch {
    // No location.
  }
  return null;
}

/** Accept a full pairing URL or a bare session id. */
function extractSid(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed) return null;
  const match = /[?&]sid=([^&]+)/.exec(trimmed);
  if (match) return decodeURIComponent(match[1]);
  if (/^[A-Za-z0-9_-]{4,}$/.test(trimmed)) return trimmed;
  return null;
}

export function PairingScreen(props: {
  notice?: string | null;
  onPaired: (token: string) => void;
}) {
  const autoState = signal<"checking" | "ready" | "unavailable" | "error">("checking");
  const autoError = signal<string | null>(null);
  const code = signal("");
  const manualSid = signal("");
  const pasted = signal("");
  const busy = signal(false);
  const error = signal<string | null>(null);
  const sid = resolveSid();
  const effectiveSid = () => sid ?? extractSid(manualSid());
  const wide = isWide();
  const claimClient = new RpcClient({ getToken: () => null });

  async function trySession() {
    autoState.set("checking");
    autoError.set(null);
    try {
      const token = await fetchSessionToken();
      if (token) {
        await saveToken(token);
        autoState.set("ready");
        props.onPaired(token);
      } else {
        autoState.set("unavailable");
      }
    } catch (caught) {
      autoState.set("error");
      autoError.set(caught instanceof Error ? caught.message : String(caught));
    }
  }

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

  async function claim() {
    const pairingSid = effectiveSid();
    if (!pairingSid) {
      error.set("没有找到配对会话，请粘贴桌面端给出的配对链接或会话 ID。");
      return;
    }
    const value = code().replace(/\D/g, "");
    if (value.length !== 6) {
      error.set("请输入桌面显示的 6 位配对码。");
      return;
    }
    busy.set(true);
    error.set(null);
    try {
      const result = await claimClient.call<PairingClaimResult>("pairing.claim", {
        sid: pairingSid,
        code: value,
        device_name: "移动网页端",
        platform: "web",
      });
      if (!result?.token) throw new Error("daemon 没有返回能力令牌。");
      await saveToken(result.token);
      props.onPaired(result.token);
    } catch (caught) {
      error.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  async function submitToken() {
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

  const endpoint = resolveDaemonBase() || "当前站点";

  return (
    <View testID="pairing-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <Scroll style={{ flex: 1 }} contentStyle={{ flexGrow: 1, justifyContent: "center" }}>
        <View
          style={{
            width: "100%",
            maxWidth: 940,
            alignSelf: "center",
            paddingHorizontal: wide ? 28 : pagePadding(false),
            paddingVertical: 24,
            gap: space.md,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 9 }}>
            <BrandMark size={wide ? 34 : 38} />
            <Text style={{ fontSize: wide ? 20 : 23, fontWeight: 700, color: palette.text, letterSpacing: -0.4 }}>
              SBOT
            </Text>
            <Badge text="REMOTE" color={palette.text3} />
          </View>

          <View
            style={{
              flexDirection: wide ? "row" : "column",
              borderRadius: wide ? 18 : radius.xl,
              borderWidth: 1,
              borderColor: palette.line,
              backgroundColor: palette.surface,
              overflow: "hidden",
            }}
          >
            <View style={{ flex: 1, padding: wide ? 32 : 20, gap: 14 }}>
              <Text style={{ fontSize: captionSize(wide), color: palette.accent, letterSpacing: 1.5, fontWeight: 600 }}>
                PAIRING · STEP 1 OF 3
              </Text>
              <Text
                style={{
                  fontSize: wide ? 34 : 29,
                  lineHeight: wide ? 42 : 36,
                  fontWeight: 600,
                  color: palette.text,
                  letterSpacing: -0.6,
                }}
              >
                确认配对这台设备。
              </Text>
              <Text style={{ fontSize: smallSize(wide), lineHeight: smallSize(wide) + 8, color: palette.text2 }}>
                在桌面端生成配对码后，在同一网络或隧道地址打开本页。输入 6 位码，这台浏览器会获得该工作区的任务级控制权限。
              </Text>

              {[
                ["01", "桌面端显示 6 位确认码", "5 分钟内有效，过期自动作废"],
                ["02", "在此输入并确认", "防止中间人替换端点"],
                ["03", "建立本地会话", "令牌只保存在本机浏览器"],
              ].map(([number, title, detail]) => (
                <View style={{ flexDirection: "row", alignItems: "flex-start", gap: 10 }}>
                  <View
                    style={{
                      width: 24,
                      height: 24,
                      borderRadius: 7,
                      backgroundColor: palette.surface3,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <Text style={{ fontSize: 10.5, fontWeight: 600, color: palette.text2 }}>{number}</Text>
                  </View>
                  <View style={{ flex: 1, gap: 1 }}>
                    <Text style={{ fontSize: smallSize(wide), fontWeight: 500, color: palette.text }}>
                      {title}
                    </Text>
                    <Text style={{ fontSize: captionSize(wide), color: palette.text3 }}>{detail}</Text>
                  </View>
                </View>
              ))}

              {props.notice ? (
                <View
                  style={{
                    padding: space.md,
                    borderRadius: radius.md,
                    borderWidth: 1,
                    borderColor: color.accentLine,
                    backgroundColor: color.accentSurface,
                  }}
                >
                  <Text style={{ fontSize: captionSize(wide) + 1, color: palette.text }}>{props.notice}</Text>
                </View>
              ) : null}

              <View
                style={{
                  padding: space.md,
                  borderRadius: radius.md,
                  borderWidth: 1,
                  borderColor: palette.line,
                  backgroundColor: palette.surface2,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                }}
              >
                <Icon name="shield" size={14} color={palette.green} />
                <Text style={{ flex: 1, fontSize: captionSize(wide), color: palette.text2 }}>
                  {endpoint} · 密钥只存在于浏览器与 Core 之间
                </Text>
              </View>
            </View>

            <View
              style={{
                width: wide ? 380 : "100%",
                padding: wide ? 32 : 20,
                gap: 14,
                borderLeftWidth: wide ? 1 : 0,
                borderTopWidth: wide ? 0 : 1,
                borderColor: palette.line,
                backgroundColor: color.overlay,
                justifyContent: "center",
              }}
            >
              {sid ? (
                <>
                  <Text
                    style={{
                      fontSize: captionSize(wide),
                      color: palette.text3,
                      letterSpacing: 1.4,
                      fontWeight: 600,
                      textAlign: "center",
                    }}
                  >
                    CONFIRMATION CODE
                  </Text>
                  <Text style={{ fontSize: wide ? 20 : 18, fontWeight: 600, color: palette.text, textAlign: "center" }}>
                    输入桌面上的 6 位码
                  </Text>
                  <TextField
                    testID="pairing-code"
                    value={code()}
                    onChange={(value) => code.set(value.replace(/\D/g, "").slice(0, 6))}
                    placeholder="000000"
                    keyboardType="number-pad"
                    maxLength={6}
                    accessibilityLabel="6 位配对码"
                  />
                  {error() ? (
                    <Text testID="pairing-error" style={{ fontSize: captionSize(wide) + 1, color: palette.red }}>
                      {error()}
                    </Text>
                  ) : null}
                  <Button
                    testID="pairing-submit"
                    label={busy() ? "正在配对…" : "确认并配对"}
                    kind="primary"
                    onPress={() => void claim()}
                    disabled={busy() || code().length !== 6}
                  />
                  <Text style={{ fontSize: captionSize(wide), color: palette.text3, textAlign: "center" }}>
                    由桌面端显示 · 5 分钟内有效
                  </Text>
                </>
              ) : (
                <>
                  <Text style={{ fontSize: wide ? 20 : 18, fontWeight: 600, color: palette.text, textAlign: "center" }}>
                    本机会话或手动配对
                  </Text>
                  <Card testID="pairing-auto">
                    <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                      本机会话自动配对
                    </Text>
                    <Text testID="pairing-auto-state" style={{ fontSize: captionSize(wide), color: palette.text2 }}>
                      {autoState() === "checking"
                        ? "正在读取本机会话…"
                        : autoState() === "ready"
                          ? "已获取本机会话令牌。"
                          : autoState() === "unavailable"
                            ? "本机会话不可用（可能不是从本机访问）。"
                            : `读取失败：${autoError() ?? "未知错误"}`}
                    </Text>
                    {autoState() === "unavailable" || autoState() === "error" ? (
                      <Button
                        label="重新读取本机会话"
                        onPress={() => void trySession()}
                        kind="secondary"
                        testID="pairing-retry-session"
                      />
                    ) : null}
                  </Card>

                  <Text style={{ fontSize: smallSize(wide), fontWeight: 600, color: palette.text }}>
                    使用 6 位配对码
                  </Text>
                  <FieldLabel
                    text="配对会话（链接或 ID）"
                    hint="桌面配对页的链接里带有 sid；粘贴整条链接即可。"
                  />
                  <TextField
                    testID="pairing-sid-input"
                    value={manualSid()}
                    onChange={(value) => manualSid.set(value)}
                    placeholder="https://…/m/?sid=… 或 sess_…"
                    accessibilityLabel="配对会话 ID"
                  />
                  {effectiveSid() ? (
                    <>
                      <TextField
                        testID="pairing-code"
                        value={code()}
                        onChange={(value) => code.set(value.replace(/\D/g, "").slice(0, 6))}
                        placeholder="000000"
                        keyboardType="number-pad"
                        maxLength={6}
                        accessibilityLabel="6 位配对码"
                      />
                      <Button
                        testID="pairing-submit"
                        label={busy() ? "正在配对…" : "确认并配对"}
                        kind="primary"
                        onPress={() => void claim()}
                        disabled={busy() || code().length !== 6}
                      />
                    </>
                  ) : null}

                  <FieldLabel
                    text="或粘贴能力令牌"
                    hint="从桌面控制台的「设置 → 设备配对」获取；只保存在本机。"
                  />
                  <TextField
                    testID="pairing-token-input"
                    value={pasted()}
                    onChange={(value) => pasted.set(value)}
                    placeholder="粘贴 token…"
                    multiline
                    masked
                    accessibilityLabel="能力令牌"
                  />
                  {error() ? (
                    <Text testID="pairing-error" style={{ fontSize: captionSize(wide) + 1, color: palette.red }}>
                      {error()}
                    </Text>
                  ) : null}
                  <Button
                    testID="pairing-token-submit"
                    label={busy() ? "正在保存…" : "使用此令牌"}
                    kind="primary"
                    onPress={() => void submitToken()}
                    disabled={busy()}
                  />
                </>
              )}
            </View>
          </View>

          <Text style={{ fontSize: captionSize(wide), color: palette.text3, textAlign: "center" }}>
            移动端与桌面端共用同一 daemon；令牌失效后需要重新配对。
          </Text>
        </View>
      </Scroll>
    </View>
  );
}
