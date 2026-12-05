# ADR-0073：执行器证书轮换与 CRL 吊销

| 项目 | 内容 |
|---|---|
| 状态 | Accepted |
| 日期 | 2026-12-05 |
| 关联 | ARCHITECTURE §4.11、ADR-0070 |

## 背景

设备首次 enroll 后，Core 只在 `devices.public_key` 保存当前证书指纹。吊销设备时更新
`devices.status = revoked` 并在 `hello` 阶段拒绝，但 TLS 层仍会接受该证书；重新 enroll
（换钥）会覆盖指纹，旧证书本身没有任何吊销记录。原计划要求证书轮换与吊销。

## 决策

1. **签发记录**：新增 `device_certificates`（migration 0022），保存 `serial`、指纹、PEM、
   签发/到期时间与 `revoked_at`。设备行仍只保存当前指纹，作为 `hello` 的权威身份。
2. **显式 serial**：签发设备证书时生成 20 字节正数 serial 并回传；CRL 按 serial 列出吊销项。
3. **轮换即吊销**：同一设备重新 enroll 时，先吊销该设备所有未吊销证书，再插入新证书。
   `ExecutorHub::enroll` 随后刷新 CRL，旧证书在下一次握手即被拒绝。
4. **CRL**：CA 用 `CrlSign` 签发 30 天有效的 CRL，落盘 `<pki_dir>/executor-crl.pem`；
   `ExecutorHub` 用 `WebPkiClientVerifier::with_crls` 重建 TLS acceptor，监听器每个新连接读取
   当前 acceptor。`device.revoke` 先标记证书吊销，再断开会话并刷新 CRL。
5. **不使用 OCSP**：本地单机部署没有稳定的 OCSP responder；CRL 由 Core 自己生成并在进程内
   校验，离线可用。若未来接入企业 PKI，可在外层代理使用同一 CRL 文件。

## 后果

- TLS 层与 `hello` 层双重校验：即使应用层漏判，吊销证书也无法建立新会话。
- 已建立的会话不会因 CRL 刷新自动断开，仍由 `device.revoke` 显式关闭。
- CRL 只包含本 CA 签发的证书；更换 CA 需要重新 enroll 全部设备。
- `allow_unauthenticated` 仍保留：无证书连接只能发送 `enroll`，且 ticket 单次有效。
