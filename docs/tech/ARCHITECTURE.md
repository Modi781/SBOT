# SBOT 技术架构

| 项目 | 内容 |
|---|---|
| 版本 | v0.7 Draft |
| 日期 | 2026-12-05 |
| 状态 | 待评审 |
| 关联 | [PRD](../product/PRD.md) · [路线图](../plan/ROADMAP.md) · [调研报告](RESEARCH.md) · [UI 架构](UI-ARCHITECTURE.md) |

---

## 1. 设计目标与约束

### 1.1 目标

1. **通用**：任务、工具、信道与领域解耦；编码只是其中一个域。
2. **连续**：每个 Bot 跨信道、跨设备、跨会话保持同一主 Agent 身份与私有记忆。
3. **并发**：每个 Bot 一个主 Agent + 多个隔离执行器；任务互不阻塞。
4. **主动**：事件驱动，支持程序快筛 + 模型判断 + 线程订阅直通。
5. **持久**：Core 无头常驻；计算、状态、执行环境三层解耦；崩溃可恢复。
6. **可控**：风险分级、审批、审计、凭据隔离、TLS 远程控制（E2EE 在 M2 提供）。
7. **可扩展**：模型、工具（MCP）、技能、信道、UI 插件均可扩展。

### 1.2 约束

- 核心使用 Rust；单二进制、跨 macOS / Windows / Linux；低内存、快启动。
- 桌面壳使用 GPUI Kit；跨端界面默认用 NSH 一次编写并嵌入桌面；共享设计令牌、客户端 SDK 与协议。
- 本地优先：默认不上传文件内容；云端能力可选。
- 首发团队规模有限：架构必须允许**单体起步、按需拆分**，避免过早微服务化。
- 第三方依赖版本锁定；GPUI Kit / NSH 处于快速演进期，需要适配层。

### 1.3 非目标（v1）

- 自研模型训练/推理框架。
- 通用工作流编排器（BPMN）。
- 完整 IDE 或代码编辑器替代品。
- 多租户企业级合规平台（P2）。

---

## 2. 总体架构

```mermaid
flowchart TB
  subgraph Clients["客户端层"]
    Desktop["SBOT Desktop<br/>GPUI 壳 + NSH 共享界面"]
    Mobile["SBOT Mobile / Web / TUI<br/>NSH 共享屏幕"]
    CLI["SBOT CLI"]
  end

  subgraph Edge["接入层"]
    GW["API Gateway<br/>JSON-RPC 2.0 / WebSocket"]
    CF["Cloudflare Tunnel<br/>出站 / 密文转发"]
    Relay["自托管 Relay（可选）<br/>NAT 穿透 / 密文转发"]
    Push["Push<br/>APNs / FCM / Web Push"]
  end

  subgraph Core["Rust Agent Core"]
    Bot["主 Agent / Bot<br/>会话 · 规划 · 派工 · 汇总"]
    Router["入站 Router<br/>Trigger → Eval"]
    Scheduler["调度与评估<br/>Trigger → Eval → Task"]
    WorkerMgr["执行器管理<br/>Runs / 并发 / 取消"]
    Policy["策略与审批"]
    Memory["记忆与上下文"]
    ToolRT["工具运行时<br/>内置 / MCP / 技能"]
    ModelGW["模型网关"]
    Watchdog["Watchdog"]
    Store["事件存储 + Outbox"]
  end

  subgraph Exec["执行平面"]
    D1["sbotd · macOS"]
    D2["sbotd · Linux / Windows"]
    SBX["沙箱<br/>Seatbelt / Landlock / Container"]
  end

  subgraph Sources["外部信道"]
    IM["飞书 / Slack / Telegram"]
    Mail["Email"]
    Git["GitHub / GitLab"]
    Cal["Calendar"]
    Hook["Webhook / Schedule / File Watch"]
  end

  Desktop --> GW
  Mobile --> GW
  CLI --> GW
  Mobile -. WSS / TLS .-> CF
  CF -. 密文 .-> GW
  Mobile -. 可选 .-> Relay
  Relay -. 密文 .-> GW
  Sources --> Router
  Router --> Scheduler
  GW --> Bot
  Bot --> Scheduler
  Scheduler --> WorkerMgr
  Bot --> Memory
  Bot --> ModelGW
  WorkerMgr --> ToolRT
  WorkerMgr --> ModelGW
  WorkerMgr --> Policy
  WorkerMgr --> Memory
  ToolRT --> D1
  ToolRT --> D2
  ToolRT --> SBX
  Core --> Store
  Watchdog -. 监控/干预 .-> Core
  Core --> Push
```

### 2.1 分层职责

| 层 | 职责 | 部署 |
|---|---|---|
| 客户端 | 交互、展示、本地缓存、推送接收（M2） | 用户设备 |
| 接入层 | 鉴权、协议、同步、隧道/中继、推送（M2） | 本地或云端 |
| 控制平面 | 编排、调度、策略、记忆、模型、工具调度 | 本地服务或云端 |
| 执行平面 | 真实命令、文件、浏览器、凭据注入 | 用户设备/沙箱 |
| 存储 | 事件日志、投影、交付物、索引 | SQLite / Postgres / 对象存储 |

### 2.2 关键架构决策

| 决策 | 选择 | 理由 |
|---|---|---|
| 进程模型 | Core 与 UI 分离 | 关窗不停机；多客户端；远程控制 |
| 并发模型 | 每工作区单写 Actor + Worker 池 | 领域一致性 + 并行执行；云端以工作区 lease 绑定单实例 |
| 状态 | 事件溯源 + 投影 | 可回放、可审计、崩溃恢复 |
| 通信 | JSON-RPC 2.0 over WebSocket | 简单、可调试、跨端 |
| 存储 | SQLite 本地 / Postgres 云端 | 零运维起步，平滑扩展 |
| 远程 | M1：TLS + 配对令牌 + Cloudflare Tunnel；M2：E2EE / 自托管 Relay | 出站连接；M1 信任边缘 TLS，M2 不信任边缘/中继；无需公网入站 |
| 工具 | 进程内内置 + 外部 MCP + `sbotd` | 安全边界清晰 |
| UI | GPUI Kit 桌面壳 + NSH 共享组件层 | 桌面壳原生化；跨端界面一次编写、多端复用 |

---

## 3. 技术选型论证

### 3.1 Rust Agent Core

**选择理由**

- 单二进制部署到 macOS / Windows / Linux，无运行时依赖；适合作为常驻守护进程。
- Tokio 提供成熟的异步、取消、背压能力；适合大量并发工具调用与流式输出。
- 内存安全与类型系统适合处理不可信输入、权限与协议边界。
- 生态完整：SQLx、Serde、Tonic、Reqwest、Tracing、Keyring、Portable PTY。
- `sbot-client` 可编译为静态库，通过 `nshm` 被 NSH 复用（网络、加密、缓存）。

**代价与缓解**

| 代价 | 缓解 |
|---|---|
| 编译时间长 | Cargo workspace 拆分；sccache；CI 缓存；`cargo nextest` |
| 开发速度慢于 TS/Python | 领域层强类型；脚手架与宏；端到端测试；AI 辅助 |
| 生态少于 Node/Python | 优先成熟 crate；必要时 FFI；避免自研基础设施 |
| 招聘门槛 | 核心团队小且精；客户端可用 TSX（NSH） |

### 3.2 GPUI Kit（桌面）

- Rust 原生、GPU 渲染，120 FPS；适合高频流式更新与大型时间线。
- 75+ 组件、Dock 布局、虚拟列表、Markdown、代码编辑器、图表、AccessKit、UI 集成测试。
- Apache-2.0；已被 Longbridge Pro 商用验证；`0.12.x` 活跃维护。
- 与 Core 同语言，可共享类型（通过 `sbot-protocol` crate）。
- 限制：仅桌面（macOS/Windows/Linux）；版本迭代快，需要锁定与适配层。

**使用策略**

- `gpui-component` 提供成熟控件；`gpui-base` 用于自定义视觉。
- 桌面壳（窗口、Dock、托盘、快捷键、多窗口）用 GPUI 原生实现。
- 跨端界面默认在 `packages/ui-kit` 用 NSH 实现，经 `nsh-platform-gpui` 嵌入桌面，不在桌面重写。
- 仅任务时间线滚动容器、Diff/大文本、图表等经基准与 ADR 批准的组件可用 GPUI 原生渲染；状态语义/事件投影与令牌继续共享。
- 所有 GPUI 依赖集中在 `apps/desktop`，不污染 Core。

### 3.3 NSH（多端）

- 一套 TSX/Rust 代码覆盖 iOS、Android、macOS、Windows、Linux、Web、TUI。
- 原生渲染：UIKit / Android Views / AppKit / Win32 / GTK4 / HTML / ratatui / GPUI。
- `nshm` 允许用 Rust 扩展网络、加密、SQLite、Keychain 等能力；适合复用 Core 协议。
- 运行时签名 TSX 包 + 沙箱能力，为后续 UI 插件提供基础。
- Apache-2.0；`0.7.x`，年轻但迭代活跃。
- 限制：移动端生态与第三方库少于原生；复杂动画/性能敏感页面需实测；文档与 API 仍在演进。

**使用策略**

- 首发手机浏览器 Web（远程控制台，不要求安装 PWA）；TUI 复用同一套 TSX 屏幕与协议，作为 M1 末的可选交付；iOS/Android 原生壳在 M2 跟进。
- 所有跨端界面在 `packages/ui-kit` 只实现一次；`apps/mobile` 只保留路由、启动与平台能力，禁止复制屏幕。
- 网络/加密/存储放在 Rust `sbot-client`，通过 `nshm` 暴露；TSX 只做 UI 与状态。
- 关键路径（配对、审批、同步）写端到端测试；锁定 NSH 版本，升级走适配层。
- 设计令牌与 GPUI Kit 共享（JSON tokens → GPUI theme + NSH theme）；组件拆分与复用规则见 [UI 架构](UI-ARCHITECTURE.md)。

### 3.4 版本与许可

| 依赖 | 版本（调研时） | 许可 | 备注 |
|---|---|---|---|
| GPUI Kit | 0.12.0 | Apache-2.0 | 2026-11-30 更新；64 万+ 下载 |
| NSH | 0.7.2 | Apache-2.0 | 3.7k+ stars；支持 GPUI 后端 |
| GPUI | 随 GPUI Kit 锁定 | Apache-2.0 | 由 GPUI Kit 重新导出 |
| Tokio | 1.x | MIT | 异步运行时 |
| SQLx | 0.8.x | MIT/Apache-2.0 | SQLite/Postgres |
| Serde | 1.x | MIT/Apache-2.0 | 序列化 |

> 版本需在 M0 锁定并记录于 `Cargo.lock`；升级前跑 GPUI Kit / NSH 兼容性用例。

---

## 4. Rust Agent Core

### 4.1 模块划分

```text
crates/
├── sbot-domain/     领域类型、状态机、命令与事件、ID
├── sbot-engine/     编排、评估、任务、运行、Outbox、策略钩子
├── sbot-store/      SQLite/Postgres 仓储、事件日志、迁移
├── sbot-model/      模型网关、Provider 适配、结构化输出、成本
├── sbot-tools/      内置工具、MCP 客户端、沙箱接口、技能加载
├── sbot-channels/   Source 适配器（飞书/邮件/GitHub/...）
├── sbot-policy/     规则引擎、风险分级、审批、凭据代理
├── sbot-memory/     记忆子系统：原始对话、语义/核心/技能、召回、索引、抽取、治理
├── sbot-protocol/   线协议、JSON-RPC、执行器帧、事件类型、版本
├── sbot-executor/   远程执行器（Core 会话中心 + 无状态端侧进程）
├── sbot-daemon/     sbotd：Core 进程、执行器监听与设备恢复
├── sbot-server/     控制平面 API、鉴权、同步、推送（M2）
├── sbot-relay/      E2EE 中继（M2）
├── sbot-watchdog/   看门狗规则与观察模型
└── sbot-watchdogd/  独立 Watchdog 进程（租约、告警、重启）
```

