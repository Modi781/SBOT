import { Scroll, Text, View, effect, mount, signal } from "nsh";
import { NavPage, NavStack, createNavStack } from "nsh/base";
import {
  BrandMark,
  Button,
  Card,
  DesktopSidebar,
  DesktopStatusBar,
  DesktopTopBar,
  Dot,
  Icon,
  MobileTabBar,
  Pressable,
  ProgressBar,
  color,
  isWide,
  pagePadding,
  palette,
  space,
  type MobileTab,
  type NavKey,
} from "./components/ui";
import { ApprovalDetailScreen } from "./screens/ApprovalDetailScreen";
import { BriefScreen } from "./screens/BriefScreen";
import { DevicesScreen } from "./screens/DevicesScreen";
import { InboxScreen } from "./screens/InboxScreen";
import { MeScreen } from "./screens/MeScreen";
import { NewTaskScreen } from "./screens/NewTaskScreen";
import { PairingScreen } from "./screens/PairingScreen";
import { ProjectsScreen } from "./screens/ProjectsScreen";
import { TaskDetailScreen } from "./screens/TaskDetailScreen";
import { TasksScreen } from "./screens/TasksScreen";
import { clearToken, loadInitialToken } from "./lib/auth";
import { RpcClient, RpcError } from "./lib/rpc";
import { usePolling } from "./lib/poll";
import type {
  ApprovalListResult,
  Brief,
  DeviceListResult,
  InboxSummary,
  Task,
  TaskListResult,
} from "./lib/types";
import { formatCost } from "./lib/labels";

type Route =
  | { name: "root" }
  | { name: "task"; taskId: string }
  | { name: "approval"; taskId: string; approvalId: string }
  | { name: "new" }
  | { name: "brief" };

const token = signal<string | null>(null);
const auth = signal<"booting" | "ready" | "pairing">("booting");
const notice = signal<string | null>(null);
const tab = signal<MobileTab>("inbox");
const desktopSection = signal<NavKey | null>(null);
const inspectorOpen = signal(true);
const inboxBadge = signal(0);
const approvalBadge = signal(0);
const runningCount = signal(0);
const deviceCount = signal(0);
const dayCost = signal(0);
const summary = signal<InboxSummary | null>(null);

const rpc = new RpcClient({ getToken: () => token() });

const inboxNav = createNavStack<Route>([{ name: "root" }]);
const tasksNav = createNavStack<Route>([{ name: "root" }]);
const projectsNav = createNavStack<Route>([{ name: "root" }]);
const devicesNav = createNavStack<Route>([{ name: "root" }]);
const meNav = createNavStack<Route>([{ name: "root" }]);

const STACKS: Record<MobileTab, ReturnType<typeof createNavStack<Route>>> = {
  inbox: inboxNav,
  projects: projectsNav,
  tasks: tasksNav,
  devices: devicesNav,
  me: meNav,
};

function resetNavigation() {
  for (const stack of Object.values(STACKS)) stack.popToRoot();
  desktopSection.set(null);
  tab.set("inbox");
}

function handleAuthRequired() {
  if (auth() === "pairing") return;
  token.set(null);
  auth.set("pairing");
  notice.set("登录已失效，请重新配对。");
  resetNavigation();
  void clearToken();
}

function handlePaired(value: string) {
  token.set(value);
  auth.set("ready");
  notice.set(null);
  resetNavigation();
}

function handleLogout() {
  token.set(null);
  auth.set("pairing");
  notice.set("已退出登录并清除本地令牌。");
  resetNavigation();
}

function loadBadges() {
  if (!token()) return;
  Promise.all([
    rpc.call<InboxSummary>("inbox.summary", {}),
    rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }),
    rpc.call<TaskListResult>("task.list", { limit: 100 }),
    rpc.call<DeviceListResult>("device.list", {}).catch(() => ({ devices: [] })),
    rpc.call<Brief>("brief.get", {}).catch(() => null),
  ])
    .then(([summaryResult, approvals, taskResult, devices, brief]) => {
      summary.set(summaryResult);
      const pending = (approvals.approvals ?? []).filter((item) => item.state === "pending");
      approvalBadge.set(pending.length);
      const awaitingInput = (taskResult.tasks ?? []).filter(
        (task) => task.state === "waiting_input" || task.state === "blocked",
      ).length;
      // Overview categories may already include the pending approval, so
      // count the two inbox actions directly instead of adding both.
      inboxBadge.set(pending.length + awaitingInput);
      runningCount.set(
        (taskResult.tasks ?? []).filter((task) => task.state === "running").length,
      );
      deviceCount.set((devices.devices ?? []).filter((device) => device.status === "online").length);
      dayCost.set(brief?.cost_micros ?? 0);
    })
    .catch((caught: unknown) => {
      if (caught instanceof RpcError && caught.authRequired) handleAuthRequired();
    });
}

