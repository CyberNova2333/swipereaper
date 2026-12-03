# 源码证据台账 (Source Evidence)

本页记录本中文仓库指南对应的多轮源码与测试遍历台账，供审核各页面结论与源码事实的对应关系。

## Evidence Traversal Log

| Pass | Purpose | Inspected evidence | What changed in the model |
| --- | --- | --- | --- |
| Pass 1 | 梳理端到端主链路 | 读取 `daemon/src/{main,logcat,events,task_map,guard,scheduler,config,logger,sys}.rs` 与 `module/{service,action,uninstall,control,customize}.sh`、`module/lib/common.sh`、`module/webroot/{api.mjs,app.mjs,index.html,style.css}` | 建立了从 `logcat -b events` 到 `TaskMap`、防抖调度及 WebUI 白名单控制的初始行为模型。 |
| Pass 2 | 交叉质疑、安全边界与全目录盘点 | 复核三轮 Swarm 安全与冲突修复（`O_NOFOLLOW_FLAG` ARM64 常量修正、`threadtime,uid` 鉴权、`replay_gate_active`、`io.lock`/`.ctl.lock`、450 包优化、`MODE=whitelist + ALLOW_SYSTEM_APPS` UI 路由）、`tests/shell_test.sh`、`tests/webui.test.mjs`、`build.sh`、`ASSETS_LICENSES.md` 与 `meta.json` | 补齐了恶意 UID 伪造拦截、Android 10–12 音频 `u/pid` 兼容、`update-binary` `install_module` 调用、跨端文件锁竞争及全部第一方源码覆盖/排除边界。 |
| Pass 3 | 2026-12-02 独立循环审查与反例验证 | 三个 Agent 交换审查事件/保护、Shell 生命周期、WebUI；主审复核 scheduler/sys/config/logger 与构建。新增多用户、跨应用任务、正式字段边界、晚到取消、查询失败/截断、锁竞争、配置初始化竞争、幂等重试与进程组超时回归 | 原基线的“测试通过”未覆盖这些组合；修复后的机制与边界以当前正文和新增回归为准。 |
| Pass 4 | 2026-12-03 对齐用户的划卡与强行停止定义 | 沿 AOSP Launcher3、任务管理服务、活动退出日志到最终强停接口核对；补齐明确请求、生命周期去重及同用户原任务取消。独立副本复现容量轮换、跨应用页面恢复和缺失身份字段边界，修后原样复验 | 普通前后台切换不调度；真实请求可在最终删除丢原因时继续识别。Rust 57/57 与零告警检查通过，独立定点复验无剩余确认问题；真实 stopped 状态及 ROM 识别仍须真机验收。 |
| Pass 5 | 2026-12-03 名单暂存与页面布局调整 | 遍历两页草稿、CAS 桥接、双名单提交/恢复及守护读取；独立功能复审并使用真实 headless Edge 对照旧版与修后布局。复核名单锁不参与生命周期等待、提交点具备实际 inotify 移出事件 | 首页策略重复移除，两页底部独立应用/刷新；名单全部编辑本地暂存并可逐项撤销。28 项 WebUI 回归及三种视口交互通过；412px 旧搜索容器 200px/上下各 80px 空白，修后 40px。后端配套证据见下表，未代替 Android 宿主验收。 |

## 覆盖范围与反证检查

2026-12-03 的新一轮完整审查记录见[安全与可靠性循环审查](../modules/security-and-reliability-review-2026-12-03.md)：从 `ad3c1f0` 出发，独立阅读、隔离复现、修复及交叉复审关闭 12 类问题。第二轮继续补齐文件指纹、损坏配置、旧名单/初始化读写锁，以及构建目标类型与 HUP 清理；最终 Rust 67/67、WebUI 28/28、三种 Shell 回归与构建原例复验通过。具体执行环境、证据和平台中断边界以该报告为准。

- **已覆盖路径**：`daemon/`、`module/`（第一方脚本与 `webroot/{index.html,style.css,api.mjs,app.mjs}`）、`tests/`、`scripts/version.sh`、`build.sh`、`Makefile`、`.github/` 与根目录元数据/许可文件。
- **未深入追踪或排除路径**：`module/webroot/vendor/kernelsu.mjs` 为原样保留的第三方上游文件（`Apache-2.0`），仅核对导入接口未改写逻辑；Android 真机运行时行为（`logcat` / `dumpsys` / `am`）在未连接真机环境下通过单元测试替身（Mock）与 NDK `_Static_assert` 覆盖。
- **关键反证检查（Falsifying Check）**：若在旧版或定制 ROM 上 `logcat` 拒绝 `-v threadtime,uid` 且未输出 UID 列，[daemon/src/logcat.rs](../../daemon/src/logcat.rs) 保持 UID 鉴权要求并退避重连。若没有明确活动移除请求、最终也仅有无原因旧事件、通用 `removeTask` 或未知 `reason`，不调度强停；新增兼容必须核实该系统的完整调用路径，并对照 Home、应用切换、内部清理与实际卡片移除样本，不能只凭字符串名称放宽规则。
- **读者下一步可能追问**：若想知道 `swipe` 事件如何在代码里层层穿过各模块，可查看[一次真实划卡的端到端运行跟踪](../../repo-docs/walkthroughs/one-real-run.md)；若想查找具体更改位置，可查阅[第一方代码责任地图](../code-map.md)。

## Claim Ledger

