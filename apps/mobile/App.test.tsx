import { expect, open, test } from "nsh/test";
import type { StubRequest, StubResponse } from "nsh/test";

type RpcCall = { jsonrpc?: string; id?: unknown; method?: string; params?: Record<string, unknown> };

interface MockState {
  calls: RpcCall[];
  tasks: Array<Record<string, unknown>>;
  approvals: Array<Record<string, unknown>>;
  detail?: Record<string, unknown>;
}

function now(): string {
  return new Date().toISOString();
}

function resultFor(method: string, state: MockState): unknown {
  switch (method) {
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
        result: resultFor(String(body.method), state),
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
  await app.press("id:inbox-approval-open-appr_1");
  await app.waitFor("id:approval-detail-screen");
  await app.type("id:approval-code-appr_1", "123456");
  await app.press("id:approval-approve-appr_1");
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
  await app.waitFor("id:tasks-new");
  await app.press("id:tasks-new");
  await app.waitFor("id:new-task-screen");
  await app.type("id:new-task-prompt", "你好 SBOT");
  expect(app.texts()).toContain("7 / 4000");
});

test("wide viewport renders the desktop cockpit shell", async () => {
  const state: MockState = {
    calls: [],
    tasks: [
      {
        id: "task_wide",
        title: "桌面端任务",
        state: "running",
        created_at: now(),
      },
    ],
    approvals: [],
  };
  const app = await open("./App.tsx", {
    width: 1180,
    height: 780,
    storage: { "sbot.mobile.token": "test-token" },
    network: {
      "POST http://127.0.0.1:8787/rpc": rpcHandler(state),
    },
  });
  await app.waitFor("id:desktop-sidebar");
  expect(app.shows("id:desktop-topbar")).toBe(true);
  expect(app.shows("id:desktop-statusbar")).toBe(true);
  expect(app.shows("id:desktop-inspector")).toBe(true);
  expect(app.shows("id:tab-bar")).toBe(false);
  expect(app.texts()).toContain("个人工作区");
});
