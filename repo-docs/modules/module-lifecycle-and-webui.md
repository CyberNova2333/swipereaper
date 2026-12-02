# Root 生命周期脚本与 WebUI 桥接

为了在不修改系统分区的前提下同时适配 Magisk、KernelSU、KSU Next、APatch 与 MMRL，SwipeReaper 将底层托管全部留在数据分区，并通过纯 POSIX `sh` 脚本与白名单 JSON 桥接连接前端控制台。守护进程的底层处理流程可对照[事件流鉴权、防抖与保护机制](event-stream-and-guard.md)阅读。

## 跨框架生命周期与并发锁协同

模块刷入与运行时依赖四个互相配合的脚本入口（[第一方代码责任地图](../code-map.md)列出了完整所在位置）：
- **刷入阶段**（[module/META-INF/com/google/android/update-binary](../../module/META-INF/com/google/android/update-binary) 与 [module/customize.sh](../../module/customize.sh)）：传统 Magisk 刷入环境挂载 `/data`、检查 `$MAGISK_VER_CODE >= 20400` 并调用 `install_module`；随后 `customize.sh` 校验 `arm64-v8a` / `aarch64` 架构，首次安装从 `defaults/` 复制模板到 `/data/adb/swipereaper/`，升级时跳过已有文件保留用户规则，并对符号链接直接中止安装。
- **开机阶段**（[module/service.sh](../../module/service.sh)）：先检查 `$MODDIR/disable` 与 `$MODDIR/remove`，再脱离主流程进入后台异步等待 `sys.boot_completed=1`（受 `SWIPEREAPER_BOOT_WAIT_MAX` 上限保护，默认 90 次每次 2 秒）并延迟 10 秒后拉起 `swipereaperd`，防止阻塞后续模块的串行开机脚本。
- **交互与卸载**（[module/action.sh](../../module/action.sh) 与 [module/uninstall.sh](../../module/uninstall.sh)）：`action.sh` 在持锁后切换 `$STATE/paused` 状态并发出 `SIGHUP` 热通知守护进程，随后打印当前模式、统计与最近 5 条记录；`uninstall.sh` 发送 `SIGTERM`（超时后回退 `SIGKILL`）干净停掉守护并移除运行态文件，仅当 `PURGE_ON_UNINSTALL=true` 或存在 `.purge` 标记时一并移除配置目录。

由于用户可能同时点击管理器界面或终端修改文件，`module/lib/common.sh` 按用途区分锁：配置、名单与启停操作使用 `$STATE/.ctl.lock`（先实测 `flock` 的文件描述符能力；不可用时回落到 `mkdir` 锁。锁持有者使用实际子 Shell PID，只有确认持有者已退出才能回收；未发布持有者的空锁在有界等待后报忙，不按时间猜测删除）；历史与日志清空则与守护进程 [daemon/src/logger.rs](../../daemon/src/logger.rs) 共用 `$STATE/io.lock`，防止 `clear-logs` 清空后被守护缓存重写覆盖。缺少可用共享 `flock` 时拒绝清空，守护进程取得锁失败也不继续写入。首次补配置与保存策略使用同一把配置锁，并在持锁后重新检查文件是否缺失，避免默认值覆盖刚保存的用户策略。

## WebUI 白名单桥接与合法特性组合路由

前端 [module/webroot/api.mjs](../../module/webroot/api.mjs) 通过 [kernelsu.mjs](../../module/webroot/vendor/kernelsu.mjs) 的 `exec` 桥接调用 `/system/bin/sh /data/adb/modules/swipereaper/control.sh`，所有指令与参数在前端 `buildCommand` 与后端 `control.sh` 两侧实施严格对等校验（零 `eval`、禁止未引号展开、拒绝 `0x00–0x1F` 控制字符与注入符号）。

针对真实使用场景中最容易被忽视的组合与并发问题，桥接层与 [module/webroot/app.mjs](../../module/webroot/app.mjs) 采取了如下约束：

