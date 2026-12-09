# SBOT

> 一个持续在线、跨设备、可远程托管的通用智能体。  
> Super-agent Bot — **SBOT**（暂定名）

SBOT 不是"更聪明的聊天框"，而是数字环境中的常驻协作者：它在后台观察你关心的信道，并行推进多项任务，把冗长的执行过程留在后台，只在你需要决策或验收时出现。你可以在桌面上使用它，也可以从手机远程查看、追问、审批和叫停。

---

## 一句话定位

**把电脑、手机与云端连成同一个 Superagent 系统：执行留在数据所在处，控制权始终在你手里。**

- **通用**：不只写代码。信息筛选、研究写作、文档处理、日程邮件、自动化值守、软件研发都是它的工作场景。
- **连续**：每个 Bot 跨 IM、邮件、GitHub、桌面与手机保持同一个"它"，不需要你记住哪个 Session 里有哪段上下文。
- **并发**：每个 Bot 一个常驻主 Agent + 多个隔离执行器，多项任务同时推进、互不阻塞。
- **主动**：由环境事件（消息、邮件、评论、CI、定时器、文件变化）驱动，而不只是等你输入。
- **持久**：核心与 UI 分离，桌面窗口关闭后仍在运行；支持本地常驻与云端常驻两种形态。
- **可控**：风险分级、审批、审计、凭据隔离、TLS 远程控制（E2EE 在 M2 提供），自治程度由你设定。
- **可托付**：每次行动有回执，可逆操作可撤销，高风险动作可审批。
- **不打扰**：注意力收件箱、免打扰时段与每日简报，默认只在需要你时出现。

---

## 文档导航

| 文档 | 内容 | 读者 |
|---|---|---|
| [产品需求文档（PRD）](docs/product/PRD.md) | 背景、定位、用户场景、领域模型、回执/注意力、功能规格、设计系统与动效、远程控制、指标与验收 | 产品、设计、研发 |
| [技术架构](docs/tech/ARCHITECTURE.md) | Rust Agent Core、事件驱动引擎、数据模型、协议、GPUI Kit / NSH 客户端、部署与安全 | 架构、研发 |
| [记忆子系统](docs/tech/MEMORY.md) | 原始对话/长期/核心/技能四层记忆、内部读写路径、开关/归档/导入导出、本地向量质量等级（low/high） | 架构、研发 |
| [UI 架构](docs/tech/UI-ARCHITECTURE.md) | 共享组件分层、工程目录、组件清单、跨端复用矩阵、桌面嵌入与原生例外 | 设计、研发 |
| [路线图](docs/plan/ROADMAP.md) | M0–M3 阶段目标、范围、验收标准、资源与风险 | 产品、项目管理 |
| [模型 Provider 规划](docs/product/MODEL-PROVIDERS.md) | 首批厂商、协议适配、模型能力矩阵、配置与验收 | 产品、研发 |
| [调研报告](docs/tech/RESEARCH.md) | DeepSeek Super-agent 原文解读、官方原型分析、ZCode 远程控制、GPUI Kit / NSH 技术调研、竞品格局 | 全员 |

---

## 技术路线

**GPUI Kit + NSH 共享组件层 + Rust Agent Core**

```mermaid
flowchart LR
  subgraph UI["客户端层"]
    K["共享 UI 组件层<br/>ui-tokens · ui-core · ui-kit"]
    D["SBOT Desktop<br/>GPUI 壳 + NSH 共享界面<br/>macOS / Windows / Linux"]
    M["SBOT Mobile · Web · TUI<br/>NSH 共享屏幕<br/>iOS / Android / Web / 终端"]
  end

  subgraph Core["Rust Agent Core（无头）"]
    R["Bot = 主 Agent<br/>每个 Bot 一个 Superagent"]
    W["执行器 Workers"]
    E["事件与调度"]
    P["策略与审批"]
    T["工具运行时"]
    S["存储与 Outbox"]
    G["模型网关"]
  end

  subgraph Exec["执行平面"]
    Daemon["sbotd<br/>本地设备守护进程"]
    Sandbox["沙箱 / 容器"]
  end

  K --> D
  K --> M
  D --> Core
  M --> Core
  Core --> Daemon
  Core --> Sandbox
```

