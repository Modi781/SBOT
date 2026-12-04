// Platform shells: the desktop cockpit chrome and the phone remote-control
// chrome. Screens only render their content; navigation and status live here.

import { View, type JSX, windowSize } from "nsh";
import { Icon, type IconName } from "./icons";
import { Avatar, Badge, IconButton, Mono, Pressable, StatusDot, T } from "./design";
import { fontFamily, fontSize, palette, radius, space } from "../theme";

export type DesktopTab =
  | "bots"
  | "inbox"
  | "projects"
  | "tasks"
  | "monitoring"
  | "threads"
  | "memory"
  | "channels"
  | "devices"
  | "settings"
  | "pairing"
  | "receipts"
  | "brief"
  | "new";

const desktopNav: { id: DesktopTab; label: string; icon: IconName }[] = [
  { id: "bots", label: "Bot", icon: "message-square" },
  { id: "inbox", label: "收件箱", icon: "inbox" },
  { id: "projects", label: "项目", icon: "folder" },
  { id: "tasks", label: "任务", icon: "list-checks" },
  { id: "monitoring", label: "监控", icon: "activity" },
  { id: "threads", label: "线程", icon: "git-branch" },
  { id: "memory", label: "记忆", icon: "brain" },
  { id: "channels", label: "信道", icon: "radio" },
  { id: "devices", label: "设备", icon: "monitor" },
  { id: "settings", label: "设置", icon: "settings" },
];

export function isDesktopLayout() {
  return windowSize().width >= 960;
}

function TopBar(props: {
  onRemote: () => void;
  onSettings: () => void;
  onNewTask: () => void;
  running: number;
  needsYou: number;
}) {
  return (
    <View
      style={{
        height: 56,
        flexDirection: "row",
        alignItems: "center",
        gap: 14,
        paddingHorizontal: 20,
        backgroundColor: palette.bg,
        borderBottomWidth: 1,
        borderBottomColor: palette.line,
      }}
    >
      <View
        style={{
          width: 26,
          height: 26,
          borderRadius: 7,
          backgroundColor: palette.accent,
          alignItems: "center",
          justifyContent: "center",
        }}
      >
        <Icon name="hexagon" size={14} color={palette.accentInk} />
      </View>
      <Pressable
        role="button"
        label="切换工作区"
        style={{
          minHeight: 0,
          minWidth: 0,
          flexDirection: "row",
          alignItems: "center",
          gap: 6,
          paddingHorizontal: 8,
          paddingVertical: 5,
          backgroundColor: palette.surface,
          borderRadius: 7,
        }}
      >
        <T style={{ fontSize: fontSize.subtitle, fontWeight: 500 }}>个人工作区</T>
        <Icon name="chevron-down" size={13} color={palette.text3} />
      </Pressable>
      <View
        style={{
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 9,
          paddingVertical: 5,
          borderRadius: 7,
          backgroundColor: palette.greenSoft,
          borderWidth: 1,
          borderColor: "#1D3A2C",
        }}
      >
        <StatusDot color={palette.green} size={6} />
        <T style={{ fontSize: fontSize.body, fontWeight: 500, color: palette.green }}>
          {`Agent 在线 · ${props.running} 运行中`}
        </T>
      </View>
      <View style={{ flex: 1 }} />
      <Pressable
        role="button"
        label="快速指令"
        testID="top-quick"
        onPress={props.onNewTask}
        style={{
          width: 330,
          height: 32,
          flexDirection: "row",
          alignItems: "center",
          gap: 8,
          paddingHorizontal: 10,
          backgroundColor: palette.surface,
          borderRadius: 8,
          borderWidth: 1,
          borderColor: palette.line,
        }}
      >
        <Icon name="search" size={14} color={palette.text3} />
        <T style={{ flex: 1, fontSize: fontSize.body, color: palette.text3 }}>
          快速指令、任务或 @设备
        </T>
        <View
          style={{
            backgroundColor: palette.surface3,
            borderRadius: radius.xs,
            paddingHorizontal: 5,
            paddingVertical: 2,
          }}
        >
          <Mono style={{ fontSize: fontSize.micro, color: palette.text3 }}>⌘K</Mono>
        </View>
      </Pressable>
      <Pressable
        role="button"
        label="打开远程控制配对"
        testID="top-remote"
        onPress={props.onRemote}
        style={{
          minHeight: 0,
          minWidth: 0,
          flexDirection: "row",
          alignItems: "center",
          gap: 7,
          paddingHorizontal: 10,
          paddingVertical: 6,
          borderRadius: 7,
          borderWidth: 1,
          borderColor: palette.lineStrong,
        }}
      >
        <Icon name="smartphone" size={14} color={palette.accent} />
        <T style={{ fontSize: fontSize.body, fontWeight: 500 }}>远程控制</T>
        <StatusDot color={palette.green} />
      </Pressable>
      <View style={{ minWidth: 32, height: 32, justifyContent: "center", alignItems: "center" }}>
        <IconButton icon="bell" label={`通知 ${props.needsYou} 项`} />
        {props.needsYou > 0 ? (
          <StatusDot
            color={palette.accent}
            style={{ position: "absolute", top: 5, right: 5 }}
          />
        ) : null}
      </View>
      <IconButton icon="settings" label="设置" onPress={props.onSettings} />
      <Avatar initial="M" />
    </View>
  );
}

