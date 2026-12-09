# 事件流鉴权、防抖与保护机制

SwipeReaper 的事件核心必须同时防范两类问题：来自非系统进程的伪造事件注入（绕过强停或诱导越权杀进程），以及合法场景下的误杀（多用户双开、跨壁垒画中画迁移、快速切回或后台播歌）。想回顾完整请求如何串行穿过整套管道，可回到[一次真实划卡的端到端运行跟踪](../walkthroughs/one-real-run.md)。

## 系统 UID 鉴权与历史重放门控

守护进程以 `-b events -v threadtime,uid -T 1 -s <watched_tags>` 启动 `logcat`，将内核与系统日志缓冲区过滤压力前移至 `logd`，并重定向 `stderr` 至空设备消除 64KB 管道阻塞风险。事件解析函数 `parse_trusted_event_line`（位于 [daemon/src/events.rs](../../daemon/src/events.rs)）要求完整的七字段头（日期、时间、UID、PID、TID、级别、标签）且时间戳有效；只有 UID 为 `1000` 或 `system` 的记录才进入处理。若设备不支持 UID 输出，[daemon/src/logcat.rs](../../daemon/src/logcat.rs) 保持鉴权要求并退避重连，不接受缺少身份的事件。

此外，`logcat -T 1` 会在流首输出诸如 `--------- beginning of events` 的横幅行及一条最近历史记录。为了避免重启守护时把重启前几分钟的旧划卡事件当作刚发生的划卡重新执行，`run_event_loop` 维护 `replay_gate_active` 状态：跨越横幅行与空行直至遇到第一条可信解析事件，再由 `is_historical_replay` 结合附着时间戳判断是否丢弃，历史事件直接丢弃，不更新任务归属、前台状态或取消代数，以免旧事件覆盖刚取得的最近任务快照。

## 划卡原因识别与多版本兼容

“划卡”定义为移除最近任务中的应用卡片。Home、应用切换和仅打开最近任务界面不调度强停；创建、恢复和前台事件只维护映射、前台状态或取消待执行项。不同 AOSP 版本在最终任务清理时可能丢失原始原因，因此不能只监听最后的 `wm_task_removed`，也不能把通用删除一律当作划卡。

以下系统活动事件使用完整五字段 `[userId, token, taskId, component, reason]`，仅精确原因匹配时归一化为明确的任务移除请求：

