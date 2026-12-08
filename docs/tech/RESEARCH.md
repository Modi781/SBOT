# SBOT 调研报告

| 项目 | 内容 |
|---|---|
| 版本 | v0.5 |
| 日期 | 2026-12-02 |
| 范围 | DeepSeek Super-agent 架构、官方原型、ZCode 远程控制、GPUI Kit / NSH 技术栈、竞品格局 |
| 关联 | [PRD](../product/PRD.md) · [技术架构](ARCHITECTURE.md) · [UI 架构](UI-ARCHITECTURE.md) · [路线图](../plan/ROADMAP.md) |

---

## 1. 调研目的与方法

### 1.1 目的

1. 理解 DeepSeek 提出的 Super-agent 架构思想与可落地边界。
2. 验证 **GPUI Kit + NSH + Rust Agent Core** 技术路线的可行性。
3. 拆解 ZCode 远程控制的形态、能力与安全模型，明确 SBOT 的差异化。
4. 形成产品定位、MVP 范围与风险判断。

### 1.2 方法

- 原文：通过浏览器访问知乎专栏（直接 HTTP 抓取被反爬拦截），提取全文。
- 原型：GitHub API + 仓库文档（README、`docs/001-domain.md`、`docs/007-architecture.md`）。
- 技术栈：GitHub 仓库、README、crates.io / GitHub API 元数据、官方文档站。
- 竞品：官方文档、公开资料与搜索。
- 访问日期：2026-12-02。

### 1.3 限制

- 知乎文章是**架构思路探讨**，不是 DeepSeek Harness 产品文档；部分设计是未来方向。
- 官方原型明确为**研究代码**，与内部版本和文章描述不完全一致，不可直接用于生产。
- GPUI Kit / NSH 仍在快速迭代，版本能力以调研时点为准，落地前需重新验证。
- 竞品信息来自公开资料，未做深度逆向或付费体验。

---

## 2. DeepSeek Super-agent 架构解读

**原文**：《Super-agent 设计探索：迈向更自主的 Agent 系统》，DeepSeek 机构号，编辑于 2026-11-01。  
**作者**：Yujia Qiao（实现与写作），DeepSeek Harness 团队审阅。

### 2.1 问题定义

现有 Agent 以单一 Session 为基本单位，导致：

- 多任务时用户需手动切换并记忆上下文；一个人通常只能同时跟进 **3–5 个活跃 Session**。
- 单会话同步阻塞，长任务期间无法响应新输入。
- 本地设备离线即停止；无法跨设备。
- 被动响应，缺少环境驱动的主动性。
- 简单扩展（CLI、MCP、连接器）无法解决会话绑定、上下文混乱、离线停止。

### 2.2 四个基础特征

| 特征 | 含义 |
|---|---|
| **连续** | 用户可在 IM、GitHub 评论等熟悉界面连续交互，感觉只有一个 Agent |
| **高效** | 响应迅速；并行、高质量完成多个复杂任务；无需等上一个任务结束 |
| **主动** | 持续观察环境事件，主动推进值得处理的事项；不需要时保持安静 |
| **持久** | 始终在线，接入真实工作环境，异常时自动恢复 |

### 2.3 五个模块

#### （1）双层架构

- **Router 层**：常驻全局路由，承接人类交互、跨任务协调、全局记忆；不直接执行具体任务，甚至可以不配 Bash；常用轻量模型。
- **Worker 层**：上下文隔离，挂载完整工具，独立完成单一任务；配置最强模型；不直接与人类交互，向 Router 汇报。
- 权衡：单 Session 连续但吞吐低；每事件新 Session 吞吐高但上下文割裂。双层拆分"全局连续性"与"高并发执行"。
- Router 的批处理：上一轮推理期间积压的 Trigger 合并到下一轮，长输入短输出；积压越多，单位决策分摊推理时间越低（有上下文上限）。
- 扩展：Router 可多层过滤或水平分片；Worker 内部可再建 Subagent/Agent Team，对上层透明。

#### （2）事件驱动

