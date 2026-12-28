# SwipeReaper 人员署名、AI 工具、代码与资产许可综合清单

**标准文件名：** `ASSETS_LICENSES.md`  
**配套模板版本：** v1.6.7-r4  
**项目名称：** `SwipeReaper`  
**开发、维护或联合推出主体：** `CyberNova`  
**上游仓库地址：** `https://github.com/CyberNova2333/swipereaper`  
**所对应的仓库版本及发行物：** `main` 分支工作树；源码默认版本见 `module/module.prop`，构建覆盖后的实际发行版本及编号见包内 `module.prop` 与 `licenses/build-toolchains.txt`
**记录覆盖范围及尚未核实部分：** 已核实本仓库全部受版本控制源码与载荷，包括 `daemon/`（Rust 原生守护进程）、`module/`（Magisk / KernelSU / APatch 跨框架脚本、MD3 Monet WebUI 第一方代码、默认配置模板）、`module/webroot/vendor/`（上游 `kernelsu` JS 库 v3.3.0，`Apache-2.0`）、`tests/`、`scripts/`、`public-demo/` 原创样例及静态发布工具、`build.sh`、`Makefile`、`.github/` 及文档文件。构建时使用的 Android NDK / Bionic 与 Rust 标准库不以源码副本存入本仓，但其运行库材料可能静态链接进发行二进制；构建脚本随包复制实际工具链声明并记录版本（见 `C-02`、`C-03`）。公开网页仅分发第一方界面/纯校验与原创样例，不包含原生桥、控制脚本、NDK/Rust 二进制、KernelSU 或浏览器验收工具；五份项目许可/说明文件与对应源码链接随网页产物提供。宿主设备组件不随包分发（`/system/bin/logcat`、`dumpsys`、`am`、`pm`、`settings`、BusyBox）。

**清单最后更新日期：** `2026-12-28`
**配套附加条款：** [中文完整文本](./LICENSE-ADDITIONAL_TERMS-zh-CN.md)；[英文参考译文](./LICENSE-ADDITIONAL_TERMS-en.md)；[工程实施指南](./IMPLEMENTATION-GUIDE.zh-en.md)

> **填写状态：本清单已依据本仓库实际文件、Git 提交配置与各上游原始许可文本核实填写。** 四个分区的排列与配套附加条款 v1.6.7-r4 第 3.2、7.1 款一致；本清单如实记录已核实范围与未覆盖范围，不扩大或缩减任何上游有效许可证授予的权利，也不以列名方式向第三方材料追加限制。

**法律效力与载体说明**

1. 本清单记录事实及授权依据，不由登记、标签、Git 字段或 `meta.json` 自行产生版权、转让、代表权限或同意；真实声明的效力与覆盖范围依附加条款第 1.2、1.7—1.9 款判断。
2. 下游可依第 3.7 款改用其他合规载体，无须沿用本文件格式或工作流。与实际采用材料有关、依法或依有效许可应保留的版权、许可、免责、`NOTICE` 和合理署名，仍须按该依据保留；原许可要求完整文本或特定位置、方式的，链接和摘要不能代替。纯工具记录、一般致谢和审计字段的边界见第 3.5—3.6 款。
3. 仓库内既有的 `LICENSE`、`module/webroot/vendor/LICENSE-kernelsu.txt` 与 `module/webroot/vendor/NOTICE.txt` 等文件继续原样保留并在此索引；不因采用本清单而删减应保留原文。

工程实践参考见 `IMPLEMENTATION-GUIDE.zh-en.md`（非规范性指南，不增设许可条件）。

**状态标签说明**

| 中文标签 | 英文等效标签 | 记录对象及效力边界 |
| --- | --- | --- |
| `[附加条款：已明确同意]` | `[Additional terms: Express agreement recorded]` | 记录可核实的实际权利人或其有效授权代表就特定材料、条款及版本作出的明确同意。须分别核实附加要求和第 9.5—9.6 款附加许可的覆盖范围；同意其中一项不自动证明同意另一项。 |
| `[附加条款：未发表意见]` | `[Additional terms: No recorded position]` | 本项目现有记录尚无该主体对相关材料适用相应条款的可核实明确意见。不表示拒绝、曾被单独征询、放弃权利或在其他场合从未发表意见；原有效许可、既有附加条款或例外仍依实际内容适用。 |
| `[附加条款：不适用（遵循原上游许可证）]` | `[Additional terms: Not applicable (original upstream license governs)]` | 用于第三分区的原上游及第三方材料，说明列名不使其纳入本项目新增附加要求，也不代表其权利人授予本项目第 9.5 款豁免。适用的原许可及组合义务仍须履行。 |

