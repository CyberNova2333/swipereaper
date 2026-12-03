<h1 align="center">SwipeReaper (<code>swipereaper</code>)</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPL--3.0--only-blue.svg" alt="License: AGPL-3.0-only" /></a>
  <a href="#核心架构与零轮询设计"><img src="https://img.shields.io/badge/Daemon-Rust%20arm64--v8a%20Static-DE542C.svg" alt="Rust arm64-v8a Static" /></a>
  <a href="#目录结构与模块职责"><img src="https://img.shields.io/badge/Root-Magisk%20%C2%B7%20KernelSU%20%C2%B7%20APatch-2E7D32.svg" alt="Magisk / KernelSU / APatch" /></a>
  <a href="#webui-控制台"><img src="https://img.shields.io/badge/WebUI-MD3%20%2B%20Monet-6750A4.svg" alt="MD3 Monet WebUI" /></a>
</p>

<p align="center">
  <strong>简体中文</strong> | <a href="README.en.md">English</a> · <a href="repo-docs/README.md">架构导读 (repo-docs)</a> · <a href="#真机调试清单adb-shell">真机调试清单</a> · <a href="#开源协议-license">开源协议</a>
</p>

面向 **Magisk / KernelSU / APatch** 的轻量级“划卡即停” Android Root 模块（`arm64-v8a` 静态链接原生守护进程）：当用户在最近任务（Recents）中划掉某个应用卡片时，自动经防抖、多用户前台确认、音频播放豁免与硬编码核心保护校验后执行指定用户的 `am force-stop`，进行 Android 包级强行停止，同时以纯事件阻塞架构保持极低的内存与电量开销。

“划卡”指移除最近任务卡片；按 Home、切换应用和打开多任务界面不触发强停。“停”使用与设置页“强行停止”相同的系统接口级别。识别依赖系统提供可辨识的任务移除原因；无原因旧事件、内部任务清理和未核实的 ROM 原因会跳过，兼容与真机验收边界见[事件指南](repo-docs/modules/event-stream-and-guard.md)。

---

## 浏览器交互演示

公开演示共用原生 WebUI 的应用名单、策略和记录页面，使用原创设备样例；搜索、草稿应用、暂停、日志和重置只改变本页内存，刷新后还原。页面不连接 Android、不执行 Root 命令，也不访问真实设备、文件或剪贴板。原生模块安装及其功能保持独立。

