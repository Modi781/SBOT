import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

type RpcCall = { jsonrpc?: string; id?: unknown; method?: string; params?: Record<string, unknown> };

interface MockState {
  calls: RpcCall[];
  tasks: Array<Record<string, unknown>>;
  approvals: Array<Record<string, unknown>>;
  detail?: Record<string, unknown>;
  /** Global model gateway view served by model.gateway.get. */
  gateway?: Record<string, unknown>;
  /** Overrides bot.list when a test needs more than one bot. */
  bots?: Array<Record<string, unknown>>;
  /** Mutable bot fixture updated by bot.update and replayed by bot.get. */
  bot?: Record<string, unknown>;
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

function emptyGateway(): Record<string, unknown> {
  return {
    providers: [],
    roles: {},
    default_model: null,
    source: "test",
    policy: {
      max_attempts: 3,
      base_backoff_ms: 200,
      max_backoff_ms: 2000,
      per_provider_concurrency: 4,
    },
  };
}

function cloneValue<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function defaultGateway(): Record<string, unknown> {
  return {
    providers: [
      {
        id: "mock",
        display_name: "Mock Provider",
        protocol: "openai_chat",
        base_url: "https://mock.test/v1",
        auth: "bearer",
        enabled: true,
        has_key: true,
        key_source: "local",
        timeout_secs: 120,
        models: [
          {
            id: "test-model",
            display_name: "Test Model",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: true,
              reasoning: true,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
            reasoning: {
              levels: ["low", "medium", "high"],
              default_level: null,
              supports_toggle: false,
              source: "provider",
            },
          },
          {
            id: "fast-model",
            display_name: "Fast Model",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: false,
              reasoning: false,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
          },
        ],
      },
      {
        id: "alt",
        display_name: "Alt Provider",
        protocol: "openai_chat",
        base_url: "https://alt.test/v1",
        auth: "bearer",
        enabled: true,
        has_key: true,
        key_source: "local",
        timeout_secs: 120,
        models: [
          {
            id: "alt-model",
            display_name: "Alt Model",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: false,
              reasoning: true,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
            reasoning: {
              levels: ["low", "medium", "high"],
              default_level: null,
              supports_toggle: false,
              source: "provider",
            },
          },
        ],
      },
    ],
    roles: {},
    default_model: null,
    source: "test",
    policy: {
      max_attempts: 3,
      base_backoff_ms: 200,
      max_backoff_ms: 2000,
      per_provider_concurrency: 4,
    },
  };
}

function reasoningGateway(): Record<string, unknown> {
  return {
    providers: [
      {
        id: "go",
        display_name: "OpenCode Go",
        protocol: "openai_chat",
        base_url: "https://go.test/v1",
        auth: "bearer",
        enabled: true,
        has_key: true,
        key_source: "local",
        timeout_secs: 120,
        models: [
          {
            id: "deepseek",
            display_name: "DeepSeek",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: false,
              reasoning: true,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
            reasoning: {
              levels: ["low", "high", "max"],
              default_level: null,
              supports_toggle: false,
              source: "provider",
            },
          },
          {
            id: "kimi",
            display_name: "Kimi",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: false,
              reasoning: true,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
            reasoning: {
              levels: ["max"],
              default_level: null,
              supports_toggle: false,
              source: "provider",
            },
          },
        ],
      },
    ],
    roles: {},
    default_model: null,
    source: "test",
    policy: {
      max_attempts: 3,
      base_backoff_ms: 200,
      max_backoff_ms: 2000,
      per_provider_concurrency: 4,
    },
  };
}

function gatewayWithProvider(): Record<string, unknown> {
  return {
    providers: [
      {
        id: "local",
        display_name: "Local Provider",
        protocol: "openai_chat",
        base_url: "https://local.test/v1",
        auth: "bearer",
        enabled: true,
        has_key: false,
        key_source: "none",
        timeout_secs: 120,
        session_header: "x-conversation-id",
        user_agent: "agent/1.0",
        models: [
          {
            id: "chat",
            display_name: "Chat Model",
            enabled: true,
            context_window: 128000,
            max_output_tokens: 8192,
            capabilities: {
              streaming: true,
              tool_calls: true,
              parallel_tool_calls: true,
              vision: false,
              reasoning: false,
              json_mode: true,
              embeddings: false,
            },
            pricing: null,
          },
        ],
      },
    ],
    roles: {},
    default_model: null,
    source: "test",
    policy: {
      max_attempts: 3,
      base_backoff_ms: 200,
      max_backoff_ms: 2000,
      per_provider_concurrency: 4,
    },
  };
}

function resultFor(
  method: string,
  state: MockState,
  params: Record<string, unknown> = {},
): unknown {
  switch (method) {
    case "model.gateway.get":
      return cloneValue(state.gateway ?? defaultGateway());
    case "model.provider.save": {
      const gateway = cloneValue(state.gateway ?? emptyGateway()) as {
        providers: Array<Record<string, unknown>>;
      };
      const provider = (params.provider ?? {}) as Record<string, unknown>;
      const id = String(provider.id ?? "");
      const index = gateway.providers.findIndex((item) => item.id === id);
      const previous = index >= 0 ? gateway.providers[index] : null;
      const apiKey = typeof params.api_key === "string" ? params.api_key : "";
      const next = {
        ...provider,
        has_key: apiKey ? true : previous?.has_key ?? false,
        key_source: apiKey ? "local" : previous?.key_source ?? "none",
      };
      if (index >= 0) gateway.providers[index] = next;
      else gateway.providers.push(next);
      state.gateway = gateway;
      return cloneValue(gateway);
    }
    case "model.role.set": {
      const gateway = cloneValue(state.gateway ?? emptyGateway()) as {
        roles: Record<string, string>;
        default_model?: string | null;
      };
      const role = String(params.role ?? "");
      const model = typeof params.model === "string" ? params.model : "";
      if (role === "default") gateway.default_model = model || null;
      else if (model) gateway.roles[role] = model;
      else delete gateway.roles[role];
      state.gateway = gateway;
      return cloneValue(gateway);
    }
    case "model.provider.set_enabled": {
      const gateway = cloneValue(state.gateway ?? emptyGateway()) as {
        providers: Array<Record<string, unknown>>;
      };
      const provider = gateway.providers.find((item) => item.id === params.provider_id);
      if (provider) provider.enabled = params.enabled === true;
      state.gateway = gateway;
      return cloneValue(gateway);
    }
    case "model.provider.reorder": {
      const gateway = cloneValue(state.gateway ?? emptyGateway()) as {
        providers: Array<Record<string, unknown>>;
      };
      const order = Array.isArray(params.provider_ids) ? params.provider_ids : [];
      gateway.providers.sort(
        (left, right) =>
          order.indexOf(left.id as string) - order.indexOf(right.id as string),
      );
      state.gateway = gateway;
      return cloneValue(gateway);
    }
    case "model.provider.delete": {
      const gateway = cloneValue(state.gateway ?? emptyGateway()) as {
        providers: Array<Record<string, unknown>>;
        roles: Record<string, string>;
      };
      gateway.providers = gateway.providers.filter((item) => item.id !== params.provider_id);
      for (const [role, reference] of Object.entries(gateway.roles)) {
        if (String(reference).startsWith(`${params.provider_id}/`)) delete gateway.roles[role];
      }
      state.gateway = gateway;
      return cloneValue(gateway);
    }
    case "model.provider.test":
      return {
        ok: true,
        provider_id: params.provider_id,
        model_id: params.model_id ?? null,
        latency_ms: 42,
        category: "ok",
        detail: "reply: OK",
      };
    case "model.catalog.fetch":
      return {
        provider_id: params.provider_id,
        models: [
          {
            id: "deepseek-flash",
            display_name: "DeepSeek Flash",
            reasoning: {
              levels: ["low", "high", "max"],
              default_level: "high",
              supports_toggle: false,
              source: "provider",
            },
          },
          { id: "deepseek-v4-pro" },
        ],
      };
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
    case "settings.get":
      return {
        settings: {
          providers: [
            {
              id: "mock",
              display_name: "Mock Provider",
              protocol: "openai_chat",
              models: [
                { id: "test-model", name: "Test Model", vision: true },
                { id: "fast-model", name: "Fast Model", vision: false },
              ],
            },
            {
              id: "alt",
              display_name: "Alt Provider",
              protocol: "openai_chat",
              models: [{ id: "alt-model", name: "Alt Model", vision: false }],
            },
          ],
        },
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
          ...(state.bot ?? {}),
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
    case "bot.update": {
      const updated = {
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
        ...(state.bot ?? {}),
        ...params,
      };
      state.bot = updated;
      return { bot: updated };
    }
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
  await app.waitFor("id:bot-control-model");
  // Composer affordances share one 34pt baseline, so their centers line up.
  const plus = app.layout("id:bot-composer-plus")!;
  const attach = app.layout("id:bot-composer-attach")!;
  const send = app.layout("id:bot-send")!;
  const input = app.layout("id:bot-composer")!;
  const center = (layout: { y: number; height: number }) => layout.y + layout.height / 2;
  expect(Math.abs(center(plus) - center(send))).toBeLessThanOrEqual(1);
  expect(Math.abs(center(attach) - center(send))).toBeLessThanOrEqual(1);
  expect(Math.abs(center(input) - center(send))).toBeLessThanOrEqual(1);
  expect(Math.abs(plus.y + plus.height / 2 - (send.y + send.height / 2))).toBeLessThanOrEqual(1);
  expect(Math.abs(attach.y + attach.height / 2 - (send.y + send.height / 2))).toBeLessThanOrEqual(1);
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

  // The model picker requires a provider and one of its models.
  await app.press("id:bot-control-model");
  await app.waitFor("Test Model");
  const modelPanel = app.layout("id:bot-picker")!;
  const controls = app.layout("id:bot-controls")!;
  expect(modelPanel.width).toBe(400);
  expect(modelPanel.x + modelPanel.width).toBe(controls.x + controls.width);
  expect(controls.y - (modelPanel.y + modelPanel.height)).toBeGreaterThanOrEqual(4);
  expect(controls.y - (modelPanel.y + modelPanel.height)).toBeLessThanOrEqual(8);
  await app.press("id:bot-model-test-model");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.model === "mock/test-model",
    ),
  );
  expect(app.layout("id:bot-picker")).not.toBeNull();

  // Providers are switched independently of the model list.
  await app.press("id:bot-provider-toggle");
  await app.waitFor("id:bot-provider-alt");
  await app.press("id:bot-provider-alt");
  await app.waitFor("Alt Model");
  await app.press("id:bot-model-alt-model");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.model === "alt/alt-model",
    ),
  );

  // Worker models are separate from Router models and may follow the Router.
  await app.press("id:bot-model-scope-worker");
  await app.waitFor("id:bot-worker-follow");
  await app.wait(300);
  await app.press("id:bot-worker-follow");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.worker_model === "alt/alt-model",
    ),
  );
  await app.wait(300);
  await app.press("id:bot-worker-follow");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.worker_model === "",
    ),
  );
  await app.press("id:bot-picker-apply");
  expect(app.layout("id:bot-picker")).toBeNull();

  // Reasoning effort is a quick composer control like other agent cockpits.
  await app.press("id:bot-control-effort");
  await app.waitFor("当前强度");
  const effortPanel = app.layout("id:bot-picker")!;
  expect(effortPanel.width).toBe(400);
  await app.press("id:bot-effort-high");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.reasoning_effort === "high",
    ),
  );
  await app.press("id:bot-picker-apply");

  await app.press("id:bot-control-approval");
  await app.waitFor("权限模式");
  const approvalPanel = app.layout("id:bot-picker")!;
  expect(approvalPanel.width).toBe(400);
  await app.press("id:bot-permission-full_access");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.approval_mode === "full_access",
    ),
  );
  await app.press("id:bot-picker-apply");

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

