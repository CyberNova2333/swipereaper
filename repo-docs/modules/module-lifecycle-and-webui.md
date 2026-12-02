# Root 生命周期脚本与 WebUI 桥接

为了在不修改系统分区的前提下同时适配 Magisk、KernelSU、KSU Next、APatch 与 MMRL，SwipeReaper 将底层托管全部留在数据分区，并通过纯 POSIX `sh` 脚本与白名单 JSON 桥接连接前端控制台。守护进程的底层处理流程可对照[事件流鉴权、防抖与保护机制](event-stream-and-guard.md)阅读。

## 跨框架生命周期与并发锁协同

模块刷入与运行时依赖四个互相配合的脚本入口（[第一方代码责任地图](../code-map.md)列出了完整所在位置）：
- **刷入阶段**（[module/META-INF/com/google/android/update-binary](../../module/META-INF/com/google/android/update-binary) 与 [module/customize.sh](../../module/customize.sh)）：传统 Magisk 刷入环境挂载 `/data`、检查 `$MAGISK_VER_CODE >= 20400` 并调用 `install_module`；随后 `customize.sh` 校验 `arm64-v8a` / `aarch64` 架构，首次安装从 `defaults/` 复制模板到 `/data/adb/swipereaper/`，升级时跳过已有文件保留用户规则，并对符号链接直接中止安装。
- **开机阶段**（[module/service.sh](../../module/service.sh)）：先检查 `$MODDIR/disable` 与 `$MODDIR/remove`，再脱离主流程进入后台异步等待 `sys.boot_completed=1`（受 `SWIPEREAPER_BOOT_WAIT_MAX` 上限保护，默认 90 次每次 2 秒）并延迟 10 秒后拉起 `swipereaperd`，防止阻塞后续模块的串行开机脚本。
- **交互与卸载**（[module/action.sh](../../module/action.sh) 与 [module/uninstall.sh](../../module/uninstall.sh)）：`action.sh` 在持锁后切换 `$STATE/paused` 状态并发出 `SIGHUP` 热通知守护进程，随后打印当前模式、统计与最近 5 条记录；`uninstall.sh` 发送 `SIGTERM`（超时后回退 `SIGKILL`）干净停掉守护并移除运行态文件，仅当 `PURGE_ON_UNINSTALL=true` 或存在 `.purge` 标记时一并移除配置目录。

由于用户可能同时点击管理器界面或终端修改文件，`module/lib/common.sh` 设计了两把互不阻塞的锁：配置、名单与启停操作使用 `$STATE/.ctl.lock`（优先使用 BusyBox `flock`，缺失时自动回落到带原子 `pid.tmp` 重命名、死锁/空锁超时回收及 `trap` 清理的 `mkdir` 锁）；历史与日志清空则与守护进程 [daemon/src/logger.rs](../../daemon/src/logger.rs) 共用 `$STATE/io.lock`，防止 `clear-logs` 清空后被守护缓存重写覆盖。

## WebUI 白名单桥接与合法特性组合路由

前端 [module/webroot/api.mjs](../../module/webroot/api.mjs) 通过 [kernelsu.mjs](../../module/webroot/vendor/kernelsu.mjs) 的 `exec` 桥接调用 `/system/bin/sh /data/adb/modules/swipereaper/control.sh`，所有指令与参数在前端 `buildCommand` 与后端 `control.sh` 两侧实施严格对等校验（零 `eval`、禁止未引号展开、拒绝 `0x00–0x1F` 控制字符与注入符号）。

针对真实使用场景中最容易被忽视的组合与并发问题，桥接层与 [module/webroot/app.mjs](../../module/webroot/app.mjs) 采取了如下约束：

| 输入 / 用户操作场景 | 涉及模块与边界校验 | 系统执行与界面状态变化 | 异常或受限回退行为 |
| --- | --- | --- | --- |
| 处于 `MODE=whitelist` 且 `ALLOW_SYSTEM_APPS=true`，在 WebUI 开启开关或切换非核心系统应用 | `app.mjs` (`resolveAppRowState`, `setShowSystemApps`) + `control.sh` (`list-toggle blacklist`) | 快捷或策略开关开启系统强停后自动展开隐藏的系统应用，系统应用卡片自动路由至 `blacklist.txt` 并显示“黑名单 / 划卡强停”标签 | 若 `ALLOW_SYSTEM_APPS=false`，该未加黑系统应用开关保持禁用；默认 `showSystemApps=false` 隐藏系统应用，可随时通过顶部“系统应用”或选项菜单显隐 |
| 在 `whitelist` 下尝试手动添加 `com.android.systemui` 或当前桌面 | `api.mjs` (`isCoreProtectedPackage`) + `control.sh` (`sr_is_core_protected`) | 前端直接拒绝提交；若直接调后端 `list-add`/`list-toggle` 加名单同样返回失败 JSON | 若该包此前已误入配置文件（`checked && locked`），界面与后端仍允许执行 `list-remove` 移出清理 |
| 用户在 WebUI 连续快速点击开关，同时 15s 自动轮询或 400+ 应用标签加载触发 | `api.mjs` (`createApiClient` FIFO `queueTail`) + `app.mjs` (`state.busy` / `appsLoading`) | 请求按先进先出顺序串行等待前一条 `executor` 结算或超时后继续，防止 `control.sh` 冲突 | 当前端遇到 16 秒响应超时，提示超时错误并安全复位输入框/二次确认状态而不静默吞错 |
| 宿主设备安装 450+ 个应用且系统内置 600+ 包导致列表过长 | `control.sh` (`emit_apps` 纯 Shell 零子进程 `case`) + `app.mjs` 卡片分页与 `enrichAppMeta` 分片 | `control.sh` 免 `sed`/`tr` 派生快速吐出 JSON，默认隐藏系统应用，每次展示 200 张 APP 卡片并提供“加载更多”、选项排序、异步图标（`ksu://icon/`）与元信息填充 | 若包信息或图标接口不可用（例如浏览器桌面预览或部分宿主版本），自动降级显示包名与色调首字母图标 |

## 边界说明与本地验证

- WebUI 端 `module/webroot/index.html` 保留 `style-src 'self' 'unsafe-inline'` CSP 策略，用于兼容 KernelSU / APatch / MMRL 宿主动态注入 Monet 颜色或安全区变量，并将 `img-src` 扩展至 `ksu:` 以加载宿主 WebView 拦截提供的前端应用图标；首页快捷配置卡片（`#quick-config-card`）与策略设置页签共用 `.mode-seg-btn`、`.chip-btn[data-delay]` 与 `.config-switch` 双向状态同步；[module/webroot/style.css](../../module/webroot/style.css) 为 Android 10–12（WebView `< 111`）提供了不依赖 `color-mix()` 的预先色值回退。
- 本页所述脚本并发锁、450 包规模性能、WebUI 白名单/黑名单路由与 FIFO 请求队列可通过以下两项宿主测试验证：

```sh
sh tests/shell_test.sh && dash tests/shell_test.sh && busybox sh tests/shell_test.sh
node --test tests/webui.test.mjs
```

证据状态：除特别标注外，本页基于当前源码已确认。