function BudgetCard() {
  return (
    <View
      style={{
        backgroundColor: palette.surface2,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: palette.line,
        padding: 12,
        gap: 9,
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
        <T style={{ fontSize: fontSize.caption + 1, color: palette.text2 }}>今日打断</T>
        <Mono style={{ fontSize: fontSize.caption, color: palette.accent }}>1 / 5</Mono>
      </View>
      <View style={{ flexDirection: "row", gap: 3 }}>
        <View style={{ flex: 1, height: 3, borderRadius: 2, backgroundColor: palette.accent }} />
        <View style={{ flex: 1, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
        <View style={{ flex: 1, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
        <View style={{ flex: 1, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
        <View style={{ flex: 1, height: 3, borderRadius: 2, backgroundColor: palette.surface3 }} />
      </View>
      <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>免打扰 22:00 开始</T>
    </View>
  );
}

function Sidebar(props: {
  active: DesktopTab;
  onSelect: (tab: DesktopTab) => void;
  inboxCount: number;
  taskCount: number;
}) {
  return (
    <View
      style={{
        width: 216,
        flexShrink: 0,
        backgroundColor: palette.surface,
        borderRightWidth: 1,
        borderRightColor: palette.line,
        paddingHorizontal: 12,
        paddingVertical: 16,
        gap: 2,
      }}
    >
      {desktopNav.map((item) => {
        const active = props.active === item.id;
        return (
          <Pressable
            testID={`nav-${item.id}`}
            role="tab"
            selected={active}
            label={item.label}
            onPress={() => props.onSelect(item.id)}
            style={{
              height: 36,
              minHeight: 36,
              flexDirection: "row",
              alignItems: "center",
              gap: 10,
              paddingHorizontal: 10,
              borderRadius: 7,
              backgroundColor: active ? palette.surface3 : "transparent",
            }}
            hoverStyle={{ backgroundColor: palette.surface2 }}
          >
            <Icon name={item.icon} size={15} color={active ? palette.accent : palette.text3} />
            <T
              style={{
                fontSize: fontSize.subtitle,
                fontWeight: active ? 600 : 400,
                color: active ? palette.text : palette.text2,
              }}
            >
              {item.label}
            </T>
            {item.id === "inbox" && props.inboxCount > 0 ? (
              <View style={{ flex: 1, alignItems: "flex-end" }}>
                <Badge
                  label={String(props.inboxCount)}
                  color={active ? palette.accentInk : palette.text2}
                  background={active ? palette.accent : palette.surface3}
                  style={{ paddingHorizontal: 5, paddingVertical: 1 }}
                />
              </View>
            ) : null}
            {item.id === "tasks" && props.taskCount > 0 ? (
              <View style={{ flex: 1, alignItems: "flex-end" }}>
                <Badge
                  label={String(props.taskCount)}
                  color={active ? palette.accentInk : palette.text2}
                  background={active ? palette.accent : palette.surface3}
                  style={{ paddingHorizontal: 5, paddingVertical: 1 }}
                />
              </View>
            ) : null}
          </Pressable>
        );
      })}
      <View style={{ flex: 1 }} />
      <BudgetCard />
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8, paddingTop: 10, paddingHorizontal: 2 }}>
        <View
          style={{
            width: 26,
            height: 26,
            borderRadius: 7,
            backgroundColor: palette.surface3,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="cpu" size={14} color={palette.text2} />
        </View>
        <View style={{ flex: 1 }}>
          <T style={{ fontSize: fontSize.caption + 1, fontWeight: 500 }}>MacBook Pro</T>
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>本机 · 在线</T>
        </View>
        <StatusDot color={palette.green} />
      </View>
    </View>
  );
}

export function DesktopShell(props: {
  active: DesktopTab;
  onSelect: (tab: DesktopTab) => void;
  onRemote: () => void;
  running: number;
  needsYou: number;
  inboxCount: number;
  taskCount: number;
  devicesOnline: number;
  todayCost: string;
  tunnelReady: boolean;
  daemonUrl: string;
  model?: string;
  children: JSX.Element;
}) {
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <TopBar
        onRemote={props.onRemote}
        onSettings={() => props.onSelect("settings")}
        onNewTask={() => props.onSelect("new")}
        running={props.running}
        needsYou={props.needsYou}
      />
      <View style={{ flex: 1, flexDirection: "row" }}>
        <Sidebar
          active={props.active}
          onSelect={props.onSelect}
          inboxCount={props.inboxCount}
          taskCount={props.taskCount}
        />
        <View style={{ flex: 1, minWidth: 0 }}>{props.children}</View>
      </View>
      <View
        style={{
          height: 32,
          flexDirection: "row",
          alignItems: "center",
          gap: 16,
          paddingHorizontal: 16,
          backgroundColor: palette.surface,
          borderTopWidth: 1,
          borderTopColor: palette.line,
        }}
      >
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {`运行中 ${props.running}`}
        </Mono>
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {`待审批 ${props.needsYou}`}
        </Mono>
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>今日打断 1/5</Mono>
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {`设备 ${props.devicesOnline} 在线`}
        </Mono>
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {`今日成本 ${props.todayCost}`}
        </Mono>
        <View style={{ flex: 1 }} />
        {props.model ? (
          <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
            {`模型 ${props.model}`}
          </Mono>
        ) : null}
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {props.daemonUrl}
        </Mono>
        <StatusDot color={props.tunnelReady ? palette.green : palette.text3} />
        <Mono style={{ fontSize: fontSize.caption, color: palette.text3 }}>
          {props.tunnelReady ? "TLS 已连接 · Watchdog 正常" : "仅本机 · 未开启隧道"}
        </Mono>
      </View>
    </View>
  );
}

function PhoneStatusBar() {
  const now = new Date();
  const time = `${now.getHours()}:${String(now.getMinutes()).padStart(2, "0")}`;
  return (
    <View
      style={{
        height: 52,
        paddingHorizontal: 24,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
      }}
    >
      <T style={{ fontSize: 13, fontWeight: 600, color: palette.text }}>{time}</T>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
        <Icon name="signal" size={14} color={palette.text} />
        <Icon name="wifi" size={14} color={palette.text} />
        <Icon name="battery-full" size={14} color={palette.text} />
      </View>
    </View>
  );
}

export type MobileTab = "inbox" | "projects" | "tasks" | "devices" | "me";

const mobileTabs: { id: MobileTab; label: string; icon: IconName }[] = [
  { id: "inbox", label: "收件箱", icon: "inbox" },
  { id: "projects", label: "项目", icon: "folder" },
  { id: "tasks", label: "任务", icon: "list-checks" },
  { id: "devices", label: "设备", icon: "monitor-smartphone" },
  { id: "me", label: "我", icon: "user-round" },
];

export function MobileTabBar(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
}) {
  return (
    <View
      style={{
        paddingHorizontal: 16,
        paddingTop: 8,
        paddingBottom: 14,
      }}
    >
      <View
        testID="tab-bar"
        style={{
          height: 56,
          backgroundColor: "#14171BF2",
          borderRadius: 28,
          padding: 6,
          flexDirection: "row",
          alignItems: "center",
          boxShadow: "0 8px 24px #00000099",
        }}
      >
        {mobileTabs.map((item) => {
          const active = props.active === item.id;
          const badge = props.badges?.[item.id] ?? 0;
          return (
            <Pressable
              testID={`tab-${item.id}`}
              role="tab"
              selected={active}
              label={item.label}
              onPress={() => props.onSelect(item.id)}
              style={{
                flex: 1,
                height: 44,
                minHeight: 44,
                borderRadius: 22,
                backgroundColor: active ? palette.surface3 : "transparent",
                alignItems: "center",
                justifyContent: "center",
                gap: 2,
              }}
            >
              <View>
                <Icon name={item.icon} size={18} color={active ? palette.accent : palette.text2} />
                {badge > 0 ? (
                  <View
                    style={{
                      position: "absolute",
                      top: -3,
                      right: -8,
                      minWidth: 13,
                      height: 13,
                      borderRadius: 7,
                      paddingHorizontal: 3,
                      backgroundColor: palette.red,
                      alignItems: "center",
                      justifyContent: "center",
                    }}
                  >
                    <T style={{ fontSize: 8, fontWeight: 600, color: "#FFFFFF" }}>
                      {badge > 9 ? "9+" : String(badge)}
                    </T>
                  </View>
                ) : null}
              </View>
              <T
                style={{
                  fontSize: fontSize.micro,
                  fontWeight: active ? 600 : 400,
                  color: active ? palette.accent : palette.text2,
                }}
              >
                {item.label}
              </T>
            </Pressable>
          );
        })}
      </View>
    </View>
  );
}

export function MobileShell(props: {
  active: MobileTab;
  onSelect: (tab: MobileTab) => void;
  badges?: Partial<Record<MobileTab, number>>;
  children: JSX.Element;
}) {
  return (
    <View style={{ flex: 1, backgroundColor: palette.bg }}>
      <PhoneStatusBar />
      <View
        style={{
          width: 121,
          height: 27,
          borderRadius: 14,
          backgroundColor: "#000000",
          borderWidth: 1,
          borderColor: "#202329",
          position: "absolute",
          top: 9,
          alignSelf: "center",
        }}
      />
      <View style={{ flex: 1, minHeight: 0, paddingBottom: 82 }}>{props.children}</View>
      <View
        style={{
          position: "absolute",
          left: 0,
          right: 0,
          bottom: 0,
          paddingBottom: "env(safe-area-inset-bottom, 0px)",
        }}
      >
        <MobileTabBar active={props.active} onSelect={props.onSelect} badges={props.badges} />
      </View>
    </View>
  );
}

export function MobileHeader(props: {
  onBell?: () => void;
  device?: string;
  children?: JSX.Element;
}) {
  return (
    <View
      style={{
        height: 44,
        paddingHorizontal: 20,
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
      }}
    >
      <View style={{ flexDirection: "row", alignItems: "center", gap: 7 }}>
        <View
          style={{
            width: 22,
            height: 22,
            borderRadius: 6,
            backgroundColor: palette.accent,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="hexagon" size={12} color={palette.accentInk} />
        </View>
        <T style={{ fontSize: fontSize.wordmark, fontWeight: 700, letterSpacing: 0.3 }}>SBOT</T>
      </View>
      <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
        {props.device ? (
          <View
            style={{
              flexDirection: "row",
              alignItems: "center",
              gap: 5,
              backgroundColor: palette.surface2,
              borderRadius: 6,
              paddingHorizontal: 8,
              paddingVertical: 4,
            }}
          >
            <Icon name="monitor" size={11} color={palette.text3} />
            <T style={{ fontSize: fontSize.label, color: palette.text2 }}>{props.device}</T>
            <Icon name="chevron-down" size={10} color={palette.text3} />
          </View>
        ) : null}
        <Pressable
          role="button"
          label="通知"
          onPress={props.onBell}
          style={{
            width: 26,
            height: 26,
            minWidth: 26,
            minHeight: 26,
            borderRadius: 6,
            alignItems: "center",
            justifyContent: "center",
          }}
        >
          <Icon name="bell" size={15} color={palette.text2} />
        </Pressable>
      </View>
    </View>
  );
}

export function MobileTitle(props: {
  title: string;
  meta?: string;
  metaTone?: "green" | "muted";
}) {
  return (
    <View style={{ paddingHorizontal: 20, paddingTop: 8, gap: 5 }}>
      <T style={{ fontSize: fontSize.screen, fontWeight: 600, letterSpacing: -0.5, color: palette.text }}>
        {props.title}
      </T>
      {props.meta ? (
        <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
          {props.metaTone === "green" ? <StatusDot color={palette.green} /> : null}
          <T style={{ fontSize: fontSize.body, color: palette.text2 }}>{props.meta}</T>
        </View>
      ) : null}
    </View>
  );
}

export function MobileHeaderBar(props: {
  title: string;
  onBack?: () => void;
  right?: JSX.Element;
  subtitle?: string;
}) {
  return (
    <View
      style={{
        height: 44,
        paddingHorizontal: 20,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
      }}
    >
      {props.onBack ? (
        <IconButton
          icon="chevron-left"
          label="返回"
          onPress={props.onBack}
          style={{ marginLeft: -6 }}
        />
      ) : null}
      <View style={{ flex: 1 }}>
        <T style={{ fontSize: fontSize.card, fontWeight: 600 }}>{props.title}</T>
        {props.subtitle ? (
          <T style={{ fontSize: fontSize.micro, color: palette.text3 }}>{props.subtitle}</T>
        ) : null}
      </View>
      {props.right}
    </View>
  );
}
