import { Text, View, effect, mount, signal } from "nsh";
import { NavPage, NavStack, createNavStack } from "nsh/base";
import { Pressable } from "./components/ui";
import { InboxScreen } from "./screens/InboxScreen";
import { TasksScreen } from "./screens/TasksScreen";
import { NewTaskScreen } from "./screens/NewTaskScreen";
import { TaskDetailScreen } from "./screens/TaskDetailScreen";
import { ApprovalsScreen } from "./screens/ApprovalsScreen";
import { MeScreen } from "./screens/MeScreen";
import { PairingScreen } from "./screens/PairingScreen";
import { clearToken, loadInitialToken } from "./lib/auth";
import { RpcClient, RpcError } from "./lib/rpc";
import { usePolling } from "./lib/poll";
import type { ApprovalListResult, InboxSummary } from "./lib/types";
import { fontSize, palette, radius, space, touchTarget } from "./theme";

type Route = { name: "root" } | { name: "task"; taskId: string } | { name: "new" };
type Tab = "inbox" | "tasks" | "approvals" | "me";

const token = signal<string | null>(null);
const auth = signal<"booting" | "ready" | "pairing">("booting");
const notice = signal<string | null>(null);
const tab = signal<Tab>("inbox");
const inboxBadge = signal(0);
const approvalBadge = signal(0);

const rpc = new RpcClient({ getToken: () => token() });

const inboxNav = createNavStack<Route>([{ name: "root" }]);
const tasksNav = createNavStack<Route>([{ name: "root" }]);
const approvalsNav = createNavStack<Route>([{ name: "root" }]);
const meNav = createNavStack<Route>([{ name: "root" }]);

function resetNavigation() {
  inboxNav.popToRoot();
  tasksNav.popToRoot();
  approvalsNav.popToRoot();
  meNav.popToRoot();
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
  ])
    .then(([summary, approvals]) => {
      const groups = summary.groups ?? [];
      const decision = groups
        .filter((group) =>
          ["needs_decision", "needs_input", "anomaly"].includes(String(group.category)),
        )
        .reduce((total, group) => total + (group.count ?? 0), 0);
      inboxBadge.set(decision);
      approvalBadge.set((approvals.approvals ?? []).filter((item) => item.state === "pending").length);
    })
    .catch((caught: unknown) => {
      if (caught instanceof RpcError && caught.authRequired) handleAuthRequired();
    });
}

function TabButton(props: { name: Tab; label: string; badge: number }) {
  const active = () => tab() === props.name;
  return (
    <Pressable
      testID={`tab-${props.name}`}
      label={props.label}
      role="tab"
      selected={active()}
      onPress={() => tab.set(props.name)}
      style={{
        flex: 1,
        minHeight: touchTarget,
        alignItems: "center",
        justifyContent: "center",
        gap: 3,
        paddingTop: space.xs,
      }}
    >
      <View
        style={{
          width: 32,
          height: 3,
          borderRadius: radius.pill,
          backgroundColor: active() ? palette.accent : "transparent",
        }}
      />
      <Text
        style={{
          fontSize: fontSize.caption + 1,
          fontWeight: 600,
          color: active() ? palette.accent : palette.text2,
        }}
      >
        {props.label}
      </Text>
      {props.badge > 0 ? (
        <View
          style={{
            position: "absolute",
            top: 6,
            right: "28%",
            minWidth: 16,
            height: 16,
            paddingHorizontal: 4,
            borderRadius: radius.pill,
            backgroundColor: palette.red,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Text style={{ fontSize: 9, fontWeight: 600, color: palette.text }}>
            {props.badge > 99 ? "99+" : String(props.badge)}
          </Text>
        </View>
      ) : null}
    </Pressable>
  );
}

function BootingScreen() {
  return (
    <View
      style={{
        flex: 1,
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: palette.bg,
        paddingTop: "env(safe-area-inset-top, 0px)",
      }}
    >
      <Text style={{ fontSize: fontSize.title, fontWeight: 600, color: palette.text }}>SBOT</Text>
      <Text style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>正在连接…</Text>
    </View>
  );
}

function MainShell() {
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <View style={{ flex: 1 }}>
        <If when={tab() === "inbox"}>
          <NavStack state={inboxNav} style={{ flex: 1 }} testID="inbox-nav">
            {(route) =>
              route.name === "task" ? (
                <NavPage title="任务详情" headerVisible={false}>
                  <TaskDetailScreen
                    taskId={route.taskId}
                    rpc={rpc}
                    onBack={() => inboxNav.pop()}
                    onAuthRequired={handleAuthRequired}
                  />
                </NavPage>
              ) : (
                <NavPage title="收件箱" headerVisible={false}>
                  <InboxScreen
                    rpc={rpc}
                    onOpenTask={(taskId) => inboxNav.push({ name: "task", taskId })}
                    onOpenTasks={() => tab.set("tasks")}
                    onAuthRequired={handleAuthRequired}
                  />
                </NavPage>
              )
            }
          </NavStack>
        </If>

        <If when={tab() === "tasks"}>
          <NavStack state={tasksNav} style={{ flex: 1 }} testID="tasks-nav">
            {(route) => {
              if (route.name === "task") {
                return (
                  <NavPage title="任务详情" headerVisible={false}>
                    <TaskDetailScreen
                      taskId={route.taskId}
                      rpc={rpc}
                      onBack={() => tasksNav.pop()}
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
                      onOpenTask={(taskId) => tasksNav.push({ name: "task", taskId })}
                      onAuthRequired={handleAuthRequired}
                    />
                  </NavPage>
                );
              }
              return (
                <NavPage title="任务" headerVisible={false}>
                  <TasksScreen
                    rpc={rpc}
                    onOpenTask={(taskId) => tasksNav.push({ name: "task", taskId })}
                    onNewTask={() => tasksNav.push({ name: "new" })}
                    onAuthRequired={handleAuthRequired}
                  />
                </NavPage>
              );
            }}
          </NavStack>
        </If>

        <If when={tab() === "approvals"}>
          <NavStack state={approvalsNav} style={{ flex: 1 }} testID="approvals-nav">
            {() => (
              <NavPage title="审批" headerVisible={false}>
                <ApprovalsScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
              </NavPage>
            )}
          </NavStack>
        </If>

        <If when={tab() === "me"}>
          <NavStack state={meNav} style={{ flex: 1 }} testID="me-nav">
            {() => (
              <NavPage title="我的" headerVisible={false}>
                <MeScreen
                  rpc={rpc}
                  token={token()}
                  onTokenRefreshed={(value) => token.set(value)}
                  onLogout={handleLogout}
                  onAuthRequired={handleAuthRequired}
                />
              </NavPage>
            )}
          </NavStack>
        </If>
      </View>

      <View
        testID="tab-bar"
        role="tablist"
        style={{
          flexDirection: "row",
          borderTopWidth: 1,
          borderTopColor: palette.line,
          backgroundColor: palette.surface,
          paddingBottom: "env(safe-area-inset-bottom, 0px)",
          paddingHorizontal: space.xs,
        }}
      >
        <TabButton name="inbox" label="收件箱" badge={inboxBadge()} />
        <TabButton name="tasks" label="任务" badge={0} />
        <TabButton name="approvals" label="审批" badge={approvalBadge()} />
        <TabButton name="me" label="我的" badge={0} />
      </View>
    </View>
  );
}

function App() {
  // Restore the host-injected or persisted token once. Without one, the
  // pairing screen takes over and tries `/api/session`.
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
