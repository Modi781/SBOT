// Bot chat cockpit: an IM-style conversation list, one chronological message
// stream and an optional worker inspector. Bot messages and worker reports are
// ordinary messages in the flow; nothing is pinned over the history.

import { Input } from "nsh/base";
import { Scroll, View, effect, signal } from "nsh";
import { Icon } from "../../components/icons";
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
  Bot,
  BotBinding,
  BotBindingsResult,
  BotCreateResult,
  BotGetResult,
  BotListResult,
  BotMessage,
  BotMessageResult,
  BotThreadSummary,
  BotThreadsResult,
  Task,
  TaskState,
} from "../../lib/types";
import { fontSize, palette, radius } from "../../theme";

type ScrollHandle = {
  scrollTo: (options: { x?: number; y?: number; animated?: boolean }) => void;
};

type ScrollProgress = {
  offset: { y: number };
  size: { height: number };
  contentSize: { height: number };
};

function botListKey(bots: Bot[]): string {
  return bots
    .map((bot) => `${bot.id}:${bot.name}:${bot.instructions}:${bot.model ?? ""}`)
    .join("|");
}

function snapshotKey(snapshot: BotGetResult): string {
  const messages = snapshot.messages
    .map((message) => `${message.id}:${message.role}:${message.content.length}`)
    .join(",");
  const tasks = snapshot.tasks
    .map((task) => `${task.id}:${task.state}:${task.title.length}`)
    .join(",");
  return [
    snapshot.bot.id,
    snapshot.bot.name,
    snapshot.bot.instructions,
    snapshot.bot.model ?? "",
    snapshot.thinking ? "1" : "0",
    messages,
    tasks,
  ].join("|");
}

/** Bot replies are plain text on the wire. Strip the most common Markdown
 * markers so an IM bubble does not show raw `**` or backticks. */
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
  preview: string;
  previewTime: string;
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
            return (
              <Pressable
                key={bot.id}
                testID={`bot-list-${bot.id}`}
                role="tab"
                selected={active}
                label={`打开 ${bot.name}`}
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
                      {active ? props.previewTime : ""}
                    </Mono>
                  </View>
                  <T
                    style={{ fontSize: fontSize.micro + 0.5, color: palette.text3 }}
                    numberOfLines={1}
                  >
                    {active ? props.preview : "主 Agent · 只规划调度"}
                  </T>
                </View>
                {active ? <StatusDot color={palette.green} size={5} /> : null}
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
  onOpenTask: (taskId: string) => void;
}) {
  const message = props.message;
  const timestamp = formatAgo(message.created_at);

  if (message.role === "system") {
    return (
      <View style={{ width: "100%", alignItems: "center", paddingVertical: 2 }}>
        <View
          style={{
            maxWidth: "78%",
            backgroundColor: palette.redSoft,
            borderRadius: 8,
            paddingHorizontal: 10,
            paddingVertical: 6,
          }}
        >
          <T style={{ fontSize: fontSize.micro, color: "#F3B0AA" }}>
            {plainText(message.content)}
          </T>
        </View>
      </View>
    );
  }

  if (message.role === "event") {
    return (
      <View style={{ width: "100%", alignItems: "center", paddingVertical: 2 }}>
        <View
          style={{
            maxWidth: "86%",
            backgroundColor: palette.surface3,
            borderWidth: 1,
            borderColor: palette.line,
            borderRadius: 8,
            paddingHorizontal: 10,
            paddingVertical: 6,
            gap: 3,
          }}
        >
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <Icon name="radio" size={11} color={palette.text3} />
            <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.text3, fontWeight: 600 }}>
              入站事件
            </T>
            <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>{timestamp}</Mono>
          </View>
          <T style={{ fontSize: fontSize.micro, color: palette.text2 }}>
            {plainText(message.content)}
          </T>
        </View>
      </View>
    );
  }

  if (message.role === "report") {
    return (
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
            maxWidth: "82%",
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
          <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>
            {plainText(message.content)}
          </T>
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
  }

  const user = message.role === "user";
  return (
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
          maxWidth: user ? "72%" : "78%",
          backgroundColor: user ? palette.accent : palette.surface2,
          borderWidth: user ? 0 : 1,
          borderColor: palette.line,
          borderRadius: 12,
          paddingHorizontal: 12,
          paddingVertical: 10,
          gap: 4,
        }}
      >
        <T
          style={{
            fontSize: fontSize.body,
            color: user ? palette.accentInk : palette.text,
          }}
        >
          {plainText(message.content)}
        </T>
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
              key={task.id}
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
        key={kind}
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
                key={binding.id}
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
                key={thread.thread_id}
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