依赖方向：`domain ← engine ← {store, model, tools, channels, policy} ← {server, daemon}`；`engine` 只依赖 `tools::RemoteToolDispatcher` 端口，`executor` 实现该端口并持有 mTLS 传输与端侧运行时。`memory` 只依赖 `domain/store/model` 端口，由 `engine` 通过 `MemoryPort` 调用，不反向依赖 Runtime。`protocol` 被所有层依赖，但不依赖业务。

客户端运行时 `sbot-client` 不属于控制平面，依赖 `sbot-protocol`/`sbot-domain`，供桌面与 NSH 共用；禁止在客户端各写一套传输与同步。

### 4.2 领域模型

核心聚合与不变量：

| 聚合 | 不变量 |
|---|---|
| Workspace | 所有数据以 `workspace_id` 隔离；策略版本单调递增 |
| Channel | 保存读取位点；重复事件不重放；过滤自身消息 |
| Thread | 同一时刻最多一个 Eval；订阅关系多对多 |
| Task | 只能由评估或用户显式指令创建；授权不可变；结束可通过新 Run/新 Task 恢复，终态不原地回退 |
| Run | 一个任务可有多次运行；运行状态独立；最终报告才能结束任务 |
| Approval | 高风险动作必须先有批准；批准有 TTL 与范围 |
| Device | 公钥注册；能力声明；在线状态；可吊销 |

**Task 状态机**见 [PRD 4.1](../product/PRD.md#41-任务状态机)。实现上使用穷尽匹配，禁止字符串状态。

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    Proposed,
    Running,
    Paused,
    WaitingApproval,
    WaitingInput,
    Blocked,
    Done,
    Failed,
    Cancelled,
    Rejected,
}

impl TaskState {
    pub fn can_transition_to(&self, next: &TaskState) -> bool {
        use TaskState::*;
        matches!(
            (self, next),
            (Proposed, Running | Rejected | Cancelled)
                | (Running, Paused | WaitingApproval | WaitingInput | Blocked | Done | Failed | Cancelled)
                | (Paused, Running | Cancelled)
                | (WaitingApproval, Running | WaitingInput | Cancelled)
                | (WaitingInput, Running | Blocked | Cancelled)
                | (Blocked, Running | Failed | Cancelled)
        )
    }
}

/// Run 级状态独立于 Task；审批拒绝只结束 Approval，Task 进入 WaitingInput。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunState {
    Starting,
    Running,
    WaitingApproval,
    WaitingInput,
    Paused,
    CoDrive,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalState {
    Pending,
    Approved,
    Rejected,
    Expired,
    Revoked,
}

impl RunState {
    pub fn can_transition_to(&self, next: &RunState) -> bool {
        use RunState::*;
        matches!(
            (self, next),
            (Starting, Running | Failed | Cancelled)
                | (Running, WaitingApproval | WaitingInput | Paused | CoDrive | Completed | Failed | Cancelled)
                | (WaitingApproval, Running | WaitingInput | Cancelled)
                | (WaitingInput, Running | Failed | Cancelled)
                | (Paused, Running | Cancelled)
                | (CoDrive, Running | Paused | Cancelled)
        )
    }
}

impl ApprovalState {
    pub fn can_transition_to(&self, next: &ApprovalState) -> bool {
        use ApprovalState::*;
        matches!(self, Pending) && matches!(next, Approved | Rejected | Expired | Revoked)
    }
}
```

- 审批拒绝/超时：`Approval` 进入 `Rejected/Expired`，`Run` 与 `Task` 进入 `WaitingInput`；用户回复后恢复 `Running`，用户取消则进入 `Cancelled`。不自动取消 Task，也不自动重规划。
- 用户暂停/接管：`Task -> Paused`，当前 `Run` 进入 `Paused` 或 `CoDrive`；继续/交还后恢复 `Running`。
- `WaitingInput` 默认 7 天超时转 `Blocked`（可配），期间 Watchdog 按 24h 提醒；用户可回复、取消或交由策略处理。

### 4.3 事件驱动与调度

#### 4.3.1 Trigger 生命周期

```text
Source → 归一化 → 幂等去重 → 程序快筛 → 线程映射 → 持久化
      → 订阅直通（已订阅 Worker）
      → 评估队列（未订阅/新任务）
      → 批量 Eval → 决策（accept / stop / ignore / unavailable）
      → 创建 Task + 授权 + 运行 + 订阅
```

**两级过滤**

- **程序层（Fast Path）**：来源、群组、用户白名单、关键词、正则、时间窗、频率限制。确定性、低延迟、零模型成本。
- **语义层（Slow Path）**：轻量模型根据策略与上下文判断是否需要行动；输出结构化决策。

**批量评估**

- 每个 Thread 同时最多一个 Eval。
- Eval 运行期间到达的 Trigger 合并到下一批；合并注入降低单位决策成本。
- 设置截止时间（deadline）；超时重新排队或标记 `unavailable`。
- 策略变更使进行中的 Eval 失效，重新评估。

#### 4.3.2 线程订阅与直通

- Task 创建后，Run 订阅其 Thread。
- 同一 Thread 的后续 Trigger 由程序直接投递到订阅的 Run，不再经过编排器。
- 多对多：一个 Run 可订阅多个 Thread；一个 Thread 可被多个 Run 订阅。
- Run 可取消订阅或交回编排器重新分派。
- 订阅只提供上下文，不自动授予新权限；高风险动作仍走审批。

#### 4.3.3 并发与背压

| 组件 | 策略 |
|---|---|
| 编排器 | 每工作区单 Actor；命令串行；LLM 调用可并发但结果按序应用 |
| 执行器 | `JoinSet` + 信号量；本地默认 4，云端按配额 |
| 工具调用 | 异步 `start/stop`；每调用独立取消令牌 |
| 事件总线 | `tokio::sync::broadcast` 实时 + `events` 表回放 |
| 队列 | 有界 mpsc；满载时合并 Trigger 或拒绝并告警 |
| 阻塞操作 | `spawn_blocking`；禁止在 async 中做文件/CPU 重活 |

### 4.3.4 入站信道与事件接入

Core 在 NAT 后默认没有公网入站；每个 Source 必须显式选择接入方式：

| Source | M1 接入方式 | 公网入站 | 安全 |
|---|---|---|---|
| 飞书 | 长连接/WebSocket 出站订阅事件；可选 Webhook | 默认无 | 签名/Encrypt Key；事件去重；白名单 |
| 邮件 | IMAP IDLE 或轮询；SMTP 出站发送 | 无 | OAuth/应用专用密码；发送审批 |
| CLI / 桌面 | 本机 Unix Socket / 回环 WebSocket | 无 | 本地令牌；文件权限 |
| Webhook | 专用 Cloudflare hostname/path | 显式启用时 | HMAC + 时间戳/nonce；重放窗口；限流 |
| GitHub / 日历 | M2；Webhook 或轮询 | M2 | 签名校验；OAuth scope 最小化 |

- 远程控制面与 Webhook 入站面分离：默认只暴露远程控制端点与静态资源；启用 Webhook 时才增加独立 hostname/path，不复用控制面路径。
- Webhook 请求必须验签、去重、限流；未验签请求直接丢弃并计数。
- 入站事件统一归一化为 Trigger，进入幂等去重与程序快筛，不直接触发工具。

### 4.4 编排层（每个 Bot 是一个主 Agent / Superagent）

没有全局单例 Router。每个 **Bot 就是一个独立的主 Agent（Superagent）**，内部采用“主 Agent + Worker”双层结构：主 Agent 负责自己的会话、入站评估（Router 职责）、Worker 池与记忆分区；工作区可创建多个 Bot，多个 Bot 是并列的 Superagent，共用同一套 Task/Run/审批/设备/工作区记忆基础设施，但私有会话与私有记忆互相隔离。

`Router` 是每个 Bot 的入站评估职责，不是跨 Bot 共享的实体，也不存在工作区级的唯一 Router。

入站绑定优先级为 **Thread > Channel > 工作区默认 Bot**；没有 Bot 时惰性创建默认 Bot。默认 Bot 只承接未绑定事件。Bot 不持有任何执行工具。

#### 4.4.1 Bot（主 Agent / Superagent）

![Bot 与 Worker 双层结构](assets/bot-superagent.svg)

**领域与持久化**

| 对象 | 说明 |
|---|---|
| `Bot` | 工作区内的一个独立主 Agent（Superagent）：名称、用户指令、可选模型覆盖、思考强度、审批模式、是否默认、类型、创建/更新时间 |
| `bot_reads` | 每个 Bot 的已读水位 `(last_read_at, last_read_id)`；未读数只统计水位之后的入站消息 |
| `BotBinding` | Channel 级绑定或 Thread 级覆盖；Thread 优先于 Channel |
| `BotMessage` | Bot 会话消息：`user / assistant / report / system / event`；事件与报告携带 thread/channel/trigger 与 `dedupe_key` |
| `Task.bot_id` | Worker 的归属主 Agent；为空表示用户或信道直接创建 |
| 记忆 | Bot 通过 `memory.save / memory.search` 读写 `MemoryScope::Bot` 私有记忆；召回合并 Bot 私有分区与工作区共享 core |

**多 Bot 语义**

- 每个 Bot 是并列的独立 Superagent：会话、`MemoryScope::Bot` 记忆、`Task.bot_id` 归属、入站队列与回合锁都按 Bot 隔离。
- 共用基础设施：Task/Run、审批、设备、策略、工作区共享 core 记忆、事件总线与审计。
- 入站事件由绑定决定归属；默认 Bot 只是未绑定事件的兜底，不意味着“唯一主 Agent”。
- 跨 Bot 不共享私有会话或私有记忆；需要共享的知识写入工作区 core 记忆。

**Bot 回合**

```text
用户消息 → 落库 BotMessage(user)
        → 读取最近会话 + 当前 Worker 列表 + 长期记忆（Bot 私有分区 + 工作区共享 core）
        → 模型（router 角色或 Bot 覆盖模型，带 reasoning_effort）最多 8 轮
        → 工具：worker.dispatch / worker.list / worker.status / worker.send / worker.stop
                memory.save / memory.search
        → 落库 BotMessage(assistant)
