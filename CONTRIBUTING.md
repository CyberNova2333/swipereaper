# SwipeReaper 贡献指南 / Contributing

## 贡献许可与附加条款约定 / Contribution Licensing & Additional Terms

依据 `LICENSE-ADDITIONAL_TERMS-zh-CN.md`（v1.6.7-r4）第 1.7—1.9 款，向本项目提交拉取请求（PR）、补丁或其他贡献时，你须确认对所提交内容享有合法授权权利并同意按对应基础许可证（第一方原创代码为 [GNU AGPLv3](LICENSE)）提供。如你希望将个人享有版权的贡献纳入 [`LICENSE-ADDITIONAL_TERMS-zh-CN.md`](LICENSE-ADDITIONAL_TERMS-zh-CN.md)（英文参考：[`LICENSE-ADDITIONAL_TERMS-en.md`](LICENSE-ADDITIONAL_TERMS-en.md)，实施指南：[`IMPLEMENTATION-GUIDE.zh-en.md`](IMPLEMENTATION-GUIDE.zh-en.md)）适用范围，请在 PR 说明或可核实记录中**分别明确声明**对附加要求以及对第 9.5–9.6 款有条件附加许可的授权范围；未作明确声明的贡献将如实记为 `[附加条款：未发表意见]` 并按原适用基础许可证处理。引入第三方组件或附带独立图标、美术、字体资产的，须按 [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md) 如实登记来源、原始作者与有效许可原文。既有上游或第三方组件（如 `module/webroot/vendor/kernelsu.mjs` 所涉 `Apache-2.0` 文件）保留其各自原有许可。

Pursuant to Sections 1.7–1.9 of [`LICENSE-ADDITIONAL_TERMS-zh-CN.md`](LICENSE-ADDITIONAL_TERMS-zh-CN.md) (v1.6.7-r4; English reference: [`LICENSE-ADDITIONAL_TERMS-en.md`](LICENSE-ADDITIONAL_TERMS-en.md); implementation guide: [`IMPLEMENTATION-GUIDE.zh-en.md`](IMPLEMENTATION-GUIDE.zh-en.md)), submitting a pull request, patch, or other contribution confirms that you hold the requisite rights to license your submission under the applicable base license ([GNU AGPLv3](LICENSE) for first-party code). Express authorization for the Additional Requirements and for the conditional additional permission in Sections 9.5–9.6 is verified separately: please state your covered materials and consent scope explicitly in the PR or a verifiable record; submissions without an express verifiable statement are recorded as `[Additional terms: No recorded position]` and remain governed by their base license. Any third-party components or standalone artwork, fonts, or icons must be truthfully documented in [`ASSETS_LICENSES.md`](ASSETS_LICENSES.md). Pre-existing upstream or third-party components (such as the `Apache-2.0` files in `module/webroot/vendor/`) retain their respective original licenses.

---

## 开发与提交规范 / Development & Commit Guidelines

1. **零外部依赖与静态链接**：`daemon/` 保持零第三方 crate 依赖及 0 编译告警（`RUSTFLAGS="-D warnings"`），且须兼容 Android NDK `aarch64-linux-android` `+crt-static` 静态链接与真实 `arm64-v8a` POSIX/Bionic ABI 常量。
2. **严格 POSIX Shell 兼容**：`module/` 下的脚本须同时兼容 Android `mksh`、BusyBox `ash` 与 `dash`（禁止 Bash 扩展、禁止 `local`），并保持 `shellcheck -s sh` 0 警告。
3. **WebUI 安全红线**：保持 `module/webroot/vendor/kernelsu.mjs` 原样随包副本不变；`module/webroot/api.mjs` 命令白名单必须与 `module/control.sh` 严格对齐。
4. **本地提交前自检**：
   - `make test`（运行 Rust 单元测试、Shell 集成测试及 WebUI 测试）
   - `make lint`（运行 `shellcheck -s sh`）
   - `./build.sh`（交叉编译 `swipereaperd` 并验证生成 `dist/SwipeReaper-*.zip`）
   - 若修改主要特性或构建入口，同步检查 `meta.json` 与 `repo-docs/`。
5. **提交格式**：遵循 Conventional Commits `type(scope): 中文描述`（一主题一提交），正文说明改动背景并以 `文档:` 行交代文档影响；使用 GitHub 身份 SSH 签名并附 `Signed-off-by`，由 AI 辅助的提交在末尾附规范通用名 `Co-authored-by: Name <email>`（不含模型档位或会话标记）。
