# 封测包构建与核对

候选包、精确哈希、冻结证据和各端尚需完成的验收见[发行清单](../specs/operations/release-manifest.json)。

## 0.1.7 Windows 检索与时序记忆封测包

第 31 版 Windows x64 安装器包含原文证据定位、按需扩大原文扫描和时序核对。问题约束复用桌面已有的请求理解调用。安装包与主程序的产品版本均为 0.1.7，解包核对了主程序、WebView2 引导程序和内置运行组件。 [安装包清单](../artifacts/preview/MemoWeave-0.1.7/manifest.json) · [包体核验](../artifacts/preview/MemoWeave-0.1.7/verification/nsis-archive-audit.json)

## 0.1.6 Windows 工作台封测包

第 30 版 Windows x64 安装器包含全局调色、按项目展开的图谱、对话模型反馈和两种会话代理路线。原生验证覆盖配色保存、回环模型请求和本机 Codex 绑定与切换。安装器内的主程序与验证程序哈希一致。 [安装包清单](../artifacts/preview/MemoWeave-0.1.6/manifest.json) · [原生核验](../artifacts/preview/MemoWeave-0.1.6/verification/workspace-native.json)

## 0.1.5 Windows 外观与图谱封测包

第 29 版 Windows x64 安装器包含可独立选择的控件风格、界面底色、主色与辅色，以及采用 AntV G6 的记忆图谱。解包后启动核对了外观保存与重启恢复，并用本地导入的样例验证了图谱。 [安装包清单](../artifacts/preview/MemoWeave-0.1.5/manifest.json) · [解包启动核验](../artifacts/preview/MemoWeave-0.1.5/verification/extracted-native.json)

## 0.1.4 Windows 模型发现封测包

第 28 版 Windows x64 安装器支持读取已登录的 Codex 模型目录和自动跟随。同时提供 Claude Code、DSH、OpenCode 的模型入口和会话代理候选，启用状态取决于各适配能力。 [安装包清单](../artifacts/preview/MemoWeave-0.1.4/manifest.json) · [实装验收](../docs/交付记录/OPS-007/交付记录.md)

## 0.1.3 Windows 封测修复包

2026-11-22 的第 27 版 Windows x64 安装器修复了 Codex 模型连接、首启记忆授权，以及其他 Agent 检测和只读问答。隔离实装复验了 0.1.2 资料库重开和两种真实对话。 [安装包清单](../artifacts/preview/MemoWeave-0.1.3/manifest.json) · [实装验收](../docs/交付记录/OPS-006/交付记录.md)

## 0.1.2 对话工作台封测包

2026-11-22 生成 Windows x64 第 26 版自带本机运行组件的 NSIS 安装器，以及 Android 第 8 版 APK。Android 内部版本号为 2，沿用第 7 版封测签名。Windows 中的本地模型按独立清单部署。两端包与导入资料 ZIP 的精确哈希见 [0.1.2 清单](../artifacts/preview/MemoWeave-0.1.2/manifest.json)。

配套资料包含三个关联项目的 48 个虚构工作文件。用 Windows 选择解压后的 `导入资料` 文件夹可批量测试，预期事实与发言台本另附。资料可从 [workday](../evals/fixtures/workday/guide.md) 中的场景与生成脚本复建。

## 本机首版预览

Windows 本机预览安装 Pi 和两个原生窗口组件，启动时从安装目录的描述文件找到这台工作站已部署的解析、OCR、语音、理解和向量组件。模型权重由本机部署共享。安装后进入设置，使用本机 Codex 登录并检测连接。开启工作记忆后，确认导入的会话资料可用于长期记忆。感知由用户选择来源并开启。

按以下顺序生成 Windows 本机预览和 Android 调试签名包。Windows 预览使用当前项目位置，适用于该工作站。

