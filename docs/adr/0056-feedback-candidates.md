# ADR-0056：反馈转为记忆候选（M2-L2）

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | M2-L2、`crates/sbot-store/src/feedback.rs`、`crates/sbot-memory/src/lib.rs`、`crates/sbot-protocol/src/methods.rs`、`crates/sbot-protocol/src/params.rs`、`crates/sbot-server/src/rpc.rs`、`crates/sbot-client/src/client.rs`、`apps/cli/src/cli.rs`、`apps/cli/src/main.rs`、`crates/sbot-server/web/app.js`、`crates/sbot-server/web/logic.mjs` |
| 范围 | 将 remember/forget/correction 反馈转换为待复核的 Memory 候选；策略与技能候选延后。 |

## 背景

反馈捕获（ADR-0048）只记录用户意图，不改变任何规则或记忆。M2-L2 需要把可操作的反馈显式转换为记忆候选，让用户在既有 Memory 复核/晋升流程中确认后才生效；同时不得静默修改硬规则，也不得在反馈未复核前直接影响任务执行。

## 决策

| 决策 | 内容 |
|---|---|
| 入口 | 新增本地 RPC `feedback.process { feedback_id }`。处理器读取反馈、做工作区归属校验，然后生成候选并标记反馈 `processed`；返回 `{ feedback, candidate: Option<Memory> }`。 |
| 反馈类型映射 | `remember`：内容 = 注释原文，类型按关键词推断（含 `prefer`/`喜欢`/`偏好` → `preference`；含 `never`/`always`/`不要`/`必须` → `constraint`；否则 `fact`），confidence `0.7`。`forget`：内容 = `Do not repeat: <注释>`，类型固定 `constraint`，confidence `0.7`。`correction`：内容 = 注释原文，类型为 `fact`，若推断为 `preference` 则用 `preference`，confidence `0.7`。`up`/`down`：返回 `BAD_PARAMS` / `feedback_not_actionable`，不创建候选。 |
| 注释必填 | `remember`/`forget`/`correction` 的注释去除首尾空白后必须非空，否则 `BAD_PARAMS` / `comment_required`；超过 2000 字符返回 `BAD_PARAMS` / `comment_too_long`。空注释不会落到 Memory 层。 |
| 候选字段 | `source = native`，`source_ref = feedback:<feedback_id>`，`sensitivity = internal`，`tier = semantic`，`state = candidate`；`title` 为内容截取前 80 字符；候选通过服务端 `MemoryService::remember` 写入，因此复用既有标题/内容/作用域校验与 `memory_created` 事件。 |
| 项目作用域继承 | 反馈带 `task_id` 且任务存在、属于同一工作区时：任务有 `project_id` → `scope = project`、`scope_id = project_id`、`project_id = Some(project_id)`；任务无项目 → Workspace/工作区 id。任务缺失、已删除或跨工作区时安全回退到 Workspace，不因历史任务丢失而失败。 |
| 仅候选、无静默变更 | 写入状态恒为 `candidate`，绝不直接 `active`、`core` 或修改策略/工具规则。候选只能通过既有 `memory.review` / `memory.promote`（本地、控制器）由用户显式批准后生效。策略候选与技能候选不在本 ADR 范围，后续单独设计。 |
| 幂等 | 反馈已是 `processed` 时直接返回元数据中的 `candidate_memory_id` 对应候选（若仍存在），不再写第二条 Memory；重复调用返回同一候选 id。`feedback.process` 先拒绝 `up`/`down`，再检查已处理状态，避免评分借已处理状态“成功”。 |
| 状态与元数据 | 新增 `Store::mark_feedback_processed(id, metadata)`：状态置 `processed`、`processed_at = now`、合并元数据（保留既有键，新键覆盖同名键），并追加 `feedback_updated` 事件。处理时写入 `candidate_memory_id` 与 `processed_by`。元数据非对象返回 `Validation` 且不改行。 |
| 审计 | 成功后最佳努力追加 `feedback_processed` 审计，记录 `feedback_id`、`candidate_memory_id`、`kind`、`task_id`（沿用反馈记录的上下文字段）；与 `feedback_recorded` 一致，审计链不包含注释正文。审计写入失败只记录错误日志，不回滚候选或反馈状态。 |
| 鉴权 | `feedback.process` 与 `feedback.update` 同级：需要 `task.write` 能力、控制器角色且仅限本地调用；远程控制器返回 `local_only`，查看者返回 `capability_denied`。token 绑定工作区时继续由 `enforce_id_scope` 与显式 `ensure_workspace_scope` 双重校验。 |
| 客户端与界面 | `SbotClient::process_feedback` 暴露新方法；CLI 增加 `sbot feedback process <id>` 并输出候选 id 与作用域。Web 任务反馈卡对 `remember`/`forget`/`correction` 且处于活动状态的行，在本地会话显示 “Process” 按钮；成功后刷新列表、显示含候选 id 与 “Review in Memory” 的提示。`up`/`down` 不显示该按钮，原有 “Processed”/“Dismiss” 保留。 |

## 后果

- 反馈处理链路仍不触碰策略、工具或硬规则；唯一副作用是一条 `candidate` 记忆，必须通过既有复核/晋升接口确认后才会影响召回。
- 用户可重复点击 “Process”，不会产生重复候选；反馈行元数据保存候选 id，便于界面和审计追溯。
- 项目任务的反馈自动落到项目分区，跨任务召回只在项目内可见；工作区级反馈保持工作区可见。
- 反馈注释超过 2000 字符被拒绝，避免把长文或日志误存为记忆；`forget` 的前缀使候选在提示词中语义明确。
- 审计只含元数据，不泄漏注释内容；代价是无法仅凭审计还原用户原话，需要读取 `feedback` 表。
- 候选生成先写 Memory 再标记反馈；若两次写入之间崩溃，重试可能产生第二条候选。当前通过状态检查和元数据候选 id 覆盖常规重试，后续如需严格原子性可引入存储事务或幂等键。
- 策略候选与技能候选仍需独立设计；本 ADR 不改变 `docs/plan/IMPLEMENTATION-PLAN.md`。
