// Main-agent cockpit: create a Bot, talk to it, and watch the workers it
// dispatches. The Bot only plans and aggregates; execution happens in the
// isolated worker tasks listed on the right.

import { Input } from "nsh/base";
import { Scroll, View, effect, signal } from "nsh";
import { Icon } from "../../components/icons";
import {
  Button,
  Badge,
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
  BotCreateResult,
  BotGetResult,
  BotListResult,
  BotMessage,
  BotMessageResult,
  Task,
  TaskState,
} from "../../lib/types";
import { fontSize, palette, radius } from "../../theme";

function stateTone(state: TaskState) {
  if (state === "done") return palette.green;
  if (state === "failed" || state === "cancelled" || state === "rejected") return palette.red;
  if (state === "waiting_approval" || state === "waiting_input") return palette.accent;
  return palette.text2;
}

function BotRail(props: {
  bots: Bot[];
  selected: string | null;
  creating: boolean;
  onSelect: (id: string) => void;
  onCreate: () => void;
}) {
  return (
    <View
      style={{
        width: 232,
        flexShrink: 0,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        backgroundColor: palette.surface,
        padding: 12,
        gap: 8,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        <T style={{ flex: 1, fontSize: fontSize.subtitle, fontWeight: 600 }}>我的 Bot</T>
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
      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
        主 Agent 负责规划、派工与汇总
      </T>
      <View style={{ gap: 4, paddingTop: 4 }}>
        {props.bots.map((bot) => {
          const active = props.selected === bot.id && !props.creating;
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
                gap: 9,
                paddingHorizontal: 9,
                paddingVertical: 8,
                borderRadius: 8,
                backgroundColor: active ? palette.surface3 : "transparent",
              }}
              hoverStyle={{ backgroundColor: palette.surface2 }}
            >
              <View
                style={{
                  width: 28,
                  height: 28,
                  borderRadius: 8,
                  backgroundColor: palette.accentSoft,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="message-square" size={14} color={palette.accent} />
              </View>
              <View style={{ flex: 1, gap: 1 }}>
                <T style={{ fontSize: fontSize.body, fontWeight: 600 }} numberOfLines={1}>
                  {bot.name}
                </T>
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }} numberOfLines={1}>
                  主 Agent · 只规划调度
                </T>
              </View>
              <StatusDot color={palette.green} size={5} />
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
          <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
            工作方式（可选）
          </T>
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

function MessageBubble(props: { message: BotMessage; onOpenTask: (taskId: string) => void }) {
  const message = props.message;
  if (message.role === "report") {
    return (
      <View
        style={{
          alignSelf: "stretch",
          backgroundColor: palette.surface2,
          borderWidth: 1,
          borderColor: palette.line,
          borderStyle: "dashed",
          borderRadius: radius.md,
          padding: 10,
          gap: 5,
        }}
      >
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          <Icon name="list-checks" size={12} color={palette.accent} />
          <T style={{ flex: 1, fontSize: fontSize.micro, color: palette.accent, fontWeight: 600 }}>
            工人汇报
          </T>
          <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>
            {formatAgo(message.created_at)}
          </Mono>
        </View>
        <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>
          {message.content}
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
    );
  }
  if (message.role === "system") {
    return (
      <View
        style={{
          alignSelf: "stretch",
          backgroundColor: palette.redSoft,
          borderWidth: 1,
          borderColor: "#43211E",
          borderRadius: radius.md,
          padding: 9,
        }}
      >
        <T style={{ fontSize: fontSize.caption, color: "#F3B0AA" }}>{message.content}</T>
      </View>
    );
  }
  const user = message.role === "user";
  return (
    <View
      style={{
        alignSelf: user ? "flex-end" : "flex-start",
        maxWidth: "78%",
        backgroundColor: user ? palette.accent : palette.surface,
        borderWidth: user ? 0 : 1,
        borderColor: palette.line,
        borderRadius: 12,
        paddingHorizontal: 12,
        paddingVertical: 9,
        gap: 4,
      }}
    >
      <T style={{ fontSize: fontSize.body, color: user ? palette.accentInk : palette.text }}>
        {message.content}
      </T>
      <Mono
        style={{
          fontSize: fontSize.micro,
          color: user ? palette.accentInk : palette.text3,
          opacity: 0.7,
        }}
      >
        {formatAgo(message.created_at)}
      </Mono>
    </View>
  );
}

function WorkerRail(props: {
  tasks: Task[];
  thinking: boolean;
  onOpenTask: (taskId: string) => void;
}) {
  return (
    <View
      style={{
        width: 292,
        flexShrink: 0,
        borderLeftWidth: 1,
        borderLeftColor: palette.line,
        backgroundColor: palette.surface,
        padding: 12,
        gap: 10,
      }}
    >
      <SectionHeader label="WORKER 任务" count={props.tasks.length} />
      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
        {props.thinking ? "Bot 正在规划…" : "Worker 独立执行并汇报给 Bot"}
      </T>
      <Scroll style={{ flex: 1 }}>
        <View style={{ gap: 7, paddingBottom: 12 }}>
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
                borderRadius: 8,
                padding: 9,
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
            <T style={{ fontSize: fontSize.micro, color: palette.text3, paddingTop: 6 }}>
              派工后，这里会出现独立的 Worker 任务和状态。
            </T>
          ) : null}
        </View>
      </Scroll>
    </View>
  );
}

/** Stable identity of a bot list; polling must not replace an equal list. */
function botListKey(bots: Bot[]): string {
  return bots
    .map((bot) => `${bot.id}:${bot.name}:${bot.instructions}:${bot.model ?? ""}`)
    .join("|");
}

/** Stable identity of a conversation snapshot.
 *
 * The daemon is polled every few seconds. Replacing the snapshot signal with
 * an equal object re-renders the message tree and can make NSH reset the
 * Scroll offset, which looks like a jump to the top after the pointer leaves.
 * Messages are immutable, so their ids and content lengths are sufficient.
 */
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

type ScrollHandle = {
  scrollTo: (options: { x?: number; y?: number; animated?: boolean }) => void;
};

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
  const createName = signal("");
  const createInstructions = signal("");
  const createBusy = signal(false);
  const createError = signal<string | null>(null);
  let inFlight = false;
  let lastBotsKey = "";
  let lastSnapshotKey = "";
  // The history Scroll owns the offset natively. These plain variables mirror
  // it so a data update can restore the user's position instead of jumping to
  // the first message.
  let historyScroll!: ScrollHandle;
  let historyOffset = 0;
  let lastHistoryCount = -1;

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
      const next = items.some((bot) => bot.id === current) ? current : items[0]?.id ?? null;
      if (next !== current) selected.set(next);
      if (next) {
        const snapshot = await props.rpc.call<BotGetResult>("bot.get", { bot_id: next });
        // A slow response for a bot the user already left must not replace
        // the visible conversation.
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

  // A new message changes the history content. Restore the mirrored offset
  // after the layout pass; without this, the native scroll view can reset to
  // the first message when the message tree is rebuilt.
  effect(() => {
    const count = (view()?.messages ?? []).length;
    if (count === lastHistoryCount) return;
    lastHistoryCount = count;
    const restore = historyOffset;
    setTimeout(() => {
      historyScroll?.scrollTo({ y: restore, animated: false });
    }, 0);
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
    if (!botId || !text || sending()) return;
    sending.set(true);
    error.set(null);
    try {
      await props.rpc.call<BotMessageResult>("bot.message", { bot_id: botId, content: text });
      composer.set("");
      // The reply is produced asynchronously; polling brings it in.
      await load();
    } catch (caught) {
      handleError(caught);
    } finally {
      sending.set(false);
    }
  }

  // NSH runs the component body once; only signal reads inside JSX re-evaluate.
  // Keep the snapshot and selected bot behind getters so the conversation
  // follows polling instead of freezing at the empty first render.
  const snapshot = () => view();
  const currentBot = () =>
    view()?.bot ?? bots().find((item) => item.id === selected()) ?? null;
  // The newest message is pinned above the history. This keeps the bot's
  // latest summary visible without depending on scroll anchoring, which the
  // NSH Scroll keeps at the top while a background worker appends messages.
  const latestMessage = () => {
    const messages = view()?.messages ?? [];
    return messages.length ? messages[messages.length - 1] : null;
  };

  return (
    <View style={{ flex: 1, flexDirection: "row", minHeight: 0 }}>
      <BotRail
        bots={bots()}
        selected={selected()}
        creating={creating()}
        onSelect={(id) => {
          creating.set(false);
          selected.set(id);
          // A different bot starts at the top of its own history.
          lastSnapshotKey = "";
          historyOffset = 0;
          lastHistoryCount = -1;
          historyScroll?.scrollTo({ y: 0, animated: false });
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
                paddingHorizontal: 18,
                borderBottomWidth: 1,
                borderBottomColor: palette.line,
              }}
            >
              <View
                style={{
                  width: 34,
                  height: 34,
                  borderRadius: 9,
                  backgroundColor: palette.accentSoft,
                  alignItems: "center",
                  justifyContent: "center",
                }}
              >
                <Icon name="message-square" size={16} color={palette.accent} />
              </View>
              <View style={{ flex: 1, gap: 1 }}>
                <T style={{ fontSize: fontSize.subtitle, fontWeight: 600 }}>
                  {currentBot()?.name ?? ""}
                </T>
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>
                  主 Agent · 只做规划、调度、分派与汇总
                </T>
              </View>
              {snapshot()?.thinking || sending() ? (
                <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
                  <StatusDot color={palette.accent} />
                  <T style={{ fontSize: fontSize.caption, color: palette.accent }}>正在规划…</T>
                </View>
              ) : (
                <Badge label="Worker 执行" color={palette.text2} background={palette.surface3} />
              )}
            </View>
            {latestMessage() ? (
              <View
                style={{
                  paddingHorizontal: 18,
                  paddingTop: 12,
                  paddingBottom: 4,
                  gap: 6,
                }}
              >
                <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>最新</T>
                <MessageBubble
                  message={latestMessage()!}
                  onOpenTask={props.onOpenTask}
                />
              </View>
            ) : null}
            <Scroll
              ref={historyScroll}
              contentOffset={{ y: historyOffset }}
              scrollEventThrottle={100}
              onScroll={(event) => {
                historyOffset = event.offset.y;
              }}
              style={{ flex: 1 }}
            >
              <View style={{ paddingHorizontal: 18, paddingTop: 8, paddingBottom: 18, gap: 10 }}>
                {latestMessage() ? (
                  <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>历史消息</T>
                ) : null}
                {(snapshot()?.messages ?? []).slice(0, -1).map((message) => (
                  <MessageBubble
                    key={message.id}
                    message={message}
                    onOpenTask={props.onOpenTask}
                  />
                ))}
                {snapshot() && snapshot()!.messages.length === 0 ? (
                  <T style={{ fontSize: fontSize.caption, color: palette.text3 }}>
                    和 Bot 说一个目标，它会拆解并派出 Worker。
                  </T>
                ) : null}
              </View>
            </Scroll>
            {error() ? (
              <View style={{ paddingHorizontal: 18, paddingBottom: 6 }}>
                <ErrorBanner message={error()!} />
              </View>
            ) : null}
            <View
              style={{
                borderTopWidth: 1,
                borderTopColor: palette.line,
                padding: 12,
                flexDirection: "row",
                alignItems: "flex-end",
                gap: 8,
              }}
            >
              <Input
                testID="bot-composer"
                value={composer()}
                onChange={(event) => composer.set(event.value.slice(0, 8000))}
                placeholder="告诉 Bot 你的目标；它会规划并派工…"
                multiline
                maxLength={8000}
                accessibilityLabel="发给 Bot"
                style={{
                  flex: 1,
                  minHeight: 44,
                  maxHeight: 120,
                  backgroundColor: palette.surface,
                  borderWidth: 1,
                  borderColor: palette.line,
                  borderRadius: radius.md,
                  color: palette.text,
                  fontSize: fontSize.body,
                  paddingHorizontal: 11,
                  paddingVertical: 9,
                  textAlignVertical: "top",
                  placeholderColor: palette.text3,
                  caretColor: palette.accent,
                }}
              />
              <Button
                testID="bot-send"
                label={sending() ? "发送中…" : "发送"}
                kind="primary"
                icon="send"
                onPress={send}
                disabled={sending() || !composer().trim()}
              />
            </View>
          </View>
        )}
      </View>
      <WorkerRail
        tasks={snapshot()?.tasks ?? []}
        thinking={Boolean(snapshot()?.thinking)}
        onOpenTask={props.onOpenTask}
      />
    </View>
  );
}
