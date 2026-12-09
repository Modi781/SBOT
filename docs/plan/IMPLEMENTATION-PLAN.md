# SBOT 实施计划（Todo List）

| 项目 | 内容 |
|---|---|
| 版本 | v0.58 |
| 日期 | 2026-12-04 |
| 状态 | 实施中（本轮新增 78+ 原子提交：投递/恢复/审计/模型韧性/信道/控制器/指标/追踪/策略/打包/UI/设备/Unix Socket/邮件审批/情节记忆/记忆模式/上下文预算/能力令牌约束/多跳链式召回/不可逆动作治理/记忆验收/模型化抽取/补偿器幂等/注意力验收/结构化日志/OTel 与直方图/Watchdog 诊断与 UI/清理与资源门禁/首次配置/Quick Tunnel 护栏/Named Tunnel 监督器与令牌生命周期/安全评审/隐私基线/传输安全验收/离线命令队列/性能门禁/混沌门禁/属性与覆盖率门禁/M2 健康中心/成本控制台/工作区导出与清除/运维控制台/反馈入口/上下文图谱/订阅管理/Watch 规则与监控台/项目聚合/项目记忆与归属/项目驾驶舱/项目验收/反馈候选/线程中心/设备迁移/设备配额/技能草案与版本/技能控制台/技能复用/Watch 误报抑制/Doctor 自愈诊断/核心可用版真实模型与配置发现/NSH 0.8 移动网页端/GPUI 桌面端共享同一 NSH app/跨平台 CI 修复与安全依赖升级/按 design/index.html（OpenDesign 板）重构 NSH 桌面与手机 UI/扫码配对/Windows GPUI 构建；剩余见快照） |
| 基线 | [PRD v0.7](../product/PRD.md) · [技术架构 v0.6](../tech/ARCHITECTURE.md) · [记忆 v0.7](../tech/MEMORY.md) · [UI 架构 v0.2](../tech/UI-ARCHITECTURE.md) · [路线图 v0.6](ROADMAP.md) · [模型 Provider 规划 v0.1](../product/MODEL-PROVIDERS.md) · `design/index.html`（OpenDesign 板，24 屏） |
| 用法 | 按依赖顺序推进；`[ ]` 即工作项，完成后勾选；不含时间估算，以验收门槛而非日期驱动 |

