// SBOT shared app: the phone remote-control page and the desktop cockpit are
// one NSH view tree. The shell switches on the surface width (960pt): below it
// the design's five-tab phone shell, above it the desktop sidebar cockpit.

import { View, effect, mount, signal, windowSize } from "nsh";
import { LoadingState, T } from "./components/design";
import { DesktopShell, MobileShell, type DesktopTab, type MobileTab } from "./components/shell";
import { InboxScreen } from "./screens/InboxScreen";
import { TasksScreen } from "./screens/TasksScreen";
import { ProjectsScreen } from "./screens/ProjectsScreen";
import { DevicesScreen } from "./screens/DevicesScreen";
import { MeScreen } from "./screens/MeScreen";
import { ApprovalScreen } from "./screens/ApprovalScreen";
import { TaskTakeoverScreen } from "./screens/TaskTakeoverScreen";
import { BriefScreen } from "./screens/BriefScreen";
import { ReceiptScreen } from "./screens/ReceiptScreen";
import { VoiceScreen } from "./screens/VoiceScreen";
import { NewTaskScreen } from "./screens/NewTaskScreen";
import { PairingScreen } from "./screens/PairingScreen";
import { DesktopBotsScreen } from "./screens/desktop/DesktopBotsScreen";
import { DesktopApprovalsScreen } from "./screens/desktop/DesktopApprovalsScreen";
import { DesktopInboxScreen } from "./screens/desktop/DesktopInboxScreen";
import { DesktopPairingScreen } from "./screens/desktop/DesktopPairingScreen";
import { DesktopConnectScreen } from "./screens/desktop/DesktopConnectScreen";
import { DesktopProjectsScreen } from "./screens/desktop/DesktopProjectsScreen";
import { DesktopTasksScreen } from "./screens/desktop/DesktopTasksScreen";
import { DesktopMemoryScreen } from "./screens/desktop/DesktopMemoryScreen";
import { DesktopChannelsScreen } from "./screens/desktop/DesktopChannelsScreen";
import { DesktopDevicesScreen } from "./screens/desktop/DesktopDevicesScreen";
import { DesktopReceiptsScreen } from "./screens/desktop/DesktopReceiptsScreen";
import { DesktopMonitoringScreen } from "./screens/desktop/DesktopMonitoringScreen";
import { DesktopThreadsScreen } from "./screens/desktop/DesktopThreadsScreen";
import { DesktopSettingsScreen } from "./screens/desktop/DesktopSettingsScreen";
import { clearToken, loadInitialToken, saveToken } from "./lib/auth";
import { RpcClient, RpcError, resolveDaemonBase } from "./lib/rpc";
import { usePolling } from "./lib/poll";
import { startSync, stopSync } from "./lib/sync";
import type {
  ApprovalListResult,
  DeviceListResult,
  InboxSummary,
  ServerInfo,
  TaskListResult,
} from "./lib/types";
import { fontSize, palette, setThemeMode } from "./theme";

type MobileOverlay =
  | { name: "approval"; approvalId: string }
  | { name: "task"; taskId: string }
  | { name: "brief" }
  | { name: "receipt"; taskId: string }
  | { name: "voice" }
  | { name: "new" };

const token = signal<string | null>(null);
const auth = signal<"booting" | "ready" | "pairing">("booting");
const notice = signal<string | null>(null);
const mobileTab = signal<MobileTab>("inbox");
const overlay = signal<MobileOverlay | null>(null);
const desktopTab = signal<DesktopTab>("bots");
const desktopRunning = signal(0);
const desktopNeedsYou = signal(0);
const desktopInbox = signal(0);
const desktopTasks = signal(0);
const desktopDevices = signal(0);
const desktopApprovalId = signal<string | null>(null);
const desktopModel = signal<string | null>(null);
const desktopCost = signal("$0.00");
const desktopTunnel = signal(false);
const inboxCount = signal(0);
const desktopTaskId = signal<string | null>(null);

const rpc = new RpcClient({ getToken: () => token() });
const daemon = resolveDaemonBase();

function handleAuthRequired() {
  if (auth() === "pairing") return;
  token.set(null);
  auth.set("pairing");
  notice.set("登录已失效，请重新配对。");
  overlay.set(null);
  void clearToken();
}

function handlePaired(value: string) {
  token.set(value);
  auth.set("ready");
  notice.set(null);
  void saveToken(value);
}