| Claim | Evidence | Confidence | Caveat | Used by |
| --- | --- | --- | --- | --- |
| 守护进程零轮询监听事件并按系统 UID `1000`/`system` 鉴权 | `daemon/src/logcat.rs` (`run_event_loop`)、`daemon/src/events.rs` (`parse_trusted_event_line`) 及对应单元测试 | 已确认 | 依赖设备 `logcat` 支持 `-v threadtime,uid`；不提供无 UID 的降级执行路径 | `README.md`, `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
| `TaskMap` 上限为 512 条并采用 `VecDeque` LRU 淘汰 | `daemon/src/task_map.rs` (`DEFAULT_MAX_TASKS`, `TaskMap::upsert`) 与 `task_map::tests` | 已确认 | 无 | `README.md`, `walkthroughs/one-real-run.md`, `code-map.md` |
| `O_NOFOLLOW`、非阻塞/关闭执行标志及 `sigaction` / `pollfd` 布局经 ARM64 NDK r27 编译断言核验 | `daemon/src/sys.rs` (`0o100000` on `aarch64`) 与 `aarch64-linux-android26-clang -fsyntax-only` 验证结果 | 已确认 | 仅在编译与宿主测试环境验证，未直接在真机内核运行 | `code-map.md`, `modules/event-stream-and-guard.md` |
| 防抖队列按 `(user_id, package)` 隔离并在到期后复查前台与音频 | `daemon/src/scheduler.rs` (`Scheduler`, `AndroidExecutor`, `BATCH_DUMPSYS_TTL = 300ms`)、`daemon/src/events.rs` (`is_package_playing_audio_for_user`) | 已确认 | `dumpsys` 与 `am` 执行效果在测试中通过 `MockBackend` 验证 | `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
| 守护日志满 `512KB` 自动原子保留最近部分且与 `clear-logs` 共享 `$STATE/io.lock` | `daemon/src/logger.rs` (`MAX_LOG_BYTES`, `rotate_log_if_needed`, `append_history`)、`module/control.sh` (`clear-logs`) | 已确认 | 共享 `flock` 不可用时拒绝清空；锁失败时守护停止本次写入 | `README.md`, `walkthroughs/one-real-run.md`, `modules/module-lifecycle-and-webui.md` |
| 模块脚本兼容 `sh`/`dash`/`busybox sh` 且 `emit_apps` 无循环子进程派生 | `module/lib/common.sh`、`module/control.sh`、`module/service.sh`、`tests/shell_test.sh` （含实际解释器分派、450 包与确定性竞争用例） | 已确认 | 真机 Magisk `util_functions.sh` 刷入通过本地 Mock 验证 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| WebUI 支持 `MODE=whitelist` + `ALLOW_SYSTEM_APPS=true` 下黑名单管理与 FIFO 队列 | `module/webroot/app.mjs` (`resolveAppRowState`, `reconcileAppsWithStatus`)、`module/webroot/api.mjs` (`createApiClient`)、`tests/webui.test.mjs` （含迟到成功与永不返回的桥接用例） | 已确认 | 前端交互以 `FakeElement` 验证，延迟表单约束另以本机 headless Edge 核验；未代替 Android 宿主验收 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| 策略与名单使用独立页面草稿及底部应用/刷新，状态刷新、失败和旧响应不覆盖未应用编辑 | `module/webroot/app.mjs` (`applyConfigDraft`, `applyListsDraft`, `acceptStatus`)、`module/webroot/api.mjs` (`validateConfigSnapshot`, `validateListsSnapshot`)、`tests/webui.test.mjs` | 已确认 | Node 28 组回归、独立交互复查及本机 headless Edge 隔离桥接验证；360/412/1280px 布局、多项编辑零写入、单次应用、失败重试、各页刷新、手动包名摘要已核对。草稿不跨页面关闭持久化，未代替 Android 宿主验收 | `README.md`, `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| 双名单批量保存使用名单基线与路由比较、专用读写锁、旧快照目录和中断恢复 | `module/control.sh` (`apply-lists`)、`module/lib/common.sh` (`sr_write_lists_snapshot`, `sr_recover_lists_transaction`)、`daemon/src/config.rs` 与 `sys.rs`、`tests/shell_test.sh` | 已确认 | Rust 61/61 含首启旧快照、读者互斥、故障暂停与实际 inotify 移出测试；Shell 注入覆盖两次文件替换、提交点失败、进程中断和恢复失败。专用锁避免生命周期等待环；未验证断电持久性 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| 批量策略保存使用一次配置锁、原子替换和 HUP；来源解析与 Rust 保持一致，旧读写入口共享坏文本校验 | `module/control.sh` (`apply-config`)、`module/lib/common.sh` (`sr_read_config_source`, `sr_read_config_snapshot`, `sr_write_config_snapshot`)、`tests/shell_test.sh` | 已确认 | 三种 Shell 全套及 ShellCheck 通过；独立复验特殊空白、UTF-8 边界、损坏文本和部分读取失败，并与真实 `config.rs` / ARM64 QEMU 解析对照；HUP 发送不等于守护进程已确认重载 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| Home、切应用和普通活动关闭不安排强停；明确活动移除请求与精确任务删除共享生命周期去重及保护调度 | `daemon/src/events.rs`、`daemon/src/logcat.rs`、`daemon/src/task_map.rs` 的事件链回归及 owning guide 中的 AOSP 来源 | 已确认 | 最终 TaskRemoved 丢原因时由更早明确请求保持识别；日志不能证明物理手势，未识别 ROM 仍需样本验收 | `README.md`, `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
| 最终动作是指定用户的包级 `am force-stop`，失败不降级为进程 kill | `daemon/src/scheduler.rs` (`force_stop_for_user`, `force_stop_always_uses_one_explicit_user_and_never_broadens_on_failure`) 与 owning guide 中 Shell/AMS/Settings 来源 | 已确认 | 命令成功返回尚未后置确认 stopped 标志；设置页按钮是否变灰未进行真机验收 | `README.md`, `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
