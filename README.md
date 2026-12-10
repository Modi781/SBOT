# SBOT

> 单用户、可公网远程访问的本地 Superagent。v1 只有两个入口：**Web 驾驶舱** 和 **CLI**。

SBOT 在你的电脑上常驻运行：你创建 Bot 并与它对话，Bot 把工作拆成任务交给隔离的 Worker，
Worker 调用文件、Shell、Git、HTTP、浏览器等工具执行，危险动作先进入审批，完成后给出回执。
桌面、手机浏览器和 CLI 共享同一个 Core；关掉窗口，daemon 仍在运行。

---

## v1 范围

### 保留

| 能力 | 说明 |
|---|---|
| Bot 主 Agent | 每个 Bot 拥有独立会话、Worker 池、记忆分区与模型配置；同一 Bot 跨重启保持连续 |
| 任务与 Worker | 创建/暂停/恢复/停止/重试、时间线、工具调用、并发隔离 |
| 审批与回执 | 风险分级、R0–R3、二次确认、可逆动作撤销、审计哈希链 |
| 收件箱 | 需要你决定/补充/异常的任务聚合，通知确认与稍后提醒 |
| 记忆 | 工作区/情节/语义记忆、关键词召回、候选审核、导入导出 |
| 模型网关 | OpenAI Chat、OpenAI Responses、Anthropic、Gemini、Mock；Provider 管理与角色模型 |
| 工具 | 文件、Shell、Git、HTTP、浏览器、上下文对象 |
| 远程访问 | Cloudflare Quick/Named Tunnel、配对二维码 + 6 位码、能力令牌、WebSocket 事件流 |
| 设备与执行器 | 设备注册、心跳、撤销、配额、远程执行器与 mTLS 证书 |
| 客户端 | `/m/` NSH Web（桌面宽屏与手机浏览器共用）、GPUI 桌面壳、CLI |

### v1 明确不做

- 外部信道：邮件（IMAP/SMTP）、飞书、通用 Webhook 都不进入首版。
- 多用户：成员、角色、审批委托。
- 项目、技能、Watches、Subscriptions、Feedback。
- 成本控制台、Onboarding、每日简报、语音助手。
- 旧版根路径 Web 控制台（`/`）；v1 只有 `/m/` 一份 Web UI。
- 云端常驻、E2EE、原生 iOS/Android App、Skill 市场。

> 已归档的产品/路线图文档只代表历史决策，不是 v1 承诺；以本 README 为准。

---

## 架构摘要

```mermaid
flowchart LR
  UI["Web 驾驶舱 / CLI"] -->|JSON-RPC + WebSocket| Core["sbotd"]
  Core --> Bot["Bot = 主 Agent"]
  Bot --> W1["Worker"]
  Bot --> W2["Worker"]
  W1 --> Tools["fs / shell / git / http / browser"]
  Core --> Store["SQLite + 事件日志"]
  Core --> Gateway["模型网关"]
  Core -. 可选 .-> Executor["远程执行器"]
  Remote["手机 / 远程浏览器"] -. Tunnel + 配对 .-> Core
```

- **Bot 就是主 Agent**：负责评估、规划、派工、跟踪和汇总，不直接挂执行工具。
- **Worker 隔离执行**：每个任务一个执行上下文，终态和待审批事项回流 Bot。
- **事件驱动**：任务、审批、工具调用和回执都写入事件日志，UI 通过 `sync.since` 增量刷新。
- **本地优先**：SQLite、工作区文件、模型 Key 都在本机；远程只是访问通道，不是第二套状态。

---

## 快速启动（开发）

`scripts/start.sh` 会编译 `sbotd`、构建 `/m/` 网页和桌面壳，然后启动 daemon 并打开桌面窗口。

```bash
./scripts/start.sh                 # 桌面窗口 + http://127.0.0.1:8787/m/
./scripts/start.sh --tunnel        # 额外开启 Cloudflare Quick Tunnel
./scripts/start.sh --release       # release 构建
```

