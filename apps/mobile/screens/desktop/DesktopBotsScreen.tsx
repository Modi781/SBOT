// Bot chat cockpit: an IM-style conversation list, one chronological message
// stream and an optional worker inspector. Bot messages and worker reports are
// ordinary messages in the flow; nothing is pinned over the history.

import { Input } from "nsh/base";
import { Scroll, Storage, View, effect, signal } from "nsh";
import { Icon } from "../../components/icons";
import { Markdown, clipMarkdown, shouldCollapse } from "../../components/markdown";
import {
  Badge,
  Button,
  EmptyState,
  ErrorBanner,
  Mono,
  Pressable,
  SectionHeader,
  StatusDot,
  T,
} from "../../components/design";
import { RpcClient, RpcError } from "../../lib/rpc";
import { usePolling } from "../../lib/poll";
import { formatAgo, stateLabel } from "../../lib/labels";
import type {
  ApprovalMode,
  Bot,
  BotBinding,
  BotBindingsResult,
  BotConversationSummary,
  BotCreateResult,
  BotGetResult,
  BotListResult,
  BotMarkReadResult,
  BotMessage,
  BotMessageResult,
  BotThreadSummary,
  BotThreadsResult,
  BotUpdateResult,
  ReasoningEffort,
  Task,
  TaskState,
} from "../../lib/types";
import { fontSize, palette, radius } from "../../theme";

type ScrollProgress = {
  offset: { y: number };
  size: { height: number };
  contentSize: { height: number };
};

type ScrollHandle = {
  scrollTo: (options: { x?: number; y?: number; animated?: boolean }) => void;
};

/** Messages per page. Small enough for a fast first paint, large enough that
 *  a normal conversation needs no older-page request at all. */
const PAGE_SIZE = 40;

/** The cockpit remembers the bot the user opened last, across tab switches
 *  and app restarts. */
const SELECTED_BOT_KEY = "sbot.bots.selected";

/** Per-conversation reading position: the message at the top of the
 *  viewport and how far into that message the viewport starts. */
type ReadingPosition = { id: string; delta: number };

/** Reading positions for every bot/thread the user has opened. */
const POSITION_KEY = "sbot.bots.positions";

/** Restoring pages back at most this far; a deeper position falls back to
 *  the oldest loaded row rather than replaying a whole conversation. */
const POSITION_RESTORE_PAGES = 12;

/** Keep scroll writes off the hot path: save once scrolling pauses. */
const POSITION_SAVE_MS = 800;

/** Safety bound for the "jump to unread" pager. */
const UNREAD_JUMP_PAGES = 8;

/** Read the remembered bot id; storage failing only means a default pick. */
async function rememberedBot(): Promise<string | null> {
  try {
    const stored = await Storage.getItem(SELECTED_BOT_KEY);
    return typeof stored === "string" && stored.trim() ? stored.trim() : null;
  } catch {
    return null;
  }
}

/** Read every saved reading position, dropping malformed entries. */
async function storedPositions(): Promise<Record<string, ReadingPosition>> {
  try {
    const raw = await Storage.getItem(POSITION_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") return {};
    const positions: Record<string, ReadingPosition> = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== "object") continue;
      const entry = value as Record<string, unknown>;
      if (typeof entry.id !== "string" || !entry.id) continue;
      const delta =
        typeof entry.delta === "number" && Number.isFinite(entry.delta)
          ? Math.max(0, entry.delta)
          : 0;
      positions[key] = { id: entry.id, delta };
    }
    return positions;
  } catch {
    return {};
  }
}

type PickerKind = "model" | "effort" | "approval";


const APPROVAL_OPTIONS: Array<{
  value: ApprovalMode;
  name: string;
  desc: string;
}> = [
  { value: "confirm", name: "变更前确认", desc: "每个有副作用的动作都先询问" },
  { value: "autonomous", name: "自主模式", desc: "低风险自动执行，高风险询问" },
  { value: "full_access", name: "完全访问", desc: "工作区内直接执行，仅破坏性操作询问" },
];

const EFFORT_OPTIONS: Array<{
  value: ReasoningEffort | "default";
  name: string;
  desc: string;
}> = [
  { value: "default", name: "默认", desc: "由模型和 Provider 决定" },
  { value: "low", name: "低", desc: "更快，适合简单调度" },
  { value: "medium", name: "中", desc: "质量与速度平衡" },
  { value: "high", name: "高", desc: "更多推理，适合复杂规划" },
];

function approvalLabel(mode: ApprovalMode | undefined): string {
  if (mode === "confirm") return "变更前确认";
  if (mode === "full_access") return "完全访问";
  return "自主模式";
}

function effortLabel(effort: ReasoningEffort | null | undefined): string {
  if (effort === "low") return "低";
  if (effort === "medium") return "中";
  if (effort === "high") return "高";
  return "默认";
}

/** Merge the newest server page into the loaded transcript.
 *
 * Older pages stay at the front; the newest page replaces its own range. ULID
 * message ids sort by creation time, so the oldest id of the page is the
 * boundary between "keep my older pages" and "replace with fresh rows".
 */
function mergeLatest(existing: BotMessage[], latest: BotMessage[]): BotMessage[] {
  if (!existing.length) return latest;
  if (!latest.length) return existing;
  const fresh = new Set(latest.map((message) => message.id));
  const boundary = latest[0].id;
  const older = existing.filter(
    (message) => !fresh.has(message.id) && message.id < boundary,
  );
  return older.concat(latest);
}

/** Prepend an older page, dropping any overlap with the current transcript. */
function mergeOlder(older: BotMessage[], existing: BotMessage[]): BotMessage[] {
  const known = new Set(existing.map((message) => message.id));
  const fresh = older.filter((message) => !known.has(message.id));
  return fresh.concat(existing);
}

function messagesKey(messages: BotMessage[]): string {
  return messages
    .map((message) => `${message.id}:${message.role}:${message.content.length}`)
    .join(",");
}

function conversationKeyFor(botId: string, threadId: string | null): string {
  return `${botId}:${threadId ?? ""}`;
}

function botListKey(bots: Bot[]): string {
  return bots
    .map((bot) => `${bot.id}:${bot.name}:${bot.instructions}:${bot.model ?? ""}`)
    .join("|");
}

function snapshotKey(snapshot: BotGetResult, messages: BotMessage[]): string {
  const tasks = snapshot.tasks
    .map((task) => `${task.id}:${task.state}:${task.title.length}`)
    .join(",");
  return [
    snapshot.bot.id,
    snapshot.bot.name,
    snapshot.bot.instructions,
    snapshot.bot.model ?? "",
    snapshot.bot.reasoning_effort ?? "",
    snapshot.bot.approval_mode ?? "",
    snapshot.thinking ? "1" : "0",
    snapshot.has_more ? "1" : "0",
    messagesKey(messages),
    tasks,
  ].join("|");
}

/** Bot replies are plain text on the wire. Strip the most common Markdown
 * markers for one-line previews (the bubbles render Markdown themselves). */