test("bot effort follows the selected model and clamps on switch", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    gateway: reasoningGateway(),
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:bot-control-model");
  await app.press("id:bot-control-model");
  await app.waitFor("id:bot-model-deepseek");
  await app.press("id:bot-model-deepseek");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.model === "go/deepseek",
    ),
  );
  await app.press("id:bot-picker-apply");

  await app.waitFor("id:bot-control-effort");
  await app.press("id:bot-control-effort");
  await app.waitFor("当前强度");
  expect(app.layout("id:bot-effort-medium")).toBeNull();
  expect(app.layout("id:bot-effort-max")).not.toBeNull();
  await app.press("id:bot-effort-high");
  await app.waitUntil(() =>
    state.calls.some(
      (call) => call.method === "bot.update" && call.params?.reasoning_effort === "high",
    ),
  );
  await app.press("id:bot-picker-apply");

  await app.press("id:bot-control-model");
  await app.waitFor("id:bot-model-kimi");
  await app.press("id:bot-model-kimi");
  await app.waitUntil(() =>
    state.calls.some(
      (call) =>
        call.method === "bot.update" &&
        call.params?.model === "go/kimi" &&
        call.params?.reasoning_effort === "max",
    ),
  );
  await app.press("id:bot-picker-apply");
  await app.press("id:bot-control-effort");
  await app.waitFor("当前强度");
  expect(app.layout("id:bot-effort-high")).toBeNull();
  expect(app.layout("id:bot-effort-max")).not.toBeNull();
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
  await app.scroll("id:bot-message-list", -20_000);
  await app.waitFor("已到会话开头");
  await app.scroll("id:bot-message-list", -20_000);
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
    // The saved offset may start well into a tall row, so only its upper
    // part needs to remain visible at the top edge.
    return layout !== null && !layout.hidden && layout.y < 260 && layout.y + layout.height > 120;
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

