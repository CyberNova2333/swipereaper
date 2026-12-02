# Root 生命周期脚本与 WebUI 桥接

为了在不修改系统分区的前提下同时适配 Magisk、KernelSU、KSU Next、APatch 与 MMRL，SwipeReaper 将底层托管全部留在数据分区，并通过纯 POSIX `sh` 脚本与白名单 JSON 桥接连接前端控制台。守护进程的底层处理流程可对照[事件流鉴权、防抖与保护机制](event-stream-and-guard.md)阅读。

## 跨框架生命周期与并发锁协同

模块刷入与运行时依赖四个互相配合的脚本入口（[第一方代码责任地图](../code-map.md)列出了完整所在位置）：
- **刷入阶段**（[module/META-INF/com/google/android/update-binary](../../module/META-INF/com/google/android/update-binary) 与 [module/customize.sh](../../module/customize.sh)）：传统 Magisk 刷入环境挂载 `/data`、检查 `$MAGISK_VER_CODE >= 20400` 并调用 `install_module`；随后 `customize.sh` 校验 `arm64-v8a` / `aarch64` 架构，首次安装从 `defaults/` 复制模板到 `/data/adb/swipereaper/`，升级时跳过已有文件保留用户规则，并对符号链接直接中止安装。
- **开机阶段**（[module/service.sh](../../module/service.sh)）：先检查 `$MODDIR/disable` 与 `$MODDIR/remove`，再脱离主流程进入后台异步等待 `sys.boot_completed=1`（受 `SWIPEREAPER_BOOT_WAIT_MAX` 上限保护，默认 90 次每次 2 秒）并延迟 10 秒后拉起 `swipereaperd`，防止阻塞后续模块的串行开机脚本。
- **交互与卸载**（[module/action.sh](../../module/action.sh) 与 [module/uninstall.sh](../../module/uninstall.sh)）：`action.sh` 在持锁后切换 `$STATE/paused` 状态并发出 `SIGHUP` 热通知守护进程，随后打印当前模式、统计与最近 5 条记录；`uninstall.sh` 发送 `SIGTERM`（超时后回退 `SIGKILL`）干净停掉守护并移除运行态文件，仅当 `PURGE_ON_UNINSTALL=true` 或存在 `.purge` 标记时一并移除配置目录。

由于用户可能同时点击管理器界面或终端修改文件，`module/lib/common.sh` 按用途使用两类锁：配置、名单与启停操作使用 `$STATE/.ctl.lock`（先实测 `flock` 的文件描述符能力；不可用时回落到 `mkdir` 锁。锁持有者使用实际子 Shell PID，只有确认持有者已退出才能回收；未发布持有者的空锁在有界等待后报忙，不按时间猜测删除）；历史与日志清空则与守护进程 [daemon/src/logger.rs](../../daemon/src/logger.rs) 共用 `$STATE/io.lock`，防止 `clear-logs` 清空后被守护缓存重写覆盖。缺少可用共享 `flock` 时拒绝清空，守护进程取得锁失败也不继续写入。首次补配置与保存策略使用同一把配置锁，并在持锁后重新检查文件是否缺失，避免默认值覆盖刚保存的用户策略。

## WebUI 白名单桥接与合法特性组合路由

前端 [module/webroot/api.mjs](../../module/webroot/api.mjs) 通过 [kernelsu.mjs](../../module/webroot/vendor/kernelsu.mjs) 的 `exec` 桥接调用 `/system/bin/sh /data/adb/modules/swipereaper/control.sh`，所有指令与参数在前端 `buildCommand` 与后端 `control.sh` 两侧实施严格对等校验（零 `eval`、禁止未引号展开、拒绝 `0x00–0x1F` 控制字符与注入符号）。

针对真实使用场景中最容易被忽视的组合与并发问题，桥接层与 [module/webroot/app.mjs](../../module/webroot/app.mjs) 采取了如下约束：

| 输入 / 用户操作场景 | 涉及模块与边界校验 | 系统执行与界面状态变化 | 异常或受限回退行为 |
| --- | --- | --- | --- |
| 处于 `MODE=whitelist` 且 `ALLOW_SYSTEM_APPS=true`，在 WebUI 开启开关或切换非核心系统应用 | `app.mjs` (`resolveAppRowState`, `setShowSystemApps`) + `control.sh` (`list-add` / `list-remove` 的 `blacklist` 参数) | 统一应用系统强停策略成功后自动展开隐藏的系统应用，系统应用卡片自动路由至 `blacklist.txt` 并显示“黑名单 / 划卡强停”标签 | 若 `ALLOW_SYSTEM_APPS=false`，该未加黑系统应用开关保持禁用；默认 `showSystemApps=false` 隐藏系统应用，可随时通过顶部“系统应用”或选项菜单显隐 |
| 在 `whitelist` 下尝试手动添加 `com.android.systemui` 或当前桌面 | `api.mjs` (`isCoreProtectedPackage`) + `control.sh` (`sr_is_core_protected`) | 前端直接拒绝提交；若直接调后端 `list-add`/`list-toggle` 加名单同样返回失败 JSON | 若该包此前已误入配置文件（`checked && locked`），界面与后端仍允许执行 `list-remove` 移出清理 |
| 用户编辑策略时发生 15s 状态刷新，或提交操作后桥接响应延迟 | `api.mjs` (`createApiClient` FIFO `queueTail`) + `app.mjs` (`configDraft` / `applyingConfig` / `policyCommitSeq`) | 策略编辑只更新草稿；Root 请求按先进先出顺序等待前一条 `executor` 实际结算，前端超时不会放开后台并发 | 响应与排队超时分别提示，页面保留未应用配置；名单使用明确的 add/remove，暂停使用 `set-paused true/false`，批量配置使用明确目标与基线版本，迟到成功后的同目标重试不会反转结果 |
| 宿主设备安装 450+ 个应用且系统内置 600+ 包导致列表过长 | `control.sh` (`emit_apps` 纯 Shell 零子进程 `case`) + `app.mjs` 卡片分页与 `enrichAppMeta` 分片 | `control.sh` 免 `sed`/`tr` 派生快速吐出 JSON，默认隐藏系统应用，每次展示 200 张 APP 卡片并提供“加载更多”、选项排序、异步图标（`ksu://icon/`）与元信息填充 | 若包信息或图标接口不可用（例如浏览器桌面预览或部分宿主版本），自动降级显示包名与色调首字母图标；手动刷新重新查询元信息，普通操作复用缓存，移除包的缓存会回收 |