## 一、本项目人类作者与贡献者 (Project Human Authors & Contributors)

依据当前可核实的 Git 历史、仓库权利记录与 `meta.json`，分别记录本项目维护者、原作者与后续贡献者的真实角色。`Author`、`Committer`、`Co-authored-by` 与版权持有人并不当然相同。

### 1.1 主体、角色与贡献记录

| 记录编号 | 姓名、笔名或组织名称及真实角色 | Git 或平台账户关联 | 实际贡献及材料范围 | 提交、PR 或其他事实依据 | 附加条款意见状态及授权记录编号 |
| --- | --- | --- | --- | --- | --- |
| `P-01` | CyberNova（项目维护者、原作者、版权持有人、许可人；Git 角色：Committer, Author） | `https://github.com/CyberNova2333` / `295488275+CyberNova2333@users.noreply.github.com` | 本仓库全部第一方原创材料，包括 `daemon/` 原生 Rust 守护进程、`module/` Shell 脚本及默认模板、`module/webroot/` 第一方界面、纯校验与原生入口，`public-demo/` 原创演示样例、测试套件、构建/CI 脚本及项目文档（`AGPL-3.0-only`）；不含第三方组件 `module/webroot/vendor/*` | 本仓库 Git 历史及根目录 `meta.json` | `[附加条款：已明确同意]`（见 `AUTH-01`） |
| `P-02` | GLM（Git 贡献者；Git 角色：Co-authored-by） | `noreply@zhipuai.com` | 见本仓库 Git 提交历史（待维护者核实具体材料与权属范围） | 本仓库 Git 提交历史（自动检测新增） | `[附加条款：未发表意见]`（见 `AUTH-02`） |
| `P-03` | Antigravity（Git 贡献者；Git 角色：Co-authored-by） | `antigravity@google.com` | 见本仓库 Git 提交历史（待维护者核实具体材料与权属范围） | 本仓库 Git 提交历史（自动检测新增） | `[附加条款：未发表意见]`（见 `AUTH-03`） |

### 1.2 授权事实与范围索引

下表严格分别记录“附加要求的覆盖范围”与“第 9.5—9.6 款附加许可的覆盖范围”；同意其中一项不自动推定同意另一项，且任何声明均仅及于声明人享有合法权限的材料范围。

| 授权记录编号及关联主体 | 实际声明主体与代表权限依据 | 材料、提交及版本范围 | 附加要求的覆盖范围 | 第 9.5—9.6 款附加许可的覆盖范围 | 声明、有效许可或证明依据 |
| --- | --- | --- | --- | --- | --- |
| `AUTH-01`；`P-01` | CyberNova（本人，对其原创受版权保护材料享有完整版权与许可权限） | 本仓库由 CyberNova 原创编写的全部第一方源码、模块脚本、WebUI 界面（`vendor/` 除外）、构建脚本、测试与文档（至 `main` 当前版本及后续由本人提交并标明适用的版本） | 已明确同意适用 `LICENSE-ADDITIONAL_TERMS-zh-CN.md` **v1.6.7-r4** 全部附加要求（第 7(b)/(c)/(d) 条） | 已明确授权适用 `LICENSE-ADDITIONAL_TERMS-zh-CN.md` **v1.6.7-r4** 第 9.5—9.6 款有条件的附加许可豁免（仅限于本人享有权利的原创部分，不代第三人授予） | 仓库根目录 `meta.json`（`additionalTermsConsent.CyberNova = true`）及仓库公开发布记录 |
| `AUTH-02`；`P-02` | GLM（尚未核实实际声明主体与代表权限） | 见本仓库 Git 历史中对应提交（待核实） | 未覆盖（尚无可核实明确同意；自动化工作流不代授同意） | 未覆盖（尚无可核实明确授权；不得由提交记录推定） | 尚无可核实明确意见；依 v1.6.7-r4 第 1.7—1.9 款保留原基础许可边界 |
| `AUTH-03`；`P-03` | Antigravity（尚未核实实际声明主体与代表权限） | 见本仓库 Git 历史中对应提交（待核实） | 未覆盖（尚无可核实明确同意；自动化工作流不代授同意） | 未覆盖（尚无可核实明确授权；不得由提交记录推定） | 尚无可核实明确意见；依 v1.6.7-r4 第 1.7—1.9 款保留原基础许可边界 |

