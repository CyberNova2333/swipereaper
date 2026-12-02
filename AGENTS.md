# SwipeReaper Agent 工作约定

本仓库实现 **SwipeReaper (`swipereaper`)**：面向 Magisk / KernelSU / APatch 的零轮询事件驱动 Android `arm64-v8a` 划卡即停 Root 模块。

## 核心工程约束

- **工作目录以当前文件为准**：修改代码、构建或写文档前，直接核对仓内实际源码与工具输出，严禁凭历史印象臆测符号名、行为或测试结论。
- **Rust 原生守护进程 (`daemon/`)**：
  - 保持零外部 crate 依赖与 `RUSTFLAGS="-D warnings"` 零编译告警；
  - 保持零轮询架构（`logcat -b events -v threadtime,uid -s ...` 阻塞读取、`inotify` + `poll(-1)`、`Condvar` 延迟调度）；
  - 修改 `daemon/src/sys.rs` POSIX 常量前必须通过 NDK `aarch64-linux-android26-clang` `_Static_assert` 核验。
- **模块脚本 (`module/*.sh`, `module/lib/common.sh`)**：
  - 严格使用 POSIX `sh`（兼容 Android `mksh`、BusyBox `ash` 与 `dash`，禁用 `local` 与 Bash 语法），必须通过 `shellcheck -s sh`；
  - 不得破坏 `/data/adb/swipereaper/` 既有用户配置保留语义，保持 `.ctl.lock` 与 `io.lock` 并发安全。
- **WebUI (`module/webroot/`)**：
  - 保持 `module/webroot/vendor/kernelsu.mjs`（`kernelsu@3.3.0`，`Apache-2.0`）原样未修改；
  - `api.mjs` 参数白名单与 `control.sh` 保持严格一致；保持 `style-src 'self' 'unsafe-inline'` CSP 以兼容宿主主题注入。
- **许可与元数据联动**：
  - 本项目第一方代码以 **GNU AGPLv3 (`AGPL-3.0-only`)** 配合 `LICENSE-ADDITIONAL_TERMS-zh-CN.md` (v1.6.7-r4) 发布；
  - 修改核心架构、技术栈或默认指令时，同步检查根目录 [`meta.json`](meta.json) 与 [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md)。
- **提交与平台规范**：
  - 提交标题遵循 Conventional Commits `type(scope): 中文描述`（允许 `feat/fix/refactor/docs/test/chore/ci/perf/build`），一主题一提交，正文写明改动内容与背景并以 `文档:` 行交代文档同步或无影响；
  - 默认主平台为 GitHub（作者与提交者 `CyberNova <295488275+CyberNova2333@users.noreply.github.com>`，SSH 签名密钥 `~/.ssh/id_ed25519_github`，并附 `Signed-off-by`）；
  - AI 辅助提交在末尾附规范通用名 `Co-authored-by: Name <email>`（本工具使用 `gemini-code-assist <200291788+gemini-code-assist@users.noreply.github.com>`），禁止写入模型档位、版本、会话标记或使用 Agent 专用签名密钥；
  - 对外公开文档与提交信息不主动宣传冷备平台；未真机刷机实测前不得将宿主单测/交叉编译写成真机验收。

## 常用验证命令

```sh
RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml
shellcheck -s sh module/lib/common.sh module/customize.sh module/service.sh module/action.sh module/uninstall.sh module/control.sh module/META-INF/com/google/android/update-binary build.sh tests/shell_test.sh
sh tests/shell_test.sh && dash tests/shell_test.sh && busybox sh tests/shell_test.sh
node --test tests/webui.test.mjs
./build.sh
python3 .github/scripts/sync_assets_licenses.py github --check
```

## Repo docs

The living project guide is in `repo-docs/` (primary language: Chinese, following `repo-docs-zh`). Start with `repo-docs/README.md`; when `repo-docs/walkthroughs/one-real-run.md` exists, use it as the main behavior trace.

Repo-docs sync triggers before the final response: repo questions; architecture, onboarding, or "how does this work" answers; behavior-bearing code/config/data/script/test edits; user uncertainty or correction about stable project behavior; stable project knowledge discovered or clarified in conversation; and knowledge about to be written to memory.

When a trigger happens, run a foreground repo-docs sync gate before answering: use the `repo-docs` skill in Sync mode when available, or manually read the relevant guide pages, inspect current source, and decide `none`, `answer-only`, `foreground patch`, or `background sync`. Ordinary repo questions may be `answer-only` when the guide is current enough and the answer can cite inspected guide/source evidence. Patch the smallest owning guide page before the final response only when the current answer or edit would otherwise mislead, the guide says the opposite, or the missing stable knowledge is a small local patch.

If the needed guide work is broader and not required for the current answer to be correct, delegate it to a background `repo-docs` sync agent when the platform supports a real tracked handoff. The handoff must name the trigger, durable facts or changed source areas, candidate guide pages, verification to run, and the expected `repo-docs/change-log.md` update. If no background agent is available, answer from inspected source and mention the pending docs gap when it matters.

When behavior-bearing code, config, data, scripts, or tests change, compare the change with the guide before finishing unless the user asked not to touch docs. Record meaningful guide updates in `repo-docs/change-log.md` with verification and `Synced through <sha>` when git is available.