- **Rust Agent Core**：无头常驻运行时，承载 DeepSeek Super-agent 思想的五个模块——双层架构、事件驱动、面向人的交互、计算/状态/环境分离、Watchdog。单二进制，跨平台，低内存，强并发安全。
- **GPUI Kit**：桌面壳与驾驶舱。窗口、Dock、托盘、时间线/图表等性能敏感组件用 GPUI 原生；收件箱、任务、审批、回执、设置等跨端屏幕通过 `nsh-platform-gpui` 复用共享实现。
- **NSH（Native Shell）**：一套 TSX/Rust 代码覆盖 iOS、Android、macOS、Windows、Linux、Web、TUI。跨端界面（收件箱、任务、审批、回执、设备、设置等）在 `packages/ui-kit` 只实现一次，桌面、手机、Web、TUI 共用同一套屏幕。
- **共享 UI 组件层**：`packages/ui-tokens`（令牌）+ `packages/ui-core`（无头状态与 ViewModel）+ `packages/ui-kit`（原语/领域组件/屏幕/布局）；平台壳只保留启动、路由与平台能力。组件拆分、复用矩阵与原生例外见 [UI 架构](docs/tech/UI-ARCHITECTURE.md)。

> 选择理由、版本与许可、风险见[技术架构](docs/tech/ARCHITECTURE.md)与[调研报告](docs/tech/RESEARCH.md)。

---

## 核心架构（摘要）

采用 DeepSeek 提出的 Super-agent 双层结构。**Bot 就是主 Agent，也就是一个独立的 Superagent**：工作区可以创建多个 Bot，每个 Bot 都是并列的主 Agent，拥有自己的会话、入站评估（Router 职责）、Worker 池、记忆分区与模型配置。`Router` 不是全局单例或独立层，而是每个 Bot 的入站评估职责。

1. **主 Agent（Bot / Superagent）**：用户创建并长期对话的常驻会话，同时承担飞书、邮件、Webhook 等入站事件的两级过滤与语义评估；只做评估、规划、派工、跟踪和汇总，不挂载任何执行工具。派工可指定 scope、risk_ceiling、autonomy、model 与 memory_mode，风险/自治只能收紧、不能越过工作区上限。多个 Bot 各自独立；入站绑定优先级为 Thread > Channel > 工作区默认 Bot，默认 Bot 只承接未绑定事件。
2. **入站事件队列**：非直通事件先持久化为 `pending` Trigger 并进入所属 Bot 的队列，按批窗口合并后由同一个 Bot 决策 `accept / stop / ignore`；Webhook 不再等待模型调用，进程重启后可恢复未决事件。被接受、忽略、直通和停止的事件都会写入 Bot 会话。
3. **执行器（Worker）**：上下文隔离，挂载完整工具，独立完成单一任务；不直接对外回复，终态/待审批汇报自动回流 Bot，由 Bot 统一回复原线程。Worker 可多对多订阅 Thread。
4. **事件驱动**：外部事件统一为 Trigger，经"程序快筛 + Bot 语义评估"两级过滤；已订阅 Thread 的后续事件直通所有活跃 Worker；上下文用 Inline & Spill 管理，支持链式召回。
5. **全双工交互**：耗时工具改为 `start()` / `stop()` 异步模型，后台执行不阻塞前台对话。
6. **计算、状态、环境分离**：Agent Loop 与持久化状态在 Core；真实执行环境留在用户设备，由无状态 `sbot-executor` 通过独立 mTLS 监听器出站接入。设备绑定任务只在设备侧产生副作用，断线进入 `Blocked`、重连按配额恢复。设备证书支持重签轮换，吊销会发布 CRL 并拒绝后续握手；任务启动前，上下文包中的 UTF-8 文件源会先落到执行器工作区（不覆盖设备侧改动）。
7. **Watchdog**：独立于主系统的控制回路，既监控进程存活，也判断任务是否有实质进展；可选 `sbot-watchdogd` 进程接管 tick，Core 在租约过期后自动回退到内置循环。阈值检测只产生告警，由隐藏 Watchdog Bot 结合运行轨迹判断是否需要干预；`run.restart` / `run.terminate` 由策略决定，默认进入审批收件箱，批准后才执行，内置 tick 不再直接杀任务。