- **Trigger**：群聊消息、邮件、日程、代码评审、CI 等半结构化环境事件。
- **两级过滤**：
  - 程序层（Fast Path）：来源、群组、白名单等确定性规则，零模型成本。
  - 语义层（Slow Path）：LLM 根据策略与上下文判断是否行动。
- **订阅与直通**：
  - 同一 PR/IM 话题/邮件串构成 **Thread**。
  - 初始事件经 Router 创建 Worker，Worker 订阅 Thread。
  - 后续事件由程序直通订阅的 Worker（Fast Path）；未订阅事件仍由 Router 判断（Slow Path）。
  - 多对多订阅；同一 Thread 的事件直通所有订阅者，便于自行发现冲突。
- **上下文组织：Inline & Spill**
  - Inline：近期高概率信息直接内联，减少工具往返。
  - Spill：超预算/低频内容留在窗口外，只保留引用/摘要，按需读取。
  - 从最少信息开始，利用局部性逐步内联；超上限截断并保留续读入口。
- **链式召回（Chain of Recall）**：为 Trigger、Thread、Worker Session 等赋予 ID，注入时内联关联 ID，形成引用图，模型可逐跳召回。
- **投机执行**：在结果是否被采用不确定时，后台提前尝试；有价值交付，无价值丢弃。

#### （3）面向人的交互

- **全双工**：把耗时工具改为异步 `start()` / `stop()`；`start()` 立即返回 Started，后台完成后作为新事件投递；前台对话不被阻塞。
- **多信道**：
  - IM：低打扰、轻量沟通；只在需要决策/验收时通知；单次回复 ≤ 100 词。
  - GitHub/邮件/文档：结构化、高信息密度异步交付。

#### （4）计算、状态与环境的分离

- **计算与状态分离**：Agent Loop 无状态，放云端弹性容器；Session 等状态存数据库；水平扩展、重启、替换。
- **计算与执行环境分离**：真实环境含未提交修改、私有凭据、内网服务、特定硬件，难以复制上云；让 Agent Loop 在云端，执行环境留在原地，端侧只部署**无状态轻量 daemon**，执行命令并返回结果。
- 支持 **BYOM**（Bring Your Own Machine）；与 Anthropic "脑手分离"一致，但场景是用户日常机器而非托管沙箱。

#### （5）Watchdog

- 主系统之外的独立 Control Loop；定时消息驱动。
- 不仅监控进程存活，还由模型判断 Worker 是否有实质进展、是否偏离目标。
- 可处理接口报错、状态恢复失败；可在线修正提示词/触发规则。
- Watchdog 本身也是具备完整工具能力的 Agent Session，可用自然语言询问故障。

### 2.4 实验结果

**消融实验**（约 300 条消息，20 条工作请求，5 次运行，1/4 时间缩放）：

| 方案 | 任务完成 p50 | p95 | 备注 |
|---|---|---|---|
| Super-agent | 12.4 min | 15.7 min | 最优 |
| 去掉直通 | 基本一致 | 基本一致 | Router 决策 +30%，读缓存 token 2323 万 → 3177 万（+37%） |
| 单 Session + Subagent（中性提示） | — | 29.5 min | 5 次均未调用 Subagent |
| 单 Session + Subagent（优先委派） | — | 较长 | 4/5 委派，仍有长尾 |

**Router 批处理**（Trigger 到达 1 → 40 条/分钟）：

| 指标 | 低负载 | 高负载 |
|---|---|---|
| 平均 batch | 1.0 | 2.8 |
| 单次请求耗时 | 2.5s | 3.9s |
| 单决定分摊推理 | 6.4s | 1.6s |

结论：单 Router 在团队规模下够用；直通主要节省 Router token 与推理，不显著提升完成时间；批处理提升有效吞吐。

### 2.5 开放问题

1. 双层架构扩展：Router 何时分片、Worker 间何时直接通信、系统与模型 Co-design。
2. 脱离 Session 后的人机协作：任务呈现、项目管理、中途干预与接管。
3. 上下文边界与 A2A：组织内多实例的隔离与跨边界协作。
4. 安全与隐私：云端 Agent Loop 接入不可信事件 + 端侧凭据/私有代码，需防入侵、提示词注入、凭据泄露。

