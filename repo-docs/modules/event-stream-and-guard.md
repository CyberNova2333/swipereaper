# 事件流鉴权、防抖与保护机制

SwipeReaper 的事件核心必须同时防范两类问题：来自非系统进程的伪造事件注入（绕过强停或诱导越权杀进程），以及合法场景下的误杀（多用户双开、跨壁垒画中画迁移、快速切回或后台播歌）。想回顾完整请求如何串行穿过整套管道，可回到[一次真实划卡的端到端运行跟踪](../walkthroughs/one-real-run.md)。

## 系统 UID 鉴权与历史重放门控

守护进程以 `-b events -v threadtime,uid -T 1 -s <watched_tags>` 启动 `logcat`，将内核与系统日志缓冲区过滤压力前移至 `logd`，并重定向 `stderr` 至空设备消除 64KB 管道阻塞风险。事件解析函数 `parse_trusted_event_line`（位于 [daemon/src/events.rs](../../daemon/src/events.rs)）要求完整的七字段头（日期、时间、UID、PID、TID、级别、标签）且时间戳有效；只有 UID 为 `1000` 或 `system` 的记录才进入处理。若设备不支持 UID 输出，[daemon/src/logcat.rs](../../daemon/src/logcat.rs) 保持鉴权要求并退避重连，不接受缺少身份的事件。

此外，`logcat -T 1` 会在流首输出诸如 `--------- beginning of events` 的横幅行及一条最近历史记录。为了避免重启守护时把重启前几分钟的旧划卡事件当作刚发生的划卡重新执行，`run_event_loop` 维护 `replay_gate_active` 状态：跨越横幅行与空行直至遇到第一条可信解析事件，再由 `is_historical_replay` 结合附着时间戳判断是否丢弃，历史事件直接丢弃，不更新任务归属、前台状态或取消代数，以免旧事件覆盖刚取得的最近任务快照。

## 划卡原因识别与多版本兼容

Android 10–16 与不同定制系统写入 `wm_task_removed` 的字段数目和分隔形式并不一致。`parse_event_line` 兼容以下主流结构：
- **Android 14–16 四字段**：`[taskId, rootTaskId, displayId, reason]`，其中尾段若含逗号（如某些定制字段）会重新拼接为完整 `reason`；
- **Android 10–13 两/三字段**：`[taskId, reason]` 或 `[taskId, rootTaskId, reason]`（明确不把 3 参数中的 `rootTaskId` 误认作 `user_id`）；
- **历史兼容标签**：`am_remove_task` 仅输出 `[taskId, stackId]` 无字符串原因时允许进入后续护栏复核。

`is_user_task_removal_reason` 只解析原因本身及其冒号分隔的原因项，统一大小写与连字符；随后的 Task/Activity 描述不参与意图授权。内部迁移原因不会因附带组件名恰好包含划卡字样而放行。

显示屏编号不代表 Android 用户。用户及任务归属来自最近任务快照的顶层正式 `userId` 与 `realActivity` / `mActivityComponent` / `origActivity` 字段，或观察到 `wm_create_task` 后绑定的首个活动。Intent、`affinity` 与描述文本不作为包身份；重复或歧义记录不建立映射，后续跨应用活动不覆盖原任务归属。无法确认用户时保持未知并跳过调度。完整快照按新旧顺序装载，容量不足时保留最新的 512 个任务。

## 决策案例对照表

下表以真实配置与运行输入演示 [daemon/src/guard.rs](../../daemon/src/guard.rs) 与 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 的边界判定结果（正常放行与各类拒绝分支）：

