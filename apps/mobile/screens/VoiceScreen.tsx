// 32 · 手机 · 语音助手 — the M2 conversation surface: bubbles, a live-looking
// waveform and a mic that toggles listening. No audio APIs are wired yet; the
// transcript stays static, and the interactive chips use real pending data.

import { Scroll, Text, View, signal } from "nsh";
import { Icon } from "../components/icons";
import { Chip, Mono, Pressable, T } from "../components/design";
import { MobileHeaderBar, MobileTitle } from "../components/shell";
import { type RpcClient } from "../lib/rpc";
import type { ApprovalListResult } from "../lib/types";
import { formatClock } from "../lib/labels";
import { palette, radius } from "../theme";

// 30 bars, 4pt wide: the middle run (8–21) carries the accent while listening.
const WAVE_HEIGHTS = [
  8, 12, 10, 16, 22, 14, 20, 28, 24, 34,
  44, 38, 52, 46, 58, 50, 60, 54, 46, 38,
  42, 30, 24, 32, 20, 16, 22, 12, 10, 8,
];

const MODES = ["语音播报", "转文字", "插话"];

export function VoiceScreen(props: {
  rpc: RpcClient;
  onBack: () => void;
  onOpenApproval: (id: string) => void;
}) {
  const listening = signal(true);
  const mode = signal("语音播报");
  const notice = signal<string | null>(null);
  const busy = signal(false);
  const clock = formatClock(new Date().toISOString()).slice(0, 5);

  /** The renewal chip opens the real approval instead of faking a spoken reply. */
  async function openRenewalApproval() {
    if (busy()) return;
    busy.set(true);
    notice.set(null);
    try {
      const result = await props.rpc.call<ApprovalListResult>("approval.list", {
        state: "pending",
        limit: 20,
      });
      const pending = result.approvals ?? [];
      const renewal =
        pending.find((item) =>
          `${item.action?.summary ?? ""}${item.action?.tool ?? ""}`.includes("续约"),
        ) ?? pending[0];
      if (renewal) {
        props.onOpenApproval(renewal.id);
      } else {
        notice.set("当前没有待审批请求。");
      }
    } catch (caught) {
      notice.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      busy.set(false);
    }
  }

  return (
    <View testID="voice-screen" style={{ flex: 1, backgroundColor: palette.bg }}>
      <MobileHeaderBar title="语音助手" onBack={props.onBack} />
      <MobileTitle
        title="语音助手"
        meta="长按说话 · 语音播报 · 可随时打断"
        metaTone="green"
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ paddingTop: 10, paddingHorizontal: 20, paddingBottom: 14, gap: 10 }}>
          <View style={{ alignItems: "flex-end" }}>
            <View
              style={{
                width: 280,
                maxWidth: "100%",
                backgroundColor: palette.surface2,
                borderRadius: radius.lg,
                paddingHorizontal: 11,
                paddingVertical: 9,
                gap: 4,
              }}
            >
              <Text style={{ fontSize: 11, color: palette.text, lineHeight: 16 }}>
                帮我看看今天需要我决定什么。
              </Text>
              <Mono style={{ fontSize: 7, color: palette.text3, textAlign: "right" }}>
                {`${clock} · 语音`}
              </Mono>
            </View>
          </View>

          <View style={{ alignItems: "flex-start" }}>
            <View
              style={{
                width: 320,
                maxWidth: "100%",
                backgroundColor: palette.accentSoft,
                borderWidth: 1,
                borderColor: "#4A3A1A",
                borderRadius: radius.lg,
                paddingHorizontal: 11,
                paddingVertical: 9,
                gap: 4,
              }}
            >
              <Text style={{ fontSize: 10.5, color: palette.text, lineHeight: 15 }}>
                今天有 2 项需要你：向客户发送续约报价、合并 PR #128。要我把审批念给你听吗？
              </Text>
              <Mono style={{ fontSize: 7, color: palette.text3 }}>
                {`${clock} · 可打断 · 语音播报`}
              </Mono>
            </View>
          </View>

          <View
            style={{
              backgroundColor: palette.surface,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: radius.lg,
              paddingHorizontal: 16,
              paddingVertical: 14,
              alignItems: "center",
              gap: 10,
            }}
          >
            <View
              style={{
                height: 64,
                flexDirection: "row",
                alignItems: "center",
                justifyContent: "center",
                gap: 3,
              }}
            >
              {WAVE_HEIGHTS.map((height, index) => (
                <View
                  style={{
                    width: 4,
                    height,
                    borderRadius: 2,
                    backgroundColor:
                      listening() && index >= 8 && index <= 21
                        ? palette.accent
                        : palette.surface3,
                  }}
                />
              ))}
            </View>
            <Mono
              style={{
                fontSize: 8,
                color: listening() ? palette.accent : palette.text3,
              }}
            >
              {listening() ? "正在听… 12s" : "静默中 · 轻触麦克风"}
            </Mono>
          </View>

          <View style={{ flexDirection: "row", alignItems: "center", gap: 6, flexWrap: "wrap" }}>
            <Chip label="读出来" onPress={() => notice.set("语音播报将在 M2 开放。")} />
            <Chip
              label="批准续约"
              onPress={() => void openRenewalApproval()}
              tone="accent"
            />
            <Chip label="打开 PR #128" onPress={() => notice.set("打开 PR 将在 M2 开放。")} />
          </View>
          {notice() ? (
            <T style={{ fontSize: 8.5, color: palette.text3 }}>{notice()}</T>
          ) : null}
        </View>
      </Scroll>

      <View
        style={{
          backgroundColor: palette.surface,
          borderTopWidth: 1,
          borderTopColor: palette.line,
          paddingTop: 14,
          paddingHorizontal: 20,
          paddingBottom: 26,
          alignItems: "center",
          gap: 8,
        }}
      >
        <Pressable
          testID="voice-mic"
          label={listening() ? "结束聆听" : "开始聆听"}
          onPress={() => listening.set(!listening())}
          style={{
            width: 62,
            height: 62,
            minWidth: 62,
            minHeight: 62,
            borderRadius: 31,
            backgroundColor: palette.accent,
            alignItems: "center",
            justifyContent: "center",
            ...(listening() ? { boxShadow: "0 0 0 8px #2C2312" } : {}),
          }}
        >
          <Icon name="mic" size={24} color={palette.accentInk} />
        </Pressable>
        <T style={{ fontSize: 9, color: palette.text3 }}>按住说话 · 松开发送</T>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {MODES.map((item) => (
            <Chip
              label={item}
              active={mode() === item}
              onPress={() => mode.set(item)}
            />
          ))}
        </View>
      </View>
    </View>
  );
}
