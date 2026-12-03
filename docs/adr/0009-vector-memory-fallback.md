# ADR-0009：记忆向量索引与离线回退

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | MEMORY.md §3.5/§3.7、M1-H12 |

## 背景

MEMORY.md 要求低/高两档本地向量（`multilingual-e5-small` / `Qwen3-Embedding-0.6B`）、
后台重嵌入、原子切换/回滚与 BM25 回退。模型权重下载、ONNX/GGUF 运行时与 sqlite-vec
在当前 M1 构建中尚未引入；若强行绑定会显著增加安装包与跨平台 CI 风险。

## 决策

1. 向量存储使用独立 `memory_vectors` 表，主键 `(memory_id, model_id)`（而非仅
   `memory_id`），以便新旧模型向量并存，支持切换失败回滚。
2. `EmbeddingProvider` trait + `ModelManifest`（id/dim/url/sha256/size）作为模型边界；
   `verify_model_file` 在加载前校验 SHA-256。真实 e5/Qwen 适配器只需实现该 trait。
3. 当前默认提供确定性离线 `hash-multilingual-384/512`（字符 2–4 gram 签名哈希 + L2
   归一化），用于无网络/无模型环境与测试。它是词法相似度，不是语义模型，UI/文档不得
   宣称其为 e5/Qwen。
4. 质量切换：新模型向量写入完成后才原子切换 workspace settings 的 active model；
   旧模型保留为 previous 供 `rollback`；失败保持旧 active。BM25/FTS 始终可用。
5. 检索为暴力余弦扫描（M1 规模 <=100k），先按 workspace/model 过滤；混合检索用 RRF
   k=60 合并 FTS 与向量，向量不可用/失败时返回 FTS-only 且标记 `degraded=true`。
6. 删除/归档通过 `ON DELETE CASCADE` 与显式 `remove_from_index` 从向量索引移除；向量
   内容不写入事件/审计正文，只记录 counts/ids/hash。
7. 黄金集当前为受控向量的合成验收（Recall@5=1.0），真实 200–300 条查询集需在接入
   e5/Qwen 权重后校准；README 必须标注该差异。

## 后果

- M1 可以离线运行完整记忆检索/切换/回滚路径，不因模型下载阻塞安装。
- 语义召回质量低于 e5/Qwen；这是明确的已知限制，后续替换 provider 与 ANN 索引即可，
  存储/服务/API 无需改变。
