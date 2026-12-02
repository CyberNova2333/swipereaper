# 事件流鉴权、防抖与保护机制

SwipeReaper 的事件核心必须同时防范两类问题：来自非系统进程的伪造事件注入（绕过强停或诱导越权杀进程），以及合法场景下的误杀（多用户双开、跨壁垒画中画迁移、快速切回或后台播歌）。想回顾完整请求如何串行穿过整套管道，可回到[一次真实划卡的端到端运行跟踪](../walkthroughs/one-real-run.md)。

## 系统 UID 鉴权与历史重放门控

守护进程以 `-b events -v threadtime,uid -T 1 -s <watched_tags>` 启动 `logcat`，将内核与系统日志缓冲区过滤压力前移至 `logd`，并重定向 `stderr` 至空设备消除 64KB 管道阻塞风险。事件解析函数 `parse_trusted_event_line`（位于 [daemon/src/events.rs](../../daemon/src/events.rs)）检查每行中紧邻时间与 PID/TID 之后的 UID 字段：只有发送方为 `1000` 或 `system` 的记录才会被解析为有效窗口管理器事件；若旧版系统不支持 `-v uid` 参数导致子进程立即退出，[daemon/src/logcat.rs](../../daemon/src/logcat.rs) 才记录警告并回退至 `-v threadtime`（此时 UID 信任边界取决于宿主 `logcat` 版本）。

此外，`logcat -T 1` 会在流首输出诸如 `--------- beginning of events` 的横幅行及一条最近历史记录。为了避免重启守护时把重启前几分钟的旧划卡事件当作刚发生的划卡重新执行，`run_event_loop` 维护 `replay_gate_active` 状态：跨越横幅行与空行直至遇到第一条可信解析事件，再由 `is_historical_replay` 结合附着时间戳判断是否丢弃，且丢弃仅跳过调度而不阻塞 `TaskMap` 更新。

## 划卡原因识别与多版本兼容

Android 10–16 与不同定制系统写入 `wm_task_removed` 的字段数目和分隔形式并不一致。`parse_event_line` 兼容以下主流结构：
- **Android 14–16 四字段**：`[taskId, token, userId, reason]`，其中尾段若含逗号（如某些定制字段）会重新拼接为完整 `reason`；
- **Android 10–13 两/三字段**：`[taskId, reason]` 或 `[taskId, rootTaskId, reason]`（明确不把 3 参数中的 `rootTaskId` 误认作 `user_id`）；
- **历史兼容标签**：`am_remove_task` 仅输出 `[taskId, stackId]` 无字符串原因时允许进入后续护栏复核。

在 `is_user_task_removal_reason` 中，先剔除 `-`、`_` 与空白并将字符串归一化为小写，然后按冒号分片检查：**若存在明确拒绝标记（如 `removechild`、`reparent`、`destroyactivity`、`finishactivity`、`pip`、`appdied`、`destroydisplay`、`taskfragment`）且未明确包含 `removetask`，一律拒绝触发强停**；否则匹配 `removetask`、`recenttask`、`clearrecents`、`clearalltasks`、`cleanrecent`、`removerecent`、`swiped`、`dismiss`、`killtask` 放行。

## 决策案例对照表

下表以真实配置与运行输入演示 [daemon/src/guard.rs](../../daemon/src/guard.rs) 与 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 的边界判定结果（正常放行与各类拒绝分支）：

| 触发事件与系统状态输入 | 关键配置与探测结果 | 内部决策动作 | 最终结果与历史台账 (`history.tsv`) |
| --- | --- | --- | --- |
| 任务 `#142` (`com.example.game`, `u0`) 收到 UID `1000` `wm_task_removed` (`removeTask`) | `MODE=whitelist`、未入白名单、第三方应用、非前台、无活跃音频 | 到期后调用 `am force-stop com.example.game` | 强停成功，记为 `stopped` / `ok` |
| 普通应用 UID `10234` 写入伪造 `wm_task_removed` (`[999,0,0,removeTask]`) | `parse_trusted_event_line` 检出发送方 UID 非 `1000`/`system` | 直接忽略该行，不移除 `TaskMap` 也不投递 | 拦截伪造事件，无副作用 |
| 任务 `#150` (`com.example.music`, `u0`) 划卡后 800ms 到期 | `SKIP_ACTIVE_AUDIO=true`；`dumpsys audio` 含 `u/pid:10200/555 state:started` 且 `/proc/555/cmdline` 归属该包 | `AndroidExecutor::is_playing_audio` 命中 Android 10–12 `u/pid` 映射 | 跳过强停，记为 `skipped` / `active-audio` |
| 任务 `#160` (`com.miui.home`, `u0`) 误入 `blacklist.txt` 且 `MODE=blacklist` | `GuardState` 解析到当前默认桌面为 `com.miui.home` | `evaluate_stop_decision` 命中 `SkipReason::DefaultLauncher` | 硬性豁免，记为 `skipped` / `default-launcher` |
| 工作分身用户 `u10` 上划卡关闭 `com.tencent.mm`，机主 `u0` 同包在前台 | 队列键为 `(10, "com.tencent.mm")`，前台跟踪键为 `(0, "com.tencent.mm")` | 防抖到期调用 `am force-stop --user 10 com.tencent.mm` | 仅清理工作用户 `u10` 残留，不影响机主前台会话 |

## 并发、缓存与边界注意事项

- **批量清除性能边界**：用户点击最近任务“全部清除”时会瞬间产生大量划卡到期任务；[daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 在 `AndroidExecutor` 内为 `dumpsys activity activities`、`dumpsys audio`、`dumpsys media_session` 及进程 UID/包名映射启用 `300ms` 短时批缓存，避免单工作线程被连续 Binder 查询堵死。
- **配置与热重载同步**：`ConfigStore` 使用统一 `update_lock` 串行化 `inotify` 文件变更重载、`SIGHUP` 重载与 `SIGUSR1` 暂停翻转，瞬态读取失败时保留上一次有效配置而不会误将 `MODE=blacklist` 回退成 `whitelist`。
- **本地验证入口**：事件解析、UID 校验、历史重放门控、多用户队列与音频反查均可通过 `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml` 独立复核；文件锁与 `O_NOFOLLOW` 常量亦已在 NDK `aarch64-linux-android26-clang` `_Static_assert` 下静态确认，[Root 生命周期脚本与 WebUI 桥接](module-lifecycle-and-webui.md) 则负责从用户侧读写这些配置。

证据状态：除特别标注外，本页基于当前源码已确认。
