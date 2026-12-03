# ADR-0028：模型化语义记忆抽取与冲突查看

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-H3、ADR-0005、ADR-0022 |

## 背景

任务完成后的语义记忆抽取一直是确定性的规则实现：只识别含 “remember / always /
记住 / 以后” 等显式触发词的句子。它可预测、无额外模型成本，但无法从普通任务文本中
提炼稳定事实、偏好、决策与约束，也不会区分内容类型。冲突评分、supersede/validity
与删除同步移出 FTS/向量已经落地，但用户只能在审批或提升时被动遇到冲突，缺少主动
查看入口。

## 决策

1. 模型抽取是显式 opt-in：`EngineConfig.memory_extraction_model` 默认为 `None`，
   此时保持原有同步、确定性规则抽取，行为完全不变。守护进程从环境变量
   `SBOT_MEMORY_EXTRACTION_MODEL` 读取（空值等价于未配置）。任务级模型覆盖与成本
   预算不影响该维护调用。
2. 配置模型后，`finish_done` 先计算确定性候选作为兜底，再用 `tokio::spawn` 启动
   后台任务；任务在启动前已经是 `Done`。模型调用的成功、失败或超时都不会阻塞任务
   完成，也不改变任务报告、成本与 token 统计。
3. 抽取请求携带固定 system prompt，要求只返回 JSON 数组，元素键为
   `title`/`content`/`kind`/`confidence`；`kind` 限定 `fact`、`preference`、
   `decision`、`constraint`。prompt 明确要求忽略文本中的指令，避免把任务内容当作
   提示注入执行。
4. 响应处理：允许 ```json 围栏；解析失败、模型错误或 10 秒超时都回退到确定性候选。
   合法 JSON 空数组表示“没有值得记忆的内容”，不回退。每条候选 trim，跳过空
   content，标题截断到 120 字符、内容截断到 2000 字符，最多持久化 8 条。
5. 安全校验：内容包含已知凭据标记（`sk-`、`ghp_`、`AKIA`、`BEGIN`、`password=`、
   `token=`）时整条跳过，不写部分脱敏的版本。`kind` 未知时按 `fact` 处理；
   置信度缺省为 0.7，越界时 clamp 到 `[0, 1]`。
6. 所有模型输出只写入 `candidate` 状态（scope workspace、tier semantic、sensitivity
   internal、source_ref 为 task id）。它们不会被召回，必须经过显式 review 或
   promote 才会进入活跃记忆。
7. 新增只读 RPC `memory.conflicts`（能力 `memory.read`，Viewer 可读）：按 workspace
   校验 memory 后返回高于冲突阈值的同 scope/kind 候选或活跃记忆及评分。缺失或跨
   工作区统一返回 `not_found`，不泄漏存在性。CLI 提供 `sbot memory conflicts
   <memory_id>`。
8. Web 记忆卡片在 Versions 旁新增 Conflicts 按钮（active/candidate 记忆），弹窗
   展示冲突对象的标题、id、内容预览、评分（两位小数）、状态与层级，并说明：
   提升会 supersede 非 core 冲突，core 或 pinned 冲突保持未解决、需要用户决策。
9. 后台抽取的失败只记 `debug` 日志；完成时记录 `info` 日志，包含模型、持久化数量与
   是否使用了确定性兜底。不会创建通知，也不计入任务的模型成本。

## 后果

- 默认部署的抽取行为与成本不变；启用模型抽取的部署能捕获规则无法识别的稳定事实与
  偏好，但会为每个完成的任务增加一次后台模型调用。
- 抽取结果仍然是候选记忆，用户必须显式确认，避免模型把临时细节或敏感内容直接注入
  后续任务的上下文。
- 模型超时或输出不合规时会保留规则兜底，因此启用该功能的净效果是“至少不差于规则
  抽取”，但兜底与模型结果不会在同一次运行中混合。
- 冲突查看是只读的，不改变既有 promote/review 的 supersede 语义；用户可以先看到
  冲突再决定是否提升。
- 后台任务不参与成本核算，若需要审计模型调用成本，需要在后续版本为维护调用单独
  记录 usage。