```

**会话设置与阅读状态**

- `bot.update` 修改名称、指令、模型、`reasoning_effort`（`off/minimal/low/medium/high/xhigh/max`）和 `approval_mode`；思考档位以 `Provider + Model` 的 `reasoning.levels` 为准，Bot 发请求前会按实际模型校验并 clamp 到最近档位，模型不支持思考时不发送。
- `approval_mode` 在策略评估之后套用：`confirm` 把 R1+ 的 allow 升为 ask；`autonomous` 保持策略默认；`full_access` 跳过 R3 以下的 ask。拒绝规则、工作区风险上限和 R3 二次确认在任何模式下都保留。
- Worker 通过 `Mandate.approval_mode` 继承派工 Bot 的模式；用户直接创建的任务默认 `autonomous`。
- `bot.get` 支持 `before` + `limit` 游标分页，返回 `has_more` 与最新已读水位；`bot.list` 额外返回每个 Bot 的预览、最后消息时间和未读数。
- `bot.mark_read` 单调推进已读水位；UI 只在最新消息可见时推进水位，并在会话流中保留本次进入时的“以下为新消息”分隔线。
- 典型派工回合在模型已给出面向用户的话术且所有工具都是 dispatch/memory 写入时直接结束，不再多花一轮模型调用；失败的派工仍进入下一轮解释。
- Bot 会话流用 `Scroll` 而不是虚拟 `List`：`List` 行内的展开按钮与可变行高在 GPUI 上交互/重测量不可靠。分页消息在上方插入时按内容高度增量修正偏移；展开消息后在底部时自动跟随到底。

**Agent 工具与 Worker 工具严格分离**

- Bot 的工具由引擎内联处理，不经过 `sbot-tools::ToolRegistry`；因此 Bot 无法调用 shell、文件、浏览器、邮件等执行工具。
- `worker.dispatch` 复用现有 Task/Run：写入 `Task.bot_id` 与 `Mandate.created_by = bot:<name>`，由 Worker 走完整策略、审批、回执与审计路径。
- Worker 进入 `done / failed / cancelled / rejected / waiting_approval / waiting_input / blocked` 时，事件监听器把一条 `report` 幂等写入 Bot 会话，并触发一次 Bot 汇总回合。
- Bot 只根据报告或 `worker.status` 陈述结果；没有报告时明确说明“未知/待确认”，不得编造。

**并发与恢复**

- 每个 Bot 一把异步会话锁，串行执行回合；多次汇报可以合并到同一回合，避免重复回复。
- 回合与报告都持久化在 SQLite；进程重启后 Bot 继续读取同一会话与 Worker 列表。
- 报告去重键为 `dedupe_key = report:{task_id}:{state}:{event_seq}`，同一状态可重复进入，事件回放不会产生重复汇报。

#### 4.4.2 入站评估模式（同一个 Bot）

**职责**

- 判断新 Trigger 是否立项、停止线程活跃 Worker、或忽略；接受时创建归属该 Bot 的 Task。
- 线程已有活跃订阅者时走程序直通，不调用模型、不重复创建 Task。
- 不直接执行重任务；评估模式不挂载 Shell 等执行工具。

**实现**

- 非直通事件先以 `TriggerDisposition::Pending` 持久化，并写入 `inbound_jobs`；Webhook/IMAP 立即返回 `queued`，不等待模型。
- 每个 Bot 一个持久化队列 worker：按批窗口（默认 1.5s，最多 20 条）合并事件，一次有界模型调用返回每条事件的 `accept / stop / ignore` 决策；失败 fail-open 接受并记录 `inbound_fallback`。
- 上一批推理期间到达的事件进入下一批；崩溃后重新认领 `claimed` 与丢失队列行的 `pending` Trigger。
- 策略版本变化使在途批次失效并重排；上下文超限时摘要旧任务、Spill 全文、保留 ID 供链式召回。
- accepted / ignored / direct / stopped 都会写一条紧凑 `BotMessage(event)`，保持单个 Router 的全局连续性。

**决策输出**

```json
{
  "decision": "accept",
  "task": {
    "title": "调研 AI Agent 竞品并输出文档",
    "scope": ["research", "docs"],
    "risk_ceiling": "R2",
    "autonomy": "L2"
  },
  "assign": { "device": "auto", "model_role": "worker" },
  "reply": { "channel": "feishu", "thread": "om_xxx", "text": "收到，开始处理。" }
}
```

### 4.5 执行器（Worker）

**职责**

- 在隔离上下文中完成单一任务。
- 规划、调用工具、处理错误、产出交付物。
- 向编排层报告状态、问题与结果；不直接对用户输出。
- 由 Bot 派工时记录 `Task.bot_id`；终态与待审批/待输入状态会以 `BotMessage(report)` 回流给 Bot。
- 订阅相关 Thread，感知同一环境的后续事件。

**Run 循环**

```text
assemble_context → model.stream → tool_calls?
  → 无工具：产出报告 → 结束
  → 有工具：权限检查 → 审批? → 执行/异步启动 → 结果回投 → 下一轮
  → 达到步数/预算/超时 → 暂停或上报