export function DesktopBotsScreen(props: {
  rpc: RpcClient;
  onOpenTask: (taskId: string) => void;
  onAuthRequired: () => void;
}) {
  const bots = signal<Bot[]>([]);
  const selected = signal<string | null>(null);
  const view = signal<BotGetResult | null>(null);
  const loading = signal(true);
  const error = signal<string | null>(null);
  const composer = signal("");
  const sending = signal(false);
  const creating = signal(false);
  const filter = signal("");
  const inspectorOpen = signal(true);
  const unread = signal(0);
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
  let lastSnapshotKey = "";
  let lastThreadsBot = "";
  let lastMessageCount = -1;
  let lastThinking = false;
  let atBottom = true;
  let historyOffset = 0;
  let historyScroll!: ScrollHandle;

  function handleError(caught: unknown) {
    if (caught instanceof RpcError && caught.authRequired) {
      props.onAuthRequired();
      return;
    }
    error.set(caught instanceof Error ? caught.message : String(caught));
  }

  async function load() {
    if (inFlight) return;
    inFlight = true;
    if (!bots().length) loading.set(true);
    try {
      const list = await props.rpc.call<BotListResult>("bot.list", {});
      const items = list.bots ?? [];
      const nextBotsKey = botListKey(items);
      if (nextBotsKey !== lastBotsKey) {
        lastBotsKey = nextBotsKey;
        bots.set(items);
      }
      const current = selected();
      const fallback = items.find((bot) => bot.is_default) ?? items[0];
      const next = items.some((bot) => bot.id === current) ? current : fallback?.id ?? null;
      if (next !== current) {
        selected.set(next);
        // Bindings and a thread filter belong to one bot; a fallback switch
        // must not show a stale slice of the previous conversation.
        threadFilter.set(null);
        threadMenuOpen.set(false);
        settingsOpen.set(false);
        threads.set([]);
        bindings.set([]);
        lastSnapshotKey = "";
      }
      if (next) {
        if (next !== lastThreadsBot) {
          lastThreadsBot = next;
          void loadThreads(next);
        }
        const thread = threadFilter();
        const params = thread ? { bot_id: next, thread_id: thread } : { bot_id: next };
        const snapshot = await props.rpc.call<BotGetResult>("bot.get", params);
        if (selected() === next) {
          const key = snapshotKey(snapshot);
          if (key !== lastSnapshotKey) {
            lastSnapshotKey = key;
            view.set(snapshot);
          }
        }
      } else if (view() !== null) {
        lastSnapshotKey = "";
        view.set(null);
      }
      error.set(null);
    } catch (caught) {
      handleError(caught);
    } finally {
      inFlight = false;
      loading.set(false);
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
    threadFilter.set(threadId);
    lastSnapshotKey = "";
    lastMessageCount = -1;
    lastThinking = false;
    atBottom = true;
    unread.set(0);
    historyOffset = 0;
    view.set(null);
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
      lastSnapshotKey = "";
      lastMessageCount = -1;
      view.set(null);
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
    atBottom = true;
    unread.set(0);
    // Text wrapping changes the content height after the first layout pass.
    // Re-apply the bottom anchor once the message list has settled; otherwise
    // the newest bubble can remain just below the viewport.
    for (const delay of [0, 200, 600, 1200]) {
      setTimeout(() => {
        if (!atBottom) return;
        historyScroll?.scrollTo({ y: 1_000_000, animated: delay === 0 ? animated : false });
      }, delay);
    }
  }

  // New messages always append at the bottom. If the user is at the bottom we
  // follow them; if they are reading older history we keep the offset and show
  // an inline "new messages" affordance instead of snapping the list.
  effect(() => {
    const current = view();
    const count = current?.messages.length ?? 0;
    const thinking = current?.thinking ?? false;
    const previous = lastMessageCount;
    const first = previous < 0;
    const countChanged = count !== previous;
    const thinkingStarted = thinking && !lastThinking;
    if (!countChanged && !thinkingStarted) return;
    lastMessageCount = count;
    lastThinking = thinking;
    if (countChanged && !first && !atBottom) {
      const added = Math.max(0, count - previous);
      if (added > 0) unread.set(unread() + added);
      const restore = historyOffset;
      setTimeout(() => {
        historyScroll?.scrollTo({ y: restore, animated: false });
      }, 30);
      return;
    }
    if (atBottom || first) scrollToBottom(!first);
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
      threadFilter.set(null);
      threadMenuOpen.set(false);
      settingsOpen.set(false);
      threads.set([]);
      bindings.set([]);
      lastSnapshotKey = "";
      lastMessageCount = -1;
      atBottom = true;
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
      atBottom = true;
      unread.set(0);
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
  const visibleBots = () => {
    const query = filter().trim().toLowerCase();
    if (!query) return bots();
    return bots().filter((bot) => bot.name.toLowerCase().includes(query));
  };
  const lastMessage = () => {
    const messages = view()?.messages ?? [];
    return messages.length ? messages[messages.length - 1] : null;
  };
  const preview = () => {
    const message = lastMessage();
    if (!message) return "开始一段新对话";
    return plainText(message.content).replace(/\s+/g, " ").slice(0, 42);
  };
  const previewTime = () => formatAgo(lastMessage()?.created_at);
  const workerCount = () => snapshot()?.tasks.length ?? 0;

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <ConversationRail
        bots={visibleBots()}
        selected={selected()}
        filter={filter()}
        preview={preview()}
        previewTime={previewTime()}
        onFilter={filter.set}
        onSelect={(id) => {
          creating.set(false);
          selected.set(id);
          threadFilter.set(null);
          threadMenuOpen.set(false);
          settingsOpen.set(false);
          threads.set([]);
          bindings.set([]);
          bindingError.set(null);
          bindingValue.set("");
          deleteArmed.set(false);
          lastSnapshotKey = "";
          lastMessageCount = -1;
          lastThinking = false;
          atBottom = true;
          unread.set(0);
          historyOffset = 0;
          view.set(null);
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
              ref={historyScroll}
              scrollEventThrottle={100}
              onScroll={(event: ScrollProgress) => {
                historyOffset = event.offset.y;
                const bottom =
                  event.offset.y + event.size.height >= event.contentSize.height - 24;
                atBottom = bottom;
                if (bottom && unread() > 0) unread.set(0);
              }}
              style={{ flex: 1 }}
            >
              <View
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
                    flexDirection: "row",
                    alignItems: "center",
                    justifyContent: "center",
                    gap: 10,
                  }}
                >
                  <View style={{ width: 38, height: 1, backgroundColor: palette.line }} />
                  <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                    今天
                  </Mono>
                  <View style={{ width: 38, height: 1, backgroundColor: palette.line }} />
                </View>
                {(snapshot()?.messages ?? []).map((message) => (
                  <MessageBubble
                    key={message.id}
                    message={message}
                    onOpenTask={props.onOpenTask}
                  />
                ))}
                {snapshot()?.thinking || sending() ? (
                  <View
                    style={{
                      flexDirection: "row",
                      alignItems: "center",
                      gap: 8,
                    }}
                  >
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
                        首席助理正在输入…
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
                gap: 5,
              }}
            >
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
                Bot 只会派工与汇总，不会直接执行 · 长文本可换行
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
