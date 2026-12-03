# 文档可读性审查记录 (Quality Review)

本页对中文 `repo-docs/` 指南进行读者视角模拟与质量自审，记录理解路径、边界呈现以及尚未在实体设备上实测的局限。对本页覆盖细节有疑问时，可追溯至[源码证据台账](source-evidence.md)或回到[指南首页](../README.md)。

## Reader Simulation

| Reader question | Answer from the guide |
| --- | --- |
| What real path is followed? | 用户在最近任务中划掉应用卡片后，从可信 finish/destroy 中识别明确移除请求，精确 TaskRemoved 原因作为补充；经原任务归属校验、生命周期去重、`Condvar` 防抖与前台/策略/音频保护后，调用指定用户的包级 `am force-stop`，并尝试记录命令结果。 |
| What is hard or non-trivial? | 不能在收到任务移除事件后直接强停：必须过滤非系统进程伪造的 `EventLog` 事件、排除画中画或内部销毁原因，并在防抖期内取消用户切回前台的应用，同时避免跨进程文件锁竞态和低版本 `dumpsys audio` 缺少包名字段造成的误杀。 |
| What changes at each phase? | 启动阶段初始化配置与最近任务表；事件阶段过滤并维护 `(user_id, package)` 映射与前台态；调度阶段生成带取消代数的延迟条目；执行阶段产出强停或跳过原因并更新 `history.tsv`、`swipereaper.log` 与 `state.json`。 |
| Where would I change this behavior? | 事件解析与音频反查在 `daemon/src/events.rs`；保护名单在 `daemon/src/guard.rs`；延迟调度与缓存策略在 `daemon/src/scheduler.rs`；脚本锁与 JSON 桥在 `module/lib/common.sh` 与 `module/control.sh`；前端名单路由在 `module/webroot/app.mjs`。 |
| Where do assumptions stop? | 若设备端 `logcat` 不支持 `-v threadtime,uid`，模块会保持鉴权要求而不接收旧格式，或某些未覆盖 OEM ROM 使用全新划卡 `reason`，需依赖真机抓包确认；此外主机侧测试用 Mock 替代了真实 Android Binder 与管理器宿主。 |
| What would prove this explanation wrong? | 对照实际 Home、切应用和划卡序列，若正式 finish/destroy 移除原因或 TaskRemoved 包装与解析约定不符，则不能沿用该 ROM 的识别结论；命令成功后还应在目标用户下核对 stopped 状态和设置按钮，退出码本身不能替代真机结果。 |
| What would a careful newcomer ask next? | “为什么 `whitelist` 模式下开启允许强停系统应用后，系统应用要去 `blacklist.txt` 管理而不是留在 `whitelist.txt`？”——已在[Root 生命周期脚本与 WebUI 桥接](../../repo-docs/modules/module-lifecycle-and-webui.md)的对照表中解释清楚。 |
| How can I verify it? | 本地运行 `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml`、`sh tests/shell_test.sh` 与 `node --test tests/webui.test.mjs`；真机侧按 `README.md` 清单执行 `logcat` 与 `dumpsys` 核查。 |

## Review Audit

本轮代码安全与可靠性结果另见[2026-12-03 循环审查报告](../modules/security-and-reliability-review-2026-12-03.md)。指南已同步严格策略来源、内部暂停/恢复、legacy 与初始化名单锁、异常卸载、退出唤醒、损坏历史保留及构建互斥/原子发布，并继续区分宿主验证与 Android 真机结果。

| Review question | Result | Evidence | Follow-up |
| --- | --- | --- | --- |
| 读者能否用一句话复述主流程的难点？ | 通过 | [一次真实划卡的端到端运行跟踪](../walkthroughs/one-real-run.md) 开篇明确点出 UID 鉴权、内部迁移排错、切回取消与音频豁免压力 | 无需调整 |
| 隐藏源码链接后主流程是否仍能读懂？ | 通过 | 每个 `## Step N` 均先交代触发输入、状态流转与下游依赖，再用源码路径作证据 | 无需调整 |
| `code-map.md` 是否覆盖全部自研目录并标明排除项？ | 通过 | [第一方代码责任地图](../code-map.md) 列出 `daemon/`、`module/`、`module/webroot/`、`tests/` 及排除项 `vendor/`/`dist/`/`target/` | 无需调整 |
| 关键边界、拒绝路径与回退逻辑是否均有实据？ | 通过 | [事件流鉴权、防抖与保护机制](../modules/event-stream-and-guard.md) 与 [Root 生命周期脚本与 WebUI 桥接](../modules/module-lifecycle-and-webui.md) 均给出多例正反对照表 | 保持同步 |
| 证据台账是否覆盖多轮审查并说明未实机验证边界？ | 通过 | [源码证据台账](source-evidence.md) 记录 Pass 1–5 源码遍历、独立复查及与真实 Android 设备的差距 | 真机测试后补充实测备注 |
| 两页草稿的保存与刷新范围能否分清？ | 通过 | [Root 生命周期脚本与 WebUI 桥接](../modules/module-lifecycle-and-webui.md) 明确底部操作只处理本页，顶栏刷新保留两份草稿；名单已应用路由变化、手动项摘要和撤销均有交互证据 | 28 项 WebUI 回归与独立复查、三视口真实浏览器通过 |
| 双名单保存是否交代一致性与失败边界？ | 通过 | [生命周期与 WebUI 指南](../modules/module-lifecycle-and-webui.md) 说明专用名单锁、旧完整快照、提交点事件、中断恢复、无 flock 拒绝、成功保存规范化及断电持久性未验证 | Rust / Shell 故障注入和真实 API→Shell 合同验证；不声称真机重载已确认 |