```

**上下文组装**

1. 系统提示：身份、原则、输出规范、安全边界。
2. 任务授权：目标、范围、风险上限、策略版本。
3. Thread 快照：当前消息、相邻消息、关联对象 ID。
4. 记忆召回：语义事实、偏好、历史任务摘要。
5. 工具清单：名称、描述、参数 schema、权限要求。
6. 预算：token 上限、成本上限、步数上限。

**异步工具**

```rust
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn risk(&self, args: &serde_json::Value) -> RiskLevel;
    async fn start(&self, ctx: ToolContext, args: serde_json::Value)
        -> Result<ToolStart>;
    async fn stop(&self, handle: ToolHandle) -> Result<()>;
}
```

- `start()` 立即返回 `Started { handle, eta }`；`shell.exec {background:true}` 是首个真实异步生产者。
- 完成/失败/进度通过 `ToolReporter` 回投到 Run；Run 在每次模型调用前 drain 完成事件，写 `ToolProgress` / `ToolCallFinished`、回执与撤销，再交给模型。
- 模型可调用 `tool.status` 查看运行中的句柄，或 `tool.stop {handle}` 取消；Run 取消/超时会级联停止并记录 `tool_stopped`。
- 有异步工具未完成时，最终回答会等待完成（受 Run deadline 约束）后再落报告，避免遗漏结果。
- 副作用工具必须支持幂等键或补偿操作。

### 4.6 上下文与记忆

#### 4.6.1 上下文预算

把上下文窗口当 Cache 管理：

| 区域 | 内容 | 策略 |
|---|---|---|
| 固定区 | 系统提示、策略、工具 schema | 稳定，利用 Prompt Cache |
| 任务区 | 目标、授权、当前计划 | 每步更新 |
| 近期区 | 最近 N 轮消息与工具结果 | 滑动窗口 |
| 召回区 | 语义记忆、历史摘要 | 按相关性注入 |
| 引用区 | 对象 ID、摘要、读取句柄 | Inline & Spill |

**Inline & Spill + 链式召回**

- 每个 Region 携带稳定 `refs`（trigger/thread/task/run/bot/project/memory/context pack），近期输入直接内联 `trigger:<id> thread:<id>`。
- Spill 时同时写 `<id>.json` sidecar；`read_object` 返回 `refs`，模型可逐跳展开。
- `context.expand {kind,id}` 支持 trigger/thread/task/run/memory/approval/context，返回摘要与下一跳 refs；`ContextBudgeted` 事件持久化每个区域的 spill 与 refs。

- 近期高概率使用：全文内联（消息、相邻评论、文件片段）。
- 低频/超预算：只保留 ID + 摘要 + 读取入口；模型按需调用 `read_object`。
- 长内容设上限；超出截断并保留续读游标。

**链式召回**

- Trigger、Thread、Task、Run、Artifact、Memory 均有稳定 ID。
- 注入时内联关联对象 ID；模型可沿引用图逐跳召回。
- 示例：当前消息 → Thread → 关联 Task → 另一个 PR Thread → 相关 Artifact。

#### 4.6.2 记忆分层

| 类型 | 内容 | 写入 | 读取 |
|---|---|---|---|
| 工作记忆 | 当前任务上下文 | 自动 | 每步 |
| 情节记忆 | 任务/线程历史、决策、结果 | 任务结束 | 检索 + 链式召回 |
| 语义记忆 | 事实、偏好、实体关系 | 抽取 + 用户编辑 | BM25 + 本地向量（可关闭） |
| 程序记忆 | 技能、SOP、提示模板 | 安装/学习 | 按任务匹配 |
| 核心记忆 | 身份、用户偏好、项目约束、关键决策 | 用户确认/晋升 | 每次固定注入 |

> 核心记忆是语义记忆的 `core` tier，不是独立类型；单独列出便于理解。持久化边界、读写路径、开关/归档/导入导出见 [记忆子系统](MEMORY.md)，实现以该文档为准。

**抽取与治理**

- 任务完成后异步抽取候选记忆，带来源、置信度、时间。
- 用户可查看、编辑、删除；删除后从索引移除。
- 冲突检测：新事实与旧事实矛盾时标记，等待用户确认。
- 隐私：按工作区隔离；敏感字段加密；可配置不抽取。

### 4.7 工具运行时

| 类别 | 工具 | 风险 |
|---|---|---|
| 文件 | read/write/list/search/move | R0–R1 |
| 终端 | shell/PTY、git | R1–R3 |
| 网络 | HTTP、下载、搜索 | R0–R2 |
| 浏览器 | CDP/Playwright：导航、点击、截图、提取 | R1–R2 |
| 文档 | DOCX/XLSX/PDF/PPTX 读写 | R1–R2 |
| 日程 | 日历读写、提醒 | R1–R2 |
| 通信 | 发消息/邮件、创建 Issue/PR | R2 |
| 设备 | 截图、剪贴板、通知、打开应用 | R1 |
| 调度 | 定时器、延时任务 | R1 |
| 扩展 | MCP、技能包、自定义 HTTP | 继承声明 |

**MCP 客户端**

- 支持 stdio 与 SSE/HTTP；启动时握手、列工具、映射 schema。
- 每个工具声明风险与所需能力；未声明默认 R2。
- 进程隔离；超时、重启、日志脱敏。
- 工具结果视为不可信内容，打标签。

**技能（Skill）**

```text
skill/
├── SKILL.md          # 指令、适用场景、示例
├── skill.json        # 元数据、版本、权限、入口
├── scripts/          # 可执行脚本（沙箱）
└── assets/           # 模板、参考资料
```

- 安装时校验签名与权限；运行时按需加载。
- 技能不能绕过策略与审批；权限取声明与工作区策略的交集。

**回执与补偿**

- 副作用工具声明 `reversible`、影响范围与 `compensator`。
- 执行前记录参数摘要与 Diff/预览；执行后写回执事件。
- 撤销由补偿器执行，幂等并写审计；失败告警并提供手工修复入口。

**沙箱**

| 平台 | 机制 |
|---|---|
| macOS | Seatbelt（`sandbox-exec` profile） |
| Linux | Landlock + seccomp + namespaces |
| Windows | AppContainer / Job Object |
| 容器 | Docker/Podman（可选，用于不可信代码） |
| WASM | 轻量、纯计算插件（P2） |

- 默认禁止网络；按域名/端口白名单放行。
- 文件系统只挂载工作区与临时目录。
- 资源限制：CPU、内存、磁盘、进程数、执行时长。

### 4.8 模型网关

> 协议适配器、厂商预设与首批能力的完整目标见 [模型 Provider 规划](../product/MODEL-PROVIDERS.md)。

```rust
#[async_trait::async_trait]
pub trait ModelProvider: Send + Sync {
    fn id(&self) -> &str;
    async fn stream(&self, req: CompletionRequest)
        -> Result<BoxStream<'static, Result<CompletionEvent>>>;
    async fn embed(&self, req: EmbeddingRequest) -> Result<Vec<Vec<f32>>>;
}
```

**能力**

- Provider：OpenCode Go、DeepSeek、OpenAI、Anthropic、Gemini、OpenRouter、Ollama、通义千问、Moonshot/Kimi、智谱 GLM、SiliconFlow、火山方舟、自定义 OpenAI 兼容端点。
- 协议：OpenAI Chat Completions、OpenAI Responses、Anthropic Messages、Gemini native；文本、工具、推理与用量事件归一。
- 角色：`router`（快/便宜）、`worker`（强）、`utility`（摘要/分类/嵌入）。
- 特性：流式、工具调用、结构化输出（JSON Schema）、Prompt Cache、重试/退避、降级、限流。
- 成本：按 token/请求记账；按任务/工作区聚合；预算超限暂停并请示。
- 安全：密钥只存 Keychain/Vault；请求日志脱敏；可选区域路由。

**路由策略**

1. 任务声明模型角色与预算。
2. 网关按可用性、成本、延迟、上下文长度选择。
3. 失败时按链降级（强 → 中 → 本地），并记录原因。
4. 用户可覆盖单任务模型。

**弹性**

- 重试只发生在流式请求的首 token 之前：429/5xx/网络错误按指数退避 + 确定性抖动重试；鉴权、参数、内容策略与不支持能力不重试。
- 降级链由配置按角色名或 `provider/model` 声明，候选按解析结果去重；能力不兼容的降级候选跳过。
- 每个 Provider 独立维护并发信号量与连续失败熔断状态；冷却后放行单个半开探测。细节见 [模型 Provider 规划](../product/MODEL-PROVIDERS.md) 第 7.4 节。

### 4.9 策略与审批

#### 4.9.1 策略模型

```json
{
  "version": 7,
  "defaults": { "autonomy": "L2", "risk_ceiling": "R2" },
  "rules": [
    {
      "id": "allow-read-workspace",
      "match": { "tool": "fs.read", "path": "$WORKSPACE/**" },
      "effect": "allow",
      "risk": "R0"
    },
    {
      "id": "email-send-needs-approval",
      "match": { "tool": "email.send", "domain": "*" },
      "effect": "ask",
      "risk": "R2",
      "approvers": ["owner"]
    },
    {
      "id": "deny-prod-shell",
      "match": { "tool": "shell.exec", "env": "prod" },
      "effect": "deny",
      "risk": "R3"
    }
  ]
}
```

- 规则匹配：工具、参数、路径、域名、环境、信道、用户、时间。
- 效果：`allow` / `ask` / `deny`；默认拒绝未知高危。
- 版本化：每次变更生成新版本；进行中的任务按创建时版本执行，策略收紧可撤销授权。
- 评估顺序：显式拒绝 > `ask` > 显式允许 > 默认；`ask` 不能被 `allow` 覆盖，不可绕过。

#### 4.9.2 审批流程

1. 工具调用前计算风险与策略。
2. `allow`：直接执行。
3. `ask`：创建 Approval，暂停 Run，通知桌面/手机 Web/信道。
4. 审批人：工作区所有者、指定角色、信道管理员；M1 支持成员委托（`workspace_members` + `approval_delegations`），受托人收到审批卡片，委托与决定都写审计。
5. 决定：批准 / 拒绝 / 修改后批准；TTL 超时自动拒绝。
6. 拒绝/超时：Approval 进入 `Rejected/Expired`，Run 与 Task 进入 `WaitingInput`；用户回复后继续，取消则结束，不自动取消任务。
7. 批准生成短时能力令牌，绑定工具、参数摘要、Run、过期时间。
8. 执行前再次校验令牌与策略版本；执行后写审计。

#### 4.9.3 凭据代理

```text
Agent → tool(cred://github/work) → Credential Broker
      → 校验策略/审批 → 从 Keychain 取出 → 注入进程环境/请求头
      → 返回结果；日志脱敏
```

- 模型上下文只出现句柄。
- 支持 OAuth 刷新、短期 STS、按仓库/域名限制。
- 使用记录可审计：谁、何时、哪个任务、哪个凭据。

### 4.10 Watchdog

**定位**：主系统之外的独立控制回路，既监控基础设施，也监控任务进展。

**实现**

- 当前：独立 Tokio 任务 + 每个工作区一个 `BotKind::Watchdog` 系统 Bot（会话、模型与固定 `run.*`/`device.inspect` 工具）；系统 Bot 不出现在普通 Bot 列表，也不挂载任何执行工具。阈值告警写入其会话并标记 `requires_action`，由模型结合 `run.trace` 判断是否干预。
- 干预边界：内置 tick 只做 `Notify` / `PromptRun`；`RestartRun` / `TerminateRun` 不直接执行，必须由 Watchdog Bot 调用 `run.restart` / `run.terminate`，再经策略与审批。无模型配置时只保留告警。
- 独立进程：`sbot-watchdogd` 每 N 秒调用 `watchdog.tick` 驱动同一套观察逻辑，并把进程元数据写入 Core 的租约；租约在 3 个周期内有效，期间 Core 内置 tick 让位，租约过期后自动恢复本地降级模式。`watchdog.tick` 只允许本机控制器调用。
- 告警外发：watchdogd 把 tick 返回的新告警按 `(task_id, run_id, action, at)` 去重后转发到可选 JSON webhook，不经过注意力门。
- Core 不可达时，watchdogd 发送 `core_unreachable` webhook，并按冷却窗口执行可选的服务管理器重启命令；达到 `--max-restarts` 后停止重启并持续告警。观察范围包含设备心跳、执行器会话与设备队列（通过 tick 内的 `check_device_health`）。
- 交互：`watchdog.ask` 把问题写入隐藏 Watchdog Bot 的会话并启动一个回合；CLI 为 `sbot watchdog ask "<question>"`，客户端可轮询 `bot.get` 或订阅 `bot.updated` 获取回复。
- 规则热更新：`watchdog.rules.propose` 校验补丁并返回 10 分钟有效的 proposal；`watchdog.rules.apply`
  单次消费 proposal，持久化到 `app_settings` 并替换运行中的规则。两步都只允许本机控制器
  （`settings.write`），变更写审计；不经过任务审批表，因为规则不是某个 Task 的动作。
- `policy.preview` 已加入 Watchdog 工具集：只做策略判定预览，不执行任何工具。
- 干预审批：`run.restart` / `run.terminate` 先按 `watchdog.<action>` 交给策略引擎。`deny`
  直接拒绝；`allow`（显式规则）直接执行；默认 `ask` 时在被影响任务的审批流中创建
  `watchdog.run.*` 记录，模型收到 `approval_required`，人工批准后由审批响应路径执行同一动作
  （restart 停止旧 Run 并以原目标新建任务，terminate 停止并保持取消）。重复的待审批动作
  复用同一行，避免刷屏。
- 定时驱动（默认 60s），也可被告警事件触发。
- 观察：心跳、事件流、Run 进度、工具调用模式、API 错误、队列长度、磁盘/内存。
- 判断：
  - 无进展：N 分钟无新事件/工具结果。
  - 死循环：重复相同工具调用/参数。
  - 偏离：计划与目标不一致、连续失败。
  - 基础设施：进程退出、数据库锁、网络中断。
- 动作：提示 Run、重启、回滚、标记失败、通知用户、降级模型。
- 交互：用户可用自然语言询问故障原因，或让 Watchdog 在线调整规则（需审批）。

**防误杀**

- 长任务白名单与宽限期。
- 动作分级：提示（安全）→ 重启（需确认或策略允许）→ 终止（高风险）。
- 所有干预记录审计，可回放。

### 4.11 远程执行器（sbot-executor）

**目标**：计算、状态与环境分离。Core 持有任务、策略、审批与事件；执行器只持有工具注册表和工作区根，出站连接 Core，不暴露入站端口。

**传输与身份**

- 独立监听器（默认 `127.0.0.1:8788`），不复用 Web/移动端端口。传输为 TLS 1.3 + WebSocket；启用时在 `<data_dir>/executor` 生成 Core CA、服务端证书和设备证书链。
- 设备首次上线：控制器通过 `device.enroll_ticket` 签发一次性 ticket（默认 15 分钟，`devices.public_key` 记录证书 SHA-256 指纹）。`sbot-executor enroll` 提交 CSR，Core 以 CA 签发客户端证书，SAN 绑定 device_id / workspace_id。
- TLS 层允许无客户端证书的连接，但这类连接只能发送 `enroll` 帧；`hello` 必须携带与 `devices.public_key` 匹配的证书指纹，且设备未被吊销。`device.revoke` 立即断开对应会话并失败在途调用。
- 证书生命周期：每次签发把 serial / 指纹 / PEM / 有效期写入 `device_certificates`；同一设备重新
  enroll 视为密钥轮换，旧证书立即标记吊销。吊销与轮换都会重新生成 CRL（CA 私钥签名，
  落盘为 `executor-crl.pem`），`ExecutorHub` 用 CRL 重建 TLS 客户端校验器；新握手被拒绝，
  已建立会话由 `device.revoke` 显式关闭。当前使用 CRL 而非 OCSP，避免额外在线响应服务。

**协议帧**（`sbot_protocol::executor`）

| 帧 | 方向 | 说明 |
|---|---|---|
| `enroll` / `enrolled` | E→C / C→E | 一次性 ticket + CSR 换取证书链与 CA |
| `hello` / `hello_ack` | E→C / C→E | 协议版本、设备/工作区、工具清单、工作区根；拒绝时带原因 |
| `heartbeat` / `heartbeat_ack` | E→C / C→E | 10s 心跳；Core 30s 无帧即判定断线 |
| `invoke` | C→E | 调用 id、tool、参数、task/run/workspace、超时 |
| `cancel` | C→E | 协作取消；执行器取消对应调用令牌 |
| `progress` | E→C | 进度消息与百分比（可选） |
| `completed` / `failed` | E→C | `ToolOutput` 镜像或稳定错误 kind（可重建 `ToolError`） |
| `materialize` / `materialized` | C→E / E→C | 任务启动前把上下文包 UTF-8 文件源写入执行器工作区，回报 written/skipped/rejected |
| `prepare_workspace` / `workspace_prepared` | C→E / E→C | 工作区根物化与可写性检查 |

**会话与路由**

- `ExecutorHub` 维护 `device_id -> DeviceSession`，每个会话有独立出站队列与待完成调用表；重连会替换旧会话并失败旧调用。
- 设备绑定的任务只走远程：`ToolRegistry.remote` 设置后，`execute_tool` 按 `task.device_id` 选择 `RemoteToolDispatcher`；未连接、工具不在能力清单或指纹不匹配都直接失败，不回落本地执行，避免副作用发生在错误机器上。
- 远程调用复用 P2 异步工具契约：`invoke` 立即返回 `Started`，完成/失败由 `ToolReporter` 回投，Run 的 drain、回执、撤销、`tool.status`、`tool.stop` 与本地异步工具完全一致。Core 侧另有 `timeout + 10s` 兜底，防止执行器卡死。
- 断线：会话结束 → 失败在途调用 → 设备标记 `Offline` → 运行中的任务转 `Blocked`（复用 `watchdog_handled`，避免 worker 抢先写 `Cancelled`）。重连 → `resume_device_tasks` 按并发/日配额恢复 `Blocked` 任务为新的 Run。
- 执行器进程把 `fs.*`、`shell.exec` 等工具限制在 `--workspace-root`；Core 仍负责策略、审批与凭据注入，审计只记录调用元数据，不记录明文参数或文件内容。
- 上下文物化：设备绑定任务在加载上下文包时，Core 把文件源和文件夹直接子文件（UTF-8、单文件 ≤256 KiB、单任务 ≤8 MiB/128 个）经 `materialize` 帧写入执行器工作区。执行器拒绝绝对路径与 `..`；目标已存在且内容不同则回报 `rejected`，不覆盖设备侧修改。相同内容回报 `skipped`，重复启动幂等。

**运维接口**

- RPC：`device.enroll_ticket`（本地控制器，返回 token/CA/指纹，不落审计）、`device.executors`（在线会话）、`device.revoke`（联动断线）。
- CLI：`sbot device enroll-ticket --ca-out ca.pem`、`sbot device executors`；端侧 `sbot-executor enroll` / `sbot-executor run`。
- 配置：`[executor] enabled / bind / pki_dir`，或 `SBOT_EXECUTOR_ENABLED` / `SBOT_EXECUTOR_BIND`。默认关闭，启用时监听回环地址；对外暴露应经出站隧道或显式绑定。

**边界**：`prepare_workspace` 只负责工作区根的存在性与可写性检查。上下文物化是单向、尽力而为的：Core 只推送 UTF-8 文本，不删除或覆盖设备侧文件；URL 源没有可推送的文件。执行器产生的文件与撤销备份仍只存在于设备工作区，Core 保存路径/摘要引用，不把设备文件拉回本地；跨设备双向文件流与二进制上下文仍是后续项。

### 4.12 产品增强能力映射

产品层新增能力不改变五模块，而是对现有模块的扩展：

| 产品能力 | 复用/扩展 | 说明 |
|---|---|---|
| 行动回执与撤销 | Tool Runtime + Event Store + Artifact | 工具声明 `reversible` 与 `compensator`；回执由事件投影生成；撤销写审计 |
| 注意力收件箱 | Router / Notices / Outbox + Notification | 通知先入队，按优先级与打断预算合并；简报聚合；批量审批、稍后提醒、成员委托 |
| 项目空间 | Domain + Memory | `Project` 聚合；任务/线程/交付物/决策归属；记忆按项目分区 |
| 上下文包 | Memory + Retrieval | `ContextPack` 保存附件与索引；注入引用，支持链式召回 |
| 监控中心 | Source / Trigger + Scheduler | Watch 作为 Source 配置；程序快筛 + 语义过滤 |
| 投机执行与静默准备 | Run + `speculative_tasks` + Outbox | 独立并发信号量；确定性价值评分 >= 阈值则正常交付，否则任务转 `Discarded`、只写审计与 `Silenced` 摘要 |
| 人工接管与共驾 | Task/Run 状态机 + Protocol | `Paused / CoDrive` 状态；命令幂等；单控制端 |
| 线程订阅中心与上下文图谱 | Subscription + Memory | 复用订阅表；引用图由对象 ID/引用边投影 |
| 示范一次，重复执行 | Skills + Run Trace | 从事件轨迹抽取步骤/参数/权限，生成技能草案 |
| 反馈与学习闭环 | Memory + Policy + Eval | 反馈候选需审核后生效；回归评测 |
| 运维与成本中心 | Observability + Model Gateway | 健康检查、预算、成本、数据导出 |

---

## 5. 数据与存储

### 5.1 存储选型

| 场景 | 存储 | 理由 |
|---|---|---|
| 本地单机 | SQLite（WAL） | 零运维、事务、全文检索、单文件备份 |
| 云端 | PostgreSQL | 并发、复制、备份、行级安全 |
| 向量 | sqlite-vec / pgvector | 与主库同源，减少组件 |
| 交付物 | 本地文件 / S3 兼容对象存储 | 大文件、签名 URL |
| 缓存 | 内存 + 可选 Redis | 会话、限流、推送（P1） |
| 密钥 | OS Keychain / Vault | 不落业务库 |

### 5.2 事件日志

所有领域变更以事件追加：

```rust
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub v: u16,
    pub id: EventId,          // ULID
    pub workspace_id: WorkspaceId,
    pub seq: u64,             // 工作区内单调递增
    pub ts: DateTime<Utc>,
    pub kind: EventKind,
    pub aggregate_id: String,
    pub causation_id: Option<EventId>,
    pub correlation_id: Option<String>,
    pub payload: serde_json::Value,
}
```

- `seq` 用于客户端增量同步与断点续传。
- 事件不可变；修正通过新事件表达。
- 投影表（tasks/runs/approvals/...）可重建。
- 定期快照 + 回放，控制启动时间。

### 5.3 核心表（SQLite/Postgres 兼容）

```sql
CREATE TABLE workspaces (
  id            TEXT PRIMARY KEY,
  name          TEXT NOT NULL,
  settings_json TEXT NOT NULL DEFAULT '{}',
  created_at    INTEGER NOT NULL
);