```powershell
npm.cmd --prefix apps/windows run build
.venv/Scripts/python.exe -X utf8 tools/build/run.py cargo build --release --locked --offline -p memoweave-desktop -p memoweave-capture-screen-windows -p memoweave-execution --bin memoweave-desktop --bin screen-worker --bin window-control-worker
.venv/Scripts/python.exe -X utf8 tools/release/windows_bundle.py --local-preview
.venv/Scripts/python.exe -X utf8 tools/build/run.py .tools/gradle-8.9/bin/gradle.bat -p apps/android --offline :app:assembleDebug
```

Windows 输出在 `target/release/bundle/nsis/`，文件名带当前桌面版本。Android 输出为 `apps/android/app/build/outputs/apk/debug/app-debug.apk`。开发机实装在隔离安装标识下核对，可用 `--local-preview --lab` 构建后运行安装驱动。[首版预览验收](../docs/交付记录/OPS-003/交付记录.md)

复验第十版到第十一版的同工作站更新时，先将冻结的第十版独立验证包留在 `.local` 的单独路径，再用第十一版对应的程序生成同一独立安装标识的验证包。安装驱动核对旧包与第十一版的冻结哈希，在新测试目录完成导入、删除、原地更新、旧控制记录阻断、重开和卸载。[实装与冻结哈希](../evals/modules/OPS/evidence-progress/preview11-installed-upgrade/actual.json)

```powershell
node.exe evals/modules/OPS/windows-installer-native.cjs '.local/<新测试目录>' --local-preview --upgrade-from-preview10 '.local/<第十版独立验证包>.exe'
```

## Windows x64

候选包使用锁定的 Tauri CLI 和 NSIS，按当前用户安装，含 WebView2 引导程序和本机 Pi 运行组件。Pi 使用固定版本的 Node、`workers/agent` 入口及其锁定依赖。构建从 npm 本机缓存重新安装运行依赖，校验归档完整性与文件哈希。模型权重、资料及登录凭据均独立保存在各自位置。[候选配置](windows-candidate.json) · [Pi 版本与哈希](../specs/models/pi-runtime.json)

### 自带本机运行组件的候选包

