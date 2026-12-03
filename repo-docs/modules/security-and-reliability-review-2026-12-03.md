# SwipeReaper 安全与可靠性循环审查（2026-12-03）

本次从 GitHub 与本机一致的基线 `ad3c1f0b0df05001f421a8ce1233c05377188202` 开始。审查针对当前代码、组合调用与错误路径，采用“独立阅读 → 隔离复现 → 修复 → 更换视角复审 → 原例重验”的方式。日期按北京时间记录。

## 结论与停止条件

本轮确认并修复 **12 类问题**，涵盖配置完整性、生命周期与线程退出、跨组件名单一致性、进程开销、历史保留和构建产物发布。最后一轮独立交叉复核没有剩余已确认未修复项，源码入口包括 [config.rs](../../daemon/src/config.rs)、[common.sh](../../module/lib/common.sh) 和 [build.sh](../../build.sh)，逐项证据见下表。

这一定论只适用于已完成的审查范围，不表示所有 Android ROM 或所有可能输入下绝对没有缺陷。每个确认项都有修复前证据和修复后验证；复审发现的遗漏也继续修复，没有把首轮测试通过当作结束条件。

## 覆盖范围与方法

| 责任域 | 实际检查内容 |
| --- | --- |
| Rust 守护进程 | 配置与文件指纹、事件来源和正式字段、任务归属与取消、保护查询失败、限定用户的强停调用、条件变量退出、日志保留与资源生命周期 |
| Shell 生命周期与控制桥 | 安装/启动/Action/卸载、控制锁与名单锁的顺序、损坏事务恢复、旧名单接口、Unicode/UTF-8 来源、失败不写、不通知，以及应用列表开销 |
| WebUI/API | Root 命令白名单与参数、文本与图标输出、FIFO 超时、双草稿/迟到响应、刷新冲突、元信息降级、分页、销毁清理与页面布局 |
| 构建与工作流 | 版本传播、Cargo 输出共享、ZIP 发布失败/中断、目标路径类型、检查与发行工作流权限/引用、许可与元数据 |
| 复审 | 主审检查子 Agent 修复，子 Agent 交换检查 Rust/Shell 配合与构建；发现补漏后回到原例验证 |

修复保持零外部 Rust crate、阻塞事件架构、POSIX Shell、既有名单与配置路径、WebUI 两套暂存机制及原样 vendor 文件。未改变 `daemon/src/sys.rs` 的 POSIX 常量。

部分子 Agent 的后续安全审查调用被平台标记中止，已停止重试被标记的方向，没有将中断记作通过。报告只计入实际完成的源码阅读、普通正确性复核与验证；已提出的具体文件重载问题由主审复验并纳入 D02。Android 系统服务和管理器真实宿主仍属于下述验证边界。

## 发现与修复台账

“中/低”是本项目的修复优先级，不是外部攻击可利用性评分。配置损坏和本地构建问题没有被包装为无 Root 提权漏洞。

