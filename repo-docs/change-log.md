# 指南变更日志 (Change Log)

本页记录 `repo-docs/` 指南的创建、重大结构同步与对应的验证情况；阅读主流程请前往[指南首页](README.md)。

| Timestamp | Request | Actions | Verification | Result |
| --- | --- | --- | --- | --- |
| 2026-12-02 20:08 CST | 建立初始仓库中文理解指南 | 基于已通过三轮安全/绕过/冲突/性能审查的源码建立完整 Standard 包：`README.md`、`walkthroughs/one-real-run.md`、`code-map.md`、`modules/`（2 篇）、`references/`（2 篇）及 `glossary.md`。 | `validate_repo_docs.py repo-docs --repo-root .`；全套 Rust/Shell/WebUI/NDK 构建已核验 | 已建立（Synced through 76377db） |
| 2026-12-02 20:45 CST | 新增 WebUI 快捷配置卡片、APP 卡片式名单选择与系统应用显隐切换 | 同步更新 `code-map.md` 与 `modules/module-lifecycle-and-webui.md`，补充 `enrichAppMeta` / `getAppIconUrl`、首页快捷配置卡及系统应用显隐与排序菜单交互边界。 | `node --test tests/webui.test.mjs`、`validate_repo_docs.py repo-docs --repo-root .`、全套构建与跨解释器测试 | 已更新（Synced through 100d330） |
| 2026-12-02 21:50 CST | 独立循环代码审查、修复与交叉复审 | 同步用户/显示屏字段、可信任务归属及结构化字段解析、动态保护与查询失败、执行前取消复核、配置/日志锁、幂等 WebUI 写入及构建/许可边界；旧基线未覆盖的组合以新增回归为准。 | Rust 53/53 与零告警检查、WebUI 10/10、Shell 11 组 × 3 种实际解释器、ShellCheck、NDK ABI 断言、静态 ARM64 正式构建、ZIP 内容/权限/校验和、元数据与许可清单检查；指南结构校验通过（0 error，7 项既有提示） | 已同步（Synced through 7f5c74e） |
| 2026-12-02 22:45 CST | 修复构建输入、Release 与 module.prop 版本不一致 | 共享版本解析，staging 写入 version/versionCode、编译环境注入 daemon 版本；贯通工作流并只校验上传本次精确 ZIP，保留源码模板。 | 版本契约 8 组 × 3 Shell、ShellCheck、Rust 53/53 与零告警检查；稳定/预发布/默认 ARM64 ZIP 与 QEMU --version、工作流 metadata 与发布前校验、指南 0 错误 | 已同步（Synced through 7f5c74e） |
| 2026-12-02 22:57 CST | 准备以修复后的提交替换 v1.2.0 发行 | 同步源码 module.prop 为 v1.2.0 / 10200，Cargo.toml / Cargo.lock 为 1.2.0，并更新双语构建示例及辅助工具记录；构建覆盖仍只写 staging。 | Rust 53/53 与全目标零告警检查、版本契约 8 组 × 3 Shell、ShellCheck；默认 v1.2.0 静态 ARM64 ZIP 完整性、包内版本/工具链记录及 QEMU --version 已核验；不代表真机刷机验收 | 源码默认版本与发行目标一致（Synced through 7f5c74e） |
| 2026-12-02 23:41 CST | 将 WebUI 策略改为页面暂存、统一应用与显式刷新 | 同步六字段草稿、一次 CAS 保存、幂等重试、冲突与刷新保留边界；配置来源校验统一 Unicode 空白与 UTF-8 语义，旧接口保持兼容并拒绝损坏文本。 | Node 20/20、三种实际 Shell 全套、ShellCheck；独立边界复验及 Rust/QEMU 解析对照；真实 API 到 Shell 与 headless Edge 交互通过；GitHub Checks 46920110098 完整测试及 ARM64 打包通过 | 已签名推送并同步（Synced through 185dad0）；真机交互另行验收 |
| 2026-12-03 00:05 CST | 明确划卡指移除最近任务卡片，停指设置页同级包级强行停止 | 核实 AOSP 单卡请求到 finish/destroy 日志链，保留精确 TaskRemoved 补充；同步普通前后台不触发、原任务归属、生命周期去重、明确用户/任务的返回取消及真机 stopped 验收边界。 | Rust 57/57、全目标零告警检查、独立副本反例复现及修后定点复验；双语说明、调试命令和发行模板一致性复审，指南结构校验 0 错误 | 当前范围无确认未修问题；基于 185dad0 与本次变更同步，未代替 Android 真机验收 |
| 2026-12-03 01:16 CST | 首页移除重复策略、两页底部应用、全部名单编辑暂存、修复搜索留白 | 同步两套草稿、独立刷新与冲突、待改明细/撤销、双名单 CAS 与中断恢复、专用读写锁和提交点 inotify；补充容量与成功保存规范化边界。 | WebUI 28/28 与独立功能复审；真实 Edge 三视口及交互、真实 API→Shell 8 项/16 命令；Rust 61/61、全目标零告警、Shell 事务故障注入与跨解释器复验、NDK 静态 ARM64 打包 | 已同步（Synced through 7b57ac0，并覆盖本次变更）；浏览器搜索容器由 200px 恢复为 40px，未代替 Android 宿主验收 |