test("desktop rail keeps settings lit for folded workspace screens", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:nav-inbox");
  await app.hover("id:nav-projects");
  await app.wait(900);
  expect(app.texts()).toContain("项目");
  await app.press("nav-settings");
  await app.waitFor("设置");
  await app.press("label:高级");
  await app.waitFor("工作区工具");
  await app.press("label:监控中心");
  await app.waitFor("id:desktop-monitoring-screen");
  expect(app.accessibility("id:nav-settings")?.selected).toBe(true);
});

test("desktop rail is icon-only and the inspector overlays the chat", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:bot-message-list");
  expect(app.layout("id:desktop-rail")?.width).toBe(64);
  const chatWidth = app.layout("id:bot-message-list")?.width ?? 0;
  expect(chatWidth).toBeGreaterThan(0);
  await app.press("id:bot-inspector-toggle");
  await app.waitFor("id:bot-inspector-drawer");
  expect(app.layout("id:bot-message-list")?.width).toBe(chatWidth);
  const chat = app.layout("id:bot-message-list")!;
  const drawer = app.layout("id:bot-inspector-drawer")!;
  expect(drawer.x + drawer.width).toBeGreaterThanOrEqual(chat.x + chat.width - 1);
});

test("model gateway adds a provider, saves a local key and binds a role", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    gateway: emptyGateway(),
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:nav-settings");
  await app.press("id:nav-settings");
  await app.waitFor("设置");
  await app.press("label:模型网关");
  await app.waitFor("id:model-gateway-screen");
  expect(app.texts()).toContain("还没有供应商");
  expect(app.texts()).toContain("还没有供应商");

  await app.press("id:model-provider-add-empty");
  await app.waitFor("id:model-provider-add-screen");
  await app.press("id:model-preset-deepseek");
  await app.waitFor("id:model-provider-new-key");
  await app.type("id:model-provider-new-key", "sk-ui-test");
  await app.press("id:model-provider-create");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.provider.save"),
  );
  const saved = state.calls.find((call) => call.method === "model.provider.save");
  const savedProvider = saved?.params?.provider as Record<string, unknown> | undefined;
  expect(savedProvider?.id).toBe("deepseek");
  expect(saved?.params?.api_key).toBe("sk-ui-test");
  expect(saved?.params?.clear_api_key).toBe(false);

  await app.waitFor("id:model-provider-screen");
  await app.press("id:model-provider-back");
  await app.waitFor("id:model-gateway-screen");
  await app.press("id:model-role-router");
  await app.waitFor("label:选择 deepseek/deepseek-flash");
  await app.press("label:选择 deepseek/deepseek-flash");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.role.set"),
  );
  const bound = state.calls.find((call) => call.method === "model.role.set");
  expect(bound?.params?.role).toBe("router");
  expect(bound?.params?.model).toBe("deepseek/deepseek-flash");
  expect(app.texts()).toContain("角色模型已更新");
});