| 输入 / 用户操作场景 | 涉及模块与边界校验 | 系统执行与界面状态变化 | 异常或受限回退行为 |
| --- | --- | --- | --- |
| 处于已应用的 `MODE=whitelist` 且 `ALLOW_SYSTEM_APPS=true`，在 WebUI 开启非核心系统应用开关 | `app.mjs` (`resolveAppRowState`, `setShowSystemApps`) + `control.sh` (`apply-lists`) | 应用系统强停策略成功后自动展开隐藏的系统应用；系统应用卡片修改黑名单草稿并显示“未应用”，在名单页底部统一应用后保存到 `blacklist.txt` | 若 `ALLOW_SYSTEM_APPS=false`，未加黑系统应用开关保持禁用；未应用的策略草稿不改变名单路由，已应用路由变化会要求刷新旧名单草稿 |
| 在 `whitelist` 下尝试手动添加 `com.android.systemui` 或当前桌面 | `api.mjs` (`isCoreProtectedPackage`) + `control.sh` (`sr_is_core_protected`) | 前端拒绝新增；直接调用 `apply-lists` 或旧 `list-add`/`list-toggle` 新增同样返回失败 JSON | 若该包此前已误入配置文件（`checked && locked`），界面可暂存移出并统一 `apply-lists`；旧 CLI `list-remove` 保留清理兼容 |
| 用户编辑名单或策略时发生 15s 状态刷新，或提交后桥接响应延迟 | `api.mjs` (`createApiClient` FIFO `queueTail`) + `app.mjs` 两套草稿、提交代数与刷新版本检查 | 编辑只更新本页草稿；Root 请求等待前一条 `executor` 实际结算，前端超时不会放开后台并发；一个页面应用或刷新不丢弃另一个页面的草稿 | 响应与排队超时分别提示并保留草稿；名单和策略批量提交均携带明确目标与基线，迟到成功后同目标重试不会反转结果；暂停使用 `set-paused true/false` |
| 宿主设备安装 450+ 个应用且系统内置 600+ 包导致列表过长 | `control.sh` (`emit_apps` 逐包循环使用 Shell `case`) + `app.mjs` 卡片分页与 `enrichAppMeta` 分片 | `control.sh` 的逐包匹配与 JSON 输出循环不为每项派生 `sed`/`tr`，默认隐藏系统应用，每次展示 200 张 APP 卡片并提供“加载更多”、选项排序、异步图标（`ksu://icon/`）与元信息填充 | 若包信息或图标接口不可用（例如浏览器桌面预览或部分宿主版本），自动降级显示包名与色调首字母图标；手动刷新重新查询元信息，普通操作复用缓存，移除包的缓存会回收 |

## 两页草稿、底部应用与刷新

首页集中管理黑白名单与应用列表，不再重复策略编辑控件。模式、延迟、音频保护、系统应用策略、卸载清理和日志级别在策略页使用 `configBaseline` / `configDraft`；名单开关、手动添加和移出在首页使用独立的 `listsBaseline` / `listsDraft`。每页的“应用更改”与“刷新”位于本页内容底部，只处理该页草稿。连续编辑只改页面状态，不逐项调用 Root；关闭 WebUI 不会自动保存。

名单草稿同时记录当时已经应用的模式与系统应用权限。未应用的策略不会改变名单操作含义；名单草稿未保存期间，这两项已应用策略发生变化时，界面保留原草稿、冻结其原路由并提示名单页刷新后重新选择。延迟、音频、卸载和日志策略变化不使名单无故冲突。运行指标继续展示设备已保存状态，卡片“未应用”标记区分本地编辑。名单页底部另列待应用更改，明确显示所属名单、加入/移出与包名，并允许逐项撤销；手动输入的未安装包名也能在此检查，不会因安装列表中缺少卡片而隐藏修改。

“应用更改”通过一次 `apply-config` 提交基线 `configRevision` 与六项明确目标值。前后端共同校验字段类型和范围；控制脚本从同一配置快照取得规范值及语义版本，在一次配置锁内先判断目标是否已经保存，再比较基线。相同目标重试直接成功，不重复写入或通知；基线已被其他操作改变则返回冲突，前端保留原草稿与基线，等待明确刷新。需要保存时只进行一次配置文件原子替换和一次显式 HUP 通知。

名单“应用更改”通过一次 `apply-lists` 提交已应用的模式、系统应用权限、原始两份名单和目标两份名单。前后端统一校验规范包名、重复项和容量；批量编辑提交的每份名单最多 1024 项，CSV 最多 16384 个 ASCII 字节。既有超限名单仍完整读取而不截断，名单页提示先在设备端精简后刷新并禁用批量编辑，策略页继续可用。后端持配置锁检查路由，再判断目标是否已经保存，最后比较原名单基线。冲突拒绝覆盖，已保存的同目标重试不重复写入；核心保护仍阻止新增受保护包，允许移出旧误配条目。

