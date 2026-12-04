# ADR-0065：核心可用版的模型选择与配置自动发现

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-04 |
| 关联 | 核心可用版 C1/C2/C3、`crates/sbot-model/src/config.rs`、`crates/sbot-daemon/src/model_bootstrap.rs`、`crates/sbot-daemon/src/config.rs`、`crates/sbot-daemon/src/main.rs`、`apps/cli/src/token.rs`、`README.md`、`config/*.example.toml` |
| 范围 | 真实 Provider 的默认模型/角色选择、daemon 与 Provider 配置发现、显式模型校验、mock 回退边界、安装后 CLI 令牌发现。不包含 Keychain、动态模型发现、模型质量排序或远程配置下发。 |

## 背景

代码已支持四协议与五家 P0 Provider，但“安装后直接能用”仍有三处阻塞：

1. `GatewayConfig::defaults()` 固定把 `default_model` 与 router/worker/utility/judge 指向 `opencode-go/...`。只要机器上存在**任意** Provider Key（例如只有 `OPENAI_API_KEY`），daemon 就会构建真实网关，但任务仍调用 opencode-go 并因缺 Key 失败。
2. `model_bootstrap` 把 `SBOT_CONFIG` 当作 Provider 注册表解析，而 `SBOT_CONFIG` 实际是 `sbotd` 的 daemon 配置路径；同时安装器写入的 `~/.config/sbot/sbot.toml` 和 `providers.toml` 不会被自动发现。
3. 安装器把数据目录放在 `~/.local/share/sbot`，CLI 只查找 `$SBOT_DATA_DIR` 与 `~/.sbot`，安装后 `sbot task list` 找不到本地令牌。

这些问题会让“功能齐全”的版本在真实环境里表现为“启动成功但任务必失败”或“CLI 连不上”，因此优先修复，而不是继续增加附加功能。

## 决策

| 决策 | 内容 |
|---|---|
| `mock/echo` 语义 | 在 `[model].default_model` 中，`mock/echo` 仅表示“没有显式指定模型”。存在可用 Provider Key 时选择真实模型；只有 `--mock` 或没有任何可用 Key 且 `mock_if_missing=true` 时才使用离线 mock。显式写入 `provider/model` 则表示用户要求固定该模型。 |
| Provider 配置来源 | 仅来自 `[model].config_path`（支持 `~` 展开）或自动发现的 `providers.toml`。`SBOT_CONFIG` 只用于 daemon TOML，永不被解析为 Provider 注册表。 |
| Provider 自动发现 | `[model].config_path` 未设置时，按 `$XDG_CONFIG_HOME/sbot/providers.toml` → `~/.config/sbot/providers.toml` → `~/.sbot/providers.toml` 取第一个存在的文件。旧 README 曾引导用户复制到 `~/.sbot/providers.toml`，因此保留该位置以兼容既有安装。 |
| Daemon 配置发现 | 未传 `--config`/`SBOT_CONFIG` 时，按 `$XDG_CONFIG_HOME/sbot/sbot.toml` → `~/.config/sbot/sbot.toml` → `~/.sbot/config.toml` 取第一个存在的文件；显式路径永不回退到发现。启动日志记录实际加载的路径。 |
| 可用性定义 | Provider 可用 = `auth = "none"`（本地/keyless 服务）或 `resolved_api_key()` 返回非空值。仅检查配置是否存在，不在启动时发起网络请求。 |
| 内置默认的选择 | 只在 `GatewayConfig::defaults()` 的五个 P0 预设内，过滤出可用 Provider，取第一个带模型的 Provider 的第一个模型作为 `default_model`，并把 router/worker/utility/judge 全部映射到该模型。没有可用 Provider 时进入 mock/报错分支。显式配置文件不走该重映射。 |
| 显式模型校验 | `--model`/`SBOT_MODEL`、`[model].default_model`、role override 先按完整 Provider 目录解析（支持 `provider/model`、唯一模型 id、角色名）；Provider 无 Key 时启动失败，错误包含缺失的环境变量与当前有 Key 的 Provider 列表。显式模型缺 Key 时**不会**静默回退到 mock。 |
| Mock 回退 | 仅当没有任何可用 Provider 且 `mock_if_missing=true` 时回退；`mock_if_missing=false` 时返回 `NoProvider`，并列出可设置的 `*_API_KEY`。`--mock` 始终优先。 |
| 启动可观测 | `model gateway ready` 日志包含 `model`、`source`（`config:<path>`/`defaults`/`mock`）与 `offline_mock`；不记录 Key、Key 值或完整配置。 |
| CLI 令牌发现 | 顺序为 `--token`/`SBOT_TOKEN` → `$SBOT_DATA_DIR/local.token` → `~/.sbot/local.token` → `$XDG_DATA_HOME/sbot/local.token` → `~/.local/share/sbot/local.token`。第一个可读文件生效；空文件不回退到更低优先级位置，避免误用陈旧令牌。 |
| 文档与示例 | README 的真实模型步骤改为“设置任一 P0 Key 即可”，删除会误导的 `cp providers.example.toml` 步骤；示例配置说明 `mock/echo` 哨兵与自动发现路径；明确 mock/echo 不产生工具调用，审批/撤销需真实模型。 |

## 后果

- 只有 OpenAI Key 的机器会得到 `openai/gpt-6.1-sol`，只有 DeepSeek Key 会得到 `deepseek/deepseek-flash`，角色全部指向可用模型；任务不再因为默认指向 opencode-go 而必然失败。
- 显式配置保持可预测：配置文件指定了某个默认模型时，不会因为另一个 Provider 有 Key 就被悄悄改写；缺 Key 会直接失败并给出修复命令。
- 自动发现降低了安装后的手工步骤：`sbotd` 不带参数即可读取安装器配置，`sbot` 不带 `SBOT_DATA_DIR` 即可找到安装器令牌。
- 旧环境如果已有 `~/.sbot/providers.toml` 且只配置了部分 Key，会从“被忽略”变为“被加载”，若文件默认模型缺 Key 会启动失败；错误信息会指出缺失的变量。这是有意用显式失败替代隐式错误路由。
- 自动选择只覆盖五个 P0 预设；P1 厂商（Ollama、OpenRouter、通义、Moonshot、GLM、SiliconFlow、火山）仍需 `providers.toml` 或 `--model`，避免在未配置目录时猜测模型。
- 角色质量未做排序：所有角色复用一个可用模型，优先保证“能跑通”；后续可在 Provider 内按成本/能力/角色选择更合适的模型，不改变本 ADR 的可用性规则。
- 本 ADR 不修改 `docs/plan/IMPLEMENTATION-PLAN.md` 的既有勾选项；核心可用版进度由计划顶部 C1–C5 单独跟踪。
