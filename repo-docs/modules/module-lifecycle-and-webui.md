# Root 生命周期脚本与 WebUI 桥接

为了在不修改系统分区的前提下同时适配 Magisk、KernelSU、KSU Next、APatch 与 MMRL，SwipeReaper 将底层托管全部留在数据分区，并通过纯 POSIX `sh` 脚本与白名单 JSON 桥接连接前端控制台。守护进程的底层处理流程可对照[事件流鉴权、防抖与保护机制](event-stream-and-guard.md)阅读。

## 跨框架生命周期与并发锁协同

模块刷入与运行时依赖四个互相配合的脚本入口（[第一方代码责任地图](../code-map.md)列出了完整所在位置）：
- **刷入阶段**（[module/META-INF/com/google/android/update-binary](../../module/META-INF/com/google/android/update-binary) 与 [module/customize.sh](../../module/customize.sh)）：传统 Magisk 刷入环境挂载 `/data`、检查 `$MAGISK_VER_CODE >= 20400` 并调用 `install_module`；随后 `customize.sh` 校验 `arm64-v8a` / `aarch64` 架构，首次安装从 `defaults/` 复制模板到 `/data/adb/swipereaper/`，升级时跳过已有文件保留用户规则，并对符号链接直接中止安装。
- **开机阶段**（[module/service.sh](../../module/service.sh)）：先检查 `$MODDIR/disable` 与 `$MODDIR/remove`，再脱离主流程进入后台异步等待 `sys.boot_completed=1`（受 `SWIPEREAPER_BOOT_WAIT_MAX` 上限保护，默认 90 次每次 2 秒）并延迟 10 秒后拉起 `swipereaperd`，防止阻塞后续模块的串行开机脚本。
- **交互与卸载**（[module/action.sh](../../module/action.sh) 与 [module/uninstall.sh](../../module/uninstall.sh)）：`action.sh` 在持锁后切换 `$STATE/paused` 状态并发出 `SIGHUP` 热通知守护进程，随后打印当前模式、统计与最近 5 条记录；`uninstall.sh` 发送 `SIGTERM`（超时后回退 `SIGKILL`）干净停掉守护并移除运行态文件，仅当 `PURGE_ON_UNINSTALL=true` 或存在 `.purge` 标记时一并移除配置目录。

由于用户可能同时点击管理器界面或终端修改文件，`module/lib/common.sh` 按用途区分锁：配置、名单与启停操作使用 `$STATE/.ctl.lock`（先实测 `flock` 的文件描述符能力；不可用时回落到 `mkdir` 锁。锁持有者使用实际子 Shell PID，只有确认持有者已退出才能回收；未发布持有者的空锁在有界等待后报忙，不按时间猜测删除）；历史与日志清空则与守护进程 [daemon/src/logger.rs](../../daemon/src/logger.rs) 共用 `$STATE/io.lock`，防止 `clear-logs` 清空后被守护缓存重写覆盖。缺少可用共享 `flock` 时拒绝清空，守护进程取得锁失败也不继续写入。首次补配置与保存策略使用同一把配置锁，并在持锁后重新检查文件是否缺失，避免默认值覆盖刚保存的用户策略。

所有可启动守护进程的交互入口在取得配置锁后重新检查 `disable` / `remove`，等待锁期间发生的禁用或卸载请求也会被尊重。卸载只获取控制锁，不依赖名单事务恢复成功，因此损坏的 pending 不会阻止停止守护进程；未启用清理时保留配置和损坏现场。普通配置读写及重启仍先恢复事务，恢复失败的重启不会先停止旧进程再尝试启动。

Android 常用的 `mksh` 会把通过 `exec N>>file` 保留的描述符设为执行外部命令时关闭；因此合法的 FD `flock` 也可能收到 `EBADF`，不能只根据旧探测失败就判断设备缺少工具。`_sr_flock_exec` 在真正执行外部锁命令时显式导出固定 FD 7、8、9，能力探测、加锁与解锁共用同一路径。探测仍要求第二次独立打开同一文件后竞争失败，拒绝 no-op 和将数字当成路径的实现。真实 `mksh` 与 util-linux / toybox 的隔离回归已覆盖修复前失败、修复后互斥及解锁；这不等于用户手机验收，也不改变真正缺少 FD 锁时的保守拒绝行为。

