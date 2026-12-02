# 文档可读性审查记录 (Quality Review)

本页对中文 `repo-docs/` 指南进行读者视角模拟与质量自审，记录理解路径、边界呈现以及尚未在实体设备上实测的局限。对本页覆盖细节有疑问时，可追溯至[源码证据台账](source-evidence.md)或回到[指南首页](../README.md)。

## Reader Simulation

| Reader question | Answer from the guide |
| --- | --- |
| What real path is followed? | 用户在最近任务中划掉应用卡片后，经开机预热的 `TaskMap` 映射、`logcat` UID 鉴权、`wm_task_removed` 原因过滤、`Condvar` 防抖等待、二次前台与音频检查，最终调用 `am force-stop` 并记入 `history.tsv`。 |
| What is hard or non-trivial? | 不能在收到任务移除事件后直接强停：必须过滤非系统进程伪造的 `EventLog` 事件、排除画中画或内部销毁原因，并在防抖期内取消用户切回前台的应用，同时避免跨进程文件锁竞态和低版本 `dumpsys audio` 缺少包名字段造成的误杀。 |
| What changes at each phase? | 启动阶段初始化配置与最近任务表；事件阶段过滤并维护 `(user_id, package)` 映射与前台态；调度阶段生成带取消代数的延迟条目；执行阶段产出强停或跳过原因并更新 `history.tsv`、`swipereaper.log` 与 `state.json`。 |
| Where would I change this behavior? | 事件解析与音频反查在 `daemon/src/events.rs`；保护名单在 `daemon/src/guard.rs`；延迟调度与缓存策略在 `daemon/src/scheduler.rs`；脚本锁与 JSON 桥在 `module/lib/common.sh` 与 `module/control.sh`；前端名单路由在 `module/webroot/app.mjs`。 |
| Where do assumptions stop? | 若设备端 `logcat` 不支持 `-v threadtime,uid`，模块会保持鉴权要求而不接收旧格式，或某些未覆盖 OEM ROM 使用全新划卡 `reason`，需依赖真机抓包确认；此外主机侧测试用 Mock 替代了真实 Android Binder 与管理器宿主。 |
| What would prove this explanation wrong? | 若在真机上执行 `logcat -b events -v threadtime,uid` 时看到系统 `wm_task_removed` 格式与 `events.rs` 假定字段顺序不符，或 `am force-stop --user` 退出码异常，则可立即证伪对应解析/执行段落。 |
| What would a careful newcomer ask next? | “为什么 `whitelist` 模式下开启允许强停系统应用后，系统应用要去 `blacklist.txt` 管理而不是留在 `whitelist.txt`？”——已在[Root 生命周期脚本与 WebUI 桥接](../../repo-docs/modules/module-lifecycle-and-webui.md)的对照表中解释清楚。 |
| How can I verify it? | 本地运行 `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml`、`sh tests/shell_test.sh` 与 `node --test tests/webui.test.mjs`；真机侧按 `README.md` 清单执行 `logcat` 与 `dumpsys` 核查。 |

## Review Audit

| Review question | Result | Evidence | Follow-up |
| --- | --- | --- | --- |
| 读者能否用一句话复述主流程的难点？ | 通过 | [一次真实划卡的端到端运行跟踪](../walkthroughs/one-real-run.md) 开篇明确点出 UID 鉴权、内部迁移排错、切回取消与音频豁免压力 | 无需调整 |
| 隐藏源码链接后主流程是否仍能读懂？ | 通过 | 每个 `## Step N` 均先交代触发输入、状态流转与下游依赖，再用源码路径作证据 | 无需调整 |
| `code-map.md` 是否覆盖全部自研目录并标明排除项？ | 通过 | [第一方代码责任地图](../code-map.md) 列出 `daemon/`、`module/`、`module/webroot/`、`tests/` 及排除项 `vendor/`/`dist/`/`target/` | 无需调整 |
| 关键边界、拒绝路径与回退逻辑是否均有实据？ | 通过 | [事件流鉴权、防抖与保护机制](../modules/event-stream-and-guard.md) 与 [Root 生命周期脚本与 WebUI 桥接](../modules/module-lifecycle-and-webui.md) 均给出多例正反对照表 | 保持同步 |
| 证据台账是否覆盖多轮审查并说明未实机验证边界？ | 通过 | [源码证据台账](source-evidence.md) 记录 Pass 1 / Pass 2 遍历与真实 Android 设备的差距说明 | 真机测试后补充实测备注 |
