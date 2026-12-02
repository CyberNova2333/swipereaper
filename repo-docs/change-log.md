# 指南变更日志 (Change Log)

本页记录 `repo-docs/` 指南的创建、重大结构同步与对应的验证情况；阅读主流程请前往[指南首页](README.md)。

| Timestamp | Request | Actions | Verification | Result |
| --- | --- | --- | --- | --- |
| 2026-12-02 20:08 CST | 建立初始仓库中文理解指南 | 基于已通过三轮安全/绕过/冲突/性能审查的源码建立完整 Standard 包：`README.md`、`walkthroughs/one-real-run.md`、`code-map.md`、`modules/`（2 篇）、`references/`（2 篇）及 `glossary.md`。 | `validate_repo_docs.py repo-docs --repo-root .`；全套 Rust/Shell/WebUI/NDK 构建已核验 | 已建立（Synced through 76377db） |
| 2026-12-02 20:45 CST | 新增 WebUI 快捷配置卡片、APP 卡片式名单选择与系统应用显隐切换 | 同步更新 `code-map.md` 与 `modules/module-lifecycle-and-webui.md`，补充 `enrichAppMeta` / `getAppIconUrl`、首页快捷配置卡及系统应用显隐与排序菜单交互边界。 | `node --test tests/webui.test.mjs`、`validate_repo_docs.py repo-docs --repo-root .`、全套构建与跨解释器测试 | 已更新（Synced through 100d330） |
