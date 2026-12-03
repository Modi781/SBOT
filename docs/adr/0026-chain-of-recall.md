# ADR-0026：多跳链式召回与稳定引用 ID

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-H6、ADR-0022 |

## 背景

ADR-0022 的情节记忆只做一跳链式召回：给定 task id 返回该任务、其全部 Run 与同 Thread
的兄弟任务。模型在复用历史经验时仍缺少可逐跳追溯的引用关系：从任务到交付物、审批、
来源记忆与触发器没有稳定的标识，Prompt 中也不能直接引用这些对象，只能重新检索或猜测。

## 决策

1. 链式召回输出引用图：`EpisodeChain` 增加 `nodes`、`edges` 与 `truncated`。节点字段为
   `id`/`kind`/`title`/`depth`，边为 `from`/`to`/`relation`；原 `task`/`runs`/`related`
   字段与序列化保持不变。
2. 节点与边使用稳定前缀 ID：`task:<id>`、`run:<id>`、`thread:<id>`、`trigger:<id>`、
   `artifact:<id>`、`approval:<id>`、`memory:<id>`。`<id>` 为领域 ID 的 Display 形式，
   跨进程、跨运行稳定，可直接回填到召回入口。
3. 遍历为从根任务出发的 BFS：默认深度 2，允许 1-3，节点上限 100。深度达到上限的节点
   作为叶子保留但不展开；命中深度或节点上限时 `truncated = true`。
4. 关系集合固定为：`has_run`、`in_thread`、`produced`、`approved`、`derived_memory`、
   `triggered_by`、`sibling_task`。Thread 作为轮毂：其触发器与同线程兄弟任务记在
   Thread 节点自身的深度，兄弟任务在下一深度继续展开，从而支持多跳而无需额外一跳。
5. 记忆与任务的关联来自 `Memory.source_ref`：解析为当前任务 id 或该任务某个 Run id 时，
   建立 `derived_memory` 边；无法解析的来源不进入图。
6. 遍历仅限同一工作区：Run、Artifact、Approval、Memory 均按任务/工作区读取，Thread 只
   展开本线程的触发器与任务，不构建跨工作区引用图。
7. 节点标题保持脱敏：任务标题、Run 模型或状态、Artifact URI、审批工具名、记忆标题、
   触发器文本前 80 字符；不包含 Prompt 正文、工具参数或凭据。
8. `context_block` 在每条情节行内联稳定 ID（`task:`、`thread:`、`run:`、`artifact:`），
   模型可据此逐跳调用 `memory.episodes`/`memory_get`；渲染总长度仍受 2,000 字符上限。
9. RPC `memory.episodes` 增加可选 `depth`，返回 `nodes`/`edges`/`truncated`；CLI
   `sbot memory episodes --task <id> --depth <n>` 输出图规模与截断状态。

## 后果

- 模型与用户可以从一个任务逐跳走到 Run、交付物、审批、来源记忆、触发器与兄弟任务，
  每跳都有稳定 ID 可引用，召回结果可解释、可追溯。
- 深度与节点上限约束了上下文规模，但更深遍历仍可能因图增长而触及上限；此时
  `truncated` 明确指示结果不完整。
- BFS 顺序、节点与边去重均基于稳定的存储查询顺序与有序集合，重复调用结果一致。
- 仍不构建跨工作区图谱；跨项目授权后的图谱合并留待 M2。