产品层将 Session 隐藏为实现细节：用户先创建 **Bot（主 Agent / Superagent）** 并与之对话，Bot 把工作拆成**任务（Task）**交给 Worker；用户仍可在收件箱处理**审批（Approval）**、查看**交付物（Artifact）**与**设备（Device）**。

---

## 远程控制（与 ZCode 的差异）

ZCode 的远程控制是把桌面窗口临时开放给手机浏览器；SBOT 从架构上把"核心"与"窗口"分开：

- `sbotd` / Core 作为后台服务常驻，**桌面 UI 关闭后任务继续运行**。
- 手机端不是像素镜像，而是**任务收件箱**：审批、追问、叫停、查看交付物；多设备切换在 M2。
- M1 通过 **Cloudflare Tunnel（免费、出站）** 建立远程连接；局域网直连与自托管 Relay 在 M2 提供。
- M1 使用配对码 + **TLS 1.3 + 短期令牌**；E2EE 与设备密钥在 M2 提供，Cloudflare 在 E2EE 后只承载密文。
- 能力按工作区/设备/动作授权，高风险动作必须审批，支持一键停止全部任务与会话吊销。

| 传输模式 | 用途 | 约束 |
|---|---|---|
| 局域网直连 | M2 / 原生 | 延迟最低；原生 App，Web 需受信本地 TLS |
| Cloudflare Quick Tunnel | 演示 / M0 | 随机 URL、无 SLA、无 SSE；仅演示 |
| Cloudflare Named Tunnel | 日常远程 | 需自有域名；稳定主机名；可选 Access |
| 自托管 Relay | M2 / 企业 | 需运维；E2EE；回退方案 |