- 运行状态隔离在 `.dev/`：`.dev/data`（SQLite、`local.token`、`sbotd.log`）与 `.dev/workspace`。
- 默认使用 `mock/echo` 离线 Provider；`--no-mock` 改用已配置的 Provider。
- 常用开关：`--no-build`、`--no-web`、`--no-desktop`、`--keep-daemon`、`--port <port>`。
- 依赖 `nsh` 与 Bash；Windows 使用 Git Bash。

## 本地运行

```bash
cargo build --release

# v1 只有 /m/ 一份 Web UI，需要先构建 NSH 应用；start.sh 会自动完成这一步。
(cd apps/mobile && npm ci)
./scripts/build-mobile-web.sh

./target/release/sbotd \
  --data-dir ~/.sbot \
  --workspace-root ~/sbot-workspace \
  --bind 127.0.0.1:8787 \
  --mobile-web-dir "$PWD/apps/mobile/dist" \
  --mock
```

- 首次启动生成 `sbot.db` 与权限 `0600` 的 `local.token`。
- 打开 <http://127.0.0.1:8787/m/>；本机浏览器通过 `/api/session` 取得本地令牌。
- 离线模式可演示任务创建、状态流转与 Web 事件流；它不会发起真实工具调用。

### 接入真实模型

```bash
export OPENAI_API_KEY=...          # 或 DEEPSEEK_API_KEY / ANTHROPIC_API_KEY / GEMINI_API_KEY / OPENCODE_API_KEY
./target/release/sbotd --workspace-root ~/sbot-workspace
```

- 指定模型：`--model provider/model`；该 Provider 没有 Key 时启动直接失败。
- 没有 Key 且 `mock_if_missing = true`（默认）时回退到 `mock/echo`。
- Provider 预设、协议差异与能力矩阵见 [MODEL-PROVIDERS.md](docs/product/MODEL-PROVIDERS.md)。
- 配置发现顺序：`$XDG_CONFIG_HOME/sbot/sbot.toml` → `~/.config/sbot/sbot.toml` →
  `~/.sbot/config.toml`。

## Web 与桌面

- **Web 驾驶舱**：`/m/`，宽度 ≥960pt 自动切换桌面三栏，窄屏使用手机标签页；桌面与手机共用一份代码。
- **桌面壳**：`apps/desktop` 通过 `nsh-platform-gpui` 嵌入同一份 bundle，只负责窗口、daemon 地址和本地令牌注入。
- 构建 Web：

```bash
(cd apps/mobile && npm ci)
./scripts/build-mobile-web.sh
./target/release/sbotd --workspace-root ~/sbot-workspace \
  --mobile-web-dir "$PWD/apps/mobile/dist"
```

- 未构建 `/m/` 时返回 503 并提示构建命令；`--mobile-web-dir` 也可用 `SBOT_MOBILE_WEB_DIR`。
- 构建桌面：`./scripts/build-desktop.sh`（Linux）；Windows 见 `apps/desktop/README.md`。

## 公网远程

```bash
# 先按上一节构建 /m/，再启动带隧道的 daemon
./target/release/sbotd --workspace-root ~/sbot-workspace \
  --mobile-web-dir "$PWD/apps/mobile/dist" --tunnel
```

- Quick Tunnel 会打印 `https://*.trycloudflare.com` 地址，仅用于演示；日常使用 Named Tunnel。
- 桌面「远程配对」生成二维码和 6 位码；手机打开 `/m/?sid=…` 并输入配对码，换取短期能力令牌。
- 配对令牌保存在内存中，daemon 重启后需要重新配对。
- 远程默认只能审阅与操作任务；策略、设置、设备、配对等管理动作仅限本机令牌。
- Named Tunnel 需要预装 `cloudflared` 和自有域名；TLS 1.3、E2EE 与推送不在 v1。

## CLI

