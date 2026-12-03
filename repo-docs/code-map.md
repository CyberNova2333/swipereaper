# 第一方代码责任地图

本页说明 SwipeReaper 仓库内各源码与脚本目录的职责边界及改动入口，覆盖范围为根目录下的 Rust 守护进程、Root 模块脚本、自研 WebUI 前端、测试套件与构建流水线。尚未阅读行为主线的读者，建议先看[一次真实划卡的端到端运行跟踪](walkthroughs/one-real-run.md)建立流程印象后再按本页定位源码。

## 目录职责总览

| 路径 | 职责 | 关键代码 | 与主流程的关系 |
| --- | --- | --- | --- |
| `daemon/` | 静态链接 `arm64-v8a` 原生守护进程 | `daemon/src/main.rs`, `logcat.rs`, `scheduler.rs` | 承载零轮询事件监听、鉴权、防抖与 `am force-stop` 主链路 |
| `module/` | 跨框架安装、启动、Action 开关与 JSON 控制桥 | `module/lib/common.sh`, `control.sh`, `service.sh` | 负责设备端守护进程托管、配置保留升级及读写锁协同 |
| `module/webroot/` | Material Design 3 + Monet 响应式 WebUI 控制台 | `module/webroot/api.mjs`, `app.mjs`, `index.html` | 向用户暴露运行状态、应用黑白名单编辑与拦截日志查询 |
| `tests/` | Shell、控制桥、构建版本/并发打包与 WebUI 测试套件 | `tests/shell_test.sh`, `tests/control_latency_test.py`, `tests/build_version_test.sh`, `tests/build_pipeline_test.py`, `tests/webui.test.mjs` | 验证脚本安全性、锁恢复、读取成本、版本一致性、产物发布、协议校验及页面交互状态机 |

---

## `daemon/`

零外部依赖的 Rust 原生可执行程序，负责进程单例锁定、系统事件实时读取与进程终止决策。深入事件鉴权与音频豁免规则见[事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md)。

| 重要代码 | 功能 | 关键符号 | 调用方 / 使用方 |
| --- | --- | --- | --- |
| `daemon/src/main.rs` | 启动校验、线程编排与退出收尾 | `main`, `build_snapshot` | 由 `module/service.sh`、`control.sh` 与 `action.sh` 拉起 |
| `daemon/src/sys.rs` | POSIX FFI、自管道、`inotify`、子进程超时与原子写 | `WakePipe`, `InotifyWatcher`, `run_command_timeout`, `run_command_complete`, `atomic_write`, `O_NOFOLLOW_FLAG` | 被 `main.rs`、`config.rs`、`logger.rs`、`guard.rs`、`scheduler.rs` 调用 |
| `daemon/src/logcat.rs` | 阻塞读取 `logcat`、重放门控、明确移除请求归属校验与断线退避重连 | `run_event_loop`, `handle_log_line_checked`, `LogcatController` | 运行在 `main.rs` 主线程，将每个任务生命周期的首次明确请求投递到 `Scheduler` |
| `daemon/src/events.rs` | 事件 UID 校验、已核实移除原因的精确匹配与 `dumpsys` 解析 | `parse_trusted_event_line`, `is_user_task_removal_reason`, `parse_dumpsys_recents`, `is_package_playing_audio_for_user` | 被 `logcat.rs`、`guard.rs` 与 `scheduler.rs` 调用；无法辨识的原因保守跳过 |
| `daemon/src/task_map.rs` | 有界（512）`TaskID -> Package` LRU 映射及任务生命周期移除去重 | `TaskMap`, `begin_task`, `bind_activity`, `seed_from_entries`, `remove` | 原任务包归属不被跨应用活动覆盖；消费记录阻止后续活动退出/任务删除重新排队，映射数量汇报至 `state.json` |
| `daemon/src/guard.rs` | 核心保护名单、隐藏 Magisk 与多用户桌面/IME 分类 | `evaluate_stop_decision`, `GuardState`, `is_hardcoded_core_protected` | 被 `scheduler.rs` 在放行判定前调用 |
| `daemon/src/scheduler.rs` | 基于 `Condvar` 的防抖延迟调度、批缓存与强停执行 | `Scheduler`, `AndroidExecutor`, `StopCounters` | 独立工作线程执行，`logcat.rs` 投递或取消任务 |
| `daemon/src/config.rs` | 配置/名单解析、名单事务读锁与中断快照保护、指纹热重载 | `ConfigStore`, `parse_config_str`, `parse_package_list_str` | `main.rs` 控制线程与 `scheduler.rs` 共用 |
| `daemon/src/logger.rs` | 共享 `io.lock` 日志轮转、`history.tsv` 追加及 `state.json` 写出 | `Logger`, `append_history`, `write_state_json` | 被全部守护线程调用并与 `control.sh` 共享锁 |

