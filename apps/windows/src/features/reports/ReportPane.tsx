import {useEffect, useId, useRef, useState} from 'react';
import {Archive, ArchiveRestore, Download, FileText, MessageSquarePlus, RefreshCw, Trash2} from 'lucide-react';
import {toast} from 'sonner';
import {archiveWorkReport, deleteWorkReport, request} from '../../bridge';
import {subscribeStateChange} from '../../lib/useEventSync';
import type {ReportAction, ReportBlock, ReportCatalogue, ReportPeriod, ReportReader, ReportStatus} from './contracts';
import './reports.css';

const states: Record<ReportStatus, string> = {
  verified_from_basis: '与底稿一致',
  needs_recheck: '待重核',
  source_withdrawn: '来源已撤回',
};

function localDate(value: string, timeZone: string, includeTime = false) {
  return new Intl.DateTimeFormat('zh-CN', {
    timeZone, year: 'numeric', month: 'short', day: 'numeric',
    ...(includeTime ? {hour: '2-digit', minute: '2-digit'} : {}),
  }).format(new Date(value));
}

function periodLabel(period: ReportPeriod) {
  const lastDay = new Date(Date.parse(period.end.utc) - 1).toISOString();
  const zone = period.start.original_timezone;
  const first = localDate(period.start.utc, zone);
  const last = localDate(lastDay, zone);
  return first === last ? first : `${first} – ${last}`;
}

function Block({block}: {block: ReportBlock}) {
  switch (block.kind) {
    case 'heading': return block.level <= 2 ? <h3>{block.text}</h3> : <h4>{block.text}</h4>;
    case 'paragraph': return <p>{block.text}</p>;
    case 'list': return <ul>{block.items.map((item, index) => <li key={index}>{item}</li>)}</ul>;
    case 'table': return <div className="report-table"><table><thead><tr>{block.headers.map((head, index) => <th key={index} scope="col">{head}</th>)}</tr></thead>
      <tbody>{block.rows.map((row, index) => <tr key={index}>{row.map((value, column) => <td key={column}>{value}</td>)}</tr>)}</tbody></table></div>;
  }
}

