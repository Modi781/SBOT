# 安全与依赖审计

本目录维护 M1 安全评审材料。威胁模型、授权矩阵、残余风险和 M2 E2EE 预研见
[`THREAT-MODEL.md`](THREAT-MODEL.md)。本地优先、遥测、诊断确认、保留期、导出/删除
矩阵与数据主体请求清单见 [`PRIVACY.md`](PRIVACY.md)。

## 本地命令

在仓库根目录执行：

```bash
# RustSec 漏洞公告
cargo audit

# 许可证、公告、依赖禁令与来源策略（配置见 deny.toml）
cargo deny check --all-features

# 工作区与历史中的密钥扫描（安装 gitleaks 后）
gitleaks detect --source . --redact

# CycloneDX SBOM；优先 cargo-sbom / cargo-cyclonedx，缺失时回退 cargo metadata
scripts/sbom.sh
```

`scripts/sbom.sh` 的行为：

- 如果安装了 `cargo sbom`，执行 `cargo sbom --output sbom.cdx.json`；
- 否则如果安装了 `cargo cyclonedx`，执行
  `cargo cyclonedx --format json --output sbom.cdx.json`；
- 否则从 `cargo metadata --format-version 1 --locked` 生成确定性 JSON 清单
  （`name`、`version`、`license`、`source`），并写入
  `"generator": "cargo-metadata-fallback"` 标记。缺少可选工具不会使门禁失败；
- 打印输出路径与包数量，生成文件 `sbom.cdx.json` 已被 `.gitignore` 忽略。

CI 在 `.github/workflows/security.yml` 中保留 `cargo audit`、gitleaks、`cargo deny`
三个 job，并新增 `sbom` job：运行脚本、校验 JSON 至少包含一个包，并把
`sbom.cdx.json` 作为构建工件上传。

## 依赖与漏洞处置策略

1. **默认拒绝**：`deny.toml` 对漏洞公告、yanked、未知 registry/git 来源和 wildcard
   依赖默认拒绝；许可证只允许列出的宽松许可证。
2. **不允许静默忽略**：确需忽略 advisory 时，必须在 PR 中写明受影响 crate、不可达/不可
   利用的理由、补偿措施和复查日期，并在 `deny.toml` 的 `ignore` 中保留可追溯条目。
3. **升级优先**：能通过升级或替换依赖解决时，不添加忽略项；无法立即升级时优先移除
   功能或收紧调用面。
4. **SBOM 差异审阅**：依赖新增/删除/许可证变化应随 PR 审阅；发布构建保留 SBOM 工件，
   用于事后追溯。
5. **密钥扫描**：gitleaks 命中不得直接加白；先确认是否为测试假值，再使用带注释和
   过期时间的 allowlist。真实泄露按事故处理：轮换、吊销、审计影响范围。
6. **M1 残余风险**：中继可见明文（E2EE 在 M2）、同用户本地恶意软件、自签名证书信任、
   bearer token 重放窗口、Windows 沙箱未实现等，已在威胁模型第 6 节列明；新增功能不得
   在未更新威胁模型的情况下扩大这些风险。

## 安全验收

```bash
cargo test -p sbot-server --test security_acceptance
cargo test -p sbot-engine --test red_team
cargo test -p sbot-engine
```

- `security_acceptance.rs`：R2/R3 审批门禁、策略拒绝、诊断脱敏、来源标签，以及
  `secrets_are_redacted_from_tool_results_and_diagnostics`（工具错误 + 事件/审计/诊断包）。
- `red_team.rs`：工具输出注入不能自我授权、通道内容不能成为系统指令、工具/Provider
  错误与审计/回执脱敏、Provider 错误不会把明文秘密写入持久化失败状态。