最近测试入口：`RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml`。

---

## `module/`

兼容 Magisk、KernelSU 与 APatch 的模块载荷及纯 POSIX `sh` 控制脚本。模块全生命周期与锁协议详见[Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md)。

| 重要代码 | 功能 | 关键符号 | 调用方 / 使用方 |
| --- | --- | --- | --- |
| `module/lib/common.sh` | BusyBox 探测、mksh FD 锁兼容、`flock`/`.ctl.lock`、JSON 转义与原子配置读写 | `_sr_flock_exec`, `sr_lock_acquire`, `sr_io_lock_acquire`, `sr_json_quote`, `sr_read_config_snapshot`, `sr_write_config_snapshot`, `sr_write_config_val` | 被 `control.sh`、`service.sh`、`action.sh`、`uninstall.sh` 引入 |
| `module/control.sh` | WebUI 后端允许列表 CLI 桥接、策略/名单基线比较与批量保存、轻量状态与按需记录 | `emit_status`, `emit_activity_fields`, `emit_config_snapshot`, `apply-config`, `apply-lists`, `emit_apps`, `emit_history_json` | 由 WebUI `api.mjs` 调用，保留完整 `status` 并增加 `status-lite` / `activity` |
| `module/customize.sh` | 校验 `arm64-v8a` ABI、初始化 `/data/adb/swipereaper/` 与保留旧配置 | `ABI_ARCH`, `STATE` | 管理器刷入压缩包时由安装框架加载 |
| `module/service.sh` | 检查启用状态后异步等待开机完成并延迟 10 秒拉起守护 | `SWIPEREAPER_BOOT_DELAY`, `SWIPEREAPER_BOOT_WAIT_MAX` | Root 框架在 `late_start service` 阶段执行 |
| `module/action.sh` | 管理器 Action 一键启动/暂停守护并输出计数摘要 | `sr_daemon_alive`, `sr_split_history_row` | 用户点击管理器模块 Action 按钮时执行 |
| `module/uninstall.sh` | 优雅终止守护、清理锁并按开关清理配置目录 | `sr_stop_daemon`, `PURGE_ON_UNINSTALL` | 模块卸载时由 Root 框架执行 |
| `module/META-INF/com/google/android/update-binary` | Magisk 刷入引导与最低版本检查 | `require_new_magisk`, `install_module` | 传统 Recovery / Magisk 刷入器调用 |

最近测试入口：`shellcheck -s sh module/lib/common.sh module/customize.sh module/service.sh module/action.sh module/uninstall.sh module/control.sh module/META-INF/com/google/android/update-binary build.sh tests/shell_test.sh` 与 `sh tests/shell_test.sh`。

---

## `module/webroot/`

独立前端控制台，不依赖外部构建打包工具，直接随模块分发在 WebView 中运行。关于白名单+系统应用交互逻辑详见[Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md)。

| 重要代码 | 功能 | 关键符号 | 调用方 / 使用方 |
| --- | --- | --- | --- |
| `module/webroot/api.mjs` | 原生异步能力选择、FIFO 串行命令桥、分批元信息/图标解析，并重导出纯校验 | `buildCommand`, `createBridgeExecutor`, `createApiClient`, `enrichAppMeta` | 仅由原生入口导入；缺少 spawn 时兼容 exec |
| `module/webroot/contract.mjs` | 无原生能力的包名、快照、配置版本与结构校验、绘制让出 | `validateStatusLite`, `validateActivity`, `validateListsSnapshot`, `getConfigRevision`, `yieldToUi` | 原生 API、共用界面及公开样例共用 |
| `module/webroot/native-entry.mjs` | 原生环境能力装配与 DOM 就绪自动启动 | `mountNativeApp`, `copyText` | 模块 HTML 入口；注入 API、元信息/图标、存储与剪贴板 |
| `module/webroot/app.mjs` | 三页签与独立名单/策略草稿、分别应用/刷新、Monet 极性探测、APP 卡片分页与系统显隐过滤 | `mountApp`, `applyConfigDraft`, `applyListsDraft`, `acceptStatus`, `reconcileAppsWithStatus`, `resolveAppRowState` | 由原生或公开演示入口显式注入能力并挂载 |
| `module/webroot/index.html` | 应用名单、记录和策略三页结构、各配置页底部操作条与严格 CSP（含 `ksu:` 图标） | `panel-apps`, `lists-actions`, `apps-options-menu`, `panel-policy`, `config-actions` | 宿主 WebUI 容器入口 |
| `module/webroot/style.css` | MD3 色彩变量、Monet 兼容与 pre-`color-mix()` 回退样式 | `data-theme`, `data-monet` | 由 `index.html` 引入 |