[打开公开交互演示](https://swipereaper.cbnv.me/)。构建与 GitHub Pages 发布流程见 [公开演示指南](repo-docs/modules/public-demo.md) 和 [手动发布工作流](https://github.com/CyberNova2333/swipereaper/actions/workflows/public-demo.yml)。完整来源、逐文件摘要及项目许可随静态产物提供；固定域名和 CNAME 同样纳入发布校验。

## 核心架构与零轮询设计

```mermaid
flowchart TD
  Logcat["logcat -b events -v threadtime,uid -T 1 -s tags"] -->|"阻塞读取 + UID 1000 鉴权"| TaskMap["TaskMap (512 上限 LRU)"]
  TaskMap --> RemoveEv["识别明确的卡片移除请求"]
  ConfigDir["/data/adb/swipereaper/{config.conf, whitelist.txt, blacklist.txt, paused}"] -->|"inotify + pipe2 + poll(-1) 零轮询热重载"| ConfigStore["ConfigStore"]
  RemoveEv --> Queue["Condvar 防抖延迟队列 (DELAY_MS)"]
  ConfigStore --> Queue
  Queue --> Guard["前台复核 + 保护护栏 + 音频豁免"]
  Guard -->|"通过校验"| Stop["am force-stop"]
  Guard -->|"切回前台 / 受保护 / 音频播放"| Skip["跳过并写入 history.tsv"]
```

1. **零轮询事件驱动**：
   - 主线程阻塞读取 `/system/bin/logcat -b events -v threadtime,uid -T 1 -s ...`（源头过滤只接收任务与活动焦点标签，丢弃 `stderr` 防止管道写满阻塞）；`logd` 重启或断开后按 `1s -> 2s -> 4s -> 8s -> 15s -> 30s` 退避重连，并重新通过 `dumpsys activity recents` 刷新任务表。
   - 配置热重载线程通过 `inotify_init1` + 自管道 `poll(-1)` 无限期休眠监听 `/data/adb/swipereaper/` 变更；延迟执行线程通过 `Condvar` 休眠等待到期，**全程无高频轮询**。
2. **安全鉴权与多维防误杀护栏**：
   - **系统 UID 鉴权**：解析 `threadtime,uid` 中的发送方 UID，仅信任 `1000` / `system` 发出的 `wm_*` / `am_*` 事件，忽略应用进程可自行发送的 `*_on_resume_called`，防止本地应用伪造恢复或撤卡事件绕过/误杀。
   - **硬编码 + 动态核心保护**：始终跳过 `android`、`com.android.systemui`、`com.android.phone`、`com.android.settings`、`com.android.providers.*`、`com.google.android.gms`、Magisk（含通过 `magisk --sqlite` 发现的隐藏包名）/ KernelSU / KSU WebUI / APatch / MMRL / LSPosed，以及动态识别的当前默认桌面（Launcher）和全部启用输入法（IME）。缓存策略允许强停时重新核验目标用户的动态保护；必需查询失败或输出不完整时跳过。
   - **多用户与音频二次确认**：待强停任务按 `(user_id, package)` 隔离调度；防抖及探测期间切回应用会取消，查询后还会复核最新配置；所有强停显式限定 Android 用户。到期后复核 `dumpsys activity activities` 与 `SKIP_ACTIVE_AUDIO`（同时兼容 Android 10–12 `dumpsys audio` `u/pid` 的 PackageManager 身份映射与 `media_session` 结构化播放态），300ms 短时批缓存减少连续划卡时的重复 Binder 查询。
3. **跨框架兼容性与存储保护**：
   - 安装脚本、异步有界 `service.sh`、`action.sh`、`uninstall.sh` 与 `control.sh` 均采用纯 POSIX `sh`（兼容 `mksh`、BusyBox `ash` 与 `dash`），自动探测 Magisk / KernelSU / APatch BusyBox。
   - 通过共享 `$STATE/io.lock` 与 `swipereaper.log` `512KB` 自动原子截断（保留最近 `128KB`）防止磁盘写满或清空竞态；`state.json` 与 `history.tsv` 实时记录运行状态与最近强停/跳过台账。

---

## 目录结构与模块职责

```text
swipereaper/
├── daemon/                         # Rust 2021 原生守护进程 (aarch64-linux-android 静态 ELF)
│   ├── Cargo.toml                  # 零外部 crate 依赖；opt-level=z + LTO + panic=abort + strip
│   └── src/
│       ├── main.rs                 # 参数解析、flock 单例锁、信号处理与三线程协调
│       ├── sys.rs                  # ABI 安全 POSIX FFI、自管道、inotify、O_NOFOLLOW 原子写与超时命令执行
│       ├── config.rs               # config.conf / whitelist.txt / blacklist.txt 解析与热重载
│       ├── logger.rs               # 512KB 轮转日志、history.tsv 追加与压缩、state.json 导出
│       ├── events.rs               # UID 校验、明确卡片移除请求与 dumpsys 解析
│       ├── task_map.rs             # 有界（512）O(1) LRU TaskID -> 包名映射表
│       ├── guard.rs                # 核心保护、隐藏 Magisk 与多用户桌面/IME/第三方分类
│       ├── scheduler.rs            # Condvar 防抖队列、300ms 批缓存与 am force-stop 执行器
│       └── logcat.rs               # logcat -b events 阻塞读取、-T 1 历史重放门控与指数退避重连
├── module/                         # 刷入包载荷模板（build.sh 打包时复制）
│   ├── META-INF/com/google/android/{update-binary,updater-script}
│   ├── defaults/{config.conf,whitelist.txt,blacklist.txt}
│   ├── lib/common.sh               # 跨框架 BusyBox 探测、flock/.ctl.lock、JSON 转义与原子配置读写
│   ├── webroot/                    # Material Design 3 + KernelSU Monet WebUI
│   │   ├── {index.html,style.css,api.mjs,app.mjs,contract.mjs,native-entry.mjs}
│   │   └── vendor/{kernelsu.mjs,LICENSE-kernelsu.txt,NOTICE.txt}
│   ├── module.prop                 # id=swipereaper, version=v1.2.0
│   ├── skip_mount                  # 跳过系统分区挂载
│   ├── customize.sh                # arm64-v8a 校验与 /data/adb/swipereaper/ 保留升级
│   ├── service.sh                  # sys.boot_completed=1 后异步延迟 10s 拉起守护进程
│   ├── action.sh                   # 一键切换监听运行/暂停并输出统计与最近记录
│   ├── uninstall.sh                # 停止守护进程并清理运行态文件（可选清空配置）
│   └── control.sh                  # WebUI 后端严格白名单 JSON CLI 桥接
├── public-demo/                    # 原创样例、内存适配器与公开页面入口（不进入模块 ZIP）
├── tests/                          # Rust 单测 (daemon/src/*.rs)、Shell 集成测试与 WebUI 测试
├── repo-docs/                      # 中文仓库导读与源码证据映射
├── .github/workflows/              # checks.yml / release.yml / sync-assets-licenses.yml
├── build.sh                        # 一键交叉编译 arm64-v8a 静态 ELF 并打包 SwipeReaper-v1.2.0.zip
└── Makefile                        # build / daemon / test / lint / clean
```

---

## WebUI 控制台

模块内置兼容 **KernelSU / KSU Next / APatch / MMRL** 的 Material Design 3 响应式 WebUI（跟随宿主 Monet 取色及自动/浅色/深色主题）：

- **应用名单首页**：首页集中管理黑白名单和应用列表，策略编辑统一放在“策略设置”。Material Design 3 分段式 APP 卡片展示图标（`ksu://icon/` 与色调首字母占位）、版本与 UID 标签；支持系统应用显隐、排序/倒序、手动添加包名、搜索及每次 200 条的渐进分页。
- **拦截记录**：展示最近 80 条强停/跳过历史（如 `active-audio`、`foreground`、`core-protected`）与最近 150 行可搜索日志；页面可见时默认每 15 秒刷新，也支持手动刷新。
- **两页独立暂存与应用**：名单开关、手动添加与移出先进入名单草稿；工作模式、`DELAY_MS`（`100–30000ms`）、音频豁免、系统应用强停、卸载清理与日志级别进入策略草稿。各页底部的“应用更改”只保存本页草稿并通知热重载，两页互不覆盖。连续编辑不会逐项调用 Root；保存冲突、失败及超时保留草稿，后台和顶栏刷新也不会丢弃未应用编辑。
- **明确刷新范围**：各页底部“刷新”需要放弃未应用更改时，须确认且读取成功后才替换本页草稿；另一页未应用更改继续保留。名单按已应用的工作模式和系统应用权限解释；两项策略实际变化时，旧名单草稿会保留并提示刷新重新选择。草稿仅存在当前页面，关闭 WebUI 会丢失；启动、暂停等运行控制仍按按钮即时执行。

---

## 配置文件说明（`/data/adb/swipereaper/`）

模块安装或升级时仅补全缺失模板，**绝不覆盖**用户已有配置：

| 文件 | 默认值 / 格式说明 |
| --- | --- |
| `config.conf` | `MODE=whitelist`、`DELAY_MS=800`、`SKIP_ACTIVE_AUDIO=true`、`ALLOW_SYSTEM_APPS=false`、`LOG_LEVEL=info`、`PURGE_ON_UNINSTALL=false` |
| `whitelist.txt` | 每行一个包名，支持 `#` 注释；白名单模式下划掉名单内应用时跳过强停 |
| `blacklist.txt` | 每行一个包名，支持 `#` 注释；黑名单模式强停目标，或白名单+`ALLOW_SYSTEM_APPS=true` 时允许强停的系统应用列表 |
| `swipereaper.log` | 守护运行日志，达 `512KB` 自动保留最近 `128KB` 截断 |
| `history.tsv` | 最近划卡强停与跳过记录（达到压缩阈值时保留最新 200 条；WebUI 展示最新 80 条） |
| `state.json` | 守护运行态快照（PID、模式、计数、识别到的桌面与输入法） |

---

## 本地构建与测试

构建环境依赖：`rustc`/`cargo`（含 `aarch64-linux-android` target）、Android NDK r26+、`zip`、宿主 `flock`；完整本地测试还需要 `python3`、`shellcheck`、`node`、`dash`/`busybox`。

```sh
# 1. 运行全部宿主测试（Rust 单测 + Shell 集成测试 + WebUI 测试）
make test

# 2. 运行 ShellCheck 严格 POSIX 静态检查
make lint

# 3. 使用模板默认版本交叉编译并打包 dist/SwipeReaper-v<version>.zip
./build.sh
```

`RELEASE_VERSION` 优先于 `module/module.prop` 的默认版本，支持有无 `v` 前缀及完整 SemVer。构建将同一版本写入 ZIP 名、包内 `module.prop`、守护进程版本与 `licenses/build-toolchains.txt`，不修改源码模板、`Cargo.toml` 或 `Cargo.lock`。直接使用 Cargo 开发构建时，守护进程回退到 Cargo 包版本。

```sh
RELEASE_VERSION=v1.2.3 ./build.sh
RELEASE_VERSION=1.2.4-rc.1+build.7 RELEASE_VERSION_CODE=1204001 ./build.sh
```

`RELEASE_VERSION_CODE` 是可选的规范十进制整数（项目范围 `0–2147483647`）。未改变模板版本时保留模板编号；其它稳定版本默认按 `major × 10000 + minor × 100 + patch` 推导，要求 minor、patch 小于 100 且结果未溢出。覆盖成预发布版本或超出自动编号范围时须显式提供编号；旧编码不能自动表达 RC 到正式版的升级顺序。使用自定义编号系列后，后续发行应继续显式使用递增编号。

构建强制零告警、校验静态 ARM64 ELF，并随包保留资产清单和实际工具链的许可声明；缺少必需文件时构建失败。

同一工作副本的 `build.sh` 通过固定 `.build.lock` 串行完成编译、复制和打包；文件描述符随进程退出自动释锁，锁文件不要删除。发行构建使用 `daemon/target/module-build/`，与普通 Cargo 开发构建分离。ZIP 在 `dist/` 内的临时目录压缩完成后原子替换目标文件；编译、压缩失败或正常信号中断不会预先删除上一次完整产物。`python3 tests/build_pipeline_test.py` 用隔离工具链验证这些行为，不需要 NDK。

在 GitHub Actions「[构建与发版](.github/workflows/release.yml)」中，推送 `v*` 标签或手动触发 `workflow_dispatch`（默认勾选 `dry_run` 仅演练构建，取消勾选即发布 Release）会自动校验测试、编译静态产物并生成附带 `SHA256SUMS` 的发行包。手动填写的 `tag` 与 `version_code` 使用同一解析规则；推送预发布标签时，源码模板须已持有对应版本及编号，或改用手动工作流显式提供编号。构建和发布均核对包内版本，仅上传本次精确匹配的 ZIP 与校验文件。

---

## 真机调试清单（`adb shell`）

> 说明：以下检查命令用于在已获取 Root 权限的真机上核对不同 ROM 的 `events` 日志与 `dumpsys` 输出；本地构建环境未连接真机时仅完成宿主单测、Shell/WebUI 测试与 NDK 交叉编译。

1. **验证不同 ROM 的卡片移除请求与 UID 字段格式**（AOSP / HyperOS / ColorOS / OneUI）：
   ```sh
   adb shell su -c "logcat -b events -v threadtime,uid -s wm_finish_activity am_finish_activity wm_destroy_activity wm_task_removed am_remove_task wm_task_created wm_create_task am_create_task wm_create_activity wm_set_resumed_activity"
   ```
   划掉卡片后确认发送方 UID 为 `1000`/`system`，保留完整事件序列和 `reason`。已核实的明确请求包括 `wm_finish_activity` / `am_finish_activity` 的 `remove-task`、`wm_destroy_activity` 的 `finish-imm:remove-task`；精确 `wm_task_removed` 路径作为补充。无原因 `am_remove_task`、通用 `removeTask`、画中画/栈移动和自动容量裁剪不能单独授权强停，支持规则与 AOSP 来源见[事件指南](repo-docs/modules/event-stream-and-guard.md)。定制 ROM 若被跳过，可开启 `LOG_LEVEL=debug`，记录分别执行 Home、切换应用和移除卡片时的事件，再反馈完整样本；单条含有“swipe”等字样的日志不足以扩展允许规则。

2. **验证 Recents 初始化与安全护栏探测输出**：
   ```sh
   adb shell su -c "dumpsys activity recents | grep -E 'Recent #|Task\{|realActivity=|mActivityComponent=|userId='"
   adb shell su -c "dumpsys activity activities | grep -E 'topResumedActivity=|mResumedActivity:|mFocusedApp='"
   adb shell su -c "cmd package resolve-activity --brief -c android.intent.category.HOME -a android.intent.action.MAIN"
   adb shell su -c "settings get secure default_input_method; settings get secure enabled_input_methods"
   adb shell su -c "dumpsys audio | grep -iE 'state:started|AudioPlaybackConfiguration'"
   adb shell su -c "dumpsys media_session | grep -E 'package=|active=|PlaybackState'"
   ```

3. **验证守护进程状态、内存占用与热重载**：
   ```sh
   adb shell su -c "ps -ef | grep swipereaperd; grep VmRSS /proc/\$(cat /data/adb/swipereaper/swipereaper.pid)/status"
   adb shell su -c "cat /data/adb/swipereaper/state.json"
   adb shell su -c "tail -n 40 /data/adb/swipereaper/swipereaper.log"
   ```

4. **验证用户操作与包级强行停止**：选择符合当前策略、未播放音频且不属于保护范围的第三方测试应用。先分别按 Home、切换到另一个应用、打开最近任务但保留卡片，确认不安排强停；再划掉该卡片并等待防抖。在未重新启动目标应用的情况下，核对对应 Android 用户的 `dumpsys package` 中 `stopped=true`，并进入设置的应用信息页检查“强行停止”按钮状态。日志中的命令成功记录不能替代这一步真机验收。

---

## 开源协议 (License)

- 本项目第一方源码、守护进程、模块脚本、WebUI（第三方组件除外）及文档以 **GNU Affero General Public License v3.0 (`AGPL-3.0-only`)** 发布，完整协议正文见 [LICENSE](LICENSE)。
- **附加条款与资产规则**：本项目依据 GNU AGPLv3 第 7 条适用 [`LICENSE-ADDITIONAL_TERMS-zh-CN.md`](LICENSE-ADDITIONAL_TERMS-zh-CN.md)（v1.6.7-r4；英文参考译文：[`LICENSE-ADDITIONAL_TERMS-en.md`](LICENSE-ADDITIONAL_TERMS-en.md)，以简体中文完整版正文为准），对来源陈述、修改标识、禁止冒充、扩展模块有条件附加许可及项目标识边界作出补充约定；工程实施说明见 [`IMPLEMENTATION-GUIDE.zh-en.md`](IMPLEMENTATION-GUIDE.zh-en.md)，人员署名、AI 辅助工具、第三方组件与资产清单见 [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md)。
- **随包第三方组件**：`module/webroot/vendor/kernelsu.mjs` 为未修改的上游 `kernelsu@3.3.0` JavaScript 库（[Apache-2.0](module/webroot/vendor/LICENSE-kernelsu.txt)，来源说明见 [NOTICE.txt](module/webroot/vendor/NOTICE.txt)），遵循其原有许可。