function handleLogout() {
  token.set(null);
  auth.set("pairing");
  notice.set("已退出登录并清除本地令牌。");
  overlay.set(null);
  void clearToken();
}

function loadStats() {
  if (!token()) return;
  Promise.all([
    rpc.call<TaskListResult>("task.list", { limit: 100 }).catch(() => null),
    rpc.call<ApprovalListResult>("approval.list", { state: "pending", limit: 50 }).catch(() => null),
    rpc.call<InboxSummary>("inbox.summary", {}).catch(() => null),
    rpc.call<ServerInfo>("server.info", {}).catch(() => null),
    rpc.call<DeviceListResult>("device.list", {}).catch(() => null),
  ])
    .then(([tasks, approvals, summary, info, devices]) => {
      const list = tasks?.tasks ?? [];
      const pending = approvals?.approvals ?? [];
      desktopRunning.set(
        list.filter((task) =>
          ["proposed", "running", "paused", "waiting_approval", "waiting_input", "blocked"].includes(
            task.state,
          ),
        ).length,
      );
      const groups = summary?.groups ?? [];
      const decisions = groups
        .filter((group) => ["needs_decision", "needs_input", "anomaly"].includes(String(group.category)))
        .reduce((total, group) => total + (group.count ?? 0), 0);
      desktopNeedsYou.set(pending.filter((item) => item.state === "pending").length);
      desktopInbox.set(decisions + pending.length);
      inboxCount.set(decisions + pending.length);
      desktopTasks.set(list.filter((task) => task.state === "running").length);
      desktopDevices.set((devices?.devices ?? []).filter((device) => device.status === "online").length);
      desktopModel.set(info?.model ?? null);
      desktopTunnel.set(Boolean(info?.tunnel && info.tunnel !== "off"));
    })
    .catch((caught: unknown) => {
      if (caught instanceof RpcError && caught.authRequired) handleAuthRequired();
    });
}

function openApproval(approvalId: string) {
  if (windowSize().width >= 960) {
    desktopApprovalId.set(approvalId);
    desktopTab.set("approvals");
  } else {
    overlay.set({ name: "approval", approvalId });
  }
}

function openTask(taskId: string) {
  if (windowSize().width >= 960) {
    desktopTaskId.set(taskId);
    desktopTab.set("tasks");
  } else {
    overlay.set({ name: "task", taskId });
  }
}

function openReceipt(taskId: string) {
  if (windowSize().width >= 960) {
    desktopTab.set("receipts");
  } else {
    overlay.set({ name: "receipt", taskId });
  }
}

/** The narrowed overlay ids: `overlay()` re-reads the signal, so TypeScript
 * cannot keep the `name` check's narrowing across calls. */
function overlayApprovalId(): string {
  const current = overlay();
  return current?.name === "approval" ? current.approvalId : "";
}

function overlayTaskId(): string {
  const current = overlay();
  return current?.name === "task" || current?.name === "receipt" ? current.taskId : "";
}

function MobileDetail() {
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <If when={overlay()?.name === "approval"}>
        <ApprovalScreen
          rpc={rpc}
          approvalId={overlayApprovalId()}
          onBack={() => overlay.set(null)}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={overlay()?.name === "task"}>
        <TaskTakeoverScreen
          rpc={rpc}
          taskId={overlayTaskId()}
          onBack={() => overlay.set(null)}
          onOpenReceipt={openReceipt}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={overlay()?.name === "brief"}>
        <BriefScreen
          rpc={rpc}
          onBack={() => overlay.set(null)}
          onOpenApproval={openApproval}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={overlay()?.name === "receipt"}>
        <ReceiptScreen
          rpc={rpc}
          taskId={overlayTaskId()}
          onBack={() => overlay.set(null)}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={overlay()?.name === "voice"}>
        <VoiceScreen rpc={rpc} onBack={() => overlay.set(null)} onOpenApproval={openApproval} />
      </If>
      <If when={overlay()?.name === "new"}>
        <NewTaskScreen
          rpc={rpc}
          onBack={() => overlay.set(null)}
          onOpenTask={(taskId) => overlay.set({ name: "task", taskId })}
          onAuthRequired={handleAuthRequired}
        />
      </If>
    </View>
  );
}