## 原生入口与共用界面

模块 HTML 由 [native-entry.mjs](../../module/webroot/native-entry.mjs) 自动启动，它向 `mountApp` 显式注入原生 API、元信息、图标、宿主偏好存储和原剪贴板实现。`app.mjs` 仅依赖无设备能力的 [contract.mjs](../../module/webroot/contract.mjs)；`api.mjs` 继续重导出原校验符号，命令构造、FIFO 和原生端点仍留在原生层。公开网页采用单独的内存入口，不加载这些原生能力，见[公开演示边界](public-demo.md)。模块默认自动刷新及宿主 CSP 保持原行为。

## WebUI 白名单桥接与合法特性组合路由

前端 [module/webroot/api.mjs](../../module/webroot/api.mjs) 调用 `/system/bin/sh /data/adb/modules/swipereaper/control.sh`，所有指令与参数在前端 `buildCommand` 与后端 `control.sh` 两侧实施严格对等校验（零 `eval`、禁止未引号展开、拒绝 `0x00–0x1F` 控制字符与注入符号）。`createBridgeExecutor` 在宿主提供原生 `spawn` 时优先使用它；缺少该能力才调用未修改的 [kernelsu.mjs](../../module/webroot/vendor/kernelsu.mjs) `exec`。已调用 `spawn` 后的失败不会通过另一接口重发命令，防止写入重复执行。