### 2.6 对 SBOT 的启示

| 启示 | SBOT 决策 |
|---|---|
| 双层架构解决多任务与连续性 | 编排器 + 隔离执行器；用户只见任务 |
| 事件驱动实现主动 | 统一 Trigger；程序快筛 + 语义评估 |
| 直通节省 Router 成本 | Thread 订阅；Worker 直收后续事件 |
| 上下文是稀缺资源 | Inline & Spill + 链式召回 + 预算 |
| 异步工具消除阻塞 | `start/stop` + 事件回投 |
| 存算/环境分离实现持久 | 无头 Core + 本地 `sbotd` + 云端状态 |
| Watchdog 保障长期运行 | 独立守护会话 + 任务进展判断 |
| 安全是规模化的前提 | 来源标签、策略、审批、凭据代理、E2EE |

---

## 3. 官方原型分析：dsh-superagent-prototype

**仓库**：`deepseek-ai/dsh-superagent-prototype`（MIT，约 2.5 万 stars，访问于 2026-12-02）。  
**定位**：面向单个 GitHub 仓库的主动式 Coding Agent，打包为 DeepSeek Harness Bundle；监听 GitHub，可选飞书；有人请求工作时创建 Work Item，在独立 Agent Session/目录中执行，并回到原会话回复（如 PR）；Web 面板展示需要人处理的事项。  
**声明**：研究原型，非官方产品；与内部版本/文章不完全一致；部分设计未实现。

### 3.1 领域模型

| 概念 | 定义 | 关键规则 |
|---|---|---|
| **Source** | 事件流；一种可复用实现 + 一个配置实例 | 保存读取位点；定义事件；丢弃自身消息与范围外事件；映射 Thread 与 Channel |
| **Trigger** | 一条不可变事件 | 属于一个或多个 Thread；重复接受只创建一个 Ticket；审计与幂等单位 |
| **Thread** | 按时间排序的 Trigger；Source 定义归属 | 同时最多一个 Eval；可有多个 Ticket；保存订阅与决策历史 |
| **Correlation** | 一个 Trigger 所属 Thread 之间的关系 | 补充上下文，不做路由 |
| **Channel** | Thread 的写侧；Source 定义地址 | 一个 Thread 可有多个 Channel；Ticket 持有一组 |
| **Policy** | 版本化的评估规则与各 Source 配置 | 谁可发起工作、允许哪些 bot、如何同步；变更影响进行中的 Eval |
| **Eval** | 对一批 Trigger 的两层判断（gate + assessment） | 无状态；输入 Trigger 批次、Thread 快照、Ticket、Policy；输出 Decision |
| **Mandate** | Accept 授予的内容：策略版本、范围、强度、匹配规则、发送者身份 | 不可变；更宽范围需新 Ticket；只有人可 stop；策略不再持有则撤销 |
| **Ticket** | 授权的工作单元 | 只能由 Eval 创建；open ↔ ended；人消息可恢复；定义自身状态 |
| **Assignment** | Ticket 与一个 Executor 实例的绑定 | 一个 Ticket 可有多次；独立状态；最终报告才能结束 Ticket |
| **Subscription** | Ticket 与 Thread 的多对多关系 | 匹配 Trigger 扇出给所有订阅者；上下文订阅不授予权限 |

### 3.2 引擎结构

- `Runtime`：组合根；锁目录、开 Store、构建组件、启动/关闭。
- `Engine`：Trigger/Thread/Decision/Ticket/Assignment 的唯一写者；所有方法同步；每个命令一个事务。
- 五个内部部件：
  - `Intake`：存储 Trigger、记录 Thread、扇出订阅、排队 Eval。
  - `Evals`：批处理、gate 强度、候选、重放、交接、Decision。
  - `Tickets`：生命周期、Mandate、订阅、Assignment、Inputs、恢复/停止。
  - `Assignments`：Executor 报告、输入送达、重启、问题。
  - `Replies`：通过 Outbox 写 Channel，按规则允许确认/回答/结果/关注消息。
