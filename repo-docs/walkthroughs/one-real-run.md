# 一次真实划卡的端到端运行跟踪

本页跟随一个最常见也最关键的用户动作：在最近任务界面将某个第三方应用卡片上划移除，最终触发或跳过包级强行停止。按 Home、切换应用或只打开最近任务界面均不是触发动作。输入是系统事件日志流中的任务移除记录；事件缓冲区对普通应用开放写入，且切回前台、内部任务迁移和音频播放都可能影响处置，因此需要依次核验来源、原因、归属与保护条件。通过后执行限定明确用户的 `am force-stop`，并尽力将命令结果写入 `history.tsv` 与运行日志。

难点在于最终任务清理日志可能丢失原始移除原因，同一卡片又会产生多条活动退出日志。因此既要从更早的明确请求保持划卡识别，也要让用户切回触发的取消持续有效，不能被迟到的清理日志重新排队。

如需先把握全局定位再深入细节，可在读完本流程后跳转至[第一方代码责任地图](../code-map.md)定位各阶段实现文件。

## Step 1: 守护进程启动与最近任务表预热

设备开机完成并延迟 10 秒后，启动脚本异步拉起守护进程并独占运行锁。守护进程首先读取持久化配置与当前默认桌面、输入法列表及第三方包集合，同时执行一次最近任务快照查询，将当前已存在的任务编号与对应包名预先装入内存中的有限容量任务表。能够确认组件与用户归属的既有任务可直接进入后续判断；信息不完整的任务保持未知，不推断为机主用户。

在代码实现中，这一步由 [daemon/src/main.rs](../../daemon/src/main.rs) 的初始化流程串联 `ConfigStore::load_from_dir`、`GuardState::refresh_all_if_stale` 与 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 的 `seed_task_map` 完成；其中 [daemon/src/task_map.rs](../../daemon/src/task_map.rs) 将表容量上限限定在 `512` 条，超出时按 `VecDeque` 队列弹出最久未活跃任务以防止长期运行内存泄漏。

## Step 2: 阻塞监听可信系统事件与维护包名映射

预热完成后，主线程以零轮询方式阻塞读取经过源头标签过滤的事件日志流，并在连接建立时通过时间与解析门控跳过启动重放的旧事件。每当系统服务创建新任务、绑定新活动或将任务切到前台时，解析器都会检查日志行携带的发送方 UID 是否属于系统进程（`1000` 或 `system`），确认可信后才更新任务表并记录当前活跃前台 `(user_id, package)`；若是普通应用自行向事件缓冲区写入的伪造记录，则会被直接丢弃。

具体解析与鉴权位于 [daemon/src/events.rs](../../daemon/src/events.rs) 的 `parse_trusted_event_line` 与 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 的 `handle_log_line_checked`。更细粒度的 UID 校验规则与历史重放门控边界，见[事件流鉴权、防抖与保护机制](../modules/event-stream-and-guard.md)。

## Step 3: 识别划卡意图并投递防抖延迟任务

在支持的系统移除路径上，划掉卡片会产生明确的 `wm_finish_activity` / `am_finish_activity`（`remove-task`），或后台活动的 `wm_destroy_activity`（`finish-imm:remove-task`）。守护进程核对完整字段、可信 UID 与任务用户，再按既有 TaskMap 中的原任务包安排防抖；活动组件不会替换卡片归属。精确原因及已核实诊断包装的 `wm_task_removed` 是补充入口。最终任务移除可能已丢失原始原因，因此无原因或通用删除不能单独授权，也不会撤销此前从明确请求得到的调度。

同一任务生命周期只消费一次移除意图，多个活动退出和最后的任务清理不会重复排队；用户切回取消后，迟到日志也不能重启这一次强停。创建、恢复和前台切换事件只维护状态或取消待执行任务；普通活动关闭、画中画关闭、栈移动、自动容量裁剪和未知 OEM 原因不会新增强停。

