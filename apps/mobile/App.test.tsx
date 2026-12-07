import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

type RpcCall = { jsonrpc?: string; id?: unknown; method?: string; params?: Record<string, unknown> };

interface MockState {
  calls: RpcCall[];
  tasks: Array<Record<string, unknown>>;
  approvals: Array<Record<string, unknown>>;
  detail?: Record<string, unknown>;
  /** Overrides bot.list when a test needs more than one bot. */
  bots?: Array<Record<string, unknown>>;
  /** A long transcript served by bot.get, for the read-resume test. */
  history?: {
    bot: Record<string, unknown>;
    messages: Array<Record<string, unknown>>;
    last_read_message_id: string;
    unread: number;
  };
}

function now(): string {
  return new Date().toISOString();
}

function resultFor(
  method: string,
  state: MockState,
  params: Record<string, unknown> = {},
): unknown {
  switch (method) {
    case "bot.list":
      return {
        bots: state.bots ?? [
          {
            id: "bot_1",
            workspace_id: "ws_test",
            name: "测试助理",
            instructions: "",
            model: null,
            approval_mode: "autonomous",
            is_default: true,
            kind: "user",
            created_at: now(),
            updated_at: now(),
          },
        ],
        conversations: state.bots
          ? []
          : [
              {
                bot_id: "bot_1",
                last_message_at: now(),
                last_role: "assistant",
                preview: "以下是执行结果",
                unread: 2,
              },
            ],
      };
    case "bot.get": {
      if (state.history && params.bot_id === state.history.bot.id) {
        // Page the fixture like the store does: newest page, or the page
        // before a cursor.
        const all = state.history.messages;
        const limit = typeof params.limit === "number" ? params.limit : 40;
        const before = typeof params.before === "string" ? params.before : null;
        const end = before ? all.findIndex((message) => message.id === before) : all.length;
        const stop = end >= 0 ? end : all.length;
        const start = Math.max(0, stop - limit);
        return {
          bot: state.history.bot,
          messages: all.slice(start, stop),
          tasks: [],
          thinking: false,
          has_more: start > 0,
          last_read_message_id: state.history.last_read_message_id,
          unread: state.history.unread,
        };
      }
      // A second bot has no history; its only role here is being remembered.
      const other = state.bots?.find((bot) => bot.id === params.bot_id);
      if (other && other.id !== "bot_1") {
        return {
          bot: other,
          messages: [],
          tasks: [],
          thinking: false,
          has_more: false,
          last_read_message_id: null,
          unread: 0,
        };
      }
      const long = `**重点结果**\n\n${"这是一段需要折叠的长消息。".repeat(120)}\n\n结尾标记-ZXCV`;
      const latest = [
        {
          id: "bmsg_2",
          bot_id: "bot_1",
          workspace_id: "ws_test",
          role: "assistant",
          content:
            "以下是执行结果\n\n- 第一项要点\n- 第二项要点\n  - 嵌套子项\n1. 编号项",
          created_at: now(),
        },
        {
          id: "bmsg_3",
          bot_id: "bot_1",
          workspace_id: "ws_test",
          role: "assistant",
          content: long,
          created_at: now(),
        },
      ];
      const older = [
        {
          id: "bmsg_1",
          bot_id: "bot_1",
          workspace_id: "ws_test",
          role: "user",
          content: "开始吧",
          created_at: now(),
        },
      ];
      return {
        bot: {
          id: "bot_1",
          workspace_id: "ws_test",
          name: "测试助理",
          instructions: "",
          model: null,
          approval_mode: "autonomous",
          is_default: true,
          kind: "user",
          created_at: now(),
          updated_at: now(),
        },
        messages: params.before ? older : latest,
        tasks: [],
        thinking: false,
        has_more: !params.before,
        last_read_message_id: "bmsg_1",
        unread: params.before ? 0 : 2,
      };
    }
    case "bot.threads":
      return { threads: [] };
    case "bot.bindings.list":
      return { bindings: [] };
    case "bot.update":
      return {
        bot: {
          id: "bot_1",
          workspace_id: "ws_test",
          name: "测试助理",
          instructions: "",
          model: null,
          approval_mode: "autonomous",
          is_default: true,
          kind: "user",
          created_at: now(),
          updated_at: now(),
          ...params,
        },
      };
    case "bot.mark_read":
      return {
        last_read_message_id: params.message_id ?? null,
        unread: 0,
      };
    case "inbox.summary":
      return {
        groups: [{ category: "needs_decision", count: 1 }],
        interruptions_today: 0,
        interruption_budget: 6,
        do_not_disturb: false,
      };
    case "task.list":
      return { tasks: state.tasks };
    case "approval.list":
      return { approvals: state.approvals };
    case "brief.get":
      return {
        generated_at: now(),
        completed: 0,
        pending_decisions: 1,
        anomalies: 0,
        cost_micros: 0,
        summary: "今日暂无异常。",
      };
    case "task.get":
      return (
        state.detail ?? {
          task: state.tasks[0],
          runs: [],
          artifacts: [],
          approvals: state.approvals,
          receipt: null,
          events: [],
        }
      );
    case "server.info":
      return {
        version: "0.1.0",
        protocol_version: 1,
        workspace_id: "ws_test",
        model: "test/model",
        tls: false,
        tunnel: null,
      };
    case "device.list":
      return { devices: [], paired_clients: [] };
    case "approval.respond":
      return { approval: state.approvals[0], task: state.tasks[0] };
    case "pairing.claim":
      return {
        token: "paired-token",
        workspace_id: "ws_test",
        max_risk: "R2",
        expires_at: now(),
        capabilities: ["task.read", "approval.respond"],
      };
    case "task.create":
      return {
        task: { id: "task_new", title: "新任务", state: "proposed", created_at: now() },
        run: { id: "run_new", state: "starting" },
      };
    default:
      return {};
  }
}