function MobileMain() {
  return (
    <View style={{ flex: 1, minHeight: 0 }}>
      <If when={mobileTab() === "inbox"}>
        <InboxScreen
          rpc={rpc}
          onOpenTask={openTask}
          onOpenApproval={openApproval}
          onOpenBrief={() => overlay.set({ name: "brief" })}
          onOpenReceipt={openReceipt}
          onOpenVoice={() => overlay.set({ name: "voice" })}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={mobileTab() === "projects"}>
        <ProjectsScreen
          rpc={rpc}
          onOpenProject={() => undefined}
          onNewProject={() => undefined}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={mobileTab() === "tasks"}>
        <TasksScreen
          rpc={rpc}
          onOpenTask={openTask}
          onOpenReceipt={openReceipt}
          onNewTask={() => overlay.set({ name: "new" })}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={mobileTab() === "devices"}>
        <DevicesScreen
          rpc={rpc}
          onOpenPairing={() => handleAuthRequired()}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={mobileTab() === "me"}>
        <MeScreen
          rpc={rpc}
          token={token()}
          onLogout={handleLogout}
          onOpenPairing={() => handleAuthRequired()}
          onOpenVoice={() => overlay.set({ name: "voice" })}
          onAuthRequired={handleAuthRequired}
        />
      </If>
    </View>
  );
}

function DesktopContent() {
  return (
    <View style={{ flex: 1, minHeight: 0 }}>
      <If when={desktopTab() === "pairing"}>
        <DesktopPairingScreen
          rpc={rpc}
          endpoint={daemon}
          onClose={() => desktopTab.set("inbox")}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "bots"}>
        <DesktopBotsScreen
          rpc={rpc}
          onOpenTask={(taskId) => {
            desktopTaskId.set(taskId);
            desktopTab.set("tasks");
          }}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "inbox"}>
        <DesktopInboxScreen
          rpc={rpc}
          onOpenApproval={openApproval}
          onOpenTask={openTask}
          onOpenReceipt={openReceipt}
          onOpenBrief={() => desktopTab.set("brief")}
          onOpenPairing={() => desktopTab.set("pairing")}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "approvals"}>
        <DesktopApprovalsScreen
          rpc={rpc}
          initialApprovalId={desktopApprovalId()}
          onOpenTask={(taskId) => {
            desktopTaskId.set(taskId);
            desktopTab.set("tasks");
          }}
          onOpenReceipt={openReceipt}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "projects"}>
        <DesktopProjectsScreen
          rpc={rpc}
          onOpenTask={(taskId) => {
            desktopTaskId.set(taskId);
            desktopTab.set("tasks");
          }}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "tasks"}>
        <DesktopTasksScreen
          rpc={rpc}
          initialTaskId={desktopTaskId()}
          onOpenTask={(taskId) => desktopTaskId.set(taskId)}
          onNewTask={() => desktopTab.set("new")}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "monitoring"}>
        <DesktopMonitoringScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
      </If>
      <If when={desktopTab() === "threads"}>
        <DesktopThreadsScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
      </If>
      <If when={desktopTab() === "settings"}>
        <DesktopSettingsScreen
          rpc={rpc}
          onAuthRequired={handleAuthRequired}
          onOpenArea={(area) => desktopTab.set(area)}
        />
      </If>
      <If when={desktopTab() === "memory"}>
        <DesktopMemoryScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
      </If>
      <If when={desktopTab() === "channels"}>
        <DesktopChannelsScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
      </If>
      <If when={desktopTab() === "devices"}>
        <DesktopDevicesScreen rpc={rpc} onAuthRequired={handleAuthRequired} />
      </If>
      <If when={desktopTab() === "receipts"}>
        <DesktopReceiptsScreen
          rpc={rpc}
          onOpenTask={(taskId) => {
            desktopTaskId.set(taskId);
            desktopTab.set("tasks");
          }}
          onAuthRequired={handleAuthRequired}
        />
      </If>
      <If when={desktopTab() === "new"}>
        <View style={{ flex: 1, alignItems: "center", paddingTop: 12 }}>
          <View
            style={{
              width: 520,
              height: "100%",
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 18,
              overflow: "hidden",
              backgroundColor: palette.bg,
            }}
          >
            <NewTaskScreen
              rpc={rpc}
              onBack={() => desktopTab.set("tasks")}
              onOpenTask={(taskId) => {
                desktopTaskId.set(taskId);
                desktopTab.set("tasks");
              }}
              onAuthRequired={handleAuthRequired}
            />
          </View>
        </View>
      </If>
      <If when={desktopTab() === "brief"}>
        <View style={{ flex: 1, alignItems: "center", paddingTop: 12 }}>
          <View
            style={{
              width: 430,
              height: "100%",
              borderWidth: 1,
              borderColor: palette.line,
              borderRadius: 18,
              overflow: "hidden",
            }}
          >
            <BriefScreen
              rpc={rpc}
              onBack={() => desktopTab.set("inbox")}
              onOpenApproval={() => desktopTab.set("inbox")}
              onAuthRequired={handleAuthRequired}
            />
          </View>
        </View>
      </If>
    </View>
  );
}

