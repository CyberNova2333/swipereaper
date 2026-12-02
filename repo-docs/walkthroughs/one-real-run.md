# 一次真实划卡的端到端运行跟踪

本页跟随一个最常见也最关键的用户动作：在最近任务界面将某个第三方应用卡片上划移除，最终触发或跳过进程强停。输入是系统事件日志流中的任务移除记录；难点在于守护进程不能只凭一条日志立刻杀进程——事件缓冲区对普通应用开放写入，且用户在动画期间切回前台、系统因画中画等内部原因移除任务、或应用正在后台播歌时，都必须精准识别并拒绝误杀；成功输出则是一次记录在 `history.tsv` 与运行日志中的准确 `am force-stop` 决策。

如需先把握全局定位再深入细节，可在读完本流程后跳转至[第一方代码责任地图](../code-map.md)定位各阶段实现文件。

## Step 1: 守护进程启动与最近任务表预热

设备开机完成并延迟 10 秒后，启动脚本异步拉起守护进程并独占运行锁。守护进程首先读取持久化配置与当前默认桌面、输入法列表及第三方包集合，同时执行一次最近任务快照查询，将当前已存在的任务编号与对应包名预先装入内存中的有限容量任务表。这一步确保模块在用户打开系统后立即对早已存在的历史任务卡片生效，而无需等待用户重新启动过一遍应用。

在代码实现中，这一步由 [daemon/src/main.rs](../../daemon/src/main.rs) 的初始化流程串联 `ConfigStore::load_from_dir`、`GuardState::refresh_all_if_stale` 与 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 的 `seed_task_map` 完成；其中 [daemon/src/task_map.rs](../../daemon/src/task_map.rs) 将表容量上限限定在 `512` 条，超出时按 `VecDeque` 队列弹出最久未活跃任务以防止长期运行内存泄漏。

## Step 2: 阻塞监听可信系统事件与维护包名映射

预热完成后，主线程以零轮询方式阻塞读取经过源头标签过滤的事件日志流，并在连接建立时通过时间与解析门控跳过启动重放的旧事件。每当系统服务创建新任务、绑定新活动或将任务切到前台时，解析器都会检查日志行携带的发送方 UID 是否属于系统进程（`1000` 或 `system`），确认可信后才更新任务表并记录当前活跃前台 `(user_id, package)`；若是普通应用自行向事件缓冲区写入的伪造记录，则会被直接丢弃。

具体解析与鉴权位于 [daemon/src/events.rs](../../daemon/src/events.rs) 的 `parse_trusted_event_line` 与 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 的 `handle_log_line`。更细粒度的 UID 校验规则与历史重放门控边界，见[事件流鉴权、防抖与保护机制](../modules/event-stream-and-guard.md)。

## Step 3: 识别划卡意图并投递防抖延迟任务

当用户上划卡片时，系统会写入一条任务移除事件。守护进程首先根据任务编号从任务表中取出并移出对应应用信息，接着检查移除原因是否属于用户主动清除（如 `removeTask`、`remove-task`、`cleanRecentTask` 等），而将 `removeChild`、`reparent`、`pip`、`destroyActivity` 等内部窗口迁移原因排除在外。校验通过后，守护进程不会立即强停，而是按配置好的防抖延迟时间将该 `(user_id, package)` 投入基于条件变量阻塞等待的调度队列。

调度入口见 [daemon/src/logcat.rs](../../daemon/src/logcat.rs) 对 `AndroidEvent::TaskRemoved` 的处理，延迟队列与取消代数计数则由 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 中的 `Scheduler::schedule` 维护。如果配置处于暂停状态，该划卡事件会在投递前直接跳过。

## Step 4: 防抖期切回取消与到期后安全护栏判定

在防抖等待窗口内，只要主线程收到同一应用重新绑定活动、切至前台或恢复显示的事件，就会立即递增该应用的取消代数并移除待强停任务，从而完全避免快速切屏误杀。若等待时间正常到期，后台执行线程被条件变量唤醒，并按顺序执行四道校验：检查最新热重载配置与暂停状态、核对追踪前台及重新查询当前活跃前台包名、执行核心保护与黑白名单策略判定，以及在开启音频保护时检查该应用是否处于活跃播放状态。

其中任一道校验未通过（例如在白名单模式下面向已勾选放行的应用、命中默认桌面/输入法/隐藏 Root 管理器、或正在播放音乐），都会记录跳过原因并终止强停。策略判定逻辑位于 [daemon/src/guard.rs](../../daemon/src/guard.rs) 的 `evaluate_stop_decision`，前台与音频核查则由 `AndroidExecutor` 调用 [daemon/src/events.rs](../../daemon/src/events.rs) 中的 `parse_foreground_targets` 与 `is_package_playing_audio_for_user` 完成。

## Step 5: 执行强停、回落兼容与状态落盘

全部护栏均放行后，调度线程直接通过 `execve` 调用 `/system/bin/am` 终止目标包进程（不经过外部 Shell），并在多用户场景下自动携带 `--user <uid>`（若特定 ROM 不支持则平滑回落为无 `--user` 调用）。无论本次结果是强停成功、保护跳过还是执行报错，守护进程都会在共享 I/O 锁保护下追加一条带时间戳记录到历史账本并写出运行日志（日志满 `512KB` 自动原子保留最近部分），最后刷新供 WebUI 与控制脚本读取的状态快照。

对应执行器、带锁日志轮转与原子状态导出分别由 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 的 `AndroidExecutor::force_stop` 和 [daemon/src/logger.rs](../../daemon/src/logger.rs) 中的 `append_history`、`Logger::write_line` 与 `write_state_json` 实现。

## Step 6: 通过日志、Action 与 WebUI 验证端到端行为

在本地开发环境中，可以运行以下守护进程测试验证从事件解析、防抖取消、前台与音频跳过到强停执行的完整逻辑：

```sh
RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml
```

该测试套件在无警告条件下验证所有 `events`、`guard`、`scheduler` 与 `logcat` 回归用例；在真机环境中，则可通过控制脚本 `status`、管理器 Action 输出或 [Root 生命周期脚本与 WebUI 桥接](../modules/module-lifecycle-and-webui.md) 所述 WebUI「拦截记录」面板实时查看每次划卡的最终处置结果。

证据状态：除特别标注外，本页基于当前源码已确认。
