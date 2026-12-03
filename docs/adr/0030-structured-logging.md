# ADR-0030：结构化日志字段与默认脱敏

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-M1、ADR-0014、ADR-0018 |

## 背景

执行引擎的日志由各处的 `tracing` 事件组成，部分事件自带 `task_id`/`run_id`，但没有统一的
span 贯穿一次 Run；同一任务的入站、路由、建任务、模型调用与工具调用难以按
`workspace_id`/`task_id`/`run_id` 串联。错误文本、工具摘要与环境信息还可能偶然包含
`token=`、`Bearer`、`sk-…` 等凭据，直接写入终端或日志文件会造成泄露。审计日志已经通过
store 的追加式哈希链独立保存，业务日志不应与审计混为一体。

## 决策

1. 统一 span 字段：业务 span 最多携带 `workspace_id`、`task_id`、`run_id`、`trace_id`
   四个关联字段，另可携带 `channel`、`trigger_id`、`thread_id`、`tool`、`model`、
   `attempt` 等只读上下文。字段使用 `tracing::field::Empty` 延迟填充，在 ID 生成或解析后
   通过 `Span::current().record(...)` 写入。
2. `trace_id` 的语义按处理阶段确定：
   - 执行阶段（`run_worker`）及其子 span（`model`、`tool`）的 `trace_id` 恒等于 `run_id`；
   - 入站触发器处理器（`submit_inbound`）与 `router_eval` 的 `trace_id` 为 `trigger_id`；
   - 建任务入口（`create_task_inner`）的 `trace_id` 为 `task_id`。
   入站阶段到执行阶段的关联仍以 `task_id` 为桥；同一 Run 内的工具与模型日志可直接用
   `trace_id` 过滤。
3. 默认输出结构化字段：`log.json = true` 时使用 `tracing-subscriber` 的 JSON 格式化器，
   span 字段随事件输出为 JSON 字段；`log.json = false` 时保留人读格式，字段同样由 span
   提供。日志级别过滤仍由 `RUST_LOG`/`log.level` 控制。
4. 业务日志默认脱敏（`log.redact = true`）：所有输出先经过 `logging::RedactingWriter`
   的逐行处理，再写入 stdout。脱敏只替换值，不删除分隔符：
   - `token=`、`password=`、`secret=`、`api_key=`、`apikey=` 不区分大小写，值在
     `&`、空白、`"`、`'`、`,`、`}`、`]` 或行尾处结束；
   - `authorization: bearer ` 与独立的 `bearer ` 标记后的值在引号、空白、逗号或大括号处
     结束；
   - `sk-`、`ghp_`、`AKIA` 前缀后至少 8 个 `[A-Za-z0-9_-]` 字符的整段令牌（含前缀）
     替换为 `[REDACTED]`；
   - `-----BEGIN` 起至行尾（JSON 字符串中至闭合引号）替换为 `[REDACTED]`。
   引号、逗号、括号保留，因此原为 JSON 的行脱敏后仍可被 `serde_json` 解析。
5. 不把敏感参数放进 span 或日志：`#[tracing::instrument]` 一律 `skip` 掉 `self`、
   请求/事件正文、工具参数、后续消息、`RunControl` 与凭据句柄；span 只记录标识符、通道
   类型、工具名、模型名等元数据。工具调用与模型调用各有一个子 span，包裹实际的
   `tools.execute` 与 `stream_batch` future。
6. 审计与业务日志分离：审计日志是 store 中追加式、哈希链保护的 `audit` 记录，用于事后
   追责与导出；业务日志是 `tracing` 输出，可丢失、可轮转。脱敏 writer 只作用于业务
   日志，不读取、不修改审计记录，也不替代审计中的凭据治理。
7. `log.redact = false` 可显式关闭脱敏，仅用于受控的本地排障；默认值由
   `LogConfig::default()` 提供为 `true`，旧配置文件缺少该字段时同样默认为 `true`。

## 后果

- 同一 Run 的 worker/model/tool 日志共享 `trace_id = run_id`，可与 `workspace_id`、
  `task_id` 一起过滤；入站与路由阶段通过 `trigger_id`、`task_id` 反查。
- JSON 日志保持机器可读，脱敏不会破坏引号、逗号或括号；解析失败的输入按有损 UTF-8
  写出，不会阻塞日志。
- 脱敏是尽力而为的模式匹配，不是完整的秘密检测：未被上述标记覆盖的自由文本仍可能泄露。
  真正的凭据治理仍依赖 credential broker、句柄替换与审计链；该 writer 只是最后一道
  防线。
- 逐行缓冲会引入很小的延迟与内存开销；`flush` 会处理缓冲区中的残余半行，避免日志丢失。
- 模式匹配可能产生误报（例如正文中出现 `bearer ` 或 `sk-` 前缀），代价是多余替换为
  `[REDACTED]`，不影响日志结构。
- 审计记录与业务日志保持独立：日志轮转、级别调整或脱敏开关都不会改变审计链，反之
  审计导出也不会把业务日志混入诊断包。