function DesktopMain() {
  return (
    <DesktopShell
      active={desktopTab()}
      onSelect={(tab) => desktopTab.set(tab)}
      onRemote={() => desktopTab.set("pairing")}
      running={desktopRunning()}
      needsYou={desktopNeedsYou()}
      inboxCount={desktopInbox()}
      taskCount={desktopTasks()}
      devicesOnline={desktopDevices()}
      todayCost={desktopCost()}
      tunnelReady={desktopTunnel()}
      daemonUrl={daemon}
      model={desktopModel() ?? undefined}
    >
      <DesktopContent />
    </DesktopShell>
  );
}

function App() {
  usePolling(loadStats);

  // The first poll runs before the stored token resolves, so the header counts
  // and rail badges would stay empty until the next fallback tick. Reload once
  // authentication is ready.
  effect(() => {
    if (auth() === "ready" && token()) loadStats();
  });

  // The event stream follows authentication: pairing has no token, and a
  // logout must close the socket before the pairing screen appears. The
  // desktop host owns the stream; web/mobile opens its own WebSocket.
  effect(() => {
    if (auth() === "ready" && token()) {
      startSync(token());
    } else {
      stopSync();
    }
  });

  // The settings screen owns editing the preference, but it is not mounted at
  // launch. Read the saved appearance once after auth so a "浅色" choice
  // applies to the first screen too.
  effect(() => {
    if (auth() !== "ready" || !token()) return;
    let stopped = false;
    rpc
      .call<{ settings?: Record<string, unknown> }>("settings.get", {})
      .then((result) => {
        if (stopped) return;
        const settings = result.settings ?? {};
        const prefs = (settings.ui_preferences ?? {}) as Record<string, unknown>;
        const appearance = (prefs.appearance ?? {}) as Record<string, unknown>;
        const theme = typeof appearance.theme === "string" ? appearance.theme : "";
        setThemeMode(theme === "浅色" ? "light" : "dark");
      })
      .catch(() => {
        // A failed preference read keeps the dark default.
      });
    return () => {
      stopped = true;
    };
  });

  effect(() => {
    let stopped = false;
    (async () => {
      const stored = await loadInitialToken();
      if (stopped) return;
      if (stored) {
        token.set(stored);
        auth.set("ready");
        return;
      }
      auth.set("pairing");
    })().catch(() => {
      if (!stopped) auth.set("pairing");
    });
    return () => {
      stopped = true;
    };
  });

  return (
    <View
      style={{
        flex: 1,
        backgroundColor: palette.bg,
        paddingTop: "env(safe-area-inset-top, 0px)",
      }}
    >
      {auth() === "booting" ? (
        <View style={{ flex: 1, alignItems: "center", justifyContent: "center", gap: 6 }}>
          <T style={{ fontSize: fontSize.title, fontWeight: 600 }}>SBOT</T>
          <T style={{ fontSize: fontSize.caption, color: palette.text2 }}>正在连接…</T>
        </View>
      ) : null}

      {auth() === "pairing" ? (
        windowSize().width >= 960 ? (
          <DesktopConnectScreen onPaired={handlePaired} />
        ) : (
          <PairingScreen rpc={rpc} notice={notice()} onPaired={handlePaired} />
        )
      ) : null}

      {auth() === "ready" ? (
        windowSize().width >= 960 ? (
          <DesktopMain />
        ) : overlay() ? (
          <MobileDetail />
        ) : (
          <MobileShell
            active={mobileTab()}
            onSelect={(tab) => {
              // The phone exposes five tabs; drawer-only sections open the
              // closest phone surface (the detailed screens stay desktop).
              const mapped: MobileTab =
                tab === "bots" || tab === "approvals"
                  ? "inbox"
                  : tab === "receipts"
                    ? "tasks"
                    : tab === "memory" || tab === "monitoring" || tab === "settings"
                      ? "me"
                      : tab;
              mobileTab.set(mapped);
            }}
            badges={{ inbox: inboxCount() }}
          >
            <MobileMain />
          </MobileShell>
        )
      ) : null}
    </View>
  );
}

mount(App);