事件日志描述系统移除路径，不直接提供物理手势凭据；特权调用者也能调用同一任务移除接口。仅有含糊日志的 ROM 不通过前后台变化补猜划卡，具体支持规则与证据见[事件指南](../modules/event-stream-and-guard.md)。

调度入口见 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 对明确移除请求和 `AndroidEvent::TaskRemoved` 的处理，生命周期去重位于 [daemon/src/task_map.rs](../../daemon/src/task_map.rs)，延迟队列与取消代数计数则由 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 中的 `Scheduler::schedule` 维护。如果配置处于暂停状态，该划卡事件会在投递前直接跳过。

## Step 4: 防抖期切回取消与到期后安全护栏判定

在防抖等待窗口内，只要主线程收到同一应用重新绑定活动、切至前台或恢复显示的事件，就会立即递增该应用的取消代数并移除待强停任务，阻止仍未执行的待处理任务。若等待时间正常到期，后台执行线程被条件变量唤醒，先检查最新配置、暂停状态与内存中追踪的前台目标，再执行核心保护与黑白名单策略判定。

缓存策略允许强停后，重新读取目标用户当前的桌面、输入法和隐藏管理器，再查询当前活跃前台；开启音频保护时还会检查播放状态。耗时查询完成后，再检查取消代数、前台状态和配置是否变化。任何必需探测失败或数据不完整都会保守跳过。

其中任一道校验未通过（例如在白名单模式下面向已勾选放行的应用、命中默认桌面/输入法/隐藏 Root 管理器、或正在播放音乐），都会停止本次强停；策略与探测分支会尝试记录跳过原因，取消与暂停的提前返回不保证逐条记录。策略判定逻辑位于 [daemon/src/guard.rs](../../daemon/src/guard.rs) 的 `evaluate_stop_decision`，前台与音频核查则由 `AndroidExecutor` 调用 [daemon/src/events.rs](../../daemon/src/events.rs) 中的 `parse_foreground_targets` 与 `is_package_playing_audio_for_user` 完成。

## Step 5: 按明确用户执行强停与状态落盘

全部护栏均放行后，调度线程以独立参数调用 `/system/bin/am force-stop --user <user_id> <package>`。这是 Android 包级强行停止，机主用户 0 也显式传入；命令失败时记录错误，不去掉用户限制重试，也不降级为 `kill`。命令及其包装脚本的子进程共享独立进程组，超时一并终止。命令成功返回、失败以及进入策略或探测分支的跳过结果会尝试追加到历史账本；取得共享 I/O 锁并成功写入后才形成持久记录。`stopped` / `ok` 记录代表命令成功返回，尚未额外读取包的 stopped 标志；设置按钮状态需真机核对。运行日志满 `512KB` 时原子保留最近部分，已取消或尚未调度的事件不保证逐条入账。处理完队列后刷新供 WebUI 与控制脚本读取的状态快照。

对应执行器、带锁日志轮转与原子状态导出分别由 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 的 `AndroidExecutor::force_stop` 和 [daemon/src/logger.rs](../../daemon/src/logger.rs) 中的 `append_history`、`Logger::write_line` 与 `write_state_json` 实现。

## Step 6: 通过日志、Action 与 WebUI 验证端到端行为

在本地开发环境中，可以运行以下守护进程测试验证从事件解析、防抖取消、前台与音频跳过到强停执行的完整逻辑：

```sh
RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml
```

该测试套件在无警告条件下验证所有 `events`、`guard`、`scheduler` 与 `logcat` 回归用例；在真机环境中，则可通过控制脚本 `status`、管理器 Action 输出或 [Root 生命周期脚本与 WebUI 桥接](../modules/module-lifecycle-and-webui.md) 所述 WebUI「拦截记录」面板查看已持久化的近期处置结果；页面可见时默认每 15 秒刷新，也可手动刷新。

证据状态：除特别标注外，本页基于当前源码已确认。