```bash
sbot run "整理工作区并生成报告"
sbot bot list
sbot bot create --name "研究助理" --instructions "先确认目标再派工"
sbot task list
sbot task get <task_id>
sbot task stop <task_id>
sbot approve
sbot approve <approval_id> --approve
sbot inbox summary
sbot receipt get <task_id>
sbot receipt undo <task_id>
sbot memory list
sbot memory search "上次讨论的部署方案"
sbot memory episodes <task_id>
sbot device enroll-ticket --device-id <device_id>
sbot device executors
sbot audit list
sbot status
```

CLI 按 `--token` / `SBOT_TOKEN` → `$SBOT_DATA_DIR/local.token` → `~/.sbot/local.token` →
`$XDG_DATA_HOME/sbot/local.token` 取令牌；列表/详情命令支持 `--json`。

## 工程结构

| 目录 | 职责 |
|---|---|
| `crates/sbot-domain` | 领域类型、状态机、ID、事件信封 |
| `crates/sbot-store` | SQLite、迁移、投影、FTS/向量、审计链 |
| `crates/sbot-engine` | Bot/Worker 编排、入站评估、上下文预算、记忆抽取 |
| `crates/sbot-model` | Provider 适配、流式、工具调用、能力校验 |
| `crates/sbot-tools` | 工具运行时、沙箱、MCP 客户端 |
| `crates/sbot-channels` | 出站适配器（v1 仅 CLI；邮件/飞书适配器已删除） |
| `crates/sbot-policy` | 风险分级、审批策略、凭据代理 |
| `crates/sbot-memory` | 召回、向量、情节链 |
| `crates/sbot-server` | JSON-RPC、WebSocket、静态资源、配对、隧道 |
| `crates/sbot-daemon` | `sbotd` 启动、调度、outbox、维护 |
| `crates/sbot-watchdog` | 进程内无进展/循环检测与告警 |
| `crates/sbot-executor` | 远程执行器与设备证书 |
| `apps/cli` | `sbot` 命令行 |
| `apps/mobile` | NSH Web/桌面共用驾驶舱 |
| `apps/desktop` | GPUI 桌面壳 |

## 测试与质量门禁

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
(cd apps/mobile && npm ci && nsh test)
node scripts/gen-nsh-theme.mjs --check
```

## 已知限制

- v1 没有外部信道；所有任务由 Web 或 CLI 主动发起。
- 向量默认使用确定性离线 hash，不是真实语义嵌入；ANN 与模型下载未接入。
- Windows 暂无 OS 级 Shell 沙箱（明确报告 unsupported）；Linux 使用 Landlock，macOS 使用 Seatbelt。
- 成本预算目前只记录，不作为控制面强制拦截；单任务仍受时间/Token/工具调用上限约束。
- 配对令牌与隧道状态不持久化；重启后需要重新配对/重连。
- 旧版根路径控制台已移除，`/` 仅做 `/m/` 跳转。

## 文档

| 文档 | 内容 |
|---|---|
| [技术架构](docs/tech/ARCHITECTURE.md) | Core、数据模型、协议、部署与安全 |
| [记忆子系统](docs/tech/MEMORY.md) | 记忆模型、写入/召回、治理与导入导出 |
| [模型 Provider](docs/product/MODEL-PROVIDERS.md) | Provider 预设、协议与配置 |
| [UI 说明](docs/adr/0066-nsh-mobile-gpui-desktop.md) | NSH Web 与 GPUI 桌面壳 |
| [安全](docs/security/README.md) · [威胁模型](docs/security/THREAT-MODEL.md) · [隐私](docs/security/PRIVACY.md) | 安全基线、授权矩阵、数据生命周期 |
| [测试](docs/tech/TESTING.md) · [性能](docs/tech/PERFORMANCE.md) · [混沌](docs/tech/CHAOS.md) | 质量门禁与故障注入 |
| [ADR](docs/adr/) | 架构决策记录 |
| [归档](docs/archive/) | 历史产品/路线图文档，仅作参考 |

## 许可

代码采用 [MIT License](LICENSE)；文档版权归作者所有，引用请注明出处。
