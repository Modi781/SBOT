# ADR-0018：审计日志的导出、保留锚点与访问边界

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-F8、ADR-0014 |

## 背景

审计日志 `audit_log` 是按工作区的 SHA-256 哈希链，现有接口只能按条数读取并在从空
`prev_hash` 重算时校验。审计会持续增长，需要可查询、可导出、可保留期裁剪，同时裁剪后
仍要能证明剩余链条未被篡改。导出还可能被分享，因此不能带出令牌类字段。

## 决策

1. **读取与校验**：`audit.list` 支持 `workspace_id`/`since`/`until`（闭区间）/
   `action`（大小写不敏感子串）/`limit`，结果按链顺序（最旧在前），limit 上限 1000。
   `audit.verify` 返回 `{ok, anchor}`。两者需要 `task.read`，因此配对远程客户端可读。
2. **仅本地操作**：`audit.export` 与 `audit.prune` 与 `diagnostics.export` 一致，仅本地
   令牌/回环可调用，远程返回 40301；远程永远不能导出或删除审计。
3. **保留锚点**：新增 `audit_anchors(workspace_id PRIMARY KEY, pruned_through_ts,
   head_hash, entries_pruned, created_at)`。`audit.prune --before <RFC3339>` 在单个写事务中
   找到时间戳早于 cutoff 的最后一行，以其 `hash` 作为锚点 head、累计裁剪条数写入/更新
   锚点，然后删除该 rowid 前缀。事件日志 `events` 永不被删除。
4. **校验语义**：存在锚点时，第一条保留记录的 `prev_hash` 必须等于锚点 `head_hash`，后续
   继续逐条链接；无锚点时仍要求第一条 `prev_hash` 为空。锚点存在但没有保留记录时视为
   完整。若审计表被清空，下一笔追加会以锚点 head 作为 `prev_hash`，链条不重启。
5. **幂等**：cutoff 之前没有可裁剪记录时不写锚点、不删行，返回
   `{entries_pruned: 0, head_hash: <现有锚点或空>}`；同一 cutoff 重复调用结果一致。
6. **导出脱敏**：`audit.export --out <path>` 输出 JSON Lines，每行一个对象，字段顺序由
   serde 结构体固定。`detail` 中键名（忽略大小写及 `_`/`-`/空格）包含
   `token`、`secret`、`password`、`api_key` 的值递归替换为 `[redacted]`；RPC 的
   `audit.list` 使用同一规则。写盘前扫描本地令牌，命中即失败关闭；同目录临时文件 +
   rename，Unix 权限 0600，父目录必须存在。
7. **CLI**：`sbot audit list|verify|export|prune` 复用 `--json`、工作区与错误渲染约定。

## 后果

- 保留期裁剪不再破坏可验证性；锚点行本身需依赖本地数据库文件权限保护。
- 导出的 JSONL 中 `hash` 覆盖的是裁剪前的原始 detail，因此导出文件只用于审阅，不能
  作为可重算的链条证据；需要证据时使用 `audit.verify`/本地数据库。
- 裁剪以 rowid 前缀为边界，即使系统时钟回拨也不会在链中间制造空洞。
