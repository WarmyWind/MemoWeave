# UIW-001 正式桌面壳

V0.6 对话工作台目标见[本轮基线](../../docs/MVP后对话工作台实施基线.md)。已就绪时进入对话，保留时间线和图谱，设置与采集控制可直接操作。下文记录 UIW-001 及 1115 装配阶段的历史契约。

2026-11-16通知栏增量：左侧来源控制、右侧通知摘要/铃铛及非模态侧栏见[通知交互契约](notification-center.md)。展开时为工作区预留宽度，最小内容区960×640，百条明确UI契约与正式Root生产者分开验收。`UiContract`提示直接采用独立适配器的明确描述，不能作为生产故障回退。

正式前端为React/TypeScript/Vite，宿主Tauri 2.12.5，固定依赖与lockfile。V5墨蓝、雾蓝灰底色、两入口、居中日期、右下角四控件沿用；不复制V5硬编码日期、虚构业务库或模拟设备运行逻辑。

UIW只定义版本化视图/动作端口，`DesktopCore`由OPS装配真实Core。缺省`DisconnectedCore`明确返回未装配、全部来源未就绪；不能标为正在采集。浏览器仅在显式`?demo=1`显示有明显标识的演示适配器，原型数据不写入产品存储。UIW-001只交付壳、分发边界、路由与未就绪视图；分页/日历、真实对话、控制、来源抽屉分别由后续卡实现。

唯一宿主IPC为core_request。封闭serde枚举+deny_unknown_fields、schema_version、长度/ID/日期验证、main窗口+本地来源核对。自定义命令也通过AppManifest.commands加入Tauri ACL；仅main的本地capability授予，不给远程页面能力。CSP拒绝远程脚本/连接/框架，不注册shell/fs/http/SQL插件。生产app入口未来由OPS调用`run(Arc<dyn DesktopCore>)`，UIW不接触主库与密钥。

通知深链只接受`memoweave://event/<非零UUID>`，保留目标并向Core定位；找不到或Core未就绪明确显示，不能假造已定位。新实例参数可读，正在运行实例/安装器URL注册由OPS发行接线。

实现依据：[Tauri能力与自定义命令ACL](https://v2.tauri.app/security/capabilities/)、[Windows前置条件](https://v2.tauri.app/start/prerequisites/)、[CSP](https://v2.tauri.app/security/csp/)。2026-11-14读取官方说明。开发调试原点仅debug编译允许固定127.0.0.1:1420；release只允许内嵌资产原点。

2026-11-16当前入口说明：默认主程序已由OPS装配真实Local Root，以上Disconnected说明为初始壳阶段。新增`UiContract`仅由独立图谱example返回，必须显示醒目的界面测试标识，不作为生产故障回退或自动启用入口。节点键盘、读屏列表和两个独立验收输入见[图谱交互契约](graph-interaction.md)。
