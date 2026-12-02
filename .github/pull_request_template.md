<!-- SwipeReaper · 请保留适用项并填写真实证据；不适用标记 N/A 并说明理由。 / Keep applicable items; explain N/A and unrun checks. -->

## 变更说明 / Summary

<!-- 为什么改、改了什么、关联 Issue；不要在公开 PR 中披露敏感漏洞或凭据。 -->

## 影响范围 / Impact

<!-- 受影响模块（daemon / shell / webui / CI / docs）、兼容性、配置迁移、回滚方式；无影响请说明。 -->

## 验证 / Verification

| 检查或命令 / Check or command | 结果 / Result | 证据、环境或未运行原因 / Evidence or limitation |
| --- | --- | --- |
| `RUSTFLAGS="-D warnings" cargo test --manifest-path daemon/Cargo.toml` | | |
| `make lint` (`shellcheck -s sh`) | | |
| `sh tests/shell_test.sh` | | |
| `node --test tests/webui.test.mjs` | | |
| `./build.sh` | | |

## 项目专项检查 / Project-specific checks

- [ ] 原生守护进程：保持零外部 crate 依赖与零告警，未引入高频轮询或破坏 `aarch64-linux-android` 静态 ABI 常量；新增事件或策略分支已覆盖单测。
- [ ] Root 模块脚本：同时兼容 Magisk / KernelSU / APatch 与 `mksh`/BusyBox，路径无未加引号展开或符号链接隐患；`/data/adb/swipereaper/` 用户配置升级不覆盖。
- [ ] WebUI 与桥接：`api.mjs` 白名单与 `control.sh` 严格同步，未修改 `module/webroot/vendor/kernelsu.mjs`，且各工作模式与系统应用/保护开关组合已自测。
- [ ] 实机核验边界：如未在真机刷机实测，已明确注明仅完成宿主单测与交叉编译；如已真机测试，附设备型号、Android/ROM 版本与 Root 框架信息。

## 通用检查 / Common checklist

- [ ] 变更与 `README.md`、`README.en.md`、`meta.json`、`repo-docs/` 及实际行为一致；已列明兼容性、风险和未验证项。
- [ ] 遵循本仓库现行提交、署名、SSH 签名与分支要求；未绕过测试或安全门禁。
- [ ] 未引入凭据、个人敏感数据、未经授权的第三方素材；新增第三方内容已按 `ASSETS_LICENSES.md` 记录来源及有效许可。

## 贡献与授权 / Contribution and licensing

- [ ] 我拥有提交内容所需的授权权限，并按适用的原有许可证及贡献指南提供贡献。 / I have the necessary rights and submit under the applicable existing licenses and contribution policy.

<!-- 如涉及 AGPLv3 附加条款，请按 CONTRIBUTING.md 分别写明附加要求和第 9.5–9.6 款有条件附加许可的授权材料、范围；未声明不推定同意。此处不改变既有许可。 -->
附加条款授权（如适用）/ Additional terms (if applicable):