export function ReportPane({
  connected,
  restrictionRevision,
  refreshRevision = 0,
  onEvent,
  initialReport = null,
  onConversation,
}: {
  connected: boolean;
  restrictionRevision: number;
  refreshRevision?: number;
  onEvent: (id: string) => void;
  initialReport?: string | null;
  onConversation: () => void;
}) {
  const [catalogue, setCatalogue] = useState<ReportCatalogue | null>(null);
  const [selected, setSelected] = useState<string | null>(initialReport);
  const [report, setReport] = useState<ReportReader | null>(null);
  const [edit, setEdit] = useState<{block: number; text: string; revision: string} | null>(null);
  const [source, setSource] = useState<string | null>(null);
  const [basisToApply, setBasisToApply] = useState<NonNullable<ReportReader['newer_basis']> | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState('');
  const [readProblem, setReadProblem] = useState('');
  const [output, setOutput] = useState('');
  const [archiveTab, setArchiveTab] = useState<'active' | 'archived' | 'all'>('active');
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const commands = useRef(false);
  const requestVersion = useRef(0);
  const editorId = useId();
  const selectedReport = report?.body.entity_id === selected ? report : null;
  const currentSource = selectedReport?.sources.find(item => item.id === source);

  useEffect(() => {
    if (initialReport) setSelected(initialReport);
  }, [initialReport]);

  useEffect(() => {
    requestVersion.current++;
    setCatalogue(null);
    setReport(null);
    setEdit(null);
    setSource(null);
    setBasisToApply(null);
    setOutput('');
  }, [restrictionRevision]);

  useEffect(() => {
    if (!connected) {
      requestVersion.current++;
      setCatalogue(null);
      setReport(null);
      setEdit(null);
      setSource(null);
      setBasisToApply(null);
      setOutput('');
      setSelected(null);
      return;
    }
    let active = true;
    request({kind: 'list_work_reports', after: null}).then(view => {
      if (active && view.kind === 'work_reports') {
        setCatalogue(view);
        setProblem('');
        setSelected(prev => {
          if (prev && view.reports.some(row => row.id === prev)) return prev;
          if (initialReport && view.reports.some(row => row.id === initialReport)) return initialReport;
          return view.reports[0]?.id ?? null;
        });
      }
    }).catch(error => { if (active) setProblem(error.message); });
    return () => { active = false; };
  }, [connected, restrictionRevision, refreshRevision, initialReport]);

  useEffect(() => {
    if (!connected || !selected) return;
    const reportId = selected;
    let active = true;
    let reading = false;
    async function read() {
      if (reading || commands.current) return;
      reading = true;
      const version = requestVersion.current;
      try {
        const view = await request({kind: 'read_work_report', report: reportId});
        if (!active || version !== requestVersion.current) return;
        if (view.kind === 'work_report') {
          setReport(view.report);
          setReadProblem('');
        }
      } catch (error) {
        if (active && version === requestVersion.current) {
          setReport(null);
          setSource(null);
          setBasisToApply(null);
          setEdit(null);
          setOutput('');
          setReadProblem(error instanceof Error ? error.message : '当前汇报暂不可读取。');
        }
      } finally { reading = false; }
    }
    void read();
    const unsub = subscribeStateChange(['data'], () => { void read(); });
    const timer = window.setInterval(() => { if (!document.hidden) void read(); }, 10000);
    return () => { active = false; window.clearInterval(timer); unsub(); };
  }, [connected, selected, restrictionRevision, refreshRevision]);

  function select(id: string) {
    if (selected === id) return;
    requestVersion.current++;
    setSelected(id);
    setReport(null);
    setSource(null);
    setBasisToApply(null);
    setReadProblem('');
    setOutput('');
    setEdit(null);
    setConfirmDeleteId(null);
  }

  async function handleArchive(id: string, nextArchived: boolean) {
    if (busy) return;
    setBusy(true);
    setProblem('');
    try {
      await archiveWorkReport(id, nextArchived);
      toast.success(nextArchived ? '汇报已归档' : '汇报已取消归档');
      const list = await request({kind: 'list_work_reports', after: null});
      if (list.kind === 'work_reports') setCatalogue(list);
    } catch (error) {
      setProblem(error instanceof Error ? error.message : '归档汇报失败。');
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(id: string) {
    if (busy) return;
    setBusy(true);
    setProblem('');
    try {
      await deleteWorkReport(id);
      toast.success('已删除该份工作汇报');
      setConfirmDeleteId(null);
      const list = await request({kind: 'list_work_reports', after: null});
      if (list.kind === 'work_reports') {
        setCatalogue(list);
        setSelected(list.reports.find(r => !r.archived)?.id ?? list.reports[0]?.id ?? null);
        setReport(null);
      }
    } catch (error) {
      setProblem(error instanceof Error ? error.message : '删除汇报失败。');
    } finally {
      setBusy(false);
    }
  }

  async function run(action: ReportAction, closeEdit = false) {
    if (commands.current) return;
    commands.current = true;
    const version = ++requestVersion.current;
    setBusy(true);
    setProblem('');
    setOutput('');
    try {
      const view = await request(action);
      if (version !== requestVersion.current) return;
      if (view.kind === 'work_reports') {
        if (action.kind === 'list_work_reports' && action.after) {
          setCatalogue(old => ({...view, reports: [...(old?.reports ?? []), ...view.reports]}));
        } else {
          setCatalogue(view);
          setSelected(prev => (prev && view.reports.some(r => r.id === prev) ? prev : view.reports[0]?.id ?? null));
        }
      } else if (view.kind === 'work_report' || view.kind === 'work_report_exported') {
        if (selected !== view.report.body.entity_id) {
          setSelected(view.report.body.entity_id);
          setSource(null);
        }
        setReport(view.report);
        setReadProblem('');
        if (view.kind === 'work_report_exported') setOutput(`文件已核验导出 · ${view.filename}`);
        if (closeEdit) setEdit(null);
        if (action.kind === 'apply_report_basis' || action.kind === 'refresh_report_basis') setBasisToApply(null);
        const list = await request({kind: 'list_work_reports', after: null});
        if (version === requestVersion.current && list.kind === 'work_reports') setCatalogue(list);
      }
    } catch (error) {
      if (version === requestVersion.current) setProblem(error instanceof Error ? error.message : '操作暂未完成。');
    } finally {
      commands.current = false;
      setBusy(false);
    }
  }

  if (!connected) {
    return (
      <section className="report-pane-empty-shell" aria-label="汇报产物">
        <div className="reading-empty">
          <div className="reading-empty-icon"><FileText size={20} strokeWidth={1.65} aria-hidden="true"/></div>
          <h2>工作汇报需要开启工作记忆</h2>
          <p>在「设置 → 记忆与资料 → 工作记忆与备份清理」开启本机工作记忆后，即可在对话中生成可溯源的工作汇报草稿。</p>
        </div>
      </section>
    );
  }

  const isEmptyCatalogue = catalogue !== null && catalogue.reports.length === 0 && !catalogue.next;

  if (isEmptyCatalogue && !selected) {
    return (
      <section className="report-pane-empty-shell" aria-label="汇报产物">
        {problem && <p role="alert" className="error" style={{maxWidth: 460, margin: '0 auto 12px'}}>{problem}</p>}
        <div className="reading-empty">
          <div className="reading-empty-icon"><FileText size={20} strokeWidth={1.65} aria-hidden="true"/></div>
          <h2>暂无已保存的工作汇报</h2>
          <p>在对话中发起「帮我做一份本周的工作汇报」即可基于已核对记录生成可溯源草稿，并支持导出 Markdown 或 Word。</p>
          <div className="reading-empty-actions">
            <button type="button" className="report-cta-primary" onClick={onConversation}>
              <MessageSquarePlus size={14} strokeWidth={1.8} aria-hidden="true"/>
              <span>前往对话制作汇报</span>
            </button>
          </div>
        </div>
      </section>
    );
  }

  // Group trailing "记录缺口与待确认事项" heading + list into a distinct callout card
  const blocks = selectedReport?.blocks ?? [];
  const gapHeadingIndex = blocks.findIndex(
    block => block.kind === 'heading' && block.text.includes('记录缺口与待确认事项'),
  );
  const mainBlocks = gapHeadingIndex >= 0 ? blocks.slice(0, gapHeadingIndex) : blocks;
  const gapBlocks = gapHeadingIndex >= 0 ? blocks.slice(gapHeadingIndex) : [];

  const allRows = catalogue?.reports ?? [];
  const activeCount = allRows.filter(r => !r.archived).length;
  const archivedCount = allRows.filter(r => r.archived).length;
  const visibleRows = allRows.filter(r => (archiveTab === 'all' ? true : archiveTab === 'archived' ? Boolean(r.archived) : !r.archived));
  const selectedRowMeta = allRows.find(r => r.id === selected);

  return (
    <section className="report-pane" aria-label="汇报产物与底稿">
      <aside className="report-catalogue" aria-label="汇报列表">
        <div className="report-catalogue-head">
          <span className="report-catalogue-count">已保存汇报 · {visibleRows.length} 份</span>
          <button type="button" className="report-primary report-new-btn" onClick={onConversation}>
            <MessageSquarePlus size={13} strokeWidth={1.8} aria-hidden="true"/>
            <span>制作新汇报</span>
          </button>
        </div>
        {(archivedCount > 0 || archiveTab !== 'active') && (
          <div className="report-archive-tabs" role="group" aria-label="汇报归档筛选">
            <button type="button" aria-pressed={archiveTab === 'active'} onClick={() => setArchiveTab('active')}>活跃 ({activeCount})</button>
            <button type="button" aria-pressed={archiveTab === 'archived'} onClick={() => setArchiveTab('archived')}>已归档 ({archivedCount})</button>
            <button type="button" aria-pressed={archiveTab === 'all'} onClick={() => setArchiveTab('all')}>全部</button>
          </div>
        )}
        <div className="report-catalogue-list">
          {visibleRows.map(row => (
            <button
              type="button"
              key={row.id}
              className={`report-row${row.archived ? ' is-archived' : ''}`}
              aria-current={selected === row.id ? 'true' : undefined}
              disabled={busy}
              onClick={() => select(row.id)}
            >
              <div className="report-row-top">
                <strong>{row.project ?? row.title}</strong>
                {row.archived && <span className="report-archived-chip">已归档</span>}
              </div>
              {row.period && <span className="report-row-period">{periodLabel(row.period)}</span>}
              <span className="report-row-meta">第 {row.revision} 版 · {states[row.status]}</span>
            </button>
          ))}
          {catalogue?.next && (
            <button type="button" className="report-load-more" disabled={busy} onClick={() => void run({kind: 'list_work_reports', after: catalogue.next})}>
              读取更多汇报
            </button>
          )}
          {visibleRows.length === 0 && !catalogue?.next && <p className="muted">当前视图暂无汇报。</p>}
        </div>
      </aside>
      <div className="report-reader">
        {busy && <p role="status" className="muted" style={{marginBottom: 10}}>正在处理汇报…</p>}
        {output && <p role="status" className="report-result">{output}</p>}
        {problem && <p role="alert" className="error">{problem}</p>}
        {readProblem && <p role="alert" className="error">{readProblem}</p>}
        {!selected && (
          <div className="reading-empty report-reader-empty">
            <div className="reading-empty-icon"><FileText size={20} strokeWidth={1.65} aria-hidden="true"/></div>
            <h2>选择一份已保存的汇报</h2>
            <p>在左侧列表选择任意汇报草稿查看正文、核对依据来源或导出文档。</p>
          </div>
        )}
        {selected && !selectedReport && !readProblem && <p role="status" className="muted">正在读取汇报…</p>}
        {selectedReport && (
          <article data-report-revision={selectedReport.body.number}>
            <header className="report-header">
              <div className="report-title-row">
                <h2>{selectedReport.title}</h2>
                <span className="settings-pill" data-tone={selectedReport.status === 'verified_from_basis' ? 'positive' : 'warning'}>
                  {states[selectedReport.status]} · 第 {selectedReport.body.number} 版{selectedReport.edited ? ' · 已手工编辑' : ''}
                </span>
              </div>
              {selectedReport.coverage && (
                <dl className="report-coverage">
                  <div><dt>汇报期间</dt><dd>{periodLabel(selectedReport.coverage.period)}</dd></div>
                  {selectedReport.coverage.project && <div><dt>关联项目</dt><dd>{selectedReport.coverage.project}</dd></div>}
                  <div><dt>统计截点</dt><dd>{localDate(selectedReport.coverage.knowledge_as_of.utc, selectedReport.coverage.timezone, true)} · {selectedReport.coverage.timezone}</dd></div>
                  <div><dt>可核对覆盖</dt><dd>已核对 {selectedReport.coverage.candidate_count} 条（其中发生时间待确认 {selectedReport.coverage.unknown_occurrence_count} 条）</dd></div>
                </dl>
              )}
              <div className="report-toolbar">
                {selectedReport.coverage && (
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={busy}
                    onClick={() => void run({kind: 'refresh_report_basis', report: selectedReport.body.entity_id, expected_policy: selectedReport.policy_revision})}
                  >
                    <RefreshCw size={13} strokeWidth={1.8} aria-hidden="true"/>
                    <span>重新生成底稿</span>
                  </button>
                )}
                {selectedReport.status !== 'source_withdrawn' && selectedReport.markdown_revision !== selectedReport.body.number && (
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={busy}
                    onClick={() => void run({kind: 'export_work_report', body: selectedReport.body, format: 'markdown', expected_policy: selectedReport.policy_revision})}
                  >
                    <Download size={13} strokeWidth={1.8} aria-hidden="true"/>
                    <span>导出 Markdown</span>
                  </button>
                )}
                {selectedReport.status !== 'source_withdrawn' && selectedReport.docx_revision !== selectedReport.body.number && (
                  <button
                    type="button"
                    className="btn-secondary"
                    disabled={busy}
                    onClick={() => void run({kind: 'export_work_report', body: selectedReport.body, format: 'docx', expected_policy: selectedReport.policy_revision})}
                  >
                    <Download size={13} strokeWidth={1.8} aria-hidden="true"/>
                    <span>导出 Word</span>
                  </button>
                )}
                <button
                  type="button"
                  className="btn-secondary"
                  disabled={busy}
                  onClick={() => void handleArchive(selectedReport.body.entity_id, !selectedRowMeta?.archived)}
                >
                  {selectedRowMeta?.archived ? <ArchiveRestore size={13} strokeWidth={1.8} aria-hidden="true"/> : <Archive size={13} strokeWidth={1.8} aria-hidden="true"/>}
                  <span>{selectedRowMeta?.archived ? '取消归档' : '归档'}</span>
                </button>
                {confirmDeleteId === selectedReport.body.entity_id ? (
                  <span className="report-delete-confirm">
                    <button type="button" className="btn-danger-sm" disabled={busy} onClick={() => void handleDelete(selectedReport.body.entity_id)}>确认删除</button>
                    <button type="button" className="btn-secondary" disabled={busy} onClick={() => setConfirmDeleteId(null)}>取消</button>
                  </span>
                ) : (
                  <button
                    type="button"
                    className="btn-secondary report-delete-btn"
                    disabled={busy}
                    onClick={() => setConfirmDeleteId(selectedReport.body.entity_id)}
                  >
                    <Trash2 size={13} strokeWidth={1.8} aria-hidden="true"/>
                    <span>删除</span>
                  </button>
                )}
                <div className="report-export-chips">
                  <span className="report-export-chip" data-exported={selectedReport.markdown_revision === selectedReport.body.number ? 'true' : undefined}>
                    Markdown · {outputStatus(selectedReport.markdown_revision, selectedReport.body.number)}
                  </span>
                  <span className="report-export-chip" data-exported={selectedReport.docx_revision === selectedReport.body.number ? 'true' : undefined}>
                    Word · {outputStatus(selectedReport.docx_revision, selectedReport.body.number)}
                  </span>
                </div>
              </div>
              {selectedReport.newer_basis && (
                <div className="report-newer-banner" role="status">
                  <span>有较新的事实底稿待采用，当前正文保留。</span>
                  <button type="button" className="btn-secondary" disabled={busy} onClick={() => setBasisToApply(selectedReport.newer_basis)}>采用新底稿</button>
                </div>
              )}
              {basisToApply && (
                <div className="report-apply-basis">
                  <p>确认用底稿第 {basisToApply.number} 版生成新正文。已保存的正文和导出文件仍有各自的版本记录。</p>
                  <div className="report-actions">
                    <button
                      type="button"
                      className="report-primary"
                      disabled={busy || basisToApply.revision_id !== selectedReport.newer_basis?.revision_id}
                      onClick={() => void run({kind: 'apply_report_basis', body: selectedReport.body, basis: basisToApply, expected_policy: selectedReport.policy_revision}, true)}
                    >
                      确认采用底稿
                    </button>
                    <button type="button" onClick={() => setBasisToApply(null)}>取消采用</button>
                  </div>
                </div>
              )}
            </header>
            <div className="report-body">
              {mainBlocks.map((block, index) => (
                <section className="report-block" key={index}>
                  {edit?.block === index && edit.revision === selectedReport.body.revision_id ? (
                    <form onSubmit={event => {
                      event.preventDefault();
                      void run({kind: 'edit_report_text', body: selectedReport.body, block: index, text: edit.text, expected_policy: selectedReport.policy_revision}, true);
                    }}>
                      <label htmlFor={editorId}>编辑正文</label>
                      <textarea id={editorId} value={edit.text} onChange={event => setEdit({...edit, text: event.target.value})} rows={5}/>
                      <p className="muted">保存后将标记待重核。</p>
                      <div className="report-actions">
                        <button type="submit" className="report-primary" disabled={busy || !edit.text.trim()}>保存并标记待重核</button>
                        <button type="button" onClick={() => setEdit(null)}>取消编辑</button>
                      </div>
                    </form>
                  ) : (
                    <>
                      <Block block={block}/>
                      {'sources' in block && block.sources.length > 0 && (
                        <div className="report-actions report-references">
                          {block.sources.map(id => {
                            const ref = selectedReport.sources.find(item => item.id === id);
                            return ref && (
                              <button type="button" key={id} onClick={() => setSource(source === id ? null : id)} aria-expanded={source === id}>
                                {ref.label}
                              </button>
                            );
                          })}
                          {block.kind === 'paragraph' && selectedReport.status !== 'source_withdrawn' && (
                            <button
                              type="button"
                              disabled={busy}
                              onClick={() => setEdit({block: index, text: block.text, revision: selectedReport.body.revision_id})}
                              aria-label={`编辑第 ${index + 1} 段`}
                            >
                              编辑段落
                            </button>
                          )}
                        </div>
                      )}
                    </>
                  )}
                </section>
              ))}
              {gapBlocks.length > 0 && (
                <aside className="report-gap-callout" aria-label="记录缺口与待确认事项">
                  {gapBlocks.map((block, offset) => (
                    <div key={`gap-${offset}`} className="report-gap-block">
                      <Block block={block}/>
                    </div>
                  ))}
                </aside>
              )}
            </div>
            {currentSource && (
              <aside className="report-evidence" aria-label="汇报来源">
                <div>
                  <h3>{currentSource.label}</h3>
                  <button type="button" onClick={() => setSource(null)} aria-label="关闭汇报来源">关闭</button>
                </div>
                {currentSource.quote ? <blockquote>{currentSource.quote}</blockquote> : <p>此来源没有可展示的文字片段。</p>}
                {currentSource.event && <button type="button" onClick={() => onEvent(currentSource.event!)}>在时间线核对原始记录</button>}
              </aside>
            )}
          </article>
        )}
      </div>
    </section>
  );
}

function outputStatus(saved: number | null, current: number) {
  if (saved === null) return '未导出';
  return saved === current ? `已导出第 ${saved} 版` : `已导出第 ${saved} 版（有新修改）`;
}
