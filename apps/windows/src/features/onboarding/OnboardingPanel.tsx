import {useLayoutEffect,useRef,useState} from 'react';
import {Bell,Clock,FileText,Lock,MessageSquare,Paperclip,Share2,ShieldCheck} from 'lucide-react';
import {ExternalAgentsPane} from '../settings/ExternalAgentsPane';
import {LlmSettingsPane} from '../settings/LlmSettingsPane';
import {MemorySettingsPane} from '../settings/MemorySettingsPane';
import {ModelMemorySettings} from '../settings/ModelMemorySettings';
import {ImportTray} from '../import/ImportTray';
import {useOnboarding} from './useOnboarding';
import './onboarding.css';

const titles=['配置模型','添加基础资料','认识工作界面','掌握必要操作'];
type Guide=ReturnType<typeof useOnboarding>;

export function OnboardingPanel({guide,connected,memoryEnabled,refreshRevision,onChanged,onModelChanged,onNavigate,onStartFolderImport,onCompleted,initialModelTab='external'}:{
 guide:Guide;
 connected:boolean;
 memoryEnabled:boolean;
 refreshRevision:number;
 onChanged:()=>Promise<void>;
 onModelChanged:()=>void;
 onNavigate:(page:'timeline'|'chat'|'graph'|'settings')=>void;
 onStartFolderImport?:()=>void;
 onCompleted?:()=>void;
 initialModelTab?:'external'|'builtin';
}){
 const progress=guide.progress,step=progress?.step??null;
 const [modelTab,setModelTab]=useState<'external'|'builtin'>(initialModelTab);
 const scrollHost=useRef<HTMLDivElement>(null),heading=useRef<HTMLHeadingElement>(null);
 useLayoutEffect(()=>{if(scrollHost.current)scrollHost.current.scrollTop=0;heading.current?.focus({preventScroll:true})},[step]);

 return <section className="onboarding-shell" aria-label="首次使用引导">
  <div className="onboarding-scroll" ref={scrollHost}>
   <div className="onboarding">
    {step===null?<div className="onboarding-welcome" data-testid="onboarding-welcome-card">
     <div className="onboarding-welcome-head">
      <div className="onboarding-emblem" aria-hidden="true">
       <svg viewBox="0 0 32 32" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round"><path d="m7 4 20 20M4 9l19 19M4 18l10 10M18 4l10 10M25 4 5 24M28 9 9 28M28 18 18 28M14 4 4 14"/></svg>
      </div>
      <div>
       <span className="eyebrow">欢迎使用织记</span>
       <h2>把每天的语音、窗口与文档，编织成可追溯的工作记忆</h2>
      </div>
     </div>
     <p className="onboarding-welcome-lead">用四个简短步骤完成模型连接、本地记忆开启与日常操作熟悉；每项权限都由你按需决定，可随时跳过或在设置中重新查看。</p>
     <div className="onboarding-pillars" aria-label="核心特性">
      <div className="onboarding-pillar">
       <span className="onboarding-pillar-icon"><Lock size={15} strokeWidth={1.85} aria-hidden="true"/></span>
       <div>
        <strong>本地隐私优先</strong>
        <small>全部工作记录加密保存在你的电脑本机，默认不自动上传。</small>
       </div>
      </div>
      <div className="onboarding-pillar">
       <span className="onboarding-pillar-icon"><Clock size={15} strokeWidth={1.85} aria-hidden="true"/></span>
       <div>
        <strong>多源脉络自动沉淀</strong>
        <small>离线语音转录、工作窗口观察与本地文件夹导入按真实业务日期归档。</small>
       </div>
      </div>
      <div className="onboarding-pillar">
       <span className="onboarding-pillar-icon"><Share2 size={15} strokeWidth={1.85} aria-hidden="true"/></span>
       <div>
        <strong>知识图谱与有据问答</strong>
        <small>串联项目、人物与关键决策，每条回答均可回溯到原始出处。</small>
       </div>
      </div>
     </div>
     <p className="onboarding-welcome-note"><ShieldCheck size={14} strokeWidth={1.9} aria-hidden="true"/><span>浏览引导不会自动开启麦克风、窗口观察或上传任何文件。</span></p>
     <div className="onboarding-actions">
      <button type="button" className="btn-primary" disabled={guide.busy} onClick={()=>void guide.start()}>开始 4 步引导</button>
      <button type="button" className="btn-secondary" disabled={guide.busy} onClick={async()=>{await guide.skipAll();onCompleted?.()}}>先跳过，直接进入工作台</button>
     </div>
    </div>:<>
     <nav className="onboarding-steps" aria-label="引导步骤">{titles.map((title,i)=><button type="button" key={title} aria-current={step===i?'step':undefined} disabled={guide.busy} onClick={()=>void guide.visit(i as 0|1|2|3)}>
      <span className="onboarding-step-title"><span className="onboarding-step-num">{i+1}</span>{title}</span>
      <small>{progress?.steps[i]==='read'?'已浏览':progress?.steps[i]==='skipped'?'已跳过':'待浏览'}</small>
     </button>)}</nav>
     <div className="onboarding-body">
      <p className="muted">第 {step+1} 步，共 4 步 · 各项能力以你实际保存的配置为准</p>
      <h2 ref={heading} tabIndex={-1}>{titles[step]}</h2>
      {step===0?<>
       <p>可直接复用本机已登录的外部代理订阅（Codex、Antigravity CLI、Pi CLI、Hermes），或配置内置模型 API Key；不配置模型也完全可以使用本机采集与检索。</p>
       <div className="onboarding-local-hint">
        <p>即使暂不连接大模型，本地采集、时间线、记忆图谱与 <strong>Ctrl+K</strong> 极速检索均可离线使用。</p>
        <button type="button" className="btn-secondary" disabled={guide.busy} onClick={()=>void guide.advance('skipped')}>暂不配模型，先体验本地工作记忆</button>
       </div>
       <div className="onboarding-model-switcher" role="tablist" aria-label="选择模型接入方式" data-testid="onboarding-model-switcher">
        <button
         type="button"
         role="tab"
         aria-selected={modelTab==='external'}
         className={`onboarding-model-tab${modelTab==='external'?' is-active':''}`}
         onClick={()=>setModelTab('external')}
        >
         <strong>外部代理（推荐 · 复用本机订阅）</strong>
         <small>检测并启用本机 Codex、Antigravity CLI、Pi CLI 或 Hermes</small>
        </button>
        <button
         type="button"
         role="tab"
         aria-selected={modelTab==='builtin'}
         className={`onboarding-model-tab${modelTab==='builtin'?' is-active':''}`}
         onClick={()=>setModelTab('builtin')}
        >
         <strong>内置模型 / API Key</strong>
         <small>直连官方模型提供方（OAuth / API Key / 本机服务）</small>
        </button>
       </div>
       {modelTab==='external'?(
        <ExternalAgentsPane
         connected={connected}
         revision={refreshRevision}
         onChanged={onChanged}
         controlledMode="external"
         hideModeSwitcher
         showAgentSettingsAlways
        />
       ):(
        <LlmSettingsPane connected={connected} onChanged={onModelChanged}/>
       )}
      </>:step===1?<>
       <p>开启本机工作记忆后，可以长期保存并组织你导入的文档与采集记录。</p>
       <MemorySettingsPane connected={connected} refreshRevision={refreshRevision} onChanged={onChanged}/>
       <ModelMemorySettings connected={connected} memoryEnabled={memoryEnabled} refreshRevision={refreshRevision}
        context="onboarding" onChanged={async()=>{onModelChanged();await onChanged()}} onOpenModel={()=>void guide.visit(0)}/>
       <ImportTray connected={connected} refreshRevision={refreshRevision} onChanged={onChanged} onStartFolderImport={onStartFolderImport}/>
      </>:step===2?<>
       <p>织记围绕三个核心视图组织你的日常工作，点击下方卡片可随时跳转体验：</p>
       <div className="onboarding-feature-grid">
        <button type="button" className="onboarding-feature-card" onClick={()=>onNavigate('chat')}>
         <span className="onboarding-feature-icon"><MessageSquare size={18} strokeWidth={1.75} aria-hidden="true"/></span>
         <strong>对话工作台</strong>
         <span>基于本机记忆提问、核对待办或生成可追溯来源的工作汇报草稿。</span>
        </button>
        <button type="button" className="onboarding-feature-card" onClick={()=>onNavigate('timeline')}>
         <span className="onboarding-feature-icon"><Clock size={18} strokeWidth={1.75} aria-hidden="true"/></span>
         <strong>工作时间线</strong>
         <span>按日期回溯语音转录、窗口观察与导入资料，逐条核对原话与来源。</span>
        </button>
        <button type="button" className="onboarding-feature-card" onClick={()=>onNavigate('graph')}>
         <span className="onboarding-feature-icon"><Share2 size={18} strokeWidth={1.75} aria-hidden="true"/></span>
         <strong>记忆图谱</strong>
         <span>直观查看项目、人物与事件之间的关联脉络，管理人物档案与依据。</span>
        </button>
       </div>
       <p className="muted" style={{marginTop:14}}>随时可在「设置 → 个人与偏好 → 外观与字号」中重新打开本引导。</p>
      </>:<>
       <p>掌握以下四项控制方式，让你在使用织记时始终心里有数：</p>
       <div className="onboarding-tips-grid">
        <div className="onboarding-tip-card">
         <span className="onboarding-feature-icon"><ShieldCheck size={17} strokeWidth={1.75} aria-hidden="true"/></span>
         <div><strong>逐次确认执行权限</strong><p>新会话默认写入文件或执行命令前先展示预览；也可按需切换为完全访问或仅只读问答。</p></div>
        </div>
        <div className="onboarding-tip-card">
         <span className="onboarding-feature-icon"><Paperclip size={17} strokeWidth={1.75} aria-hidden="true"/></span>
         <div><strong>来源溯源与即时附件</strong><p>每条回答都可展开“来源”核对原文，或在输入栏点击回形针为本轮对话临时补充文件。</p></div>
        </div>
        <div className="onboarding-tip-card">
         <span className="onboarding-feature-icon"><Bell size={17} strokeWidth={1.75} aria-hidden="true"/></span>
         <div><strong>左下角采集控制与通知</strong><p>状态胶囊可一键暂停或急停全部采集，铃铛面板实时呈现后台整理进度与待办提醒。</p></div>
        </div>
        <div className="onboarding-tip-card">
         <span className="onboarding-feature-icon"><Lock size={17} strokeWidth={1.75} aria-hidden="true"/></span>
         <div><strong>分项独立授权</strong><p>麦克风、工作窗口、手机同步与模型访问彼此独立，全部工作数据在本机加密存储。</p></div>
        </div>
       </div>
       <div style={{marginTop:16}}>
        <button type="button" className="btn-secondary" onClick={()=>onNavigate('settings')}><FileText size={14} strokeWidth={1.75} aria-hidden="true"/><span>前往来源与权限设置</span></button>
       </div>
      </>}
     </div>
     {guide.error&&<p className="onboarding-error" role="status">{guide.error}</p>}
    </>}
   </div>
  </div>
  {step!==null&&<div className="onboarding-footer-wrap">
   <div className="onboarding-footer">
    <div className="onboarding-footer-left">
     <button type="button" className="btn-secondary" disabled={guide.busy} onClick={()=>void guide.visit(step===0?null:(step-1) as 0|1|2)}>上一步</button>
     <button type="button" className="btn-ghost" disabled={guide.busy} onClick={async()=>{await guide.advance('skipped');if(step===3)onCompleted?.()}}>跳过这一步</button>
     <button type="button" className="btn-ghost" disabled={guide.busy} onClick={async()=>{await guide.skipAll();onCompleted?.()}}>结束引导</button>
    </div>
    <button type="button" className="btn-primary" disabled={guide.busy} onClick={async()=>{await guide.advance('read');if(step===3)onCompleted?.()}}>{step===3?'开始使用':'下一步'}</button>
   </div>
  </div>}
 </section>;
}

export function OnboardingResume({guide,onOpen}:{guide:Guide;onOpen:()=>void}){
 const p=guide.progress;
 const read=p?.steps.filter(s=>s==='read').length??0;
 const skipped=p?.steps.filter(s=>s==='skipped').length??0;
 const done=(read+skipped)>=4;
 return <section className="memory-settings onboarding-resume"><div className="settings-card-head"><div><h2>使用引导</h2><p>{done?'已完成全部 4 步使用引导，可随时重新查看；已有模型与资料配置不受影响。':`已浏览 ${read} 步，已跳过 ${skipped} 步（共 4 步）。可随时继续，已保存配置不会重置。`}</p></div><button type="button" className="btn-secondary" disabled={guide.busy||!p} onClick={onOpen}>{done?'重新查看引导':'继续使用引导'}</button></div>{guide.error&&<p role="status" className="muted">{guide.error}</p>}</section>;
}
