<div align="center">

<img src="assets/readme/logo.png" width="96" height="96" alt="MemoWeave 织记 Logo" />

# MemoWeave（织记）

**本地优先、隐私可控的跨端个人 AI 记忆与知识工作台 — 你的第二大脑**

*Local-First, Privacy-Preserving Cross-Platform AI Memory & Knowledge Workspace — Your Second Brain*

[![Release](https://img.shields.io/badge/Desktop-v0.1.73-2563EB?style=flat-square&logo=windows)](https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.73)
[![Android](https://img.shields.io/badge/Android-v0.1.34-0F7B6C?style=flat-square&logo=android)](https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.73)
[![MCP](https://img.shields.io/badge/Local_MCP-v2.4.0-6D28D9?style=flat-square)](workers/execution/memoweave_mcp.py)
[![Local-First](https://img.shields.io/badge/Privacy-100%25_Local--First-059669?style=flat-square)](#七架构与隐私安全红线)
[![License](https://img.shields.io/badge/License-MIT-475569?style=flat-square)](LICENSE)

[**Windows 全量版下载 (~415 MiB)**](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.73_x64-setup.exe) · [**Windows 精简版下载 (~19 MiB)**](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.73_x64-slim-setup.exe) · [**Android 伴侣端 v0.1.34**](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.34_android-arm64-v8a.apk) · [**观看高清演示视频 (MP4)**](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.71/MemoWeave_0.1.71_showcase.mp4) · [**全部发版资产**](https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.73)

</div>

---

<div align="center">

### 动态功能一览 · Live Product Walkthrough

<img src="assets/readme/memoweave-demo.gif" width="900" alt="MemoWeave 织记 v0.1.71 动态演示：知识图谱脉络洞察、AI 深度梳理、后台不中断流式对话与本地 MCP 协作" />

<br />

### 高清完整演示视频 · HD Showcase Video (H.264 MP4)

<a href="https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.71/MemoWeave_0.1.71_showcase.mp4">
  <img src="assets/readme/video-poster.png" width="900" alt="点击观看 MemoWeave v0.1.71 高清演示视频 (H.264 MP4)" />
</a>

*点击封面图即可观看或下载完整高清演示视频（`MemoWeave_0.1.71_showcase.mp4`）。*

</div>

---

## 一、为什么需要织记（MemoWeave）？

日常工作中的关键信息天然散落在 **会议录音、桌面屏幕、本地 Word/PDF/Markdown 文件夹、临时想法与跨团队沟通** 中。传统笔记和云端 AI 知识库往往让用户陷入“**手动整理太累、图谱好看不好用、问历史口径张冠李戴、隐私资料不敢上传、切个页面回答就断掉**”的循环。

**织记（MemoWeave）** 是一款从底层重新设计的 **本地优先（Local-First）双端 AI 记忆与知识工作台**（Windows 桌面端 + Android 伴侣端）：

- **无感记录，零打扰沉淀**：桌面端与手机端均内置离线人声自动感知与声纹/文字识别，开会、沟通、浏览资料自动沉淀，原始本地文件夹 **100% 只读零改动**。
- **把零散资料“织”成可执行脉络**：四阶段可暂停、可续跑的 **AI 深度梳理** 自动串联跨文档隐性关系，输出 **工作脉络 & 五类战略洞察驾驶舱**，并把结果实时回流至对话与外部 AI 助手。
- **真正尊重历史时间线与隐私边界**：双时态图谱严格区分“当下最新口径”与“历史某月决策”，本机 SQLCipher 加密存储 + 全局紧急停止铁律，一切外发均可控、可审计、可随时一键熔断。

---

## 二、直击行业痛点 × 织记核心优势

| 常见行业痛点 | 传统工具局限（NotebookLM / Obsidian+插件 / Notion AI / Tana） | MemoWeave（织记 `v0.1.73`）破局方案 |
|---|---|---|
| **1. 模板僵化与业务流水误判** | 依赖固定字段模板或粗糙正则，常把退费、调账、发票、赔付、单号误判成“项目预算”，跨目录文档长期孤立 | **去模板化通用抽取**（**`0/28`** 运营流水预算误报、**`6/6`** 真预算召回）+ **四阶段 AI 深度脉络编织**（扁平文档库孤立节点率直降 **`85.0%`**，支持 `5万/15万/30万/不设上限` 透明预算与零重计费续跑） |
| **2. 知识图谱“好看不好用”** | 满屏节点毛线球，缺少行动价值；AI 容易编造来源或覆盖用户手工修订的结论 | **核心枢纽渐进展开 + 「工作脉络 & 战略洞察驾驶舱」**：自动提炼 5 类超越人工翻检的洞察（重复卡点、隐性依赖、口径冲突、悬空承诺、下周优先项），**`66/66`** 伪造引文 100% 拦截，手工编辑绝不覆盖，**`< 1ms`** 回流至对话；Ego 聚焦新建节点自动纳入画布并支持窗口缩放平滑重适配 |
| **3. 过时口径与错误时间线** | 导入一批去年的旧文件就全堆进“今天”；问“当前负责人是谁”容易答成去年已离任的旧版本；跨日待办散落难收口 | **双时态图谱演化 + 文件真实日期锚定 + 跨日待跟进闭环**：自动按文件真实修改时间与文档日期落位（绝不污染今日时间线），常规查询精准锁定最新口径（**`1.0000`**），追问历史某月精准回溯当时状态（**`1.0000`**）；时间线支持 **跨日待跟进交互抽屉**（直接完成/撤销与跨日定位）及 **一键在对话中总结今日/本周** |
| **4. 隐私焦虑与云端绑架** | 必须先全量上传私有文档/会议录音到云端服务器才能检索，未配置大模型就完全无法问答，停服或账号封禁即失去数据主权 | **100% 本地优先 + 零大模型离线检索兜底**：本机 SQLCipher 加密库 + 内置 5 套离线本地 AI 模型（人声检测 / 语音转写 / OCR / 向量检索 / 说话人声纹）；即使尚未配置外部大模型，发送工作提问也能即时输出 **零幻觉本机记忆检索证据卡** 并一键直达图谱/时间线；所有监控文件夹 **严格只读零修改**，**全局紧急停止** 毫秒级阻断全部采集与外发 |
| **5. 对话切页打断与无关推荐** | 发完问题切去查看图谱或另一段对话，生成直接中断丢稿；底部追问推荐硬套文件名模板、与当前话题无关 | **应用级后台无损流式 + 动态情景入口 & 语境化「继续深挖」**：新对话欢迎页结合近日沉淀与未完成承诺自动呈现动态情景快捷指令；提问后任意切页/切会话均在后台持续生成并自动保存，左侧「历史对话」实时显示 **旋转加载图标** 与 **后台就绪提示点**；零额外调用 LLM 原生追问严格紧扣本轮问答内容（UTF-8 尾缓冲零闪烁） |
| **6. 跨端割裂与外部 AI 孤岛** | 手机离线录音难以无缝入库；已有的 Claude / Codex / Cursor / Pi CLI 等工具无法安全读取本机工作记忆 | **双端离线感知 + 局域网 E2EE 同步 + 本地 MCP `v2.4.0`**：Android 伴侣端支持息屏离线自动录记与通知栏一键语音书签，回局域网自动端到端加密增量同步（流量节省 **`98.1%`**）；本机回环 MCP `v2.4.0`（默认关闭，`6` 只读资源 / `6` 快捷指令 / `10` 控制工具）一键对接外部 AI 客户端 |

---

## 三、产品视觉画廊（浅色珍珠 / 深色黑曜石）

织记采用 **Precision Aero** 冷静无焦虑视觉语言：支持浅色珍珠 / 深色黑曜石双主题与 `14px–18px` 流体自适应排版，在 `1360×920` 与 `1024×720` 视口下全面保持零截断、零横向溢出。

### 1. 知识图谱核心枢纽 × 工作脉络与战略洞察驾驶舱（双主题）

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/01-graph-insights-light.png" alt="浅色珍珠：知识图谱与工作脉络战略洞察驾驶舱" />
      <br />
      <sub><b>浅色珍珠（Light Pearl）</b>：核心枢纽图谱 + 跨文档工作脉络与 5 类有据可查的战略洞察</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/02-graph-insights-dark.png" alt="深色黑曜石：知识图谱与工作脉络战略洞察驾驶舱" />
      <br />
      <sub><b>深色黑曜石（Dark Obsidian）</b>：低疲劳高对比度夜间模式，支持一键图谱高亮与依据核验</sub>
    </td>
  </tr>
</table>

### 2. AI 深度梳理（透明预估 & 灵活预算）× 不中断后台对话（侧栏转圈 & 语境化追问）

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/03-deep-weave-modal.png" alt="AI 深度梳理预估与预算控制弹窗" />
      <br />
      <sub><b>AI 深度梳理预检弹窗</b>：启动前零调用估算待梳理条数与耗时，支持 5万 / 15万 / 30万 / 不设上限</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/04-chat-streaming-followups.png" alt="后台不中断流式对话、左侧会话加载指示与语境化继续深挖追问" />
      <br />
      <sub><b>多线程后台对话 + 语境化「继续深挖」</b>：左侧活跃会话旋转/就绪指示，底部紧扣本轮内容的精准追问</sub>
    </td>
  </tr>
</table>

### 3. 双时态时间线简报 × 100% 只读目录体检 × 本地 AI 协作（MCP v2.4.0）

<table>
  <tr>
    <td width="50%" align="center">
      <img src="assets/readme/05-timeline-briefing-drawer.png" alt="时间线今日脉冲、近7天简报与原文依据抽屉" />
      <br />
      <sub><b>时间线与今日/近7天简报</b>：按文件与事件真实日期锚定，右侧抽屉随时溯源原文引文</sub>
    </td>
    <td width="50%" align="center">
      <img src="assets/readme/06-folder-organize-readonly.png" alt="对话内只读目录体检卡片" />
      <br />
      <sub><b>只读目录体检</b>：秒级盘点多级本地文件夹并给出结构化整理策略，磁盘原文件 100% 零修改</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="assets/readme/07-local-mcp-settings.png" width="760" alt="设置中的本地 MCP v2.4.0 控制服务与外部 AI 代理管理" />
      <br />
      <sub><b>本地 AI 协作（MCP v2.4.0）与外部代理接入</b>：默认关闭、仅限 127.0.0.1 回环，暴露 6 只读资源 / 6 快捷指令，兼容 Pi CLI / Codex / Claude / Cursor / Antigravity / Hermes</sub>
    </td>
  </tr>
</table>

---

## 四、实测硬核指标（`v0.1.73` 全量门禁验证）

以下全部指标均来自仓库内置可复现自动化基准与全量回归门禁（`python tools/test/regression_gate.py --full`，**`45 / 45 PASS`**）：

| 验证维度 | 实测成绩（`v0.1.73` / `--locked`） |
|---|---|
| **`KG_WEAVE_BENCH`（Phase 6 三大支柱 E2E）** | 预算误报率 **`0.0000 (0/28)`**｜真预算召回 **`1.0000 (6/6)`**｜扁平库孤立节点降幅 **`85.0%` (`0.9375 → 0.1406`)**｜伪造引文幻觉拦截 **`100% (66/66)`**｜中文人名误合并率 **`0.0000`**｜当前/历史双时态精度 **`1.0000 / 1.0000`**｜洞察回流热路径延迟 **`< 1ms`**｜失败关闭隐私与审批门控 **`100% PASS`** |
| **225 查询 1 年 OOD 检索消融基准** | **`R@1 = R@3 = R@5 = MRR = 1.0000`**｜`nDCG@5 = 0.9945`｜`AuxPass = 96/96 (1.0000)`｜误答率 **`FP = 0/40 (0.0000)`** |
| **`EVAL50` / `EVAL-Hard v2` / `KB_SCALE`** | `EVAL50`: `R@5 = 1.0000, MRR = 0.8730, FP = 0.0000`｜`EVAL-Hard v2 (32 维)`: `R@5 = 1.0000, MRR = 1.0000, FP = 0.0000`｜`KB_SCALE (1,200 节点 / 2,400 边)`: `R@5 = 1.000, MRR = 0.900, FP = 0.000` |
| **图谱引擎性能与高精度实体消歧** | `KG_EVO_ER (68 对高噪消歧)`: **`F1 = 1.0000, FMR = 0.0000`**｜`memory-graph` 10,000 节点 Release：`weave p50 = 15.75ms`, `projection p50 = 8.14ms` |
| **全栈自动化测试覆盖** | Rust 全工作区 **25 crates** 全绿｜Python Workers & Release **`55 / 55 PASS`**｜Windows 桌面前端 **`214 / 214 PASS`** + `tsc` 0 错｜Android `v0.1.34` **`227 / 227 PASS`** + `lintVitalRelease` 0 错 |
| **发版安全与合规守卫** | Full + Slim 双渠道 NSIS + 运行组件包全量 **Ed25519 签名** 与 SHA-256 校验｜零 `.pyc` 运行｜完整卸载清理｜严禁捆绑受限外部代理二进制 |

---

## 五、完整安装方法

### 1. Windows 桌面端（Windows 10 / 11 x64，推荐 `v0.1.73`）

提供 **全量版（Full）** 与 **精简版（Slim）** 两个官方 NSIS 安装包，均支持**覆盖升级自动保留历史数据**及**卸载完整清理**，并在应用内支持 Ed25519 验签自动更新：

| 安装渠道 | 下载链接 | 体积 | 适用场景 |
|---|---|---|---|
| **全量版 Full NSIS**（推荐首次安装） | [`MemoWeave_0.1.73_x64-setup.exe`](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.73_x64-setup.exe) | `~415.1 MiB` | **开箱即用 / 离线首装**：内置全部 5 套离线本地 AI 模型（人声感知 / 语音转写 / OCR / 向量检索 / 说话人声纹）与 Python/Node 运行环境（含 MCP `v2.4.0` 与 Pi 1.12+ 托管探测），安装完即可断网使用 |
| **精简版 Slim NSIS** | [`MemoWeave_0.1.73_x64-slim-setup.exe`](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.73_x64-slim-setup.exe) | `~19.3 MiB` | **轻量下载 / 已有组件升级**：首启后自动按需拉取经 SHA-256 与 Ed25519 双重校验的运行组件包（内置中国大陆 EdgeOne / 镜像加速自动测速回退，配置见 [`packaging/mirrors.json`](packaging/mirrors.json)） |

> **离线组件包（供精简版手动/内网部署）**：在 [v0.1.73 Release 页面](https://github.com/WarmyWind/MemoWeave/releases/tag/v0.1.73) 同步提供 `MemoWeave_0.1.73_local-runtime-win64.zip`、`MemoWeave_0.1.73_pi-runtime-win64.zip` 与 Ed25519 签名更新清单 `latest.json`。

### 2. Android 伴侣端（`v0.1.34`，Android 12+ / `arm64-v8a`）

1. 在手机浏览器下载 [`MemoWeave_0.1.34_android-arm64-v8a.apk`](https://github.com/WarmyWind/MemoWeave/releases/download/v0.1.73/MemoWeave_0.1.34_android-arm64-v8a.apk)（`~30.3 MiB`，`minSdk = 31` / Android 12+）并完成安装。
2. 确保手机与电脑处于同一局域网（Wi-Fi）。
3. 在 Windows 桌面端打开 **「设置 → 采集与设备 → 手机配对与同步」**，开启局域网同步并生成配对二维码 / 6 位同步码。
4. 在 Android 伴侣端扫码或输入 6 位同步码，核对安全校验码（SAS）后确认配对，即可实现 **局域网端到端加密（E2EE）自动增量同步**。

### 3. 开发者从源码构建（Windows PowerShell 5.1）

仓库内置便携工具链封装器 `tools/build/run.py`，全程强制 `--locked`（绝不意外改动 `Cargo.lock`）且自动设置 `PYTHONDONTWRITEBYTECODE=1`：

```powershell
# 1. 克隆仓库
git clone https://github.com/WarmyWind/MemoWeave.git
cd MemoWeave

# 2. 检查与测试全部 25 个 Rust crate（--locked）
$env:PYTHONDONTWRITEBYTECODE = '1'
python -B tools/build/run.py cargo check --locked --workspace --tests
python -B tools/build/run.py cargo test --locked --workspace

# 3. 构建并测试 Windows 前端（React 19 + TypeScript + Vite 6）
npm --prefix apps/windows install
npm --prefix apps/windows run build
node --test apps/windows/tests/*.test.mjs

# 4. 运行 Android 伴侣端单元测试（Kotlin + Jetpack Compose）
python -B tools/build/run.py gradle -p apps/android testDebugUnitTest --no-daemon

# 5. 一键运行工程回归门禁（快速门禁 / 全量门禁）
python -B tools/test/regression_gate.py --quick
python -B tools/test/regression_gate.py --full --json-out .local/gate-report.json
```

---

## 六、使用方法推荐与最佳实践（从第 1 天到高阶第二大脑）

### 路线 1：4 步零门槛快速上手（无需重复折腾 API Key）

- 首次启动进入 4 步引导时，如果本机已安装并登录 **Pi CLI / Codex / Claude Code / Antigravity / Hermes** 等外部 AI 代理，第 1 步并发检测（约 12 秒）后选中即可；第 2 步会自动识别已连接引擎并直接解锁记忆读取授权，**无需重复填写内置 API 密钥**。
- 如果更偏好直连云端 API（OpenAI / Gemini / Anthropic / DeepSeek / 百度千帆）或本机模型（Ollama 等），可随时在 **「设置 → 模型与对话 → 内置模型」** 配置。
- 若外部代理登录态过期，**「设置 → 模型与对话 → 外部代理」** 顶部横幅与对应卡片会同步以温和琥珀色提示，点击卡片常驻的 **「重新登录」** 按钮即可一键唤起终端完成重新授权。

### 路线 2：老资料零风险冷启动（100% 只读保护）

- **快速盘点历史项目**：在 **「对话」** 输入栏底部点击 **「导入文件夹」**，选择你的历史工作目录，织记会先执行 **只读目录体检** 并给出整理建议；所有目录归类与项目建模 **仅存于织记加密数据库内，绝不修改、移动或重命名磁盘原文件**。
- **长期自动增量跟进**：前往 **「设置 → 记忆与资料 → 资料导入与工作目录」** 注册常驻 **「监控工作目录」**，此后你在本地正常编辑 Word / PDF / Markdown / 表格时，织记会自动按文件真实修改日期完成增量入库与索引更新。

### 路线 3：AI 深度梳理 × 每周战略复盘

- 当你的资料库积累了多份会议纪要、方案文档与录音转写后，前往 **「图谱」** 点击主按钮 **「AI 深度梳理」**：
  1. 启动前会先以 **零额外 API 费用** 展示待梳理条数、已缓存跳过条数、预估 Token 与耗时。
  2. 按需选择 `5 万 / 15 万 / 30 万 / 不设上限` 预算（本机模型免云端高额告警；中途暂停或关闭软件后下次点击「继续梳理」自动跳过已完成条目，**零重复计费**）。
  3. 梳理完成后点击图谱右上角 **「脉络洞察」** 打开 **「工作脉络与洞察驾驶舱」**，逐条审阅 **重复卡点、隐性依赖、口径冲突、悬空承诺、下周优先建议**，点击 **「图谱高亮」** 聚焦子图、点击 **「查看依据」** 核对原文引文，或标记 **「已采纳 / 忽略」**（忽略项永久记录指纹，不再重复打扰）。
- 每天晨间与周五复盘时，打开 **「时间线」** 查看 **「今日脉络与待办」** 与 **「近 7 天简报」**：点击 **「跨日待跟进」** 可在抽屉内直接勾选完成/撤销待办或一键跨日定位原记录，点击 **「在对话中总结今日 / 本周」** 或 **「复制简报 / 周报」** 即可一键进入对话深挖或生成周报素材。

### 路线 4：双端无感记忆捕手（桌面会议 + 手机随身录记）

- **桌面端**：在 **「设置 → 采集与设备 → 语音与会议采集」** 与 **「工作窗口与规则」** 中按需开启人声自动收音、会议双轨热词与关注窗口白名单；无需手动点开始/停止，系统基于离线人声检测与自适应底噪自动录制与收尾，短噪音自动过滤。
- **Android 伴侣端**：外出沟通或线下开会时开启离线自动录记（息屏稳定保活，蓝牙耳机断开自动无缝接管），听到关键决策时直接点通知栏 **「标重点」** 打下语音书签；回到办公室连上 Wi-Fi 后自动端到端加密增量同步回电脑端入图谱。

### 路线 5：多线程后台对话 × 语境化「继续深挖」

- 提出复杂汇总或跨文档对比问题后，**不必原地干等**——直接切去 **「图谱」**、**「时间线」**、**「设置」** 或打开另一段 **「历史对话」** 继续手头工作。
- 左侧 **「历史对话」** 栏会在正在生成的会话右侧显示 **品牌色旋转加载图标**；生成在后台完成并自动保存后，图标会切换为轻微的 **就绪提示点**，点击切回即可无缝查看完整回答。
- 读完回答后，直接点击底部的 **「继续深挖」** 推荐卡片（由模型零额外调用紧扣本轮内容动态生成，绝非泛化模板），顺藤摸瓜深挖细节、拆解待办或核对历史版本变化。

### 路线 6：接入外部 AI 生态（本地 MCP 控制服务 `v2.4.0`）

希望让 **Claude Desktop / Cursor / Codex / Antigravity / Hermes** 在你的授权下安全检索织记知识库、查询未完成待办或执行工作流？

1. 打开 **「设置 → 进阶与开发者选项 → 开发者与外接集成」**，手动开启 **「本地 MCP 控制服务」**（默认关闭，仅监听 `127.0.0.1` 随机端口 + 常量时间 64-hex Bearer 令牌）。
2. 一键打印零 `.pyc` 客户端接入配置或运行连通性自检：

```powershell
# 查看可直接粘贴到 Claude Desktop / Cursor / Codex / Hermes 的 MCP 配置
python -B workers/execution/memoweave_mcp.py --print-config json
# 支持格式：json | codex | claude-code | hermes

# 运行回环健康与工具列表自检（输出脱敏 JSON，不含令牌）
python -B workers/execution/memoweave_mcp.py --doctor
```

3. 外部 AI 即可只读访问 **6 项资源**（含 `memoweave://kb/workstream-insights`、`memoweave://kb/daily-digest`、`memoweave://kb/open-commitments`）、调用 **6 项快捷指令**（含 `strategic_review` 跨项目战略复盘）及 **10 组应用控制工具**；涉及启动深度梳理、批量修改或导出等高风险动作时，桌面端会强制弹出本地人工审批确认。

---

## 七、架构与隐私安全红线

### 系统全景架构

```mermaid
flowchart LR
  subgraph Capture["双端无感采集与输入（只读磁盘）"]
    WCap["Windows 桌面端\n离线 VAD / ASR / OCR / 声纹"]
    ACap["Android 伴侣端 v0.1.34\n息屏离线录记 + 语音书签"]
    Folder["本地监控文件夹\n100% 只读零修改"]
  end

  subgraph Core["Rust 本地内核（25 Crates · SQLCipher 加密）"]
    Store["KBG/12 双时态知识图谱\n与混合索引 (FTS5 + 本地向量)"]
    Weave["四阶段 AI 深度编织引擎\n去模板抽取 · 脉络 · 5类洞察"]
    Policy["策略授权网关 & 全局急停\nAppControlRegistry 单一真相源"]
  end

  subgraph AI["模型与外部 AI 协同"]
    Builtin["内置模型 / 本机模型"]
    ExtAgent["外部代理直连\nPi CLI / Codex / Claude / AGY / Hermes"]
    MCP["本地回环 MCP v2.4.0\n127.0.0.1:0 · 默认关闭 · Bearer 鉴权"]
  end

  WCap --> Store
  ACap -- "局域网 E2EE 增量同步" --> Store
  Folder -- "按真实 mtime 锚定" --> Store
  Store <--> Weave
  Store <--> Policy
  Weave <--> Policy
  Policy <--> Builtin
  Policy <--> ExtAgent
  Policy <--> MCP
```

### 不可妥协的隐私与安全铁律

- **本机数据主权**：全部记忆、图谱与对话记录使用本机 SQLCipher 加密存储；不要求注册云端账号，不上传原始音频与文档。
- **原始文件夹只读铁律**：目录体检与常驻监控目录对用户磁盘 **严格只读**，所有分类、标签与关联只存在于织记数据库内。
- **本地 MCP 回环隔离**：默认关闭，仅绑定 `127.0.0.1:0`，常量时间 64-hex Bearer 鉴权，严格校验 `Host`/`Origin`/请求体上限与并发数，原始令牌绝不暴露给前端 WebView，关闭服务或退出应用时自动删除发现文件。
- **全局紧急停止（Emergency Stop）**：触发后毫秒级阻断全部采集、后台编织与外部模型调用，绝不死锁音频或记忆队列，且安全保留可续跑断点。
- **可验证发版安全**：所有 Windows 安装包、离线运行组件包与 Android APK 均通过 SHA-256 与 Ed25519 签名双重校验，零 `.pyc` 运行污染，严禁捆绑受限外部代理二进制。

### 仓库目录概览

```text
MemoWeave/
├── apps/
│   ├── windows/         # Windows 桌面端（Tauri v2 + React 19 + TypeScript + Vite 6）
│   └── android/         # Android 伴侣端（Kotlin + Jetpack Compose, minSdk 31 / targetSdk 35）
├── crates/              # Rust 2024 核心工作区（25 个模块：存储、双时态图谱、混合检索、深度编织、同步、策略与 MCP 桥接）
├── workers/             # 本地隔离 Python / Node 执行、导入、离线推理与 MCP stdio 工作进程
├── specs/               # 协议与校验规范（reporting / execution / ingestion / graph / storage 等）
├── packaging/           # NSIS 卸载清理与组件打包脚本、Ed25519 更新公钥与镜像配置
├── tools/               # 便携工具链封装器（tools/build/run.py）、全量回归门禁（tools/test/regression_gate.py）与发版脚本
├── assets/readme/       # README 展示素材（Logo、动态演示 GIF、高清视频封面与 7 张实景界面截图）
├── AGENTS.md            # 工程规范与安全不变式清单
└── LICENSE              # MIT License
```

---

## 八、开源协议与贡献

本项目采用 **[MIT License](LICENSE)** 开源。

欢迎提交 Issue、功能建议或 Pull Request！在参与代码贡献前，请先阅读仓库根目录的 **[AGENTS.md](AGENTS.md)**（了解安全与架构红线、构建与回归门禁命令）。

<div align="center">
  <sub>Made with care for calm, local-first human thinking · <b>MemoWeave（织记）</b></sub>
</div>
