# 更新日志

## v0.3.125-test.step-plan-native.20261202.3（2026-12-02）

- Step Plan 凭据卡和额度页显示专用图标、套餐和积分余额。
- 从已授权的 Step Plan 账号读取支持聊天的模型；默认渠道只展示带 Step Plan 前缀的一份模型列表，排除项适用于该渠道。
- Windows 测试包的配套内核使用独立测试版本和归档名，部署时可与旧内核归档区分。

## v0.3.125-test.step-plan-native.20261202.2（2026-12-02）

- 在标准和简易 OAuth 页面新增内置 Step Plan 登录。阶跃账号授权完成后，可在 CPA 中选择 `step-plan/step-5`。
- Windows 测试包内置配套 CLIProxyAPI 内核。建议用于验证登录、流式输出和订阅积分扣减。