CREATE TABLE channels (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  kind          TEXT NOT NULL,           -- feishu / email / github / ...
  config_json   TEXT NOT NULL,
  enabled       INTEGER NOT NULL DEFAULT 1,
  read_position TEXT,
  created_at    INTEGER NOT NULL
);

CREATE TABLE threads (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  channel_id    TEXT NOT NULL,
  external_id   TEXT NOT NULL,
  title         TEXT,
  state         TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  UNIQUE (channel_id, external_id)
);

CREATE TABLE triggers (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  channel_id    TEXT NOT NULL,
  thread_id     TEXT NOT NULL,
  external_id   TEXT,
  actor         TEXT,
  content_json  TEXT NOT NULL,
  disposition   TEXT NOT NULL,           -- accepted / filtered / duplicate
  received_at   INTEGER NOT NULL,
  UNIQUE (channel_id, external_id)
);

-- 一个 Trigger 可关联多个 Thread（主线程 + 关联上下文）
CREATE TABLE trigger_threads (
  trigger_id    TEXT NOT NULL,
  thread_id     TEXT NOT NULL,
  relation      TEXT NOT NULL,           -- primary / correlation
  PRIMARY KEY (trigger_id, thread_id)
);

CREATE TABLE tasks (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  thread_id     TEXT,                    -- 主线程；NULL = 用户直接创建，无外部 Thread；内部绑定见 thread_task_subscriptions
  title         TEXT NOT NULL,
  state         TEXT NOT NULL,
  mandate_json  TEXT NOT NULL,
  policy_version INTEGER NOT NULL,
  created_at    INTEGER NOT NULL,
  ended_at      INTEGER
);

-- Task 与 Thread 的内部绑定；迁移 0011 从 subscriptions 重命名以保留数据
CREATE TABLE thread_task_subscriptions (
  thread_id     TEXT NOT NULL,
  task_id       TEXT NOT NULL,
  kind          TEXT NOT NULL,           -- primary / context
  created_at    INTEGER NOT NULL,
  PRIMARY KEY (thread_id, task_id)
);

-- M2-J1 用户订阅：关注外部 PR/邮件串/群话题；target 为外部键
-- thread_id 可选，存在时用于读取时计算是否直通到活跃任务
CREATE TABLE subscriptions (
  id               TEXT PRIMARY KEY,
  workspace_id     TEXT NOT NULL,
  kind             TEXT NOT NULL,        -- thread / pr / email_thread / group_topic
  target           TEXT NOT NULL,
  thread_id        TEXT,
  label            TEXT,
  state            TEXT NOT NULL DEFAULT 'active',
  created_by       TEXT NOT NULL,
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL,
  last_activity_at INTEGER,
  UNIQUE (workspace_id, kind, target)
);

CREATE TABLE runs (
  id            TEXT PRIMARY KEY,
  task_id       TEXT NOT NULL,
  state         TEXT NOT NULL,
  model         TEXT,
  started_at    INTEGER NOT NULL,
  ended_at      INTEGER,
  report_json   TEXT
);

CREATE TABLE events (
  id            TEXT PRIMARY KEY,
  v             INTEGER NOT NULL DEFAULT 1,
  workspace_id  TEXT NOT NULL,
  seq           INTEGER NOT NULL,
  kind          TEXT NOT NULL,
  aggregate_id  TEXT NOT NULL,
  causation_id  TEXT,
  correlation_id TEXT,
  payload_json  TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  UNIQUE (workspace_id, seq)
);

CREATE TABLE approvals (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  task_id       TEXT NOT NULL,
  run_id        TEXT NOT NULL,
  action_json   TEXT NOT NULL,
  risk          TEXT NOT NULL,
  policy_rule_id TEXT,
  state         TEXT NOT NULL,
  requested_at  INTEGER NOT NULL,
  expires_at    INTEGER,
  decided_at    INTEGER,
  decided_by    TEXT,
  delegation_id TEXT
);

-- M1 最小成员与审批委托；完整团队/角色在 P1-07
CREATE TABLE workspace_members (
  workspace_id  TEXT NOT NULL,
  user_id       TEXT NOT NULL,
  role          TEXT NOT NULL,           -- owner / approver / member
  status        TEXT NOT NULL,           -- active / invited / revoked
  created_at    INTEGER NOT NULL,
  PRIMARY KEY (workspace_id, user_id)
);

CREATE TABLE approval_delegations (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  from_user     TEXT NOT NULL,
  to_user       TEXT NOT NULL,
  scope         TEXT NOT NULL,           -- approval / rule / channel
  scope_ref     TEXT,
  state         TEXT NOT NULL,           -- active / revoked / expired
  expires_at    INTEGER,
  created_at    INTEGER NOT NULL
);

CREATE TABLE artifacts (
  id            TEXT PRIMARY KEY,
  task_id       TEXT NOT NULL,
  kind          TEXT NOT NULL,
  uri           TEXT NOT NULL,
  metadata_json TEXT NOT NULL,
  created_at    INTEGER NOT NULL
);

-- 记忆表以 MEMORY.md 5.2 为准；以下为核心字段摘要
CREATE TABLE memories (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  project_id    TEXT,
  scope_type    TEXT NOT NULL,           -- user / workspace / project / session
  scope_id      TEXT NOT NULL,
  tier          TEXT NOT NULL,           -- episodic / semantic / core
  kind          TEXT NOT NULL,           -- fact / preference / decision / constraint / summary
  content       TEXT NOT NULL,
  source_ref    TEXT,
  confidence    REAL,
  state         TEXT NOT NULL,           -- candidate / active / archived / superseded / deleted
  created_at    INTEGER NOT NULL
);

CREATE TABLE devices (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  name          TEXT NOT NULL,
  platform      TEXT NOT NULL,
  public_key    TEXT NOT NULL,
  capabilities_json TEXT NOT NULL,
  status        TEXT NOT NULL,
  last_seen_at  INTEGER
);

CREATE TABLE outbox (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  channel_id    TEXT NOT NULL,
  idempotency_key TEXT NOT NULL,
  payload_json  TEXT NOT NULL,
  state         TEXT NOT NULL,
  attempts      INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER,
  created_at    INTEGER NOT NULL,
  UNIQUE (workspace_id, idempotency_key)
);

