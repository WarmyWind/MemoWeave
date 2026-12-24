"""Add modular cards for the user's explicit configured-model/Codex OAuth request."""
from pathlib import Path
import json
ROOT=Path(__file__).resolve().parents[2]
cards={
 'MDL':{'id':'MDL-007','title':'提供Codex登录与配置模型的原生端口','type':'build','wave':'W6','deps':['MDL-005','POL-002'],'work':['明确主Agent跟随用户配置的LLM/代理，本机以gpt-6.1-sol作为主流程基准；本地小模型只验证辅助能力或链路。','原生读取本机Codex登录和模型，仅返回无凭据的状态；会话与检测通过私有管道获得凭据，失效不回退。'],'checks':[['有效/缺失/过期/错误账号/超限登录文件','读取状态与初始化','状态准确；公共DTO、日志、命令行和模型正文无token；拒绝任意路径','原生正负例'],['已有Codex登录和gpt-6.1-sol配置','使用并检测','确实调用配置模型，配置可恢复；未启动模型正文推理的状态检测不发送工作资料','实际认证与冷启动'],['登录变化/配置变化/取消','重试或发送','旧上下文失效；无隐式本地模型或其他提供方回退','故障与配置绑定']],'outputs':['crates/model-gateway/','specs/models/','evals/modules/MDL/'],'status':'in_progress','estimate':'1–3人日','requirement':'OPT1115','priority':'P0'},
 'AGT':{'id':'AGT-007','title':'让Pi使用配置的API或Codex认证模型','type':'integration','wave':'W6','deps':['MDL-007','AGT-002','POL-002'],'work':['通过pi-ai接通Codex OAuth、OpenAI兼容API和Anthropic Messages；跟随明确配置的提供方与模型。','实际发送前核对会话和来源外发授权；保留工具批准、引用、取消与配置变化清除机制。'],'checks':[['本机Codex登录与gpt-6.1-sol','Pi普通问答、检索和版本选择','模型身份可核对；金额和来源按真值验证；本地小模型不作为主流程基准','实际模型与原生交互'],['未授权记忆/来源撤回/改模型','检索或继续回答','不释放未授权正文，旧上下文失效；不静默回退','外发与状态负例'],['API协议/错误认证/超时/工具批准','运行并取消','按配置选用pi-ai接口，错误明确，副作用仍由Core确认','协议检查与实际适配']],'outputs':['crates/agent-host/','workers/agent/','evals/modules/AGT/'],'status':'in_progress','estimate':'1–3人日','requirement':'OPT1115','priority':'P0'},
 'UIW':{'id':'UIW-016','title':'在设置中配置Pi的Codex登录模型','type':'build','wave':'W6','deps':['MDL-007','AGT-007','UIW-014'],'work':['设置提供使用本机Codex登录的入口，展示状态和实际模型，保持Pi为内置Agent。','区分模型配置、连接检测和相关长期记忆外发；普通API配置同样驱动会话。'],'checks':[['已有本机Codex登录','在设置中使用并检测','无需粘贴token；显示gpt-6.1-sol，真实Pi回答并展示实际引用','原生界面'],['缺失/过期登录、切换提供方、重启','配置与恢复','状态真实、凭据不回显；模型变化后清除旧会话并重新核对','界面负例与重启'],['配置模型但未允许相关背景','开始会话/检索','普通问答可用；相关记忆外发单独明确控制；采集和后台任务不被自动启用','原生权限交互']],'outputs':['apps/windows/src/','evals/modules/UIW/'],'status':'in_progress','estimate':'1–3人日','requirement':'OPT1115','priority':'P0'}
}
for module,card in cards.items():
 p=ROOT/f'docs/任务卡/_data/{module}.json';values=json.loads(p.read_text(encoding='utf8'))
 existing=next((v for v in values if v['id']==card['id']),None)
 if existing is not None:
  if existing!=card:raise SystemExit('Existing card differs; inspect before changing the plan.')
  continue
 values.append(card);p.write_text(json.dumps(values,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
gate_path=ROOT/'docs/任务卡/_data/gates.json'
gates=json.loads(gate_path.read_text(encoding='utf8'))
last=next(g for g in gates if g['id']=='G6')
for card in cards.values():
 owners=[g['id'] for g in gates if card['id'] in g['tasks']]
 if owners and owners!=['G6']:raise SystemExit('Unexpected existing gate membership.')
 if not owners:last['tasks'].append(card['id'])
gate_path.write_text(json.dumps(gates,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
print(json.dumps({'added':[c['id'] for c in cards.values()],'goal_scope':'all original remaining and all added cards; unchanged'}))