### 1.3 应保留的项目材料声明

| 对应材料或主体编号 | 应保留的具体版权、许可或合理署名内容及依据 | 实际承载文件或界面 | 适用范围与允许的调整方式 |
| --- | --- | --- | --- |
| `P-01` | GNU AGPLv3 完整原文、附加条款 v1.6.7-r4、合理署名与项目来源声明（依据 AGPLv3 第 4–7 条及附加条款第三条） | `LICENSE`、`LICENSE-ADDITIONAL_TERMS-zh-CN.md`、`LICENSE-ADDITIONAL_TERMS-en.md`、`ASSETS_LICENSES.md` 及打包发行包根目录 | 适用于本项目第一方 AGPLv3 适用材料；下游可依附加条款第 3.7 款改用等效合规载体 |

## 二、AI Agent 与自动化辅助工具 (AI Agents & Automated Assistants)

本分区记录工程中实际使用的 AI 辅助工具和相关技术账户。依据附加条款第 1.4、1.8 款，本分区不将工具、模型或机器人账户视为独立的版权许可授权主体，也不对工具本身赋予附加条款同意状态。

| 工具记录编号及工具类别或名称 | 技术账户、机器人或环境标识 | 经核实的使用、控制或提交上下文 | 辅助范围及相关提交或材料 | 实际主体或组件记录关联 | 核实情况与必要说明 |
| --- | --- | --- | --- | --- | --- |
| `T-01`；gemini-code-assist（AI 编程辅助工具） | `200291788+gemini-code-assist@users.noreply.github.com`（https://github.com/apps/gemini-code-assist） | 在人类维护者（`P-01` CyberNova）指令、审阅与提交操作下参与工程辅助（Git 字段角色：Co-authored-by） | 代码草拟、多轮安全/性能审查、测试编写与文档整理（以 Git 历史 `Co-authored-by` 记录为准） | `P-01`（工具本身非版权许可授权主体） | 已核实 Git 历史中存在该工具签名记录；工具及技术账户本身不标注附加条款同意状态，权属与许可依附加条款第 1.4、1.8 款按实际人类权利人及有效许可判断 |
| `T-02`；Codex（AI 编程辅助工具） | `codex@openai.com` | 在人类维护者（`P-01` CyberNova）指令与提交授权下参与工程辅助（Git 字段角色：Co-authored-by） | 代码审查、回归测试、修复、构建发版与文档同步（以 Git 历史 `Co-authored-by` 记录为准） | `P-01`（工具本身非版权许可授权主体） | 工具及技术账户本身不标注附加条款同意状态，权属与许可依附加条款第 1.4、1.8 款按实际人类权利人及有效许可判断 |
| `T-03`；ChatGPT（AI 编程辅助工具） | `noreply@openai.com` | 在维护者（`P-01` CyberNova）明确指令与提交/部署授权下使用 AgentDock、GitHub 集成（Git 字段角色：Co-authored-by） | 公开样例演示、共用界面入口拆分、测试与文档同步；以对应 Git 历史为准 | `P-01`（工具本身非版权许可授权主体） | 不增加人类许可主体，不改变原材料许可或同意记录 |
| `T-04`；Claude（AI 编程辅助工具） | `noreply@anthropic.com` | 在人类维护者指令、审阅与提交操作下参与工程辅助（Git 字段角色：Co-authored-by） | 见本仓库 Git 提交历史 `Co-authored-by` / 工具记录 | 待关联实际人类主体（工具本身非版权许可授权主体） | 由工作流自 Git 历史自动登记；工具本身不标注附加条款同意状态，依 v1.6.7-r4 第 1.4、1.8 款处理 |

本次独立审查与修复通过 ChatGPT 中的 Codex 辅助，使用 AgentDock 与 GitHub 集成读取和修改维护者工作区。该工具记录不增加人类许可主体，不替代实际 Git 作者和提交者记录。

## 三、上游基线、依赖与第三方代码组件（含原始作者与贡献者） (Upstream Baselines, Dependencies & Third-Party Code Components)

本分区登记本仓库实际引入、分叉、快照化、内嵌或作为关键依赖使用的上游与第三方代码组件。组件未出现在 Git 提交历史中，不减少其权利人已有权利或应保留声明。

### 3.1 代码组件与原始作者主清单