保存成功使用响应里的规范快照立即更新对应基线，必要的状态和应用列表查询在后台继续；查询失败不会把已经确认的保存改报为失败。保存期间禁止重复提交；只读刷新与应用元信息加载不锁住本地草稿编辑。失败、锁忙和未确认超时保留草稿，FIFO 仍等待后台执行器实际结算后才允许后续 Root 指令。

15 秒轮询、恢复页面可见、切换页签、主题和顶栏“刷新运行状态”都保留两页草稿。各页底部“刷新”若遇到本页草稿，先显示放弃提示，允许取消或等待确认超时；再次确认后也只有读取成功才替换该页草稿。刷新中新编辑和保存后迟到的旧状态响应分别有版本检查。“填入默认策略”只修改策略草稿，仍需统一应用。

## 双名单提交与中断恢复

`whitelist.txt` 和 `blacklist.txt` 仍保留原有用户配置路径；双文件保存通过专用 `.lists.lock` 与守护读取协调。写入顺序为先取得 `.ctl.lock`，再短暂持有 `.lists.lock`；守护只取得后者，启动与停止不持后者，避免控制脚本等待守护退出、守护又等待配置锁的循环等待。`status` / `apps` 在配置锁内取得配置与两名单的同一快照，慢速包管理器查询在锁外执行。

批量写入先把两份旧原文准备好，再原子发布为 `.lists.pending` 目录。随后替换两名单，最后原子移出该目录作为提交点。守护读取与提交互斥；若进程中断留下 pending，守护（包括首次启动）读取其中旧完整名单，后续控制操作先恢复旧文件再继续。pending 损坏或锁不可用时守护保守暂停，不以默认空名单继续强停；恢复后由文件事件或信号重新读取。这是进程中断恢复协议，不等于已验证断电持久性。

新名单批量操作需要实际可用的文件描述符 `flock`；缺少能力时明确失败并保留页面草稿，不能把两个独立重命名当作完整事务。成功批量保存将两份名单规范化为排序唯一包名，不保留原文件注释；失败回滚恢复旧原文。旧单项名单接口保留兼容。守护将 `.lists.pending` 纳入现有 `inotify` 监听，仍不引入轮询；成功提交只发送一次显式 HUP，发送成功不代表守护已经确认热重载。

## 配置兼容、进程身份与查询边界

`DELAY_MS` 写入端只接受 `100–30000` 内规范十进制整数；读取已有配置时与 Rust 一致处理引号、完整 Unicode White_Space、布尔别名和重复键的最后有效值。快照读取与文件渲染共用已验证的非空 UTF-8 来源，拒绝 NUL、非法编码和部分读取失败，避免将不可读取的配置误报为默认值或保存成功。批量保存和旧单键保存均在来源损坏时保留原文件；生命周期单键读取则返回调用方默认值，因此不可确认的 `PURGE_ON_UNINSTALL` 保持 `false`。

追加名单前补齐末尾换行，避免合并两个合法包名。启动、停止与卸载通过 `/proc/<pid>/exe` 核对守护身份，并在信号升级前复核；卸载先验证状态目录，再访问运行态文件。控制桥的包管理器与隐藏管理器查询使用现有系统/BusyBox `timeout` 有界执行；查询失败返回明确错误，保护不可确认时拒绝新增名单。

## 边界说明与本地验证

- WebUI 端 `module/webroot/index.html` 保留 `style-src 'self' 'unsafe-inline'` CSP，兼容宿主动态注入 Monet 颜色或安全区变量；`img-src` 中的 `ksu:` 支持宿主应用图标。[module/webroot/style.css](../../module/webroot/style.css) 保留 Android 10–12（WebView `< 111`）的 pre-`color-mix()` 回退。纵向应用筛选区单独取消搜索容器原有 `flex-basis: 200px`，让搜索行按输入框的 40px 高度排列，日志横向搜索仍保留弹性宽度。
- 策略页延迟输入框以 `step=1` 接受任意合法整数；原生浏览器验证补充模拟 DOM 无法发现的表单约束和布局检查。两页底部按钮不悬浮覆盖应用卡片。
- 本页所述脚本并发锁、450 包规模性能、WebUI 白名单/黑名单路由与 FIFO 请求队列可通过以下两项宿主测试验证：

```sh
sh tests/shell_test.sh && dash tests/shell_test.sh && busybox sh tests/shell_test.sh
node --test tests/webui.test.mjs
```

证据状态：除特别标注外，本页基于当前源码已确认。