- `Outbox`：Engine 的端口与唯一回执写者；事务内排队，提交后由适配器发送。
- `Passes`：每 2 秒一次，处理到期 effects 与 `evaluateDue`。
- `Notices`：把领域事件与 Worker 活动转成主会话消息；Relay 在下一轮统一下发。

### 3.3 可借鉴与不可直接复用

**可借鉴**

- 领域概念的精简与边界（Source/Trigger/Thread/Eval/Mandate/Ticket/Assignment/Subscription）。
- 单写 Engine + 事务 + Outbox + Effects 的一致性模型。
- Eval 批处理、线程串行、订阅扇出、策略版本化。
- "人不是领域概念"：人是 Trigger 元数据；跨 Source 身份映射是提示词文本。
- 极简哲学：尽可能少占用人的注意力，只在该行动时说话。

**不可直接复用**

- TypeScript/DSH Bundle 实现与运行时；SBOT 用 Rust 重写。
- 单仓库、GitHub/飞书限定；SBOT 面向通用信道与任务。
- 研究级代码质量与测试覆盖；需生产加固。
- 部分文章设计（如完整存算分离、全双工默认开启）原型未实现。

---

## 4. ZCode 远程控制分析

### 4.1 形态

ZCode 是智谱推出的桌面 Agent 开发环境（ADE），支持 Goal 长程任务、多 Agent 协作、SSH/WSL/Docker 远程开发。其 **Remote Control** 允许手机浏览器查看并操作电脑上的 ZCode：

- 选择在线电脑、查看任务、继续对话、创建项目/任务、使用文件/终端/Diff 面板。
- 执行仍发生在所选电脑或其 SSH/WSL/Docker 环境。
- 桌面必须运行并开启远程控制；手机无需安装 App。

### 4.2 配对与安全

- 两端登录同一 ZCode 账号、同一区域。
- 扫描桌面二维码或打开链接；必要时在浏览器授权。
- **二维码/链接只标识电脑，不是免登录凭证**；仍需账号认证。
- 每个连接只保留一个手机控制端。
- 停止远程控制即结束访问并清除自动恢复意图。
- 文档未说明加密、链接过期、临时访问时长。

### 4.3 限制

- 手机不能新增 SSH/WSL/Docker 连接，只能重连已有远程项目。
- 不能访问未通过桌面连接的环境。
- 桌面离线时，远程任务可能继续，但手机不能绕过桌面访问远程服务。
- 本质是"桌面窗口的临时远程开放"，不是独立常驻服务。

### 4.4 对 SBOT 的启示

| 观察 | SBOT 设计 |
|---|---|
| 账号 + 二维码配对体验成熟 | 复用二维码 + 确认码；账号可选（本地模式） |
| 单控制端避免混乱 | 默认单控制端；可选只读观察者 |
| 执行留在原环境 | `sbotd` 无状态执行代理；多设备 |
| 依赖桌面在线 | Core 无头常驻；桌面可关闭；云端模式设备可离线 |
| 安全细节不足 | 默认 E2EE、能力令牌、短 TTL、设备吊销、审计 |
| 以窗口为中心 | 以任务收件箱为中心；审批/追问/停止优先 |

---

## 5. 技术栈调研

### 5.1 Rust

- 单二进制、跨平台、低内存、快启动；Tokio 异步与取消模型成熟。
- 适合常驻守护进程、协议边界、不可信输入处理。
- 生态：SQLx、Serde、Reqwest、Tracing、Keyring、Portable PTY、rustls。
- 代价：编译时间、人才门槛；通过 workspace 拆分、缓存、强类型领域层缓解。

### 5.2 GPUI Kit

| 项 | 调研结果 |
|---|---|
| 仓库 | `longbridge/gpui-kit`，约 21.8k stars |
| 版本 | `0.12.0`（2026-11-30 更新），crates.io 64 万+ 下载 |
| 许可 | Apache-2.0 |
| 能力 | 75+ 组件、Dock、虚拟列表、数据表、代码编辑器、Markdown、图表、AccessKit、UI 集成测试、WASM、JS 扩展（`gpui-shell`） |
| 平台 | macOS / Windows / Linux |
| 验证 | Longbridge Pro 商用桌面应用 |
| 结构 | `gpui-kit` 单依赖，重导出 `gpui-base` + `gpui-component` + GPUI |
| 风险 | API 演进快；仅桌面；GPUI 上游变动 |

