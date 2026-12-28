# 公开交互演示与原生模块的边界

公开演示复用模块的真实三页 WebUI：浏览应用名单，暂存并应用名单和策略，查看样例记录，切换样例暂停状态。所有应用名、设备状态与历史记录均由项目原创；操作只写本页内存，刷新或“重置本页演示”恢复初始数据。它演示界面操作，不执行 Rust 的事件调度、Android 强停、音频探测、安装、文件读写或真实 Root 命令。

页面顶部、运行状态和保存提示标明演示，日志按钮只打开页面内文本对话框，不访问系统剪贴板。主题与系统应用显隐偏好也只保存于本次页面实例，不读取或写入 localStorage。禁用 JavaScript 时保留说明、许可和对应源码链接，静态按钮不执行操作。

设备端的实际执行链继续见 [Root 生命周期脚本与 WebUI 桥接](module-lifecycle-and-webui.md)，源码位置可查 [第一方代码责任地图](../code-map.md)。

## 两个入口，共用界面

| 使用环境 | 入口与能力 | 实际行为 |
| --- | --- | --- |
| Android 模块 WebView | [native-entry.mjs](../../module/webroot/native-entry.mjs) 注入原 [api.mjs](../../module/webroot/api.mjs)、包元信息、图标、宿主偏好存储及剪贴板 | 保留原自动启动、原生 spawn/exec 选择、FIFO、状态/活动查询、草稿保存和原生图标处理 |
| 公开静态页面 | [public-demo/entry.mjs](../../public-demo/entry.mjs) 注入 [client.mjs](../../public-demo/client.mjs) | 只操作固定样例和本页内存，关闭后台轮询；不导入原生 API 或厂商库 |
| 两者共用 | [app.mjs](../../module/webroot/app.mjs)、[contract.mjs](../../module/webroot/contract.mjs)、[style.css](../../module/webroot/style.css) | 共用布局、草稿/刷新交互、保护名单和结构校验；入口显式提供能力 |

纯校验、配置版本与绘制让出函数从原生 API 原样抽到 `contract.mjs`；`api.mjs` 继续重导出这些符号，既有调用方保持兼容。`mountApp` 要求显式传入调用器，不再隐式导入原生能力。模块 HTML 加载 `native-entry.mjs`，其 DOM 就绪启动与原剪贴板实现保留；原生主题存储、包元信息和图标能力由此入口提供，演示不替换这些端点。

`build.sh` 原有模块复制与 NDK/Rust 打包流程不变。构建集成测试和正式 CI 均打开实际 ZIP，对 `webroot/index.html`、`native-entry.mjs`、`app.mjs`、`api.mjs`、`contract.mjs`、样式与原样 KernelSU 库核对源文件字节，并确认模块包没有混入 `public-demo/`。

## 构建回执与发布文件

[build-public-demo.mjs](../../scripts/build-public-demo.mjs) 只复制 [public-demo-files.mjs](../../scripts/public-demo-files.mjs) 中的固定清单，基于原模块 HTML 生成演示入口。公开产物不包含 `api.mjs`、`native-entry.mjs`、`vendor/`、Shell 控制脚本或守护进程。CSP 禁止运行期连接、worker、frame 和对象；本地校验还检查模块依赖闭包、原生引用与外部资源。页面本身的 HTML/CSS/ESM 仍需同源加载；源码与说明链接是用户主动导航，不是后台 API 请求。

- `demo-info.json` 记录完整 `sourceCommit`、对应源码地址、`sourceDirty`、源文件指纹 `revision`，以及原创样例、本页内存、无原生桥/系统动作等边界。
- `publication-files.json` 记录每个源输入和全部 17 个发布文件（含固定域名 `CNAME` 与 `robots.txt`）的路径、字节数与 SHA-256。清单不哈希自身；CI 将清单原字节摘要作为可信输出传给公网验证阶段。
- `public-demo/build-info.mjs` 与 JSON 回执逐字段一致，界面直接显示对应源码身份。
- 五份项目许可/说明文件原样随公开产物提供。原生 ZIP 仍照常携带它实际使用的 KernelSU、NDK、Rust 声明；这些组件不进入公开网页。
- 正式构建要求干净检出、精确 SHA 和尚不存在的输出目录。输入符号链接、未知输出文件、摘要变化、缺失许可或来源不符均失败；失败的临时构建目录会清理，不覆盖旧产物。