| ID | 优先级 | 确认的问题与影响 | 修复位置与结果 |
| --- | --- | --- | --- |
| D01 | 中 | 空队列工作线程检查退出标志后、进入 `Condvar::wait` 前，唯一通知可能已经发出，退出 `join` 随后挂起。 | [scheduler.rs](../../daemon/src/scheduler.rs) 的 `wake_all` 先取得同一队列 mutex 再通知，使通知与注册等待同步；不增加轮询。 |
| D02 | 中 | live 白/黑名单分别容忍读取错误，可发布新白名单与旧黑名单；首次损坏名单也可能当作空集合继续执行。第一版修复的文件指纹还会漏掉指向原文件的链接替换。 | [config.rs](../../daemon/src/config.rs) 完整读取并校验策略来源；明确损坏保留旧完整策略并内部暂停。指纹改用不跟随链接的元数据，加入类型、inode、ctime。普通 `reload(false)` 也处理结构变化。 |
| D03 | 低 | `history.tsv` 中一处非法 UTF-8 使字符串读取失败，之后每次追加继续增长而一直跳过裁剪。 | [logger.rs](../../daemon/src/logger.rs) 按字节读取并有损解码后裁剪，保留近期记录；原有 `io.lock`、文件身份复核与原子替换保留。 |
| D04 | 中 | 损坏 `config.conf` 未与 Shell 的严格来源规则对齐：`MODE=blacklist` 行含 NUL 时可能退回默认白名单模式，首次非法 UTF-8 也会默认执行。 | [config.rs](../../daemon/src/config.rs) 让配置与名单共用普通文件、UTF-8、NUL 校验；明确错误暂停并保留完整旧策略，恢复合法文件后才重新接纳。 |
| S01 | 中 | `start-daemon`、`restart-daemon`、Action 只在等待控制锁之前检查禁用/卸载标记，等待期间模块已禁用仍可能启动。 | [control.sh](../../module/control.sh)、[action.sh](../../module/action.sh) 在取得控制锁后再次检查 `disable` / `remove`。 |
| S02 | 中 | 卸载拿控制锁时隐式恢复名单事务，损坏 pending 导致退出，实际守护仍存活。 | [common.sh](../../module/lib/common.sh)、[uninstall.sh](../../module/uninstall.sh) 分离纯控制锁获取与恢复包装；卸载能直接停止并保留损坏配置，普通读写/重启仍先恢复。 |
| S03 | 低 | 应用列表每个普通包通过命令替换读取隐藏 Magisk 缓存，450 包请求派生数百个不必要子进程。 | [common.sh](../../module/lib/common.sh) 的 `sr_is_core_protected` 直接读取当前 Shell 的请求缓存，保持查询失败和核心保护规则。 |
| S04 | 中 | 旧名单写接口与读取端的 Unicode 空白处理不同，报告移除成功但条目仍存在；损坏来源又可被 Shell 静默改变后写回。 | [common.sh](../../module/lib/common.sh)、[control.sh](../../module/control.sh) 区分不存在与读取错误，使用一次已验证来源及统一 trim；失败不替换原文件、不发 HUP，保留非目标原文。 |
| S05 | 中 | 旧单项写入未参与 `.lists.lock`，守护完整读取可能跨越多个已序列化的写操作，得到从未提交过的名单组合；初始化补缺名单也是写入口。 | [common.sh](../../module/lib/common.sh)、[control.sh](../../module/control.sh) 补齐名单锁协议，保持控制锁 → 名单锁顺序，最后读取与写入在锁内。慢保护查询放在名单锁外。 |
| R01 | 中 | 同一工作副本的两次不同版本构建共享 Cargo 二进制；Cargo 结束后锁已释放，先完成的构建可能复制另一版本的二进制。普通开发构建也共用输出。 | [build.sh](../../build.sh) 用固定 `.build.lock` 覆盖编译至打包发布，并使用独立 `daemon/target/module-build/`；增加宿主 `flock` 前提。 |
| R02 | 中 | 打包先删除上次 ZIP，再直接写最终文件；压缩失败会失去上次完整包并暴露半成品。复审还纠正了第一版原子发布在目标为目录时误报成功的路径。 | [build.sh](../../build.sh) 在 `dist/` 私有目录生成完整 ZIP 后原子移动；拒绝不合适的目标类型，移动到目标父目录以避免嵌套同名目录。 |
| R03 | 低 | Dash/BusyBox 下 SIGHUP 默认退出不会运行预期清理，终端关闭后可留下 staging/ZIP 临时目录。 | [build.sh](../../build.sh) 显式捕获 HUP 并通过正常退出执行统一清理；与 INT/TERM 一起验证。 |

### 配置兼容边界

配置或名单的明确编码、读取、文件类型错误都会内部暂停；不会悄悄写入用户 `paused` 文件，也不能通过暂停翻转忽略损坏。修复文件后重新加载，用户原本的暂停状态继续生效。

为保持既有行为，`NotFound` 仍保留对应文件最近一次成功值，首次缺失使用初始默认；0 字节配置文件保留旧配置，首次为空使用默认配置；明确空名单文件用于清空。损坏 pending 要求旧双名单完整，不适用 live 文件缺失的兼容规则。普通状态/保存接口仍将无法确认的来源返回为错误。