| 触发事件与系统状态输入 | 关键配置与探测结果 | 内部决策动作 | 最终结果与历史台账 (`history.tsv`) |
| --- | --- | --- | --- |
| 任务 `#142` (`com.example.game`, `u0`) 收到 UID `1000` `wm_task_removed` (`removeTask`) | `MODE=whitelist`、未入白名单、第三方应用、非前台、无活跃音频 | 到期后调用 `am force-stop --user 0 com.example.game` | 强停成功，记为 `stopped` / `ok` |
| 普通应用 UID `10234` 写入伪造 `wm_task_removed` (`[999,0,0,removeTask]`) | `parse_trusted_event_line` 检出发送方 UID 非 `1000`/`system` | 直接忽略该行，不移除 `TaskMap` 也不投递 | 拦截伪造事件，无副作用 |
| 任务 `#150` (`com.example.music`, `u0`) 划卡后 800ms 到期 | `SKIP_ACTIVE_AUDIO=true`；`dumpsys audio` 含 `u/pid:10200/555 state:started` 且 PackageManager 的 UID 映射包含该包 | `AndroidExecutor::is_playing_audio` 命中 Android 10–12 `u/pid` 映射 | 跳过强停，记为 `skipped` / `active-audio` |
| 任务 `#160` (`com.miui.home`, `u0`) 误入 `blacklist.txt` 且 `MODE=blacklist` | `GuardState` 解析到当前默认桌面为 `com.miui.home` | `evaluate_stop_decision` 命中 `SkipReason::DefaultLauncher` | 硬性豁免，记为 `skipped` / `default-launcher` |
| 工作分身用户 `u10` 上划卡关闭 `com.tencent.mm`，机主 `u0` 同包在前台 | 队列键为 `(10, "com.tencent.mm")`，前台跟踪键为 `(0, "com.tencent.mm")` | 防抖到期调用 `am force-stop --user 10 com.tencent.mm` | 仅清理工作用户 `u10` 残留，不影响机主前台会话 |

## 并发、缓存与边界注意事项

- **批量清除性能边界**：用户点击最近任务“全部清除”时会瞬间产生大量划卡到期任务；[daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 在 `AndroidExecutor` 内为 `dumpsys activity activities`、`dumpsys audio`、`dumpsys media_session` 启用 `300ms` 短时批缓存，避免单工作线程被连续 Binder 查询堵死。
- **执行前保护确认**：动态保护快照只在整批查询成功时替换；部分失败保留原集合并停止放行。在缓存策略允许强停时，还会针对目标用户重新查询当前桌面、启用输入法与隐藏管理器，避免仅依赖 15 秒旧快照。这些查询只由待处理事件触发，不产生后台轮询。
- **查询与动作边界**：关键查询非零退出、超时或输出截断时跳过强停；命令超时终止整组子进程。前台和音频查询结束后再次复核取消状态、当前前台和配置。所有强停均显式携带 `--user`，失败不扩大用户范围。
- **音频身份与缓存**：UID 映射以 PackageManager 数据为依据，保留共享 UID 下全部包名；缓存关联 `packages.list` 的 inode、长度与修改时间，目标包缺失或文件改变时重新查询，无法确认身份时跳过。媒体会话须有完整 owner 与 package 字段，并按正式顺序读取 active 和首个 state；前台目标仅从已支持的正式行首字段提取，不采信元数据文本中的同名字样。
- **配置与热重载同步**：`ConfigStore` 使用统一 `update_lock` 串行化 `inotify` 文件变更重载、`SIGHUP` 重载与 `SIGUSR1` 暂停翻转，瞬态读取失败或文件暂时缺失时保留上一次有效配置和名单；显式空名单仍表示清空，不会误将 `MODE=blacklist` 回退成 `whitelist`。
- **本地验证入口**：事件解析、UID 校验、历史重放门控、多用户队列与音频反查均可通过 `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml` 独立复核；文件锁与 `O_NOFOLLOW` 常量亦已在 NDK `aarch64-linux-android26-clang` `_Static_assert` 下静态确认，[Root 生命周期脚本与 WebUI 桥接](module-lifecycle-and-webui.md) 则负责从用户侧读写这些配置。

证据状态：除特别标注外，本页基于当前源码已确认。
