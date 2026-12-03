# ADR-0011：凭据代理与 `cred://` 句柄

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-03 |
| 关联 | M1-D6、ARCHITECTURE §4.9.3、PRD §9 |

## 背景

M1 要求模型上下文只看到凭据句柄，真实密钥在策略/审批通过后由 Core 注入，并且日志、
事件、回执、诊断包都不能出现密钥。OS Keychain 适配在 M1 末/M2，当前需要可运行的本地实现。

## 决策

1. 句柄格式 `cred://provider/name`；provider/name 仅允许 `[A-Za-z0-9._-]`，其他 scheme/空段
   直接拒绝，错误只回显句柄。
2. 解析顺序：环境变量 `SBOT_CRED_<PROVIDER>_<NAME>` → 凭据文件
   `$SBOT_CREDENTIALS_FILE`/`$SBOT_DATA_DIR/credentials.toml`/`~/.sbot/credentials.toml`
   → 测试用内存表。文件必须 0600；组/其他位可读时拒绝读取，错误不回显内容。
3. `SecretString` 仅提供显式 `expose()`；Debug/Display 永远 redacted，且不实现 Serialize。
4. 工具参数在策略评估前只做 **check**（不取值）；任何 `cred://` 出现都会把有效风险提升到
   R3，触发审批 + 6 位二次确认。审批记录/回执 digest/事件保存句柄版本。
5. 密钥只在审批通过后、执行前解析并注入到工具参数的副本；工具输出、错误、模型消息、
   metadata 在执行后用已知密钥列表 + 常见 token 模式二次脱敏。
6. 审计 `credential_use` 只记录 task/run/tool/handles，不记录值；未解析/未执行的调用写
   `credential_error`。停止/取消在等待审批时不会解析凭据。
7. R3 风险上限不足时策略直接拒绝（不会被“自动批准”绕过）；这是有意行为。

## 后果

- 模型永远看不到真实密钥；审批前不会触碰密钥；日志/回执可安全分享。
- 本地凭据文件是 M1 的过渡方案；Keychain/Vault 适配器只需替换 broker 的解析后端。
- 文件名/句柄仍属于敏感元数据，UI/日志只展示句柄，不展示文件内容。