| 组件编号及名称 | 类型与实际引入方式 | 仓库位置、发行物位置或调用关系 | 上游来源及所采用版本、提交或归档标识 | 原始作者、版权持有人及相关贡献署名出处 | 实际核实范围与备注 |
| --- | --- | --- | --- | --- | --- |
| `C-01`；`kernelsu` JavaScript library | 原样引入的随包前端依赖文件（`index.js` 重命名为 `kernelsu.mjs`，未作代码修改） | `module/webroot/vendor/kernelsu.mjs`（构建后同路径随模块 ZIP 分发于 `webroot/vendor/kernelsu.mjs`） | `https://github.com/tiann/KernelSU`（npm 包 `kernelsu@3.3.0`，`https://registry.npmjs.org/kernelsu/-/kernelsu-3.3.0.tgz`） | weishu / KernelSU contributors（见 `module/webroot/vendor/NOTICE.txt`） | 已核实原文件未修改且同目录完整保留 `LICENSE-kernelsu.txt` 与 `NOTICE.txt`；Rust 守护进程 `daemon/` 为零外部 crate 依赖 |
| `C-02`；Android NDK / Bionic 与工具链运行库 | 构建时使用 NDK sysroot 与工具链进行静态链接；不 vendoring 其源码 | 发行包 `bin/swipereaperd`；声明位于 `licenses/NOTICE-Android-sysroot.txt`、`licenses/NOTICE-Android-toolchain.txt` | Android NDK，实际版本由 `build.sh` 记录于发行包 `licenses/build-toolchains.txt` | 各组件原始作者与版权声明以本次 NDK 提供的完整 NOTICE 为准 | 随包原样复制构建所用 sysroot / 工具链声明；这是工具链声明集合，不表示集合中每项代码均被链接 |
| `C-03`；Rust 标准库与工具链运行库 | 使用 Rust 自带标准库及编译运行库，保持 Cargo 零外部依赖 | 发行包 `bin/swipereaperd`；声明位于 `licenses/COPYRIGHT-Rust.html` 及工具链提供的 `licenses/rust/` | Rust stable，实际 `rustc --version` 记录于发行包 `licenses/build-toolchains.txt` | Rust contributors 与所含组件作者，详见构建所用 Rust 的版权及许可证集合 | 优先使用标准库 `COPYRIGHT-library.html`，旧工具链回退完整 `COPYRIGHT.html`；不对第三方材料追加本项目条款 |
| `C-04`；Playwright 测试工具 | 仅验收环境安装的开发工具；不进入公开站点或模块 ZIP | `scripts/check-public-demo-browser.mjs` 通过显式路径加载，CI 安装于 Runner 临时目录 | `https://github.com/microsoft/playwright`，`playwright-core@1.66.0-alpha-2026-11-18` | Microsoft Corporation / Playwright contributors；完整出处见安装包 `LICENSE` 与 `NOTICE`（含 Puppeteer 来源说明） | 已核实实际包版本、Apache-2.0 许可和 NOTICE；浏览器由验收环境安装，不作为项目产物分发 |

### 3.2 原始许可、本地修改与组合边界

| 组件编号 | 原始部分的有效许可证及完整文本位置 | 本地新增或修改部分及其有效授权 | 构建、链接或交互方式与适用边界 | 原始材料的附加条款状态 |
| --- | --- | --- | --- | --- |
| `C-01` | Apache-2.0（`module/webroot/vendor/LICENSE-kernelsu.txt`） | 无本地修改（保持上游 `kernelsu@3.3.0` 原样副本） | 由第一方 ESM 模块 `module/webroot/api.mjs` 在浏览器 WebView 运行期导入调用 `exec` / `getPackagesInfo` / `pm`；Apache-2.0 与 `AGPL-3.0-only` 兼容组合 | `[附加条款：不适用（遵循原上游许可证）]` |
| `C-02` | 多组件原始许可证，以构建所用 NDK sysroot / 工具链完整 NOTICE 为准 | 不修改其上游代码 | 运行库材料随静态 ELF 分发；完整声明作为构建输入与发行物一并保留 | `[附加条款：不适用（遵循原上游许可证）]` |
| `C-03` | Rust 标准库及其组件原始许可，以 `COPYRIGHT-Rust.html` 和随附文本为准 | 不修改其上游代码 | 标准库/运行库静态链接；工具链版权材料原样复制，不因 Cargo 无外部依赖而忽略 | `[附加条款：不适用（遵循原上游许可证）]` |
| `C-04` | Apache-2.0（所安装工具包的 `LICENSE` 与 `NOTICE`） | 不修改其上游代码 | 仅 CI/本地真实浏览器验收，公开 HTML/ESM 与模块 ZIP 不包含该工具或浏览器 | `[附加条款：不适用（遵循原上游许可证）]` |