function rpcHandler(state: MockState) {
  return (request: StubRequest): StubResponse => {
    const body = JSON.parse(request.body ?? "{}") as RpcCall;
    state.calls.push(body);
    return {
      status: 200,
      body: {
        jsonrpc: "2.0",
        id: body.id,
        result: resultFor(String(body.method), state, body.params),
      },
    };
  };
}

function futureIso(): string {
  return new Date(Date.now() + 10 * 60_000).toISOString();
}

test("renders the inbox empty state with a stored token", async () => {
  const state: MockState = { calls: [], tasks: [], approvals: [] };
  const app = await open("./App.tsx", {
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("收件箱是空的");
  expect(app.texts()).toContain("收件箱是空的");
  expect(app.shows("id:tab-bar")).toBe(true);
});

test("renders tasks returned by task.list", async () => {
  const state: MockState = {
    calls: [],
    tasks: [
      {
        id: "task_1",
        title: "整理发布说明",
        state: "running",
        created_at: now(),
      },
    ],
    approvals: [],
  };
  const app = await open("./App.tsx", {
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:tab-tasks");
  await app.press("id:tab-tasks");
  await app.waitFor("id:tasks-screen");
  await app.waitFor("整理发布说明");
  expect(app.texts()).toContain("整理发布说明");
  expect(state.calls.some((call) => call.method === "task.list")).toBe(true);
});

test("R3 approval needs the second code and calls approval.respond", async () => {
  const state: MockState = {
    calls: [],
    tasks: [
      {
        id: "task_1",
        title: "发送发布邮件",
        state: "waiting_approval",
        created_at: now(),
      },
    ],
    approvals: [
      {
        id: "appr_1",
        task_id: "task_1",
        risk: "R3",
        state: "pending",
        action: {
          summary: "发送邮件给外部收件人",
          tool: "email.send",
          impact: "邮件会离开工作区",
        },
        requested_at: now(),
        expires_at: futureIso(),
      },
    ],
  };
  const app = await open("./App.tsx", {
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:inbox-approval-appr_1");
  await app.press("id:inbox-approval-appr_1");
  await app.waitFor("id:approval-screen");
  await app.type("id:approval-second-code", "123456");
  await app.press("id:approval-approve");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "approval.respond"),
  );
  const call = state.calls.find((item) => item.method === "approval.respond");
  expect(call?.params?.approval_id).toBe("appr_1");
  expect(call?.params?.second_code).toBe("123456");
  expect((call?.params?.decision as { kind?: string } | undefined)?.kind).toBe("approve");
});

test("host params select the daemon base and token", async () => {
  const state: MockState = {
    calls: [],
    tasks: [
      {
        id: "task_host",
        title: "来自桌面宿主的任务",
        state: "waiting_input",
        created_at: now(),
      },
    ],
    approvals: [],
  };
  const app = await open("./App.tsx", {
    host: {
      params: {
        daemon_url: "https://daemon.test/",
        token: "host-token",
      },
    },
    network: {
      "POST https://daemon.test/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("来自桌面宿主的任务");
  expect(app.texts()).toContain("来自桌面宿主的任务");
  expect(state.calls.length).toBeGreaterThan(0);
});

test("new task input updates the character count", async () => {
  const state: MockState = { calls: [], tasks: [], approvals: [] };
  const app = await open("./App.tsx", {
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:tab-tasks");
  await app.press("id:tab-tasks");
  await app.waitFor("id:tasks-screen");
  await app.waitFor("id:tasks-empty-new");
  await app.press("id:tasks-empty-new");
  await app.waitFor("id:new-task-screen");
  await app.type("id:new-task-prompt", "你好 SBOT");
  expect(app.texts()).toContain("7 / 4000");
});


test("bot cockpit changes model controls, marks read and folds Markdown", async () => {
  const state: MockState = { calls: [], tasks: [], approvals: [] };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:bot-control-effort");
  expect(app.texts()).toContain("测试助理");
  expect(app.texts()).toContain("以下是执行结果");
  // GFM lists (including a nested item) parse into list rows, not raw text.
  expect(app.texts()).toContain("第一项要点");
  expect(app.texts()).toContain("嵌套子项");
  expect(app.texts()).toContain("编号项");
  expect(app.texts().join("")).not.toContain("- 第一项要点");
  expect(app.texts()).not.toContain("**重点结果**");
  // A long assistant message starts folded; expanding reveals the whole body.
  expect(app.texts().join("")).not.toContain("结尾标记-ZXCV");
  const collapsedHeight = app.layout("id:bot-message-bmsg_3")?.height ?? 0;
  await app.waitFor("展开全文");
  await app.press("展开全文");
  await app.waitFor("收起");
  await app.waitUntil(() => app.texts().join("").includes("结尾标记-ZXCV"));
  const expandedHeight = app.layout("id:bot-message-bmsg_3")?.height ?? 0;
  expect(expandedHeight).toBeGreaterThan(collapsedHeight);

  // The model picker offers role presets even without a configured provider.
  await app.press("id:bot-control-model");
  await app.waitFor("跟随默认");
  await app.press("router 角色");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.model === "router",
    ),
  );

  // Reasoning effort is a quick composer control like other agent cockpits.
  await app.press("id:bot-control-effort");
  await app.waitFor("思考强度");
  await app.press("高");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.reasoning_effort === "high",
    ),
  );

  await app.press("id:bot-control-approval");
  await app.press("完全访问");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.approval_mode === "full_access",
    ),
  );

  // Older history is paged in on demand, not loaded with the first snapshot.
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "bot.get" && Boolean(call.params?.before)),
  );
  const older = state.calls.find(
    (call) => call.method === "bot.get" && Boolean(call.params?.before),
  );
  expect(older?.params?.before).toBe("bmsg_2");

  // Opening the newest page advances the durable read mark.
  await app.waitUntil(() => state.calls.some((call) => call.method === "bot.mark_read"));
  const read = state.calls.find((call) => call.method === "bot.mark_read");
  expect(read?.params?.message_id).toBe("bmsg_3");
  expect(state.calls.some((call) => call.method === "bot.get")).toBe(true);
});

test("bot cockpit resumes at the first unread message", async () => {
  const bot = {
    id: "bot_1",
    workspace_id: "ws_test",
    name: "测试助理",
    instructions: "",
    model: null,
    approval_mode: "autonomous",
    is_default: true,
    kind: "user",
    created_at: now(),
    updated_at: now(),
  };
  // Sixty short rows do not fit the window, so opening at the newest row and
  // opening at the first unread row are distinguishable.
  const messages = Array.from({ length: 60 }, (_, index) => ({
    id: `m_${String(index).padStart(3, "0")}`,
    bot_id: "bot_1",
    workspace_id: "ws_test",
    role: index % 2 === 0 ? "user" : "assistant",
    content: `第 ${index} 条消息\n\n${"填充内容".repeat(8)}`,
    created_at: now(),
  }));
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    bots: [bot],
    history: {
      bot,
      messages,
      last_read_message_id: "m_030",
      unread: 29,
    },
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  // The first unread row (index 31) is on screen; the newest row is below it.
  await app.waitFor("id:bot-message-m_031");
  expect(app.shows("id:bot-message-m_031")).toBe(true);
  expect(app.layout("id:bot-message-m_059")?.clipped).toBe(true);
  expect(app.texts()).toContain("以下为新消息");
  // Opening alone must not consume the unread mark.
  expect(state.calls.some((call) => call.method === "bot.mark_read")).toBe(false);
  // Reaching the newest row does.
  await app.scroll("id:bot-message-list", 5_000);
  await app.waitUntil(() => state.calls.some((call) => call.method === "bot.mark_read"));
  const read = state.calls.find((call) => call.method === "bot.mark_read");
  expect(read?.params?.message_id).toBe("m_059");
});

test("bot cockpit reopens at the saved position and jumps to unread", async () => {
  const bot = {
    id: "bot_1",
    workspace_id: "ws_test",
    name: "测试助理",
    instructions: "",
    model: null,
    approval_mode: "autonomous",
    is_default: true,
    kind: "user",
    created_at: now(),
    updated_at: now(),
  };
  const messages = Array.from({ length: 60 }, (_, index) => ({
    id: `m_${String(index).padStart(3, "0")}`,
    bot_id: "bot_1",
    workspace_id: "ws_test",
    role: index % 2 === 0 ? "user" : "assistant",
    content: `第 ${index} 条消息\n\n${"填充内容".repeat(8)}`,
    created_at: now(),
  }));
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    bots: [bot],
    history: {
      bot,
      messages,
      last_read_message_id: "m_030",
      unread: 29,
    },
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:bot-message-m_031");
  // Scroll to the very beginning; the first drag pages in the rest.
  await app.scroll("id:bot-message-list", -4_000);
  await app.waitFor("已到会话开头");
  await app.scroll("id:bot-message-list", -4_000);
  await app.waitFor("id:bot-message-m_000");
  await app.wait(1_500);
  const raw = app.storage()["sbot.bots.positions"];
  expect(raw).toBeTruthy();
  const saved = (JSON.parse(raw!) as Record<string, { id?: string }>)["bot_1:"];
  expect(typeof saved?.id).toBe("string");
  // The viewport no longer sits on the unread divider, so the saved row is
  // read history.
  expect(saved?.id).not.toBe("m_031");

  // Coming back restores that row instead of the newest one, even though the
  // saved row is already read. The saved page may also be above the newest
  // page, which exercises the paging restore.
  await app.press("nav-inbox");
  await app.waitFor("id:nav-bots");
  await app.press("nav-bots");
  await app.waitUntil(() => {
    const layout = app.layout(`id:bot-message-${saved!.id}`);
    // The saved offset may start a pixel or two into the row, so `clipped`
    // alone is too strict; what matters is that the row sits at the top edge.
    return layout !== null && !layout.hidden && layout.y < 260 && layout.y + layout.height > 140;
  });
  expect(app.layout("id:bot-message-m_059")?.clipped).toBe(true);

  // The unread affordance jumps straight to the first unread row without
  // moving the durable read mark.
  await app.press("id:bot-jump-unread");
  await app.waitUntil(() => {
    const layout = app.layout("id:bot-message-m_031");
    return layout !== null && !layout.clipped;
  });
  expect(state.calls.some((call) => call.method === "bot.mark_read")).toBe(false);
});

test("bot cockpit reopens the last selected bot", async () => {
  const first = {
    id: "bot_1",
    workspace_id: "ws_test",
    name: "测试助理",
    instructions: "",
    model: null,
    approval_mode: "autonomous",
    is_default: true,
    kind: "user",
    created_at: now(),
    updated_at: now(),
  };
  const second = {
    ...first,
    id: "bot_2",
    name: "第二个助理",
    is_default: false,
    created_at: now(),
  };
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    bots: [first, second],
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:bot-list-bot_1");
  await app.press("id:bot-list-bot_2");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.get" && call.params?.bot_id === "bot_2",
    ),
  );
  await app.waitUntil(() => app.storage()["sbot.bots.selected"] === "bot_2");

  // Leaving the Bot tab and coming back must reopen the same Bot.
  await app.press("nav-inbox");
  await app.waitFor("id:nav-bots");
  const before = state.calls.length;
  await app.press("nav-bots");
  await app.waitUntil(() =>
    state.calls
      .slice(before)
      .some((call) => call.method === "bot.get" && call.params?.bot_id === "bot_2"),
  );
  expect(
    state.calls
      .slice(before)
      .some((call) => call.method === "bot.get" && call.params?.bot_id === "bot_1"),
  ).toBe(false);
});