function plainText(value: string): string {
  return value
    .replace(/```[a-zA-Z]*\n?/g, "")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^\s*[-*]\s+/gm, "• ")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1");
}

function stateTone(state: TaskState) {
  if (state === "done") return palette.green;
  if (state === "failed" || state === "cancelled" || state === "rejected") return palette.red;
  if (state === "waiting_approval" || state === "waiting_input") return palette.accent;
  return palette.text2;
}

function BotAvatar(props: { size: number }) {
  return (
    <View
      style={{
        width: props.size,
        height: props.size,
        borderRadius: Math.round(props.size * 0.28),
        backgroundColor: palette.accentSoft,
        alignItems: "center",
        justifyContent: "center",
        flexShrink: 0,
      }}
    >
      <Icon name="sparkles" size={Math.round(props.size * 0.46)} color={palette.accent} />
    </View>
  );
}

function ConversationRail(props: {
  bots: Bot[];
  selected: string | null;
  filter: string;
  summaries: Record<string, BotConversationSummary>;
  onFilter: (value: string) => void;
  onSelect: (id: string) => void;
  onCreate: () => void;
}) {
  return (
    <View
      style={{
        width: 280,
        flexShrink: 0,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        backgroundColor: palette.surface2,
        padding: 12,
        gap: 10,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <T style={{ flex: 1, fontSize: fontSize.subtitle, fontWeight: 600 }}>消息</T>
        <Pressable
          testID="bot-create-open"
          role="button"
          label="新建 Bot"
          onPress={props.onCreate}
          style={{
            minHeight: 0,
            minWidth: 0,
            width: 26,
            height: 26,
            borderRadius: 7,
            alignItems: "center",
            justifyContent: "center",
            backgroundColor: palette.surface3,
          }}
        >
          <Icon name="plus" size={13} color={palette.accent} />
        </Pressable>
      </View>
      <Input
        testID="bot-search"
        value={props.filter}
        onChange={(event) => props.onFilter(event.value.slice(0, 80))}
        placeholder="搜索 Bot"
        maxLength={80}
        accessibilityLabel="搜索 Bot"
        style={{
          height: 32,
          backgroundColor: palette.surface,
          borderWidth: 1,
          borderColor: palette.line,
          borderRadius: radius.md,
          color: palette.text,
          fontSize: fontSize.caption,
          paddingHorizontal: 10,
          placeholderColor: palette.text3,
          caretColor: palette.accent,
        }}
      />
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 4, paddingBottom: 8 }}>
          {props.bots.map((bot) => {
            const active = props.selected === bot.id;
            const summary = props.summaries[bot.id];
            const unread = summary?.unread ?? 0;
            const preview = summary?.preview
              ? plainText(summary.preview).replace(/\s+/g, " ").slice(0, 48)
              : active
                ? "开始一段新对话"
                : "主 Agent · 只规划调度";
            return (
              <Pressable
                testID={`bot-list-${bot.id}`}
                role="tab"
                selected={active}
                label={`打开 ${bot.name}${unread > 0 ? `，${unread} 条未读` : ""}`}
                onPress={() => props.onSelect(bot.id)}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 10,
                  paddingHorizontal: 8,
                  paddingVertical: 9,
                  borderRadius: 10,
                  backgroundColor: active ? palette.surface3 : "transparent",
                  borderWidth: active ? 1 : 0,
                  borderColor: "#4A3A1A",
                }}
                hoverStyle={{ backgroundColor: active ? palette.surface3 : palette.surface }}
              >
                <BotAvatar size={34} />
                <View style={{ flex: 1, gap: 2 }}>
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                    <T style={{ flex: 1, fontSize: fontSize.caption + 1, fontWeight: 600 }} numberOfLines={1}>
                      {bot.name}
                    </T>
                    <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                      {summary?.last_message_at ? formatAgo(summary.last_message_at) : ""}
                    </Mono>
                  </View>
                  <T
                    style={{ fontSize: fontSize.micro + 0.5, color: palette.text3 }}
                    numberOfLines={1}
                  >
                    {preview}
                  </T>
                </View>
                {unread > 0 ? (
                  <View
                    style={{
                      minWidth: 17,
                      height: 17,
                      paddingHorizontal: 4,
                      borderRadius: 9,
                      alignItems: "center",
                      justifyContent: "center",
                      backgroundColor: palette.accent,
                    }}
                  >
                    <Mono
                      style={{
                        fontSize: fontSize.micro,
                        fontWeight: 600,
                        color: palette.accentInk,
                      }}
                    >
                      {unread > 99 ? "99+" : String(unread)}
                    </Mono>
                  </View>
                ) : active ? (
                  <StatusDot color={palette.green} size={5} />
                ) : null}
              </Pressable>
            );
          })}
          {props.bots.length === 0 ? (
            <View
              style={{
                padding: 12,
                gap: 6,
                borderRadius: 8,
                borderWidth: 1,
                borderColor: palette.line,
                borderStyle: "dashed",
              }}
            >
              <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>还没有 Bot</T>
              <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                创建一个主 Agent，让它替你拆解和分派任务。
              </T>
            </View>
          ) : null}
        </View>
      </Scroll>
      <Pressable
        role="button"
        label="新建 Bot"
        onPress={props.onCreate}
        style={{
          minHeight: 34,
          flexDirection: "row",
          alignItems: "center",
          justifyContent: "center",
          gap: 7,
          borderRadius: 8,
          backgroundColor: palette.accentSoft,
          borderWidth: 1,
          borderColor: "#4A3A1A",
        }}
      >
        <Icon name="plus" size={12} color={palette.accent} />
        <T style={{ fontSize: fontSize.caption, color: palette.accent, fontWeight: 600 }}>
          新建 Bot
        </T>
      </Pressable>
    </View>
  );
}

function MessageBubble(props: {
  message: BotMessage;
  expanded: boolean;
  showUnreadDivider: boolean;
  onToggleExpand: () => void;
  onOpenTask: (taskId: string) => void;
}) {
  const message = props.message;
  const timestamp = formatAgo(message.created_at);
  const collapsible = shouldCollapse(message.content);
  const text = collapsible && !props.expanded ? clipMarkdown(message.content) : message.content;
  const user = message.role === "user";
  const expandControl = collapsible ? (
    <Pressable
      label={props.expanded ? "收起这条消息" : "展开这条消息"}
      onPress={props.onToggleExpand}
      style={{
        minHeight: 0,
        minWidth: 0,
        alignSelf: "flex-start",
        flexDirection: "row",
        alignItems: "center",
        gap: 4,
        paddingVertical: 2,
      }}
    >
      <T
        style={{
          fontSize: fontSize.micro,
          fontWeight: 600,
          color: user ? palette.accentInk : palette.accent,
        }}
      >
        {props.expanded ? "收起" : "展开全文"}
      </T>
      <Icon
        name={props.expanded ? "arrow-up" : "chevron-down"}
        size={10}
        color={user ? palette.accentInk : palette.accent}
      />
    </Pressable>
  ) : null;
  const divider = props.showUnreadDivider ? (
    <View
      style={{
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "center",
        gap: 8,
        paddingVertical: 2,
      }}
    >
      <View style={{ flex: 1, height: 1, backgroundColor: palette.line }} />
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 4,
          paddingHorizontal: 8,
          paddingVertical: 3,
          borderRadius: 8,
          backgroundColor: palette.accentSoft,
        }}
      >
        <StatusDot color={palette.accent} size={4} />
        <T style={{ fontSize: fontSize.micro, color: palette.accent, fontWeight: 600 }}>
          以下为新消息
        </T>
      </View>
      <View style={{ flex: 1, height: 1, backgroundColor: palette.line }} />
    </View>
  ) : null;

  let bubble;
  if (message.role === "system") {
    bubble = (
      <View style={{ width: "100%", alignItems: "center", paddingVertical: 2 }}>
        <View
          style={{
            maxWidth: "82%",
            backgroundColor: palette.redSoft,
            borderRadius: 8,
            paddingHorizontal: 10,
            paddingVertical: 6,
            gap: 4,
          }}
        >
          <Markdown text={text} color="#F3B0AA" size={fontSize.micro} />
          {expandControl}
        </View>
      </View>
    );
  } else if (message.role === "event") {
    bubble = (
      <View style={{ width: "100%", alignItems: "center", paddingVertical: 2 }}>
        <View
          style={{
            maxWidth: "88%",
            backgroundColor: palette.surface3,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 8,
            paddingHorizontal: 10,
            paddingVertical: 6,
            gap: 4,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="radio" size={11} color={palette.text3} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3, fontWeight: 600 }}>
              入站事件
            </T>
            <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>{timestamp}</Mono>
          </View>
          <Markdown text={text} color={palette.text2} size={fontSize.micro} />
          {expandControl}
        </View>
      </View>
    );
  } else if (message.role === "report") {
    bubble = (
      <View
        style={{
          width: "100%",
          flexDirection: "row",
          alignItems: "flex-start",
          gap: 8,
        }}
      >
        <BotAvatar size={28} />
        <View
          style={{
            flexShrink: 1,
            maxWidth: "84%",
            backgroundColor: palette.surface2,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: radius.md,
            padding: 10,
            gap: 5,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="list-checks" size={12} color={palette.accent} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.accent, fontWeight: 600 }}>
              Worker 汇报
            </T>
            {message.task_state ? (
              <Badge
                label={stateLabel(message.task_state)}
                color={stateTone(message.task_state)}
                background={palette.surface3}
              />
            ) : null}
            <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>{timestamp}</Mono>
          </View>
          <Markdown text={text} color={palette.text2} size={fontSize.caption} />
          {expandControl}
          {message.task_id ? (
            <Pressable
              label={`查看任务 ${message.task_id}`}
              onPress={() => props.onOpenTask(message.task_id!)}
              style={{ minHeight: 0, minWidth: 0, alignSelf: "flex-start" }}
            >
              <T style={{ fontSize: fontSize.micro, color: palette.accent }}>
                查看 Worker 任务 →
              </T>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  } else {
    bubble = (
      <View
        style={{
          width: "100%",
          flexDirection: "row",
          alignItems: "flex-start",
          justifyContent: user ? "flex-end" : "flex-start",
          gap: 8,
        }}
      >
        {user ? null : <BotAvatar size={28} />}
        <View
          style={{
            maxWidth: user ? "74%" : "80%",
            backgroundColor: user ? palette.accent : palette.surface2,
            borderWidth: user ? 0 : 1,
            borderColor: palette.line,
            borderRadius: 12,
            paddingHorizontal: 12,
            paddingVertical: 10,
            gap: 4,
          }}
        >
          <Markdown
            text={text}
            color={user ? palette.accentInk : palette.text}
            size={fontSize.body}
          />
          {expandControl}
          <Mono
            style={{
              fontSize: fontSize.micro,
              color: user ? palette.accentInk : palette.text3,
              opacity: 0.65,
            }}
          >
            {timestamp}
          </Mono>
        </View>
      </View>
    );
  }

  return (
    <View style={{ width: "100%", gap: 8 }}>
      {divider}
      {bubble}
    </View>
  );
}

function Inspector(props: {
  tasks: Task[];
  bot: Bot;
  onOpenTask: (taskId: string) => void;
  onClose: () => void;
}) {
  return (
    <View
      style={{
        width: 288,
        flexShrink: 0,
        borderLeftWidth: 1,
        borderLeftColor: palette.line,
        backgroundColor: palette.surface,
        padding: 14,
        gap: 12,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <T style={{ flex: 1, fontSize: fontSize.caption + 1, fontWeight: 600 }}>会话任务</T>
        <Badge label={String(props.tasks.length)} background={palette.surface3} />
        <Pressable
          role="button"
          label="收起任务面板"
          onPress={props.onClose}
          style={{ minHeight: 0, minWidth: 0, width: 24, height: 24, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="chevron-right" size={13} color={palette.text3} />
        </Pressable>
      </View>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 8, paddingBottom: 12 }}>
          {props.tasks.map((task) => (
            <Pressable
              label={`打开 ${task.title}`}
              onPress={() => props.onOpenTask(task.id)}
              style={{
                minHeight: 0,
                minWidth: 0,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: 9,
                padding: 10,
                gap: 5,
              }}
              hoverStyle={{ backgroundColor: palette.surface3 }}
            >
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <StatusDot color={stateTone(task.state)} size={6} />
                <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600 }} numberOfLines={2}>
                  {task.title}
                </T>
              </View>
              <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                <Badge
                  label={stateLabel(task.state)}
                  color={stateTone(task.state)}
                  background={palette.surface3}
                />
                <View style={{ flex: 1 }} />
                <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                  {formatAgo(task.created_at ?? "")}
                </Mono>
              </View>
            </Pressable>
          ))}
          {props.tasks.length === 0 ? (
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              派工后，这里会出现独立的 Worker 任务和状态。
            </T>
          ) : null}
          <View style={{ height: 1, backgroundColor: palette.line, marginVertical: 4 }} />
          <View style={{ gap: 6 }}>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600 }}>长期记忆</T>
            <View
              style={{
                backgroundColor: palette.blueSoft,
                borderRadius: 8,
                padding: 9,
                gap: 3,
              }}
            >
              <T style={{ fontSize: fontSize.micro, fontWeight: 600, color: palette.blue }}>
                Bot 自动维护
              </T>
              <T style={{ fontSize: fontSize.micro, color: palette.text2 }}>
                偏好、约束和决策会写入核心记忆，并在每轮对话中注入。
              </T>
            </View>
          </View>
          <View style={{ height: 1, backgroundColor: palette.line, marginVertical: 4 }} />
          <View style={{ gap: 5 }}>
            <T style={{ fontSize: fontSize.caption, fontWeight: 600 }}>Bot 资料</T>
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              只做规划、调度、分派与汇总，不挂载执行工具。
            </T>
            {props.bot.instructions.trim() ? (
              <T
                style={{ fontSize: fontSize.micro, color: palette.text3 }}
                numberOfLines={5}
              >
                {props.bot.instructions}
              </T>
            ) : null}
            <View
              style={{
                alignSelf: "flex-start",
                flexDirection: "row",
                alignItems: "center",
                gap: 5,
                paddingHorizontal: 7,
                paddingVertical: 4,
                borderRadius: 6,
                backgroundColor: palette.surface2,
                borderWidth: 1,
                borderColor: palette.line,
              }}
            >
              <StatusDot color={palette.blue} size={4} />
              <Mono style={{ fontSize: fontSize.micro, color: palette.text2 }}>
                {props.bot.model ?? "DeepSeek V4.1 Flash 1017"}
              </Mono>
            </View>
          </View>
        </View>
      </Scroll>
    </View>
  );
}

function CreateBotPanel(props: {
  name: string;
  instructions: string;
  busy: boolean;
  error: string | null;
  onName: (value: string) => void;
  onInstructions: (value: string) => void;
  onCreate: () => void;
  onCancel: () => void;
}) {
  return (
    <View style={{ flex: 1, alignItems: "center", paddingTop: 28 }}>
      <View
        style={{
          width: 560,
          backgroundColor: palette.surface,
          borderWidth: 1,
          borderColor: palette.line,
          borderRadius: radius.lg,
          padding: 20,
          gap: 14,
        }}
      >
        <View style={{ gap: 4 }}>
          <T style={{ fontSize: fontSize.screen, fontWeight: 600 }}>创建主 Agent</T>
          <T style={{ fontSize: fontSize.body, color: palette.text2 }}>
            Bot 只做规划、调度、分派和汇总，具体工作由它派出的 Worker 执行。
          </T>
        </View>
        <View style={{ gap: 6 }}>
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>名称</T>
          <Input
            testID="bot-name-input"
            value={props.name}
            onChange={(event) => props.onName(event.value.slice(0, 40))}
            placeholder="例如：首席助理"
            maxLength={40}
            accessibilityLabel="Bot 名称"
            style={{
              height: 38,
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: radius.md,
              color: palette.text,
              fontSize: fontSize.body,
              paddingHorizontal: 10,
              placeholderColor: palette.text3,
              caretColor: palette.accent,
            }}
          />
        </View>
        <View style={{ gap: 6 }}>
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>工作方式（可选）</T>
          <Input
            testID="bot-instructions-input"
            value={props.instructions}
            onChange={(event) => props.onInstructions(event.value.slice(0, 4000))}
            placeholder="例如：优先用中文汇报；派工前先确认目标；不要替我发外部消息。"
            multiline
            maxLength={4000}
            accessibilityLabel="Bot 工作方式"
            style={{
              minHeight: 110,
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: radius.md,
              color: palette.text,
              fontSize: fontSize.body,
              paddingHorizontal: 10,
              paddingVertical: 9,
              textAlignVertical: "top",
              placeholderColor: palette.text3,
              caretColor: palette.accent,
            }}
          />
        </View>
        <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
          <View style={{ flex: 1 }}>
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              Bot 只能派工、查进度、汇总和读写长期记忆，不能直接执行工具。
            </T>
          </View>
          <Button label="取消" kind="quiet" onPress={props.onCancel} />
          <Button
            testID="bot-create-submit"
            label={props.busy ? "正在创建…" : "创建 Bot"}
            kind="primary"
            icon="sparkles"
            onPress={props.onCreate}
            disabled={props.busy}
          />
        </View>
        {props.error ? <ErrorBanner message={props.error} /> : null}
      </View>
    </View>
  );
}

function bindingTarget(binding: BotBinding): string {
  if (binding.thread_id) return `线程 ${binding.thread_id}`;
  if (binding.channel_id) return `频道 ${binding.channel_id}`;
  return "工作区";
}

function BotSettingsPanel(props: {
  bot: Bot;
  bindings: BotBinding[];
  kind: "channel" | "thread";
  value: string;
  busy: boolean;
  deleteArmed: boolean;
  error: string | null;
  onKind: (kind: "channel" | "thread") => void;
  onValue: (value: string) => void;
  onBind: () => void;
  onUnbind: (bindingId: string) => void;
  onSetDefault: () => void;
  onDelete: () => void;
  onClose: () => void;
}) {
  const pill = (kind: "channel" | "thread", label: string) => {
    const active = props.kind === kind;
    return (
      <Pressable
        testID={`bot-binding-kind-${kind}`}
        role="tab"
        selected={active}
        label={label}
        onPress={() => props.onKind(kind)}
        style={{
          minHeight: 28,
          flex: 1,
          alignItems: "center",
          justifyContent: "center",
          borderRadius: 7,
          backgroundColor: active ? palette.accentSoft : palette.surface2,
          borderWidth: 1,
          borderColor: active ? "#4A3A1A" : palette.line,
        }}
      >
        <T
          style={{
            fontSize: fontSize.micro,
            fontWeight: 600,
            color: active ? palette.accent : palette.text2,
          }}
        >
          {label}
        </T>
      </Pressable>
    );
  };

  return (
    <View
      style={{
        width: 320,
        flexShrink: 0,
        borderLeftWidth: 1,
        borderLeftColor: palette.line,
        backgroundColor: palette.surface,
        padding: 14,
        gap: 12,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <T style={{ flex: 1, fontSize: fontSize.caption + 1, fontWeight: 600 }}>Bot 设置</T>
        <Pressable
          role="button"
          label="关闭 Bot 设置"
          onPress={props.onClose}
          style={{ minHeight: 0, minWidth: 0, width: 24, height: 24, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="x" size={13} color={palette.text3} />
        </Pressable>
      </View>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 14, paddingBottom: 12 }}>
          <View
            style={{
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              padding: 10,
              gap: 7,
            }}
          >
            <T style={{ fontSize: fontSize.caption, fontWeight: 600 }}>工作区默认</T>
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              没有命中频道或线程绑定的事件会交给默认 Bot。
            </T>
            {props.bot.is_default ? (
              <Badge label="当前默认" color={palette.accent} background={palette.accentSoft} />
            ) : (
              <Button label="设为默认" kind="secondary" onPress={props.onSetDefault} />
            )}
          </View>

          <View style={{ gap: 7 }}>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
              <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600 }}>入站绑定</T>
              <Badge label={String(props.bindings.length)} background={palette.surface3} />
            </View>
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              线程绑定优先于频道绑定；未绑定的入站事件走默认 Bot。
            </T>
            {props.bindings.map((binding) => (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  backgroundColor: palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: 8,
                  padding: 9,
                }}
              >
                <View style={{ flex: 1, gap: 2 }}>
                  <Mono style={{ fontSize: fontSize.micro, color: palette.text2 }} numberOfLines={1}>
                    {bindingTarget(binding)}
                  </Mono>
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {formatAgo(binding.created_at)}
                  </T>
                </View>
                <Pressable
                  role="button"
                  label={`解绑 ${bindingTarget(binding)}`}
                  onPress={() => props.onUnbind(binding.id)}
                  style={{
                    minHeight: 0,
                    minWidth: 0,
                    paddingHorizontal: 8,
                    paddingVertical: 4,
                    borderRadius: 6,
                    backgroundColor: palette.redSoft,
                  }}
                >
                  <T style={{ fontSize: fontSize.micro, color: "#F3B0AA" }}>解绑</T>
                </Pressable>
              </View>
            ))}
            {props.bindings.length === 0 ? (
              <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                还没有绑定。这个 Bot 只会收到发给它的聊天和默认路由事件。
              </T>
            ) : null}
          </View>

          <View
            style={{
              backgroundColor: palette.surface2,
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 9,
              padding: 10,
              gap: 8,
            }}
          >
            <T style={{ fontSize: fontSize.caption, fontWeight: 600 }}>新增绑定</T>
            <View style={{ flexDirection: "row", gap: 6 }}>
              {pill("thread", "线程")}
              {pill("channel", "频道")}
            </View>
            <Input
              testID="bot-binding-input"
              value={props.value}
              onChange={(event) => props.onValue(event.value.slice(0, 120))}
              placeholder={props.kind === "thread" ? "th_…" : "ch_…"}
              maxLength={120}
              accessibilityLabel={props.kind === "thread" ? "线程 ID" : "频道 ID"}
              style={{
                height: 34,
                backgroundColor: palette.surface,
                borderWidth: 1,
                borderColor: palette.line,
                borderRadius: radius.md,
                color: palette.text,
                fontSize: fontSize.caption,
                paddingHorizontal: 9,
                placeholderColor: palette.text3,
                caretColor: palette.accent,
              }}
            />
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              频道或线程必须已存在于当前工作区。
            </T>
            {props.error ? <ErrorBanner message={props.error} /> : null}
            <Button
              testID="bot-binding-submit"
              label={props.busy ? "正在保存…" : "绑定"}
              kind="primary"
              icon="link-2"
              onPress={props.onBind}
              disabled={props.busy}
            />
          </View>

          <View
            style={{
              gap: 7,
              paddingTop: 10,
              borderTopWidth: 1,
              borderTopColor: palette.line,
            }}
          >
            <T style={{ fontSize: fontSize.caption, fontWeight: 600, color: palette.red }}>
              删除 Bot
            </T>
            <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
              会一并删除会话记录和入站绑定；有运行中的 Worker 时无法删除。
            </T>
            <Button
              testID="bot-delete"
              label={props.deleteArmed ? "再次点击确认删除" : "删除 Bot"}
              kind="danger"
              icon="trash-2"
              onPress={props.onDelete}
              disabled={props.busy}
            />
          </View>
        </View>
      </Scroll>
    </View>
  );
}

function ThreadMenu(props: {
  threads: BotThreadSummary[];
  active: string | null;
  onSelect: (threadId: string | null) => void;
  onClose: () => void;
}) {
  return (
    <View
      style={{
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
        backgroundColor: palette.surface2,
        paddingHorizontal: 12,
        paddingVertical: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 6, paddingBottom: 6 }}>
        <T style={{ flex: 1, fontSize: fontSize.caption, fontWeight: 600 }}>切换会话</T>
        <Pressable
          role="button"
          label="收起会话切换"
          onPress={props.onClose}
          style={{ minHeight: 0, minWidth: 0, width: 22, height: 22, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="chevron-down" size={13} color={palette.text3} />
        </Pressable>
      </View>
      <Scroll style={{ maxHeight: 220 }}>
        <View style={{ gap: 3, paddingBottom: 2 }}>
          <Pressable
            testID="bot-thread-all"
            role="button"
            label="查看全部会话"
            onPress={() => props.onSelect(null)}
            style={{
              minHeight: 0,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 8,
              paddingVertical: 7,
              borderRadius: 7,
              backgroundColor: props.active === null ? palette.surface3 : "transparent",
            }}
            hoverStyle={{ backgroundColor: palette.surface3 }}
          >
            <Icon name="message-square" size={12} color={palette.text2} />
            <T style={{ flex: 1, fontSize: fontSize.caption }}>全部会话</T>
            {props.active === null ? <Icon name="check" size={12} color={palette.accent} /> : null}
          </Pressable>
          {props.threads.map((thread) => {
            const active = props.active === thread.thread_id;
            return (
              <Pressable
                testID={`bot-thread-${thread.thread_id}`}
                role="button"
                label={`查看线程 ${thread.thread_id}`}
                onPress={() => props.onSelect(thread.thread_id)}
                style={{
                  minHeight: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 8,
                  paddingVertical: 7,
                  borderRadius: 7,
                  backgroundColor: active ? palette.surface3 : "transparent",
                }}
                hoverStyle={{ backgroundColor: palette.surface3 }}
              >
                <Icon name="git-branch" size={12} color={active ? palette.accent : palette.text2} />
                <View style={{ flex: 1, gap: 1 }}>
                  <Mono style={{ fontSize: fontSize.micro, color: palette.text2 }} numberOfLines={1}>
                    {thread.thread_id}
                  </Mono>
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }} numberOfLines={1}>
                    {plainText(thread.preview)}
                  </T>
                </View>
                <View style={{ alignItems: "flex-end", gap: 1 }}>
                  <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {formatAgo(thread.last_at)}
                  </Mono>
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {`${thread.message_count} 条`}
                  </T>
                </View>
                {active ? <Icon name="check" size={12} color={palette.accent} /> : null}
              </Pressable>
            );
          })}
          {props.threads.length === 0 ? (
            <T style={{ fontSize: fontSize.micro, color: palette.text3, paddingHorizontal: 8, paddingVertical: 6 }}>
              还没有线程消息。入站事件被路由到某个线程后，会出现在这里。
            </T>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}

function SettingsChip(props: {
  icon: "cpu" | "brain" | "shield";
  label: string;
  testID: string;
  tone?: string;
  active: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      role="button"
      testID={props.testID}
      label={props.label}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        minWidth: 0,
        flexDirection: "row",
        alignItems: "center",
        gap: 5,
        paddingHorizontal: 8,
        paddingVertical: 4,
        borderRadius: 7,
        backgroundColor: props.active ? palette.surface3 : "transparent",
        borderWidth: 1,
        borderColor: props.active ? palette.lineStrong : palette.line,
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      <Icon name={props.icon} size={11} color={props.tone ?? palette.text2} />
      <T
        style={{
          maxWidth: 180,
          fontSize: fontSize.micro,
          color: props.tone ?? palette.text2,
        }}
        numberOfLines={1}
      >
        {props.label}
      </T>
      <Icon name="chevron-down" size={9} color={palette.text3} />
    </Pressable>
  );
}

function OptionRow(props: {
  label: string;
  detail?: string;
  selected: boolean;
  onPress: () => void;
}) {
  return (
    <Pressable
      role="button"
      label={props.label}
      onPress={props.onPress}
      style={{
        minHeight: 0,
        flexDirection: "row",
        alignItems: "center",
        gap: 8,
        paddingHorizontal: 9,
        paddingVertical: 7,
        borderRadius: 7,
        backgroundColor: props.selected ? palette.surface3 : "transparent",
      }}
      hoverStyle={{ backgroundColor: palette.surface3 }}
    >
      <View style={{ flex: 1, gap: 1 }}>
        <T style={{ fontSize: fontSize.caption, fontWeight: props.selected ? 600 : 400 }}>
          {props.label}
        </T>
        {props.detail ? (
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }} numberOfLines={2}>
            {props.detail}
          </T>
        ) : null}
      </View>
      {props.selected ? <Icon name="check" size={12} color={palette.accent} /> : null}
    </Pressable>
  );
}

/** Model, reasoning effort and approval preset for the selected bot.
 *
 * These live next to the composer (like other agent cockpits) instead of a
 * settings page: the user changes them while writing the next instruction.
 */
function BotControls(props: {
  bot: Bot | null;
  busy: boolean;
  picker: PickerKind | null;
  models: string[];
  onPicker: (picker: PickerKind | null) => void;
  onPatch: (patch: {
    model?: string;
    reasoning_effort?: string;
    approval_mode?: ApprovalMode;
  }) => void;
}) {
  if (!props.bot) return null;
  const bot = props.bot;
  const models = props.models;
  const modelLabel = bot.model?.trim() || "默认模型";
  const effort = bot.reasoning_effort ?? null;
  const approval = bot.approval_mode ?? "autonomous";
  const approvalTone =
    approval === "confirm"
      ? palette.accent
      : approval === "full_access"
        ? palette.green
        : palette.blue;
  return (
    <View style={{ gap: 6 }}>
      {props.picker ? (
        <View
          style={{
            backgroundColor: palette.surface,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: radius.md,
            padding: 6,
          }}
        >
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              paddingHorizontal: 6,
              paddingBottom: 4,
            }}
          >
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3 }}>
              {props.picker === "model"
                ? "选择模型"
                : props.picker === "effort"
                  ? "思考强度"
                  : "权限审批"}
            </T>
            <Pressable
              role="button"
              label="关闭选择"
              onPress={() => props.onPicker(null)}
              style={{ minHeight: 0, minWidth: 0, width: 20, height: 20, alignItems: "center", justifyContent: "center" }}
            >
              <Icon name="x" size={11} color={palette.text3} />
            </Pressable>
          </View>
          <Scroll style={{ maxHeight: 230 }}>
            <View style={{ gap: 1 }}>
              {props.picker === "model" ? (
                <View style={{ gap: 1 }}>
                  <OptionRow
                    label="跟随默认"
                    detail="使用 Bot 角色配置的模型"
                    selected={!bot.model}
                    onPress={() => props.onPatch({ model: "" })}
                  />
                  {["router", "worker", "utility", "judge"]
                    .filter((role) => !models.some((model) => model === role))
                    .map((role) => (
                      <OptionRow
                        label={`${role} 角色`}
                        detail="按配置解析到具体模型"
                        selected={bot.model === role}
                        onPress={() => props.onPatch({ model: role })}
                      />
                    ))}
                  {models.map((model) => (
                    <OptionRow
                      label={model}
                      selected={bot.model === model}
                      onPress={() => props.onPatch({ model })}
                    />
                  ))}
                  {!models.length ? (
                    <T style={{ fontSize: fontSize.micro, color: palette.text3, padding: 8 }}>
                      还没有发现已配置的 Provider 模型；可以先用角色或默认模型。
                    </T>
                  ) : null}
                </View>
              ) : props.picker === "effort" ? (
                EFFORT_OPTIONS.map((option) => (
                  <OptionRow
                    label={option.name}
                    detail={option.desc}
                    selected={(option.value === "default" && !effort) || option.value === effort}
                    onPress={() =>
                      props.onPatch({
                        reasoning_effort: option.value === "default" ? "" : option.value,
                      })
                    }
                  />
                ))
              ) : (
                APPROVAL_OPTIONS.map((option) => (
                  <OptionRow
                    label={option.name}
                    detail={option.desc}
                    selected={option.value === approval}
                    onPress={() => props.onPatch({ approval_mode: option.value })}
                  />
                ))
              )}
            </View>
          </Scroll>
        </View>
      ) : null}
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <SettingsChip
          icon="cpu"
          testID="bot-control-model"
          label={modelLabel}
          active={props.picker === "model"}
          onPress={() => props.onPicker(props.picker === "model" ? null : "model")}
        />
        <SettingsChip
          icon="brain"
          testID="bot-control-effort"
          label={`思考 ${effortLabel(effort)}`}
          active={props.picker === "effort"}
          onPress={() => props.onPicker(props.picker === "effort" ? null : "effort")}
        />
        <SettingsChip
          icon="shield"
          testID="bot-control-approval"
          label={approvalLabel(approval)}
          tone={approvalTone}
          active={props.picker === "approval"}
          onPress={() => props.onPicker(props.picker === "approval" ? null : "approval")}
        />
        {props.busy ? (
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>保存中…</T>
        ) : null}
      </View>
    </View>
  );
}

export function DesktopBotsScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const bots = signal<Bot[]>([]);
  const selected = signal<string | null>(null);
  const view = signal<BotGetResult | null>(null);
  const messages = signal<BotMessage[]>([]);
  const hasMore = signal(false);
  const loadingOlder = signal(false);
  const atBottom = signal(true);
  const expanded = signal<Set<string>>(new Set());
  const readMarkerId = signal<string | null>(null);
  const summaries = signal<Record<string, BotConversationSummary>>({});
  const picker = signal<PickerKind | null>(null);
  const availableModels = signal<string[]>([]);
  const settingsBusy = signal(false);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const composer = signal("");
  const sending = signal(false);
  const creating = signal(false);
  const filter = signal("");
  const inspectorOpen = signal(true);
  // New messages that arrived while the user is reading older history.
  const unread = signal(0);
  // Server-side unread count and read watermark, for the "jump to unread"
  // affordance; they follow polls and successful mark_read calls.
  const serverUnread = signal(0);
  const lastReadMark = signal<string | null>(null);
  const createName = signal("");
  const createInstructions = signal("");
  const createBusy = signal(false);
  const createError = signal<string | null>(null);
  const threadFilter = signal<string | null>(null);
  const threadMenuOpen = signal(false);
  const threads = signal<BotThreadSummary[]>([]);
  const settingsOpen = signal(false);
  const bindings = signal<BotBinding[]>([]);
  const bindingKind = signal<"channel" | "thread">("thread");
  const bindingValue = signal("");
  const bindingBusy = signal(false);
  const bindingError = signal<string | null>(null);
  const deleteArmed = signal(false);
  let inFlight = false;
  let lastBotsKey = "";
  let lastSummariesKey = "";
  let lastSnapshotKey = "";
  let lastMessagesKey = "";
  let lastThreadsBot = "";
  // Storage (the remembered bot and reading positions) is read once per mount.
  let storageRestored = false;
  let rememberedSelection = "";
  let positions: Record<string, ReadingPosition> = {};
  // Identity of the open conversation (`bot:thread`), so a slow response for
  // a conversation the user already left never touches the visible stream.
  let conversationKey = "";
  // Incremented on every conversation switch; older-page requests compare it.
  let loadEpoch = 0;
  let lastMarkedReadId = "";
  let markingRead = false;
  let lastLatestId = "";
  let historyScroll: ScrollHandle | undefined;
  // Scroll is native: offsets survive re-renders. These mirror the last scroll
  // event so prepending older pages can keep the visible message in place.
  let historyOffset = 0;
  let lastContentHeight = 0;
  let pendingPrepend: { offset: number; height: number } | null = null;
  // Row geometry by message id, so the reading position and jump targets can
  // be resolved without another layout pass.
  const rowRects = new Map<string, { y: number; height: number }>();
  // Row the transcript must scroll to once it is measured; used for restoring
  // a saved position and for explicit jumps. The delta is the pixel offset
  // into that row kept above the viewport.
  let pendingAnchorId: string | null = null;
  let pendingAnchorDelta = 0;
  // The position under the viewport right now, flushed to storage on pause.
  let currentPosition: ReadingPosition | null = null;
  let positionTimer: ReturnType<typeof setTimeout> | null = null;
  let jumpingUnread = false;

  /** Drop every per-conversation signal before loading another bot/thread. */
  function resetConversation() {
    // The open conversation is still the old one here: persist its position
    // before the key is cleared.
    flushPosition();
    messages.set([]);
    hasMore.set(false);
    loadingOlder.set(false);
    atBottom.set(true);
    unread.set(0);
    serverUnread.set(0);
    lastReadMark.set(null);
    expanded.set(new Set());
    readMarkerId.set(null);
    lastSnapshotKey = "";
    lastMessagesKey = "";
    lastMarkedReadId = "";
    lastLatestId = "";
    conversationKey = "";
    currentPosition = null;
    rowRects.clear();
    pendingAnchorId = null;
    pendingAnchorDelta = 0;
    pendingPrepend = null;
    view.set(null);
    picker.set(null);
  }

  /** Remember the open bot, so the next visit resumes there. */
  function rememberBot(botId: string) {
    if (botId === rememberedSelection) return;
    rememberedSelection = botId;
    void Storage.setItem(SELECTED_BOT_KEY, botId).catch(() => {
      // Remembering the open bot is a convenience; a failed write is harmless.
    });
  }

  /** The row under the viewport's top edge, with the offset into it. */
  function positionAt(offset: number): ReadingPosition | null {
    for (const message of messages()) {
      const rect = rowRects.get(message.id);
      // Wait for every row's geometry; a partial map would point at a row
      // that is not really at the top edge.
      if (!rect) return null;
      if (rect.y + rect.height > offset + 1) {
        return { id: message.id, delta: Math.max(0, offset - rect.y) };
      }
    }
    return null;
  }

  /** Write the current reading position after scrolling settles. */
  function savePositionSoon() {
    if (positionTimer) clearTimeout(positionTimer);
    positionTimer = setTimeout(flushPosition, POSITION_SAVE_MS);
  }

  /** Persist the open conversation's position now (switch, unmount). */
  function flushPosition() {
    if (positionTimer) {
      clearTimeout(positionTimer);
      positionTimer = null;
    }
    const key = conversationKey;
    const position = currentPosition;
    if (!key || !position) return;
    positions[key] = position;
    void Storage.setItem(POSITION_KEY, JSON.stringify(positions)).catch(() => {
      // The reading position is a convenience; a failed write is harmless.
    });
  }

  /** Scroll to a row, or wait for its layout when it was just loaded. */
  function jumpToRow(id: string, delta: number) {
    // An explicit jump wins over keeping the old viewport stable.
    pendingPrepend = null;
    const rect = rowRects.get(id);
    if (rect) {
      historyScroll?.scrollTo({ y: Math.max(0, rect.y + delta), animated: true });
      return;
    }
    pendingAnchorId = id;
    pendingAnchorDelta = delta;
  }

  function handleError(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    error.set(caught instanceof Error ? caught.message : String(caught));
  }

  /** Apply one bot.get response to the open conversation.
   *
   * The first page defines the stream; polling then merges the newest page
   * into whatever older pages the user loaded. Only arrays whose visible rows
   * changed are replaced, so Scroll keeps its offset.
   */
  function applySnapshot(snapshot: BotGetResult, initial: boolean) {
    const incoming = snapshot.messages ?? [];
    const merged = initial ? incoming : mergeLatest(messages(), incoming);
    const mergedKey = messagesKey(merged);
    if (initial) {
      hasMore.set(Boolean(snapshot.has_more));
      serverUnread.set(snapshot.unread ?? 0);
      lastReadMark.set(snapshot.last_read_message_id ?? null);
      // Capture where reading starts before the read mark advances. The
      // divider stays for this visit, like an IM "new messages" separator.
      let firstUnread: BotMessage | undefined;
      if ((snapshot.unread ?? 0) > 0) {
        const mark = snapshot.last_read_message_id ?? null;
        firstUnread = incoming.find(
          (message) => message.role !== "user" && (!mark || message.id > mark),
        );
      }
      readMarkerId.set(firstUnread?.id ?? null);
      // The saved reading position wins, read or unread: reopening returns
      // the transcript exactly where the user left it. Without one, unread
      // conversations still open at the first unread row, and a fully read
      // conversation opens at the newest one.
      const saved = positions[conversationKey];
      if (saved && merged.some((message) => message.id === saved.id)) {
        pendingAnchorId = saved.id;
        pendingAnchorDelta = saved.delta;
        atBottom.set(false);
        unread.set(0);
      } else if (firstUnread) {
        pendingAnchorId = firstUnread.id;
        pendingAnchorDelta = -12;
        atBottom.set(false);
        unread.set(0);
      }
      messages.set(merged);
      lastMessagesKey = mergedKey;
      if (pendingAnchorId === null) scheduleBottomAnchor();
    } else {
      // The watermark and unread count track the server even when polling
      // returns the same visible rows.
      serverUnread.set(snapshot.unread ?? 0);
      lastReadMark.set(snapshot.last_read_message_id ?? null);
      if (mergedKey !== lastMessagesKey) {
        messages.set(merged);
        lastMessagesKey = mergedKey;
        if (merged.length <= incoming.length) {
          hasMore.set(Boolean(snapshot.has_more));
        }
      }
    }
    const key = snapshotKey(snapshot, merged);
    if (initial || key !== lastSnapshotKey) {
      lastSnapshotKey = key;
      view.set({ ...snapshot, messages: merged });
    }
  }

  /** Re-apply the bottom anchor until the freshly loaded rows are measured. */
  function scheduleBottomAnchor() {
    atBottom.set(true);
    unread.set(0);
    const key = conversationKey;
    for (const delay of [0, 60, 200, 500]) {
      setTimeout(() => {
        if (conversationKey !== key || !atBottom()) return;
        historyScroll?.scrollTo({ y: 1_000_000, animated: false });
      }, delay);
    }
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!bots().length) loading.set(true);
    try {
      // On the first load the rail is still empty, so there is no selection
      // to lose while storage is read.
      if (!storageRestored) {
        storageRestored = true;
        const [botId, saved] = await Promise.all([rememberedBot(), storedPositions()]);
        rememberedSelection = botId ?? "";
        positions = saved;
      }
      const list = await props.rpc.call<BotListResult>("bot.list", {});
      const items = list.bots ?? [];
      const nextBotsKey = botListKey(items);
      if (nextBotsKey !== lastBotsKey) {
        lastBotsKey = nextBotsKey;
        bots.set(items);
      }
      const current = selected();
      const preferred = current || rememberedSelection || null;
      const fallback = items.find((bot) => bot.is_default) ?? items[0];
      const next = items.some((bot) => bot.id === preferred) ? preferred : fallback?.id ?? null;
      const conversations = list.conversations ?? [];
      const map: Record<string, BotConversationSummary> = {};
      for (const conversation of conversations) map[conversation.bot_id] = conversation;
      const summariesKey = conversations
        .map(
          (conversation) =>
            `${conversation.bot_id}:${conversation.unread ?? 0}:${conversation.last_message_at ?? ""}:${(conversation.preview ?? "").length}`,
        )
        .sort()
        .join("|");
      if (summariesKey !== lastSummariesKey) {
        lastSummariesKey = summariesKey;
        summaries.set(map);
      }
      if (next !== current) {
        selected.set(next);
        if (next) rememberBot(next);
        // Bindings and a thread filter belong to one bot; a fallback switch
        // must not show a stale slice of the previous conversation.
        resetConversation();
        threadFilter.set(null);
        threadMenuOpen.set(false);
        settingsOpen.set(false);
        threads.set([]);
        bindings.set([]);
      }
      if (next) {
        if (next !== lastThreadsBot) {
          lastThreadsBot = next;
          void loadThreads(next);
        }
        const thread = threadFilter();
        const key = conversationKeyFor(next, thread);
        const initial = key !== conversationKey;
        if (initial) {
          conversationKey = key;
          loadEpoch += 1;
        }
        const params: Record<string, unknown> = { bot_id: next, limit: PAGE_SIZE };
        if (thread) params.thread_id = thread;
        let snapshot = await props.rpc.call<BotGetResult>("bot.get", params);
        // A saved position can sit above the newest page. Page back until it
        // is loaded (bounded) so the transcript can still open there.
        const saved = initial ? positions[key] : undefined;
        if (
          saved &&
          selected() === next &&
          conversationKey === key &&
          !(snapshot.messages ?? []).some((message) => message.id === saved.id)
        ) {
          let loaded = snapshot.messages ?? [];
          let more = Boolean(snapshot.has_more);
          for (let page = 0; page < POSITION_RESTORE_PAGES && more; page += 1) {
            const oldest = loaded[0]?.id;
            if (!oldest) break;
            const olderParams: Record<string, unknown> = {
              bot_id: next,
              before: oldest,
              limit: PAGE_SIZE,
            };
            if (thread) olderParams.thread_id = thread;
            const older = await props.rpc.call<BotGetResult>("bot.get", olderParams);
            if (selected() !== next || conversationKey !== key) return;
            loaded = mergeOlder(older.messages ?? [], loaded);
            more = Boolean(older.has_more);
            if (loaded.some((message) => message.id === saved.id)) break;
          }
          snapshot = { ...snapshot, messages: loaded, has_more: more };
        }
        if (selected() === next && conversationKey === key) {
          applySnapshot(snapshot, initial);
        }
      } else if (view() !== null) {
        resetConversation();
      }
      error.set(null);
    } catch (caught) {
      handleError(caught);
    } finally {
      inFlight = false;
      loading.set(false);
    }
  }

  /** Page one older slice in when the list approaches the top. */
  async function loadOlder() {
    const botId = selected();
    const current = messages();
    if (!botId || loadingOlder() || !hasMore() || !current.length) return;
    loadingOlder.set(true);
    const epoch = loadEpoch;
    try {
      const params: Record<string, unknown> = {
        bot_id: botId,
        before: current[0].id,
        limit: PAGE_SIZE,
      };
      const thread = threadFilter();
      if (thread) params.thread_id = thread;
      const page = await props.rpc.call<BotGetResult>("bot.get", params);
      if (epoch !== loadEpoch || selected() !== botId) return;
      const merged = mergeOlder(page.messages ?? [], messages());
      // Older rows are inserted above the viewport; remember where we were so
      // the first visible message stays put after the content grows.
      pendingPrepend = { offset: historyOffset, height: lastContentHeight };
      messages.set(merged);
      lastMessagesKey = messagesKey(merged);
      hasMore.set(Boolean(page.has_more));
      const snapshot = view();
      if (snapshot) {
        view.set({ ...snapshot, messages: merged, has_more: Boolean(page.has_more) });
      }
    } catch (caught) {
      handleError(caught);
    } finally {
      loadingOlder.set(false);
    }
  }

  /** Persist model / effort / approval changes from the composer chips. */
  async function patchBot(patch: {
    model?: string;
    reasoning_effort?: string;
    approval_mode?: ApprovalMode;
  }) {
    const botId = selected();
    if (!botId || settingsBusy()) return;
    settingsBusy.set(true);
    picker.set(null);
    try {
      const result = await props.rpc.call<BotUpdateResult>("bot.update", {
        bot_id: botId,
        ...patch,
      });
      const snapshot = view();
      if (snapshot && snapshot.bot.id === result.bot.id) {
        view.set({ ...snapshot, bot: result.bot });
      }
      bots.set(bots().map((bot) => (bot.id === result.bot.id ? result.bot : bot)));
      lastBotsKey = botListKey(bots());
      lastSnapshotKey = "";
    } catch (caught) {
      handleError(caught);
    } finally {
      settingsBusy.set(false);
    }
  }

  /** Discover configured provider models the first time the picker opens. */
  async function loadModels() {
    if (availableModels().length) return;
    try {
      const result = await props.rpc.call<{ settings: Record<string, unknown> }>(
        "settings.get",
        {},
      );
      const settings = result.settings ?? {};
      const found = new Set<string>();
      const collect = (provider: unknown) => {
        if (!provider || typeof provider !== "object") return;
        const value = provider as Record<string, unknown>;
        const providerId = typeof value.id === "string" ? value.id.trim() : "";
        const push = (modelId: unknown) => {
          if (typeof modelId !== "string" || !modelId.trim()) return;
          // A provider-qualified reference is unambiguous when two providers
          // expose the same model id.
          found.add(providerId ? `${providerId}/${modelId.trim()}` : modelId.trim());
        };
        for (const model of Array.isArray(value.models) ? value.models : []) {
          const id =
            typeof model === "string"
              ? model
              : model && typeof model === "object"
                ? (model as Record<string, unknown>).id
                : null;
          push(id);
        }
        push(value.model);
      };
      for (const provider of Array.isArray(settings.providers) ? settings.providers : []) {
        collect(provider);
      }
      collect(settings.provider_config);
      for (const model of Array.isArray(settings.models) ? settings.models : []) {
        const id =
          typeof model === "string"
            ? model
            : model && typeof model === "object"
              ? (model as Record<string, unknown>).id
              : null;
        if (typeof id === "string" && id.trim()) found.add(id);
      }
      const current = view()?.bot.model;
      if (current) found.add(current);
      availableModels.set([...found]);
    } catch {
      // Settings discovery is optional; the role presets remain usable.
    }
  }

  usePolling(load, 2_500);

  /** Refresh the conversation switcher without touching the open transcript. */
  async function loadThreads(botId: string) {
    try {
      const result = await props.rpc.call<BotThreadsResult>("bot.threads", { bot_id: botId });
      if (selected() === botId) threads.set(result.threads ?? []);
    } catch (caught) {
      handleError(caught);
    }
  }

  /** Refresh the binding list shown in the settings panel. */
  async function loadBindings(botId: string) {
    try {
      const result = await props.rpc.call<BotBindingsResult>("bot.bindings.list", {
        bot_id: botId,
      });
      if (selected() === botId) bindings.set(result.bindings ?? []);
    } catch (caught) {
      handleError(caught);
    }
  }

  async function openSettings() {
    const botId = selected();
    if (!botId) return;
    threadMenuOpen.set(false);
    settingsOpen.set(true);
    bindingError.set(null);
    deleteArmed.set(false);
    await loadBindings(botId);
  }

  async function toggleThreadMenu() {
    const botId = selected();
    if (!botId) return;
    settingsOpen.set(false);
    threadMenuOpen.set(!threadMenuOpen());
    if (threadMenuOpen()) await loadThreads(botId);
  }

  function selectThread(threadId: string | null) {
    threadMenuOpen.set(false);
    resetConversation();
    threadFilter.set(threadId);
    void load();
  }

  async function setDefaultBot() {
    const botId = selected();
    if (!botId || bindingBusy()) return;
    bindingBusy.set(true);
    bindingError.set(null);
    try {
      await props.rpc.call("bot.set_default", { bot_id: botId });
      await load();
      await loadBindings(botId);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      bindingError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      bindingBusy.set(false);
    }
  }

  async function bindValue() {
    const botId = selected();
    const value = bindingValue().trim();
    if (!botId || bindingBusy()) return;
    if (!value) {
      bindingError.set(bindingKind() === "thread" ? "请填写线程 ID。" : "请填写频道 ID。");
      return;
    }
    bindingBusy.set(true);
    bindingError.set(null);
    try {
      const params: Record<string, unknown> = { bot_id: botId };
      if (bindingKind() === "thread") params.thread_id = value;
      else params.channel_id = value;
      await props.rpc.call("bot.bind", params);
      bindingValue.set("");
      await loadBindings(botId);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      bindingError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      bindingBusy.set(false);
    }
  }

  async function deleteCurrentBot() {
    const botId = selected();
    if (!botId || bindingBusy()) return;
    // Two taps: the first arms the destructive action, the second applies it.
    if (!deleteArmed()) {
      deleteArmed.set(true);
      return;
    }
    bindingBusy.set(true);
    bindingError.set(null);
    try {
      await props.rpc.call("bot.delete", { bot_id: botId, confirm: true });
      settingsOpen.set(false);
      deleteArmed.set(false);
      threadFilter.set(null);
      threadMenuOpen.set(false);
      threads.set([]);
      bindings.set([]);
      selected.set(null);
      resetConversation();
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      bindingError.set(caught instanceof Error ? caught.message : String(caught));
      deleteArmed.set(false);
    } finally {
      bindingBusy.set(false);
    }
  }

  async function unbindBinding(bindingId: string) {
    const botId = selected();
    if (!botId || bindingBusy()) return;
    bindingBusy.set(true);
    bindingError.set(null);
    try {
      await props.rpc.call("bot.unbind", { binding_id: bindingId });
      await loadBindings(botId);
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      bindingError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      bindingBusy.set(false);
    }
  }

  function scrollToBottom(animated: boolean) {
    atBottom.set(true);
    unread.set(0);
    historyScroll?.scrollTo({ y: 1_000_000, animated });
    // The content height settles after the first layout pass (wrapping,
    // images); re-apply unless the user has already scrolled away.
    for (const delay of [60, 240]) {
      setTimeout(() => {
        if (atBottom()) {
          historyScroll?.scrollTo({ y: 1_000_000, animated: false });
        }
      }, delay);
    }
  }

  // Count arrivals while the user is reading older history. Scroll keeps its
  // offset, so this only drives the affordance.
  effect(() => {
    const list = messages();
    const last = list.length ? list[list.length - 1].id : "";
    if (!last) return;
    const previous = lastLatestId;
    lastLatestId = last;
    if (!previous || last === previous) return;
    if (atBottom()) {
      scrollToBottom(false);
      return;
    }
    const added = list.filter(
      (message) => message.id > previous && message.role !== "user",
    ).length;
    if (added > 0) unread.set(unread() + added);
  });

  function toggleExpanded(id: string) {
    const next = new Set(expanded());
    const opening = !next.has(id);
    if (opening) next.add(id);
    else next.delete(id);
    expanded.set(next);
    // Expanding at the bottom grows the bubble downward; follow it so the
    // newly revealed lines are actually visible.
    if (opening && atBottom()) {
      for (const delay of [0, 60, 200]) {
        setTimeout(() => {
          if (atBottom()) {
            historyScroll?.scrollTo({ y: 1_000_000, animated: false });
          }
        }, delay);
      }
    }
  }

  // Advance the durable read mark only while the newest row is visible. The
  // rail badge for this bot clears, while the in-stream divider stays put.
  function markReadIfNeeded() {
    const latest = messages()[messages().length - 1];
    if (!latest || !atBottom()) return;
    if (latest.id === lastMarkedReadId || markingRead) return;
    const botId = selected();
    if (!botId) return;
    markingRead = true;
    const marked = latest.id;
    void props.rpc
      .call<BotMarkReadResult>("bot.mark_read", { bot_id: botId, message_id: marked })
      .then((result) => {
        lastMarkedReadId = marked;
        lastReadMark.set(result.last_read_message_id ?? marked);
        serverUnread.set(result.unread);
        const map = { ...summaries() };
        const summary = map[botId];
        if (summary) map[botId] = { ...summary, unread: result.unread };
        summaries.set(map);
      })
      .catch(() => {
        // A failed mark retries on the next visible arrival.
      })
      .finally(() => {
        markingRead = false;
      });
  }

  /** Scroll to the oldest unread row, paging back when it predates the
   *  loaded history. */
  async function jumpToOldestUnread() {
    if (jumpingUnread) return;
    const botId = selected();
    if (!botId) return;
    const mark = lastReadMark();
    const firstUnread = (list: BotMessage[]) =>
      list.find((message) => message.role !== "user" && (!mark || message.id > mark));
    let target = firstUnread(messages());
    if (!target) {
      jumpingUnread = true;
      try {
        const epoch = loadEpoch;
        for (let page = 0; page < UNREAD_JUMP_PAGES && hasMore(); page += 1) {
          const loaded = messages().length;
          await loadOlder();
          if (epoch !== loadEpoch || selected() !== botId) return;
          target = firstUnread(messages());
          if (target || messages().length === loaded) break;
        }
      } finally {
        jumpingUnread = false;
      }
    }
    if (target) jumpToRow(target.id, -12);
  }

  effect(() => {
    const latest = messages()[messages().length - 1];
    if (latest && atBottom()) markReadIfNeeded();
  });

  // A tab switch unmounts the screen: persist the position without waiting
  // for the scroll debounce.
  effect(() => {
    return () => flushPosition();
  });

  async function createBot() {
    const name = createName().trim();
    if (!name || createBusy()) {
      createError.set("请先给 Bot 起一个名字。");
      return;
    }
    createBusy.set(true);
    createError.set(null);
    try {
      const result = await props.rpc.call<BotCreateResult>("bot.create", {
        name,
        instructions: createInstructions().trim(),
      });
      creating.set(false);
      createName.set("");
      createInstructions.set("");
      selected.set(result.bot.id);
      rememberBot(result.bot.id);
      threadFilter.set(null);
      threadMenuOpen.set(false);
      settingsOpen.set(false);
      threads.set([]);
      bindings.set([]);
      resetConversation();
      await load();
    } catch (caught) {
      if (caught instanceof RpcError && caught.authRequired) {
        props.onAuthRequired();
        return;
      }
      createError.set(caught instanceof Error ? caught.message : String(caught));
    } finally {
      createBusy.set(false);
    }
  }

  async function send() {
    const botId = selected();
    const text = composer().trim();
    if (!botId || !text || sending() || threadFilter()) return;
    sending.set(true);
    error.set(null);
    try {
      await props.rpc.call<BotMessageResult>("bot.message", { bot_id: botId, content: text });
      composer.set("");
      await load();
      void loadThreads(botId);
      scrollToBottom(true);
    } catch (caught) {
      handleError(caught);
    } finally {
      sending.set(false);
    }
  }

  const snapshot = () => view();
  const currentBot = () =>
    view()?.bot ?? bots().find((item) => item.id === selected()) ?? null;
  // IM ordering: newest conversation activity first, then creation order for
  // agents that never spoke.
  const visibleBots = () => {
    const query = filter().trim().toLowerCase();
    const map = summaries();
    const sorted = [...bots()].sort((left, right) => {
      const leftAt = map[left.id]?.last_message_at ?? "";
      const rightAt = map[right.id]?.last_message_at ?? "";
      if (leftAt === rightAt) return left.created_at.localeCompare(right.created_at);
      return rightAt.localeCompare(leftAt);
    });
    if (!query) return sorted;
    return sorted.filter((bot) => bot.name.toLowerCase().includes(query));
  };
  const workerCount = () => snapshot()?.tasks.length ?? 0;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <ConversationRail
        bots={visibleBots()}
        selected={selected()}
        filter={filter()}
        summaries={summaries()}
        onFilter={filter.set}
        onSelect={(id) => {
          creating.set(false);
          selected.set(id);
          rememberBot(id);
          resetConversation();
          threadFilter.set(null);
          threadMenuOpen.set(false);
          settingsOpen.set(false);
          threads.set([]);
          bindings.set([]);
          bindingError.set(null);
          bindingValue.set("");
          deleteArmed.set(false);
          void load();
        }}
        onCreate={() => {
          creating.set(true);
          createError.set(null);
        }}
      />
      <View style={{ flex: 1, minWidth: 0, backgroundColor: palette.bg }}>
        {creating() ? (
          <CreateBotPanel
            name={createName()}
            instructions={createInstructions()}
            busy={createBusy()}
            error={createError()}
            onName={createName.set}
            onInstructions={createInstructions.set}
            onCreate={createBot}
            onCancel={() => creating.set(false)}
          />
        ) : !currentBot() ? (
          <View style={{ flex: 1, alignItems: "center", justifyContent: "center" }}>
            {loading() ? (
              <T style={{ fontSize: fontSize.body, color: palette.text2 }}>正在加载 Bot…</T>
            ) : (
              <EmptyState
                icon="message-square"
                title="还没有主 Agent"
                detail="创建一个 Bot，让它替你规划、派工并汇总 Worker 的汇报。"
                action={
                  <Button
                    label="新建 Bot"
                    kind="primary"
                    icon="plus"
                    onPress={() => creating.set(true)}
                  />
                }
              />
            )}
          </View>
        ) : (
          <View style={{ flex: 1, minHeight: 0 }}>
            <View
              style={{
                height: 64,
                flexDirection: "row",
                alignItems: "center",
                gap: 10,
                paddingHorizontal: 20,
                borderBottomWidth: 1,
                borderBottomColor: palette.line,
              }}
            >
              <BotAvatar size={36} />
              <View style={{ flex: 1, gap: 2 }}>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <T style={{ fontSize: fontSize.subtitle, fontWeight: 600 }}>
                    {currentBot()?.name ?? ""}
                  </T>
                  {currentBot()?.is_default ? (
                    <Badge
                      label="默认"
                      color={palette.accent}
                      background={palette.surface3}
                    />
                  ) : null}
                </View>
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <StatusDot color={palette.green} size={5} />
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {snapshot()?.thinking || sending()
                      ? "主 Agent · 正在规划…"
                      : "主 Agent · 在线 · 只规划与汇总"}
                  </T>
                </View>
              </View>
              {Math.max(serverUnread(), unread()) > 0 ? (
                <Pressable
                  testID="bot-jump-unread"
                  role="button"
                  label={`跳到最老未读消息，${Math.max(serverUnread(), unread())} 条未读`}
                  onPress={() => void jumpToOldestUnread()}
                  style={{
                    minHeight: 0,
                    minWidth: 0,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 6,
                    paddingHorizontal: 8,
                    paddingVertical: 5,
                    borderRadius: 7,
                    backgroundColor: palette.accentSoft,
                    borderWidth: 1,
                    borderColor: "#4A3A1A",
                  }}
                >
                  <Icon name="arrow-up" size={13} color={palette.accent} />
                  <T style={{ fontSize: fontSize.micro, color: palette.accent }}>
                    {`未读 ${Math.max(serverUnread(), unread()) > 99 ? "99+" : Math.max(serverUnread(), unread())}`}
                  </T>
                </Pressable>
              ) : null}
              <Pressable
                testID="bot-thread-menu-toggle"
                role="button"
                label="切换会话线程"
                onPress={() => void toggleThreadMenu()}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 8,
                  paddingVertical: 5,
                  borderRadius: 7,
                  backgroundColor: threadMenuOpen() ? palette.surface3 : palette.surface2,
                  borderWidth: 1,
                  borderColor: threadFilter() ? "#4A3A1A" : palette.line,
                }}
              >
                <Icon
                  name="git-branch"
                  size={13}
                  color={threadFilter() ? palette.accent : palette.text2}
                />
                <T
                  style={{
                    fontSize: fontSize.micro,
                    color: threadFilter() ? palette.accent : palette.text2,
                  }}
                >
                  {threadFilter() ? "线程视图" : "全部会话"}
                </T>
                <Icon name="chevron-down" size={11} color={palette.text3} />
              </Pressable>
              <Pressable
                testID="bot-settings-toggle"
                role="button"
                label={settingsOpen() ? "收起 Bot 设置" : "打开 Bot 设置"}
                onPress={() => {
                  if (settingsOpen()) {
                    settingsOpen.set(false);
                    deleteArmed.set(false);
                  } else {
                    void openSettings();
                  }
                }}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 8,
                  paddingVertical: 5,
                  borderRadius: 7,
                  backgroundColor: settingsOpen() ? palette.surface3 : palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                }}
              >
                <Icon name="link-2" size={13} color={palette.accent} />
                <T style={{ fontSize: fontSize.micro, color: palette.text2 }}>绑定</T>
              </Pressable>
              <Pressable
                role="button"
                label={inspectorOpen() ? "收起会话任务" : "打开会话任务"}
                onPress={() => inspectorOpen.set(!inspectorOpen())}
                style={{
                  minHeight: 0,
                  minWidth: 0,
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 8,
                  paddingVertical: 5,
                  borderRadius: 7,
                  backgroundColor: inspectorOpen() ? palette.surface3 : palette.surface2,
                  borderWidth: 1,
                  borderColor: palette.line,
                }}
              >
                <Icon name="list-checks" size={13} color={palette.accent} />
                <T style={{ fontSize: fontSize.micro, color: palette.text2 }}>
                  {`任务 ${workerCount()}`}
                </T>
              </Pressable>
            </View>
            {threadMenuOpen() ? (
              <ThreadMenu
                threads={threads()}
                active={threadFilter()}
                onSelect={selectThread}
                onClose={() => threadMenuOpen.set(false)}
              />
            ) : null}
            {threadFilter() ? (
              <View
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 8,
                  paddingHorizontal: 20,
                  paddingVertical: 7,
                  backgroundColor: palette.accentSoft,
                }}
              >
                <Icon name="git-branch" size={12} color={palette.accent} />
                <Mono
                  style={{ flex: 1, fontSize: fontSize.micro, color: palette.text2 }}
                  numberOfLines={1}
                >
                  {threadFilter()}
                </Mono>
                <Pressable
                  role="button"
                  label="返回全部会话"
                  onPress={() => selectThread(null)}
                  style={{
                    minHeight: 0,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 4,
                    paddingHorizontal: 8,
                    paddingVertical: 3,
                    borderRadius: 6,
                    backgroundColor: palette.surface3,
                  }}
                >
                  <Icon name="arrow-left" size={10} color={palette.accent} />
                  <T style={{ fontSize: fontSize.micro, color: palette.accent }}>全部会话</T>
                </Pressable>
              </View>
            ) : null}
            <Scroll
              testID="bot-message-list"
              ref={(node: ScrollHandle) => {
                historyScroll = node;
              }}
              scrollEventThrottle={100}
              onScroll={(event: ScrollProgress) => {
                historyOffset = event.offset.y;
                const bottom =
                  event.offset.y + event.size.height >= event.contentSize.height - 32;
                if (bottom !== atBottom()) atBottom.set(bottom);
                if (bottom) {
                  if (unread() > 0) unread.set(0);
                  markReadIfNeeded();
                }
                // Track the row at the viewport's top edge: it is the position
                // restored on the next visit, whether it is read or not.
                const position = positionAt(event.offset.y);
                if (position) {
                  currentPosition = position;
                  savePositionSoon();
                }
                // Near the top: page in the previous slice. The loading flag
                // makes repeated scroll events harmless.
                if (event.offset.y < 120) void loadOlder();
              }}
              style={{ flex: 1 }}
            >
              <View
                onLayout={(event: { bounds: { size: { height: number } } }) => {
                  const height = event.bounds.size.height;
                  // Prepending older messages grows the content above the
                  // viewport; shift the offset by exactly that amount.
                  if (pendingPrepend) {
                    const delta = height - pendingPrepend.height;
                    if (delta > 0) {
                      historyScroll?.scrollTo({
                        y: pendingPrepend.offset + delta,
                        animated: false,
                      });
                    }
                    pendingPrepend = null;
                  }
                  lastContentHeight = height;
                }}
                style={{
                  paddingHorizontal: 24,
                  paddingTop: 14,
                  // Extra tail room keeps the newest bubble clear of the
                  // composer while the scroll view settles its content size.
                  paddingBottom: 72,
                  gap: 12,
                }}
              >
                <View
                  style={{
                    alignItems: "center",
                    justifyContent: "center",
                    paddingVertical: 4,
                  }}
                >
                  <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    {loadingOlder()
                      ? "正在加载更早消息…"
                      : hasMore()
                        ? "向上滚动加载更早消息"
                        : "已到会话开头"}
                  </Mono>
                </View>
                {messages().map((message) => (
                  <View
                    testID={`bot-message-${message.id}`}
                    onLayout={(event: {
                      bounds: { origin: { y: number }; size: { height: number } };
                    }) => {
                      const y = event.bounds.origin.y;
                      rowRects.set(message.id, {
                        y,
                        height: event.bounds.size.height,
                      });
                      // A pending restore/jump anchors here once measured.
                      if (pendingAnchorId !== message.id) return;
                      pendingAnchorId = null;
                      // A saved offset comes from a previous layout; keep the
                      // row itself visible even if its height changed.
                      const delta = Math.max(
                        0,
                        Math.min(pendingAnchorDelta, event.bounds.size.height - 1),
                      );
                      historyScroll?.scrollTo({
                        y: Math.max(0, y + delta),
                        animated: false,
                      });
                      pendingAnchorDelta = 0;
                    }}
                    style={{ width: "100%", gap: 8 }}
                  >
                    {expanded().has(message.id) ? (
                      <MessageBubble
                        message={message}
                        expanded
                        showUnreadDivider={readMarkerId() === message.id}
                        onToggleExpand={() => toggleExpanded(message.id)}
                        onOpenTask={props.onOpenTask}
                      />
                    ) : (
                      <MessageBubble
                        message={message}
                        expanded={false}
                        showUnreadDivider={readMarkerId() === message.id}
                        onToggleExpand={() => toggleExpanded(message.id)}
                        onOpenTask={props.onOpenTask}
                      />
                    )}
                  </View>
                ))}
                {snapshot()?.thinking || sending() ? (
                  <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
                    <BotAvatar size={28} />
                    <View
                      style={{
                        flexDirection: "row",
                        alignItems: "center",
                        gap: 8,
                        paddingHorizontal: 12,
                        paddingVertical: 9,
                        borderRadius: 12,
                        backgroundColor: palette.surface2,
                        borderWidth: 1,
                        borderColor: palette.line,
                      }}
                    >
                      <StatusDot color={palette.accent} size={5} />
                      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                        {currentBot()?.name ?? "主 Agent"}正在输入…
                      </T>
                    </View>
                  </View>
                ) : null}
              </View>
            </Scroll>
            {unread() > 0 ? (
              <View style={{ height: 30, alignItems: "center", justifyContent: "center" }}>
                <Pressable
                  role="button"
                  label={`${unread()} 条新消息`}
                  onPress={() => scrollToBottom(true)}
                  style={{
                    minHeight: 24,
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 5,
                    paddingHorizontal: 10,
                    borderRadius: 12,
                    backgroundColor: palette.accentSoft,
                    borderWidth: 1,
                    borderColor: "#4A3A1A",
                  }}
                >
                  <Icon name="chevron-down" size={11} color={palette.accent} />
                  <T style={{ fontSize: fontSize.micro, color: palette.accent }}>
                    {`${unread()} 条新消息`}
                  </T>
                </Pressable>
              </View>
            ) : null}
            {error() ? (
              <View style={{ paddingHorizontal: 20, paddingBottom: 4 }}>
                <ErrorBanner message={error()!} />
              </View>
            ) : null}
            {threadFilter() ? (
              <View
                style={{
                  borderTopWidth: 1,
                  borderTopColor: palette.line,
                  paddingHorizontal: 20,
                  paddingVertical: 12,
                  gap: 4,
                }}
              >
                <T style={{ fontSize: fontSize.micro, color: palette.text2 }}>
                  正在查看这一线程的历史；回复会进入 Bot 主会话。
                </T>
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                  需要继续对话时，先切回全部会话。
                </T>
              </View>
            ) : (
            <View
              style={{
                borderTopWidth: 1,
                borderTopColor: palette.line,
                paddingHorizontal: 20,
                paddingTop: 11,
                paddingBottom: 9,
                gap: 6,
              }}
            >
              <BotControls
                bot={currentBot()}
                busy={settingsBusy()}
                picker={picker()}
                models={availableModels()}
                onPicker={(next) => {
                  picker.set(next);
                  if (next === "model") void loadModels();
                }}
                onPatch={(patch) => void patchBot(patch)}
              />
              <View style={{ flexDirection: "row", alignItems: "flex-end", gap: 9 }}>
                <View
                  style={{
                    flex: 1,
                    minHeight: 44,
                    maxHeight: 120,
                    flexDirection: "row",
                    alignItems: "flex-end",
                    gap: 8,
                    paddingHorizontal: 12,
                    paddingVertical: 6,
                    backgroundColor: palette.surface2,
                    borderWidth: 1,
                    borderColor: palette.line,
                    borderRadius: 12,
                  }}
                >
                  <Icon name="plus" size={15} color={palette.text3} />
                  <Input
                    testID="bot-composer"
                    value={composer()}
                    onChange={(event) => composer.set(event.value.slice(0, 8000))}
                    placeholder={`给 ${currentBot()?.name ?? "Bot"} 发消息…`}
                    multiline
                    maxLength={8000}
                    accessibilityLabel="发给 Bot"
                    style={{
                      flex: 1,
                      minHeight: 30,
                      maxHeight: 104,
                      backgroundColor: "transparent",
                      color: palette.text,
                      fontSize: fontSize.body,
                      paddingHorizontal: 0,
                      paddingVertical: 4,
                      textAlignVertical: "top",
                      placeholderColor: palette.text3,
                      caretColor: palette.accent,
                    }}
                  />
                  <Icon name="paperclip" size={14} color={palette.text3} />
                </View>
                <Pressable
                  testID="bot-send"
                  role="button"
                  label={sending() ? "发送中" : "发送"}
                  onPress={send}
                  disabled={sending() || !composer().trim()}
                  style={{
                    minHeight: 0,
                    minWidth: 0,
                    width: 36,
                    height: 36,
                    borderRadius: 18,
                    alignItems: "center",
                    justifyContent: "center",
                    backgroundColor: palette.accent,
                    opacity: sending() || !composer().trim() ? 0.45 : 1,
                  }}
                >
                  <Icon name="send" size={15} color={palette.accentInk} />
                </Pressable>
              </View>
              <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                Bot 负责规划派工 · 支持 Markdown · 长消息可展开
              </T>
            </View>
            )}
          </View>
        )}
      </View>
      {!creating() && currentBot() && settingsOpen() ? (
        <BotSettingsPanel
          bot={currentBot()!}
          bindings={bindings()}
          kind={bindingKind()}
          value={bindingValue()}
          busy={bindingBusy()}
          deleteArmed={deleteArmed()}
          error={bindingError()}
          onKind={(kind) => {
            bindingKind.set(kind);
            bindingError.set(null);
          }}
          onValue={bindingValue.set}
          onBind={() => void bindValue()}
          onUnbind={(bindingId) => void unbindBinding(bindingId)}
          onSetDefault={() => void setDefaultBot()}
          onDelete={() => void deleteCurrentBot()}
          onClose={() => {
            settingsOpen.set(false);
            deleteArmed.set(false);
          }}
        />
      ) : !creating() && currentBot() && inspectorOpen() ? (
        <Inspector
          tasks={snapshot()?.tasks ?? []}
          bot={currentBot()!}
          onOpenTask={props.onOpenTask}
          onClose={() => inspectorOpen.set(false)}
        />
      ) : null}
    </View>
  );
}
