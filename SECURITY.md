# 安全政策 / Security Policy

本项目运行于 Android Root 权限环境（Magisk / KernelSU / APatch），其守护进程 `swipereaperd` 负责监听系统事件并调用 `am force-stop`，WebUI 通过 Root Shell Bridge 读写 `/data/adb/swipereaper/` 配置与状态。

## 报告安全问题 / Reporting a Vulnerability

- 如发现权限越界、符号链接/竞态提权、事件伪造绕过、命令注入或非预期系统关键进程误杀问题，请优先提供**脱敏后的**：
  - 受影响版本、Root 框架（Magisk / KernelSU / APatch）及 Android/ROM 版本；
  - 脱敏的 `logcat -b events -v threadtime,uid` / `dumpsys` 片段、最小复现步骤与预期防护边界；
  - 切勿在公开 Issue 或讨论中提交个人隐私数据、完整设备序列号、密钥或凭据。
- 请通过本仓库已启用的 [GitHub 私密漏洞报告](https://github.com/CyberNova2333/swipereaper/security/advisories/new) 联系维护者。普通公开 Issue 不具备保密性，请勿公开未修复的高危利用细节。

## 安全边界说明 / Security Boundaries

- `daemon/src/events.rs` 与 `daemon/src/logcat.rs` 依赖 Android `logcat -b events -v threadtime,uid` 校验事件发送方 UID (`1000`/`system`)；不支持 UID 输出时保持鉴权要求，不降级接受无身份事件。保护查询失败或输出不完整时停止放行；所有强停限定明确 Android 用户，未知用户不调度。
- 本项目仅对本地真实运行与显式验证过的测试路径承担边界声明；未实机验证的第三方 OEM 专属 ROM 行为不作隐含兼容保证。