function selectTab(next: MobileTab) {
  desktopSection.set(null);
  if (tab() === next) {
    STACKS[next].popToRoot();
    return;
  }
  tab.set(next);
}

function selectNav(key: NavKey) {
  if (key === "settings") {
    desktopSection.set(null);
    tab.set("me");
    return;
  }
  if (key === "inbox" || key === "projects" || key === "tasks" || key === "devices") {
    desktopSection.set(null);
    if (tab() === key) STACKS[key].popToRoot();
    else tab.set(key);
    return;
  }
  desktopSection.set(key);
}

function activeNav(): NavKey {
  const explicit = desktopSection();
  if (explicit) return explicit;
  return tab() === "me" ? "settings" : (tab() as NavKey);
}

function BootingScreen() {
  return (
    <View
      style={{
        flex: 1,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: palette.bg,
        gap: 12,
      }}
    >
      <BrandMark size={42} />
      <Text style={{ fontSize: 20, fontWeight: 700, color: palette.text }}>SBOT</Text>
      <Text style={{ fontSize: 14, color: palette.text2 }}>正在连接工作区…</Text>
    </View>
  );
}

const PLACEHOLDERS: Record<string, { title: string; description: string }> = {
  monitor: {
    title: "监控",
    description: "运行健康、成本、预算与 Watchdog 事件将在 M2 汇总到这里。",
  },
  threads: {
    title: "线程",
    description: "会话线程与来源聚合将在 M2 开放；当前可通过任务时间线查看完整执行轨迹。",
  },
  memory: {
    title: "记忆",
    description: "长期记忆、上下文包与向量索引管理将在 M2 开放。",
  },
  channels: {
    title: "信道",
    description: "邮件、IM 与日历信道接入将在 M2 开放。",
  },
};

function PlaceholderScreen(props: { section: NavKey; onOpenTasks: () => void }) {
  const info = PLACEHOLDERS[String(props.section)] ?? PLACEHOLDERS.monitor;
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <View
        style={{
          paddingHorizontal: pagePadding(true),
          paddingTop: space.lg,
          paddingBottom: space.md,
          gap: 4,
        }}
      >
        <Text style={{ fontSize: 12, color: palette.text3 }}>个人工作区 / {info.title}</Text>
        <Text style={{ fontSize: 25, lineHeight: 31, fontWeight: 600, color: palette.text }}>
          {info.title}
        </Text>
        <Text style={{ fontSize: 12.5, color: palette.text2 }}>{info.description}</Text>
      </View>
      <View style={{ paddingHorizontal: pagePadding(true), maxWidth: 720, gap: 12 }}>
        <Card tone="accent">
          <Text style={{ fontSize: 14, fontWeight: 600, color: palette.text }}>
            这个工作区将在 M2 补齐
          </Text>
          <Text style={{ fontSize: 12, lineHeight: 19, color: palette.text2 }}>
            当前版本优先保证收件箱、任务、审批、回执与设备闭环可用。未实现的入口不会伪装成可用功能，
            也不会用假数据填充图表。
          </Text>
          <Button label="回到任务" onPress={props.onOpenTasks} kind="primary" />
        </Card>
      </View>
    </View>
  );
}

