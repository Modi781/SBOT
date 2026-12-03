# ADR-0031：OpenTelemetry 追踪导出与延迟直方图

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-M2、ADR-0014、ADR-0030 |

## 背景

M1-M1 已为 Trigger→Eval→Task→Run→Tool→Model 各阶段建立了统一的 `tracing` span，
字段包含 `workspace_id`、`task_id`、`run_id`、`trace_id`。但进程内只有控制台日志，
无法把同一次 Run 的模型调用与工具调用导出到外部追踪后端。同时 `/metrics` 只有计数
（任务数、成功/失败、Token、成本、队列与错误率），没有时延分布，无法判断慢在模型、
工具还是审批等待。

OTLP 采集器属于可选基础设施：本地单机部署不应因为未安装 collector 而启动失败或
反复重连；测试也不应依赖外部服务。

## 决策

1. OTLP 导出默认关闭，仅通过环境变量启用：`OTEL_EXPORTER_OTLP_ENDPOINT` 或
   `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` 非空时构建 OTLP/gRPC（tonic）导出器；
   两者都未设置或为空白时 `otlp_provider()` 直接返回 `None`，不创建 exporter、
   不打开连接。
2. 导出的 span 就是 M1-M1 已有的业务 span，不新增一套埋点：`submit_inbound`、
   `router_eval`、`create_task_inner`、`run_worker`、`tool`、`model` 及其
   `workspace_id`/`task_id`/`run_id`/`trace_id` 字段原样进入 OTLP。Tracer 名称为
   `sbotd`，通过 `tracing-opentelemetry` 层挂接。
3. 资源 `service.name` 默认为 `sbotd`，可由 `OTEL_SERVICE_NAME` 覆盖；同时保留
   SDK 默认资源属性（如 `telemetry.sdk.*`）。导出使用 Tokio runtime 上的
   `BatchSpanProcessor`，批次发送不阻塞请求路径。
4. provider 在进程生命周期内由 `TelemetryGuard` 持有，退出时 best-effort
   `shutdown()` 刷新批次；构建或关闭失败只记录 warning/debug，daemon 继续以本地
   日志运行。
5. 控制台日志行为不变：`log.json`、`log.redact`、`RUST_LOG`/`log.level` 仍然只
   决定本地 fmt 层；OTel 层是附加层，开启导出不会改变本地输出格式或脱敏。
6. 测试不依赖 collector：不启动网络服务，只用纯函数
   `otlp_endpoint_configured(endpoint, traces_endpoint)` 验证启用条件，不修改进程
   环境变量。OTLP 写失败属于运行时降级路径，不作为测试前置条件。
7. 时延直方图使用固定毫秒桶
   `50, 100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000`，进程内以
   `LatencyRecorder`（无锁原子计数）记录。快照存非累积桶计数、`sum_ms` 与总
   `count`；不存储 `+Inf` 桶。
8. 三类样本的定义：
   - `run_latency`：Run 进入终态（Completed/Failed/Cancelled）时的墙钟时长，
     即 `now - run.started_at`。审批或等待用户输入的时间计入其中，因此它衡量的是
     端到端完成时间，而不是活跃执行时间。
   - `tool_latency`：每次工具调用实际执行（含工具内部的取消/超时）的墙钟时长。
   - `model_latency`：每次 `stream_batch` 尝试（含重试的每一次 attempt）的墙钟
     时长，成功、失败与取消都记录。
9. Prometheus 暴露为直方图：`sbot_engine_run_duration_ms`、
   `sbot_engine_tool_duration_ms`、`sbot_engine_model_duration_ms`。渲染时把
   非累积桶转为累积 `_bucket{le="..."}`，并根据总 `count` 输出
   `_bucket{le="+Inf"}`，另外输出 `_sum` 与 `_count`（单位毫秒）。
10. 超过最大有限桶（60 秒）的样本只计入 `count` 与 `sum_ms`，在渲染结果中落入
    `+Inf`；不会因为溢出而丢失。

## 后果

- 未配置 OTLP 环境变量时没有导出器、没有后台网络任务，额外开销仅是每个样本几次
  原子自增；开启后 span 批量异步发送，模型/工具路径不做同步网络调用。
- 追踪数据与本地日志共享同一组 span 字段，排障时可用 `trace_id = run_id` 在
  collector 中还原一次 Run 的模型与工具调用；OTLP 不可用或写失败不会影响任务执行。
- 测试可完全离线运行；OTLP 启用判定被抽成纯函数，避免进程级环境变量竞态。
- `/metrics` 现在同时提供计数、成功率、队列深度与三类时延分布，可直接计算
  p50/p95/p99；桶边界固定，跨进程重启不可聚合，长期趋势应由 Prometheus 等外部
  系统保留。
- Run 时延包含审批暂停，故“慢 Run”可能来自人工等待；需要区分时，应结合
  `waiting_approval` 状态与工具/模型直方图判断。
- 直方图为进程内状态，daemon 重启后归零；这与既有 `EngineMetrics` 计数器语义一致。
- OTLP 依赖默认关闭 metrics/logs 信号，只启用 trace，减少依赖面；`grpc-tonic`
  会引入 tonic/hyper 生态，构建时间与二进制体积略有增加。