CREATE INDEX idx_events_ws_seq ON events (workspace_id, seq);
CREATE INDEX idx_triggers_thread ON triggers (thread_id, received_at);
CREATE INDEX idx_tasks_ws_state ON tasks (workspace_id, state);
CREATE INDEX idx_runs_task ON runs (task_id);
CREATE INDEX idx_subscriptions_task ON thread_task_subscriptions (task_id);
CREATE INDEX idx_subscriptions_workspace_state ON subscriptions (workspace_id, state, last_activity_at DESC);
CREATE INDEX idx_subscriptions_thread ON subscriptions (thread_id);
CREATE INDEX idx_approvals_state ON approvals (state, requested_at);
CREATE INDEX idx_approvals_expires ON approvals (state, expires_at);
CREATE INDEX idx_delegations_user ON approval_delegations (workspace_id, to_user, state);
CREATE INDEX idx_members_user ON workspace_members (workspace_id, status);
CREATE INDEX idx_outbox_state ON outbox (state, next_attempt_at);
```

### 5.4 产品层新增实体

| 实体 | 关键字段 | 说明 |
|---|---|---|
| `projects` | id, workspace_id, name, goal, state, created_at | 项目空间 |
| `project_items` | project_id, kind, ref_id | 任务/线程/交付物/决策归属 |
| `context_packs` | id, workspace_id, task_id, project_id, source_refs, state, created_at | 上下文包 |
| `receipts` | id, workspace_id, task_id, actions_json, reversible, undo_state, undo_expires_at, undone_at | 行动回执 |
| `watches` | id, workspace_id, query, schedule, action, state, last_checked_at | 监控中心 |
| `notifications` | id, workspace_id, user_id, priority, state, payload, created_at, read_at | 注意力队列 |
| `feedback` | id, task_id, run_id, rating, correction, applied, created_at | 反馈闭环 |

### 5.5 一致性

- 领域命令在单事务内修改聚合与 Outbox。
- 外部副作用（发消息、调 API）在事务提交后由 Outbox worker 执行。
- 至少一次投递 + `outbox.idempotency_key` 唯一约束；失败重试带退避与死信。
- 用户直接创建的任务 `tasks.thread_id` 为 NULL；Task 与 Thread 的内部绑定走 `thread_task_subscriptions`，用户关注的外部对象走 `subscriptions`。
- 读模型最终一致；UI 以事件流为准，投影落后可接受。

---

## 6. 协议与 API

### 6.1 传输

- 客户端 ↔ Core：WebSocket + JSON-RPC 2.0；大附件走 HTTP 预签名 URL。
- 云端内部：可选用 gRPC（P1）；本地用进程间 WebSocket/Unix Socket。
- `sbotd` ↔ Core：出站 WebSocket + mTLS（云端）或本机 Unix Socket。

### 6.2 消息信封

```json
{
  "jsonrpc": "2.0",
  "id": "01J8Z9...",
  "method": "task.create",
  "params": {
    "workspace_id": "ws_01",
    "title": "调研竞品",
    "input": "重点看远程控制",
    "device": "auto",
    "autonomy": "L2",
    "idempotency_key": "01J8Z9..."
  }
}
```

事件推送：

```json
{
  "jsonrpc": "2.0",
  "method": "task.updated",
  "params": {
    "seq": 1042,
    "task_id": "task_01",
    "state": "waiting_approval",
    "summary": "等待批准发送邮件",
    "ts": "2026-12-02T03:21:00Z"
  }
}
```

### 6.3 方法表（节选）

| 方法 | 方向 | 说明 |
|---|---|---|
| `workspace.list` | C→S | 列出工作区 |
| `task.create` | C→S | 创建任务（幂等键） |
| `task.send` | C→S | 向任务追加消息 |
| `task.stop` | C→S | 停止任务/运行 |
| `task.list` | C→S | 分页列出任务 |
| `task.get` | C→S | 任务详情 + 最近事件 |
| `task.pause` / `task.resume` | C→S | 暂停/继续任务 |
| `task.take_over` | C→S | 接管运行中的任务 |
| `task.hand_off` | C→S | 交还 Agent 继续执行 |
| `receipt.get` | C→S | 查看任务回执 |
| `receipt.undo` | C→S | 撤销可逆动作 |
| `project.list` / `project.create` | C→S | 项目空间 |
| `watch.list` / `watch.create` | C→S | 监控中心 |
| `notification.list` / `notification.ack` | C→S | 注意力收件箱 |
| `thread.subscribe` / `thread.unsubscribe` | C→S | 线程订阅 |
| `feedback.submit` | C→S | 赞/踩、纠正 |
| `approval.list` | C→S | 待审批列表 |
| `approval.respond` | C→S | 批准/拒绝/修改后批准 |
| `approval.delegate` | C→S | 将审批/规则委托给成员 |
| `delegation.list` / `delegation.revoke` | C→S | 查看/撤销委托 |
| `member.list` / `member.invite` / `member.revoke` | C→S | M1 最小成员管理 |
| `device.list` | C→S | 设备与在线状态 |
| `device.revoke` | C→S | 吊销设备 |
| `sync.subscribe` | C→S | 订阅工作区事件 |
| `sync.since` | C→S | 从 `seq` 拉齐事件 |
| `task.created` | S→C | 任务创建 |
| `task.updated` | S→C | 状态/摘要变更 |
| `run.delta` | S→C | 流式输出增量 |
| `run.tool_call` | S→C | 工具调用开始/结束 |
| `approval.requested` | S→C | 新审批 |
| `approval.decided` | S→C | 审批结果 |
| `artifact.created` | S→C | 新交付物 |
| `receipt.created` | S→C | 新回执 |
| `notification.created` | S→C | 新通知/简报 |
| `watch.triggered` | S→C | 监控命中 |
| `device.status` | S→C | 设备上下线 |
| `watchdog.alert` | S→C | 守护告警 |

### 6.4 同步与幂等

- 客户端保存 `last_seq`；重连调用 `sync.since`。
- 服务端保留事件窗口（本地默认 30 天；云端可配）。
- 命令带 `Idempotency-Key`；重复请求返回同一结果。
- 事件带 `v` 版本；不兼容变更提升主版本，旧客户端拒绝并提示升级。

### 6.5 错误模型

```json
{
  "jsonrpc": "2.0",
  "id": "01J8Z9...",
  "error": {
    "code": 40301,
    "message": "policy_denied",
    "data": { "rule": "deny-prod-shell", "risk": "R3" }
  }
}
```

| 码段 | 含义 |
|---|---|
| 400xx | 参数/协议错误 |
| 401xx | 未认证 |
| 403xx | 策略/权限拒绝 |
| 404xx | 资源不存在 |
| 409xx | 状态冲突/幂等冲突 |
| 429xx | 限流 |
| 500xx | 内部错误 |

---

## 7. 部署拓扑

### 7.1 本地模式（M0–M1）

```mermaid
flowchart LR
  Desktop["Desktop<br/>GPUI 壳 + 共享界面"] -->|Unix Socket / WS| Core["sbot-core"]
  Core --> DB[("SQLite")]
  Core --> D["sbotd（同机）"]
  Mobile["手机 Web / NSH"] -. 局域网直连（M2） .-> Core
  Mobile -. WSS / TLS .-> CF["Cloudflare Edge"]
  CF -. Tunnel .-> Tunnel["cloudflared（出站）"]
  Tunnel -. 本地 WS .-> Core
```

- 单机安装包：Desktop + Core + `sbotd` + SQLite + `cloudflared`。
- 开机自启：launchd / systemd / Windows Service（Core 与 cloudflared）。
- 关窗不停机；托盘管理。
- 远程控制 M1 经 Cloudflare Tunnel；无公网入站端口；局域网直连与自托管 Relay 在 M2 提供。
- `cloudflared` token 存 OS Keychain；隧道状态纳入健康检查。

### 7.2 云端常驻模式（P1）

```mermaid
flowchart LR
  Desktop --> GW["API Gateway"]
  Mobile --> GW
  GW --> Core["Core（无状态容器）"]
  Core --> PG[("Postgres")]
  Core --> S3[("对象存储")]
  Core --> Redis[("Redis / 队列")]
  D1["sbotd · 家用 Mac"] -->|出站 mTLS| GW
  D2["sbotd · 公司 Linux"] -->|出站 mTLS| GW
  Core --> Models["模型提供商"]
```

- Core 无状态，水平扩展；状态在 Postgres。
- 工作区单写者通过 lease/分区分配：网关按 `workspace_id` 哈希到实例，实例持有 Postgres/Redis 租约；只有租约持有者运行该工作区 Actor 并分配 `seq`，租约过期可抢占，旧实例停止写入。
- 设备出站连接，无需公网 IP。
- 设备离线：任务排队；上线后继续。
- 多区域：按工作区归属路由；数据驻留可配。

### 7.3 团队模式（P2）

- 多租户：`tenant_id` + `workspace_id`；行级安全。
- 角色：Owner / Admin / Member / Approver / Viewer。
- 共享信道、共享记忆、审批委托、审计导出。
- SSO（OIDC/SAML）、SCIM、IP 白名单。

### 7.4 自托管（P2）

- Docker Compose / Helm。
- 外部依赖：Postgres、S3、Redis、OIDC。
- BYO 模型与密钥；离线镜像。

---

## 8. 远程控制与同步

### 8.1 架构

```mermaid
sequenceDiagram
  participant P as 手机（NSH / Web）
  participant CF as Cloudflare Edge
  participant T as cloudflared（出站）
  participant C as Core
  participant D as sbotd
  P->>CF: WSS / TLS（M1 明文，M2 E2EE 密文）
  CF->>T: 隧道转发
  T->>C: 本地 WS
  C->>C: 鉴权、策略（M2 解密）
  C->>D: mTLS 命令
  D-->>C: 结果
  C-->>P: 事件（M1 TLS，M2 E2EE）
