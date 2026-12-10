# SBOT UI 架构：一次编写，多端复用

| 项目 | 内容 |
|---|---|
| 版本 | v0.3 Draft |
| 日期 | 2026-12-05 |
| 状态 | 待评审 |
| 关联 | [PRD](../product/PRD.md) · [技术架构](ARCHITECTURE.md) · [实施计划](../plan/IMPLEMENTATION-PLAN.md) · [路线图](../plan/ROADMAP.md) |

---

## 1. 目标与原则

SBOT 的界面同时出现在桌面、手机、Web 与 TUI。为了避免每个平台各写一套、行为和视觉逐渐分叉，UI 采用**共享组件层 + 薄平台壳**的结构：跨端界面在 NSH 中只实现一次，桌面端通过 `nsh-platform-gpui` 嵌入同一份视图，平台壳只负责启动、路由、平台能力与少量经批准的性能例外。

| 原则 | 含义 |
|---|---|
| 一次编写，多端复用 | 同一界面只在 `packages/ui-kit` 实现一次；桌面、手机、Web、TUI 复用同一组件与视图模型 |
| 组合优于复制 | 页面由领域组件组合；新平台优先复用，禁止复制页面后各改各的 |
| 分层拆解 | 令牌 → 原语 → 领域组件 → 屏幕 → 平台壳，依赖只能向上 |
| 薄平台壳 | `apps/*` 只做引导、路由、平台适配；业务 UI 不写在壳里 |
| 语义一致而非像素一致 | 桌面高密度、手机触控优先；同一状态与动作必须同义 |
| 例外需举证 | 只有实测无法满足性能或平台能力时才允许原生分叉，并留下基准与 ADR |

