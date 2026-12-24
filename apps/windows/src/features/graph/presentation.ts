import type {GraphNode,MemoryGraph} from '../../bridge';

export const graphKinds:Record<string,string>={project:'项目',person:'人物',topic:'主题',decision:'决策',note:'笔记',event:'事件',observation:'观察',fact:'记忆',task:'任务',document:'文档',audio:'录音',transcript:'转录',image:'图片',source:'资料'};
export function graphAvailability(value:string):string{
 return ({unconfirmed:'待核对',user_confirmed:'已核对',conflict:'冲突待核对',original_available:'原件可用',keyframe_and_summary:'文字与关键帧（含画面摘要）',keyframe_available:'文字与关键帧',text_only:'仅保留文字',available:'可读取'} as Record<string,string>)[value]||'按当前依据核对';
}
const relations:Record<string,string>={
 speaker:'发言',mentioned_in:'提及',mentions:'提及',mention:'提及',assigned_by:'交办人',assigned_to:'承接人',co_participant:'共同参与',
 participant:'参与',participates_in:'参与',owner:'负责',owned_by:'负责人',custom:'关联',
 project:'属于项目',belongs_to:'归属项目',part_of:'隶属于',meeting_of:'项目会议',reference_for:'参考资料',archived_under:'归档于',
 depends_on:'依赖',blocks:'阻塞',blocked_by:'受阻于',decision:'决策',decided_in:'决策于',discussed_in:'讨论于',
 task:'任务关联',subtask_of:'子任务',subject:'主题关联',about:'关于',evidence:'来源于',
 observed_in:'原始观察',candidate_fact:'事实候选',confirmed_fact:'已确认事实',historical_fact:'历史事实',version_candidate:'版本候选',
 related:'关联',related_to:'关联',related_work:'关联工作',shared_evidence:'共同依据',
 work_requirement:'需求关联',work_action:'动作关联',work_product:'产物关联',work_feedback:'反馈关联',work_change:'变更关联',
 produces:'产出',involves:'涉及',created_by:'创建',authored_by:'撰写',
 supersedes:'替代',contradicts:'冲突',child_of:'子项',parent_of:'包含',member_of:'成员',
 works_at:'就职于',manages:'管理',reports_to:'汇报给',collaborates_with:'协作',
};
export function graphRelation(value:string):string{
 const raw=(value||'').trim();
 if(!raw)return '关联';
 const key=raw.toLowerCase().replace(/[\s-]+/g,'_');
 return relations[raw]||relations[key]||raw;
}
const workRelations=new Set(['related_work','work_requirement','work_action','work_product','work_feedback','work_change']);
export function isWorkGraphRelation(value:string):boolean{return workRelations.has(value)}

export function isPendingGraphEdge(edge:MemoryGraph['edges'][number]):boolean{
 return edge.status==='candidate_scope'||edge.relation==='candidate_fact'||edge.relation==='version_candidate';
}

export function isPendingGraphNode(node:GraphNode):boolean{
 return node.kind==='fact'&&node.availability!=='user_confirmed';
}
