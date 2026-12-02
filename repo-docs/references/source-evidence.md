# 源码证据台账 (Source Evidence)

本页记录本中文仓库指南对应的多轮源码与测试遍历台账，供审核各页面结论与源码事实的对应关系。

## Evidence Traversal Log

| Pass | Purpose | Inspected evidence | What changed in the model |
| --- | --- | --- | --- |
| Pass 1 | 梳理端到端主链路 | 读取 `daemon/src/{main,logcat,events,task_map,guard,scheduler,config,logger,sys}.rs` 与 `module/{service,action,uninstall,control,customize}.sh`、`module/lib/common.sh`、`module/webroot/{api.mjs,app.mjs,index.html,style.css}` | 建立了从 `logcat -b events` 到 `TaskMap`、防抖调度及 WebUI 白名单控制的初始行为模型。 |
| Pass 2 | 交叉质疑、安全边界与全目录盘点 | 复核三轮 Swarm 安全与冲突修复（`O_NOFOLLOW_FLAG` ARM64 常量修正、`threadtime,uid` 鉴权、`replay_gate_active`、`io.lock`/`.ctl.lock`、450 包优化、`MODE=whitelist + ALLOW_SYSTEM_APPS` UI 路由）、`tests/shell_test.sh`、`tests/webui.test.mjs`、`build.sh`、`ASSETS_LICENSES.md` 与 `meta.json` | 补齐了恶意 UID 伪造拦截、Android 10–12 音频 `u/pid` 兼容、`update-binary` `install_module` 调用、跨端文件锁竞争及全部第一方源码覆盖/排除边界。 |

## 覆盖范围与反证检查

- **已覆盖路径**：`daemon/`、`module/`（第一方脚本与 `webroot/{index.html,style.css,api.mjs,app.mjs}`）、`tests/`、`build.sh`、`Makefile`、`.github/` 与根目录元数据/许可文件。
- **未深入追踪或排除路径**：`module/webroot/vendor/kernelsu.mjs` 为原样保留的第三方上游文件（`Apache-2.0`），仅核对导入接口未改写逻辑；Android 真机运行时行为（`logcat` / `dumpsys` / `am`）在未连接真机环境下通过单元测试替身（Mock）与 NDK `_Static_assert` 覆盖。
- **关键反证检查（Falsifying Check）**：若在旧版或定制 ROM 上 `logcat` 拒绝 `-v threadtime,uid` 且未输出 UID 列，[daemon/src/logcat.rs](../../daemon/src/logcat.rs) 将回退至 `-v threadtime`，此时任何局部进程伪造事件的能力边界将受限于设备本身；若某 ROM 的 `wm_task_removed` 使用未收录的全新 `reason` 字段，需以真机 `adb shell logcat -b events -v threadtime,uid` 输出为准更新 `ACCEPT` 规则。
- **读者下一步可能追问**：若想知道 `swipe` 事件如何在代码里层层穿过各模块，可查看[一次真实划卡的端到端运行跟踪](../../repo-docs/walkthroughs/one-real-run.md)；若想查找具体更改位置，可查阅[第一方代码责任地图](../code-map.md)。

## Claim Ledger

| Claim | Evidence | Confidence | Caveat | Used by |
| --- | --- | --- | --- | --- |
| 守护进程零轮询监听事件并按系统 UID `1000`/`system` 鉴权 | `daemon/src/logcat.rs` (`run_event_loop`)、`daemon/src/events.rs` (`parse_trusted_event_line`) 及对应单元测试 | 已确认 | 依赖设备 `logcat` 支持 `-v threadtime,uid`；回退模式无 UID 字段 | `README.md`, `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
| `TaskMap` 上限为 512 条并采用 `VecDeque` LRU 淘汰 | `daemon/src/task_map.rs` (`DEFAULT_MAX_TASKS`, `TaskMap::upsert`) 与 `task_map::tests` | 已确认 | 无 | `README.md`, `walkthroughs/one-real-run.md`, `code-map.md` |
| `O_NOFOLLOW_FLAG` 与全部 POSIX FFI 常量经 ARM64 NDK r27 编译断言核验 | `daemon/src/sys.rs` (`0o100000` on `aarch64`) 与 `aarch64-linux-android26-clang -fsyntax-only` 验证结果 | 已确认 | 仅在编译与宿主测试环境验证，未直接在真机内核运行 | `code-map.md`, `modules/event-stream-and-guard.md` |
| 防抖队列按 `(user_id, package)` 隔离并在到期后复查前台与音频 | `daemon/src/scheduler.rs` (`Scheduler`, `AndroidExecutor`, `CACHE_TTL = 300ms`)、`daemon/src/events.rs` (`is_package_playing_audio_for_user`) | 已确认 | `dumpsys` 与 `am` 执行效果在测试中通过 `MockBackend` 验证 | `walkthroughs/one-real-run.md`, `modules/event-stream-and-guard.md` |
| 守护日志满 `512KB` 自动原子保留最近部分且与 `clear-logs` 共享 `$STATE/io.lock` | `daemon/src/logger.rs` (`MAX_LOG_BYTES`, `rotate_log_if_needed`, `append_history`)、`module/control.sh` (`clear-logs`) | 已确认 | BusyBox 无 `flock` 时退化为锁内 inode 校验防护 | `README.md`, `walkthroughs/one-real-run.md`, `modules/module-lifecycle-and-webui.md` |
| 模块脚本兼容 `sh`/`dash`/`busybox sh` 且 `emit_apps` 无循环子进程派生 | `module/lib/common.sh`、`module/control.sh`、`module/service.sh`、`tests/shell_test.sh` (11/11 通过，含 450 包用例) | 已确认 | 真机 Magisk `util_functions.sh` 刷入通过本地 Mock 验证 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
| WebUI 支持 `MODE=whitelist` + `ALLOW_SYSTEM_APPS=true` 下黑名单管理与 FIFO 队列 | `module/webroot/app.mjs` (`resolveAppRowState`, `reconcileAppsWithStatus`)、`module/webroot/api.mjs` (`createApiClient`)、`tests/webui.test.mjs` (7/7 通过) | 已确认 | 前端交互通过 `FakeElement` DOM 模拟测试验证 | `code-map.md`, `modules/module-lifecycle-and-webui.md` |