test("opencode go preset fills the generic compatibility headers", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    gateway: emptyGateway(),
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:nav-settings");
  await app.press("id:nav-settings");
  await app.waitFor("设置");
  await app.press("label:模型网关");
  await app.waitFor("id:model-gateway-screen");
  await app.press("id:model-provider-add-empty");
  await app.waitFor("id:model-provider-add-screen");
  await app.press("id:model-preset-opencode-go");
  await app.waitFor("id:model-provider-new-key");
  await app.type("id:model-provider-new-key", "sk-go");
  await app.press("id:model-provider-create");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.provider.save"),
  );

  const saved = state.calls.find((call) => call.method === "model.provider.save");
  const provider = saved?.params?.provider as Record<string, unknown> | undefined;
  expect(provider?.base_url).toBe("https://opencode.ai/zen/go/v1");
  expect(provider?.session_header).toBe("x-opencode-session");
  expect(provider?.user_agent).toBe("sbot/0.1.0");
  const models = provider?.models as Array<Record<string, unknown>>;
  const deepseek = models.find((model) => model.id === "deepseek-v4.1-flash");
  expect(deepseek?.reasoning).toEqual({
    levels: ["low", "high", "max"],
    default_level: null,
    supports_toggle: false,
    source: "catalog",
  });
  expect(
    (deepseek?.capabilities as Record<string, unknown> | undefined)?.reasoning,
  ).toBe(true);
});