### 3.3 需保留的许可、NOTICE 与版权声明索引

| 组件编号 | 声明类别及原始出处 | 实际随附或提供位置 | 原许可要求保留的内容和适用范围 | 载体安排说明 |
| --- | --- | --- | --- | --- |
| `C-01` | Apache-2.0 完整许可与上游来源声明 | `module/webroot/vendor/LICENSE-kernelsu.txt` 与 `module/webroot/vendor/NOTICE.txt` | 再分发随包脚本或编译/打包发行物时完整保留 `Apache-2.0` 文本及 `NOTICE.txt` | 同目录随源码及构建后模块 ZIP 一并保留 |
| `C-02` | 构建所用 NDK 的 sysroot `NOTICE` 与根目录 `NOTICE.toolchain` | 发行包 `licenses/NOTICE-Android-sysroot.txt`、`licenses/NOTICE-Android-toolchain.txt` | 完整保留工具链提供的原始声明，具体材料按其原许可处理 | `build.sh` 复制；必需文件缺失则构建失败 |
| `C-03` | 构建所用 Rust 的 `COPYRIGHT-library.html`（或完整版权文件）与许可证目录 | 发行包 `licenses/COPYRIGHT-Rust.html`、`licenses/rust/` | 完整保留工具链提供的对应版权与许可文本 | `build.sh` 复制并记录工具链版本；必需版权文件缺失则构建失败 |
| `C-04` | Playwright 的 Apache-2.0 完整许可及 NOTICE | 安装于验收环境的 `playwright-core/LICENSE`、`NOTICE` | 原工具与其分发依赖按各自原始许可处理；本项目不重分发工具/浏览器 | 保留安装包原材料；不把未分发的工具声明误列成网页运行依赖 |

## 四、独立美术、字体与项目标识资产 (Independent Artwork, Fonts & Project Identifier Assets)

本分区登记可独立识别的美术图形、Logo、图标、字体及其他静态资产，依附加条款第 7.6—7.8 款及第八条区分许可与使用边界。

### 4.1 资产、来源与许可清单

| 资产编号、名称及类别 | 实际文件、来源与所采用版本 | 作者、版权持有人及可核实依据 | 实际有效许可证或具体授权及完整文本位置 | 是否为项目标识、随包方式及替换情况 | 适用范围、修改与尚待核实事项 |
| --- | --- | --- | --- | --- | --- |
| `A-01`；SwipeReaper WebUI 内联矢量图标集 | `module/webroot/index.html`（顶栏主题、刷新、Hero 闪电、导航栏等内联 `<svg>` 图标） | CyberNova | `AGPL-3.0-only`（`LICENSE`，适用附加条款第五、八条） | 是（WebUI 界面默认图形标识，纯静态内联矢量，可替换） | 随 WebUI 页面与模块 ZIP 一并分发显示 |

### 4.2 字体与其他资产的专门条件记录

以下版权声明与保留字体名称（RFN）均**逐字核对自本仓库实际随附的许可原文文件**，不从品牌名或文件名推定。

| 资产编号 | 实际保留的版权、许可及署名资料 | 保留字体名称或其他专门条件 | 本地修改及其许可要求 | 实际提供或展示方式 |
| --- | --- | --- | --- | --- |
| 无 | 本仓库当前未随包分发 SIL OFL 1.1 字体或 CC BY-SA 独立静态资产（WebUI `style.css` 仅声明系统回退字体族） | 无 | 无 | 后续新增字体或专门许可资产时按实际许可原文补录 |

### 4.3 项目标识与既有许可边界

本项目名称 `SwipeReaper` 为独立开源项目标识；文档中提及的 `Android`、`Magisk`、`KernelSU`、`APatch`、`MMRL`、`HyperOS`、`ColorOS`、`OxygenOS`、`OneUI` 仅用于如实说明技术兼容性与适配对象，本项目与上述任何框架、品牌或手机厂商均无官方隶属、授权或背书关系。

引用附加条款第八条（含第 8.2 款）时，完整保留资产独立性、实际权利人授权、可替换性、许可相容性及不追溯收回既有版本有效授权（第 7.8、9.3 款）等全部前提条件，不单独摘录或扩大限制。

---

本清单记录事实与许可索引，不增设原有效许可证未规定的条件，也不要求下游沿用相同文件名、分区或自动化工作流；下游载体调整依附加条款第 3.7 款处理。