## 策略草稿、统一应用与刷新

模式、延迟、音频保护、系统应用策略、卸载清理和日志级别共用 `configBaseline` / `configDraft`。快捷配置与策略页只修改页面草稿，连续编辑不会逐项调用 Root；运行状态与应用名单仍显示设备已保存策略，名单按钮按已保存模式即时路由。草稿仅存在当前页面，关闭页面不会自动保存。

“应用更改”通过一次 `apply-config` 提交基线 `configRevision` 与六项明确目标值。前后端共同校验字段类型和范围；控制脚本从同一配置快照取得规范值及语义版本，在一次配置锁内先判断目标是否已经保存，再比较基线。相同目标重试直接成功，不重复写入或通知；基线已被其他操作改变则返回冲突，前端保留原草稿与基线，等待明确刷新。需要保存时只进行一次配置文件原子替换和一次显式 HUP 通知。

保存成功使用响应里的规范配置立即更新基线，必要的状态和应用列表查询在后台继续；查询失败不会把已经确认的保存改报为失败。保存期间禁止重复提交；只读刷新与应用元信息加载不锁住本地策略编辑。失败、锁忙和未确认超时保留草稿，FIFO 仍等待后台执行器实际结算后才允许后续 Root 指令。

15 秒轮询、恢复页面可见、切换页签和主题不会覆盖未应用更改。显式“刷新”若遇到草稿，先显示放弃提示，允许取消或等待确认超时；再次确认后也只有读取成功才替换草稿。刷新过程中新增的编辑和保存后迟到的旧状态响应都有版本检查。“填入默认策略”只修改草稿，仍需统一应用。

## 配置兼容、进程身份与查询边界

`DELAY_MS` 写入端只接受 `100–30000` 内规范十进制整数；读取已有配置时与 Rust 一致处理引号、完整 Unicode White_Space、布尔别名和重复键的最后有效值。快照读取与文件渲染共用已验证的非空 UTF-8 来源，拒绝 NUL、非法编码和部分读取失败，避免将不可读取的配置误报为默认值或保存成功。批量保存和旧单键保存均在来源损坏时保留原文件；生命周期单键读取则返回调用方默认值，因此不可确认的 `PURGE_ON_UNINSTALL` 保持 `false`。

追加名单前补齐末尾换行，避免合并两个合法包名。启动、停止与卸载通过 `/proc/<pid>/exe` 核对守护身份，并在信号升级前复核；卸载先验证状态目录，再访问运行态文件。控制桥的包管理器与隐藏管理器查询使用现有系统/BusyBox `timeout` 有界执行；查询失败返回明确错误，保护不可确认时拒绝新增名单。

## 边界说明与本地验证

- WebUI 端 `module/webroot/index.html` 保留 `style-src 'self' 'unsafe-inline'` CSP 策略，用于兼容 KernelSU / APatch / MMRL 宿主动态注入 Monet 颜色或安全区变量，并将 `img-src` 扩展至 `ksu:` 以加载宿主 WebView 拦截提供的前端应用图标；首页快捷配置卡片（`#quick-config-card`）与策略设置页签共用 `.mode-seg-btn`、`.chip-btn[data-delay]` 与 `.config-switch` 双向状态同步；[module/webroot/style.css](../../module/webroot/style.css) 为 Android 10–12（WebView `< 111`）提供了不依赖 `color-mix()` 的预先色值回退。
- 两处延迟输入框均以 `step=1` 接受任意合法整数；原生浏览器验证补充了模拟 DOM 无法发现的表单约束检查。
- 本页所述脚本并发锁、450 包规模性能、WebUI 白名单/黑名单路由与 FIFO 请求队列可通过以下两项宿主测试验证：

```sh
sh tests/shell_test.sh && dash tests/shell_test.sh && busybox sh tests/shell_test.sh
node --test tests/webui.test.mjs
```

证据状态：除特别标注外，本页基于当前源码已确认。
