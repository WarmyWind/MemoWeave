# 本地构建

当前用户已授权为P0 MVP安装必要本地工具与模型。`doctor.py`始终只读；`bootstrap.ps1`是显式安装入口，安装文件放在被忽略的`.tools/`，不修改其他项目配置。

```powershell
python tools/build/doctor.py --json
powershell -NoProfile -ExecutionPolicy Bypass -File tools/build/bootstrap.ps1 -Component rust
powershell -NoProfile -ExecutionPolicy Bypass -File tools/build/bootstrap.ps1 -Component msvc
```

Rust固定1.99.1（官方2026-10-15 stable manifest），不改变全局默认工具链。Windows目标需要MSVC/SDK；Android使用独立JDK17和本项目SDK，不依赖系统旧Java8。桌面/Android具体构建入口随对应模块实施落地。

若系统级 MSVC 安装不可用，可显式运行 `python tools/build/portable-msvc.py`。该入口固定 [mmozeiko 提取脚本](https://gist.github.com/mmozeiko/7f3162ec2988e81e56d5c4e22cde9977) 的 revision 与 SHA-256，再下载/验证微软官方 payload；清理只能发生在项目 `.tools/portable-toolchain` 内。MSVC 14.44 / SDK 26100 不依赖机器注册表。OpenSSL 构建另需 `python tools/build/extra-assets.py perl` 部署已核对 SHA-256 的便携 Perl。

```powershell
.venv/Scripts/python.exe tools/build/run.py cargo build --locked --workspace
.venv/Scripts/python.exe tools/build/verify.py
.venv/Scripts/python.exe evals/contracts/all.py
.venv/Scripts/python.exe tools/contracts/check_boundaries.py --check-registry-source
```

`run.py` 只为子进程设置项目工具路径和当前 Windows 已配置代理，不改变全局配置。`--log <文件>` 将实际 stdout/stderr 保存为 UTF-8 并保留退出码。Android SDK 显式部署见 `android-sdk.py`；Gradle 8.9 见 `gradle.py`。`emulator.py` 启动本项目 AVD，禁用主机麦克风和摄像头；真实手机接入后另行验收硬件。

普通检查不读取Codex凭据；Codex只通过正式本地接口使用现有配置。其本地进程可能调用已有配置的远端推理，其他模型仅用本地提供方。公开资料仿真与真实设备能力分开验证。