```

- M1：Cloudflare 终止边缘 TLS，可见内容与元数据；M2：Edge / Relay 只承载密文，不持有 E2EE 密钥。
- M1 使用 Cloudflare Tunnel；局域网直连（mDNS / 直连 WS）与自托管 Relay 在 M2 提供。
- 控制面/信令只使用 WebSocket + JSON-RPC；附件走独立 HTTPS；不依赖 SSE（Quick Tunnel 不支持 SSE）。
- 心跳 20–30s；断线指数退避重连；`sync.since(last_seq)` 拉齐；命令幂等。
- 推送（M2）只带元数据，点击后拉取密文。

### 8.2 配对与密钥

1. M1：Core 生成配对会话（`sid`、6 位确认码、5 分钟 TTL）；M2 增加临时 X25519 密钥对。
2. QR 包含：`sid`、传输端点（Cloudflare 域名）、协议版本；M2 增加 Core 公钥。
3. 手机打开 Web 控制台，提交配对请求 + 账号令牌（可选）；如启用 Access，先完成登录。
4. 人工比对 6 位确认码；Core 批准并登记浏览器会话。
5. M1：Core 签发短期能力令牌；M2：双方计算 `HKDF(X25519(priv, peer_pub))` 并派生 `c2s_key`、`s2c_key`、`nonce_prefix`。
6. M2：注册长期设备公钥（用于下次免扫码，需账号/生物识别）。
7. 会话令牌/密钥定期轮换；会话/设备可吊销。

### 8.3 消息格式

M1 直接使用 JSON-RPC over TLS；以下为 M2 E2EE 载荷格式：

```json
{
  "v": 1,
  "sid": "pair_01",
  "nonce": "base64url",
  "ciphertext": "base64url",
  "tag": "base64url"
}
```

- M2 AEAD：ChaCha20-Poly1305；每条消息唯一 nonce。
- M2 防重放：单调计数器 + 时间窗；重复/过期丢弃。
- 大消息分片；附件走独立密钥与预签名 URL。

### 8.4 能力令牌

```json
{
  "sub": "device_01",
  "workspace": "ws_01",
  "capabilities": ["task.read", "task.write", "approval.respond", "run.stop"],
  "deny": ["terminal.exec", "policy.write"],
  "risk_max": "R2",
  "exp": 1764732000,
  "jti": "01J8..."
}
```

- 令牌短期（默认 15 分钟）；M1 刷新需重新配对/账号认证，M2 需设备密钥 + 生物识别。
- R3 审批需二次确认：M1 使用独立 6 位确认码，M2 可使用生物识别。
- 所有远程命令记录审计；异常速率触发告警与降级。

### 8.5 离线与恢复

- 客户端缓存最近事件与交付物元数据；内容按需拉取。
- 命令队列：断线时排队，重连后按序提交；幂等键防重复。
- 冲突：以服务端事件为准；本地未提交命令可取消。
- 设备离线：任务进入 `Blocked`；恢复后 Watchdog 或调度器继续。
- WebSocket 心跳 20–30s；Cloudflare 网络发布或空闲超时可能断开，客户端指数退避重连。
- Quick Tunnel 重启后 URL 变化，需重新配对；Named Tunnel 主机名稳定，可自动重连。
- M1 Cloudflare 不可用时回退 Quick Tunnel 或重连；局域网/自托管 Relay 在 M2 提供，切换需提示用户，不静默降级安全。

### 8.6 Cloudflare Tunnel 集成

**组件：TunnelManager**

| 职责 | 说明 |
|---|---|
| 安装/检测 | 检测 `cloudflared`；缺失时引导安装或使用随包版本；检查出站 7844/QUIC 可达 |
| 模式选择 | Quick Tunnel / Named Tunnel（M1）；局域网 / 自托管 Relay（M2） |
| 生命周期 | 启动、健康检查、异常重启、停止；作为系统服务开机自启 |
| 配置 | 主机名、service URL、ingress；token 仅存 Keychain |
| 暴露范围 | 仅远程控制端点与客户端静态资源；不暴露管理/调试接口 |
| 健康与观测 | tunnel healthy、握手延迟、重连次数、流量；异常告警 |
| 回退 | M1 Cloudflare 故障 → Quick/重连；M2 → 局域网/自托管 Relay；切换需提示 |

**模式差异**

| 模式 | 账号/域名 | URL 稳定性 | 适用 |
|---|---|---|---|
| 局域网直连 | 无 | 局域网内稳定 | M2/原生；M1 Web 不做 |
| Quick Tunnel | 无 | 每次启动变化 | 演示/M0；无 SLA；200 在途请求；无 SSE；WebSocket 需实测 |
| Named Tunnel | Cloudflare 账号 + 域名 | 稳定 | 日常远程；可开机自启；可选 Access |
| 自托管 Relay | 自有服务器 | 稳定 | 企业/Cloudflare 不可用 |

**协议要点**

- WebSocket + JSON-RPC；不使用 SSE。
- Ping/Pong 心跳；断线重连 + `sync.since` + 幂等命令。
- M1：Cloudflare 终止边缘 TLS（可见内容）；M2：E2EE 在客户端与 Core 之间完成。
- 经 Cloudflare 提供的 Web 客户端需签名/固定资源；原生 App 优先，降低边缘篡改风险。

**安全要点**

- 隧道 token 最小权限、可轮换、不写日志/诊断包。
- 可选 Cloudflare Access：Web 用 OTP/SSO；原生 App 用 Service Token。
- Cloudflare 可见 IP/时序/流量大小等元数据；文档需明确此边界。
- 仅正式模式使用 Named Tunnel；Quick Tunnel 在产品中标注"仅演示"。

---

## 9. 客户端架构

### 9.1 GPUI Kit 桌面壳

**工程结构**

```text
apps/desktop/
├── Cargo.toml          # gpui-kit, sbot-client, sbot-protocol, nsh-platform-gpui
├── src/
│   ├── main.rs         # 应用入口、窗口、托盘
│   ├── shell/          # Dock、路由、全局快捷键、多窗口、托盘菜单
│   ├── shared_views.rs # nsh-platform-gpui 宿主：挂载 ui-kit 屏幕
│   ├── native/         # 经基准与 ADR 批准的 GPUI 原生组件
│   │   ├── timeline.rs # 时间线滚动容器（例外项）
│   │   ├── diff.rs     # Diff / 大文本查看（例外项）
│   │   └── charts.rs   # 成本/运行图表（例外项）
│   └── theme.rs        # 设计令牌 → GPUI Theme
└── tests/              # GPUI 集成测试 + 共享视图 parity 测试
```

**关键实现**

- `gpui-kit` 单依赖，重导出 GPUI / base / component / assets。
- `DockArea` 实现左中右三栏与可拖拽面板；壳层保留。
- 收件箱、任务、审批、回执、设置等屏幕默认由 `packages/ui-kit` 通过 `nsh-platform-gpui::AppView` 渲染，桌面不维护副本。
- GPUI 原生仅用于时间线滚动容器、Diff/大文本、图表等例外项；卡片、ViewModel 与状态语义仍复用共享层。
- 流式更新：后台 Tokio 任务读取事件 → 合并 → 每 16ms `cx.notify()`，避免逐 token 重绘。
- 状态：共享 `AppState` 投影；共享屏幕通过注入的 `ClientPort` 获取同一事件流；命令通过 `sbot-client` 发送。
- 多窗口：任务详情可 `open_window`；托盘菜单快速创建/暂停。
- 打包：`cargo bundle` / 平台工具；签名、公证、自动更新（P1）。

**性能注意**

- 时间线增量更新，避免全量重建。
- 大文件/Diff 分页加载；图片懒加载。
- 事件批处理与节流；后台任务不阻塞 UI 线程。
- 避免在渲染路径分配大对象；复用 `SharedString`。

### 9.2 NSH 多端

**工程结构**

```text
apps/mobile/
├── nsh.json
├── App.tsx              # 路由 + Provider，不含业务 UI
├── platform/           # 推送、语音、生物识别、分享、扫码（M2；M1 Web 只用系统相机扫码）
└── ext/
    └── sbot-client/    # Rust nshm：包装 crates/sbot-client
        ├── Cargo.toml
        └── src/lib.rs