function Inspector(props: {
  onOpenBrief: () => void;
  onOpenDevices: () => void;
}) {
  const wide = isWide();
  if (!wide || !inspectorOpen()) return null;
  return (
    <View
      testID="desktop-inspector"
      style={{
        width: 296,
        borderLeftWidth: 1,
        borderLeftColor: palette.line,
        backgroundColor: color.overlay,
      }}
    >
      <View
        style={{
          height: 44,
          paddingHorizontal: 14,
          flexDirection: "row",
          alignItems: "center",
          borderBottomWidth: 1,
          borderBottomColor: palette.line,
        }}
      >
        <Text style={{ flex: 1, fontSize: 12, fontWeight: 600, color: palette.text2 }}>
          上下文检查器
        </Text>
        <Pressable
          label="关闭检查器"
          onPress={() => inspectorOpen.set(false)}
          style={{ width: 28, height: 28, alignItems: "center", justifyContent: "center" }}
        >
          <Icon name="close" size={15} color={palette.text3} />
        </Pressable>
      </View>
      <Scroll style={{ flex: 1 }}>
        <View style={{ padding: 14, gap: 10 }}>
          <Card tone="accent">
            <Text style={{ fontSize: 10.5, color: palette.accent, letterSpacing: 0.8, fontWeight: 600 }}>
              今日概览
            </Text>
            <Text style={{ fontSize: 16, fontWeight: 600, color: palette.text }}>
              {inboxBadge() > 0 ? `${inboxBadge()} 项需要你` : "收件箱已清空"}
            </Text>
            <Text style={{ fontSize: 11.5, lineHeight: 18, color: palette.text2 }}>
              {runningCount()} 个任务运行中 · {approvalBadge()} 个审批等待确认。
            </Text>
            <Button label="打开每日简报" compact kind="primary" onPress={props.onOpenBrief} />
          </Card>

          <Card>
            <View style={{ flexDirection: "row", alignItems: "center" }}>
              <Text style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>注意力预算</Text>
              <Text style={{ fontSize: 11.5, fontWeight: 600, color: palette.text }}>
                {summary()?.interruptions_today ?? 0} / {summary()?.interruption_budget ?? 5}
              </Text>
            </View>
            <ProgressBar
              value={
                (summary()?.interruptions_today ?? 0) /
                Math.max(1, summary()?.interruption_budget ?? 5)
              }
            />
            <Text style={{ fontSize: 10.5, color: palette.text3 }}>免打扰 22:00–08:00</Text>
          </Card>

          <Card>
            <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
              <Dot size={6} color={deviceCount() > 0 ? palette.green : palette.text3} />
              <Text style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>执行设备</Text>
              <Text style={{ fontSize: 11.5, fontWeight: 600, color: palette.text }}>
                {deviceCount()} 在线
              </Text>
            </View>
            <Text style={{ fontSize: 10.5, lineHeight: 16, color: palette.text3 }}>
              M1 单机模式 · 高风险动作仍需审批
            </Text>
            <Button label="查看设备" compact kind="quiet" onPress={props.onOpenDevices} />
          </Card>

          <Card>
            <View style={{ flexDirection: "row", alignItems: "center" }}>
              <Text style={{ flex: 1, fontSize: 11.5, color: palette.text2 }}>今日成本</Text>
              <Text style={{ fontSize: 14, fontWeight: 600, color: palette.accent }}>
                {formatCost(dayCost())}
              </Text>
            </View>
            <Text style={{ fontSize: 10.5, color: palette.text3 }}>
              按任务预算累计 · 审计可导出
            </Text>
          </Card>

          <Card tone="quiet">
            <Text style={{ fontSize: 10.5, color: palette.text3, lineHeight: 16 }}>
              提示：审批、回执和任务状态由 daemon 实时投影；桌面与移动端共享同一份数据。
            </Text>
          </Card>
        </View>
      </Scroll>
    </View>
  );
}