### 名单锁和停止边界

守护读者只取得 `.lists.lock`，不取得 `.ctl.lock`。控制脚本依次取得控制锁和短期名单锁，保护查询在名单锁外完成。停止/卸载不持名单锁等待守护退出，避免循环等待。

没有可用 FD `flock` 时，批量和旧单项名单修改明确失败；普通配置操作仍可使用 `mkdir` 控制锁回退。补缺名单在有 FD flock 时持名单锁；缺少能力且通过现有 PID 身份检查识别为守护运行时拒绝补写，保留控制锁保护下的首次/停机初始化兼容。此判断遵循现有生命周期 PID 约定，不声称能检测任意外部删除 PID 文件后的所有进程状态。

## 有区分力的修复前后证据

### 并发真实 NDK 构建

复现将 A 暂停在 Cargo 完成、二进制复制之前，让 B 开始另一版本构建，然后恢复 A。两个构建都使用真实 Android NDK；从 ZIP 提取静态 ARM64 二进制后以 QEMU 读取版本。

| 构建 | 修复前包内 `module.prop` | 修复前 daemon | 修复后包内 `module.prop` | 修复后 daemon |
| --- | --- | --- | --- | --- |
| A | `v9.9.1` | `v9.9.2` | `v9.9.1` | `v9.9.1` |
| B | `v9.9.2` | `v9.9.2` | `v9.9.2` | `v9.9.2` |

前后两次 ZIP CRC 均正确，说明仅检查 ZIP 完整性不足以发现版本串包。独立工具链的压缩失败复现还将原 146,430 字节测试包变成了 11 字节的 `partial ZIP`；修后同一失败保留原包字节。该尺寸来自隔离测试包，不是发行包大小。

### 配置与线程

- D01 使用同步控制的普通退出交错：修前唯一通知已经发出而工作线程未退出，需要第二次通知收尾；修后通知等待工作线程注册等待，正常退出。仓内回归不修改进程全局退出标志。
- D02 热加载一份新名单、另一份明确损坏时，修前可接纳混合策略；修后保留旧整对并暂停。交叉复审用“原文件重命名、原位置链接回原文件”检测普通热重载，修前 `ordinary_changed=false / ordinary_paused=false`，修后两者为 `true`。
- D04 在合法黑名单配置中引入一个 NUL：修前 `mode=whitelist / paused=false`，修后 `mode=blacklist / paused=true`。首次非法 UTF-8 修后同样 `paused=true`。
- D03 用阈值附近的旧历史加损坏字节后追加一条正常记录，修前继续超过裁剪上限，修后保留最近 200 条且新记录存在。200 是裁剪后的保留量，不表示任意时刻都只有 200 条。

### Shell 与应用列表

- 锁等待期间写入禁用/卸载标记，三条启动入口由实际启动变为拒绝启动。
- 用精确 `/proc/<pid>/exe` 身份匹配的隔离进程模拟守护；损坏 pending 下卸载由提前失败变为实际停止，配置保留。
- Unicode 空白、NUL、非法/截断 UTF-8、部分读取失败、重命名失败均有旧接口回归；错误路径核对原字节、通知和锁释放。
- 450 包隔离测量中，隐藏管理器 helper 记录的不同 PID 从 451 个降为 2 个。五次交替测量的宿主中位耗时：sh 0.2821 → 0.1148 秒，dash 0.1473 → 0.0474 秒，BusyBox sh 0.1183 → 0.0467 秒。结果只说明这项宿主开销被消除，不承诺 Android 真机加速幅度。
- 真实锁读者与写接口的回归验证守护读取期间写方不能改变任何名单，写方取得锁后再读取编辑来源；初始化补文件纳入同一检查。

### WebUI 独立验证

本轮未修改 WebUI 文件。独立 headless Edge 使用 412 × 915 视口、1,050 个应用、400 白名单项和 600 黑名单项，并向 label/version/history/log 放入标签状文本。