BakaSU 的[原生桥实现](https://github.com/Baka-SU/BakaSU/blob/8f80c0678b562177ebd96ac7a5b5310e6a21cb72/manager/app/src/main/java/org/bakasu/bakasu/ui/webui/WebViewInterface.kt)即使为 `exec` 传入回调，也会同步等 Shell 命令结束；`spawn` 将命令异步入队。第一方适配器在进入原生代码前注册逐行 stdout/stderr 和退出接收器，只在实际 `exit` 后结算执行器。单独 `error`、页面超时和输出超限都不提前释放 FIFO；非零退出后短暂保留接收器，兼容紧随其后的错误通知。创建 Root shell 仍可能同步耗时，缺少 `spawn` 的宿主也仍受单次同步查询耗时影响。

针对真实使用场景中最容易被忽视的组合与并发问题，桥接层与 [module/webroot/app.mjs](../../module/webroot/app.mjs) 采取了如下约束：

| 输入 / 用户操作场景 | 涉及模块与边界校验 | 系统执行与界面状态变化 | 异常或受限回退行为 |
| --- | --- | --- | --- |
| 处于已应用的 `MODE=whitelist` 且 `ALLOW_SYSTEM_APPS=true`，在 WebUI 开启非核心系统应用开关 | `app.mjs` (`resolveAppRowState`, `setShowSystemApps`) + `control.sh` (`apply-lists`) | 应用系统强停策略成功后自动展开隐藏的系统应用；系统应用卡片修改黑名单草稿并显示“未应用”，在名单页底部统一应用后保存到 `blacklist.txt` | 若 `ALLOW_SYSTEM_APPS=false`，未加黑系统应用开关保持禁用；未应用的策略草稿不改变名单路由，已应用路由变化会要求刷新旧名单草稿 |
| 在 `whitelist` 下尝试手动添加 `com.android.systemui` 或当前桌面 | `api.mjs` (`isCoreProtectedPackage`) + `control.sh` (`sr_is_core_protected`) | 前端拒绝新增；直接调用 `apply-lists` 或旧 `list-add`/`list-toggle` 新增同样返回失败 JSON | 若该包此前已误入配置文件（`checked && locked`），界面可暂存移出并统一 `apply-lists`；旧 CLI `list-remove` 保留清理兼容 |
| 用户编辑名单或策略时发生 15s 状态刷新，或提交后桥接响应延迟 | `api.mjs` (`createApiClient` FIFO `queueTail`) + `app.mjs` 两套草稿、提交代数与刷新版本检查 | 编辑只更新本页草稿；Root 请求等待前一条 `executor` 实际结算，前端超时不会放开后台并发；一个页面应用或刷新不丢弃另一个页面的草稿 | 响应与排队超时分别提示并保留草稿；名单和策略批量提交均携带明确目标与基线，迟到成功后同目标重试不会反转结果；暂停使用 `set-paused true/false` |
| 宿主设备安装 450+ 个应用且系统内置 600+ 包导致列表过长 | `control.sh` (`emit_apps` 逐包循环使用 Shell `case`) + `app.mjs` 卡片分页与 `enrichAppMeta` 分片 | `control.sh` 的逐包匹配与 JSON 输出循环不为每项派生 `sed`/`tr`，默认隐藏系统应用，每次展示 200 张 APP 卡片并提供“加载更多”、选项排序、异步图标（`ksu://icon/`）与元信息填充 | 若包信息或图标接口不可用（例如浏览器桌面预览或部分宿主版本），自动降级显示包名与色调首字母图标；手动刷新重新查询元信息，普通操作复用缓存，移除包的缓存会回收 |

## 首次加载与页签响应

首页初次连接和普通状态同步使用 `status-lite`，先显示运行状态、配置和两份名单，再取得应用列表。历史与日志使用独立的 `activity` 缓存，只在日志页需要时读取；15 秒内复用缓存，同类在途请求去重。切页立即显示已有数据，不等待 Root 请求；查询成功只清除该查询自己留下的错误提示，保留期间发生的其他错误。

应用列表读取前、日志页查询前和每次同步包元信息调用前，通过 `requestAnimationFrame` 后的任务让出绘制机会，并设置后台兜底。元信息默认每批 12 包，异常拆分重试也逐次让出；离开应用页或隐藏文档时中止后续批次，回来只补未缓存的包。元信息引发的卡片更新按 32ms 合并，隐藏页不重建列表。日志清空成功后增加独立提交序号，旧的活动响应不能重新填回已清空内容。

## 两页草稿、底部应用与刷新

首页集中管理黑白名单与应用列表，不再重复策略编辑控件。模式、延迟、音频保护、系统应用策略、卸载清理和日志级别在策略页使用 `configBaseline` / `configDraft`；名单开关、手动添加和移出在首页使用独立的 `listsBaseline` / `listsDraft`。每页的“应用更改”与“刷新”位于本页内容底部，只处理该页草稿。连续编辑只改页面状态，不逐项调用 Root；关闭 WebUI 不会自动保存。

名单草稿同时记录当时已经应用的模式与系统应用权限。未应用的策略不会改变名单操作含义；名单草稿未保存期间，这两项已应用策略发生变化时，界面保留原草稿、冻结其原路由并提示名单页刷新后重新选择。延迟、音频、卸载和日志策略变化不使名单无故冲突。运行指标继续展示设备已保存状态，卡片“未应用”标记区分本地编辑；本地待应用行的卡片获得 `is-pending` 类，已勾选开关轨道与滑块转为警示色（`style.css` 使用 `--warn-container` / `--on-warn-container`），首页静态提示与 `renderConsole` 动态模式提示均写明“更改先入草稿，需点底部「应用更改」保存后生效”，避免把暂存开关误读为已生效名单。名单页底部另列待应用更改，明确显示所属名单、加入/移出与包名，并允许逐项撤销；手动输入的未安装包名也能在此检查，不会因安装列表中缺少卡片而隐藏修改。

“应用更改”通过一次 `apply-config` 提交基线 `configRevision` 与六项明确目标值。前后端共同校验字段类型和范围；控制脚本从同一配置快照取得规范值及语义版本，在一次配置锁内先判断目标是否已经保存，再比较基线。相同目标重试直接成功，不重复写入或通知；基线已被其他操作改变则返回冲突，前端保留原草稿与基线，等待明确刷新。需要保存时只进行一次配置文件原子替换和一次显式 HUP 通知。

名单“应用更改”通过一次 `apply-lists` 提交已应用的模式、系统应用权限、原始两份名单和目标两份名单。前后端统一校验规范包名、重复项和容量；批量编辑提交的每份名单最多 1024 项，CSV 最多 16384 个 ASCII 字节。既有超限名单仍完整读取而不截断，名单页提示先在设备端精简后刷新并禁用批量编辑，策略页继续可用。后端持配置锁检查路由，再判断目标是否已经保存，最后比较原名单基线。冲突拒绝覆盖，已保存的同目标重试不重复写入；核心保护仍阻止新增受保护包，允许移出旧误配条目。

保存成功使用响应里的规范快照立即更新对应基线，必要的状态和应用列表查询在后台继续；查询失败不会把已经确认的保存改报为失败。保存期间禁止重复提交；只读刷新与应用元信息加载不锁住本地草稿编辑。失败、锁忙和未确认超时保留草稿，FIFO 仍等待后台执行器实际结算后才允许后续 Root 指令。

15 秒轮询、恢复页面可见、切换页签、主题和顶栏“刷新运行状态”都保留两页草稿。各页底部“刷新”若遇到本页草稿，先显示放弃提示，允许取消或等待确认超时；再次确认后也只有读取成功才替换该页草稿。刷新中新编辑和保存后迟到的旧状态响应分别有版本检查。“填入默认策略”只修改策略草稿，仍需统一应用。

## 双名单提交与中断恢复

`whitelist.txt` 和 `blacklist.txt` 仍保留原有用户配置路径；双文件保存通过专用 `.lists.lock` 与守护读取协调。写入顺序为先取得 `.ctl.lock`，再短暂持有 `.lists.lock`；守护只取得后者，启动与停止不持后者，避免控制脚本等待守护退出、守护又等待配置锁的循环等待。`status` / `status-lite` / `activity` / `apps` 在配置锁内校验配置与两名单的同一快照，慢速包管理器查询及历史、日志序列化在锁外执行。

补缺失名单的初始化路径也遵守名单锁。有 FD `flock` 时先等待读者退出再补写；缺少能力且通过现有 PID 身份检查识别为守护运行时拒绝补写，保留控制锁保护下的首次/停机初始化兼容。该兼容判断依赖现有 PID 生命周期约定，不对任意外部删除 PID 文件的状态作额外保证。

批量写入先把两份旧原文准备好，再原子发布为 `.lists.pending` 目录。随后替换两名单，最后原子移出该目录作为提交点。守护读取与提交互斥；若进程中断留下 pending，守护（包括首次启动）读取其中旧完整名单，后续控制操作先恢复旧文件再继续。pending 损坏或锁不可用时守护保守暂停，不以默认空名单继续强停；恢复后由文件事件或信号重新读取。这是进程中断恢复协议，不等于已验证断电持久性。

名单批量操作和旧 `list-add` / `list-remove` / `list-toggle` 写入都需要实际可用的文件描述符 `flock`，按 `.ctl.lock` → `.lists.lock` 顺序与守护完整读取互斥。缺少能力时明确失败并保留页面草稿及原文件；普通配置操作仍可使用控制锁的 `mkdir` 回退。成功批量保存将两份名单规范化为排序唯一包名，不保留原文件注释；失败回滚恢复旧原文。旧单项接口按与读取端一致的 Unicode 空白规则修改已验证来源，保留非目标原文；来源损坏、读取或替换失败时不写入、不发 HUP。守护将 `.lists.pending` 纳入现有 `inotify` 监听，仍不引入轮询；成功提交只发送一次显式 HUP，发送成功不代表守护已经确认热重载。

守护读取 live 名单时也验证普通文件类型、完整 UTF-8 和 NUL；任一明确错误都会保留旧完整策略并内部暂停，首次加载同样处理。文件指纹包含文件类型、inode 和 ctime，普通热重载也能识别指向原文件的链接替换。为保持已有兼容行为，仅缺失文件保留对应名单的最近成功值（首次为空）；明确空名单文件用于清空。内部暂停不会改写用户的 `paused` 标记，修复文件后重新加载，是否继续暂停仍服从用户原状态。

## 配置兼容、进程身份与查询边界

控制桥保留原有完整 `status` 接口，并增加两个严格无额外参数的只读入口：`status-lite` 返回运行状态、配置及版本、两份名单，省略历史和日志；`activity` 只返回 `ok`、最近 80 条历史与最近 150 行日志。两者复用原有配置/名单完整性检查，损坏来源仍明确失败，不生成虚假的可保存基线。`status-lite` 不读取历史与日志文件，三个状态/活动入口均不调用包管理器或 Magisk 查询；轻量读取不会削弱保存时的保护查询。

`tests/control_latency_test.py` 使用隔离目录和每次 150ms 的慢尾读夹具，核对轻量入口零日志读取、完整接口字段一致、错误码、参数数量及符号链接行为。耗时输出标为 `slow-tail fixture`，用于说明跳过的工作，不代表 Android 手机速度。

`ConfigStore` 对 `config.conf` 使用同样的完整性校验。非法 UTF-8、NUL、非普通文件或明确读取失败不再回退到可执行的默认模式，而是保留旧策略并内部暂停；首次遇到损坏也暂停。仅文件缺失或明确 0 字节暂时截断保留已有兼容处理，恢复合法文件后重新加载。Shell 的状态读取和保存接口继续将损坏来源报告为失败。

应用列表保护判断直接使用当前请求中的隐藏 Magisk 缓存，不再为每个普通包创建命令替换子进程。宿主 450 包隔离测量验证了派生进程数与耗时下降，具体设备延迟仍由 Android 包管理器和 WebView 宿主决定。

`DELAY_MS` 写入端只接受 `100–30000` 内规范十进制整数；读取已有配置时与 Rust 一致处理引号、完整 Unicode White_Space、布尔别名和重复键的最后有效值。快照读取与文件渲染共用已验证的非空 UTF-8 来源，拒绝 NUL、非法编码和部分读取失败，避免将不可读取的配置误报为默认值或保存成功。批量保存和旧单键保存均在来源损坏时保留原文件；生命周期单键读取则返回调用方默认值，因此不可确认的 `PURGE_ON_UNINSTALL` 保持 `false`。

追加名单前补齐末尾换行，避免合并两个合法包名。启动、停止与卸载通过 `/proc/<pid>/exe` 核对守护身份，并在信号升级前复核；卸载先验证状态目录，再访问运行态文件。控制桥的包管理器与隐藏管理器查询使用现有系统/BusyBox `timeout` 有界执行；查询失败返回明确错误，保护不可确认时拒绝新增名单。

## 边界说明与本地验证

- WebUI 端 `module/webroot/index.html` 保留 `style-src 'self' 'unsafe-inline'` CSP，兼容宿主动态注入 Monet 颜色或安全区变量；`img-src` 中的 `ksu:` 支持宿主应用图标。[module/webroot/style.css](../../module/webroot/style.css) 保留 Android 10–12（WebView `< 111`）的 pre-`color-mix()` 回退。纵向应用筛选区单独取消搜索容器原有 `flex-basis: 200px`，让搜索行按输入框的 40px 高度排列，日志横向搜索仍保留弹性宽度。
- 策略页延迟输入框以 `step=1` 接受任意合法整数；原生浏览器验证补充模拟 DOM 无法发现的表单约束和布局检查。两页底部按钮不悬浮覆盖应用卡片。
- 本页所述脚本并发锁、轻量读取、WebUI 白名单/黑名单路由与 FIFO 请求队列可通过以下宿主测试验证；CI 安装真实 `mksh` 与 `toybox`，避免只用 dash/ash 代替 Android Shell 兼容验证：

```sh
sh tests/shell_test.sh && dash tests/shell_test.sh && busybox sh tests/shell_test.sh
mksh tests/shell_test.sh
python3 tests/control_latency_test.py sh
python3 tests/control_latency_test.py mksh
node --test tests/webui.test.mjs
```

2026-12-03 的受控 Edge 移动视口对照使用 `b4a9bc1` 作为旧前端：完整状态模拟同步 550ms、轻量状态 25ms、应用枚举 400ms，元信息每包同步 2ms。首次观察到连接状态的 rAF 从 965.7ms 变为 47.7ms，计划在 100ms 发出的切页输入额外等待从 867.8ms 变为 0.2ms；单次 PM 最大连续调用从 80.0ms 变为 24.1ms。切离应用页后修复版的元信息调用与隐藏列表重绘均为 0，返回后 180 包继续加载，各场景命令最大并发为 1。这些数字只验证受控调度与桥接路径，未模拟真实 Root shell 创建成本，不能作为用户手机性能承诺。

证据状态：除特别标注外，本页基于当前源码已确认。