function MainShell() {
  const wide = isWide();
  const section = activeNav();
  const detailOpen = (): boolean => {
    const routes = STACKS[tab()].routes();
    const top = routes[routes.length - 1];
    return top ? top.name !== "root" : false;
  };

  function openBrief(stack: ReturnType<typeof createNavStack<Route>>) {
    stack.push({ name: "brief" });
  }

  function openTasks() {
    desktopSection.set(null);
    tab.set("tasks");
  }

  function openApproval(
    stack: ReturnType<typeof createNavStack<Route>>,
    taskId: string,
    approvalId: string,
  ) {
    stack.push({ name: "approval", taskId, approvalId });
  }

  function openTask(stack: ReturnType<typeof createNavStack<Route>>, taskId: string) {
    stack.push({ name: "task", taskId });
  }

  function renderInbox() {
    return (
      <NavStack state={inboxNav} style={{ flex: 1 }} testID="inbox-nav">
        {(route) => {
          if (route.name === "task") {
            return (
              <NavPage title="任务详情" headerVisible={false}>
                <TaskDetailScreen
                  taskId={route.taskId}
                  rpc={rpc}
                  onBack={() => inboxNav.pop()}
                  onOpenApproval={(taskId, approvalId) => openApproval(inboxNav, taskId, approvalId)}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "approval") {
            return (
              <NavPage title="审批请求" headerVisible={false}>
                <ApprovalDetailScreen
                  taskId={route.taskId}
                  approvalId={route.approvalId}
                  rpc={rpc}
                  onBack={() => inboxNav.pop()}
                  onChanged={loadBadges}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "brief") {
            return (
              <NavPage title="每日简报" headerVisible={false}>
                <BriefScreen
                  rpc={rpc}
                  onBack={() => inboxNav.pop()}
                  onOpenApproval={(taskId, approvalId) => openApproval(inboxNav, taskId, approvalId)}
                  onOpenTask={(taskId) => openTask(inboxNav, taskId)}
                  onOpenTasks={openTasks}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          return (
            <NavPage title="收件箱" headerVisible={false}>
              <InboxScreen
                rpc={rpc}
                onOpenTask={(taskId) => openTask(inboxNav, taskId)}
                onOpenApproval={(taskId, approvalId) => openApproval(inboxNav, taskId, approvalId)}
                onOpenTasks={openTasks}
                onOpenDevices={() => selectTab("devices")}
                onOpenBrief={() => openBrief(inboxNav)}
                onAuthRequired={handleAuthRequired}
              />
            </NavPage>
          );
        }}
      </NavStack>
    );
  }

  function renderTasks() {
    return (
      <NavStack state={tasksNav} style={{ flex: 1 }} testID="tasks-nav">
        {(route) => {
          if (route.name === "task") {
            return (
              <NavPage title="任务详情" headerVisible={false}>
                <TaskDetailScreen
                  taskId={route.taskId}
                  rpc={rpc}
                  onBack={() => tasksNav.pop()}
                  onOpenApproval={(taskId, approvalId) => openApproval(tasksNav, taskId, approvalId)}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "approval") {
            return (
              <NavPage title="审批请求" headerVisible={false}>
                <ApprovalDetailScreen
                  taskId={route.taskId}
                  approvalId={route.approvalId}
                  rpc={rpc}
                  onBack={() => tasksNav.pop()}
                  onChanged={loadBadges}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "new") {
            return (
              <NavPage title="新建任务" headerVisible={false}>
                <NewTaskScreen
                  rpc={rpc}
                  onBack={() => tasksNav.pop()}
                  onOpenTask={(taskId) => openTask(tasksNav, taskId)}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          return (
            <NavPage title="任务" headerVisible={false}>
              <TasksScreen
                rpc={rpc}
                onOpenTask={(taskId) => openTask(tasksNav, taskId)}
                onOpenApproval={(taskId, approvalId) => openApproval(tasksNav, taskId, approvalId)}
                onNewTask={() => tasksNav.push({ name: "new" })}
                onOpenDevices={() => selectTab("devices")}
                onAuthRequired={handleAuthRequired}
              />
            </NavPage>
          );
        }}
      </NavStack>
    );
  }

  function renderMe() {
    return (
      <NavStack state={meNav} style={{ flex: 1 }} testID="me-nav">
        {(route) => {
          if (route.name === "brief") {
            return (
              <NavPage title="每日简报" headerVisible={false}>
                <BriefScreen
                  rpc={rpc}
                  onBack={() => meNav.pop()}
                  onOpenApproval={(taskId, approvalId) => openApproval(meNav, taskId, approvalId)}
                  onOpenTask={(taskId) => openTask(meNav, taskId)}
                  onOpenTasks={openTasks}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "task") {
            return (
              <NavPage title="任务详情" headerVisible={false}>
                <TaskDetailScreen
                  taskId={route.taskId}
                  rpc={rpc}
                  onBack={() => meNav.pop()}
                  onOpenApproval={(taskId, approvalId) => openApproval(meNav, taskId, approvalId)}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          if (route.name === "approval") {
            return (
              <NavPage title="审批请求" headerVisible={false}>
                <ApprovalDetailScreen
                  taskId={route.taskId}
                  approvalId={route.approvalId}
                  rpc={rpc}
                  onBack={() => meNav.pop()}
                  onChanged={loadBadges}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            );
          }
          return (
            <NavPage title="我的" headerVisible={false}>
              <MeScreen
                rpc={rpc}
                token={token()}
                onTokenRefreshed={(value) => token.set(value)}
                onLogout={handleLogout}
                onOpenDevices={() => selectTab("devices")}
                onOpenBrief={() => openBrief(meNav)}
                onAuthRequired={handleAuthRequired}
              />
            </NavPage>
          );
        }}
      </NavStack>
    );
  }

  function renderDevices() {
    return (
      <NavStack state={devicesNav} style={{ flex: 1 }} testID="devices-nav">
        {() => (
          <NavPage title="设备" headerVisible={false}>
            <DevicesScreen rpc={rpc} onOpenTasks={openTasks} onAuthRequired={handleAuthRequired} />
          </NavPage>
        )}
      </NavStack>
    );
  }

  function renderProjects() {
    return (
      <NavStack state={projectsNav} style={{ flex: 1 }} testID="projects-nav">
        {() => (
          <NavPage title="项目" headerVisible={false}>
            <ProjectsScreen
              onOpenTasks={openTasks}
              onNewTask={() => {
                tab.set("tasks");
                tasksNav.push({ name: "new" });
              }}
            />
          </NavPage>
        )}
      </NavStack>
    );
  }

  const content = () => {
    if (wide && desktopSection()) {
      return <PlaceholderScreen section={desktopSection()!} onOpenTasks={openTasks} />;
    }
    switch (tab()) {
      case "tasks":
        return renderTasks();
      case "projects":
        return renderProjects();
      case "devices":
        return renderDevices();
      case "me":
        return renderMe();
      default:
        return renderInbox();
    }
  };

  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      {wide ? (
        <DesktopTopBar
          activeTasks={runningCount()}
          onSearch={openTasks}
          onSettings={() => selectNav("settings")}
          onNotifications={() => {
            tab.set("inbox");
            inboxNav.push({ name: "brief" });
          }}
          onRemote={() => selectTab("devices")}
          onProfile={() => selectTab("me")}
        />
      ) : null}
      <View style={{ flex: 1, flexDirection: "row" }}>
        {wide ? (
          <DesktopSidebar
            active={section}
            onSelect={selectNav}
            inboxCount={inboxBadge()}
            taskCount={runningCount()}
            interruptions={summary()?.interruptions_today ?? 0}
            budget={summary()?.interruption_budget ?? 5}
            device="本机"
          />
        ) : null}
        <View style={{ flex: 1, minWidth: 0 }}>{content()}</View>
        {wide && inspectorOpen() && !desktopSection() ? (
          <Inspector
            onOpenBrief={() => {
              tab.set("inbox");
              inboxNav.push({ name: "brief" });
            }}
            onOpenDevices={() => selectTab("devices")}
          />
        ) : null}
      </View>
      {wide ? (
        <DesktopStatusBar
          activeTasks={runningCount()}
          pendingApprovals={approvalBadge()}
          interruptions={summary()?.interruptions_today ?? 0}
          budget={summary()?.interruption_budget ?? 5}
          devicesOnline={deviceCount()}
          cost={formatCost(dayCost())}
          connected={Boolean(token())}
        />
      ) : detailOpen() ? null : (
        <MobileTabBar
          active={tab()}
          onSelect={selectTab}
          inboxBadge={inboxBadge()}
          taskBadge={runningCount()}
        />
      )}
    </View>
  );
}

function App() {
  effect(() => {
    let stopped = false;
    (async () => {
      const stored = await loadInitialToken();
      if (stopped) return;
      if (stored) {
        token.set(stored);
        auth.set("ready");
      } else {
        auth.set("pairing");
      }
    })().catch(() => {
      if (!stopped) auth.set("pairing");
    });
    return () => {
      stopped = true;
    };
  });

  usePolling(loadBadges);
  // The first poll can run before the token is restored. Reload as soon as
  // the app becomes ready so the shell counters are not stale for 3 seconds.
  effect(() => {
    if (auth() === "ready" && token()) loadBadges();
  });

  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <If when={auth() === "booting"}>
        <BootingScreen />
      </If>
      <If when={auth() === "pairing"}>
        <PairingScreen notice={notice()} onPaired={handlePaired} />
      </If>
      <If when={auth() === "ready"}>
        <MainShell />
      </If>
    </View>
  );
}

mount(App);