**适配建议**

- 锁定 `0.12.x`；桌面端集中依赖，不扩散到 Core。
- 桌面只做壳（窗口/Dock/托盘/快捷键）与经基准批准的原生例外；跨端屏幕通过 `nsh-platform-gpui` 复用 `ui-kit`，避免桌面重写。
- 用 M0 原型验证时间线、审批、Diff、图表性能。
- 抽象 `UiTheme` 与少量适配层，降低升级成本。

### 5.3 NSH（Native Shell）

| 项 | 调研结果 |
|---|---|
| 仓库 | `longbridge/nsh`，约 3.8k stars |
| 版本 | `0.7.2`（文档站），Apache-2.0 |
| 定位 | 一套 TSX/Rust 代码，原生渲染到 iOS/Android/macOS/Windows/Linux/Web/TUI/GPUI |
| 平台要求 | iOS 15+、Android 8+、macOS 14+、Windows 10 1809+、Linux GTK 4.14+ |
| 能力 | 原生控件、Flexbox/Grid、响应式、Tailwind、主题、无障碍、热更新、签名包、沙箱能力、OTA |
| Rust 扩展 | `nshm` crate；TSX 通过生成类型调用 |
| GPUI 集成 | `nsh-platform-gpui` 的 `AppView` 可嵌入 GPUI/GPUI Kit 应用 |
| 生态 | 组件库、OAuth、系统控件、示例、AI Skills |
| 风险 | 相对年轻；移动端复杂交互需实测；API 演进 |

**适配建议**

- 首发手机浏览器 Web（不要求安装 PWA）；TUI 复用同一协议与同一套 TSX 屏幕作为可选补充；iOS/Android 原生壳 M2 跟进。
- 跨端界面统一在 `packages/ui-kit` 实现一次；`apps/mobile` 只保留路由与平台能力，桌面通过 `nsh-platform-gpui` 复用。
- 网络/加密/存储放 Rust `sbot-client`（经 `nshm` 暴露）；TSX 只做 UI。
- 锁定版本；关键页面真机性能测试；准备原生降级方案。

### 5.4 版本兼容矩阵

| 组件 | 调研版本 | 许可 | 备注 |
|---|---|---|---|
| GPUI Kit | 0.12.0 | Apache-2.0 | 依赖 GPUI 固定版本 |
| NSH | 0.7.2 | Apache-2.0 | 支持 GPUI 后端 |
| Rust | stable（2024 edition） | MIT/Apache-2.0 | 锁定 toolchain |
| Tokio | 1.x | MIT | 异步运行时 |
| SQLx | 0.8.x | MIT/Apache-2.0 | SQLite/Postgres |

---

### 5.5 模型 Provider 调研（OpenCode Go / DeepSeek）

| 项 | OpenCode Go | DeepSeek 官方 |
|---|---|---|
| OpenAI Chat | `https://opencode.ai/inference/go/openai/v1/chat/completions` | `https://api.deepseek.com/chat/completions` |
| OpenAI Responses | `https://opencode.ai/inference/go/openai/v1/responses` | 文档未表明支持 |
| Anthropic Messages | `https://opencode.ai/inference/go/anthropic/v1/messages` | `https://api.deepseek.com/anthropic` + `/v1/messages` |
| Gemini 原生 | `https://opencode.ai/inference/go/google/v1beta/models/{model}` | — |
| Embeddings | `https://opencode.ai/inference/go/openai/v1/embeddings` | — |
| 鉴权 | `Authorization: Bearer $OPENCODE_API_KEY`；文本请求还需 `x-opencode-session` 与自定义 User-Agent | `Authorization: Bearer $DEEPSEEK_API_KEY` |
| 模型示例 | `deepseek-v4.1-flash`、`kimi-k3`、`glm-5.3`、`minimax-m3.1-flash`、`gpt-5.6-luna` | `deepseek-flash`、`deepseek-v4-pro`（旧别名路由到 Flash） |

**结论**