> **范围基线**：MVP 严格对齐 [PRD 12.1](../product/PRD.md#121-mvp-范围m1)，只做本地模式（Core + Desktop + `sbotd` 同机）+ 手机浏览器 Web 远程控制（不装 App/PWA）；远程为 TLS 1.3 + 配对令牌，E2EE 在 M2。项目空间、监控中心、接管共驾完整版、投机执行、技能市场、团队与云端常驻全部后移，避免范围膨胀。
>
> **完成定义（每项通用）**：代码 + 单元/集成测试 + 错误/空/加载/离线状态 + 必要注释与文档 + 可观测字段 + 权限与审批路径 + 性能预算检查。没有测试与验收证据的工作项不勾选。

---

## 实施状态快照（2026-12-04）

> 本轮按“实现一个功能 → 测试/静态检查 → 原子提交 → push”推进；勾选项均可由仓库代码与测试复核。
> 未勾选项不代表完全没有代码，而是尚未满足该项的完整验收描述，详见下方保留的 `[ ]`。

**设计稿 UI 重构（2026-12-04，`main`）**

- `f64e4ef` 设计令牌对齐 `.pen`（surface-3/text/green/blue-soft 等）、Lucide 图标 SVG 资源、共享原语（T/Mono、按钮、Chip、Card、进度、开关）；`e31e392` daemon `GET /api/pairing/{sid}/qr.svg` 与未领取/过期语义、Rust 测试。
- `023228f` 手机端按 05/06/07/16–21/32 重建：五标签（收件箱/项目/任务/设备/我）、审批详情、任务接管、项目、任务、设备、我、每日简报、回执撤销、语音、扫码配对；`nsh test` 7 passed。
- `0bf70b3` 桌面驾驶舱 01–04/09–15/26–31/36–43：收件箱上下文检查器、任务时间线、项目空间、监控/线程/记忆/信道/设备、回执审计、设置七页、Provider/策略/向量设置，以及设置内的编排器/Watchdog、技能/MCP、团队、运维页；同一 NSH app 在 ≥960pt 切桌面壳。
- `1043d79` Windows GPUI：`build.rs` cfg 门禁、Windows 依赖、窗口按显示可用区自适应、`asset:/` 图标解析；实测 Windows GPUI 窗口加载 1280×780 布局、图标与实时数据。
- 端到端实测：`sbotd --tunnel` 的 Quick Tunnel 打开 `/m/?sid=…` → 手机页输入桌面 6 位码 → `pairing.claim` 换取能力令牌 → 远程 `task.list` 成功、`settings.update` 返回 local_only；二维码端点返回 `image/svg+xml`。
- CI 全绿：UI #5（`nsh test` 7 + web dist 工件）、CI #191（三平台 fmt/clippy/test）、Security #90（audit/deny）、Desktop #4（Linux + Windows，Windows 工件 `sbot-desktop-windows-x86_64`）。
- `scripts/start.sh` 一键启动（2026-12-04）：构建 `sbotd`、`/m/` 与 GPUI 桌面壳后启动；`.dev/` 隔离数据与日志，`--tunnel` 打印手机远程地址；实测本地 `/health`、`/m/` 200，桌面用 data-dir 令牌加载 bundle，Quick Tunnel 远程 `/m/` 200，退出时 daemon 与 `cloudflared` 一并清理。
- Windows 隧道修复（2026-12-04）：`cloudflared` 探测同时尝试 `cloudflared.exe`（此前只拼无后缀名，Windows 误报 not installed），新增平台名单元测试；`cargo test -p sbot-server --lib` 78 passed，`cargo fmt --check` 通过。

**上一轮新增提交（2026-12-03，均已推送到 `main`）**

- 桌面/移动（2026-12-04）：`54bb016` NSH 0.8 移动 web app（7 屏 + `/m/` 服务 + 测试）、`5e0c8ae` 移动文档/CI、`0531251` GPUI 桌面壳嵌入同一 bundle、`38ad009` 桌面 CI；`71f72d6` zip 9/rusqlite 0.41 安全升级与 Windows/macOS cfg、`899e698` cargo-deny 私包策略、`b05c1fb`/`052ddab` 跨平台测试/doctor 修复。
- 核心可用版（2026-12-04）：`f1e3c32` CLI 自动发现安装器 `~/.local/share/sbot/local.token`；`76bbacd` 真实模型 key-aware 选择（只从有 Key 的 Provider 选 default 与四角色）、`~/.config/sbot/sbot.toml`/`providers.toml` 自动发现、移除 `SBOT_CONFIG` 误解析、启动日志 `model/source`、README/示例配置同步。
- 投递/恢复/审计：`318af69` Outbox worker、`65dd9f4` 崩溃恢复/完整性/备份、`e31a4f9` 审计导出/保留锚点。
- 模型：`927821f` P1 预设、`39f74e9` 单任务模型覆盖、`c9f54e9` 重试/降级/熔断。
- 信道：`ede6c51`/`bb874d9` 飞书线程回复/卡片审批/Outbox 回复、`fab1253` 邮件规则/回复头/草稿。
- 控制面：`39cf609` 一键停止、`23727d2` 单控制端角色、`22ff17d` 策略命中/模拟。
- 记忆/可观测/UI：`048657c` 记忆冲突与 supersede、`d7455a5` 引擎指标、`3592ea3` `task.trace`、`e643a10` ui-core/ui-kit、`cbc39ef` Watchdog 加固。
- 设备/本机协议/信道：`bb64db3` 设备注册/绑定/离线恢复与能力路由、`b99830e` Unix Socket JSON-RPC + CLI 客户端、`c106991` 邮件草稿审批发送。
- 记忆续作：`c2553e8` 情节记忆检索/链式召回、`30b4d93` 按任务记忆模式；`61f5b14` 上下文预算五区与 `read_object` 溢出续读（ADR-0024）。
- 安全/远程：`16db982` 能力令牌工作区绑定、风险上限（默认 R2）、过期必须重新配对（`reauth_required`）与对象 id 跨工作区校验（ADR-0025）。
- 记忆续作：`46ff0e1` Trigger/Thread/Task/Run/Artifact/Approval/Memory 稳定 ID、按引用图逐跳召回（默认深度 2、上限 3、100 节点）与提示词关联 ID 注入（ADR-0026）。
- 回执/撤销：`c5682ff` 审批补偿方案展示、无补偿 R1 工具升级 R2 审批、撤销失败告警与手工修复入口（ADR-0027）。
- 记忆验收：`d213843` `memory_acceptance` 端到端套件（跨任务召回、删除后不召回、上下文包引用可追溯、候选审核 + 核心晋升）。
- 语义记忆：`07a9a04` 可选的模型化后台抽取（JSON 契约、10s 超时、确定性回退、密钥跳过）与 `memory.conflicts` RPC/CLI/Web 冲突展示（ADR-0028）。
- 补偿器：`c085c22` 失败撤销可重试/已完成撤销幂等、邮件草稿与排队发送的取消补偿（outbox 死信、已发送/发送中冲突、审计），见 [ADR-0029](../adr/0029-compensation-idempotency.md)。
- 注意力验收：`11ba2d9` `attention_acceptance`（5 次/日预算、DND、稍后提醒、简报可操作）、R3 审批禁止批量并保持 Pending、成员委托审批端到端测试。
- 可观测：`45789f2` ingress/router/task/run/tool/model span 的 `workspace_id/task_id/run_id/trace_id` 字段、JSON 默认脱敏 writer（值级、JSON 安全）与审计/业务日志分离说明（ADR-0030）；`09baca3` OTLP 可选导出与 run/tool/model 时延直方图（ADR-0031）。
- Watchdog：`23614db` 规则优先的自然语言诊断（任务状态/审批/设备/告警/重复工具/预算 + 可选模型摘要）、`watchdog.diagnose` RPC、`sbot watchdog status|diagnose`、Web 告警卡诊断弹窗（ADR-0032）；`23e053f` 独立 Watchdog 屏（状态/告警+诊断/干预审计/规则与宽限期，ADR-0033）。
- 资源/清理：`14d2805` 保留期清理（context/undo/logs/backups/temp，启动 + 每日、`--clean` 一次性/`SBOT_CLEANUP_DAYS`）与 `scripts/resource-budget.sh` release 门禁（ADR-0034）。
- 首次配置：`6c834a4` `onboarding.status/start/complete`、`#/welcome` 检查清单与 `sbot onboard`，按 workspace/model/channel/remote/complete 给出可操作提示、离线/无域名/无 Key 降级路径与冻结的耗时字段（ADR-0035）。
- 远程：`4b6128b` Quick Tunnel 的 `demo_only`/note、`server.info.tunnel_mode`、Settings 仅演示横幅、真实 WebSocket 往返/鉴权测试与无 SSE 路由断言（ADR-0036）。
- Named Tunnel：`7d8cf49` 健康探测（URL 派生/覆盖、阈值）、异常退出/健康失败自动重启（指数退避、次数上限）、`restarts/last_restart_at/last_error/healthy` 状态与 stop 取消监督器（ADR-0037）；`24482df` token 存储（env→Keychain→0600 文件、原子写）、轮换/吊销、一次性 `--tunnel-rotate-from/--tunnel-revoke/--tunnel-status/--tunnel-setup` 与 DNS/配置/后续步骤提示（ADR-0038）。
- 安全评审：`7fb5a8e` `docs/security/THREAT-MODEL.md`（资产/边界/17 类威胁/授权矩阵/残余风险/E2EE 预研）、`docs/security/README.md`、`red_team` 注入/脱敏测试、`key=value` 脱敏修复与 `scripts/sbom.sh` + CI SBOM 工件；修复 fake cloudflared 的 Linux ETXTBSY 测试竞态。
- 隐私：`71855e1` `privacy.status` + Settings 隐私区（本地优先/遥测关闭/保留期/模型数据策略/导出删除清单）、诊断包二次确认与脱敏说明、`task.purge` 本地硬删除（事件/投影/通知，审计链保留）、CLI/client 接线与 `docs/security/PRIVACY.md`；修复 tools fake backend 的 ETXTBSY 竞态。
- 传输安全：`d5294a5` 自签名 HTTPS/WSS 端到端测试（health、WSS heartbeat/server.info、错误 token 401）、RPC 120/min 限流第 121 次 429 测试与重放/会话轮换验收矩阵（ADR-0039；E2EE 留 M2）。
- 离线同步：`752c1fa` Web 离线命令队列（安全白名单、FIFO 上限 50/localStorage 持久化、重连按序重放后 `sync.since`、404/409 以服务端状态为准、401/403/网络错误保留策略、排除审批/撤销/发信/建任务/retry/purge）与队列横幅（ADR-0040）。
- 性能门禁：`5947991` `xtask load-bench`（4 并发 run、1k 路由 ingest、审批 E2E）、Web 重连/1000 时间线测试、`scripts/perf-smoke.sh` 与 CI perf job；实测 release 4 runs 10.2ms、1000 triggers 242.8ms（≈247k/min）、approval 11.3ms、100k replay 251ms（ADR-0041）。
- 混沌门禁：`df6584f` core-crash 恢复、设备离线/心跳恢复、模型 429 重试、模型 hang/run timeout、重复 inbound、真实 SQLite 锁与 `max_page_count` 磁盘满、事件 seq 有序无重测试；`docs/tech/CHAOS.md` 给出故障→测试矩阵（ADR-0042）。
- 测试金字塔：`dc70511` 状态机/幂等/协议 proptest、覆盖率脚本与 CI job；关键路径实测 88.80% lines（domain 96.28/store 90.13/policy 97.22/model 84.88/protocol 95.17/engine 88.14），并修复 `ChannelKind::GitHub` 的 `github` vs `git_hub` wire 不一致（ADR-0043）。
- M2 健康中心：`f138fdb` `health.status`（server/providers/channels/devices/watchdog/metrics/storage/pairing）与 `health.test`（真实模型 completion、通道配置、设备心跳、隧道、存储完整性，均 5s 有界、无秘密/完整错误体）；独立 `#/health` 控制台与 `openDiagnosis` 复用；协议自持 wire 类型，`sbot-protocol` 不依赖 engine；daemon 注入 `database_path`（ADR-0044）。
- M2 成本控制台：`1c01b52` task/workspace/model/tool/day 维度、UTC 日/月预算阈值与告警横幅、`cost.budget.get/set`、`cost.export`（CSV/JSON 本地产物、0600、审计）、Settings Cost 卡与五维表；项目维度留待 M2-G（ADR-0045）。
- M2 迁移/清除：`bfade05` `workspace.export` 可移植 JSON 清单（任务/run/审批/交付物/回执/记忆/上下文包/线程/触发器/信道非秘密字段，不含事件/审计/向量）与 `workspace.purge` 彻底清除（终态校验、事件触发器事务内重建、显式清理 context packs/audit/anchors、最后工作区自动重建 Default）；CLI/Web Danger Zone/隐私矩阵同步；整库迁移仍以 `sbotd --backup-to/--restore-from` 为准（ADR-0046）。
- M2 运维 UI：`883e15c` `#/ops` 汇总屏（健康/成本预算/Provider/Watchdog 告警诊断/导出与诊断快捷入口），分区独立错误/重试，链接既有 Health/Settings/Watchdog 而非重复实现；Settings 增加 Audit 导出卡与 `?focus=` 锚点滚动（ADR-0047）。
- M2 反馈：`f84baaa` 迁移 0010 `feedback`（kind up/down/correction/remember/forget，state new/linked/processed/dismissed，task/run 关联，FeedbackRecorded/Updated 事件）、store/RPC/CLI/Web 任务反馈卡与本地处理；审计仅记 feedback id/kind/task id，不含 comment；L2 候选生成/L3 回归评测留待后续（ADR-0048）。
- M2 上下文图谱：`2058aab` 任务屏“Context graph”弹窗——`memory.episodes` depth 2，按深度分组节点、稳定 ID、边关系表、artifact/memory/approval 来源追溯、任务节点跳转与 truncated/空态；纯 `groupGraphNodes/graphEdges` 校验/去重/排序并有 node 测试；无图库依赖（ADR-0049）。
- M2 订阅：`54b956d` 迁移 0011 通用 `subscriptions`（thread/pr/email_thread/group_topic，active/muted/archived，唯一 workspace+kind+target），原内部 thread→task 表安全重命名为 `thread_task_subscriptions`；入站 trigger 最佳努力更新 `last_activity_at`；`subscriptions.create/list/update/delete` 返回计算出的 `direct_pass`/`task_id`；CLI 与 `#/subscriptions` 控制台支持筛选/创建/静音/归档/删除；无外部轮询（ADR-0050）。
- M2 Watch 规则：`c99a55e` 迁移 0012 `watches`/`watch_hits`（多 channel/actor/keyword 条件、notify|auto_task|ignore、cooldown、hit 回放）；引擎在 slow path 以 AutoTask>Ignore>Notify 优先级执行，decisive watch 绕过 router/thread-direct，Notify 追加且上限 3，冷却命中记 suppressed；RPC/CLI create/list/update/delete/test/hits。
- M2 监控台：`2567cf1` `#/watches`（列表/启停/动作徽标/条件摘要/cooldown/编辑/测试/命中历史/删除；创建编辑表单支持 channel 多选、actors/keywords 逗号输入、case-insensitive；hit 历史含 outcome/reason/task 链接；远程只读）；F2 自然语言/F4 抑制策略未实现（ADR-0052）。
- M2 项目：`c0ced95` 迁移 0013 `projects`/`project_items` 与 `tasks.project_id`；项目目标/状态/成员/策略（自治/风险/记忆 scope 预留）、唯一名、归档只读/恢复、删除解除归属；任务创建继承项目策略默认（显式任务值优先）、同事务写 item、重试继承且拒绝归档项目；RPC/CLI/Web 项目列表/详情/创建/归档/恢复/删除与任务项目选择（ADR-0053）。
- M2 项目记忆/归属：`2583930` 项目记忆分区（Project scope + project_id/scope_id 一致性校验、workspace recall 排除项目分区、project recall 合并 workspace+project core/relevant 去重、提取按任务项目落 Project scope）；线程/上下文包/artifact/decision 的 project_items 归属与 task.purge 清理；`projects.overview` 聚合任务/items/项目记忆；跨项目/跨工作区隔离测试（ADR-0054）。
- M2 项目驾驶舱：`7869f96` `#/projects/<id>` overview-first 驾驶舱（统计卡、任务、交付物/决策/线程/上下文包 ID-first、项目记忆、成员、策略、编辑/归档/恢复/删除；`-32601` 回退旧接口）；共享创建/编辑弹窗；项目列表聚合摘要；纯 helpers 与响应式布局（ADR-0055）。
- M2 项目验收：`75a08c8` `project_acceptance` 套件——项目内任务 A 结论被任务 B 召回且 workspace/其他项目不可见；归档后任务/记忆/上下文包归属可读、新任务 Validation，恢复后新任务完成且历史不丢；归档一个项目不影响另一个项目。
- M2 反馈候选：`4f3e8ab` `feedback.process`（local+controller）——remember/forget/correction 的 comment 转为 Candidate Memory（项目任务继承 Project scope/project_id，source_ref `feedback:<id>`），up/down 返回不可处理；空/超长 comment 拒绝；已处理反馈幂等返回 `candidate_memory_id`，审计不含 comment；CLI/Web Process 动作；策略/技能候选与 L3 回归评测未实现（ADR-0056）。
- M2 线程中心：`f4d8b00` `threads.get` 聚合（thread/channel/最近 50 triggers 裁剪/≤100 任务/订阅/direct-pass/项目）与 `#/threads/<id>`/订阅“Open thread”详情（任务表、触发器 untrusted 标签、订阅操作、上下文图谱入口）；新增 `list_tasks_for_thread`/`list_subscriptions_for_thread`/`list_recent_triggers` 有界查询；修复 named-tunnel 启动的 Linux ETXTBSY 瞬时重试（ADR-0057）。
- M2 设备迁移：`d1a092d` `task.migrate`——仅 Proposed/Paused/WaitingInput/Blocked、目标在线且同工作区/心跳新鲜；取消旧 run/worker、重绑 `tasks.device_id`、创建新 run 并审计；RPC/CLI/Web 任务详情迁移选择；路径以 `path:local`/`path:remote` capability 表达（ADR-0058）。
- M2 技能草案：`3837024` 迁移 0014 skills、Done 任务轨迹提取（redacted args/risk/approval/permissions、按 source_task 幂等）、draft 编辑、new_version lineage fork、activate 归档旧 active、archive、RPC/CLI 与审计；技能不绕过运行时审批（ADR-0059）。`d66c8c0` 补 `#/skills` 控制台（列表/状态筛选/详情步骤与权限/从 Done 任务提取/编辑名称描述/激活/归档/新版本，ADR-0060）。
- M2 技能复用：`19a3282` 迁移 0015 `tasks.skill_id`、`skills.reuse`（active-only、prompt-guided 步骤摘要/工具名、不重放参数、普通策略/审批、失败可 retry 且继承 skill_id）、RPC/CLI/Web Use skill；审计不含输入文本（ADR-0061）。
- M2 设备配额：`2eb312d` 迁移 0016 `devices.max_concurrent_tasks`/`max_daily_tasks`、容量感知路由与 Blocked 原因、终态后 FIFO 自动恢复、`device.quotas.set`/CLI/Web usage 与配额编辑；带宽与抢占待产品定义（ADR-0062）。
- M2 Watch 抑制：本提交新增迁移 0017 hourly cap + hit feedback、`suppressed/hourly_cap`、`watches.hit_feedback` 与审计、Web 表单/命中反馈（ADR-0063）。
- 运维：`03b33a8` 安装/服务/签名模板 + 安全 CI。

**已落地（已勾选）**

- 工程/协议：Rust workspace、CI 三平台、JSON-RPC 协议骨架、领域模型与状态机、SQLite 事件日志/投影/同步、闭环测试。
- 存储/投递：Outbox worker（事务内排队、提交后投递、指数退避 + 抖动、死信事件与异常通知、按适配器令牌桶限流、崩溃后 `sending` 回收），见 [ADR-0016](../adr/0016-outbox-delivery.md)。
- 恢复/备份：启动恢复取消未完成 Run/Task（可重试）+ 异常通知/审计、SQLite 完整性检查、在线备份/恢复、投影重建、`replay-bench` 100k 事件基准，见 [ADR-0017](../adr/0017-crash-recovery-backup.md)。
- 审计：哈希链 + 锚点保留策略、时间/动作过滤、JSONL 导出（脱敏）、`audit.list/verify/export/prune` RPC 与 `sbot audit` CLI，见 [ADR-0018](../adr/0018-audit-retention-and-export.md)。
- 运维/打包：install/uninstall 脚本、systemd/launchd/Windows 服务（sbotd + cloudflared）、logrotate、macOS 签名/公证与 Windows 签名模板、`deny.toml` + cargo-audit/gitleaks/cargo-deny CI、Web `node --test` CI。
- 共享 UI：`packages/ui-core` + `packages/ui-kit`（P0 组件/四屏/画廊、transport-free 导入守卫、100 个 node 测试、独立 UI CI）；控制台/GPUI/NSH 接线仍待做。
- 可观测：`EngineMetrics` + `/metrics`（runs/工具/模型错误/审批/Token/成本/队列/成功率/run·tool·model 时延直方图）、`task.trace` “为什么” API + `sbot task trace`，见 [ADR-0014](../adr/0014-observability.md)；结构化日志 span 覆盖 ingress/router/task/run/tool/model 并携带 `workspace_id/task_id/run_id/trace_id`，JSON 输出默认值级脱敏（JSON 安全），审计链与业务日志分离，见 [ADR-0030](../adr/0030-structured-logging.md)；设置 `OTEL_EXPORTER_OTLP_ENDPOINT` 后同一批 span 经 OTLP 导出（服务名默认 `sbotd`），见 [ADR-0031](../adr/0031-otel-and-latency.md)。
- 模型：`ModelProvider` trait、四协议适配器（OpenAI Chat/Responses、Anthropic、Gemini）、P0 五家预设 + P1 七家配置预设（OpenRouter/Ollama/Qwen/Moonshot/GLM/SiliconFlow/Volcengine）、单任务模型覆盖（`task.create.model` / `sbot run --model`，precedence：任务 > worker 角色 > default）、重试 + 抖动、fallback 链、每 Provider 并发与熔断、Mock 契约测试、能力目录、模型网关测试与配置文档。
- 工具：fs/shell/http、MCP（stdio/HTTP-SSE）、DOCX/XLSX/PPTX/PDF、日历/定时器、Git、浏览器 CDP、剪贴板、截图、PTY；补偿元数据/回执。
- 引擎：Run 循环、任务时间/Token/成本/工具调用预算、审批生命周期、策略优先级/L0–L4/R0–R3、能力令牌、收据/撤销、Router Eval + 线程直通、注意力预算/DND/摘要。
- 不可逆动作：审批 `action` 携带 `reversible`/`compensator` 与影响说明；`clipboard.write`/`git.add`/`timer.create`/`timer.cancel` 等无补偿 R1 工具升级 R2 审批；撤销失败写审计并创建 Anomaly 通知，Web 回执保留手工修复入口，见 [ADR-0027](../adr/0027-irreversible-actions.md)。
- 补偿器：文件/文档/日程经 `fs.restore` 补偿；撤销窗口默认 24h 且审计；`Failed` 回执可重试（跳过已补偿动作），`Undone` 重复撤销为成功 no-op；邮件草稿/排队发送可在投递前取消（outbox 按幂等键死信，已发送/发送中返回冲突），见 [ADR-0029](../adr/0029-compensation-idempotency.md)。
- Watchdog：真实运行观测（最后工具开始时间、模型错误、队列积压、磁盘/内存）、Notify→Prompt→Restart→Terminate 分级、重启冷却与长任务宽限、异常通知/审计，见 [ADR-0019](../adr/0019-watchdog-hardening.md)；规则优先的自然语言诊断覆盖审批/设备/失败/运行中/完成/预算/重复工具/告警，可选模型只基于脱敏事实改写摘要，`watchdog.diagnose` + CLI + Web 告警卡可用，见 [ADR-0032](../adr/0032-watchdog-diagnosis.md)；独立 Watchdog 屏展示状态、告警+诊断、`watchdog_*` 干预审计、规则/宽限期与长任务白名单，见 [ADR-0033](../adr/0033-watchdog-console.md)。
- 注意力：收件箱/打断预算/DND/摘要之外，新增每日/每周简报调度（本地时间可配）、通知入库与飞书/邮件 Outbox 投递、按日期幂等；验收覆盖 5 次/日预算、DND、稍后提醒、简报可操作、R3 不参与批量审批与成员委托审批。
- 安全：输入来源标签（trusted:user/untrusted:web/untrusted:im/tool:output）、非用户目标不进入 system prompt、回复脱敏、R2/R3/策略拒绝/诊断包一致的安全验收套件，见 [ADR-0020](../adr/0020-input-provenance-and-security-acceptance.md)；`docs/security/THREAT-MODEL.md` 覆盖资产/信任边界/17 类威胁/授权矩阵/残余风险与 E2EE 预研，`red_team` 测试验证工具输出注入不能自我授权、通道内容不能成为系统指令、密钥在工具/Provider/审计/持久化失败态中脱敏；`scripts/sbom.sh` + CI SBOM 工件，cargo-audit/gitleaks/cargo-deny 持续运行。
- 隐私：`privacy.status` 返回本地优先、遥测 disabled/opt-in、诊断脱敏+确认、保留期、模型数据策略与导出/删除清单；`docs/security/PRIVACY.md` 给出数据清单/出境边界/DSR 流程；诊断导出需勾选确认且仅写本地；`task.purge` 本地硬删除任务事件/投影/通知（审计链保留），记忆硬删除/审计清理/备份恢复覆盖其他删除路径。
- 设备/本机协议：`sbotd` 默认 Unix Socket JSON-RPC（0600、本地令牌、复用同一 dispatch）、`sbot --unix-socket` 客户端；`device.register/heartbeat`、任务绑定设备（迁移 0007）、按 `required_capabilities` 路由、离线建任务/运行中离线阻断并通知、心跳恢复新 Run 续跑、watchdog 90s 心跳阈值、CLI `device register/heartbeat` 与 `run --device/--capability`。
- 记忆：工作区/语义/core、候选审核、核心晋升、确定性/可选模型化异步抽取、冲突评分与 supersede/validity、`memory.conflicts` RPC/CLI/Web 展示、版本历史/回滚、`.sbotmem` 导入导出、上下文包 v0、FTS + 离线向量/质量切换/BM25 回退、情节记忆检索与多跳链式召回（稳定 ID/引用图/深度上限）及引擎注入、按任务记忆模式（inherit/read_only/off/ephemeral）。
- 上下文预算：五区（fixed/task/recent/recall/reference）固定顺序与占比、core 记忆固定区、Inline & Spill（`.sbot/context/<sha256>.txt`，0600 原子写）、全文上限 + `next_offset` 续读游标、R0 `read_object` 按字符偏移续读（hex id 校验 + canonicalize 防逃逸），组装失败回退不阻塞，见 [ADR-0024](../adr/0024-context-budget-and-spill.md)。
- 信道：CLI、飞书长连接 + Webhook + 卡片审批 + 线程回复、通用 HMAC Webhook、IMAP 轮询（规则/只读/回复头）、SMTP、邮件草稿审批工作流（`email.draft.*`，审批后经 Outbox 发送）。
- 客户端/远程：CLI、Web 控制台（收件箱/任务/审批/回执/记忆/设备/设置/策略规则与模拟/上下文包/诊断/一键停止全部/Watchdog/欢迎向导）、配对/TLS/Quick + Named Tunnel、WebSocket 同步（真实往返/鉴权测试，无 SSE 路由；HTTPS/WSS 自签名端到端、错误 token 401、120/min RPC 限流 429）、离线命令队列（安全白名单/FIFO/持久化/重连重放/服务端冲突为准）、成员与审批委托、单控制端角色/只读观察者/控制权接管；Quick Tunnel 标记 `demo_only` 并在 `server.info`/Settings 明示“仅演示、无 SLA”。
- 令牌约束：配对会话/令牌绑定工作区与风险上限（默认 R2）；`dispatch` 注入/拒绝跨工作区请求，按对象 id 反查工作区，`task.create` 与 approve/modify 审批强制风险上限；过期令牌返回 `40102 reauth_required`，不静默刷新，见 [ADR-0025](../adr/0025-capability-token-scope.md)。
- 运维：Prometheus `/metrics`、脱敏诊断包、systemd/launchd/Windows 服务模板；磁盘/日志保留期清理（context 溢出、undo 备份、日志、备份、临时文件；启动 + 每日，`SBOT_CLEANUP_DAYS`/`--clean`/`--clean-dry-run`）；`scripts/resource-budget.sh` release 门禁实测冷启动 63ms、空闲 RSS 16.8MB（预算 2s/80MB），见 [ADR-0034](../adr/0034-resource-budgets-and-cleanup.md)。

**仍待补齐（未勾选）**

- M1-D5 Windows AppContainer/Job Object 隔离；Linux/macOS 已接入但域名级网络白名单不可表达。
- M1-H4 真实 `jieba` + `sqlite-vec` 索引（当前 FTS5 + 离线向量回退）；M1-H12 真实 e5/Qwen 权重/ANN/黄金集。
- M1-L 桌面驾驶舱（GPUI/NSH）；M1-P 已建 ui-core/ui-kit 基础，控制台/桌面/移动接线、AppShell 响应式与 P5 复用审计仍待做；M1 桌面目前由浏览器控制台承担（ADR-0002）。
- M1-N1/N3 安装器/签名实跑；M1-O6/O7 内测与发布门禁（流程/外部指标）。
- M2-A1–A5 云端常驻（Postgres/对象存储/队列/lease/KMS/计费/SLO）需要云端基础设施；M2-B1 mTLS、B3 带宽/抢占（待产品定义）、B4 Cloudflare Access、B5 自托管 Relay、B6 E2EE。
- M2-C 原生移动端/签名/推送/生物识别；M2-D GitHub/Slack/Telegram/Notion/Linear 适配器与信道质量；M2-E 技能包格式/沙箱运行时/MCP 市场；M2-F2 自然语言 Watch。
- M2-H CoDrive 完整接管；M2-I 投机执行；M2-L3/L4 反馈回归集与影响追踪；M2-N1/N2 场景模板与一键安装、N3 中英文、N4 模板更新；M2-O Web/扩展/语音/自动更新；M2-P Beta 质量门禁。

**验证基线（本轮结束）**

- `cargo test --workspace` 全绿（66 个 test result，含 proptest、H5/H9、K3 tunnel、O2 chaos、O4 red-team、M2 项目/技能/watch/device 验收）；`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --all --check` clean；迁移链 001–0017 与 head 测试通过。
- `scripts/coverage.sh`（关键六 crate）**PASS 89.87% lines / 83.83% functions**（最新一次），CI coverage job 强制 ≥70%。
- 前端 `node --test` 92/92；GitHub Actions Ubuntu/macOS/Windows 三平台 fmt/clippy/test + Web node 测试全绿；security workflow（cargo-audit/gitleaks/cargo-deny/SBOM）已配置。
- `cargo run -p xtask -- replay-bench --events 100000`：release append p50 0.019ms/p95 0.039ms、100k 事件回放 251ms、投影重建 644ms；`xtask load-bench` release：4 并发 run 10.2ms、1000 inbound 242.8ms（≈247k/min）、审批 E2E 11.3ms（`scripts/perf-smoke.sh`，预算 10s/60s/5s）。
- 运行时冒烟：mock `sbotd`、CLI 任务、任务导出、上下文包注入、记忆核心晋升/版本/回滚、成员/委托、Outbox 投递/死信、备份/恢复、审计导出/保留、`/metrics`、诊断包导出、未配对 401。

---

## 0. 建议执行顺序

```text
S0 决策冻结
 → M0 工程基座 → 领域/存储 → 引擎闭环 → 模型/工具 → 协议/CLI
 → 共享 UI 组件库 → 桌面壳 + NSH Web 原型 → 远程 TLS/配对 + Tunnel → Watchdog → M0 Demo 与 Go/No-Go
 → M1 Core 完整化（引擎/存储/模型/工具/sbotd/策略）
 → 信道（CLI/飞书/邮件）→ 回执/记忆/注意力
 → 远程控制完整化 → 桌面驾驶舱 → 手机 Web → 可观测/打包
 → 内测与发布门槛
 → M2 云端/多设备/原生/生态/P1 增强
 → M3 团队/商业化/GA
```

**关键路径**：领域模型 → 引擎闭环 → 异步工具 → 事件同步 → 远程 TLS/配对 → 回执/注意力 → 桌面与手机 Web → 审批闭环 → 内测 → 云端常驻 → 多设备 → 生态 → 团队 → GA。

### 0.1 当前优先：核心可用版（2026-12-04 起）

> 先交付可直接使用的核心版本，再继续 M2/M3 附加功能。完成标准是“安装后能用真实模型完成一次任务”，不以功能数量为准；未完成的附加功能继续保留在下方清单。

- [x] **C1 真实模型开箱接入**：默认模型与 router/worker/utility/judge 只从实际有 Key（或 keyless auth）的 Provider 中选择；`mock/echo` 仅作“未显式指定”哨兵；显式 `--model`/`default_model` 指向无 Key Provider 时启动失败并提示缺少的环境变量，不静默回退；启动日志输出 `model/source/offline_mock`。实现：`GatewayConfig::select_available`、`ModelSource`、`SBOT_CONFIG` 不再被误当 Provider 配置（`76bbacd`，[ADR-0065](../adr/0065-core-model-config.md)）。
- [x] **C2 配置自动发现**：无 `--config`/`SBOT_CONFIG` 时依次发现 `$XDG_CONFIG_HOME/sbot/sbot.toml`、`~/.config/sbot/sbot.toml`、`~/.sbot/config.toml`；Provider 注册表自动发现 `providers.toml`；示例配置与 README 同步（`76bbacd`）。
- [x] **C3 安装后路径一致**：CLI 令牌查找加入 `$XDG_DATA_HOME/sbot/local.token`（默认 `~/.local/share/sbot/local.token`），安装后无需手动 `SBOT_DATA_DIR`（`f1e3c32`）。
- [x] **C4 安装器实测**：`install.sh --no-service` → 无 `--config` 启动时自动发现安装器配置 → 无 Key 时 mock 回退 → `sbot run` 任务完成 → Web `/` 与 `/app.js` 返回 200。
- [x] **C5 真实 Key 冒烟**：使用 OpenCode Go `deepseek-v4.1-flash` 实测：移动端创建任务 → 模型调用 `fs.write`（完成）→ 任务详情 → 回执撤销并确认文件删除；另一任务调用 `shell.exec` 触发 R2 审批 → 移动端审批 → 命令执行 → `done`。Key 仅存在于进程环境，未写入仓库/日志。
- [x] **C6 跨平台门禁**：Windows `UnixStream` cfg、macOS dead-code、cargo-deny wildcard/私包策略、zip 9 / rusqlite 0.41 安全升级、tunnel 重启测试竞态修复；Linux 全量 clippy/测试通过。

### 0.2 桌面端与移动网页端（NSH 0.8 + GPUI，2026-12-04 起）

> 产品要求的桌面 GPUI 与移动 NSH Web 已恢复交付；两端共用同一份 TSX app，详见 [ADR-0066](../adr/0066-nsh-mobile-gpui-desktop.md)。

- [x] **D1 NSH 共享 app**：`apps/mobile` 收件箱/任务列表与详情/新建/审批/我的/配对 7 个屏幕，底部四标签 + NavStack；44pt 触控、安全区、加载/错误/空态；`nsh test` 5 passed；主题由 `ui-tokens` 生成，格式化复用 `ui-core`（`54bb016`）。
- [x] **D2 移动网页 `/m/`**：`nsh package --target web` 静态站点；daemon `/m`、`/m/`、`/m/*` 路由、路径穿越防护、MIME/缓存、SPA 回退、缺失目录 503、独立 CSP；`--mobile-web-dir`/`SBOT_MOBILE_WEB_DIR`；Rust 4 个静态服务测试（`54bb016`）。
- [x] **D3 GPUI 桌面端**：`apps/desktop` 独立 GPUI 二进制，`nsh-platform-gpui 0.8.0` + `gpui-fast-platform 0.1.19`（关闭 webview/video），一个窗口内嵌同一 `bundle.js`，通过 host params 注入 `daemon_url/token`；WSLg 首帧 370–600ms，4 个单元测试（`0531251`）。
- [x] **D4 真实模型端到端**：OpenCode Go `deepseek-v4.1-flash` 在移动 UI 创建任务、写文件、查看时间线、撤销回执；R2 `shell.exec` 审批在移动端批准后执行完成。
- [x] **D5 移动 CI**：`UI` workflow 的 `apps/mobile (NSH v0.8.0)` job 绿（`nsh test` + 构建 dist + 工件上传，`cba36ac`）。
- [x] **D6 桌面 CI**：`.github/workflows/desktop.yml` 在 `ubuntu-latest` 安装 GPUI 系统库/NSH、跑 4 个单元测试、构建 GPUI 二进制与共享 bundle 并上传工件；首跑成功（`38ad009`）。
- [x] **D8 设计稿 UI 重构**：`packages/ui-tokens` 对齐 `.pen` 变量；Lucide SVG 图标；`components/design.tsx` 共享原语；手机与桌面共用一份 TSX（`f64e4ef`、`023228f`、`0bf70b3`）。
- [x] **D9 手机远程端**：五标签 + 审批详情/任务接管/项目/任务/设备/我/每日简报/回执撤销/语音/扫码配对；`nsh test` 7 passed；真实 Quick Tunnel 扫码→claim→远程 RPC 全链路通过（`023228f`）。
- [x] **D10 桌面驾驶舱**：收件箱、任务时间线、项目、监控、线程、记忆、信道、设备、回执审计、设置七页、Provider/策略/向量设置、编排器/Watchdog、技能/MCP、团队、运维；`nsh build` 通过（`0bf70b3`、`1043d79`）。
- [x] **D11 扫码配对**：桌面 `pairing.create` + QR（`/api/pairing/{sid}/qr.svg`，不含配对码）；手机 `/m/?sid=` 输入 6 位码调用 `pairing.claim`；Rust QR 测试 + 手机链接单测；本地/公网隧道实测通过（`e31e392`）。
- [x] **D12 Windows GPUI**：Windows 构建/运行实测，窗口自适应显示可用区域，图标从 `<bundle>/assets` 解析；CI 增加 Windows job（`1043d79`）。
- [ ] **D13 E2EE 与原生移动**：E2EE、APNs/FCM、生物识别；属于 M2-C，本轮不做。

---

## 1. 阶段 S0：开工前置（Gate）

> 这些事项不完成，不进入 M0 编码；每个决策写入 ADR，避免后续反复。

- [ ] **S0-01 冻结产品决策 D1–D10**：按 PRD 14.2 逐项确认并记录 ADR。
  - D1 首发信道：CLI + 飞书 + 邮件（备选 Telegram/Slack）。
  - D2 默认部署：本地优先，云端可选。
  - D3 手机形态：NSH Web 首发（手机浏览器，不装 App/PWA），原生壳 M2。
  - D4 开源策略：开放核心 + 商业云（待定项，M1 末复核）。
  - D5 默认模型：DeepSeek 为主，BYOK。
  - D6 产品名：SBOT（暂定）。
  - D7 定价：Pro $19/月（仅记录，M3 前不实现）。
  - D8 远程传输：Cloudflare Named 日常 / Quick 演示；局域网直连 M2。
  - D9 远程协议：WebSocket + JSON-RPC，不依赖 SSE；M1 TLS 1.3 + 配对令牌，E2EE M2。
  - D10 无域名用户：Quick 演示；局域网直连 M2。
- [ ] **S0-02 锁定版本与兼容矩阵**：Rust stable（2024 edition）、GPUI Kit `0.12.x`、NSH `0.7.x`、Tokio `1.x`、SQLx `0.8.x`；写入 `rust-toolchain.toml`、`Cargo.lock`、`nsh.json` 与兼容性用例。
- [ ] **S0-03 锁定 MVP 范围与砍范围规则**：确认 PRD 12.1 清单；若范围膨胀，优先后移上下文包 v0 或跨信道连续性，不延后审批/回执/远程安全。
- [ ] **S0-04 完成威胁模型与 TLS/配对令牌评审**：信任边界、能力令牌、重放保护、令牌生命周期、Cloudflare 元数据边界；E2EE 作为 M2 预研；输出评审记录。
- [ ] **S0-05 准备外部依赖**：
  - [ ] 模型 Key：OpenCode Go、DeepSeek、OpenAI、Anthropic、Gemini。
  - [ ] 飞书企业自建应用（权限、事件订阅、卡片回调、测试租户）。
  - [ ] 邮件测试账号（IMAP/SMTP，含 OAuth/应用专用密码两种路径）。
  - [ ] Cloudflare 账号、已接入域名、Named Tunnel 测试环境。
  - [ ] macOS 签名/公证、Windows 代码签名证书（可后补，但需提前申请）。
- [ ] **S0-06 建立工程管理基线**：ADR 目录、Issue 模板、PR 模板、分支策略、提交规范、缺陷分级（P0–P3）、里程碑看板。
- [ ] **S0-07 确定测试与环境矩阵**：macOS 14+、Windows 10 1809+、Linux GTK4；iOS 15+/Android 8+（M2）；单元/集成/E2E/契约/混沌测试分层。
- [ ] **S0-08 设计交底**：逐屏评审 44 张原型板，输出组件清单、设计令牌、交互状态矩阵与动效规范；按 [UI 架构](../tech/UI-ARCHITECTURE.md) 标注原语/领域组件/屏幕/布局层级，列出台式原生例外清单；确认 P0 页面与 M1 范围一致。

**S0 通过标准**：D1–D10 有结论；版本锁定；威胁模型通过；测试账号可用；原型与范围无冲突。

---

## 2. 阶段 M0：技术验证（纵向闭环）

> 目标：用最小实现跑通 `Trigger → Eval → Task → Run → Tool → Report`，同时验证 GPUI Kit、NSH、Cloudflare Tunnel + TLS/配对令牌、异步工具、事件同步、Watchdog。M0 是 Go/No-Go 门槛，不追求产品完整度。

### 2.1 M0-A 工程基座

- [ ] **M0-A1 建立 Cargo workspace**：按 [架构 13](../tech/ARCHITECTURE.md#13-工程结构) 创建 `crates/sbot-domain|engine|store|model|tools|channels|policy|memory|protocol|client|daemon|server|relay|watchdog`、`apps/desktop|mobile|cli`、`packages/ui-tokens|ui-core|ui-kit`、`migrations/{sqlite,postgres}`、`xtask`。
- [ ] **M0-A2 配置质量门禁**：`cargo fmt`、`clippy -D warnings`、`cargo nextest`、`cargo deny`、`cargo audit`、秘密扫描；生产路径禁止 `unwrap()/expect()`。已落地：fmt/clippy/test CI、`deny.toml` + cargo-deny、cargo-audit、gitleaks、Web `node --test`；待补：nextest 与生产路径 unwrap 扫描。
- [x] **M0-A3 建立 CI 矩阵**：macOS / Linux / Windows 构建与测试；Rust 缓存与 `sccache`；产物归档；PR 必过检查。
- [ ] **M0-A4 统一错误与追踪**：`thiserror`（库）+ `anyhow`（二进制边界）；稳定错误码段（400xx–500xx）；`tracing` 结构化日志字段 `workspace_id/task_id/run_id/trace_id`。
- [x] **M0-A5 落地协议骨架**：`sbot-protocol` 定义 JSON-RPC 2.0 请求/响应/错误、方法常量、事件信封 `v/id/seq/ts/kind`、版本协商。
- [ ] **M0-A6 落地设计令牌**：`packages/ui-tokens/tokens.json` 覆盖颜色、字体、间距、圆角、动效；动效含 4 个时长（120/180/240/320ms）与 4 条曲线（standard/enter/exit/attention）；生成 GPUI Theme 与 NSH Theme；与 24/25 号原型板核对。
- [ ] **M0-A7 实现动效基元**：封装 fade / slide / expand / pulse / ring 五种基元，统一引用 `duration.*` / `ease.*`；支持 `reduce motion`、失焦暂停与远程会话降级；审批到达/通过、撤销、断线重连做成可运行 demo。
- [ ] **M0-A8 建立共享 UI 组件层**：`packages/ui-kit` 落地 primitives / domain / screens / layouts 与组件画廊；`packages/ui-core` 定义 `ClientPort`、事件归并与 ViewModel；CI 增加依赖检查，禁止 `ui-kit` 引入传输实现、平台 API 或 `apps/*`；先覆盖审批、收件箱、配对、回执四组组件。

### 2.2 M0-B 领域、存储与引擎闭环

- [x] **M0-B1 定义领域类型**：`Workspace/Channel/Thread/Trigger/Task/Run/Approval/Artifact/Device/Memory`；ULID ID 类型；命令与事件枚举；不可变 Mandate。
- [x] **M0-B2 实现状态机**：`TaskState`、`RunState`、`ApprovalState` 穷尽匹配；`can_transition_to`；禁止字符串状态；状态迁移单元测试与属性测试。
- [x] **M0-B3 实现 SQLite 存储**：WAL、`0001_init.sql`、事件表与 `tasks/runs/approvals/artifacts/subscriptions/outbox` 投影；单写事务分配 `seq`；`sync.since` 查询。
- [x] **M0-B4 实现事件回放**：投影重建、快照、启动恢复；10 万事件回放基准；事件追加 p95 < 5ms。实现：`Store::rebuild_task_projections` 从事件折叠并修复 Task/Run 投影；启动恢复见 M1-B5；`cargo run -p xtask -- replay-bench --events 100000` 实测 append p95 0.494ms、回放 100k 事件 2.8s、重建 5.4s（本机）。
- [ ] **M0-B5 实现最小 Engine**：单工作区 Actor；Trigger 归一化/幂等去重/程序快筛/线程映射；批量 Eval 队列；Mock 模型决策；Task 创建 + 授权 + Run 启动；Outbox 提交后发送。
- [ ] **M0-B6 实现线程订阅扇出**：Task 订阅 Thread；后续 Trigger 直通 Run；多对多订阅；退订与交回编排器；订阅不授予新权限。
- [x] **M0-B7 写闭环测试**：`Trigger → Eval → Task → Run → Tool(mock) → Report → Outbox`；重复 Trigger 只创建一个 Task；Eval 期间到达事件合并到下一批；审批拒绝进入 `WaitingInput`；暂停/继续状态迁移。

### 2.3 M0-C 模型网关与工具

- [x] **M0-C1 定义 `ModelProvider` trait**：统一 `CompletionRequest/Event`；流式、工具调用、推理内容、用量、错误映射。
- [x] **M0-C2 实现 OpenAI Chat Completions 适配器**：SSE 增量拼接、`tool_calls`、usage、429/5xx 错误分类；覆盖 OpenCode Go / DeepSeek / OpenAI 预设。
- [ ] **M0-C3 实现 Anthropic Messages 适配器**：content blocks、`tool_use/tool_result`、SSE、usage；覆盖 Anthropic / DeepSeek Anthropic 兼容端点。
- [x] **M0-C4 实现配置加载与能力校验**：TOML `providers`、`api_key_env`、`base_url`、超时/重试；模型能力目录 v0；不支持的工具/视觉/JSON/上下文超限在请求前快速失败。
- [x] **M0-C5 写入 mock 契约测试**：两协议各覆盖文本流、单工具、并行工具、工具结果回传、usage、错误；不依赖在线 Key。
- [x] **M0-C6 定义异步工具 trait**：`start()` 立即返回 `Started{handle, eta}`；`stop()`；取消令牌；完成/失败/进度以事件回投 Run。
- [ ] **M0-C7 实现最小工具集**：`fs.read/write/list`、`shell.exec`、`http.request`；风险分级 R0–R3；超时/取消/重试；执行前后审计事件；副作用工具幂等键。
- [ ] **M0-C8 接入最小沙箱**：macOS Seatbelt（`sandbox-exec`）优先；Linux Landlock/seccomp 预留；默认禁网 + 白名单；文件系统仅工作区与临时目录。
- [ ] **M0-C9 验证异步语义**：运行 10 分钟命令期间可继续对话；停止后 2s 内进入取消态；取消后不产生新副作用。

### 2.4 M0-D 服务端、CLI 与桌面原型

- [ ] **M0-D1 实现本地服务端**：Unix Socket / WebSocket + JSON-RPC；方法 `workspace.list/task.create/task.get/task.stop/approval.list/approval.respond/sync.subscribe/sync.since`；本地客户端令牌。
- [x] **M0-D2 实现 CLI**：`sbot run/task list/task attach/approve/stop/inbox`；`--json` 输出；断线重连；错误码可读。
- [ ] **M0-D3 搭建 GPUI Kit 桌面壳**：三栏 Dock、工作区切换、Agent 状态、⌘K、远程控制入口、设置、账户、底部状态栏；主内容区通过 `nsh-platform-gpui` 挂载 `ui-kit` 共享屏幕，不在桌面重写收件箱/审批。
- [ ] **M0-D4 实现任务时间线原型**：复用 `ui-kit/TaskScreen`、`TimelineStep` 与 `ToolCallCard`；步骤卡片流式更新；工具调用折叠；Diff/Markdown 查看；16ms 节流；桌面滚动容器按 M0-E6 基准决定是否走原生例外。
- [ ] **M0-D5 实现审批卡片原型**：复用 `ui-kit/ApprovalCard`；风险徽章、影响、预览、TTL 倒计时、批准/修改后批准/拒绝；桌面与手机同一实现。
- [ ] **M0-D6 实现回执/撤销原型**：复用 `ui-kit/ReceiptCard` 与 `UndoButton`；回执摘要、可撤销动作、剩余窗口、撤销结果与审计提示。
- [ ] **M0-D7 实现远程配对界面**：复用 `ui-kit/PairingScreen`；QR + 6 位确认码、连接方式（Named/Quick）、配对中/过期/失败状态；扫码使用手机系统相机。
- [ ] **M0-D8 验证 GPUI 性能与 API 稳定性**：冷启动、时间线滚动、图表/Diff；记录需自维护的组件与风险。
- [ ] **M0-D9 最小信道适配器**：飞书或邮件二选一（可用 mock/测试租户）；事件归一化、线程映射、Outbox 回复；打通“人消息 → Trigger → 任务回复”路径。

### 2.5 M0-E NSH Web 原型

- [ ] **M0-E1 建立 NSH 工程**：`apps/mobile`、`nsh.json`、`App.tsx`、`platform/`、`ext/`；锁定 `0.7.x`；屏幕来自 `packages/ui-kit`，不建立 `screens/` 副本。
- [ ] **M0-E2 实现 Rust `nshm` 客户端**：包装 `crates/sbot-client`，暴露类型化绑定；验证 Web/WASM 目标可用性；不在扩展或 TSX 重复协议与同步；推送 M2。
- [ ] **M0-E3 实现配对页**：扫码/链接打开、确认码比对、TLS 会话建立、能力令牌获取。
- [ ] **M0-E4 实现收件箱与任务页**：复用 `ui-kit/InboxScreen` 与 `TaskScreen`；需要你决定/补充/已静默/已完成/异常分组；任务详情、审批、停止。
- [ ] **M0-E5 验证 NSH 真机/浏览器体验**：Web 首发；记录 iOS/Android 构建与交互问题；形成 M1 Web 优先结论。
- [ ] **M0-E6 验证共享屏幕嵌入与复用**：桌面通过 `nsh-platform-gpui` 嵌入收件箱/审批/配对/回执共享屏幕；记录帧率、内存、输入与主题一致性；形成原生例外清单与 M1 复用覆盖率目标。

### 2.6 M0-F 远程 TLS/配对、Tunnel 与 Watchdog

- [x] **M0-F1 实现配对会话**：Core 配对会话 `sid`、5 分钟 TTL、6 位确认码；QR 含 `sid/endpoint/协议版本`；M2 再加公钥。
- [ ] **M0-F2 实现 TLS/配对令牌**：HTTPS/WSS、短期能力令牌、令牌 TTL、限流与重放防护；E2EE（X25519 + ChaCha20-Poly1305）作为 M2 预研。
- [ ] **M0-F3 实现远程同步**：WebSocket + JSON-RPC；心跳 20–30s；指数退避重连；`sync.since(last_seq)`；命令幂等键；断网 30s 不丢不重。
- [ ] **M0-F4 实现 TunnelManager**：检测/安装 `cloudflared`；出站 7844/QUIC 检查；Quick/Named 模式；健康检查、异常重启、开机自启；token 仅存 Keychain、不写日志。
- [ ] **M0-F5 验证局域网直连（M2 预研）**：mDNS/直连 WS；M1 不纳入验收，Web 端继续使用 Tunnel。
- [x] **M0-F6 实现最小 Watchdog**：独立 Tokio 任务；心跳、无进展、重复工具调用检测；提示/重启/标记失败/通知；干预审计；注入卡死 5 分钟内恢复或告警。
- [ ] **M0-F7 安全基线**：R0–R3 映射、R2 审批、只追加审计（哈希链）、来源标签、密钥脱敏、依赖审计；TLS/配对令牌威胁模型记录。

### 2.7 M0-G Demo 与 Go/No-Go

- [ ] **M0-G1 跑通 M0 Demo**：CLI/飞书发起“读工作区文件 → 跑脚本 → 生成报告”；桌面看流式步骤与回执；手机扫码配对收审批；批准后完成；关桌面手机可停止；重启 `cloudflared` 自动重连；撤销一次文件写入；断网 30s 恢复；注入卡死被 Watchdog 处理。
- [ ] **M0-G2 完成基准**：10 万事件回放、投影重建、1000 条时间线、任务创建到首 token、远程首包/重连。
- [ ] **M0-G3 形成路线图决策记录 G0-1–G0-9**：GPUI Kit 可用性、NSH Web 体验、事件溯源性能、Cloudflare+TLS/配对令牌可上线、首发信道、是否继续、Named/Quick 定位、自托管 Relay（M2）、共享 UI 嵌入与原生例外。
- [ ] **M0-G4 Go/No-Go 评审**：技术风险、资源、范围重新评估；未通过项明确修复或降级方案。

**M0 通过标准**：Demo 全流程可复现；关键决策有结论；无阻塞性安全缺陷；性能基线达标。

---

## 3. 阶段 M1：本地 MVP

> 目标：Core + Desktop + `sbotd` 同机可日常使用；手机浏览器 Web 远程控制（不装 App/PWA）；覆盖研究写作、非代码值守、本机文件任务、远程接管。验收以 [PRD 12.2](../product/PRD.md#122-mvp-端到端验收场景) 17 个场景为准。

### 3.1 M1-A Core 引擎完整化

- [ ] **M1-A1 编排器常驻会话**：轻量模型；上下文 = 系统策略 + 工作区摘要 + 活跃任务索引 + Trigger 批次 + 最近交互；长输入短输出；结构化决策 `accept/stop/ignore/unavailable`。
- [ ] **M1-A2 编排器批处理**：上一轮推理期间的 Trigger 合并；每 Thread 同时最多一个 Eval；deadline 与超时重排队；策略变更使进行中 Eval 失效。
- [x] **M1-A3 执行器 Run 循环**：`assemble_context → model.stream → tool_calls → 权限/审批 → 执行/异步启动 → 结果回投`；步数/预算/超时上限；最终报告才能结束 Task。
- [ ] **M1-A4 并发与背压**：`JoinSet` + 信号量，本地默认 4、可配 16；有界队列满载时合并 Trigger 或拒绝告警；单写 Actor 串行应用命令；LLM 调用可并发但结果按序。
- [ ] **M1-A5 异步工具完整语义**：超时、取消、重试、幂等；Run 取消级联取消工具；后台结果事件；长任务白名单。
- [ ] **M1-A6 线程订阅与直通完整化**：多对多订阅、主线程/上下文订阅区分、退订、交回编排器、订阅变更审计。
- [ ] **M1-A7 任务操作**：停止、暂停、重试、继续、复制、导出；`Proposed/Blocked/WaitingInput` 恢复；拒绝与超时路径。
- [ ] **M1-A8 基础接管/交还**：`Paused/CoDrive` 状态；暂停保留上下文与工具句柄；交还后继续；单控制端；高风险仍审批。
- [x] **M1-A9 任务预算执行**：时间、Token、费用、工具调用次数上限；超限暂停并请示，不静默继续。

### 3.2 M1-B 存储、同步与 Outbox

- [x] **M1-B1 落地 MVP schema**：架构 5.3 全部表 + `workspace_members/approval_delegations/context_packs/receipts/notifications`；索引、唯一约束、级联规则；P1 实体（projects/project_items/watches/feedback）在 M2 对应功能落地时新增迁移。
- [ ] **M1-B2 迁移与快照**：SQLite 双向迁移可回滚；定期快照 + 回放；启动时间受控；备份/恢复演练。已落地：在线备份/恢复 + 完整性校验 + 投影回放；待补：down migration 与定期自动快照策略。
- [x] **M1-B3 Outbox worker**：事务内排队、提交后发送；至少一次 + 幂等；退避重试、死信、告警；按信道限流。实现：`sbot-server::outbox`（payload 契约、claim、指数退避 + 确定性抖动、死信事件/异常通知、令牌桶限流）、`Store::{claim_outbox,mark_outbox_retry,mark_outbox_dead_lettered,requeue_inflight_outbox}`、`sbotd` 启动接线；18 个测试 + ADR-0016。
- [ ] **M1-B4 同步协议**：`last_seq`、事件窗口（本地默认 30 天）、增量拉齐、命令幂等、协议版本不兼容拒绝；重复提交返回同一结果。
- [x] **M1-B5 一致性与恢复**：Core 崩溃后从事件日志恢复；未完成 Run 标记并由 Watchdog 接管；数据库完整性检查与备份策略。实现：启动时 `recover_interrupted_runs` 取消所有非终态 Task/Run（可重试）、写异常通知与审计；`Store::integrity_check`（quick_check + foreign_key_check）、`backup_to`（`VACUUM INTO` + 校验）、`list_unfinished_*`、`rebuild_task_projections`；`sbotd --backup-to` / `--restore-from --force`；ADR-0017。
- [ ] **M1-B6 大对象策略**：交付物存本地文件/对象存储；事件只存引用与摘要；按需读取，避免全量序列化。

### 3.3 M1-C 模型网关完整化

- [ ] **M1-C1 四协议适配器**：OpenAI Chat、OpenAI Responses、Anthropic Messages、Gemini native；文本流、工具调用、推理、用量归一为同一事件模型。
- [ ] **M1-C2 P0 五家 Provider**：OpenCode Go、DeepSeek、OpenAI、Anthropic、Gemini 均可配置接入并完成流式对话与工具调用。
- [x] **M1-C3 P1 配置预设**：OpenRouter、Ollama、通义千问、Moonshot/Kimi、智谱 GLM、SiliconFlow、火山方舟；仅改配置不写代码。实现：`Preset` 13 个内置预设、别名解析、模型目录与 `Preset::ALL`/`GatewayConfig::presets()`；Gemini 纳入默认 P0 五家；`providers.example.toml` 与 MODEL-PROVIDERS 文档同步。
- [x] **M1-C4 模型能力目录**：上下文、最大输出、流式、工具、并行工具、视觉、推理、JSON、嵌入；显式配置 > 动态发现 > 预设 > 保守未知；请求前校验。
- [x] **M1-C5 角色与路由**：`router/worker/utility/judge`；按显式指定、能力、预算、区域、可用性、降级链选择；用户可覆盖单任务模型。实现：显式 `task.create.model` > `roles.worker` > `default_model`；角色名与 `provider/model` 均解析为规范引用；能力/上下文校验在请求前完成；可用性不足由 C6 的 fallback + breaker 接管；区域选择在本地单机 M1 不适用，预算由 Run 预算执行。
- [x] **M1-C6 重试与降级**：429/5xx/超时指数退避 + 抖动；鉴权/参数/内容策略不重试；流式仅首 token 前重试；每 Provider 独立并发上限与熔断。实现：`RetryConfig`（默认 3 次/200ms/2s/100ms 抖动）、`CircuitBreakerConfig`（默认 3 次失败/30s，半开探测）、`GatewayConfig.fallbacks` 降级链、`per_provider_concurrency`（默认 4）；能力不匹配/可用性失败才降级，鉴权与参数错误立即返回。
- [ ] **M1-C7 成本账本**：输入/输出/缓存/推理 token；按请求、任务、工作区聚合；价格表可配置；未配置价格只记 token；预算超限暂停。
- [ ] **M1-C8 密钥与脱敏**：环境变量/0600 配置文件；Keychain 适配器在 M1 末接入；日志只记录 `provider_id/model_id/key_ref`；错误与诊断包不回显密钥。
- [x] **M1-C9 模型网关测试**：四协议 mock 契约测试；P0 在线冒烟测试（显式开启）；流式拼接、并行工具、用量、错误映射。
- [x] **M1-C10 配置文档**：Provider 示例、环境变量、错误码、能力矩阵、常见代理/自定义 Base URL。

### 3.4 M1-D 工具运行时与 `sbotd`

- [x] **M1-D1 `sbotd` 进程与协议**：独立进程；本机 Unix Socket（云端 mTLS 预留至 M2）；注册、心跳、能力声明、健康检查；任务按能力路由。实现：`sbotd` 默认在 `<data_dir>/sbotd.sock` 提供 0600 Unix Socket JSON-RPC（每行一请求，复用 HTTP 同一 `dispatch` 与本地令牌校验，`--no-unix-socket` 可关）；`sbot --unix-socket`/`SBOT_UNIX_SOCKET` 客户端传输；`device.register/heartbeat` 声明能力与健康，`task.create.required_capabilities` 选择首个在线且满足能力的设备；端到端冒烟验证 socket 权限、正常调用与坏令牌拒绝。
- [x] **M1-D2 设备本地工具**：PTY、文件、Git、浏览器（CDP/Playwright）、截图、剪贴板、本地 HTTP；工具 schema 与风险声明。
- [x] **M1-D3 文档与日程工具**：DOCX/XLSX/PDF/PPTX 读写；日历读写/提醒；定时器/延时任务。
- [x] **M1-D4 MCP 客户端**：stdio 与 SSE/HTTP；握手、列工具、schema 映射；进程隔离、超时、重启、日志脱敏；未声明风险默认 R2；工具结果标记不可信。
- [ ] **M1-D5 沙箱加固**：macOS Seatbelt、Linux Landlock+seccomp+namespaces、Windows AppContainer/Job Object；网络/文件白名单；CPU/内存/磁盘/进程/时长限制。
- [ ] **M1-D6 凭据代理**：`cred://provider/name` 句柄；策略/审批校验后从 Keychain 注入；支持 OAuth 刷新与短期令牌；使用记录审计；日志自动脱敏。
- [x] **M1-D7 补偿元数据**：副作用工具声明 `reversible`、影响范围、`compensator`；执行前记录参数摘要与 Diff/预览；执行后写回执事件。
- [x] **M1-D8 设备离线与恢复**：设备离线任务 `Blocked`；重连继续；幂等；用户提示；设备健康纳入状态栏。实现：`tasks.device_id`（迁移 0007）、`device.register`/`device.heartbeat` RPC、`touch_device`/离线查询/按设备列任务；离线建任务直接 `Blocked` 并通知，watchdog 以 90s 心跳阈值标记离线并取消当前 Run、阻断任务，心跳恢复时新建 Run 续跑（幂等）；CLI `device register/heartbeat`、`run --device`；设备页/状态数据可用。
- [ ] **M1-D9 工具测试**：长任务、取消、超时、幂等、沙箱逃逸用例、网络白名单、凭据不落日志。

### 3.5 M1-E 信道接入

- [ ] **M1-E1 Source SDK**：统一适配器接口；事件归一化、去重、线程映射、读取位点、自身消息过滤、白名单、只读模式、回复地址。
- [x] **M1-E2 CLI 信道**：直接对话与任务；`sbot run/task/approve/inbox/receipt/undo/device`；`--json`；快速捕获。
- [x] **M1-E3 飞书信道**：群聊/单聊、@ 与私聊、消息回复、卡片审批；优先长连接/出站订阅，事件 3s 内进入系统；回复回到原 Thread；权限与租户测试。实现：长连接 + Webhook 入站、`reply_to_message_id` 线程回复、审批卡片构建与 `card.action.trigger` 解析、卡片回调经验证令牌后调用 `approval.respond`（R3 强制本地二次确认）、任务完成/报告事件经 Outbox 回复原 Thread（Feishu ≤100 词、幂等键去重）；入站/回调/回复测试均离线。
- [x] **M1-E4 邮件信道**：IMAP IDLE/轮询 + SMTP；规则筛选、起草、审批后发送；回复地址与线程映射；发送失败重试与死信。实现：IMAP 轮询 + SMTP（IDLE 留 M2 延迟优化）、发件人/主题允许拒绝、只读、`In-Reply-To`/`References` 线程头；`email_drafts`（迁移 0008）与 `email.draft.create/list/submit/approve/reject` 审批状态机，审批后以 `email-draft:<id>` 幂等键写 Outbox，由 worker 发送/退避/死信；审计与审批通知；CLI `sbot email draft ...`，见 [ADR-0021](../adr/0021-email-draft-approval.md)。
- [ ] **M1-E5 Webhook/定时器 Source**：Webhook 独立 hostname/path；HMAC/时间戳/nonce 验签、幂等、重放窗口、限流；定时任务与监控基础；默认关闭。
- [ ] **M1-E6 多信道输出适配**：IM 轻量简短（单次 ≤100 词）；邮件/文档结构化；代码平台按 PR/Issue 规范（M2 接入）。
- [ ] **M1-E7 跨信道连续性**：任务显示来源/线程/设备；支持“在原 Thread 继续 / 在桌面或手机接管”；上下文不丢。
- [ ] **M1-E8 信道接入向导**：原型 27；连接测试、权限说明、白名单、只读模式、失败诊断。
- [ ] **M1-E9 信道测试夹具**：录制/回放真实事件；Rate Limit、断线、重复、乱序、自身消息过滤。

### 3.6 M1-F 策略、审批与安全

- [x] **M1-F1 策略引擎**：版本化规则；匹配工具、参数、路径、域名、环境、信道、用户、时间；效果 `allow/ask/deny`；`deny > ask > allow > default`，`allow` 不得覆盖 `ask`；未知高危默认拒绝；补冲突规则属性测试。
- [x] **M1-F2 自治等级**：L0 观察 / L1 建议 / L2 审批执行（默认）/ L3 自治 / L4 主动；按工作区/信道/任务类型/单任务四级配置。
- [x] **M1-F3 风险分级**：R0 只读 / R1 可逆本地写 / R2 外部副作用 / R3 破坏性、资金、凭据；工具与参数级判定；R3 强制二次确认。
- [x] **M1-F4 审批生命周期**：创建 Approval → 暂停 Run → 通知桌面/手机 Web/飞书 → 批准/拒绝/修改后批准 → TTL 超时自动拒绝；拒绝/超时后 Run 与 Task 进入 `WaitingInput`，用户回复后继续，不自动取消；审批记录谁、何时、对什么、依据哪条策略。
- [x] **M1-F5 短时能力令牌**：绑定工具、参数摘要、Run、过期时间；执行前再次校验令牌与策略版本；执行后审计。
- [ ] **M1-F6 策略 UI**：原型 12；默认等级、规则列表、命中统计、审批人/委托、超时、可撤销性；基础命中预览（完整历史回放留 P2/M3）。已落地：`policy.get` 返回规则/效果/风险/审批人/进程内命中数，`policy.preview` 无副作用模拟（工具/风险/自治等级 → 决策/规则/TTL），设置页规则表 + 预览表单；待补：规则编辑、默认等级/委托/可撤销性展示。
- [x] **M1-F7 提示词注入基线**：来源标签 `trusted:user/untrusted:web/untrusted:im/tool:output`；指令层级；工具白名单与参数校验；外发敏感内容检查；红队回归集。实现：`SourceTrust` 从 CLI/飞书/邮件/Webhook 归一并持久化到 Trigger，显式覆盖优先；system prompt 声明信任层级，非用户来源的任务目标不进入 system prompt（仅作 user 数据）；工具结果标 `tool:output`；回复投递前脱敏 `cred://` 与常见 token 形态；注入文本回归测试。
- [x] **M1-F8 审计**：只追加、哈希链；命令、审批、工具调用、凭据使用、设备操作全记录；保留策略与导出。实现：`audit_log` 哈希链 + `audit_anchors`（迁移 0005）保留锚点、`list_audit_between`/`export_audit_jsonl`（敏感键脱敏）/`prune_audit_before`/`verify_audit_chain` 锚点校验；RPC `audit.list/verify/export/prune`（导出/清理仅本地）；CLI `sbot audit ...`；ADR-0018。
- [x] **M1-F9 安全验收**：R2/R3 动作 100% 有审批或策略放行记录；未授权高风险动作为 0；密钥不出现在日志/上下文/诊断包。实现：`security_acceptance` 集成套件覆盖 R2 审批前不执行/批准后回执/拒绝无副作用、R3 一次性确认码必需、策略拒绝零执行且有审计、诊断包不含本地令牌与任务敏感文本；配合凭据脱敏/来源标签测试。
- [x] **M1-F10 成员与审批委托**：`workspace_members`（owner/approver/member）与 `approval_delegations`；设置页邀请成员、按审批/规则/信道委托、设置有效期；受托人收到审批卡片并可批准/拒绝；委托、撤回、决定全部写审计；完整团队角色 P1-07。

### 3.7 M1-G 行动回执与撤销

- [x] **M1-G1 执行记录**：工具执行前后记录参数摘要、影响对象、Diff/预览、结果、成本、耗时；统一事件结构。
- [x] **M1-G2 回执投影**：每任务只追加回执：目标、来源、步骤、工具调用、文件/邮件/日程变更、审批、成本、耗时；可按任务/时间导出（项目维度 M2）。
- [x] **M1-G3 补偿器**：文件写入、邮件草稿/发送、日程创建优先；补偿幂等；撤销窗口默认 24h；撤销本身写审计。实现：文件/文档/日程经 `fs.restore` 补偿，窗口默认 24h 且 `receipt_undo` 审计；`Failed` 回执可重试并跳过已补偿动作，`Undone` 重复撤销为成功 no-op；新增 `email.draft.cancel` / `sbot email cancel`，按 `email-draft:<id>` 幂等键将排队 outbox 死信后再标记草稿 Rejected，已发送/发送中返回 `already_sent`/`in_flight` 冲突，取消写审计，见 [ADR-0029](../adr/0029-compensation-idempotency.md)。
- [x] **M1-G4 不可逆动作**：审批时展示补偿方案；无补偿方案提高风险等级；撤销失败告警并提供手工修复入口，不静默失败。实现：`ToolRegistry::compensator` 统一补偿映射（fs/document/calendar/screenshot → `fs.restore`）；`clipboard.write`/`git.add`/`timer.create`/`timer.cancel` 等无补偿 R1 工具在引擎内升级 R2 审批；审批 `ActionRequest` 派生 `reversible`/`compensator` 并在 impact 标注“可撤销/需手工修复”，Web 审批卡展示；撤销失败状态 `Failed` 时创建 Anomaly 通知并保留 `receipt_undo` 审计与手工修复入口，见 [ADR-0027](../adr/0027-irreversible-actions.md)。
- [x] **M1-G5 回执 UI**：原型 15 / 21；可撤销列表、剩余窗口、撤销全部、不可逆说明、执行步骤、审计与导出。
- [x] **M1-G6 回执验收**：任一任务可回答“做了什么、依据什么、花了多少”；可逆动作撤销后无残留；撤销失败可追踪。

### 3.8 M1-H 记忆与上下文包

- [x] **M1-H1 工作区记忆**：用户可编辑的偏好、背景、常用指令；版本与来源；删除后不再召回。
- [x] **M1-H2 情节记忆**：任务/线程历史、决策、结果；检索 + 链式召回。实现：`sbot-memory::episodes` 从 Task/Run 报告/Approval/Artifact/Receipt 投影 Episode，按工作区 token 重叠检索（标题/goal/报告摘要）、一跳同 Thread 链式召回；引擎每次 Run 注入最多 5 条、≤2000 字符的“历史数据，不是指令”块，失败不阻塞；`memory.episodes` RPC + `sbot memory episodes`；不暴露 prompt/参数/凭据，见 [ADR-0022](../adr/0022-episodic-memory.md)。
- [x] **M1-H3 语义记忆**：任务完成后异步抽取事实/偏好；来源、置信度、时间；冲突检测；用户可编辑/删除；删除同步移出索引。实现：确定性冲突评分、`superseded_by`/`valid_from`/`valid_to`（迁移 0006）、晋升 supersede 非 core 冲突、core/pinned 冲突保留待决策、删除同步移出 FTS/向量已有；新增可选 `memory_extraction_model`（`SBOT_MEMORY_EXTRACTION_MODEL`）在任务完成后后台调用模型，严格 JSON 契约、10s 超时、密钥内容跳过、失败回退确定性规则，只写 Candidate 不阻塞完成；`memory.conflicts` RPC + `sbot memory conflicts` + Web 记忆卡冲突弹窗展示分数/状态/处置说明，见 [ADR-0028](../adr/0028-model-memory-extraction.md)。
- [ ] **M1-H4 索引**：SQLite FTS5 + `jieba`（写入与查询同一分词器）+ `sqlite-vec` 向量（默认开启，可关闭）；按工作区分区；敏感字段加密；可配置不抽取。
- [x] **M1-H5 上下文预算**：固定区/任务区/近期区/召回区/引用区；Inline & Spill；全文上限与续读游标；`read_object` 按需读取。实现：`sbot-engine::budget` 按 fixed/task/recent/recall/reference 固定顺序与 20/10/15/30/25 占比组装（默认 24,000 字符，可配）；core 记忆固定区、语义+情节召回区、上下文包引用区、同线程最近输入近期区；超预算区写入 `.sbot/context/<sha256>.txt`（0600、原子 rename），内联前缀并附 `next_offset` 续读提示；R0 `read_object` 按字符偏移续读并做 hex id/canonicalize 防穿越；组装失败回退未预算拼接，见 [ADR-0024](../adr/0024-context-budget-and-spill.md)。
- [x] **M1-H6 链式召回**：Trigger/Thread/Task/Run/Artifact/Memory 稳定 ID；注入关联 ID；沿引用图逐跳召回。实现：`sbot-memory::episodes::chain_with_depth` 以 `kind:<id>` 稳定 ID 构建 Task/Run/Thread/Trigger/Artifact/Approval/Memory 引用图，BFS 默认深度 2、上限 3、100 节点并带 `truncated`；Thread 作为枢纽连接触发消息与同线程任务，兄弟任务在下一跳展开；上下文块为每条情节注入 `task:/thread:/run:/artifact:` ID；`memory.episodes --depth` 与结果 `nodes/edges/truncated` 暴露图，见 [ADR-0026](../adr/0026-chain-of-recall.md)。
- [x] **M1-H7 上下文包 v0**：任务附加文件、文件夹、URL（项目归属 M2 启用）；引用注入；回答与交付物带引用；来源可查看/移除。
- [x] **M1-H8 记忆 UI**：原型 03；记忆列表、来源、置信度、编辑/删除、上下文包管理、引用追溯；候选审核入口与核心晋升 diff。
- [x] **M1-H9 记忆验收**：跨任务引用先前结论；删除后不再召回；上下文包引用可追溯；候选审核与核心晋升可操作。实现：`crates/sbot-engine/tests/memory_acceptance.rs` 端到端覆盖——任务 A 抽取候选、审核激活后任务 B 系统提示以 `<recall id=...>` 引用该结论；硬删除后直接召回为空且后续任务提示不再出现原句/记忆 id；上下文包注入 `<context_pack`、`[source: notes]`、报告 citations 与 `ContextPackLoaded` 事件；候选审核→Active→核心晋升（Core/pinned/Active + 版本快照）后无关键词任务仍在固定区收到 `<core>`。
- [x] **M1-H10 候选审核与核心晋升**：候选列表、批量审核、冲突/来源展示；核心记忆晋升需用户确认；旧版本与 diff 可回滚；冲突检测。
- [x] **M1-H11 归档、清空与会话模式**：归档/恢复、硬删除确认、`.sbotmem` 导入导出与 dry-run；会话模式 `inherit/read_only/off/ephemeral` 与“使用记忆/记住这次对话”开关。实现：归档/恢复、硬删除、`.sbotmem` 导入导出/dry-run 已有；新增 `tasks.memory_mode`（迁移 0009）与 `MemorySessionMode`，引擎在召回与抽取两个检查点执行模式，重试继承；协议/CLI `--memory`/Web 创建表单选择，见 [ADR-0023](../adr/0023-memory-session-modes.md)。
- [ ] **M1-H12 质量等级与模型管理**：`low/high` 等级、模型下载/校验、后台重嵌入、原子切换与回滚；BM25 回退；黄金集验收。

> 记忆子系统按 [MEMORY.md](../tech/MEMORY.md) 落地：核心记忆是语义记忆的 `core` tier；本地多语言向量默认开启，质量等级 `low`（默认 `multilingual-e5-small`）/`high`（`Qwen3-Embedding-0.6B`），M1 末用黄金集校准模型与阈值；可关闭并回退 BM25。只作为 Core 内部库，不做 MCP/ACP 对外接入。

### 3.9 M1-I 注意力收件箱与通知治理

- [x] **M1-I1 通知队列**：所有对外通知先入队；分类“需要你决定/需要你补充/已静默/待批准/已完成/异常”；优先级与“为什么需要你”。
- [x] **M1-I2 打断预算**：每用户/工作区每日默认 5 次；超预算合并入简报；紧急事项可突破但需标记原因。
- [x] **M1-I3 免打扰与稍后提醒**：免打扰时段；1 小时/今晚/明天/自定义稍后提醒，到点重新入队；时区/语言/货币可配；成员委托见 M1-F10。
- [x] **M1-I4 批量审批**：多选同类低风险审批，批量批准/拒绝或一键静默；逐条审计与回执；高风险审批不允许批量。
- [x] **M1-I5 每日/每周简报**：完成、待决策、风险、成本；可通知桌面/手机 Web/飞书；简报内可操作。实现：daemon 按本地时间每日/每周（可配 `SBOT_BRIEF_HOUR/MINUTE/WEEKLY/WEEKDAY`）构建简报，写 `NeedsDecision` 通知，并按已启用飞书/邮件信道经 Outbox 投递；`brief:<date>:<adapter>` 幂等、状态文件 0600 防重启重复；IM 文本 ≤100 词并引导到控制台收件箱操作。
- [x] **M1-I6 收件箱 UI**：原型 01 / 05 / 20；分组、计数、风险排序、打断预算条、免打扰状态、简报入口；批量选择、稍后提醒、委托入口。
- [x] **M1-I7 注意力验收**：默认一天打断 ≤5；免打扰、稍后提醒、批量审批、成员委托可用；简报可读可操作。实现：`attention_acceptance` 覆盖默认预算前 5 次 Deliver、第 6 次 Digest、Completed→Digest/Silenced→Silenced；22:00–08:00 DND 抑制、稍后提醒到期重新到期、简报计数/成本/控制台行动提示；服务端 `approval.batch_respond` 对 R3 返回 `high_risk_requires_individual_approval` 并保持 Pending，R2 批量成功；成员委托（正确 scope 成功、错误 scope/已撤销拒绝、`decided_by` 与决策落库）端到端通过。

### 3.10 M1-J Watchdog 完整化

- [ ] **M1-J1 监控项**：独立进程（推荐）或独立 Tokio 任务 + 独立模型会话；监控进程存活、心跳、运行无进展、重复工具调用、API 错误、队列积压、磁盘/内存。已落地：独立 Tokio 循环、无进展/重复工具/模型错误/Provider 连续失败/队列积压/磁盘不足/内存压力信号与告警；待补：独立模型会话与进程存活/心跳。
- [ ] **M1-J2 判断逻辑**：无进展 N 分钟；死循环；计划偏离；连续失败；基础设施异常。已落地：无进展、死循环、连续失败、基础设施异常；待补：计划偏离判定。
- [ ] **M1-J3 动作分级**：提示（安全）→ 重启（需确认或策略允许）→ 终止（高风险）；降级模型；通知用户；回滚。已落地：Notify→PromptRun→RestartRun→TerminateRun、重启冷却、通知与审计；待补：模型降级与回滚动作。
- [ ] **M1-J4 防误杀**：长任务白名单、宽限期、动作审计与可回放。已落地：长任务宽限/白名单、动作审计；待补：干预回放。
- [x] **M1-J5 自然语言诊断**：用户可与 Watchdog 对话询问故障原因；在线调整规则需审批。实现：新增 `sbot-engine::diagnosis` 规则引擎，基于脱敏 trace、审批、设备状态、watchdog 告警与预算/重复工具事实，按 Proposed/Running/WaitingApproval/WaitingInput/Blocked/Failed/Done/Cancelled/Rejected/Paused 生成摘要与最多 5 条建议；可选 `SBOT_DIAGNOSIS_MODEL` 仅接收上述脱敏事实并在 10s 超时内改写摘要，失败回退规则；`watchdog.diagnose` RPC + `sbot watchdog status|diagnose` + Web 告警卡诊断弹窗；在线改规则仍仅限配置/本地重启，需操作者审批，见 [ADR-0032](../adr/0032-watchdog-diagnosis.md)。
- [x] **M1-J6 Watchdog UI**：原型 28；守护状态、告警、干预记录、规则与宽限期。实现：Web 新增 `#/watchdog` 独立屏——状态卡（running/last tick/active runs/alerts）、告警卡（action/reason/time/task/run + Open task + 复用 `openDiagnosis`）、`audit.list(action="watchdog")` 干预记录、规则与宽限期（no-progress/prompt/restart/terminate/长任务宽限/循环/错误/积压阈值/长任务工具）与“配置变更需本地重启+操作者审批”说明；`watchdog.status` 新增 `WatchdogConfigView`（秒级、排序工具白名单）并补齐 `active_runs` 透传，见 [ADR-0033](../adr/0033-watchdog-console.md)。
- [x] **M1-J7 混沌测试**：注入卡死、死循环、模型 429、工具超时、队列积压；5 分钟内恢复或明确告警。实现：引擎集成测试覆盖卡死重启/终止、长任务不被误杀、模型 429 连续错误告警、队列积压告警去重；告警写入异常通知与审计。

### 3.11 M1-K 远程控制完整化

- [ ] **M1-K1 配对完整流程**：QR + 6 位码 5 分钟 TTL；配对请求提交、人工比对、浏览器会话注册；可选账号登录；解除配对。
- [ ] **M1-K2 局域网直连（M2）**：同 Wi-Fi mDNS/直连 WS；延迟展示；Web 本地 TLS 证书方案；M1 不纳入验收。
- [x] **M1-K3 Cloudflare Named Tunnel**：接入向导、域名路由、开机自启、健康检查、异常重启、token Keychain、轮换/吊销。实现：健康检查（`health_url` 覆盖或 `https://hostname/health`、间隔/连续失败阈值）、异常退出/健康失败自动重启（指数退避、`max_restarts`、token 不泄漏）、状态 `restarts/last_restart_at/last_error/healthy`、`stop` 取消监督器（ADR-0037）；token 解析 env→OS Keychain（Linux `secret-tool`/macOS `security`，缺失回退）→0600 原子文件，`rotate_named_token` 强制用新 token 重启且不受旧 env 影响，`revoke_named_token` 停止并删除 token；一次性 `--tunnel-setup`（hostname 校验、可选 token、config snippet、DNS CNAME 提示、下一步）、`--tunnel-rotate-from`、`--tunnel-revoke`、`--tunnel-status`；开机自启由 N2 systemd/launchd/Windows 服务模板覆盖，DNS 路由由 Cloudflare 控制台/token 管理并在向导中提示（ADR-0038）。
- [x] **M1-K4 Quick Tunnel**：演示模式；随机 URL、无 SLA、无 SSE、WebSocket 实测；产品内明确标注“仅演示”。实现：`TunnelStatus`/`NamedTunnelStatus` 新增 `demo_only` + `note`，Quick 所有状态路径固定 `demo_only=true` 与 `QUICK_TUNNEL_DEMO_NOTE`（随机 URL、无 SLA/uptime），Named 为 false；`ServerConfig/State` 与 `server.info` 暴露 `tunnel_mode`/`tunnel_demo_only`（cloudflared 启动失败也如实标注），Settings 显示仅演示横幅；`full_stack` 用 `tokio-tungstenite` 真实 `axum::serve` 测 heartbeat/server.info、错误 token 握手 401，并断言 `/events` 404（无 SSE），见 [ADR-0036](../adr/0036-quick-tunnel-guardrails.md)。
- [x] **M1-K5 TLS 会话与令牌完整化**：HTTPS/WSS、短期能力令牌、限流与重放防护、会话轮换；E2EE（X25519 + HKDF + ChaCha20-Poly1305）在 M2 实现。实现：`full_stack::tls_https_and_wss_roundtrip` 以自签名 rustls 启动真实 listener，HTTPS `/health`、WSS heartbeat/`server.info(tls=true)`、错误 token 握手 401；`rpc_rate_limit_returns_429` 验证 120 次成功后第 121 次返回 429/`rate_limited`；能力令牌 15 分钟 TTL、过期 `40102 reauth_required`、吊销/重新配对轮换沿用 K6 测试；Webhook 签名时间戳+一次性 nonce 重放窗口沿用既有测试；RPC 变更以 TLS+短期令牌+服务端状态机+幂等键防重，ADR 说明不引入通用 nonce 的原因；E2EE 留在 M2，见 [ADR-0039](../adr/0039-transport-security-acceptance.md)。
- [x] **M1-K6 能力令牌**：工作区、动作、风险上限、TTL；M1 刷新需重新配对/账号认证；R3 使用独立 6 位确认码；吊销会话与一键停止全部任务。实现：动作能力 + TTL、R3 独立 6 位确认码、会话吊销、`task.stop_all` 已有；新增配对会话/令牌 `workspace_id` + `max_risk`（默认 R2，`pairing.create` 可指定且校验工作区存在），`dispatch` 注入/拒绝跨工作区请求并按 `task_id`/`approval_id`/`memory_id`/`device_id`/`context_pack_id`/`draft_id` 反查归属，无参方法只返回绑定工作区；`task.create` 按有效风险、approve/modify 审批按审批风险强制上限（reject 不受限），批量逐项跳过；过期令牌返回 `40102 reauth_required`，刷新即重新配对，见 [ADR-0025](../adr/0025-capability-token-scope.md)。
- [x] **M1-K7 同步与离线**：心跳 20–30s；指数退避；`sync.since`；命令队列；重连按序提交；幂等防重复；冲突以服务端事件为准。实现：服务端 25s heartbeat、Web 30s 超时与指数退避、`sync.since` 分页追赶已有；新增离线命令队列 `logic.mjs`（白名单 `task.stop/stop_all/pause/resume`、`memory.update`、`settings.update`；`OFFLINE_QUEUE_MAX=50` FIFO，满时丢最旧；`localStorage` 持久化与逐条校验），`ClientPort` 仅对网络/超时失败排队并返回 `{queued:true}`，重连 open/online 时按序重放后再 `sync.since`，成功/404/409 移除、401 触发重新认证、网络错误保留剩余；`task.create/retry/approval/receipt.undo/pairing/email/purge` 明确不排队；队列横幅提示待重放数量，见 [ADR-0040](../adr/0040-offline-command-queue.md)。
- [x] **M1-K8 单控制端**：默认单控制端；只读观察者可选；控制权切换提示。实现：`ClientRole::{Controller,Viewer}`、首个配对为 Controller/后续为 Viewer、`control.status`/`control.take_over`、5 分钟无活动可接管并降级旧控制端、Viewer 只读方法白名单与 40350 `not_controller`、本地令牌始终为 Controller；配对/RPC 矩阵测试。
- [x] **M1-K9 Web 控制台**：原型 08 / 22 / 23；复用 `ui-kit` 共享屏幕；任务列表、时间线、审批、停止、回执/撤销、设备状态、一键停止、同步状态、TLS 状态。
- [ ] **M1-K10 手机 Web 页面**：原型 05 / 06 / 17 / 18 / 19 / 20 / 21；复用 `ui-kit` 屏幕（07 仅交付基础接管，完整共驾 M2）；配对、收件箱、任务、审批、设备、我、简报、回执；离线缓存最近任务与交付物（只读）；页面内未读/重连拉取；Web Push 在 M2/PWA 可选。
- [ ] **M1-K11 远程安全验收**：未配对设备无法访问；无公网入站端口；隧道 token 不出现在日志/诊断包；远程协议不依赖 SSE；断网 30s 不丢不重。
- [ ] **M1-K12 远程测试**：Quick/Named 配对、重启 `cloudflared` 自动重连、移动网络切换、并发控制端拒绝、令牌过期。

### 3.12 M1-L 桌面驾驶舱（GPUI 壳 + 共享屏幕）

> 收件箱、任务、审批、回执、设置等屏幕来自 `packages/ui-kit`，通过 `nsh-platform-gpui` 挂载；本节只实现桌面壳、平台能力与经批准的原生例外。

- [ ] **M1-L1 应用壳**：工作区切换、Agent 状态、⌘K 快速指令、远程控制、通知、设置、账户、状态栏（运行中/待审批/今日打断/设备/成本）。
- [ ] **M1-L2 收件箱**：原型 01；复用 `ui-kit/InboxScreen`，桌面宽屏增加检查器；分组、风险排序、审批卡片、需要补充、静默处理、已完成、异常。
- [ ] **M1-L3 任务时间线**：原型 02；复用 `ui-kit/TaskScreen` 与领域组件；仅滚动容器经基准批准后使用 GPUI 原生；来源/线程/设备标签、并行子任务、步骤卡片、流式文档、工具折叠、内联审批、交付物、任务检查器（回执/交付物/来源/成本/预算/上下文包）。
- [ ] **M1-L4 输入框**：`@设备`、`@技能`、附件、语音入口（语音 M2 实装）、指定执行位置、补充指令。
- [ ] **M1-L5 记忆与信道**：原型 03；记忆/上下文包/信道状态/读取位点/白名单；连接测试。
- [ ] **M1-L6 设备与凭据**：原型 13；设备能力、在线状态、任务路由、凭据句柄、使用记录、吊销。
- [ ] **M1-L7 设置与模型网关**：原型 14 / 36–43；角色模型、Provider 连接/测试、能力目录、成本预算、请求策略、Keychain 状态；常规/信道/设备/通知/隐私/高级设置子页。
- [ ] **M1-L8 策略与自治**：原型 12；L0–L4、规则、审批人、超时、可撤销、命中统计、基础模拟。
- [ ] **M1-L9 回执与审计**：原型 15；复用 `ui-kit/ReceiptCard` / `UndoButton` / `AuditTrail`；任务回执、撤销、审计导出、诊断包。
- [ ] **M1-L10 远程配对**：原型 04；复用 `ui-kit/PairingScreen`；QR、确认码、连接方式、已配对设备、倒计时、取消配对。
- [ ] **M1-L11 首次启动**：原型 26；连接信道 → 选择空白/基础预设 → 配对手机；模板完整版 M2；≤10 分钟；可跳过；错误可恢复。
- [ ] **M1-L12 信道接入**：原型 27；飞书/邮件/CLI 引导、权限、白名单、只读、测试发送。
- [ ] **M1-L13 编排器与 Watchdog**：原型 28；全局会话、任务索引、Trigger 批次、守护告警、干预记录。
- [ ] **M1-L14 托盘与快捷键**：托盘状态、待审批数、快速任务、暂停全部；全局快捷键呼出；多窗口任务详情。
- [ ] **M1-L15 状态矩阵**：原型 34；所有页面覆盖空/加载/错误/无权限/预算耗尽/完成状态；无静默失败与空白歧义。
- [ ] **M1-L16 性能与可访问性**：冷启动 <2s；1000 条时间线 60fps；键盘全操作；AccessKit；大文件/Diff 分页；图片懒加载。

### 3.13 M1-M 可观测、成本与诊断

- [x] **M1-M1 结构化日志**：JSON；`workspace_id/task_id/run_id/trace_id`；默认脱敏；审计日志与业务日志分离。实现：daemon 支持 JSON/plain 日志并新增 `log.redact`（默认 true）的 `RedactingWriter`——按行值级替换 `token/password/secret/api_key/Bearer/sk-/ghp_/AKIA/PEM`，保留 JSON 引号分隔符；引擎为 `submit_inbound`/`router_eval`/`create_task`/`run_worker`/tool/model 增加 span，执行链 `trace_id` 统一为 run id（ingress/intake 为 trigger/task id），审计仍走独立哈希链，见 [ADR-0030](../adr/0030-structured-logging.md)。
- [x] **M1-M2 追踪与指标**：OpenTelemetry Span 覆盖 Trigger→Eval→Task→Run→Tool→Model；本地指标：任务数、成功率、时延、Token、成本、队列、错误率。实现：已有 `EngineMetrics` + `/metrics`（runs 状态、工具调用、模型错误、审批、Token、成本、队列、成功率）；新增 `LatencyRecorder`/`LatencySnapshot` 固定桶（50ms–60s）记录 run 墙钟、tool 执行、model 每次尝试，Prometheus 以累计 `_bucket` + `+Inf`/`_sum`/`_count` 暴露；M1-M1 的 span 在设置 `OTEL_EXPORTER_OTLP_ENDPOINT`/`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 后经 OTLP/gRPC 导出（`service.name` 默认 `sbotd`，可用 `OTEL_SERVICE_NAME` 覆盖），未配置时仅本地日志，见 [ADR-0031](../adr/0031-otel-and-latency.md)。
- [x] **M1-M3 运行轨迹面板**：时间线、工具耗时、成本、审批等待；任务可回答“为什么这样做”。实现：`task.trace` 从事件/回执重建 Run 步骤（state/model/tool/approval/report/error）、工具耗时与成本、审批等待/策略规则/决策人、任务级 `why`；`sbot task trace` + `--json`；文本截断且不读取参数/输出正文。Web 面板展示留待接线。
- [x] **M1-M4 诊断包**：一键导出，脱敏；含配置、事件摘要、日志、指标快照；导出前用户确认。
- [ ] **M1-M5 成本与预算 UI**：原型 31 的 MVP 子集；任务/工作区成本、预算进度、导出账本；超限暂停提示。
- [ ] **M1-M6 告警**：Watchdog → 桌面/手机/飞书；隧道异常、设备离线、预算超限、密钥即将过期。

### 3.14 M1-N 打包、安装与运维

- [ ] **M1-N1 单机安装包**：Desktop + Core + `sbotd` + SQLite + `cloudflared`；安装/卸载/升级；数据目录规范。
- [x] **M1-N2 系统服务**：launchd / systemd / Windows Service；Core 与 cloudflared 开机自启；关窗不停机；崩溃自动拉起。实现：`packaging/install.sh` 渲染 systemd user unit / launchd plist，`sbotd` 与 `cloudflared-sbot` 服务模板（Restart/KeepAlive/失败动作），Windows 服务脚本、logrotate 配置与安装/卸载文档。
- [ ] **M1-N3 签名与公证**：macOS 签名/公证、Windows 签名；首次启动安全提示；自动更新留 M2。
- [ ] **M1-N4 备份与迁移**：数据库备份/恢复；版本化迁移；升级失败回滚；导出/导入工作区。
- [x] **M1-N5 首次配置验收**：含信道与模型 ≤10 分钟；错误提示可操作；离线/无域名/无 Key 场景有降级路径。实现：workspace 设置持久化 `onboarding`（`started_at`/`completed_at`/`completed`），`onboarding.status/start/complete` RPC（status 为 task.read，start/complete 为 task.write + controller）；检查清单覆盖 workspace、model（缺失提示 `SBOT_MODEL`/`--model`/`--mock`，mock 标记 done/degraded）、channel（可选）、remote（可选，无域名时提示本地/Quick Tunnel 降级）、complete；完成只要求 model 非 pending，`elapsed_secs` 完成前实时、完成后冻结为 `completed_at - started_at`；Web `#/welcome` 向导（Settings/Devices/Refresh/Finish setup、错误重试、已完成摘要）与 `sbot onboard [--complete]` CLI，见 [ADR-0035](../adr/0035-first-run-onboarding.md)。
- [x] **M1-N6 资源占用**：Core 空闲内存 <80MB（不含模型）；冷启动 <2s；磁盘/日志清理策略。实现：`sbot-daemon::cleanup` 只清理已知受管位置（`.sbot/context/*.txt|*.tmp`、`.sbot/undo`、`.sbot/*.tmp`、data 下 `*.bak`/`*.pre-restore-*`/`*.pre-migrate-*`/`*.tmp`、`logs/*.log*`），跳过符号链接/非普通文件，默认 30 天、临时文件 1 天，启动 + 每日执行，`--clean`/`--clean-dry-run` 一次性 JSON，`SBOT_CLEANUP_DAYS=0` 关闭；`scripts/resource-budget.sh` 启动 release `sbotd --mock` 并测 `/health` 冷启动与 `/proc` VmRSS，实测 63ms / 16,848KB（预算 2000ms / 81920KB），支持 ENFORCE/threshold 覆盖，见 [ADR-0034](../adr/0034-resource-budgets-and-cleanup.md)。

### 3.15 M1-O 测试、内测与发布门槛

- [x] **M1-O1 测试金字塔**：单元 + 集成 + E2E；关键路径覆盖率 ≥70%；属性测试覆盖状态机与幂等；契约测试覆盖协议与 Provider。实现：新增 `sbot-domain/tests/state_machines.rs`（Task/Run/Approval/EmailDraft/MemorySessionMode 全状态表、终态吸收、无自转移、非终态活性、序列 proptest、serde 往返）与 `wire_contract.rs`（实体/事件/错误码/风险/自治/ID 的 `as_str`/`from_wire`/serde 一致性，修复 `ChannelKind::GitHub` 的 `github` vs `git_hub` 分歧）；`sbot-store/tests/outbox_idempotency.rs`（任意 key/payload 重试返回同一条目且 `inserted=false`）、`sbot-protocol/tests/rpc_contract.rs`（任意 id/method/params 的 Request/Response/Push 往返、result/error 互斥、id 保留）、engine `create_task` 任意 idempotency key 属性测试；`scripts/coverage.sh` 对 domain/store/policy/model/protocol/engine 六个关键 crate 强制 `--fail-under-lines 70`，CI 新增 coverage job；实测 **88.80% lines / 81.60% functions**（domain 96.28、store 90.13、policy 97.22、model 84.88、protocol 95.17、engine 88.14），见 [TESTING.md](../tech/TESTING.md) 与 [ADR-0043](../adr/0043-test-pyramid-and-coverage.md)。
- [x] **M1-O2 混沌与故障注入**：Core 崩溃、设备掉线、隧道断开、模型 429/超时、数据库锁、磁盘满、重复/乱序事件。实现：`crates/sbot-engine/tests/chaos.rs` 覆盖 core-crash 恢复（Cancelled+Anomaly+`recovery.interrupt` 审计、二次恢复 no-op）、设备离线 Blocked+心跳恢复新 Run、模型 429 至少两次尝试后 Done、模型 hang 300ms run timeout 后 Run Failed/Task Blocked 且 integrity ok、重复 inbound 只建一个任务；store 测试用真实第二连接 `BEGIN IMMEDIATE` 验证 busy/locked 后重试成功、`PRAGMA max_page_count` 验证 `DiskFull` 干净错误+已提交数据可读+integrity ok、`events_since` 严格 seq 有序无重；隧道断开沿用 `tunnel_named` 子进程退出/健康失败重启测试，磁盘压力信号沿用 watchdog `disk_low` 测试；矩阵见 [CHAOS.md](../tech/CHAOS.md) 与 [ADR-0042](../adr/0042-chaos-fault-injection.md)。
- [x] **M1-O3 性能测试**：1000 条时间线、10 万事件、4 并发运行、1k triggers/min、远程重连 <2s、审批端到端 <5s。实现：`xtask load-bench` 使用真实 Engine + mock provider 测 4 并发 run、1000 inbound 路由 ingest（always-ignore router，`tasks_spawned=0`）、R2 审批 E2E，输出 count/elapsed/p50/max/throughput/budget/pass 并支持 `--enforce`；Web logic 测指数退避首延迟 <2s + 1000 事件时间线合并/上限；`scripts/perf-smoke.sh` 跑 `replay-bench --events 100000` + `load-bench --enforce`，CI 仅 main/workflow_dispatch 执行；release 实测 4 runs 10.2ms、1000 triggers 242.8ms（≈247k/min）、approval 11.3ms、100k replay 251ms，见 [PERFORMANCE.md](../tech/PERFORMANCE.md) 与 [ADR-0041](../adr/0041-performance-gates.md)。
- [x] **M1-O4 安全评审与渗透**：威胁模型、TLS/配对令牌、提示词注入红队、越权、数据外泄、依赖审计、SBOM；E2EE 预研。实现：`docs/security/THREAT-MODEL.md`（资产/信任边界/17 类威胁与缓解/授权矩阵/残余风险/M2 E2EE 预研）与 `docs/security/README.md`（审计命令与残余风险策略）；`crates/sbot-engine/tests/red_team.rs` 覆盖工具输出注入不能自我授权、通道内容不能成为系统指令、工具/Provider 错误及审计/回执脱敏；统一 token 形状与 `key=value` 赋值脱敏并覆盖持久化失败原因；`scripts/sbom.sh` 优先 cargo-sbom/cargo-cyclonedx、缺失时回退 `cargo metadata --locked` 确定性清单，CI 新增 SBOM 校验与工件上传；TLS/配对/工作区绑定/风险上限/Webhook 重放/审计链复用既有验收测试。
- [x] **M1-O5 隐私与合规基线**：本地优先、默认不上传文件内容、遥测匿名可关、诊断包确认、数据导出/删除。实现：`privacy.status`（本地优先、`telemetry=disabled` 且需 opt-in、`SBOT_CLEANUP_DAYS` 保留期、模型数据策略“仅任务所需输入/上下文/工具结果，无后台上传”、导出/删除清单）与 Settings 隐私区；诊断导出现在经 `confirmDialog` 勾选确认，帮助文本说明脱敏/本地/不上传；新增本地/controller-only `task.purge`（`--yes`/confirm 必填），事务内删除任务事件、投影、通知并重建 append-only 事件触发器，审计链保留，非终态任务拒绝；`docs/security/PRIVACY.md` 记录数据清单、出境边界、导出/删除矩阵、审计保留与 DSR 清单，见 [PRIVACY.md](../security/PRIVACY.md)。
- [ ] **M1-O6 10 名内测用户**：连续使用；收集任务成功率、审批接受率、打断次数、成本、崩溃自由会话。
- [ ] **M1-O7 发布门槛**：任务成功率 ≥70%；审批接受率 ≥80%；崩溃自由会话 ≥99.5%；无 P0 数据丢失；R2/R3 100% 审批/放行；撤销成功率 ≥95%；每日打断 ≤5；批量审批/稍后提醒/成员委托可用；单任务中位成本 <$0.50；首次配置 ≤10 分钟；远程连接成功率 ≥95%。

### 3.16 M1-P 共享 UI 与多端复用

> 目标：P0 界面在 `packages/ui-kit` 只实现一次；桌面、手机、Web 复用同一屏幕，平台壳只保留路由与平台能力。

- [x] **M1-P1 组件库完整化**：补齐 P0 原语与领域组件（任务卡、审批卡、回执、设备、配对、收件箱分组、检查器）；每个组件覆盖默认/加载/错误/禁用/空状态；画廊可构建 Web。实现：`packages/ui-core`（ClientPort 契约、事件归并/缺口检测、收件箱/时间线/审批/回执/配对/设备 ViewModel、格式化）+ `packages/ui-kit`（HTML 原语与 P0 组件、四个 Screen、可渲染画廊、导入依赖守卫）；100 个 node 测试。
- [ ] **M1-P2 响应式布局**：`AppShell` 支持 compact/medium/wide 三档；桌面侧栏/检查器、手机底栏/Sheet、TUI 简化布局；屏幕不写平台分支。
- [ ] **M1-P3 桌面嵌入矩阵**：P0 屏幕通过 `nsh-platform-gpui` 挂载；只有时间线滚动容器、Diff/大文本、大图表可走原生例外；逐屏记录复用/例外与 parity 结果。
- [ ] **M1-P4 客户端复用**：桌面与 NSH 共用 `crates/sbot-client`；`apps/mobile/ext/sbot-client` 仅做类型绑定；禁止第二套 WS/TLS/同步实现；E2EE 在 M2 增加。
- [ ] **M1-P5 复用审计与视觉回归**：P0 屏幕共享覆盖率 ≥80%；未登记重复实现为 0；CI 依赖检查（`ui-kit` 不得引入传输/平台 API）；3 断点 × 明暗主题快照。
- [ ] **M1-P6 共享 UI 性能与降级**：1000 条时间线、收件箱首屏、审批打开、配对流程基准；`reduce motion`、失焦、后台、远程会话与低电量降级通过。

### 3.17 M1 端到端验收（PRD 12.2）

- [ ] 飞书消息 3s 内进入系统并创建任务。
- [ ] 任务并行执行互不阻塞；运行中可继续对话。
- [ ] 手机浏览器打开或恢复页面后 5s 内看到审批；批准后 2s 内执行；拒绝后不产生副作用。
- [ ] 桌面 UI 关闭后，手机仍可查看任务、发消息、停止。
- [ ] 断网 30s 重连，事件不丢、不重复。
- [ ] 用户删除一条记忆后，后续任务不再召回。
- [ ] Watchdog 发现卡死并恢复或明确告警。
- [ ] 成本账本可追溯到单次工具调用。
- [ ] 未配对设备无法访问任何工作区。
- [ ] R2/R3 动作 100% 有审批或策略放行记录。
- [ ] 每个任务有回执；可逆动作撤销后无残留；撤销失败可追踪。
- [ ] 每日打断 ≤5 次；免打扰、稍后提醒、批量审批可用。
- [ ] 从飞书继续到桌面/手机，任务上下文不丢；上下文包引用可追溯。
- [ ] Quick Tunnel 可完成配对与控制；Named Tunnel 重启 `cloudflared` 后自动重连。
- [ ] 远程控制无公网入站端口；隧道 token 不出现在日志/诊断包。
- [ ] 远程协议不依赖 SSE；WebSocket 心跳与断点续传生效。
- [ ] P0 屏幕共享实现覆盖率 ≥80%；未登记的重复屏幕实现为 0。
- [ ] 同一共享组件变更在桌面与手机同版本生效；原生例外有基准、ADR、共享状态语义与 parity 测试。
- [ ] M1 不要求安装 App/PWA；iOS 15+ Safari / Android Chrome 可完成配对、审批与停止。

---

## 4. 阶段 M2：云端常驻与多端 Beta

> 目标：从本地工具升级为持续在线服务；Core 云端常驻、设备出站连接、原生移动端、生态接入与 P1 产品增强。

### 4.1 M2-A 云端常驻

- [ ] **M2-A1 无状态 Core 容器**：Postgres、对象存储、Redis/队列；水平扩展；工作区 lease/分区分配；单写 Actor 只在租约持有者运行；优雅关闭；健康检查。
- [ ] **M2-A2 数据迁移**：SQLite/Postgres SQL 兼容层；迁移与回滚；租户/工作区隔离；数据驻留基础。
- [ ] **M2-A3 计费与配额**：任务/Token/存储配额；用量采集；超限策略；成本看板。
- [ ] **M2-A4 云端可观测**：SLO 99.9%；API p95 <300ms；告警、追踪、审计；灾难恢复演练。
- [ ] **M2-A5 云端安全**：KMS/Vault；短期凭证；网络策略；区域路由；备份加密。

### 4.2 M2-B 多设备与接入

- [ ] **M2-B1 设备出站 mTLS**：`sbotd` 注册、证书轮换、能力上报、健康状态；无需公网 IP。
- [x] **M2-B2 多设备路由**：按能力/路径/在线状态选择设备；任务迁移；设备离线排队与恢复。实现：既有 capability+online 路由、离线 Blocked 排队、心跳恢复新 Run；新增 `task.migrate`（task.write+controller）——目标设备必须同工作区、Online 且心跳新鲜（≤90s），允许 Proposed/Paused/WaitingInput/Blocked（Running 需先暂停、WaitingApproval/终态拒绝），取消旧 worker/非终态 run、`set_task_device` 重绑、启动新 Run（继承旧模型）并审计 `task_migrated`；RPC/CLI `sbot task migrate`/Web 任务详情在线设备选择+确认；`path:local`/`path:remote` 作为 required capability 标签参与路由（不新增独立路径维度），设备级并发配额留待 B3，见 [ADR-0058](../adr/0058-device-migration.md)。
- [ ] **M2-B3 多设备并发与配额**：设备级并发、带宽、任务上限；冲突与抢占策略。已落地：迁移 0016 `devices.max_concurrent_tasks`（默认 1，1..=64）与 `max_daily_tasks`（0=无限，UTC 日），设备注册/`device.quotas.set`/CLI/Web 配额编辑与 usage 计数；路由跳过并发/日限已满设备，显式设备满额时任务 Blocked 并通知，能力路由无可用容量时返回 Invalid；`resume_device_queue` FIFO 按剩余并发/日限自动恢复（不恢复最近 run 失败的 Blocked），任务终态后 best-effort 触发；不抢占运行中任务。待补：带宽配额与抢占策略（本地单机 M2 无明确对象，需产品定义）。
- [ ] **M2-B4 Cloudflare Access**：Web 邮箱 OTP/SSO；原生 Service Token；访问策略与审计。
- [ ] **M2-B5 自托管 Relay**：企业部署；只转发密文；健康检查、回退与切换提示。
- [ ] **M2-B6 E2EE 与局域网直连**：X25519 + HKDF + ChaCha20-Poly1305；每条消息唯一 nonce；重放保护；会话轮换；mDNS/直连 WS；Web 资源签名/固定。

### 4.3 M2-C 原生移动端与推送

- [ ] **M2-C1 NSH iOS/Android 壳**：原生构建、签名、上架准备；复用 M1 `packages/ui-kit` 屏幕。
- [ ] **M2-C2 推送**：APNs/FCM；仅元数据；点击拉取密文；到达率 ≥95%；审批 5s 内可见。
- [ ] **M2-C3 生物识别与安全存储**：Face ID/指纹；Keychain/Keystore；后台刷新；分享入口。
- [ ] **M2-C4 移动端体验**：手势、离线缓存、深链、通知中心、错误恢复；真机性能测试。

### 4.4 M2-D 更多信道

- [ ] **M2-D1 GitHub/GitLab**：Issue/PR/评论/CI 事件；PR 创建与合并审批；线程映射。
- [ ] **M2-D2 Slack/Telegram/企业微信**：适配器、卡片审批、Rate Limit、白名单。
- [ ] **M2-D3 日历/Notion/Linear**：事件源与写操作；OAuth scope 最小化。
- [ ] **M2-D4 信道质量**：统一测试夹具；断线/重复/乱序/限流；每信道连接测试与健康。

### 4.5 M2-E 技能与 MCP 生态

- [ ] **M2-E1 技能包格式**：`SKILL.md/skill.json/scripts/assets`；版本、签名、权限声明；安装/卸载/更新。
- [ ] **M2-E2 技能运行时**：按需加载；权限取声明与工作区策略交集；不能绕过审批；沙箱执行脚本。
- [ ] **M2-E3 MCP 注册表/市场**：发现、安装、版本、来源信誉；企业可禁用；离线镜像预留。
- [ ] **M2-E4 技能与 MCP UI**：原型 29；已安装、权限、版本、连接状态、测试、卸载。
- [ ] **M2-E5 接入体验**：10 分钟内接入一个新工具；示例与模板；失败诊断。

### 4.6 M2-F 触发规则与监控中心

- [x] **M2-F1 规则引擎与迁移**：新增 `watches`；多 Source 条件组合、频率、静默、自动处理；可测试、可回放。实现：迁移 0012 `watches`/`watch_hits`；`WatchCondition` 支持 channel_kinds/actors/keywords_all/keywords_any（AND across 字段，空=任意，默认忽略大小写）与校验；`WatchAction notify|auto_task|ignore`、`cooldown_secs`、`WatchOutcome notified/task_created/ignored/suppressed`；store CRUD/键值校验/冷却查询/命中记录与列表/级联；引擎 slow path 优先 AutoTask>Ignore>Notify，decisive watch 插入 trigger 后绕过 thread-direct/router，Notify 追加且每 trigger 上限 3，冷却命中记 suppressed 并可回放；RPC `watches.create/list/update/delete/test/hits`（变更本地+controller、读 task.read）与审计；CLI `watches list/add/test/hits/delete/toggle`；F2 自然语言、F3 监控中心 UI、F4 误报抑制未实现，见 [ADR-0051](../adr/0051-watches.md)。
- [ ] **M2-F2 自然语言 Watch**：群关键词、VIP 邮件、URL 变化、文件落地、CI 失败、价格、日程冲突；1 分钟内生效。
- [x] **M2-F3 监控中心 UI**：原型 10；Watch 列表、条件、动作、命中历史、静默/通知/自动处理。实现：新增 `#/watches` 与导航；列表按 updated_at 倒序显示 name/启停开关/action 徽标/条件摘要/cooldown/更新时间与 Edit/Test/Hits/Delete；创建/编辑弹窗支持名称、enabled、action、cooldown、channel 多选、actors/keywords_all/keywords_any 逗号输入、case_insensitive 与内联校验；Test 弹窗调用 `watches.test`（text/channel/actor）显示 matched+reason；Hits 弹窗调用 `watches.hits` 展示时间/outcome/action/reason/trigger/task 链接；启停走 `watches.update`，删除二次确认；远程会话变更控件禁用；`watchConditionSummary/watchActionLabel/watchHitLabel` 纯函数与 3 个测试；移动端表格转卡片，见 [ADR-0052](../adr/0052-watch-console.md)。
- [x] **M2-F4 误报抑制**：阈值、去重、冷却期、反馈；命中审计。实现：迁移 0017 `watches.max_hits_per_hour`（0=无限，0..=1000）与 `watch_hits.feedback`；引擎在 cooldown 后检查近 1 小时 actionable hits（排除 suppressed），达到上限记录 `suppressed/hourly_cap` 且不参与 AutoTask/Ignore 优先级；suppressed 不占额度，超额后自动恢复；`watches.hit_feedback {hit_id, useful|false_positive}`（local+controller+task.write）写 hit feedback 并审计 `watch_hit_feedback`（仅 hit/watch id/verdict，无触发文本），重复同 verdict 幂等不重复事件；RPC/CLI `--max-hits-hour`/`hit-feedback`、Web 表单字段与 hit Feedback 徽标/按钮；去重沿用 watch 级 cooldown（ADR-0063）。

### 4.7 M2-G 项目空间

- [x] **M2-G1 Project 聚合与迁移**：新增 `projects/project_items`；目标、状态、成员、项目级策略与自治等级；归档/恢复。实现：迁移 0013 `projects`（id/workspace/name/goal/status/policy_json/members_json/created_by/timestamps，UNIQUE workspace+name）与 `project_items`（kind task|thread|artifact|context_pack|decision，UNIQUE project+kind+item）、`tasks.project_id`（ON DELETE SET NULL，索引）；`ProjectPolicy { autonomy?, risk_ceiling?, memory_scope? }` 作为默认值，显式任务值优先，归档项目拒绝新任务/重试；任务创建同事务写 `project_items(task)`，重试继承 project_id；`projects.create/list/get/update/archive/restore/delete/tasks/items`（create/update/archive/restore 需 task.write+controller，delete 本地+controller，读 task.read）与审计；CLI `sbot projects ...`/`run --project`；Web `#/projects` 列表/详情/创建表单/归档恢复删除、任务表单项目选择与徽标；项目记忆分区/artifact 集合/context pack/决策留待 M2-G2，见 [ADR-0053](../adr/0053-projects.md)。
- [x] **M2-G2 项目归属**：任务、线程、交付物、决策、上下文包；项目级记忆分区与跨任务召回。实现：project 记忆必须 `scope=project` 且 `project_id == scope_id`，workspace/user/session 不得携带 project_id；`Store::list_project_memories/search_project_memories/search_workspace_memories/list_workspace_core_memories` 严格 workspace+project 分区；`MemoryPort::recall_scoped`/`MemoryService::recall_for_project` 合并 workspace core/relevant 与 project core/relevant，按 id 去重、共享预算、degraded 降级；引擎项目任务使用 scoped recall，确定性/模型抽取写入 Project scope；任务创建同事务写 thread item，context pack/undo artifact/approval decision 以幂等 `add_project_item_if_project` 最佳努力归属，task.purge 清理 task/artifact/decision item 及事件；`projects.overview` 返回项目/任务/分组 items/项目记忆/计数；跨项目与跨工作区隔离测试，见 [ADR-0054](../adr/0054-project-memory-and-attribution.md)。
- [x] **M2-G3 项目 UI**：原型 09 / 16；项目概览、任务、交付物、决策、线程、成员。实现：项目详情改为 `projects.overview` 优先（仅 `-32601` 回退 `projects.get/tasks`），展示名称/状态/目标/策略摘要/成员 chips/创建更新时间、六格统计（任务/交付物/决策/线程/上下文包/项目记忆）、任务表（状态/风险/自治/成本/更新时间/链接）、交付物/决策/线程/上下文包 ID-first 分区（上下文包可跳转）、项目记忆卡（标题/状态/kind/tier/confidence/scope/预览）、成员与策略卡、Edit/Archive/Restore/Delete（删除本地）；共享 `openProjectEditor` 创建/编辑；项目列表显示聚合摘要；`formatProjectMembers/projectItemGroups/projectOverviewStats/projectListSummary` 纯函数与测试；桌面网格/移动单列，见 [ADR-0055](../adr/0055-project-cockpit.md)。
- [x] **M2-G4 项目验收**：项目内跨任务召回上下文；归档/恢复不丢数据。实现：`project_acceptance` 套件——项目 P 的任务 A 抽取并激活 `ORBITAL/BLUE-FALCON` 项目记忆后，同项目任务 B 的 system prompt 含该记忆与 `<recall id=...>`，workspace 任务与项目 Q 均不可见（Q 只见自己的 RED-DRAGON）；项目 P 归档后任务/记忆/上下文包 project_items 仍可读、同项目新任务返回 Validation，恢复后新任务完成且 T/M/T2 与归属全部保留；归档一个项目不影响另一个项目的任务与归属。

### 4.8 M2-H 人工接管与共驾完整版

- [ ] **M2-H1 CoDrive 状态机**：暂停/接管/编辑计划/批准下一步/交还；上下文与工具句柄保留。
- [ ] **M2-H2 多端同步**：桌面/手机状态一致；单控制端；其他端只读；高风险仍审批。
- [ ] **M2-H3 接管 UI**：原型 07 完整版；计划编辑、备注、逐步执行、交还确认。
- [ ] **M2-H4 接管验收**：接管后无需重开对话；交还后继续执行；状态不串。

### 4.9 M2-I 投机执行与静默准备

- [ ] **M2-I1 后台候选 Run**：提前复现、检索、起草；独立预算与风险上限。
- [ ] **M2-I2 价值判定**：交付阈值；有价值交付，无价值安静丢弃；用户只看到“已静默处理”摘要。
- [ ] **M2-I3 投机执行可观测**：有价值交付率、静默率、成本；不打扰指标。

### 4.10 M2-J 线程订阅中心与上下文图谱

- [x] **M2-J1 订阅管理**：关注的 PR/邮件串/群话题；订阅/退订；直通状态。实现：迁移 0011 新建通用 `subscriptions`（id/workspace/kind thread|pr|email_thread|group_topic/target/thread_id/label/state active|muted|archived/created_by/timestamps/last_activity_at，唯一 workspace+kind+target），原 0001 内部 thread→task 绑定表重命名为 `thread_task_subscriptions` 并保留数据/索引；`SubscriptionKind/State/Id sub_` 与 Created/Updated/Deleted 事件；store CRUD/唯一冲突/线程归属/单调 activity touch；引擎在 filtered/direct/slow inbound 后最佳努力更新活动时间，`EngineApi::thread_active_task` 计算直通状态；`subscriptions.create/list/update/delete`（create task.write+controller、list task.read、update/delete 本地+controller）与审计；CLI 与 `#/subscriptions` 控制台（状态筛选、创建、Mute/Unmute/Archive/Delete、direct-pass 徽标+任务链接、最近活动）；无外部轮询，见 [ADR-0050](../adr/0050-subscriptions.md)。
- [x] **M2-J2 上下文图谱**：引用边投影；链式召回可视化；来源追溯。实现：任务屏新增只读“Context graph”卡，弹窗调用 `memory.episodes {task_id, depth:2, limit:10}`；按深度列展示节点（kind 徽标/标题/可选中稳定 ID/root 标记），task 节点经 `taskHref` 跳转；边表 `from → relation → to`；artifact/memory/approval 节点提供来源追溯区；摘要显示节点/边数、最深深度与 truncated；加载/错误/重试/空态与 auth-lost 处理；`logic.mjs` 新增 `groupGraphNodes`（校验/去重/稳定排序/kind 计数）与 `graphEdges`（去重/排序/非法过滤）及 6 个测试；移动端单列，无图库依赖，见 [ADR-0049](../adr/0049-context-graph-ui.md)。
- [x] **M2-J3 线程中心 UI**：原型 11；订阅列表、线程详情、关联任务、图谱。实现：`threads.get` 返回 thread、channel（id/kind）、最近 50 条触发消息（500 字符裁剪 + clipped）、最多 100 条同线程任务摘要、线程订阅、`direct_pass_task`、首个任务的项目、generated_at；store 新增 `list_tasks_for_thread`/`list_subscriptions_for_thread`/`list_recent_triggers` 有界 SQL；RPC task.read + workspace/`thread_id` scope；`#/threads/<id>` 与订阅“Open thread”复用线程详情（direct-pass/项目链接、任务表、带 untrusted 标签的触发器、订阅 Mute/Archive、`openContextGraph`、刷新/重试/空态/auth-lost）；CLI `threads show`；`threadTaskSummary`/`threadTriggerPreview` 纯函数测试；named-tunnel spawn 对 ETXTBSY 做 3 次 10ms 重试，见 [ADR-0057](../adr/0057-thread-center.md)。

### 4.11 M2-K 示范一次，重复执行

- [x] **M2-K1 轨迹抽取**：从任务事件生成技能草案（步骤、参数、权限、审批）。实现：迁移 0014 `skills`（id/skill_key/workspace/project/name/description/version/state/steps_json/permissions_json/source_task_id/created_by/timestamps，UNIQUE workspace+skill_key+version）；`SkillStep { tool, risk, approved, arguments(redacted/clipped 2000), summary }`、`SkillPermissions { tools, max_risk, requires_approval }`；引擎从 Done 任务 ToolCallStarted 事件按 seq 提取步骤、registry risk + 执行升级规则、审批匹配、递归脱敏参数（credentials redact + 2000 裁剪）、报告摘要描述与项目继承；按 `source_task_id` 幂等；非 Done/无工具轨迹拒绝；task.purge 清理派生 skills/events，见 [ADR-0059](../adr/0059-skill-drafts.md)。
- [x] **M2-K2 审核与保存**：用户审核后保存；版本化；敏感步骤仍审批。实现：`skills.extract/list/get/update/activate/archive/new_version`（list/get task.read；extract/update/activate/archive/new_version 本地+controller+task.write）；仅 draft 可编辑，active/archived 通过 `new_version` 复制同 skill_key 的 v+1 draft 后编辑；`activate` 事务内归档同 lineage 旧 active；审计 skill_extracted/updated/activated/archived/version_created 不含参数原文；CLI `sbot skills ...`。技能只是文档化步骤，不绕过运行时风险/审批。
- [x] **M2-K3 复用闭环**：录制→审核→复用；失败回退；测试用例。实现：迁移 0015 `tasks.skill_id`（FK SET NULL、索引）；`skills.reuse {skill_id, input, project_id?, device?}` 仅接受 Active 技能，生成 guide 任务（技能名/版本 + 编号工具/摘要步骤 + 用户输入 + 失败适配说明；不包含原始/脱敏参数、不直接执行步骤），经普通 `create_task` 路径执行，策略/风险上限/审批完全保留；任务持久化 skill_id，retry 继承 lineage（技能归档后仍可重试），项目不自动继承；RPC task.write+controller（远程 controller 可复用），审计 `skill_reused` 不含输入；CLI `sbot skills run` 与 Web “Use skill” 弹窗（输入/project/device、非 active 阻止）；测试覆盖成功、空输入、viewer、跨工作区、归档、失败重试继承，见 [ADR-0061](../adr/0061-skill-reuse.md)。

### 4.12 M2-L 反馈与学习闭环

- [x] **M2-L1 反馈入口与迁移**：新增 `feedback`；赞/踩、纠正、“记住/别再”；关联任务与 Run。实现：迁移 0010 `feedback`（id/workspace/task/run/kind/comment/created_by/created_at/state/processed_at/metadata，workspace 级联、task 删除 SET NULL，索引 workspace+created_at/task）；`FeedbackKind up/down/correction/remember/forget`、`FeedbackState new/linked/processed/dismissed`、`FeedbackId fb_` 与 `FeedbackRecorded/FeedbackUpdated` 事件；`feedback.create/list/update`（create 为 task.write+controller、list task.read、update 本地+controller），服务端生成 created_by/时间并校验 task/run 归属，审计仅含 id/kind/task_id/state 不含 comment；CLI `sbot feedback add/list`；Web 任务卡 👍/👎/Correct/Remember/Don't do this again + 评论弹窗 + 最近反馈/本地 Processed/Dismiss；L2/L3 未实现，见 [ADR-0048](../adr/0048-feedback-capture.md)。
- [x] **M2-L2 候选生成**：转为记忆/策略/技能候选；不静默改硬规则；用户确认后生效。实现：`feedback.process`（local-only + controller）将 remember/forget/correction 的 comment 转为 Candidate Memory（remember/correction 推断 Preference/Constraint/Fact，forget 生成 Constraint “Do not repeat: …”），项目任务的反馈继承 Project scope/project_id，source_ref=`feedback:<id>`；up/down 返回 `feedback_not_actionable`，空/超长 comment、非对象 metadata 拒绝；候选经 MemoryService 校验后写入，反馈标记 processed 并合并 `candidate_memory_id`/`processed_by`，重复处理幂等返回同一候选；审计 `feedback_processed` 不含 comment；CLI `feedback process` 与 Web 本地 Process 按钮/候选提示；策略/技能候选与 L3 回归评测留待后续，见 [ADR-0056](../adr/0056-feedback-candidates.md)。
- [ ] **M2-L3 回归评测**：反馈回归集；变更前后对比；可撤销。
- [ ] **M2-L4 反馈可追踪**：来源、处理状态、影响范围。

### 4.13 M2-M 运维与成本中心

- [x] **M2-M1 健康中心**：信道/设备/Provider 状态、连接测试、错误诊断。实现：`health.status` 聚合 server（uptime/TLS/tunnel/model）、`EngineApi::model_roles`、channels（仅 id/kind/显示名/enabled，绝不序列化 config）、devices（total/online/offline/stale/revoked + ≤50 行）、watchdog、metrics（计数器+时延直方图）、storage（`quick_check`/`foreign_key_check` + 注入的 `database_path` 大小）、pairing；`health.test` 支持 `model`（worker/default 真实 completion，`max_tokens=8`，5s 超时，错误脱敏截断）、`channel:<id>`（配置探测，不发消息）、`device:<id>`（状态/心跳年龄/能力）、`tunnel`、`storage`；model 探针需 task.write+controller，其余 task.read；独立 `#/health` 路由展示卡片、Probe 按钮、延迟/detail 与 watchdog 告警诊断入口；协议自持 `Health*` wire 类型、server 单向映射 engine 类型，`sbot-protocol` 保持只依赖 domain，见 [ADR-0044](../adr/0044-health-center.md)。
- [x] **M2-M2 成本控制台**：任务/项目/工作区/模型维度；预算、告警、导出。实现：`Store::cost_since/cost_totals/cost_by_task/cost_by_day` 通过 `json_each(receipts.actions_json)` + `julianday` 聚合且严格按工作区隔离；`cost.summary` 增加 by_task/by_workspace/by_day（最近 30 天 UTC 补零）与 `budget` 状态；`cost.budget.get/set`（workspace settings `budget`，预算>0、告警 1..100，本地+controller，审计 `cost_budget_updated`）；`cost.export` 写 CSV 平表/JSON（父目录必须存在、原子写、0600、CSV 注入防护、审计 `cost_exported`）；Settings Cost 卡显示今日/本月百分比与超阈值横幅、五维 tab、预算编辑与导出；项目维度待 M2-G，见 [ADR-0045](../adr/0045-cost-console.md)。
- [x] **M2-M3 备份/恢复与数据导出**：工作区迁移、删除、彻底清除。实现：`workspace.export` 生成本地 0600 JSON 清单（format_version/workspace/settings/channels 非秘密字段/tasks/runs/approvals/artifacts/receipts/memories/context packs/threads/triggers/counts；不含事件、审计、向量），`workspace.purge` 本地+controller 精确名称确认后单事务清除（拒绝非终态任务；事务内 drop/recreate 事件删除触发器；显式删 context_packs/audit_log/audit_anchors；workspace 级联其余表；最后一个工作区删除后自动创建空 Default 并写 WorkspaceCreated），成功审计写入存活工作区；CLI `workspace export/purge` 与 Settings“Workspace data”导出/Danger Zone 接线；整库迁移继续以 `sbotd --backup-to/--restore-from`（含 pre-restore 副本）为准，见 [ADR-0046](../adr/0046-workspace-purge-and-export.md)。
- [x] **M2-M4 运维 UI**：原型 31；健康、成本、预算、Provider、导出、诊断。实现：新增 `#/ops` 与导航项，并行加载 `health.status`/`cost.summary`/`watchdog.status`/`server.info`，分区独立错误与重试；卡片覆盖健康（运行/uptime/版本/模型/TLS/隧道/存储/信道/设备、模型探针）、成本预算（总量/今日/本月、日/月百分比、告警横幅、CSV/JSON 导出路径弹窗）、Provider 角色顺序与未配置提示、Watchdog 最近 3 条告警 + `openDiagnosis`、导出/诊断与快速链接；Settings 增加 `settings-audit` 锚点与本地审计 JSONL 导出卡（确认对话框），支持 `#/settings?focus=` 定位高亮；移动端单列响应式，见 [ADR-0047](../adr/0047-ops-console.md)。

### 4.14 M2-N 模板、引导与多语言

- [ ] **M2-N1 场景模板**：通信管家、研究助理、值守助手、会议助理、代码评审；含信道/技能/策略。
- [ ] **M2-N2 一键安装**：模板预览、权限说明、安装后可改；原型 26 扩展。
- [ ] **M2-N3 中英文**：文案、时区、语言、货币；错误与空状态本地化。
- [ ] **M2-N4 引导与自愈**：新用户引导、错误自愈提示、模板更新。已落地：首次配置 `#/welcome`/`onboarding.*` 检查清单与降级路径；新增 `sbotd --doctor`（只读诊断：config/data_dir/database quick_check+FK+schema_version、local_token 0600、workspace 可写、model/mock、bind、unix socket、TLS 文件、cloudflared、named tunnel hostname/token 来源），输出 JSON checks + action hints，fail 退出非零，不自动修复/迁移；Health/Welcome 展示 doctor 提示；ADR-0064。待补：场景模板更新机制（M2-N1/N2 另行实现）。

### 4.15 M2-O Web、扩展、语音与自动更新

- [ ] **M2-O1 Web 会话与审计完整版**：原型 23；会话列表、事件详情、审计导出、敏感脱敏。
- [ ] **M2-O2 浏览器扩展**：原型 33；选中文本/页面捕获为任务或上下文；一键捕获；权限最小化。
- [ ] **M2-O3 语音**：原型 32；语音输入、摘要播报；移动端可用；隐私提示。
- [ ] **M2-O4 自动更新**：桌面与 `sbotd` 签名更新；灰度；回滚；更新日志。

### 4.16 M2-P Beta 质量与验收

- [ ] **M2-P1 Beta 用户**：100–500 人；周留存 ≥40%；任务成功率 ≥80%。
- [ ] **M2-P2 云端 SLO**：控制平面 99.9%；API p95 <300ms；推送到达率 ≥95%。
- [ ] **M2-P3 安全**：安全评审 + 渗透测试通过；无高危未修复；供应链与 SBOM。
- [ ] **M2-P4 生态**：至少 20 个可用技能/MCP；接入 ≤10 分钟。
- [ ] **M2-P5 P1 验收**：项目空间、监控、接管、投机执行、线程图谱、技能生成、反馈、运维中心逐项通过 ROADMAP 3.3。

---

## 5. 阶段 M3：团队与 GA

> 目标：从小团队协作到正式发布；多租户、企业能力、技能市场、垂直场景、商业化与生产级加固。

### 5.1 M3-A 团队工作区

- [ ] **M3-A1 多租户**：`tenant_id + workspace_id`；行级安全；数据隔离测试。
- [ ] **M3-A2 角色与权限**：Owner/Admin/Member/Approver/Viewer；共享信道、共享任务、审批委托。
- [ ] **M3-A3 团队审计**：审计导出、保留策略、SIEM 接口预留。
- [ ] **M3-A4 团队 UI**：原型 30；成员、角色、共享资源、审批委托、审计。

### 5.2 M3-B 企业能力

- [ ] **M3-B1 SSO**：OIDC/SAML；SCIM；IP 白名单。
- [ ] **M3-B2 私有化部署**：Docker Compose / Helm；离线镜像；外部 Postgres/S3/Redis/OIDC。
- [ ] **M3-B3 合规**：隐私政策、数据处理协议、SOC 2 准备（如需）；区域与留存配置。

### 5.3 M3-C 生态与平台

- [ ] **M3-C1 技能市场**：发布、审核、版本、分成；至少 50 个技能。
- [ ] **M3-C2 插件 UI**：NSH 签名包 + 能力沙箱；权限与审核。
- [ ] **M3-C3 A2A/多智能体实验**：跨工作区 Agent 通信；隔离与治理；实验标记。
- [ ] **M3-C4 模板生态**：社区模板、评分、更新。

### 5.4 M3-D 团队场景与治理

- [ ] **M3-D1 共享收件箱与 Runbook**：分派、审批委托、值班/事件模式、复盘草稿。
- [ ] **M3-D2 策略模拟器完整版**：历史事件回放；允许/询问/拒绝预览；变更影响分析。
- [ ] **M3-D3 研究与文档工作室**：多源检索、引用管理、DOCX/XLSX/PPTX 模板与品牌样式。
- [ ] **M3-D4 会议助理**：转写、摘要、决策、行动项、跟进草稿。
- [ ] **M3-D5 数据分析工作台**：CSV/XLSX/SQL/Python、图表、可复现报告。
- [ ] **M3-D6 个人 CRM/承诺跟踪**：联系人、承诺、跟进提醒、严格隐私控制。
- [ ] **M3-D7 通信管家模板**：邮件/IM 聚合、起草、待办提取。

### 5.5 M3-E 质量与商业化

- [ ] **M3-E1 性能与容量**：压测、容量规划、SLO 看板；多区域。
- [ ] **M3-E2 灾难恢复**：备份/恢复自动化；DR 演练；数据耐久。
- [ ] **M3-E3 安全与合规评审**：渗透、依赖、隐私、审计；无高危未修复。
- [ ] **M3-E4 商业化**：定价上线、支付、发票、试用/转化、配额。
- [ ] **M3-E5 GTM**：官网、文档、教程、社区、支持流程。
- [ ] **M3-E6 GA 发布**：版本号、变更日志、迁移/回滚、签名/公证、自动更新、发布说明。

### 5.6 M3 验收（ROADMAP 4.3）

- [ ] 3–5 个团队客户试用；至少 1 个付费。
- [ ] 云端 99.9% SLO 连续 30 天达标。
- [ ] 技能市场 ≥50 个技能；审核流程可用。
- [ ] 私有化部署 1 小时内完成（含文档）。
- [ ] 安全与合规评审通过。

---

## 6. 横切清单（每个里程碑都执行）

- [ ] **设计系统一致性**：`tokens.json` → GPUI/NSH 主题；组件语义映射；桌面高密度、手机触控优先；不强求像素一致。
- [ ] **共享组件复用**：P0 界面优先使用 `packages/ui-kit`；新增平台只加壳与端口；重复屏幕、未登记原生分叉与 `ui-kit` 内 I/O 均视为不合规。
- [ ] **动效与降级**：所有动效引用 motion token；只动 `transform` / `opacity`；失焦、后台暂停循环；`reduce motion`、低电量与远程会话降级通过；关键场景录屏。
- [ ] **状态完整性**：所有数据面覆盖空/加载/错误/无权限/预算耗尽/完成；原型 34 为基线。
- [ ] **可访问性**：AccessKit / NSH 原生无障碍；键盘全操作；对比度与焦点顺序。
- [ ] **国际化**：中英文首发；文案外置；时区/语言/货币可配。
- [ ] **性能预算**：冷启动、首 token、编排决策、时间线滚动、重连、隧道首包；每次发布前基准回归。
- [ ] **安全基线**：来源标签、最小权限、密钥脱敏、依赖审计、SBOM、签名；新增工具必须声明风险与可逆性。
- [ ] **可观测性**：日志字段、追踪 Span、指标、审计；新增模块必须接入，不允许黑盒。
- [ ] **协议版本化**：事件 `v`、JSON-RPC 方法、错误码；兼容性测试；旧客户端拒绝并提示升级。
- [ ] **数据生命周期**：本地优先、默认不上传文件内容；导出、删除、彻底清除；备份加密。
- [ ] **文档**：每个里程碑更新用户文档、配置示例、错误码、升级说明、排障手册。
- [ ] **依赖治理**：锁定版本；升级前跑 GPUI Kit / NSH 兼容性用例；记录 ADR 与风险。
- [ ] **范围纪律**：新增功能必须满足“减少注意力占用 / 增强跨信道连续 / 更主动但可控 / 持久自愈”至少两项；否则进入模板或 P2。

---

## 7. 原型 → 里程碑映射

> 原型目录：`design/index.html`（OpenDesign 板，24 屏：设计系统、桌面控制台、窄屏网页与补充的设置/移动端次级页/高级工作区工具入口）。M1 只交付 P0 对应页面；P1 页面随 M2/M3 交付。

| 原型板 | 页面 | 里程碑 | 主要后端依赖 |
|---|---|---|---|
| 00-全览 | 全量视觉基线 | M0 交底 | 设计令牌、组件清单 |
| 01-桌面-注意力收件箱 | 收件箱 + 上下文检查器 | M1 | 通知队列、审批、回执、预算 |
| 02-桌面-任务时间线 | 任务时间线 + 任务检查器 | M1 | Task/Run 事件、工具、交付物、回执、上下文包 |
| 03-桌面-记忆与信道 | 记忆、上下文包、信道 | M1 | Memory、ContextPack、Source |
| 04-桌面-远程配对 | QR + 确认码 + 连接方式 | M1 | Pairing、TLS/配对令牌、TunnelManager |
| 05-手机-收件箱 | 移动收件箱 | M1 | 通知队列、审批 |
| 06-手机-审批详情 | 审批详情与修改后批准 | M1 | Approval、Policy、邮件预览 |
| 07-手机-任务接管 | 接管/交还 | M1 基础 / M2 完整 | Run 状态机、CoDrive、同步 |
| 08-Web-远程控制台 | 任务级远程控制台 | M1 | 远程协议、TLS/配对令牌、同步、回执 |
| 09-桌面-项目空间 | 项目聚合 | M2 | Project、项目记忆分区 |
| 10-桌面-监控中心 | Watch 管理 | M2 | 规则引擎、Source、Trigger |
| 11-桌面-线程中心 | 订阅与上下文图谱 | M2 | Subscription、引用图 |
| 12-桌面-策略与自治 | 策略、L0–L4、模拟 | M1 | Policy、Approval、审计 |
| 13-桌面-设备与凭据 | 设备、能力、凭据句柄 | M1 | sbotd、Credential Broker |
| 14-桌面-设置与模型网关 | Provider、能力目录、成本 | M1 | Model Gateway、成本账本、Keychain |
| 15-桌面-回执与审计 | 回执、撤销、审计导出 | M1 | Receipt、Compensator、Audit |
| 16-手机-项目 | 移动项目页 | M2 | Project |
| 17-手机-任务 | 移动任务列表/详情 | M1 | Task、事件流 |
| 18-手机-设备 | 移动设备页 | M1 | Device、sbotd 状态 |
| 19-手机-我 | 账户、偏好、通知 | M1 | 设置、通知治理 |
| 20-手机-每日简报 | 简报 | M1 | 通知聚合、成本、任务统计 |
| 21-手机-回执与撤销 | 回执、撤销全部 | M1 | Receipt、Compensator |
| 22-Web-配对登录 | Web 配对/登录 | M1 | Pairing、Access（可选） |
| 23-Web-会话与审计 | Web 会话与审计 | M1 基础 / M2 完整 | 远程会话、Audit |
| 24-设计系统 | 颜色 / 字体 / 组件 / 间距 / 圆角 | M0 交底 | 设计令牌、组件语义 |
| 25-动效系统 | 时长 / 曲线 / 语义动效 / 分镜 / 降级 | M0 交底 | motion token、动效基元 |
| 26-桌面-首次启动 | 三步引导 + 基础预设 | M1 | 信道、基础预设、配对 |
| 27-桌面-信道接入 | 信道连接向导 | M1 | Source SDK、飞书/邮件 |
| 28-桌面-编排器与 Watchdog | 编排器状态、守护 | M1 | Router、Watchdog |
| 29-桌面-技能与 MCP | 技能/MCP 管理 | M2 | Skill、MCP Registry |
| 30-桌面-团队与成员 | 团队管理 | M3 | 多租户、角色、审计 |
| 31-桌面-运维与成本 | 健康、成本、导出 | M2 | 可观测、成本、备份 |
| 32-手机-语音助手 | 语音输入/播报 | M2 | 语音、移动端 |
| 33-浏览器扩展 | 页面/选中文本捕获 | M2 | 浏览器扩展、ContextPack |
| 34-状态矩阵 | 空/加载/错误/权限/预算/完成 | 全阶段 | 所有页面 |
| 35-需求覆盖矩阵 | 需求追踪 | 全阶段 | 需求与页面映射维护 |
| 36-桌面-Provider配置 | Provider 连接、能力目录与成本 | M1 | Model Gateway、Keychain |
| 37-桌面-记忆-向量模型 | 记忆质量等级、向量与重嵌入 | M1 | Memory、Embedding、索引 |
| 38-设置-常规 | 外观、语言、启动与更新 | M1 | 设置、i18n |
| 39-设置-信道 | 信道开关、白名单与连接测试 | M1 | Source、Channel |
| 40-设置-设备 | 设备范围、能力与吊销 | M1 | Device、sbotd |
| 41-设置-通知 | 打断预算、免打扰与简报 | M1 | Notification、注意力 |
| 42-设置-隐私 | 记忆、遥测与数据删除 | M1 | 设置、数据导出 |
| 43-设置-高级 | 配置文件、网络与诊断包 | M1 | 配置、诊断 |

> `说明-*` 系列为对应页面的设计说明，评审与实现时一并对照；新增页面必须同步更新 35 矩阵。

---

## 8. 风险驱动的验证点

| 风险 | 验证任务 | 通过标准 |
|---|---|---|
| 通用 Agent 范围过大 | S0-03、M1-O7、每里程碑范围评审 | 只交付锁定场景与信道；P1/P2 不渗入 M1 |
| 模型可靠性不足 | M0-C5、M1-C9、M1-O1、M2-P1 | 任务成功率 ≥70%（M1）；失败可恢复/接管 |
| 提示词注入越权 | M1-F7、M1-O4 | 红队集无高危绕过；高风险动作 100% 审批 |
| 远程控制被攻破 | M0-F1/F2/F7、M1-K11/K12、M1-O4 | M1 TLS + 配对令牌 + 重放保护；M2 E2EE；渗透无高危 |
| Cloudflare 依赖/区域可用性 | M0-F4/F5、M1-K2/K3/K4 | M1 Quick/Named 可切换；M2 局域网/Relay 回退；故障提示不静默降级 |
| Quick Tunnel 不稳定 | M0-F4、M1-K4 | 仅演示；WebSocket 实测；不承诺稳定 |
| WebSocket 被断开 | M0-F3、M1-K7、M1-O3 | 断网 30s 不丢不重；重连 p95 <5s（M1） |
| GPUI Kit 不稳定 | M0-D8、M1-L16 | 时间线 60fps；关键组件有降级/自维护方案 |
| 共享 UI 与桌面原生分叉 | M0-E6、M1-P5 | P0 屏幕共享覆盖率 ≥80%；例外有基准/ADR/parity；无未登记重复实现 |
| NSH 移动端不成熟 | M0-E5、M2-C4 | 手机浏览器 Web 可用；原生问题有降级路径 |
| 事件溯源性能 | M0-B4、M1-B2、M1-O3 | 10 万事件回放达标；启动时间受控 |
| 回执/撤销覆盖不足 | M1-G3/G4/G6 | 文件/邮件/日程先覆盖；不可逆明确标注；失败可追踪 |
| 注意力收件箱变噪音 | M1-I2/I7、M2-P1 | 每日打断 ≤5；简报可操作；超预算合并 |
| 成本高于预期 | M1-C7、M1-M5、M2-M2 | 单任务中位成本 <$0.50；预算超限暂停 |
| 跨平台打包复杂 | M1-N1/N2/N3 | 三平台安装/签名/公证可用；升级回滚验证 |
| 范围膨胀 | 每阶段 Go/No-Go 评审 | 未通过评审不进入下一阶段 |

---

## 9. 变更记录

| 版本 | 日期 | 变更 |
|---|---|---|
| v0.1 | 2026-12-02 | 首版：基于 PRD v0.4、架构 v0.3、路线图 v0.3、模型 Provider v0.1 与 35 张原型，拆解 S0–M3 可执行 Todo List |
| v0.2 | 2026-12-02 | 补充设计系统与动效：新增 25 号动效画板与说明、M0-A6/A7、动效横切验收；原型板 35→36 |
| v0.3 | 2026-12-02 | 明确跨端界面一次编写、多端复用：新增 M0-A8、M0-E6、M1-P 与复用验收；桌面改为 GPUI 壳 + `ui-kit` 共享屏幕；工程结构加入 `sbot-client`、`ui-core`、`ui-kit` |
| v0.4 | 2026-12-02 | M1 移动端改为手机浏览器 Web；远程改为 TLS 1.3 + 配对令牌，E2EE/推送/生物识别/局域网直连/自托管 Relay 移至 M2；新增 M2-B6 与 Web-only 验收 |
| v0.5 | 2026-12-02 | 补齐状态机与审批拒绝语义、策略优先级、数据模型字段、成员委托、完整记忆 M1、入站 ingress、注意力批量/稍后/委托；移除周期估算 |
| v0.6 | 2026-12-03 | 更新实施状态：勾选 46 项已有代码/测试证据的 M0/M1 工作项；新增实施快照与验证基线；明确 Outbox worker、Windows 沙箱、独立 sbotd、真实向量权重、桌面壳、混沌/性能门禁仍待补齐 |
| v0.7 | 2026-12-03 | 补齐 Outbox worker、崩溃恢复/备份、审计保留、P1 预设、单任务模型覆盖、重试/降级/熔断、飞书卡片审批与线程回复、邮件规则/回复头/草稿、停止全部、单控制端、打包/安全 CI；新增 ADR-0016–0019 |
| v0.8 | 2026-12-03 | 补齐记忆冲突/supersede、引擎指标、`task.trace`、策略命中/模拟、Watchdog 真实观测与动作阶梯、ui-core/ui-kit 基础、每日/每周简报、输入来源标签与安全验收；新增 ADR-0019/0020；勾选项增至 62，剩余集中在桌面/移动接线、D1/D8、H 系列、M1 Span/N-O 门禁 |
| v0.9 | 2026-12-03 | 补齐设备注册/心跳/离线恢复与按能力路由（迁移 0007）、本机 Unix Socket JSON-RPC 与 CLI 客户端（D1/D8）、邮件草稿审批发送工作流（迁移 0008、ADR-0021）、情节记忆检索/链式召回（ADR-0022）、按任务记忆模式（ADR-0023）；全量 42 套件绿；勾选项 67，剩余集中在 H5/H12、K3/K6 残余、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.10 | 2026-12-03 | 补齐上下文预算五区（fixed/task/recent/recall/reference）、Inline & Spill、全文上限与 `next_offset` 续读游标、R0 `read_object` 按需续读；core 记忆固定区、组装失败回退不阻塞（ADR-0024）；全量 workspace 测试绿；勾选项 68、未勾选 256，剩余集中在 H12、K3/K6 残余、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.11 | 2026-12-03 | 补齐能力令牌工作区绑定与风险上限（默认 R2）、dispatch 级跨工作区拒绝与对象 id 归属校验、无参方法按绑定工作区过滤、审批 approve/modify 风险上限、过期令牌 `reauth_required`（ADR-0025）；全量 workspace 测试绿；勾选项 69、未勾选 255，剩余集中在 H 系列余项、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.12 | 2026-12-03 | 补齐 Trigger/Thread/Task/Run/Artifact/Approval/Memory 稳定 ID、多跳引用图链式召回（默认深度 2/上限 3/100 节点/truncated）、上下文关联 ID 注入、`memory.episodes --depth` 与图结果（ADR-0026）；全量 workspace 测试绿；勾选项 70、未勾选 254，剩余集中在 H 系列余项、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.13 | 2026-12-03 | 补齐审批补偿方案展示、无补偿 R1 工具升级 R2、撤销失败 Anomaly 告警与手工修复入口（ADR-0027）；全量 workspace 测试绿；勾选项 71、未勾选 253，剩余集中在 H3/H4/H9/H12、G3、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.14 | 2026-12-03 | 新增 `memory_acceptance` 端到端验收（跨任务召回、删除后不召回、上下文包引用、候选审核 + 核心晋升）；全量 workspace 57 个 test result 绿；勾选项 72、未勾选 252，剩余集中在 H3/H4/H12、G3、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.15 | 2026-12-03 | 补齐可选模型化后台记忆抽取（严格 JSON、10s 超时、密钥跳过、确定性回退）与 `memory.conflicts` RPC/CLI/Web 冲突展示（ADR-0028）；全量 workspace 57 个 test result 绿、Web logic 40/40；勾选项 73、未勾选 251，剩余集中在 H4/H12、G3、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.16 | 2026-12-03 | 补齐失败撤销可重试/已完成撤销幂等、邮件草稿/排队发送取消补偿（outbox 死信、已发送/发送中冲突、审计，ADR-0029）；全量 workspace 57 个 test result 绿；勾选项 74、未勾选 250，剩余集中在 H4/H12、K3、桌面/移动接线、M1 Span 与 N/O 门禁、全部 M2/M3 |
| v0.17 | 2026-12-03 | 新增注意力验收（5 次/日预算、DND、稍后提醒、简报可操作）、R3 审批禁止批量、成员委托审批端到端；全量 workspace 58 个 test result 绿；勾选项 75、未勾选 249，剩余集中在 H4/H12、K3、M1 结构化日志/OTel Span、N/O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.18 | 2026-12-03 | 补齐结构化日志 span（ingress/router/task/run/tool/model 携带 workspace/task/run/trace id）、JSON 默认值级脱敏 writer、审计/业务日志分离（ADR-0030）；全量 workspace 58 个 test result 绿；勾选项 76、未勾选 248，剩余集中在 H4/H12、K3、M1-M2 OTel/时延直方图、N/O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.19 | 2026-12-03 | 补齐 OTLP 可选导出（OTEL_EXPORTER_OTLP_ENDPOINT、service.name、批量 span、离线不连接）与 run/tool/model 固定桶时延直方图及 Prometheus `_bucket/+Inf/_sum/_count`（ADR-0031）；全量 workspace 58 个 test result 绿；勾选项 77、未勾选 247，剩余集中在 H4/H12、K3、N/O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.20 | 2026-12-04 | 补齐 Watchdog 规则优先自然语言诊断（状态/审批/设备/告警/重复工具/预算 + 可选模型摘要）、`watchdog.diagnose` RPC、CLI 与 Web 告警卡（ADR-0032）；全量 workspace 58 个 test result 绿；勾选项 78、未勾选 246，剩余集中在 H4/H12、K3、J6 Watchdog UI、N/O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.21 | 2026-12-04 | 新增独立 Watchdog 屏（状态、告警+诊断、`watchdog_*` 干预审计、规则/宽限期、长任务白名单）与 `watchdog.status` 配置视图（ADR-0033）；全量 workspace 58 个 test result 绿、Web logic 40/40；勾选项 79、未勾选 245，剩余集中在 H4/H12、K3、N5/N6、O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.22 | 2026-12-04 | 新增保留期清理（context/undo/logs/backups/temp，启动+每日，`--clean`/dry-run/`SBOT_CLEANUP_DAYS`）与 release 资源门禁脚本（实测冷启动 63ms、空闲 RSS 16.8MB，预算 2s/80MB，ADR-0034）；全量 workspace 58 个 test result 绿；勾选项 80、未勾选 244，剩余集中在 H4/H12、K3、O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.23 | 2026-12-04 | 新增首次配置检查清单（`onboarding.status/start/complete`、workspace/model/channel/remote/complete、离线/无域名/无 Key 降级、冻结耗时、`#/welcome` 向导与 `sbot onboard`，ADR-0035）；全量 workspace 58 个 test result 绿、Web logic 40/40；勾选项 81、未勾选 243，剩余集中在 H4/H12、K3、O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.24 | 2026-12-04 | Quick Tunnel 仅演示护栏：`demo_only`/note、`server.info.tunnel_mode`、Settings 横幅、真实 WebSocket 往返/鉴权测试、无 SSE 路由断言（ADR-0036）；全量 workspace 58 个 test result 绿；勾选项 82、未勾选 242，剩余集中在 H4/H12、K3、K5/K7、O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.25 | 2026-12-04 | Named Tunnel 健康检查与自动重启监督器：健康 URL/阈值、指数退避、重启上限、`restarts/last_restart_at/last_error/healthy`、stop 取消（ADR-0037）；全量 workspace 58 个 test result 绿；勾选项仍 82（K3 待 token 存储/轮换/向导），未勾选 242 |
| v0.26 | 2026-12-04 | 补齐 Named Tunnel token 生命周期（env→Keychain→0600 文件、轮换/吊销）、一次性 setup/rotate/revoke/status 与 DNS/配置提示（ADR-0038）；全量 workspace 58 个 test result 绿；勾选项 83、未勾选 241，剩余集中在 H4/H12、K5/K7、O 门禁、桌面/移动接线、全部 M2/M3 |
| v0.27 | 2026-12-04 | 安全评审：威胁模型 + E2EE 预研、工具输出注入/通道注入/密钥脱敏红队测试、`key=value` 脱敏修复、SBOM 脚本与 CI 工件（ADR/文档）；修复 fake cloudflared ETXTBSY 测试竞态；全量 workspace 59 个 test result 绿；勾选项 84、未勾选 240，剩余集中在 H4/H12、K5/K7、O1/O2/O3/O5、桌面/移动接线、全部 M2/M3 |
| v0.28 | 2026-12-04 | 隐私基线：`privacy.status` + Settings 隐私区、诊断导出确认、`task.purge` 本地硬删除（审计保留）、`docs/security/PRIVACY.md`、CLI/client 接线；修复 tools fake backend ETXTBSY 竞态；全量 workspace 59 个 test result 绿；勾选项 85、未勾选 239，剩余集中在 H4/H12、K5/K7、O1/O2/O3、桌面/移动接线、全部 M2/M3 |
| v0.29 | 2026-12-04 | 传输安全验收：自签名 HTTPS/WSS 端到端、错误 token 401、RPC 120/min 限流 429、重放/会话轮换矩阵（ADR-0039）；全量 workspace 59 个 test result 绿；勾选项 86、未勾选 238，剩余集中在 H4/H12、K7、O1/O2/O3、桌面/移动接线、全部 M2/M3 |
| v0.30 | 2026-12-04 | 离线命令队列：安全白名单/FIFO 50/localStorage/重连顺序重放 + `sync.since`、404/409 服务端为准、审批/撤销/发信/建任务/retry 排除、队列横幅（ADR-0040）；Web logic 48 测试、全量 workspace 59 个 test result 绿；勾选项 87、未勾选 237，剩余集中在 H4/H12、O1/O2/O3、桌面/移动接线、N1/N3、全部 M2/M3 |
| v0.31 | 2026-12-04 | 性能门禁：`xtask load-bench`（4 并发/1k ingest/审批 E2E）、Web 重连+1000 时间线测试、`scripts/perf-smoke.sh` 与 CI perf job；release 实测 10.2ms/242.8ms/11.3ms、100k replay 251ms（ADR-0041）；Web logic 51 测试、全量 workspace 59 个 test result 绿；勾选项 88、未勾选 236，剩余集中在 H4/H12、O1/O2/O6/O7、桌面/移动接线、N1/N3、全部 M2/M3 |
| v0.32 | 2026-12-04 | 混沌门禁：core-crash 恢复、设备离线/心跳、模型 429/hang、重复 inbound、真实 SQLite 锁与磁盘满、事件有序无重；CHAOS 矩阵 + ADR-0042；全量 workspace 60 个 test result 绿；勾选项 89、未勾选 235，剩余集中在 H4/H12、O1/O6/O7、桌面/移动接线、N1/N3、全部 M2/M3 |
| v0.33 | 2026-12-04 | 测试金字塔：状态机/幂等/协议 proptest、关键路径覆盖率门禁（实测 88.80% lines/81.60% functions）与 CI coverage job；修复 `ChannelKind::GitHub` wire 分歧（ADR-0043）；全量 workspace 64 个 test result 绿；勾选项 90、未勾选 234，剩余集中在 H4/H12、O6/O7（流程/外部指标）、D5/L/P、N1/N3、全部 M2/M3 |
| v0.34 | 2026-12-04 | 启动 M2：健康中心 `health.status`/`health.test` + `#/health` 控制台（状态聚合、模型/通道/设备/隧道/存储探针、诊断复用，ADR-0044）；协议保持不依赖 engine，daemon 注入数据库路径；全量 workspace 64 个 test result 绿、Web logic 53 测试；勾选项 91、未勾选 233，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与其余 M2/M3 |
| v0.35 | 2026-12-04 | M2 成本控制台：task/workspace/model/tool/day 维度、UTC 日/月预算与告警横幅、`cost.budget.get/set`、CSV/JSON 导出与审计、Settings Cost 卡（ADR-0045）；全量 workspace 64 个 test result 绿、Web logic 55 测试；勾选项 92、未勾选 232，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-M3/M4 及其余 M2/M3 |
| v0.36 | 2026-12-04 | M2 工作区导出/清除：可移植 JSON 清单（无事件/审计/向量/秘密）、精确名称确认的彻底清除（触发器事务内重建、最后工作区自动重建）、CLI/Web Danger Zone、隐私矩阵更新（ADR-0046）；全量 workspace 64 个 test result 绿、Web logic 58 测试；勾选项 93、未勾选 231，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-M4 及其余 M2/M3 |
| v0.37 | 2026-12-04 | M2 运维 UI：`#/ops` 汇总健康/成本预算/Provider/Watchdog 诊断/导出快捷入口、分区错误隔离、Settings 审计导出卡与 `?focus=` 锚点（ADR-0047）；全量 workspace 64 个 test result 绿、Web logic 61 测试；勾选项 94、未勾选 230，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与其余 M2/M3 |
| v0.38 | 2026-12-04 | M2 反馈入口：迁移 0010 `feedback`、FeedbackKind/State/Id、create/list/update RPC/CLI/Web 任务反馈卡、审计不含 comment（ADR-0048）；全量 workspace 64 个 test result 绿、Web logic 62 测试；勾选项 95、未勾选 229，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-L2/L3 及其余 M2/M3 |
| v0.39 | 2026-12-04 | M2 上下文图谱：任务屏 depth-2 节点/边可视化、稳定 ID、来源追溯、任务跳转、truncated/空态与输入校验（ADR-0049）；全量 workspace 64 个 test result 绿、Web logic 68 测试；勾选项 96、未勾选 228，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-F/G/H 等其余 M2/M3 |
| v0.40 | 2026-12-04 | M2 订阅管理：迁移 0011 通用 subscriptions（内部绑定表安全重命名保留）、活动追踪、direct-pass 状态、RPC/CLI/`#/subscriptions` 控制台、无外部轮询（ADR-0050）；全量 workspace 64 个 test result 绿、Web logic 71 测试；勾选项 97、未勾选 227，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-F/G/H/K 等其余 M2/M3 |
| v0.41 | 2026-12-04 | M2 Watch 规则：迁移 0012 watches/watch_hits、多条件匹配、notify/auto_task/ignore、冷却与 suppressed 命中、slow-path 引擎执行、RPC/CLI test/hits（ADR-0051）；全量 workspace 65 个 test result 绿；勾选项 98、未勾选 226，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-F2/F3/F4、M2-G/H/K 等其余 M2/M3 |
| v0.42 | 2026-12-04 | M2 监控台：`#/watches` 列表/创建编辑/启停/测试/命中历史/删除、条件摘要与移动端卡片（ADR-0052）；全量 workspace 65 个 test result 绿、Web logic 74 测试；勾选项 99、未勾选 225，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-F2/F4、M2-G/H/K 等其余 M2/M3 |
| v0.43 | 2026-12-04 | M2 项目聚合：迁移 0013 projects/project_items/tasks.project_id、策略默认与归档只读、任务归属/重试继承、RPC/CLI/Web 项目管理（ADR-0053）；全量 workspace 65 个 test result 绿、Web logic 78 测试；勾选项 **100**、未勾选 224，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-G2/G3/G4、M2-H/K 等其余 M2/M3 |
| v0.44 | 2026-12-04 | M2 项目记忆/归属：Project memory 分区与 workspace/project recall 去重合并、项目任务抽取落项目、thread/context pack/artifact/decision project_items、purge 清理、`projects.overview`（ADR-0054）；全量 workspace 65 个 test result 绿；勾选项 101、未勾选 223，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-G3/G4、M2-H/K 等其余 M2/M3 |
| v0.45 | 2026-12-04 | M2 项目驾驶舱：overview-first 详情、统计/任务/交付物/决策/线程/上下文包/项目记忆/成员/策略、创建编辑、归档恢复删除、列表摘要（ADR-0055）；全量 workspace 65 个 test result 绿、Web logic 83 测试；勾选项 102、未勾选 222，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-G4、M2-H/K 等其余 M2/M3 |
| v0.46 | 2026-12-04 | M2 项目验收：项目内跨任务召回 + workspace/跨项目隔离 + 归档恢复数据完整性 + 项目间隔离（`project_acceptance`）；全量 workspace 66 个 test result 绿；勾选项 103、未勾选 221，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-H/K/N 等其余 M2/M3 |
| v0.47 | 2026-12-04 | M2 反馈候选：`feedback.process` 将 remember/forget/correction 转 Candidate Memory（项目 scope 继承、幂等、审计不含 comment）、up/down 拒绝、CLI/Web Process（ADR-0056）；全量 workspace 66 个 test result 绿、Web logic 84 测试；勾选项 104、未勾选 220，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-H/K/N 等其余 M2/M3 |
| v0.48 | 2026-12-04 | M2 线程中心：`threads.get` 聚合 + `#/threads/<id>`/订阅详情（任务/触发器/订阅/direct-pass/项目/图谱）、有界查询、ETXTBSY 重试（ADR-0057）；全量 workspace 66 个 test result 绿、Web logic 86 测试；勾选项 105、未勾选 219，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-B/D/E/H/I/K/N/O 等其余 M2/M3 |
| v0.49 | 2026-12-04 | M2 设备迁移：`task.migrate` 重绑在线同工作区设备并新建 Run（旧 run/worker 取消、审计）、RPC/CLI/Web（ADR-0058）；全量 workspace 66 个 test result 绿；勾选项 106、未勾选 218，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-B1/B3/D/E/H/I/K/N/O 等其余 M2/M3 |
| v0.50 | 2026-12-04 | M2 技能草案与版本：迁移 0014 skills、Done 轨迹提取（脱敏参数/风险/审批/权限）、draft 编辑、new_version fork、activate 归档旧版、archive、RPC/CLI（ADR-0059）；全量 workspace 66 个 test result 绿；勾选项 108、未勾选 216，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-B1/B3/D/E/H/I/K3/N/O 等其余 M2/M3 |
| v0.51 | 2026-12-04 | 技能控制台：`#/skills` 列表/筛选/详情/从任务提取/编辑/激活/归档/新版本，步骤只读+权限摘要（ADR-0060）；全量 workspace 66 个 test result 绿、Web logic 90 测试；勾选项仍 108，未勾选 216；K3 复用闭环仍待做 |
| v0.52 | 2026-12-04 | M2 技能复用：迁移 0015 tasks.skill_id、`skills.reuse` prompt-guided guide 任务（active-only、不重放参数、普通策略/审批、retry 继承）、RPC/CLI/Web（ADR-0061）；全量 workspace 66 个 test result 绿、Web logic 91 测试、coverage 89.72% lines；勾选项 109、未勾选 215，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-A/B1/B3-B6/C/D/E/H/I/L3/L4/N/O 等其余 M2/M3 |
| v0.53 | 2026-12-04 | M2 设备配额：迁移 0016 并发/日限、容量感知路由/Blocked、终态 FIFO 自动恢复、`device.quotas.set`/CLI/Web（ADR-0062）；全量 workspace 66 个 test result 绿；勾选项仍 109（B3 带宽/抢占待产品定义）、未勾选 215 |
| v0.54 | 2026-12-04 | M2 Watch 误报抑制：迁移 0017 hourly cap + hit feedback、`suppressed/hourly_cap`、`watches.hit_feedback` 审计、CLI/Web 反馈控件（ADR-0063）；全量 workspace 66 个 test result 绿、Web logic 92 测试；勾选项 110、未勾选 214，剩余集中在 M1 H4/H12/O6/O7/D5/L/P/N1/N3 与 M2-A/B1/B3 残余/B4-B6/C/D/E/H/I/L3/L4/N/O/P |
| v0.55 | 2026-12-04 | M2 自愈诊断：`sbotd --doctor` 只读 config/data_dir/DB/模型/tunnel/TLS/bind/socket 检查 + action hints（ADR-0064），Health/Welcome 提示；全量 workspace 66 个 test result 绿；勾选项仍 110（N4 模板更新待做）、未勾选 214 |
| v0.56 | 2026-12-04 | 核心可用版优先：真实模型 key-aware 选择（只从有 Key/keyless Provider 选 default 与 router/worker/utility/judge，`mock/echo` 仅哨兵，显式缺 Key 可操作报错，启动日志 `model/source/offline_mock`）、daemon 配置与 `providers.toml` 自动发现、移除 `SBOT_CONFIG` 误解析、CLI 自动发现安装器 `local.token`、README/示例配置同步（`f1e3c32`、`76bbacd`）；debug/release 安装器实测无 Key mock → CLI 任务 → Web 200；全量 66 个 test result / 1128 passed 绿（首次全量时 `engine_flow` 的 `healthy_long_tool_is_not_killed_by_the_watchdog` 在并发负载下超时，单独重跑 0.49s 通过，复跑全量通过）；新增核心项 C1–C4 勾选、C5 真实 Key 冒烟待做，累计勾选 114、未勾选 215 |
| v0.57 | 2026-12-04 | 桌面/移动共享 NSH app：NSH 0.8 移动 web `/m/`（7 屏、配对/收件箱/任务/审批/我的、`nsh test` 5、Rust `/m` 服务测试 4）、GPUI 桌面 `apps/desktop` 通过 `AppView` 嵌入同一 bundle（host 注入 daemon_url/token、WSLg 首帧 370ms、4 单测、Desktop workflow 构建成功）；真实 OpenCode Go `deepseek-v4.1-flash` 实测移动端创建任务 → `fs.write` → 回执撤销，R2 `shell.exec` 审批在移动端批准后执行；跨平台 CI：zip 9 / rusqlite 0.41 / libsqlite3-sys 0.39 安全升级、cargo-deny 私包路径与 chrono 窄例外、Windows `UnixStream`/doctor、macOS tunnel 竞态；CI、Security、UI（mobile job）、Desktop 四套 workflow 全绿；新增 C5/C6 与 D1–D6 勾选（D7 原生移动/推送留 M2-C），累计勾选 122、未勾选 215 |
| v0.58 | 2026-12-04 | 按 `design/SBOT.pen` 重构 NSH UI：令牌/图标/共享原语、手机五标签 11 屏（收件箱/审批详情/任务接管/项目/任务/设备/我/每日简报/回执撤销/语音/扫码配对）、桌面驾驶舱 20+ 屏（收件箱/任务/项目/监控/线程/记忆/信道/设备/回执审计/设置/Provider/策略/向量/编排器/技能/团队/运维）、≥960pt 切桌面/以下手机；桌面 QR `GET /api/pairing/{sid}/qr.svg`（sid-only，6 位码留在桌面）与手机 `pairing.claim` 公网全链路实测；Windows GPUI 构建/运行（1440×900 设计窗按屏幕自适应、SVG 图标、bundle 资源）；`nsh test` 7 passed、Rust `/m` 4 测试、QR 1 测试、Windows 桌面 CI；按本文件复选框统计：勾选 127、未勾选 220 |
