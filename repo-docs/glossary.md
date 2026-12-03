# 项目术语表

本页收录 SwipeReaper 文档中反复出现、且在本项目内具有特定边界的概念，帮助读者避免与通用 Android 术语混淆；欲按代码结构进一步查阅，可跳转[第一方代码责任地图](code-map.md)。

| 术语 | 项目里的意思 | 延伸阅读 |
| --- | --- | --- |
| 划卡 | 在最近任务中移除某应用的卡片；Home、切换应用和仅打开最近任务均不属于划卡。实现依赖可辨识的系统移除原因 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 强行停止 (`force-stop`) | 对明确 Android 用户执行包级系统强停，采用设置页同级接口；不等同于只杀进程。设置按钮状态需要真机验收 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| `remove-task` | 系统任务移除接口的明确原因；在正式 finish 字段或已核实的任务移除包装中精确识别，不做模糊关键词搜索 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| `removeTask` | AOSP 通用任务清理的默认原因，不能单独证明最近任务卡片移除，因此不授权强停 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 白名单模式 (`MODE=whitelist`) | 识别划卡后的默认动作是“放行名单内应用，强停其余所有非受保护第三方应用”；若同时开启允许强停系统应用，则仅额外强停写入黑名单中的非核心系统应用 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| 黑名单模式 (`MODE=blacklist`) | 默认动作是“仅强停明确写入黑名单的应用”，其余第三方与系统应用在划卡后均不受影响 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 控制桥接脚本 (`control.sh`) | Root 模块的命令行控制桥接后端（`module/control.sh`），同时服务于 `action.sh` 与 WebUI，负责状态查询、暂停/恢复切换、名单/配置原子读写与历史查询 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `status-lite` | 只读取运行状态、配置与两份名单的轻量接口；首页及普通同步使用，省略历史和日志 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `activity` | 日志页按需读取最近历史与日志的接口；与策略/名单草稿分开缓存 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| 原生 `spawn` | 宿主提供的异步命令执行桥；收到真实退出事件后才释放 FIFO，缺少能力时使用原有 `exec` | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| WebUI 控制逻辑 (`app.mjs`) | 独立浏览器端模块（`module/webroot/app.mjs`），负责 Monet 极性探测、三页签状态管理、分页与差异渲染，并通过 `api.mjs` 调用控制桥接脚本 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| 命令执行特征 (`AndroidExecutor`) | `daemon/src/scheduler.rs` 定义的 Android 命令执行抽象，将真实 `am`/`cmd` 调用与延迟防抖及强停调度解耦，便于宿主机单元测试注入桩实现 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 系统 UID 门禁 | 守护进程借助 `logcat -v threadtime,uid` 校验每条事件日志的发送者身份，只承认 UID 为 `1000` 或 `system` 的系统进程消息，防止普通应用自行调用事件日志接口发起伪造 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 任务表 (`TaskMap`) | 守护进程维护在内存中的任务编号到应用包名和用户编号的映射表，开机预热并随系统事件实时更新，容量限制在 512 条并按最久未活跃顺序淘汰 | [一次真实划卡的端到端运行跟踪](walkthroughs/one-real-run.md) |
| 防抖取消代数 | 为每个 `(user_id, package)` 维护的单调递增序号，用于在延迟倒计时结束前因用户重新切换回该应用而让已入队的强停任务失效 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 历史重放门控 | 守护进程附着事件流初期跨越横幅和空白行、专门识别并跳过 `-T 1` 带出的重启前旧划卡事件的保护窗口，避免开机或重连瞬间误杀 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 核心保护名单 | 由系统关键包、输入法、当前默认桌面与各类 Root/模块管理器构成的不可强停防线，即使被人工写入黑名单也会在运行前被强制豁免 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 音频豁免 | 到期强停前综合音频配置与媒体会话状态判断应用是否正在播放声音，包含通过系统进程表将低版本 Android 的用户与进程号反查为包名 | [事件流鉴权、防抖与保护机制](modules/event-stream-and-guard.md) |
| 分用途锁协同 | `.ctl.lock` 串行化控制脚本，`.lists.lock` 只协调名单提交与守护读取，`io.lock` 协调日志/历史写入与清空；生命周期等待不占用名单读锁 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `.lists.lock` | 双名单保存和守护快照读取共用的短期文件锁，避免读取两份名单更新到一半的状态 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `.lists.pending` | 正在提交的双名单事务所保留的旧完整快照目录；原子移出是提交点，中断后用于读取旧策略和回滚 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `apply-lists` | WebUI 在本地暂存全部名单更改后调用的一次批量命令；比较原名单及已应用的模式/系统应用权限再保存明确目标 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `blacklist.txt` | 黑名单文件；黑名单模式的目标集合，也是白名单模式下允许强停非核心系统应用时使用的明确名单 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |
| `SIGHUP` | 控制脚本请求守护重新读取配置的信号；发送成功不代表守护已经确认加载完成 | [Root 生命周期脚本与 WebUI 桥接](modules/module-lifecycle-and-webui.md) |

证据状态：除特别标注外，本页基于当前源码已确认。