文本按字面显示，未创建多余元素或执行脚本；初始及系统应用显示场景只挂载 200 张卡，分页总数正确；无横向溢出，搜索行 40px。连续 25 次名单编辑产生 0 次写入，统一应用产生 1 次 `apply-lists`，结果白名单 375 项、黑名单 600 项，未丢失其他条目或出现未处理异常。宿主同步编辑耗时约 5.4–11.4ms，不替代 Android 宿主测量。

“所有元信息桥接调用均抛错”的人工场景可放大调用次数，但未取得真实宿主延迟证据，因此没有把它列为已确认性能问题，相关分片降级见 [api.mjs](../../module/webroot/api.mjs)。手动未安装条目无法管理的猜测也在核实 `apps` 合并已保存名单后排除。

## 循环记录与验证结果

1. 第一轮分别阅读守护、Shell、WebUI/API，主审检查构建与跨组件边界；先保留证据再修复。
2. 第二轮交换视角，发现 D02 文件指纹缺口、D04 配置完整性、S05 旧接口与初始化锁遗漏，以及构建目标类型和 HUP 清理问题；继续补修。
3. 最后一轮重跑原例并核对锁关系、错误出口、来源一致性。Rust 与 Shell 维护者互核，Shell 审查者独立核验构建；台账中的 12 类问题均关闭。

| 验证 | 结果与范围 |
| --- | --- |
| Rust | `RUSTFLAGS="-D warnings" cargo test` **67/67**；`cargo check --all-targets` 零告警通过 |
| WebUI | `node --test tests/webui.test.mjs` **28/28**，另有独立浏览器场景 |
| Shell | `tests/shell_test.sh` 在 sh、dash、BusyBox sh 全套通过；最终脚本 ShellCheck、`git diff --check` 通过 |
| 构建并发/故障 | 三解释器独立复验同版本并发、固定锁 inode、INT=130 / TERM=143 / HUP=129；上版保留，staging/ZIP 临时目录清理；同名目录失败且无嵌套产物 |
| 构建管线回归 | 新增 [tests/build_pipeline_test.py](../../tests/build_pipeline_test.py)，隔离工具链检查不同版本并发、普通 Cargo 输出、编译/压缩失败、三信号、目录/链接目标、daemon-only 与后续成功替换；纳入 Makefile/CI |
| 版本契约 | [tests/build_version_test.sh](../../tests/build_version_test.sh) 继续覆盖共享版本解析与包内元数据 |
| ARM64 | 本地 NDK 静态构建通过；真实并发版本原例已按上表复验。最终 CI 与 ZIP 校验跟随交付提交记录 |
| 项目约束 | vendor SHA-256 仍为 `35d1da95e89db19398a1e848a98ec20ad72b4d85964033341d57dc2b7d39da36`；无新 Rust 依赖、无 POSIX 常量变更、无后台轮询 |

可直接复跑：

~~~sh
RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml
RUSTFLAGS="-D warnings" cargo check --manifest-path daemon/Cargo.toml --all-targets
make lint
sh tests/shell_test.sh
dash tests/shell_test.sh
busybox sh tests/shell_test.sh
sh tests/build_version_test.sh
dash tests/build_version_test.sh
busybox sh tests/build_version_test.sh
python3 tests/build_pipeline_test.py sh
python3 tests/build_pipeline_test.py dash
python3 tests/build_pipeline_test.py busybox sh
node --test tests/webui.test.mjs
./build.sh
python3 .github/scripts/sync_assets_licenses.py github --check
~~~

## 验证边界

没有进行 Android 真机刷机、跨 ROM 日志采样、设置页“强行停止”按钮验收、断电持久性测试或真实 Magisk/KSU/APatch WebView 压力测试。原样保留的第三方 vendor、系统服务与工具链不是本次逐行全面审计的对象。

本轮保持用户已经明确的行为：划掉最近任务卡片才调度，强停调用限定目标用户；Home/应用切换不触发，页面编辑仍暂存后统一应用。宿主测试、QEMU 版本核对和命令成功均不等于真机包已进入 stopped 状态。后续如出现新的可复现问题，应重新开启相应条目。

继续阅读：[事件流与保护机制](event-stream-and-guard.md)、[生命周期与 WebUI](module-lifecycle-and-webui.md)，或返回[指南首页](../README.md)。