详见 [PRD 远程控制章节](docs/product/PRD.md#8-远程控制规格) 与 [架构远程控制章节](docs/tech/ARCHITECTURE.md#8-远程控制与同步)。

> 远程执行器默认关闭；启用后使用 `sbot device enroll-ticket` 签发一次性票据，端侧运行 `sbot-executor enroll` / `run`。详见 [架构 §4.11](docs/tech/ARCHITECTURE.md#411-远程执行器sbot-executor)。

---

## 快速启动（开发）

`scripts/start.sh` 把构建与启动串成一条命令：编译 `sbotd`、构建 `/m/` 移动网页与 GPUI 桌面壳，
启动 daemon 并打开桌面窗口。

```bash
./scripts/start.sh                 # 本机：桌面窗口 + http://127.0.0.1:8787/m/
./scripts/start.sh --tunnel        # 额外开启 Cloudflare Quick Tunnel，手机扫码可用
./scripts/start.sh --release       # release 构建
```

- 运行状态隔离在 `.dev/`：`.dev/data`（SQLite、`local.token`、`sbotd.log`）与 `.dev/workspace`；
  可用 `SBOT_DATA_DIR`、`SBOT_WORKSPACE_ROOT` 覆盖。
- 默认使用 `mock/echo` 离线 Provider；`--no-mock` 改用已配置的 Provider。
- 常用开关：`--no-build`（跳过构建）、`--no-web`（不构建 `/m/`）、`--no-desktop`（只跑 daemon）、
  `--keep-daemon`（关闭桌面窗口后保留 daemon）、`--port <port>`。
- `--tunnel` 启动后终端会打印远程 `/m/` 地址；在桌面「远程配对」页扫码并输入 6 位码即可。
- 依赖 `nsh`（Windows：`powershell -c "irm https://nsh.dev/install.ps1 | iex"`）与 Bash；
  Windows 使用 Git Bash 运行。脚本退出时会停止它启动的 daemon。

## 本地运行（当前实现）

> 当前代码已实现 M1 的 **本地 Core + 浏览器控制台 + CLI** 主链路：事件存储、编排/执行循环、
> 工具运行时、策略/审批、回执/撤销、记忆召回、注意力预算、Watchdog、配对与远程令牌。
> 桌面 GPUI 壳按 [ADR-0002](docs/adr/0002-web-console-first.md) 后移；Web 控制台
> 同时覆盖桌面宽屏与手机浏览器。NSH 移动端壳位于 `apps/mobile`，构建为静态站点后由
> daemon 以 `/m/` 提供，桌面 GPUI host 通过 `daemon_url` / `token` 参数复用同一份 app。

### 1. 构建

```bash
cargo build --release
```

需要 Rust stable（2024 edition）。产物为 `target/release/sbotd` 与 `target/release/sbot`。

### 2. 离线启动（无需模型 Key）

```bash
./target/release/sbotd \
  --data-dir ~/.sbot \
  --workspace-root ~/sbot-workspace \
  --bind 127.0.0.1:8787 \
  --mock
```

- 首次启动会在数据目录生成 `sbot.db` 与权限为 `0600` 的 `local.token`。
- 离线模式使用确定性的 `mock/echo` Provider，可演示任务创建、状态流转与 Web 事件流；
  它不会发起工具调用，因此审批/撤销需要配置真实模型后体验。
- 打开 <http://127.0.0.1:8787>；本地浏览器通过 `/api/session` 自动取得本地令牌。

### 3. 接入真实模型

设置任一 P0 Provider 的 Key 后直接启动即可。daemon 只会从**实际有 Key 的 Provider**
中选择默认模型，并把 default/router/worker/utility/judge 指向可用模型：

```bash
export OPENAI_API_KEY=...          # 或 DEEPSEEK_API_KEY / ANTHROPIC_API_KEY / GEMINI_API_KEY / OPENCODE_API_KEY
./target/release/sbotd --workspace-root ~/sbot-workspace
```

启动日志会显示最终选择，例如
`model gateway ready model=openai/gpt-6.1-sol source=defaults offline_mock=false`。

- 指定模型：`--model provider/model`。该 Provider 没有 Key 时启动直接失败，并提示缺少的
  环境变量，不会静默回退到 mock。
- 没有 Key：`mock_if_missing = true`（默认）时回退到 `mock/echo`；设为 `false` 则启动失败
  并列出可设置的环境变量。
- 安装器部署时，把 Key 写入 `~/.config/sbot/sbotd.env`（权限 `0600`），systemd 会自动加载；
  `sbot` CLI 会自动读取 `~/.local/share/sbot/local.token`，无需手动设置 `SBOT_DATA_DIR`。

未传 `--config` / `SBOT_CONFIG` 时，daemon 按以下顺序自动发现配置（取第一个存在的文件）：

1. `$XDG_CONFIG_HOME/sbot/sbot.toml`（默认 `~/.config/sbot/sbot.toml`，安装器写入）
2. `~/.config/sbot/sbot.toml`
3. `~/.sbot/config.toml`

`[model].config_path` 未设置时，Provider 注册表按
`$XDG_CONFIG_HOME/sbot/providers.toml` → `~/.config/sbot/providers.toml` →
`~/.sbot/providers.toml` 自动发现。示例见
[`config/sbot.example.toml`](config/sbot.example.toml) 与
[`config/providers.example.toml`](config/providers.example.toml)；
Provider 能力目录与四协议说明见 [`docs/product/MODEL-PROVIDERS.md`](docs/product/MODEL-PROVIDERS.md)。

### 4. CLI

```bash
./target/release/sbot run "整理今天的邮件并起草回复"
./target/release/sbot task list
./target/release/sbot task get <task_id>
./target/release/sbot approve                 # 列出待审批
./target/release/sbot approve <approval_id> --approve   # R3 需 --second-code
./target/release/sbot inbox summary
./target/release/sbot receipt get <task_id>
./target/release/sbot receipt undo <task_id>
./target/release/sbot memory list
./target/release/sbot memory export ~/sbot-backup.sbotmem
./target/release/sbot memory import ~/sbot-backup.sbotmem --dry-run
./target/release/sbot bot list
./target/release/sbot bot create --name "研究助理" --instructions "先确认目标再派工"
./target/release/sbot bot bind <bot_id> --thread <thread_id>
./target/release/sbot bot threads <bot_id>
./target/release/sbot bot delete <bot_id> --yes
./target/release/sbot device enroll-ticket --device-id <device_id>
./target/release/sbot device executors
./target/release/sbot status
```

CLI 按 `--token` / `SBOT_TOKEN` → `$SBOT_DATA_DIR/local.token` → `~/.sbot/local.token` → `$XDG_DATA_HOME/sbot/local.token`（默认 `~/.local/share/sbot/local.token`）顺序取令牌；
所有列表/详情命令支持 `--json`。

### 5. 远程 Web 与配对

```bash
./target/release/sbotd --workspace-root ~/sbot-workspace --tunnel
```

- 启动日志给出 `https://*.trycloudflare.com` 地址；Quick Tunnel 仅用于演示。
- 桌面「远程控制」调用 `pairing.create`，展示 `GET /api/pairing/{sid}/qr.svg` 二维码与 6 位配对码；
  二维码只包含 `{endpoint}/m/?sid=…`，配对码留在桌面，扫码后在手机输入，换取 15 分钟能力令牌。
- 未配对设备访问 `/rpc` 返回 401；远程不能修改策略、设置、设备或配对（返回 40301）。
- M1 为 TLS 1.3 + 配对令牌，E2EE 与 Named Tunnel 自动管理在 M2；Cloudflare 边缘可见内容。

### 6. 移动端 Web（`/m/`）

`apps/mobile` 是 NSH（Native Shell 0.8）TSX app，按 `design/index.html`（OpenDesign 板）实现：五个底部标签
（收件箱 / 项目 / 任务 / 设备 / 我），以及审批详情、任务接管、每日简报、回执撤销、语音助手与
扫码配对。桌面与手机共用同一份视图，宽度 ≥960pt 自动切换为桌面驾驶舱。

- 扫码配对：桌面二维码指向 `/m/?sid=…`；手机打开后输入桌面显示的 6 位码，调用 `pairing.claim`
  换取能力令牌；`/api/pairing/{sid}/qr.svg` 只对未领取、未过期的会话存在。
- 收件箱按「需要你决定 / 需要你补充 / 已静默 / 已完成 / 异常」组织；审批详情固定底部操作栏，
  R3 动作要求 6 位确认码。

```bash
# 需要 nsh 0.8：curl -fsSL https://nsh.dev/install.sh | sh
(cd apps/mobile && npm ci)             # NSH 会从 node_modules 解析 marked 等依赖
./scripts/build-mobile-web.sh          # 产物：apps/mobile/dist
./target/release/sbotd --workspace-root ~/sbot-workspace \
  --mobile-web-dir "$PWD/apps/mobile/dist"
```

- 打开 <http://127.0.0.1:8787/m/>；本机浏览器通过 `/api/session` 自动配对，远程访问则粘贴
  配对码换得的能力令牌（保存在 NSH Storage / localStorage）。
- `--mobile-web-dir` 也可用环境变量 `SBOT_MOBILE_WEB_DIR`；未指定时默认
  `<data_dir>/mobile-web`。目录不存在时 `/m/` 返回 503 并提示构建命令。
- 静态资源使用内容哈希长缓存；`index.html` 与 SPA 回退不缓存。CSP 为 NSH 运行时单独加上
  `wasm-unsafe-eval`，不影响原 Web 控制台。
- 桌面 GPUI 嵌入时由 host 注入 `host.params.daemon_url` 与 `host.params.token`；没有 host
  参数时按页面 origin、再退回 `http://127.0.0.1:8787` 连接 daemon。
- 修改设计 token 后运行 `node scripts/gen-nsh-theme.mjs`；`--check` 供 CI 校验
  `apps/mobile/theme.ts` / `theme.json` 是否最新。

### 7. 桌面端 GPUI

`apps/desktop` 是一个独立的 GPUI 窗口，通过 `nsh-platform-gpui::AppView` 嵌入与移动端
**同一份** NSH app；它不复制屏幕，只负责窗口、daemon 地址和本地令牌注入。

```bash
# Windows（PowerShell 或 Git Bash）
powershell -c "irm https://nsh.dev/install.ps1 | iex"
(cd apps/mobile && npm ci)
nsh build apps/mobile/App.tsx --release -o apps/desktop/assets
cargo build --manifest-path apps/desktop/Cargo.toml
SBOT_TOKEN=... SBOT_DESKTOP_URL=http://127.0.0.1:8787 ./apps/desktop/target/debug/sbot-desktop.exe

# Linux（需要 xkbcommon/xcb/Wayland/Vulkan 开发库）
./scripts/build-desktop.sh            # 生成 apps/desktop/assets/bundle.js 并编译
SBOT_DESKTOP_URL=http://127.0.0.1:8787 SBOT_DATA_DIR=~/.sbot ./apps/desktop/target/debug/sbot-desktop
```

- 窗口按显示可用区域自适应（设计尺寸 1440×900，标题栏与 DPI 已计入）；在 1440×900 屏上
  以 64px 图标栏 + 主区布局，检查器改为按需浮层，不再常驻占宽。
- `bundle.js` 旁会生成 `assets/` 图标目录；桌面壳把 `asset:/` 解析到该目录，部署时需一起复制。
- 令牌顺序：`SBOT_TOKEN` → `$SBOT_DATA_DIR/local.token` → `~/.sbot/local.token` →
  `$XDG_DATA_HOME/sbot/local.token`；日志只打印来源名，不打印令牌。
- 没有令牌时仍会打开应用并显示首次连接页；可用 `/api/session`、粘贴令牌或界面内的配对流程连接。
- `apps/desktop` 有独立 `Cargo.lock`，不加入根 workspace，因此不会拖慢
  `cargo test --workspace`；CI 由 `.github/workflows/desktop.yml` 在 Linux 与 Windows 上单独构建。
- Linux 需要 `libxkbcommon-x11`/`libxcb-xkb` 的 unversioned 开发库；`scripts/build-desktop.sh`
  会在缺失时用 `.syslib` 符号链接兜底。

### 8. 信道接入

- **飞书（Webhook 入站）**：设置 `SBOT_FEISHU_VERIFICATION_TOKEN`，在飞书开放平台把事件订阅
  指向 `/webhook/feishu`；支持 URL 校验、v2 文本消息、自身消息过滤，3 秒内调用
  `engine.submit_inbound`。长连接订阅仍在后续（M2）。
- **通用 Webhook**：设置 `SBOT_WEBHOOK_HMAC_SECRET`，向 `/webhook/generic` 发送
  `x-sbot-timestamp` / `x-sbot-nonce` / `x-sbot-signature` 签名请求；内置 5 分钟重放窗口与来源限流。
- **邮件**：`SBOT_SMTP_*` 用于发送；设置 `SBOT_IMAP_HOST/PORT/USERNAME/PASSWORD` 后 daemon
  自动启动 IMAP 轮询（默认 INBOX，30s），按 Message-ID/References 归档线程、去重、标记已读。
- 信道事件统一归一化为 Trigger，经 Router 筛选后创建任务；回复仍走原 Thread。

### 9. 测试与质量门禁

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
(cd crates/sbot-server/web && node --test logic.test.mjs)
(cd apps/mobile && npm ci && nsh test)
node scripts/gen-nsh-theme.mjs --check
```

### 已实现 / 后续

| 能力 | 状态 |
|---|---|
| Domain 状态机、ULID、事件信封 | ✅ |
| SQLite 事件日志、投影、FTS/向量记忆、审计哈希链 | ✅ |
| OpenAI Chat / OpenAI Responses / Anthropic / Gemini native / Mock | ✅ |
| fs/shell/http、DOCX/XLSX/PPTX/PDF、日历/定时器、Git、浏览器 CDP、剪贴板/截图、PTY | ✅（shell 已接 Linux Landlock/macOS Seatbelt） |
| 策略 deny>ask>allow、L0–L4、R3 二次确认、能力令牌、`cred://` 凭据代理 | ✅ |
| 成员角色与审批委托（delegation_id、过期/撤销校验） | ✅ |
| Trigger→Eval→Task→Run→Tool→Report、并发、暂停/停止、重试/导出、Router 模型筛选/线程直通 | ✅ |
| Bot 主 Agent：创建/会话、`worker.dispatch/list/status/send/stop`、Worker 汇报回流与汇总、跨重启会话 | ✅ |
| Bot 记忆：`memory.save/search`、偏好/约束/决策核心化并每轮注入、跨重启召回 | ✅ |
| 任务时间/Token/成本/工具调用预算与超限请示 | ✅ |
| 审批、回执/撤销、注意力预算/DND/摘要、每日简报 | ✅ |
| 记忆召回/候选/删除不再召回、`.sbotmem` 导入导出/dry-run、向量质量切换 | ✅（默认为离线 hash 向量） |
| 记忆版本历史、回滚、候选审核、核心晋升 | ✅ |
| 上下文包 v0：文件/文件夹/URL 注入、来源引用与失效降级 | ✅ |
| MCP 客户端：stdio/HTTP-SSE、握手、列工具、schema/风险映射 | ✅ |
| 飞书长连接 + Webhook、通用 HMAC Webhook、IMAP 轮询、SMTP 发送 | ✅ |
| 浏览器控制台（收件箱/任务/审批/回执/记忆/设备/设置/上下文包/诊断） | ✅ |
| 配对、本地/远程认证、WebSocket 同步、Quick/Named Tunnel | ✅ |
| Watchdog 无进展/循环检测与分级干预 | ✅ |
| Prometheus `/metrics`、脱敏诊断包导出 | ✅ |
| systemd/launchd/Windows 服务模板 | ✅（签名安装包/自动更新后续） |
| GPUI/NSH 桌面壳、原生移动端、E2EE、云端常驻 | ⏳ M2 |

已知限制：Router 模型 Eval 与线程直通已接入入站路径，策略失效重排仍为简化实现；启动恢复采用安全策略，只自动重派没有工具调用证据的任务，已有副作用的转 `Blocked` 等人工确认，且不恢复旧 Run 的模型上下文；
向量默认使用确定性离线 hash（非 e5/Qwen 语义权重），ANN/真实模型下载待接入；shell 在 Linux
使用 Landlock（文件系统 + ABI>=4 的 TCP 限制）、macOS 使用 Seatbelt，Windows 暂无可用的
OS 沙箱（明确报告 unsupported），域名级网络白名单不可表达；PTY 仅支持 Unix 一次性执行
（无交互 ConPTY）；桌面驾驶舱已由 GPUI/NSH 壳承载（Bot、收件箱、任务、审批、回执、记忆等），原生移动端在 M2；HTTP
私有地址防护只覆盖 IP 字面量与 localhost 名称；Named Tunnel 需要
预先配置 cloudflared 与域名，Quick Tunnel 仅演示；mock Provider 不调用真实模型。桌面
GPUI/NSH、原生移动端、E2EE 与云端常驻在 M2。安全与范围决策见 [`docs/adr/`](docs/adr/)。

---

## 当前状态

- 设计文档为 **v0.7**；仓库已落地 M1 本地主链路（Core、SQLite、工具、策略/审批、回执/撤销、记忆、注意力、Watchdog、Web 控制台、CLI、配对），运行方式见上文“本地运行”。
- M1 UI 先交付浏览器控制台（桌面/手机同一实现）；GPUI 桌面壳与 NSH 原生壳在 M2，复用同一 JSON-RPC 契约与设计令牌，详见 [ADR-0002](docs/adr/0002-web-console-first.md) 与 [UI 架构](docs/tech/UI-ARCHITECTURE.md)。
- 远程控制 M1 使用 **Cloudflare Tunnel**（Named 日常 / Quick 演示）+ TLS 1.3 + 配对令牌；局域网直连、自托管 Relay 与 E2EE 在 M2 提供；详见 [PRD 8.6](docs/product/PRD.md#86-cloudflare-tunnel-接入默认远程传输)。
- M1 移动端为**手机浏览器 Web**（与 ZCode 远程控制形态一致），不要求安装 App/PWA；推送、语音、生物识别在 M2。
- 本版新增行动回执与撤销、注意力收件箱，并把项目空间、监控中心、接管共驾等纳入 P1；判断依据见 [PRD 15.4](docs/product/PRD.md#154-产品增强决策记录)。
- 模型 Provider 层已实现 OpenAI Chat、Anthropic Messages 与 Mock 适配器（OpenCode Go / DeepSeek / OpenAI / Anthropic 预设）；Gemini native 与 OpenAI Responses 在 M2 补齐，详见[模型 Provider 规划](docs/product/MODEL-PROVIDERS.md) 与 [ADR-0003](docs/adr/0003-model-gateway-mvp.md)。
- DeepSeek 官方原型 `dsh-superagent-prototype` 为研究代码（MIT，非生产可用），本项目借鉴其领域模型与调度思想，不复用其 TypeScript 实现。
- GPUI Kit `0.12.x`、NSH `0.7.x` 均为 Apache-2.0，仍在快速演进，需锁定版本并做升级评估。

## 许可

本仓库代码默认采用 [MIT License](LICENSE)；文档版权归作者所有，引用请注明出处。