本地审阅可用 `--allow-dirty`，但回执与界面会明确标为未发布；正式校验与 workflow 不接受这种产物：

```sh
node --test tests/*.test.mjs
node scripts/build-public-demo.mjs --output /tmp/swipereaper-review --source-sha "$(git rev-parse HEAD)" --allow-dirty
node scripts/verify-public-demo.mjs --directory /tmp/swipereaper-review --source-sha "$(git rev-parse HEAD)" --source-root . --allow-dirty
```

输出目录必须未存在。测试浏览器只通过明确路径注入，不成为页面运行依赖：

```sh
PLAYWRIGHT_MODULE=/path/to/playwright-core/index.mjs BROWSER_EXECUTABLE=/path/to/browser \
  node scripts/check-public-demo-browser.mjs --directory /tmp/swipereaper-review \
  --source-sha "$(git rev-parse HEAD)" --report /tmp/swipereaper-review-report
```

## 手动发布与固定入口验证

[public-demo.yml](../../.github/workflows/public-demo.yml) 只从 `main` 手动启动，输入 `source_sha` 必须等于本次 workflow SHA 和当时远端 main。默认 `publish=false` 仅构建并上传审阅产物。设为 `true` 时，还要求同一 SHA 的原 `checks.yml` push 工作流完整成功，包括原生测试和 Android 静态 ZIP 构建；没有旁路跳过原模块门禁。

构建阶段运行全部 Node 测试、固定来源构建、真实浏览器交互和最终产物校验。Pages 发布使用独立写权限 job，部署前再次核对 main 没有前移。最后按部署 API 实际返回的固定 URL 下载清单及每个文件，验证来源与可信清单摘要；只允许有界等待原 URL 的传播，不通过查询参数绕缓存冒充完成。

正式入口为 [https://swipereaper.cbnv.me/](https://swipereaper.cbnv.me/)。用户添加 DNS CNAME 后，由 GitHub Pages 配置绑定专用域名并提供 HTTPS；默认 Pages 地址随后由托管平台导向专用域名。构建清单中的 `SITE_URL` 是唯一固定入口，产物写入精确 `CNAME`，回执记录 `publicUrl`，本地及线上校验拒绝其他主机或路径。HTML/CSS/ESM 使用相对路径，不因域名切换改变原生模块或样例行为。本项目没有加入中央文档快照集合；使用说明仍指向真实 GitHub README。

## 验证覆盖与限制

`tests/public_demo.test.mjs` 验证样例状态隔离、修改副本不影响内部状态、配置与名单冲突、非法命令/保护包拒绝、内存偏好、固定源构建、篡改/许可缺失/原生额外文件/符号链接拒绝及脏构建禁止发布。原 `tests/webui.test.mjs` 通过原生适配入口运行全部既有断言。

`scripts/check-public-demo-browser.mjs` 在桌面、390 宽触控和 844 宽横屏实际输入，覆盖搜索、名单草稿应用、保护锁、延迟策略、暂停恢复、日志弹窗、清空确认与重置，并检查无横向溢出。拒绝存储、原生桥、文件选择、剪贴板及运行期网络 API 的探针应保持零调用；另有禁用 JavaScript 的说明回退。浏览器报告记录实际版本、视口、步骤与失败信息，截图供人工复查。

这些检查证明网页和宿主侧入口/打包契约，不代表 Android 真机刷入、特定 ROM 划卡事件、音频豁免、真实应用强停或物理触控设备已验收。

证据状态：除特别标注外，本页基于当前源码已确认。