- OpenCode Go 是“一个 Key、多种协议”的聚合入口，适合作为首批默认 Provider；Chat 兼容性最好，Responses/Anthropic/Gemini 作为可选路径。
- DeepSeek 官方同时提供 OpenAI Chat 与 Anthropic 兼容端点，但未见 Responses；首批以 Chat 为主。
- 其余常见厂商（OpenRouter、Ollama、通义、Kimi、GLM、SiliconFlow、火山方舟）大多提供 OpenAI 兼容端点，可用同一适配器 + 配置覆盖。
- 因此模型层应采用**协议适配器 + 厂商预设**结构，并以模型能力目录在请求前校验工具/视觉/推理等能力。
- 完整目标、端点表、配置与验收见[模型 Provider 规划](../product/MODEL-PROVIDERS.md)。

### 5.6 Cloudflare Tunnel 调研

| 项 | 发现 |
|---|---|
| 连接方式 | `cloudflared` 从本地主动出站连接 Cloudflare 边缘，无需公网 IP 或入站端口 |
| 免费能力 | Cloudflare Tunnel 本身免费；Named Tunnel 需要 Cloudflare 账号 + 已接入 Cloudflare 的域名 |
| Quick Tunnel | 无需账号/域名；随机 `trycloudflare.com` URL；进程停止即失效；无 SLA；最多 200 个在途请求；**不支持 SSE**；WebSocket 未单列限制，需实测 |
| Named Tunnel | 稳定主机名；可路由 `sbot.<domain>`；可作为系统服务开机自启；可选 Cloudflare Access |
| WebSocket | Cloudflare 代理支持 WebSocket（所有计划）；空闲连接会超时，网络发布可能断开，需要心跳/重连 |
| Access | 可选外层身份网关；免费额度/席位以当期套餐为准（文档列出免费计划每账户 50 个自定义应用） |
| 安全边界 | Cloudflare 终止边缘 TLS，可见 IP/时序/流量大小与内容（M1）；E2EE 在 M2 提供 |
| 区域风险 | 中国大陆网络质量与可用性需实测；不作为唯一远程通道 |

**产品结论**

- M1：远程用 **Named Tunnel**，**Quick Tunnel 仅演示/M0**；局域网直连与 E2EE 在 M2 提供。
- 控制面/信令只使用 **WebSocket + JSON-RPC**，附件走独立 HTTPS，不依赖 SSE；心跳 20–30s、断线重连、`sync.since`、幂等命令。
- 保留 **自托管 Relay** 作为企业/Cloudflare 不可用的回退；不把 Cloudflare 作为唯一通道。
- 无域名用户：M1 使用 Quick Tunnel 演示；局域网直连在 M2 提供；稳定远程需绑定域名，或后续提供托管子域（付费）。
- Web 客户端经 Cloudflare 提供时需签名/固定资源；原生 App 优先，降低边缘篡改风险。

## 6. 竞品格局

| 产品 | 形态 | 执行位置 | 主动性 | 多任务 | 远程控制 | 通用性 | 开放生态 |
|---|---|---|---|---|---|---|---|
| **SBOT（目标）** | 桌面 + 手机 + 云 | 本地设备 / 云沙箱 | 强 | 强 | 强（E2EE、任务级） | 强 | 强（BYOK/MCP/技能） |
| ZCode | 桌面 ADE | 本地 / SSH / WSL / Docker | 中 | 中 | 强（窗口级） | 弱（编码） | 中 |
| Claude Code | CLI / 桌面 | 本地 / 云 | 中 | 中 | 中 | 弱（编码） | 中 |
| Codex | CLI / 云 | 本地 / 云沙箱 | 中 | 中 | 中 | 弱（编码） | 中 |
| Cursor | IDE | 本地 / 云 | 弱 | 弱 | 无 | 弱（编码） | 中 |
| Manus | Web | 云沙箱 | 中 | 中 | 中 | 强 | 弱 |
| Devin | Web | 云 | 中 | 中 | 弱 | 弱（编码） | 弱 |
| ChatGPT / Claude | Web/桌面/移动 | 云 | 中 | 弱 | 强（原生 App） | 强 | 中 |
| 飞书智能伙伴 | IM | 云 | 中 | 弱 | 强（IM） | 中 | 弱 |