最近测试入口：`node --test tests/*.test.mjs`；原 WebUI 测试从 `mountNativeApp` 进入。

---

## 公开静态演示与发布

[公开演示指南](modules/public-demo.md)解释样例边界、对应源码与逐文件回执，公开页面不加载原生 API。

| 重要代码 | 职责 | 实际使用方 |
| --- | --- | --- |
| `public-demo/client.mjs`, `entry.mjs`, `demo.css` | 原创样例、本页内存状态和演示入口；明确能力与文案 | 公开静态页面，与原生模块共享 `app.mjs` 和 `contract.mjs` |
| `scripts/public-demo-files.mjs`, `build-public-demo.mjs` | 固定输入/输出清单、精确提交与脏状态检查、许可复制与原子构建 | 本地审阅和手动 Pages 工作流 |
| `scripts/verify-public-demo.mjs` | 本地产物与固定 HTTPS 入口的身份、清单摘要和全部文件验证 | 构建后与发布后门禁 |
| `scripts/check-public-demo-browser.mjs` | 实际桌面/触控/横屏输入，禁存储与原生能力探针，禁 JS 说明回退 | 注入固定 Playwright 工具的验收环境；不随站点分发 |
| `.github/workflows/public-demo.yml` | `main` 手动固定源码构建；原完整 CI 成功后才准入部署，部署前检查 main | GitHub Pages；不替换原模块发行工作流 |

## `tests/`

宿主隔离回归测试目录，负责在不依赖真机的条件下覆盖 Rust 协议、Shell 并发/转义及 WebUI 交互边界。

| 重要代码 | 功能 | 关键符号 | 调用方 / 使用方 |
| --- | --- | --- | --- |
| `tests/shell_test.sh` | 模块脚本隔离集成测试，覆盖配置批量保存/冲突/幂等及 `dash`/`busybox sh`/`mksh` 兼容 | `assert_contains`, FD 7/8/9 竞争、mock `swipereaperd` | 本地开发、四种 Shell 的 CI (`checks.yml`) 与 `make test` |
| `tests/control_latency_test.py` | 隔离慢尾读，验证轻量状态零日志读取、完整状态兼容与读取失败边界 | `Fixture`, `status-lite`, `activity` | 本地开发、CI 与 `make test`，可指定实际 Shell |
| `tests/build_version_test.sh` | 8 组共享构建版本契约回归 | `sr_resolve_build_version`, `sr_check_module_prop` | 本地、三种 Shell 的 CI 校验与 `make test` |
| `tests/build_pipeline_test.py` | 真实构建脚本的隔离工具链集成回归 | 并发版本、普通 Cargo 输出、失败/中断、仅守护构建与后续重试 | 本地、三种 Shell 的 CI 校验与 `make test`；无需 NDK/网络 |
| `tests/public_demo.test.mjs` | 样例隔离/冲突与命令拒绝、确定性构建、篡改及脏产物拒绝 | `createDemoClient`, `buildPublicDemo`, `verifyDirectory` | 本地 `make test`、原 CI 与公开演示工作流 |
| `tests/webui.test.mjs` | 前端白名单、spawn/FIFO/迟到重试、同步桥延迟、按需活动、元信息暂停续跑、草稿和模拟 DOM 交互 | `createFakeDoc`, `FakeElement`, 原生回调与同步 PM 夹具 | 本地开发、CI 与 `make test` |

---

## 覆盖范围

以下目录或产物在本责任地图中故意不逐一展开：
- **`module/webroot/vendor/`**：包含原样随包分发的第三方上游库 `kernelsu@3.3.0`（`kernelsu.mjs`、`LICENSE-kernelsu.txt`、`NOTICE.txt`），遵循 `Apache-2.0` 保持不改动，许可登记见[资产与许可综合清单](../ASSETS_LICENSES.md)。
- **`scripts/version.sh`、`build.sh`、`Makefile`、`.github/`**：共享解析 `RELEASE_VERSION` / `RELEASE_VERSION_CODE`，将同一有效版本用于包名、staging `module.prop`、daemon 编译环境和发行记录；保留源码模板。默认保留模板编号，其它稳定版本可自动推导，预发布覆盖须显式编号。CI 校验并仅上传本次 ZIP 与校验文件。验证入口为 `./build.sh`、`tests/build_version_test.sh` 与 `make test`。
- **`.build.lock`、`daemon/target/` 与 `dist/`**：固定描述符锁串行保护同工作副本的编译到打包；发行专用 `daemon/target/module-build/` 与普通 Cargo 输出隔离。ZIP 在 `dist/` 私有目录完整压缩后原子替换，失败保留旧成品。这些文件不纳入源码版本控制；锁文件不要删除。

证据状态：除特别标注外，本页基于当前源码已确认。