| 系统事件 | 正式原因 | 已核实的 AOSP 来源 |
| --- | --- | --- |
| `am_finish_activity` | `remove-task` | [Android 10 EventLogTags](https://github.com/aosp-mirror/platform_frameworks_base/blob/37a24f52e6be75e7f7db461e3bee465152318c99/services/core/java/com/android/server/am/EventLogTags.logtags)、[ActivityStack](https://github.com/aosp-mirror/platform_frameworks_base/blob/37a24f52e6be75e7f7db461e3bee465152318c99/services/core/java/com/android/server/wm/ActivityStack.java) |
| `wm_finish_activity` | `remove-task` | [Android 12 ActivityRecord](https://github.com/aosp-mirror/platform_frameworks_base/blob/c53e71dc397de7486c9a8899f71598c3c3a18d44/services/core/java/com/android/server/wm/ActivityRecord.java) 保留移除请求原始原因，随后任务清理可能改用通用原因 |
| `wm_destroy_activity` | `finish-imm:remove-task` | [现代 Task](https://github.com/aosp-mirror/platform_frameworks_base/blob/1cdfff555f4a21f71ccc978290e2e212e2f8b168/services/core/java/com/android/server/wm/Task.java)、[ActivityRecord](https://github.com/aosp-mirror/platform_frameworks_base/blob/1cdfff555f4a21f71ccc978290e2e212e2f8b168/services/core/java/com/android/server/wm/ActivityRecord.java) 中非前台、不可见活动的直接销毁分支 |

这些事件仍要求系统 UID，字段有效且用户与已知任务映射一致。组件字段只作结构验证，不能覆盖原任务包归属；缺少已知映射时保守跳过。普通 finish/destroy、无原因和任何自由组合后缀都不授权强停。

`wm_task_removed` 作为补充路径，可识别四字段 `[taskId, rootTaskId, displayId, reason]`、两字段 `[taskId, reason]` 和三字段 `[taskId, rootTaskId, reason]`；尾段含逗号时重新拼接为完整原因。根任务和显示屏编号允许有符号系统值，均不当作 Android 用户编号。`is_user_task_removal_reason` 仅接受下列精确形状：

| 原因形状 | 处理 |
| --- | --- |
| `remove-task` | 接受明确的任务移除接口路径 |
| `removeChild:remove-task last r=<非空诊断内容>` | 接受旧 AOSP 的一层固定包装 |
| `remove-task, last child = <非空诊断内容>` | 接受新 AOSP 固定诊断后缀；兼容解析器去掉逗号后空格 |
| 无原因、通用 `removeTask`、内部迁移/画中画原因、其他包装或未核实 OEM 同义词 | 不安排强停 |

Task/Activity 诊断文本不参与授权，也不从任意位置搜索“swipe”或“removeTask”。历史 `am_remove_task` 仍可解析，但仅有 `[taskId, stackId]` 时不能单独调度：该事件也可能来自任务栈移动。只提供通用/无原因删除且没有上述明确活动请求的系统，无法可靠识别划卡；不使用失去前台来补猜。`recent-task-trimmed` 同时用于自动容量裁剪，不能直接当作用户“全部清除”；批量清除是否有效仍取决于每个任务能否满足同样规则。

同一任务生命周期只消费一次明确移除请求；多个活动依次退出以及最终任务移除不会重复安排，也不会把切回前台已经取消的强停重新排队。存活映射携带消费标记，独立的有界记录为已经删除或淘汰的任务暂时保留标记；记录轮换不清除仍存活任务的消费状态。仅明确的新任务创建重置同 ID 的生命周期，任务快照刷新和前台切换不重置。恢复事件若携带正式任务编号与明确用户，还会取消该用户原任务宿主的待强停，覆盖卡片中嵌入其他应用页面的情况。

[AOSP Launcher3 的单卡移除入口](https://android.googlesource.com/platform/packages/apps/Launcher3/+/0377a8453d83caae456ac2ad69a2ec4669d76da3/quickstep/recents_ui_overrides/src/com/android/quickstep/views/RecentsView.java) 调用系统 `removeTask`。日志可以证明系统走了这条移除路径，不能证明一次物理手势；具有系统权限的其他调用者也能走同一接口。此处是有依据的事件识别边界，不是针对所有 ROM 的手势鉴定保证；卡片已无活动、日志缺失或无法确认原任务归属时仍可能跳过。

显示屏编号不代表 Android 用户。用户及任务归属来自最近任务快照的顶层正式 `userId` 与 `realActivity` / `mActivityComponent` / `origActivity` 字段，或观察到 `wm_create_task` 后绑定的首个活动。Intent、`affinity` 与描述文本不作为包身份；重复或歧义记录不建立映射，后续跨应用活动不覆盖原任务归属。无法确认用户时保持未知并跳过调度。完整快照按新旧顺序装载，容量不足时保留最新的 512 个任务。

## 决策案例对照表

下表以真实配置与运行输入演示 [daemon/src/guard.rs](../../daemon/src/guard.rs) 与 [daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 的边界判定结果（正常放行与各类拒绝分支）：

| 触发事件与系统状态输入 | 关键配置与探测结果 | 内部决策动作 | 最终结果与历史台账 (`history.tsv`) |
| --- | --- | --- | --- |
| 任务 `#142` (`com.example.game`, `u0`) 收到 UID `1000` `wm_task_removed` (`remove-task`) | `MODE=whitelist`、未入白名单、第三方应用、非前台、无活跃音频 | 到期后调用 `am force-stop --user 0 com.example.game` | 命令成功返回时记为 `stopped` / `ok`；未额外读取 stopped 状态 |
| 普通应用 UID `10234` 写入伪造 `wm_task_removed` (`[999,0,0,remove-task]`) | `parse_trusted_event_line` 检出发送方 UID 非 `1000`/`system` | 直接忽略该行，不移除 `TaskMap` 也不投递 | 拦截伪造事件，无副作用 |
| Home、切换应用或只打开最近任务，没有符合规则的移除事件 | 只有活动创建、恢复或前台变化 | 更新状态或取消对应待执行项 | 不新增待强停任务 |
| `am_remove_task: [142,3]` 或 `wm_task_removed` 原因为 `removeTask` / `recent-task-trimmed` | 缺少可区分的移除原因 | 清理过期任务映射，不调度 | 不凭任务离栈或内部清理推断划卡 |
| 任务 `#150` (`com.example.music`, `u0`) 划卡后 800ms 到期 | `SKIP_ACTIVE_AUDIO=true`；`dumpsys audio` 含 `u/pid:10200/555 state:started` 且 PackageManager 的 UID 映射包含该包 | `AndroidExecutor::is_playing_audio` 命中 Android 10–12 `u/pid` 映射 | 跳过强停，记为 `skipped` / `active-audio` |
| 任务 `#160` (`com.miui.home`, `u0`) 误入 `blacklist.txt` 且 `MODE=blacklist` | `GuardState` 解析到当前默认桌面为 `com.miui.home` | `evaluate_stop_decision` 命中 `SkipReason::DefaultLauncher` | 硬性豁免，记为 `skipped` / `default-launcher` |
| 工作分身用户 `u10` 上划卡关闭 `com.tencent.mm`，机主 `u0` 同包在前台 | 队列键为 `(10, "com.tencent.mm")`，前台跟踪键为 `(0, "com.tencent.mm")` | 防抖到期调用 `am force-stop --user 10 com.tencent.mm` | 仅清理工作用户 `u10` 残留，不影响机主前台会话 |
| 划掉白名单内性能工具 `com.omarea.vtools` 的最近任务卡片，进程持有前台服务 (`vis FGS`, adj 100) | `MODE=whitelist` 且包在 `whitelist.txt`，第三方应用 | `evaluate_stop_decision` 命中 `SkipReason::Whitelisted`，模块零介入 | 记 `skipped` / `whitelisted`。真机核验：同秒 ColorOS 自有查杀 `o-kill(40) K\|null with swipe up` 连前台服务进程一并回收，通知随 FGS 拆除消失，约 11 秒后应用自带 `KeepAliveService` (`restartService`) 自启恢复；同批划掉核心保护 Root 管理器 `com.resukisu.resukisu` 时则是 AOSP `remove task` 空缓存回收 (adj 905)。豁免只表示本模块不强停，平台任务移除与 OEM 划卡查杀均在模块判定之外 |

## 包级强行停止与设置按钮

执行器固定调用 `/system/bin/am force-stop --user <user_id> <package>`，不以进程 `kill` 替代，也不在失败后扩大用户范围。[AOSP Shell 命令](https://android.googlesource.com/platform/frameworks/base/+/2f1b227/services/core/java/com/android/server/am/ActivityManagerShellCommand.java) 将 `force-stop` 转交 `forceStopPackage`；[AMS](https://android.googlesource.com/platform/frameworks/base/+/refs/heads/android15-release/services/core/java/com/android/server/am/ActivityManagerService.java) 在目标用户下设置包的 stopped 状态并执行强停；[Settings](https://android.googlesource.com/platform/packages/apps/Settings/+/7a5269b187352026b63d75764380d0fc1d258276/src/com/android/settings/applications/appinfo/AppButtonsPreferenceController.java) 的“强行停止”使用同一系统操作。

当前历史记录以命令成功返回为依据，没有对 stopped 标志作额外后置读取。系统保护、设备策略和 ROM 的应用信息页实现也会影响请求效果或按钮状态。宿主测试已核对准确参数与失败不降级；“对应用户 stopped=true、设置页按钮变灰”属于真机验收，不能由 Mock 或 QEMU 结果代替。

## 并发、缓存与边界注意事项

- **连续划卡性能边界**：短时间内多条符合规则的移除事件可能形成一批到期任务；[daemon/src/scheduler.rs](../../daemon/src/scheduler.rs) 在 `AndroidExecutor` 内为 `dumpsys activity activities`、`dumpsys audio`、`dumpsys media_session` 启用 `300ms` 短时批缓存，减少单工作线程的重复 Binder 查询。
- **Root 宿主固定保护**：Rust、Shell 和 WebUI 的核心保护表保持一致，包含 BakaSU 官方默认管理器包名 `com.resukisu.resukisu`；即使旧黑名单误含此包，两种策略模式都拒绝强停，新增名单写入也会拒绝。包名以[官方构建配置](https://github.com/Baka-SU/BakaSU/blob/8f80c0678b562177ebd96ac7a5b5310e6a21cb72/manager/build.gradle.kts)中的默认 `applicationId` 来源为依据；该构建允许 `KSU_PACKAGE_NAME` 覆盖，因此自定义包名不属于这个固定条目的覆盖范围。
- **执行前保护确认**：动态保护快照只在整批查询成功时替换；部分失败保留原集合并停止放行。在缓存策略允许强停时，还会针对目标用户重新查询当前桌面、启用输入法与隐藏管理器，避免仅依赖 15 秒旧快照。这些查询只由待处理事件触发，不产生后台轮询。
- **查询与动作边界**：关键查询非零退出、超时或输出截断时跳过强停；命令超时终止整组子进程。前台和音频查询结束后再次复核取消状态、当前前台和配置。所有强停均显式携带 `--user`，失败不扩大用户范围。
- **音频身份与缓存**：UID 映射以 PackageManager 数据为依据，保留共享 UID 下全部包名；缓存关联 `packages.list` 的 inode、长度与修改时间，目标包缺失或文件改变时重新查询，无法确认身份时跳过。媒体会话须有完整 owner 与 package 字段，并按正式顺序读取 active 和首个 state；前台目标仅从已支持的正式行首字段提取，不采信元数据文本中的同名字样。
- **配置与热重载同步**：`ConfigStore` 使用统一 `update_lock` 串行化 `inotify` 文件变更重载、`SIGHUP` 重载与 `SIGUSR1` 暂停翻转，另在 `.lists.lock` 内验证并读取完整名单对。配置或名单存在明确读取/编码/类型错误时保留旧完整策略并内部暂停，首次加载损坏同样不执行；修复后重新读取并恢复用户原暂停状态。仅文件缺失保留对应最近成功值，0 字节配置保持旧配置，显式空名单用于清空。文件指纹含类型、inode 和 ctime，结构替换会触发实际读取。
- **退出与唤醒**：退出通知先取得调度器队列 mutex 再唤醒 `Condvar`，与工作线程检查退出标志到注册等待的过程同步，避免空队列时丢失唯一退出通知；仍通过事件唤醒，不增加轮询。
- **历史记录恢复**：历史达到裁剪阈值时保留最近 200 条记录；现有字节含损坏 UTF-8 时按替换字符解码，不会永久跳过裁剪。原有 `io.lock`、文件身份复核和原子替换继续与 `clear-logs` 协作。正常日志仍按 512KB 阈值轮转，二者不是同一上限。
- **本地验证入口**：事件解析、UID 校验、历史重放门控、多用户队列与音频反查均可通过 `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml` 独立复核；文件锁与 `O_NOFOLLOW` 常量亦已在 NDK `aarch64-linux-android26-clang` `_Static_assert` 下静态确认，[Root 生命周期脚本与 WebUI 桥接](module-lifecycle-and-webui.md) 则负责从用户侧读写这些配置。

证据状态：除特别标注外，本页基于当前源码已确认。