packages/
├── ui-tokens/          # 设计令牌 → GPUI / NSH 主题
├── ui-core/            # 无头状态、ViewModel、格式化、ClientPort
└── ui-kit/             # 原语 + 领域组件 + 屏幕 + 布局 + 画廊
```

**Rust 扩展职责**

- 包装 `crates/sbot-client`：WebSocket + JSON-RPC、TLS、SQLite/内存缓存与断线重连；E2EE 在 M2 增加。
- 暴露类型化绑定给 TSX；不在 TSX 重复实现协议与加密。
- 推送注册（APNs/FCM）与 token 上报（M2）。
- 生物识别解锁（平台 API，M2）。

**TSX 职责**

- 只做路由、平台能力适配与生命周期；屏幕一律来自 `packages/ui-kit`。
- 离线提示、错误与空状态由共享屏幕处理；壳不复制页面。
- 语音输入/播报（平台能力）通过 `PlatformPort` 注入共享组件。

**构建**

```sh
nsh run apps/mobile --target web      # 远程控制台
nsh run apps/mobile --target ios      # iOS 模拟器
nsh run apps/mobile --target android  # Android
nsh run apps/mobile --target tui      # 终端
nsh run packages/ui-kit/gallery --target web  # 组件画廊
nsh package apps/mobile --target web  # 静态站点
```

> NSH 的 `nsh-platform-gpui` 允许同一视图嵌入桌面端；共享设计令牌保证视觉一致。组件拆分、复用矩阵与例外规则见 [UI 架构](UI-ARCHITECTURE.md)。

### 9.3 共享 UI 组件层（一次编写，多端复用）

详细设计、组件清单、复用矩阵与例外流程见 [UI 架构](UI-ARCHITECTURE.md)。本节只约束架构边界。

**分层**

| 层 | 位置 | 职责 |
|---|---|---|
| 令牌 | `packages/ui-tokens` | 颜色、字体、间距、圆角、动效；生成两端主题 |
| 无头状态 | `packages/ui-core` | `ClientPort`、事件归并、同步游标、ViewModel、格式化 |
| 共享界面 | `packages/ui-kit` | 原语、领域组件、屏幕、响应式布局、组件画廊 |
| 平台壳 | `apps/desktop`、`apps/mobile` | 启动、路由、平台能力、原生例外 |

**硬性边界**

- `ui-kit` 只做 UI：禁止 WebSocket/HTTP、Keychain、相机、推送等 I/O 与平台 API。
- 屏幕只接收 ViewModel 与语义动作；不拼协议、不计算权限。
- 同一屏幕只有一份实现；平台差异用 `layout` / `density` / `variant` 表达。
- 传输只实现一次：`crates/sbot-client` 供桌面直接使用，并通过 `nshm` 暴露给 NSH；禁止两套客户端逻辑。
- 原生分叉必须进入例外清单，具备基准、ADR、共享状态语义与 parity 测试；未登记的重复实现不允许合入。

### 9.4 共享设计系统

- `packages/ui-tokens/tokens.json`：颜色、字体、间距、圆角、动效，是唯一来源。
- 生成：GPUI Theme（Rust）+ NSH Theme（TSX）。
- 组件映射：按钮、输入、卡片、徽章、对话框、列表项由 `packages/ui-kit` 提供，两端复用同一语义。
- 原则：桌面信息密度高、手机触控优先；同一语义不同布局，不强求像素一致。

### 9.5 CLI / TUI

- CLI 用 Rust（clap）；命令直连 Core。
- TUI 可用 NSH TUI 目标或 ratatui；复用协议与状态。
- 适合服务器、SSH、CI 场景；支持 `--json` 输出。

---

## 10. 安全架构

### 10.1 威胁模型（STRIDE 摘要）

| 威胁 | 场景 | 缓解 |
|---|---|---|
| Spoofing | 伪造设备/用户 | 设备密钥、OIDC、mTLS、确认码 |
| Tampering | 篡改事件/命令 | 签名、TLS、E2EE（M2）、事件日志 |
| Repudiation | 否认操作 | 不可篡改审计、操作者绑定 |
| Information Disclosure | 凭据/数据泄露 | 凭据代理、脱敏、E2EE（M2）、最小权限 |
| Information Disclosure（元数据） | Cloudflare 可见 IP/时序/流量大小 | M1 TLS 终止于边缘，可见内容；M2 E2EE 保护内容；最小暴露；文档说明边界 |
| Spoofing（隧道凭据） | `cloudflared` token 泄露 | Keychain、最小权限、轮换、审计 |
| Denial of Service | 事件洪泛/任务爆炸 | 限流、配额、有界队列、熔断 |
| Elevation of Privilege | 提示词注入越权 | 来源标签、策略、审批、沙箱 |

### 10.2 信任边界与措施

| 边界 | 措施 |
|---|---|
| 客户端 ↔ Core | TLS；设备令牌；命令鉴权；速率限制 |
| 手机 ↔ Core（远程） | M1 TLS + 配对令牌；M2 E2EE；能力令牌；重放保护；会话/设备吊销 |
| 客户端 ↔ Cloudflare | TLS；Access 可选；Web 资源签名/固定；元数据最小化 |
| Core ↔ Cloudflare Edge / Relay | M1 TLS 终止于边缘；M2 零信任、只承载密文；token 最小权限；可自托管 |
| Core ↔ `sbotd` | mTLS；设备注册；能力白名单；出站连接 |
| Core ↔ 模型 | TLS；密钥隔离；请求脱敏；区域路由 |
| Core ↔ 外部信道 | OAuth/Token；最小 scope；Webhook 签名校验 |
| 工具执行 | 沙箱；网络/文件白名单；资源限制；审批 |
| 供应链 | 锁定依赖；SBOM；签名；漏洞扫描；公证 |

### 10.3 提示词注入纵深防御

1. **来源标记**：所有内容带来源与信任级别。
2. **指令层级**：系统 > 用户 > 工具/网页（仅数据）。
3. **工具约束**：参数 schema；路径/域名/命令白名单。
4. **策略与审批**：高风险动作强制人工。
5. **输出审查**：外发内容检查敏感信息。
6. **隔离**：不可信内容在独立上下文处理；不让其直接触发工具。
7. **红队**：持续注入测试与回归集。

### 10.4 审计

- 所有命令、审批、工具调用、凭据使用、设备操作写入审计日志。
- 日志防篡改：哈希链或只追加存储；可选外部 SIEM。
- 保留策略可配；支持按用户/任务/时间导出。
- 用户可见"这个任务做了什么"。

---

## 11. 性能与可靠性

### 11.1 性能目标

| 指标 | 目标 |
|---|---|
| Core 冷启动 | < 2s |
| 空闲内存 | < 80 MB（不含模型） |
| 事件追加 | p95 < 5 ms |
| 任务创建到首 token | p95 < 3s |
| 编排决策 | p95 < 4s |
| 工具调用调度 | p95 < 100 ms |
| 桌面时间线 | 1000 条 60fps |
| 手机重连 | < 2s |
| 远程隧道首包 | p95 < 800ms（同区域） |
| 隧道断线重连 | p95 < 5s |
| 并发运行 | 本地 4（可配 16） |
| 事件吞吐 | 1k triggers/min（本地） |

### 11.2 性能设计

- 单写 Actor 减少锁竞争；读投影无锁。
- 事件批处理与流式合并；UI 16ms 节流。
- 有界队列与背压；Trigger 合并而非无限堆积。
- 工具调用并发上限按设备与提供商配额。
- SQLite WAL + 合适索引；批量写入；定期 VACUUM。
- Prompt Cache 复用稳定前缀；上下文预算控制。
- 大对象外置；按需读取；避免全量序列化。
- 资源门禁：release + mock + 无隧道下用 `scripts/resource-budget.sh` 测量冷启动与
  `VmRSS`（默认 2s / 80 MiB）；启动时及每 24h 清理 `.sbot/context` 溢出、
  `.sbot/undo` 撤销备份、`*.bak`/`*.pre-restore-*`/`*.pre-migrate-*`、日志与 1 天前的
  临时文件，保留期默认 30 天（`SBOT_CLEANUP_DAYS`），见 [ADR-0034](../adr/0034-resource-budgets-and-cleanup.md)。

### 11.3 可靠性

| 场景 | 机制 |
|---|---|
| Core 崩溃 | 事件日志恢复；无工具调用证据的任务新建 Run 重派，已有副作用的任务转 `Blocked` 等人工确认 |
| 设备掉线 | 任务 `Blocked`；重连继续；幂等 |
| `cloudflared` 退出 | 自动重启；失败告警；M1 回退 Quick/重连，M2 回退局域网/自托管 Relay |
| 模型超时/限流 | 重试、退避、降级、切换 Provider |
| 信道故障 | Outbox 重试；死信；告警 |
| 数据库损坏 | 备份 + WAL；快照；完整性检查 |
| 升级失败 | 版本化迁移；回滚；双版本并存（P1） |
| 磁盘满 | 配额、清理策略、告警、暂停写入 |

### 11.4 SLO

- 云端控制平面：99.9% 可用；p95 API < 300ms。
- 本地：99.5% 可用；任务恢复率 99%。
- 远程连接：98% 在 2s 内建立（含 Cloudflare Tunnel / Relay）。
- 隧道可用性：目标 99.5%（取决于 Cloudflare）；健康检查与回退。
- 数据耐久：云端 99.999999999%（对象存储）；本地每日备份。

---

## 12. 可观测性

- **日志**：结构化 JSON；字段含 `workspace_id`、`task_id`、`run_id`、`trace_id`；默认脱敏。
- **追踪**：OpenTelemetry；Span 覆盖 Trigger → Eval → Task → Run → Tool → Model。
- **指标**：Prometheus；任务数、成功率、时延、Token、成本、队列、错误率。
- **隧道指标**：tunnel healthy、重连次数、握手延迟、流量；异常告警。
- **审计**：独立只追加日志；与业务日志分离。
- **诊断包**：一键导出（脱敏）；含配置、事件、日志、指标快照。
- **本地可视化**：桌面"运行轨迹"面板；时间线、工具耗时、成本。
- **告警**：Watchdog → 桌面/手机；云端可接 PagerDuty/Slack。

---

## 13. 工程结构

```text
sbot/
├── Cargo.toml
├── rust-toolchain.toml
├── crates/
│   ├── sbot-domain/
│   ├── sbot-engine/
│   ├── sbot-store/
│   ├── sbot-model/
│   ├── sbot-tools/
│   ├── sbot-channels/
│   ├── sbot-policy/
│   ├── sbot-memory/
│   ├── sbot-protocol/
│   ├── sbot-client/     共享客户端运行时：WS/JSON-RPC/TLS/缓存（E2EE M2）
│   ├── sbot-daemon/
│   ├── sbot-server/
│   ├── sbot-relay/
│   └── sbot-watchdog/
├── apps/
│   ├── desktop/         # GPUI Kit 壳 + 原生例外
│   ├── mobile/          # NSH 壳：iOS / Android / Web / TUI
│   └── cli/             # CLI
├── packages/
│   ├── ui-tokens/       # 设计令牌与主题生成
│   ├── ui-core/         # 无头状态、ViewModel、ClientPort
│   └── ui-kit/          # 共享原语 / 领域组件 / 屏幕 / 布局 / 画廊
├── migrations/
│   ├── sqlite/
│   └── postgres/
├── docs/
├── xtask/                # 构建、打包、发布
└── .github/workflows/    # CI 矩阵
```

### 13.1 工程规范

- `cargo fmt` + `clippy -D warnings`；禁止 `unwrap()`/`expect()` 于生产路径（测试可用）。
- 错误：`thiserror`（库）+ `anyhow`（二进制边界）；错误码稳定。
- 异步：Tokio；禁止阻塞；`spawn_blocking` 处理 CPU/文件。
- 测试：单元 + 集成 + 端到端；`cargo nextest`；关键路径属性测试。
- 数据库：SQLx 编译期校验；迁移双向；备份测试。
- 协议：版本化；兼容性测试；客户端/服务端契约测试。
- 安全：`cargo audit`、`cargo deny`；SBOM；秘密扫描。
- UI：共享组件分层与复用规则见 [UI 架构](UI-ARCHITECTURE.md)；`ui-kit` 禁止 I/O；新增屏幕必须映射到共享组件或登记原生例外。
- CI：macOS/Windows/Linux 矩阵；缓存；产物签名。

---

## 14. 技术风险与验证计划

| 风险 | 验证 | 决策点 |
|---|---|---|
| GPUI Kit API 不稳定 | 用 M0 做时间线/审批原型；锁定版本 | M0 末评估是否需自维护分支 |
| NSH 移动端成熟度 | 用 M0 做配对+审批最小 App；真机测试 | M1 决定 Web 优先或原生 |
| 远程 TLS 与配对 | Cloudflare Quick/Named Tunnel + WebSocket + TLS + 配对令牌；重启重连 | M0 末安全评审 |
| 远程 E2EE 与推送（M2） | WebCrypto/WASM E2EE + 推送元数据 | M2 前安全评审 |
| Cloudflare Tunnel 可用性/区域 | Quick/Named 端到端测试；中国大陆网络实测 | M0 末决定自托管 Relay 是否作为默认回退 |
| Quick Tunnel 限制 | WebSocket、并发、无 SSE 验证 | Quick 仅演示；Named 为正式 |
| WebSocket 断连 | 心跳、重连、断点续传压测 | M0 末 |
| 域名 onboarding 摩擦 | 无域名用户测试 | M1 决定是否提供托管子域（付费） |
| 异步工具语义 | 长任务 + 停止 + 恢复测试 | M0 末 |
| 事件溯源性能 | 10 万事件回放、投影重建基准 | M1 前 |
| 多设备路由 | 两台设备 + 文件任务演练 | M1 末 |
| 共享 UI 与桌面原生分叉 | 桌面嵌入 NSH 屏幕的性能基准；P0 屏幕共享覆盖率审计 | M0 末确定例外清单 |
| 提示词注入 | 红队集 + 自动化回归 | M1 前 |
| 成本控制 | 单任务预算与模型降级实测 | M1 中 |

### 14.1 M0 技术验证清单

1. Rust Core 跑通：Trigger → Eval → Task → Run → Tool → Report。
2. 飞书或 CLI 单信道闭环。
3. 异步工具 `start/stop` 与取消。
4. GPUI Kit 桌面壳 + NSH 共享屏幕嵌入（收件箱/审批）。
5. NSH Web 配对 + 审批，复用同一 `ui-kit` 组件。
6. SQLite 事件日志 + 断线同步。
7. Watchdog 卡死检测。
8. Cloudflare Quick/Named Tunnel + WebSocket + TLS + 配对令牌；重启后自动重连。
9. 无公网入站端口；隧道 token 不出现在日志/诊断包。

---

## 15. 架构决策记录（ADR 摘要）

| ADR | 决策 | 状态 |
|---|---|---|
| ADR-001 | Core 与 UI 进程分离 | 接受 |
| ADR-002 | 每工作区单写 Actor + 事件溯源 | 接受 |
| ADR-003 | JSON-RPC 2.0 over WebSocket | 接受 |
| ADR-004 | SQLite 本地 / Postgres 云端 | 接受 |
| ADR-005 | 远程控制 M1 TLS + 配对令牌；E2EE 在 M2 提供 | 接受 |
| ADR-006 | 工具风险分级 + 审批 | 接受 |
| ADR-007 | 桌面 GPUI Kit 壳、跨端界面 NSH 共享、移动 NSH | 接受 |
| ADR-008 | 首发本地模式，云端常驻后置 | 接受 |
| ADR-009 | 开放核心 + 商业云 | 待定 |
| ADR-010 | 个人微信自动化不做 | 接受 |
| ADR-011 | 行动回执默认开启；撤销按风险与可逆性分级 | 接受 |
| ADR-012 | 项目空间是聚合视图与记忆分区，不承载执行上下文 | 接受 |
| ADR-013 | 远程默认 Cloudflare Tunnel；Quick 仅演示；远程协议 WebSocket-only | 接受 |
| ADR-014 | 自托管 Relay 保留为回退与企业选项 | 接受 |
| ADR-015 | 跨端界面在 `packages/ui-kit` 一次编写、多端复用；桌面仅壳与经基准/ADR 批准的原生例外可分叉 | 接受 |
| ADR-016 | 记忆是 Core 内部子系统，不对外暴露 MCP/HTTP/ACP；核心记忆是语义记忆的 `core` tier；本地多语言向量 M1 默认开启，质量等级 `low`（`multilingual-e5-small`）/`high`（`Qwen3-Embedding-0.6B`），可关闭 | 待评审 |
| ADR-017 | M1 移动端为手机浏览器 Web（不装 App/PWA）；远程 TLS 1.3 + 配对令牌；E2EE/推送/生物识别/局域网直连 M2 | 接受 |
| ADR-018 | Task/Run/Approval 三级状态：审批拒绝进 `WaitingInput` 不取消任务；策略 `deny>ask>allow`；成员委托在 M1 以最小成员模型提供 | 接受 |

---

## 16. 参考

- [DeepSeek Super-agent 设计探索](https://zhuanlan.zhihu.com/p/2099987320443237060)
- [dsh-superagent-prototype](https://github.com/deepseek-ai/dsh-superagent-prototype)
- [ZCode Remote Control](https://zcode.z.ai/cn/docs/remote-control)
- [GPUI Kit](https://github.com/longbridge/gpui-kit) · [文档](https://gpui-kit.com)
- [Native Shell](https://github.com/longbridge/nsh) · [文档](https://nsh.dev)
- [OpenCode Console / Go](https://opencode.ai/docs/console/go) · [文档](https://opencode.ai/docs/zen)
- [DeepSeek API](https://api-docs.deepseek.com/)
- [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/) · [TryCloudflare](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/trycloudflare/) · [WebSocket](https://developers.cloudflare.com/network/websockets/)
- [GPUI](https://gpui.rs)