**默认策略**：所有跨端界面默认走 NSH 共享实现；GPUI 原生只用于桌面壳与经批准的性能敏感组件。任何“桌面重写一遍”的做法都视为架构违规，除非进入[第 9 节](#9-桌面嵌入与原生例外)的例外清单。

---

## 2. 分层与依赖

```mermaid
flowchart TB
  Tokens["packages/ui-tokens<br/>设计令牌（唯一来源）"]
  Core["packages/ui-core<br/>无头状态 / 视图模型 / 格式化"]
  Kit["packages/ui-kit<br/>原语 + 领域组件 + 屏幕 + 布局"]
  Desktop["apps/desktop<br/>GPUI 壳 + 原生例外"]
  Mobile["apps/mobile<br/>NSH 壳 iOS / Android / Web"]
  Tui["TUI 目标<br/>NSH 同一套屏幕"]
  Cli["apps/cli"]

  Tokens --> Kit
  Core --> Kit
  Kit --> Desktop
  Kit --> Mobile
  Kit --> Tui
  Cli -. 复用协议与格式化 .-> Core
```

| 层 | 位置 | 职责 | 禁止 |
|---|---|---|---|
| L0 令牌 | `packages/ui-tokens` | 颜色、字体、间距、圆角、动效；生成 GPUI/NSH 主题 | 业务逻辑、硬编码样式 |
| L1 原语 | `packages/ui-kit/primitives` | 无状态基础控件：按钮、输入、徽章、卡片、对话框 | 领域知识、网络、平台 API |
| L2 领域组件 | `packages/ui-kit/domain` | 任务卡、审批卡、回执、设备卡等领域呈现 | 直接请求、直接导航、直接读全局单例 |
| L3 屏幕 | `packages/ui-kit/screens` | 组合领域组件，接收 ViewModel 与动作回调 | 直接 WebSocket/HTTP、平台权限调用 |
| L4 布局 | `packages/ui-kit/layouts` | 响应式壳：侧栏/底栏、分栏/堆叠、检查器 | 具体业务规则 |
| L5 平台壳 | `apps/desktop`、`apps/mobile` | 启动、路由、传输注入、窗口与托盘；推送/语音/生物识别（M2） | 复制共享屏幕、写业务 UI |

**依赖方向**：`ui-tokens ← ui-kit ← apps/*`，`ui-core ← ui-kit`。`ui-kit` 不得反向依赖任何 `apps/*`，也不得直接依赖传输实现。

---

## 3. 工程结构

```text
packages/
├── ui-tokens/
│   ├── tokens.json              # 唯一来源：颜色/字体/间距/圆角/动效
│   └── gen/                     # 生成 GPUI Theme（Rust）与 NSH Theme（TSX）
├── ui-core/
│   ├── client-port.ts           # 传输接口，只定义不实现
│   ├── store/                   # signals、事件归并、同步游标、离线队列
│   ├── viewmodels/              # inbox/task/approval/receipt/device...
│   ├── format/                  # 时间、风险、成本、i18n
│   └── index.ts
└── ui-kit/
    ├── primitives/
    ├── domain/
    ├── screens/
    ├── layouts/
    ├── gallery/                 # 组件画廊，NSH Web 目标（含 nsh.json），供评审与视觉回归
    └── index.ts

apps/
├── desktop/
│   └── src/
│       ├── main.rs
│       ├── shell/               # 窗口、托盘、快捷键、Dock、多窗口
│       ├── native/              # 经批准的 GPUI 原生组件
│       ├── shared_views.rs      # nsh-platform-gpui 宿主与路由桥接
│       └── theme.rs
├── mobile/
│   ├── nsh.json
│   ├── App.tsx                  # 路由 + Provider，不含业务 UI
│   ├── platform/               # 推送、语音、生物识别、分享、扫码（M2；M1 Web 用系统相机扫码）
│   └── ext/sbot-client/         # nshm：包装共享 Rust 客户端
└── cli/

crates/
└── sbot-client/                 # 共享客户端运行时：WS/JSON-RPC/TLS/缓存（E2EE M2）
```

**说明**

- `packages/ui-kit` 是跨端界面的唯一实现处；`apps/mobile` 不再维护 `screens/` 副本，只保留路由表与平台适配。
- `crates/sbot-client` 统一桌面与 NSH 的传输、同步、TLS 与本地缓存（E2EE M2）；`apps/mobile/ext/sbot-client` 只是 `nshm` 薄包装，避免两套客户端逻辑。
- 桌面端通过 `nsh-platform-gpui::AppView` 嵌入 `ui-kit` 屏幕；GPUI 原生代码只出现在 `apps/desktop/native`。

---

## 4. 拆分规则

### 4.1 先判断层级，再写代码

新增界面时按顺序判断：

1. 是否是纯视觉规则？放入 `ui-tokens`，不写组件。
2. 是否与领域无关、可被任意页面使用？放入 `primitives`。
3. 是否承载 SBOT 语义（任务、审批、回执、设备）？放入 `domain`。
4. 是否是一整页或带路由语义的组合？放入 `screens`。
5. 是否只与窗口/导航/平台能力有关？留在对应 `apps/*` 壳。

### 4.2 硬性规则

1. **一个屏幕只有一份实现**。平台差异通过 `layout`、`density`、`variant` 属性表达，不复制页面。
2. **第二次使用即下沉**。同一 UI 片段被两个屏幕或两个平台使用，必须抽到 `ui-kit`；不允许复制粘贴后再改。
3. **`ui-kit` 不做 I/O**。不直接打开 WebSocket、不发 HTTP、不读 Keychain、不调用相机/推送；数据与能力通过 props 或端口注入。
4. **屏幕只接收 ViewModel 与动作**。`screens` 不写业务规则、不计算权限、不拼协议；这些在 `ui-core` 或 Core。
5. **平台壳不写业务 UI**。`apps/*` 只负责挂载、路由、注入 `ClientPort`、实现平台能力与原生例外。
6. **语义属性优先**。组件使用 `risk="R2"`、`state="waiting_approval"`、`tone="danger"`，禁止把颜色、像素、平台名写进业务调用方。
7. **状态完整**。每个领域组件必须覆盖空、加载、错误、无权限、禁用与进行中；原型 34 是基线。
8. **可访问性内建**。焦点顺序、键盘操作、语义标签、对比度由组件保证；壳只补充全局快捷键。
9. **文案与格式化外置**。文案走 i18n；时间、金额、风险、状态文案走 `ui-core/format`，不在组件内拼字符串。
10. **破坏性变更需迁移**。组件 API 变更必须同步所有调用方与画廊快照，不保留长期分叉版本。

### 4.3 拆分的粒度

| 信号 | 动作 |
|---|---|
| 同一片段出现第 2 次 | 抽为 `domain` 或 `primitives` |
| 同一屏幕需要桌面/手机两种布局 | 保留一个 `screen`，用 `layout` 切换 `AppShell` / `Inspector` |
| 组件需要读接口或平台能力 | 拆成“展示组件 + 端口”，展示组件留在 `ui-kit` |
| 仅一个页面使用且无复用预期 | 可先留在该屏幕内部；出现复用信号再下沉 |
| 性能实测不达标 | 只替换渲染容器为原生，逻辑与视觉规范仍共享；走第 9 节流程 |

### 4.4 组件 API 约定

- 展示组件使用受控属性：`value` / `onChange`，不持有领域状态。
- 领域组件接收 `viewModel` 与 `actions`，不接收原始协议 DTO。
- 所有可点击元素必须能通过 `disabled`、`loading` 表达不可用。
- 列表组件统一暴露 `items`、`key`、`renderItem`、`emptyState`，便于虚拟化与跨端替换。
- 动效只引用 `duration.*` / `ease.*`，不写魔法数字。

---

## 5. 组件清单（v1）

### 5.1 原语（primitives）

| 类别 | 组件 |
|---|---|
| 操作 | `Button`、`IconButton`、`Link`、`Menu`、`SegmentedControl`、`Tabs` |
| 输入 | `Input`、`TextArea`、`Select`、`Checkbox`、`Switch`、`SearchField`、`FilePicker` |
| 展示 | `Text`、`Icon`、`Avatar`、`Badge`、`Tag`、`Card`、`Divider`、`Skeleton`、`Spinner`、`Progress`、`Tooltip` |
| 容器 | `ScrollArea`、`VirtualList`、`Popover`、`Dialog`、`Sheet`、`Drawer`、`EmptyState` |
| 内容 | `Markdown`、`CodeBlock`、`KeyValue`、`Timestamp`、`CostLabel` |

### 5.2 领域组件（domain）

| 领域 | 组件 |
|---|---|
| 任务 | `TaskCard`、`TaskList`、`TaskTimeline`、`TimelineStep`、`ToolCallCard`、`StreamOutput`、`TaskStatusBadge` |
| 审批 | `ApprovalCard`、`RiskBadge`、`ApprovalActions`、`ApprovalPreview`、`ApprovalCountdown` |
| 回执 | `ReceiptCard`、`UndoButton`、`UndoCountdown`、`AuditTrail` |
| 注意力 | `InboxGroup`、`NotificationCard`、`PriorityBadge`、`QuietHoursChip`、`BriefSummary` |
| 项目/线程 | `ProjectCard`、`ProjectHeader`、`ThreadChip`、`SourceChip`、`DeviceChip` |
| 设备/配对 | `DeviceCard`、`DeviceStatus`、`PairingCode`、`PairingSteps`、`ConnectionModePicker` |
| 记忆/信道 | `MemoryCard`、`ContextPackCard`、`ChannelCard`、`ChannelStatus` |
| 策略/成本 | `PolicyRuleRow`、`AutonomyPicker`、`BudgetMeter`、`CostBar`、`OpsHealthRow` |
| 全局 | `WorkspaceSwitcher`、`AgentStatus`、`SyncStatusBar`、`ConnectionBanner`、`CommandPalette`（壳可提供原生快捷键） |

### 5.3 屏幕（screens）

| 里程碑 | 屏幕 | 复用范围 |
|---|---|---|
| M0/M1 | `InboxScreen`、`TaskScreen`、`ApprovalScreen`、`ReceiptScreen`、`PairingScreen`、`DevicesScreen` | 桌面 + 手机 + Web + TUI |
| M1 | `SettingsScreen`、`MemoryScreen`、`ChannelsScreen`、`FirstRunScreen`、`PolicyScreen`、`AuditScreen` | 桌面 + 手机；TUI 可用简化布局 |
| M2 | `ProjectsScreen`、`BriefScreen`、`MeScreen`、`WatchScreen`、`ThreadsScreen`、`SkillsScreen`、`OpsScreen` | 桌面 + 手机 + Web |
| M3 | `TeamScreen`、`PluginScreen` | 桌面 + Web |

### 5.4 布局（layouts）

`AppShell`、`Sidebar`、`BottomNav`、`TopBar`、`SplitPane`、`ListDetail`、`InspectorPanel`、`PageHeader`、`Toolbar`、`SafeArea`。

屏幕只声明“需要侧栏/底栏/检查器”，由 `AppShell` 按断点选择具体布局，不在每个屏幕里写平台分支。

---

## 6. 跨端复用矩阵

| 界面 | 桌面 | 手机 | Web | TUI | 策略 |
|---|---|---|---|---|---|
| Bot 主 Agent | 共享 | P1 | 共享 | 简化 | 左侧 Bot 列表 + 中间会话 + 右侧 Worker 任务；最新汇报固定在顶部，历史消息滚动 |
| 收件箱 / 审批 / 回执 | 共享 | 共享 | 共享 | 共享 | 一份 `ui-kit`；桌面宽屏加检查器 |
| 任务详情 | 共享 | 共享 | 共享 | 共享 | 默认共享；时间线滚动容器可按第 9 节例外 |
| 配对 / 设备 / 设置 | 共享 | 共享 | 共享 | 简化 | 一份屏幕；平台能力走端口 |
| 记忆 / 信道 / 策略 | 共享 | 共享 | 共享 | 只读 | 桌面宽屏双栏，手机堆叠 |
| 项目 / 简报 / Monitor | 共享 | 共享 | 共享 | 简化 | P1 沿用 M1 组件 |
| 托盘 / 全局快捷键 / 多窗口 | 原生 | — | — | — | 桌面壳能力，不进入 `ui-kit` |
| 扫码（系统相机）/ 语音 / 推送 / 生物识别 / 分享 | — | M2 原生适配 | 降级或隐藏 | — | M1 Web 用系统相机扫码；其余 M2 |
| 大图表 / Diff 编辑器 | 原生可替换 | 共享只读 | 共享只读 | — | 需性能基准与 ADR |

**任务详情例外说明**：头部、步骤卡、审批、回执、检查器、输入框默认共享。只有桌面 1000 条以上时间线滚动经基准仍无法达到 60fps 时，才允许把滚动容器替换为 GPUI 原生 `VirtualList`；卡片视觉、状态语义与事件投影必须继续共享，且需回归对比测试。

---

## 7. 响应式与平台适配

### 7.1 断点与布局

| 断点 | 范围 | 默认布局 |
|---|---|---|
| `compact` | < 600px | 单列、底部导航、检查器变 Sheet、全屏对话框 |
| `medium` | 600–1024px | 双列/可折叠侧栏、检查器变抽屉 |
| `wide` | ≥ 1024px | 侧栏 + 主区 + 检查器三栏、分栏拖拽 |

断点由 `AppShell` 统一计算，屏幕不自行判断平台。屏幕通过 `LayoutSpec` 声明所需区域，布局组件决定呈现方式。

### 7.2 密度与输入方式

- `density="compact"`：桌面默认；信息密度高，行高较小。
- `density="comfortable"`：手机/触控默认；点击目标不小于 44×44。
- hover、右键菜单、快捷键只由桌面壳增强；共享组件必须保证无 hover、纯触控、纯键盘三种路径都可用。
- 安全区、状态栏、刘海由 `SafeArea` 与壳处理，屏幕不写平台 padding。

### 7.3 平台能力端口

`ui-kit` 只调用接口，不直接调用平台 API：

```ts
interface PlatformPort {
  share(payload: SharePayload): Promise<void>;
  haptics?(kind: "light" | "success" | "warning"): void;
  openCamera?(): Promise<ScanResult>;
  startVoice?(): Promise<VoiceResult>;
  requestBiometric?(reason: string): Promise<boolean>;
}
```

桌面、iOS、Android、Web 各自实现端口；不支持的平台返回明确的 `unsupported`，由组件降级或隐藏入口。

---

## 8. 状态与数据复用

### 8.1 传输只实现一次

- `crates/sbot-client` 提供 WebSocket + JSON-RPC、TLS、`sync.since`、断线重连、命令幂等与 SQLite 缓存；E2EE 在 M2 增加。
- 桌面直接依赖该 crate；NSH 通过 `nshm` 生成类型绑定，不重新实现协议。
- `ui-core/client-port.ts` 定义 UI 所需的窄接口；`apps/*` 注入具体实现，测试注入 mock。

```ts
interface ClientPort {
  syncSince(seq: number): Promise<EventBatch>;
  subscribe(listener: (event: DomainEvent) => void): Unsubscribe;
  send(command: Command): Promise<CommandResult>;
  cache: OfflineCache;
}
```

### 8.2 视图模型只实现一次

- `ui-core/store` 归并事件、维护同步游标、离线队列与乐观更新。
- `ui-core/viewmodels` 把领域事件投影成屏幕可直接消费的 ViewModel；屏幕不自己拼状态。
- 桌面原生例外组件若需要状态，通过 `sbot-client` 的事件投影读取同一语义，不另建状态机。

### 8.3 命令与副作用

- 屏幕只发出语义动作（`approve`、`reject`、`stop`、`undo`），由壳映射为协议命令。
- 命令必须带幂等键；离线时进入队列，恢复后按序提交。
- 审批、撤销、停止等关键动作的确认与倒计时由共享组件统一实现，避免各端 TTL 展示不一致。

---

## 9. 桌面嵌入与原生例外

### 9.1 嵌入方式

- 桌面使用 GPUI Kit 构建壳：窗口、Dock、托盘、全局快捷键、多窗口、系统菜单。
- 主内容区通过 `nsh-platform-gpui::AppView` 挂载 `ui-kit` 屏幕；路由由壳传入，屏幕不感知宿主。
- 主题由 `ui-tokens` 同时生成 GPUI Theme 与 NSH Theme，保证同一语义色/间距/动效一致。

### 9.2 允许的例外清单

| 例外 | 原因 | 约束 |
|---|---|---|
| 窗口/托盘/菜单栏 | 平台系统能力 | 只做壳，不含业务 UI |
| 全局快捷键 / 多窗口 | 桌面交互模型 | 动作调用共享命令 |
| 时间线虚拟列表容器 | 1000+ 条 60fps 风险 | 需 M0 基准；卡片规范与状态语义共享，原生组件从同一事件投影读取 |
| Diff / 代码编辑器 | 大文本性能与编辑能力 | 只读场景优先共享；编辑能力评估后再定 |
| 大图表 / 成本可视化 | 渲染性能 | 数据与格式化共享，渲染可原生 |
| 扫码（系统相机）/ 推送 / 语音 / 生物识别 | 平台硬件与权限 | M1 Web 用系统相机扫码；推送/语音/生物识别 M2 通过 `PlatformPort` 暴露给共享 UI |

### 9.3 例外准入流程

1. 提供基准数据：目标设备、数据量、帧率/延迟、内存。
2. 证明共享实现无法达标，且优化成本高于维护成本。
3. 写 ADR：范围、替代方案、共享部分、回归方式、退出条件。
4. 保持共享：设计令牌、状态语义/事件投影、命令、文案不复制。
5. 加 parity 测试：同一状态在共享与原生实现下视觉/行为一致。
6. 每季度复审；上游能力提升后优先回归共享实现。

> 没有基准与 ADR 的“桌面单独写一套”不进入代码库。

---

## 10. 测试与治理

| 手段 | 要求 |
|---|---|
| 组件画廊 | `packages/ui-kit/gallery` 用 NSH Web 构建；每个组件至少展示默认/加载/错误/禁用/暗色 |
| 视觉回归 | 3 个断点 × 明暗主题；关键屏幕与审批/回执卡片必须快照 |
| 交互测试 | 用 mock `ClientPort` 驱动屏幕；覆盖空/加载/错误/离线/审批 TTL |
| 跨端冒烟 | 手机 Safari/Chrome、桌面嵌入各跑一遍关键路径；iOS/Android 模拟器 M2 |
| 依赖检查 | CI 禁止 `ui-kit` 导入 `apps/*`、传输实现、平台 API |
| 重复实现审计 | 每个 P0 屏幕必须映射到共享屏幕或例外清单；PR 模板增加勾选项 |
| 可访问性 | 对比度、焦点顺序、键盘路径、语义标签；桌面 AccessKit、移动原生无障碍 |
| 性能回归 | 时间线滚动、收件箱首屏、审批打开、配对流程；每次发版前跑基准 |

**复用覆盖目标**

- P0 屏幕共享实现覆盖率 ≥ 80%。
- 未登记的重复屏幕实现 = 0。
- 同一共享组件变更在桌面与手机同版本生效；不允许“桌面已修、手机未修”。
- 例外清单中的原生组件必须引用同一事件投影与共享令牌。

**评审责任**

- UI 平台负责人维护 `ui-kit` 的组件 API、画廊与视觉基线。
- 桌面/移动负责人只实现壳与平台端口；新增原生组件需 UI 平台负责人与架构负责人共同批准。
- 设计负责人确认令牌与语义；任何新颜色、时长、圆角必须先进 `tokens.json`。

---

## 11. 落地顺序与验收

### 11.1 顺序

1. `ui-tokens`：令牌与主题生成，M0-A6。
2. `ui-kit/primitives` + `gallery`：先覆盖按钮、输入、徽章、卡片、列表、对话框。
3. `ui-core` + `ClientPort`：事件归并、同步游标、格式化。
4. `layouts/AppShell`：宽屏侧栏/手机底栏/检查器自适应。
5. M0 屏幕：配对、收件箱、审批、回执；桌面通过 NSH 嵌入复用。
6. M1 屏幕：任务、设备、设置、记忆、信道、策略、审计。
7. P1/P2 屏幕沿用同一组件；新增平台只加壳与端口。

### 11.2 验收

- 同一屏幕在桌面与手机由同一份 `ui-kit` 代码渲染，差异仅来自布局与密度。
- `ui-kit` 中不存在 WebSocket/HTTP/Keychain/相机/推送调用。
- 组件画廊可构建 Web 与桌面嵌入两个目标。
- 例外清单每项都有基准、ADR、共享状态语义与 parity 测试。
- 新增页面 PR 能指出复用的原语、领域组件与布局；无法指出时说明为何新增。
- 设计令牌无魔法数字；动效全部引用 `duration.*` / `ease.*`。

---

## 12. 关联文档

- [PRD 5.5 设计系统与动效](../product/PRD.md#55-设计系统与动效) · [PRD 5.6 跨端界面复用](../product/PRD.md#56-跨端界面复用)
- [技术架构 9 客户端架构](ARCHITECTURE.md#9-客户端架构) · [技术架构 13 工程结构](ARCHITECTURE.md#13-工程结构)
- [实施计划 M0-A / M0-D / M0-E](../plan/IMPLEMENTATION-PLAN.md)
- [路线图 M0/M1](../plan/ROADMAP.md)
