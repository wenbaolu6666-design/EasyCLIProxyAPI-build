# 更新日志

## 0.3.128-test.stepcode-client.1

- **新增 StepCode 桌面客户端接入**：本地客户端页新增 StepCode 卡片（官方标识），可检测安装状态，把指向本机网关的受管提供方「CLIProxyAPI」写入 StepCode 的 config.toml 与 models.json，支持启用、重启应用与恢复原配置。
- **网关密钥按字面量写入**：密钥中的 `$` 与开头的 `!` 会被转义，避免被 StepCode 配置解析器当作变量展开导致鉴权失败。
- 此版本用于在最新 dev（含额度查询页提供方标签）基础上独立验证 StepCode 客户端接入。日常使用可继续使用正式版。
