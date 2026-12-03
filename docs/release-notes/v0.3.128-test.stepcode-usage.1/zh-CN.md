## 新增

- **用量统计支持 StepCode**：Agent Usage 新增 StepCode 数据源，自动读取 StepCode 会话目录（支持 `STEP_CODING_AGENT_SESSION_DIR` 环境变量与配置里的 `sessionDir`），把会话 token 用量计入统计，并在来源列表与品牌图标中显示 StepCode。
- **会话去重**：fork 产生的重复会话条目会按 StepCode 条目 ID 去重，避免同一用量被重复计数。

此版本为测试构建，仅用于在最新 dev（含额度查询页提供方标签）基础上验证 StepCode 用量导入，日常使用请继续使用正式版。