自带组件版包含外部 Agent 检测和只读 Codex 使用的本地词表。组装使用项目缓存中已锁定的 llama.cpp b12320 和 Qwen GGUF，截取经过哈希核对的 GGUF 元数据并将张量数置零。安装运行时直接使用词表和 CPU 算子，保留原许可与派生来源。[llama.cpp 许可](https://raw.githubusercontent.com/ggml-org/llama.cpp/b12320/LICENSE) · [Qwen 词表来源及许可](https://huggingface.co/Qwen/Qwen3-4B-GGUF/blob/bc640142c66e1fdd12af0bd68f40445458f3869b/LICENSE)

提前用项目锁定的 Python 环境组装运行依赖。组装核对第三方分发包的 `RECORD`、文档导入清单和全部暂存文件的哈希，剔除第三方依赖内附的模型和模型样例。启用 `--worker-runtime` 生成安装包后，原生入口从安装目录的 `local-runtime` 加载解释器和工作组件。普通组装含解析和推理依赖，本机模型按冻结清单部署在 `local-runtime/data/models`。[运行依赖锁](windows-workers.json) · [本地模型组合](../specs/models/supported-combinations.json)

Windows 组装从项目微软工具链缓存中读取锁定的 x64 CRT VSIX 源包。组装核对包和四份 DLL 的哈希，将 DLL 放在 `local-runtime/python` 的解释器旁。当前源包位置、版本和各文件散列由运行依赖锁记录。[Microsoft C++ 运行时部署](https://learn.microsoft.com/en-us/cpp/windows/deployment-in-visual-cpp) · [Microsoft REDIST 清单](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution)

自带依赖版在 NSIS 安装结束时检查解释器和核心推理 DLL。缺少任一文件时，交互安装显示缺失路径，静默安装返回退出码 2。整包验收另外逐项核对安装后的文件哈希。[安装检查](windows-worker-runtime.nsh) · [Tauri 安装钩子](https://v2.tauri.app/zh-cn/distribute/windows-installer/#extending-the-installer)

```powershell
.venv/Scripts/python.exe -X utf8 tools/release/windows_worker_runtime.py .local/windows-workers
.venv/Scripts/python.exe -X utf8 tools/release/windows_bundle.py --worker-runtime .local/windows-workers --pi-runtime .local/windows-pi-current
```

隔离实装验证可用 `--local-test-models` 从本机部署复制五项冻结模型，并用 `--lab` 打包。组装再次检查模型清单、许可文件和每份权重。实验安装器采用独立产品标识。实装驱动在系统 PATH 下无参数启动，处理公开文档、音频和图片，建立本机语义索引并在重开后核对。使用前后逐文件核对，最后卸载。[原生实测](../evals/modules/OPS/evidence-progress/portable-workers/crt-lab-install.json)

```powershell
.venv/Scripts/python.exe -X utf8 tools/release/windows_worker_runtime.py .local/windows-workers-lab --local-test-models
.venv/Scripts/python.exe -X utf8 tools/release/windows_bundle.py --worker-runtime .local/windows-workers-lab --pi-runtime .local/windows-pi-current --lab
node.exe evals/modules/OPS/windows-installer-native.cjs .local/<新测试目录> --worker-runtime .local/windows-workers-lab --pi-runtime .local/windows-pi-current --codex-probe
```

配套运行库的覆盖安装复验使用已有的旧隔离模型包和新生成的同标识包。安装驱动核对已冻结的旧包哈希，在新测试资料库中导入两份公开文档，删除一份，再核对覆盖安装、旧控制账本阻断和当前资料库重开。[覆盖安装实测](../evals/modules/OPS/evidence-progress/portable-workers/crt-upgrade-replay.json)

```powershell
node.exe evals/modules/OPS/windows-installer-native.cjs .local/<新测试目录> --worker-runtime .local/windows-workers-lab --upgrade-from-portable .local/<旧隔离模型包>.exe
```

两份隔离安装包登记了不同产品版本且资料库结构兼容时，可加 `--verify-compatible-rollback`。驱动核对 Windows 实际版本登记，再验证回装旧包和重装新包后的资料、加密库身份及原删除回执。

工作站版使用 `--local-preview --upgrade-from-workstation .local/<旧工作站隔离安装包>.exe --verify-compatible-rollback`。相同流程在本机实装 0.1.0、0.1.1、0.1.0、0.1.1，核对四次登记与每次重开的资料。[工作站回装验收](../evals/modules/OPS/evidence-progress/versioned-rollback-1121/windows-workstation-installer-rollback.json)

### 干净 Windows 实装复验

在新建的 `MW-CLEAN-VM` 客机普通用户会话运行 `guest-validate.ps1 -Mode Fresh`。测试介质携带锁定安装包及其 `artifacts.json`、Pi 与工作组件文件清单、独立模型文件和公开样例。脚本使用系统 PowerShell、安装包自带的 Node 和实际 WebView2，通过原生文件选择器确认样例，测试本机解析、语音、OCR、索引、冷启动及卸载。`-Mode Upgrade` 使用独立资料库进行两版本回放。结果输出到客机串口和本地验证目录。[实装驱动](../evals/modules/OPS/windows-clean-guest/guest-validate.ps1) · [原生应用检查](../evals/modules/OPS/windows-clean-guest/guest-app.cjs) · [功能复验](../evals/modules/OPS/evidence-progress/clean-windows-1121/model-enabled-installation.json)

### 基础候选和包体审查

```powershell
.venv/Scripts/python.exe -X utf8 tools/build/run.py cargo build --offline --release -p memoweave-desktop
.venv/Scripts/python.exe -X utf8 tools/release/windows_bundle.py
```

已构建的调试程序可使用 `windows_bundle.py --debug` 生成单独的安装验证包。安装器输出位于相应构建目录的 `bundle/nsis`。首次构建将 Pi 暂存到 `.local/windows-pi-runtime`，重复构建核对已暂存的全部文件。更改锁定依赖后，用 `--pi-runtime` 指定新的暂存目录。正式签名通过独立发布流程进行。

在开发机上验证时加 `--lab`，使安装标识和卸载登记独立。驱动将相同编译产物安装进工作区内新的测试目录，以系统 PATH 和空启动参数启动，核对实装程序、Pi 文件、原生界面及能力状态，最后卸载。有可用的本机 Codex 登录时加 `--codex-probe`，通过设置连接检测及一条普通问答验证安装后的模型路由。[历史基础安装实测](../evals/modules/OPS/evidence-progress/windows-installer/native-debug.json)

```powershell
.venv/Scripts/python.exe -X utf8 tools/release/windows_bundle.py --debug --lab
node evals/modules/OPS/windows-installer-native.cjs .local/<新测试目录> --debug
```

发行候选的依赖清单使用 Cargo 针对 Windows x64 的锁定元数据、前端与 Pi 的 npm 运行时清单和实际 PE 可执行文件。审查工具核对 Cargo 缓存的源码包、npm 的锁定版本与完整性、实装文件及安装器的哈希、WebView2 引导和应用与 Node 的原生导入项。安装器和主程序的 PE 产品版本必须一致，依赖清单使用核对后的版本。单独配置的模型和工作组件按其实际分发清单验收。[Cargo 元数据格式](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html) · [CycloneDX 1.6](https://cyclonedx.org/docs/1.6/json/) · [发行清单](../specs/operations/release-manifest.json)

审查带本机工作组件的安装包时，同时传入用于组装的 `--worker-runtime` 暂存目录。清单纳入实际 CPython 和第三方分发包元数据、许可声明及运行时依赖。若同时使用 `--nsis-extractor`，实际解包文件也逐一与 Pi、本机组件和原生程序对账。

```powershell
.venv/Scripts/python.exe -X utf8 tools/build/run.py cargo metadata --locked --offline --format-version 1 --filter-platform x86_64-pc-windows-msvc |
  Set-Content -Encoding UTF8 .local/windows-cargo.json
npm --prefix apps/windows sbom --omit=dev --sbom-format=cyclonedx |
  Set-Content -Encoding UTF8 .local/windows-web.json
$runtimeCrates = Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cargo/registry/cache'
$peTool = (Get-ChildItem .tools/portable-toolchain/msvc/VC/Tools/MSVC/*/bin/Hostx64/x64/link.exe).FullName
.venv/Scripts/python.exe -X utf8 tools/release/audit_windows_candidate.py `
  --cargo-metadata .local/windows-cargo.json --cargo-registry-cache $runtimeCrates `
  --npm-bom .local/windows-web.json --program target/release/memoweave-desktop.exe `
  --installer 'target/release/bundle/nsis/织记_0.1.0_x64-setup.exe' `
  --webview-bootstrapper target/.tauri/MicrosoftEdgeWebview2Setup.exe `
  --pi-runtime .local/windows-pi-runtime `
  --pe-tool $peTool --out .local/windows-candidate-inventory
```

使用新的输出目录并加 `--nsis-extractor <7z.exe 的完整路径>`，可从标准安装器提取并核对实际文件。审查逐项比对程序、WebView2 引导程序和 Pi 清单的字节数与哈希，另登记 NSIS 插件文件。原生实装驱动的 `--build-dir <发行构建目录>` 可直接使用保留的程序和对应的实验安装器，标准候选仍使用自己的哈希及解包证据。

## Android

Android 使用项目固定的 Gradle 8.9、JDK 17 和 Build Tools 35.0.0。发行构建与 CycloneDX 1.6 的运行时清单在同一 Gradle 命令生成。清单仅解析 `releaseRuntimeClasspath`，遇到未解析依赖时构建失败。清单工具通过专用初始化脚本载入。[CycloneDX Gradle 插件 3.6.1](https://plugins.gradle.org/plugin/org.cyclonedx.bom/3.6.1)

```powershell
$init = (Resolve-Path -LiteralPath 'tools/release/android-sbom.gradle').Path
.venv/Scripts/python.exe -X utf8 tools/build/run.py .tools/gradle-8.9/bin/gradle.bat -p apps/android -I $init :app:cyclonedxDirectBom
.venv/Scripts/python.exe -X utf8 tools/release/audit_android_release.py `
  --apk apps/android/app/build/outputs/apk/release/app-release-unsigned.apk `
  --sbom apps/android/app/build/reports/cyclonedx-direct/bom.json `
  --gradle-cache .tools/gradle-cache/caches/modules-2/files-2.1 `
  --aapt .tools/android-sdk/build-tools/35.0.0/aapt.exe `
  --out .local/android-release-audit.json
```

审查读取 APK 实际声明的应用 ID、版本、最低与目标 SDK 和 ABI。Java/Kotlin 运行时构件使用 Maven 解析结果及 SHA-256 对账，包内每个原生库与其 AAR 内对应文件逐一对账。APK 资产另行核对固定 VAD 图、许可通知、同步 Schema 和测试数据隔离。生成结果记载 APK 与 SBOM 的确切哈希。[冻结证据](../evals/modules/OPS/evidence-progress/android-release-sbom/release-audit.json)

项目已有 Android API 35 系统镜像和基础 AVD 配置时，可用下列入口在独立新模拟器中临时签名、安装、实际启动应用、核查设备端 APK 哈希并卸载。实验使用端口 5558/5559，前置检查确认端口与设备标识未占用。[安装和卸载证据](../evals/modules/OPS/evidence-progress/android-release-sbom/clean-emulator-install.json)

```powershell
.venv/Scripts/python.exe -X utf8 tools/build/run.py .venv/Scripts/python.exe -X utf8 `
  evals/modules/OPS/android-release-emulator.py .local/android-release-emulator-run
```

Android 带资料升级复验在独立应用 `org.memoweave.app.upgradelab` 中运行。构建两个 release 版本后，驱动采用临时签名验证更新、不同签名拒绝、降级拒绝及 Keystore 录音回读。

```powershell
$upgradeLab = (Resolve-Path tools/release/android-upgrade-lab.gradle).Path
.venv/Scripts/python.exe -X utf8 tools/build/run.py .tools/gradle-8.9/bin/gradle.bat `
  -p apps/android --offline -I $upgradeLab -PmemoweaveUpgradeLabVersion=1 :app:assembleRelease
.venv/Scripts/python.exe -X utf8 tools/build/run.py .tools/gradle-8.9/bin/gradle.bat `
  -p apps/android --offline -I $upgradeLab -PmemoweaveUpgradeLabVersion=2 :app:assembleRelease :app:assembleReleaseAndroidTest
.venv/Scripts/python.exe -X utf8 tools/build/run.py .venv/Scripts/python.exe -X utf8 `
  evals/modules/OPS/android-release-emulator.py .local/android-upgrade-emulator-run --versioned-upgrade
```

真机专项使用 `-PmemoweaveDeviceLab=true` 构建「织记设备验证」。调试应用 ID 为 `org.memoweave.app.devicelab`，使用独立资料库。应用包及其测试包输出到 `apps/android/build/device-lab-app/outputs/apk`。普通调试与发行版继续使用 `org.memoweave.app`。

```powershell
.venv/Scripts/python.exe -X utf8 tools/build/run.py .tools/gradle-8.9/bin/gradle.bat `
  -p apps/android --offline -PmemoweaveDeviceLab=true :app:assembleDebug :app:assembleDebugAndroidTest
```

安装两份调试 APK 后，运行原生配对驱动。`--device-sha256` 为已核对的 Android `ro.serialno` 的 UTF-8 SHA-256，不含换行。驱动核对两个实装 APK 的哈希，使用选定的本机局域接口，走实际配对、保存回执、断开重连和解除配对。[真机证据](../evals/modules/SYN/evidence-progress/physical-lan-preflight/physical-install-preflight.json)

```powershell
node evals/modules/UIW/phone-sync-emulator-native.cjs .local/<新目录> <无线ADB地址> `
  --speech --lan-host <Windows局域网IPv4> --device-sha256 <真机身份哈希>
```