### 6.1 差异化机会

1. **通用 + 深执行**：既有 Manus 的通用性，又能接入本地真实环境与凭据。
2. **无头常驻 + 任务级远程**：不是窗口共享，关窗不停机；手机是任务收件箱。
3. **本地优先 + 云端可选**：隐私与真实环境兼得；BYOM。
4. **事件驱动 + 多信道**：从"问答"升级为"值守"。
5. **开放生态**：BYOK、MCP、技能、协议开源，避免模型厂商锁定。
6. **Rust 原生体验**：GPUI Kit 桌面性能 + NSH 多端一致。

### 6.2 竞争风险

- 模型厂商（DeepSeek、智谱、OpenAI、Anthropic）可能把类似能力内置到官方 Harness。
- 大厂拥有模型成本、分发与账号体系优势。
- 应对：聚焦"本地执行 + 多端控制 + 开放生态"的差异化；以个人与小团队为切口；快速建立技能/信道生态。

---

## 7. 结论与建议

### 7.1 架构结论

1. **采用双层架构**：面向人的主 Agent 只做交互与分派；执行器隔离并发。不要用单 Session + Subagent 提示词工程替代系统设计。
2. **事件驱动是主动性的基础**：统一 Trigger、两级过滤、Thread 订阅直通、批量 Eval。
3. **上下文按 Cache 管理**：Inline & Spill + 链式召回 + 预算；这是成本与质量的关键。
4. **异步工具是体验分水岭**：`start/stop` + 事件回投，消除长任务阻塞。
5. **存算/环境分离是持久在线的唯一现实路径**：云状态 + 本地无状态 daemon + BYOM。
6. **Watchdog 必须是外部回路**：进程监控 + 任务进展判断 + 自然语言运维。
7. **安全是规模化前提**：来源标签、策略、审批、凭据代理、E2EE、沙箱。

**SBOT 当前落地（v0.7）**

| 调研结论 | SBOT 实现 |
|---|---|
| 双层架构 | `Bot`（主 Agent，只规划/派工/汇总）+ `Task/Run`（Worker，完整工具）；Bot 不暴露执行工具 |
| Worker 向主 Agent 汇报 | `TaskStateChanged / TaskReported` → 幂等 `BotMessage(report)` → 触发汇总回合 |
| 全局记忆 | Bot 每轮注入 core 记忆；`memory.save` 将偏好/约束/决策写为 core，事实/摘要写为 semantic |
| 向人交互 | 桌面 Bot 驾驶舱：Bot 列表 + 会话 + Worker 任务栏；最新汇报固定可见 |
| 入站事件 | Router 保持轻量评估器，与 Bot 会话解耦，避免把信道噪声灌入主会话 |

### 7.2 技术路线结论

- **Rust Core** 适合作为无头常驻运行时；领域强类型 + 单写 Actor + 事件溯源。
- **GPUI Kit** 适合桌面驾驶舱；组件完整、性能好、商用验证；需锁定版本与适配层。
- **NSH** 适合手机/Web/TUI 一套代码多端；可嵌入 GPUI；年轻但方向匹配；首发手机浏览器 Web 降低风险。
- **组合可行**：Core 与桌面同语言共享协议；NSH 复用 Rust 扩展；设计令牌统一视觉。

### 7.3 产品结论

- 以**任务**而非 Session 为产品核心；默认安静、按风险打扰。
- 首发**本地模式**（降低信任与基础设施门槛），再演进到**云端常驻**。
- 远程控制以**任务收件箱 + 审批 + 设备切换**为核心，不做窗口镜像。
- 首发场景：信息减负、研究写作、研发值守；首发信道：CLI、飞书、邮件、GitHub（M2）。
- 开源核心 + 商业云，建立生态与信任。

### 7.4 产品增强取舍