test("model provider detail saves a key, fetches models and tests", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    gateway: gatewayWithProvider(),
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:nav-settings");
  await app.press("id:nav-settings");
  await app.waitFor("设置");
  await app.press("label:模型网关");
  await app.waitFor("id:model-provider-local");
  await app.press("id:model-provider-local");
  await app.waitFor("id:model-provider-screen");

  await app.type("id:model-provider-key", "sk-detail");
  await app.press("id:model-provider-save");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.provider.save"),
  );
  const saved = state.calls.find((call) => call.method === "model.provider.save");
  expect(saved?.params?.api_key).toBe("sk-detail");
  const savedProvider = saved?.params?.provider as Record<string, unknown> | undefined;
  expect(savedProvider?.id).toBe("local");
  expect(savedProvider?.session_header).toBe("x-conversation-id");
  expect(savedProvider?.user_agent).toBe("agent/1.0");

  await app.press("id:model-catalog-fetch");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.catalog.fetch"),
  );
  await app.waitFor("label:添加 deepseek-flash");
  await app.press("label:添加 deepseek-flash");
  await app.press("id:model-provider-save");
  await app.waitUntil(
    () =>
      state.calls.filter((call) => call.method === "model.provider.save").length >= 2,
  );
  const saves = state.calls.filter((call) => call.method === "model.provider.save");
  const models = (saves[1]?.params?.provider as Record<string, unknown> | undefined)?.models;
  const savedModels = models as Array<Record<string, unknown>> | undefined;
  expect(savedModels?.map((model) => model.id)).toContain("deepseek-flash");
  const remoteModel = savedModels?.find((model) => model.id === "deepseek-flash");
  expect(remoteModel?.reasoning).toEqual({
    levels: ["low", "high", "max"],
    default_level: "high",
    supports_toggle: false,
    source: "provider",
  });
  expect(
    (remoteModel?.capabilities as Record<string, unknown> | undefined)?.reasoning,
  ).toBe(true);

  await app.press("label:测试连接");
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.provider.test"),
  );
  await app.waitUntil(() => app.texts().some((text) => text.includes("连接成功")));
});

test("model gateway reorders providers by dragging", async () => {
  const state: MockState = {
    calls: [],
    tasks: [],
    approvals: [],
    gateway: defaultGateway(),
  };
  const app = await open("./App.tsx", {
    width: 1280,
    height: 900,
    platform: "windows",
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:nav-settings");
  await app.press("id:nav-settings");
  await app.waitFor("设置");
  await app.press("label:模型网关");
  await app.waitFor("id:model-provider-mock");
  await app.drag("id:model-provider-mock", { y: 60 });
  await app.waitUntil(() =>
    state.calls.some((call) => call.method === "model.provider.reorder"),
  );
  const reorder = state.calls.find((call) => call.method === "model.provider.reorder");
  expect(reorder?.params?.provider_ids).toEqual(["alt", "mock"]);
});