| 类别 | 功能 | 判断 |
|---|---|---|
| 强契合 | 注意力收件箱、监控中心、项目空间 + 上下文包、人工接管与共驾 | 分别对应“注意力优先”、3.1/3.2 事件驱动、3.3 上下文与 8.2 开放问题 |
| 必要扩展 | 行动回执与撤销、任务预算/安全模式、健康中心 | 原文未展开，但自治与持久化的前提 |
| 应用场景 | 通信管家、研究/文档工作室、会议、CRM、数据分析 | 证明“通用”有用，不进入 Super-agent 核心叙事 |
| 暂不做 | 个人微信自动化、支付/转账、完整 IDE、早期技能市场、可穿戴/车载、自研模型训练、社交自动发帖 | 风险、定位或时机不合适 |

判断准绳：新增功能至少满足“减少注意力占用 / 增强跨信道连续 / 更主动但可控 / 持久与自愈”中的两项。

### 7.5 下一步

1. 评审本套文档，确认 D1–D10 待定决策。
2. 启动 M0：四周技术验证，按 [路线图](../plan/ROADMAP.md) 的 Demo 验收。
3. 验证 Cloudflare Quick/Named Tunnel + WebSocket + TLS/配对令牌 + 重连；E2EE 作为 M2 预研；实测中国大陆网络。
4. 锁定 GPUI Kit / NSH / Rust 版本，建立兼容性用例。
5. 完成威胁模型与 TLS/配对令牌评审；E2EE 作为 M2 预研。
6. 招募 10 名内测用户，验证场景与付费意愿。

---

## 8. 参考来源

| # | 来源 | 用途 | 访问日期 |
|---|---|---|---|
| 1 | [Super-agent 设计探索：迈向更自主的 Agent 系统](https://zhuanlan.zhihu.com/p/2099987320443237060) | 架构思想、实验、开放问题 | 2026-12-02 |
| 2 | [deepseek-ai/dsh-superagent-prototype](https://github.com/deepseek-ai/dsh-superagent-prototype) | 领域模型、引擎结构、原型边界 | 2026-12-02 |
| 3 | [ZCode Remote Control](https://zcode.z.ai/cn/docs/remote-control) | 远程控制形态、配对、限制 | 2026-12-02 |
| 4 | [longbridge/gpui-kit](https://github.com/longbridge/gpui-kit) · [gpui-kit.com](https://gpui-kit.com) | 桌面组件、版本、许可 | 2026-12-02 |
| 5 | [longbridge/nsh](https://github.com/longbridge/nsh) · [nsh.dev](https://nsh.dev) | 多端框架、平台、GPUI 集成 | 2026-12-02 |
| 6 | [GPUI](https://gpui.rs) | 底层 UI 框架 | 2026-12-02 |
| 7 | [OpenCode Console / Go](https://opencode.ai/docs/console/go) · [OpenCode 文档](https://opencode.ai/docs/zen) | 模型端点、协议、鉴权 | 2026-12-02 |
| 8 | [DeepSeek API 文档](https://api-docs.deepseek.com/) | Base URL、模型、鉴权、兼容端点 | 2026-12-02 |
| 9 | crates.io / GitHub API | 版本、下载量、许可元数据 | 2026-12-02 |
| 10 | [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/) · [TryCloudflare](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/trycloudflare/) | 出站隧道、Quick/Named、限制 | 2026-12-02 |
| 11 | [Cloudflare WebSocket](https://developers.cloudflare.com/network/websockets/) · [Zero Trust limits](https://developers.cloudflare.com/cloudflare-one/account-limits/) | WebSocket 支持、配额 | 2026-12-02 |

### 8.1 引用说明

- 文章中的实验数据、四个特征、五个模块、开放问题均来自来源 1。
- 领域概念与引擎结构来自来源 2 的 `docs/001-domain.md` 与 `docs/007-architecture.md`。
- ZCode 的配对与限制来自来源 3；SBOT 的差异化为本报告分析。
- GPUI Kit / NSH 的能力与版本来自来源 4、5 的 README 与元数据。
- 模型端点与鉴权来自来源 7、8；完整 Provider 规划见[模型 Provider 规划](../product/MODEL-PROVIDERS.md)。
- Cloudflare Tunnel 的 Quick/Named 差异、限制与 WebSocket 行为来自来源 10、11；中国大陆网络需实测。
- 竞品评级为基于公开资料的定性判断，非严格 benchmark。
