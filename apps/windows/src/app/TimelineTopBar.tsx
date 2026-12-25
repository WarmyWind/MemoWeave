import { useRef, type RefObject } from 'react';
import { ArrowLeft, RefreshCw } from 'lucide-react';
import { shiftDay } from '../features/calendar/dates';
import { useSlidingIndicator } from '../lib/useSlidingIndicator';
import { AppIcon } from './AppIcon';

export function formatDateTrigger(dateStr: string): string {
  if (!dateStr) return '正在读取日期';
  const d = new Date(`${dateStr}T12:00:00`);
  if (Number.isNaN(d.valueOf())) return dateStr;
  const datePart = d.toLocaleDateString('zh-CN', { year: 'numeric', month: 'long', day: 'numeric' });
  const weekday = ['周日', '周一', '周二', '周三', '周四', '周五', '周六'][d.getDay()];
  return `${datePart} ${weekday}`;
}

export function TimelineTopBar({
  onboardingOpen,
  page,
  timelineTab,
  date,
  today,
  memoryReady,
  calendar,
  canGoNextDate,
  pending,
  notice,
  dateButtonRef,
  returnTrailLabel,
  onReturnTrail,
  onCommitDate,
  onToggleCalendar,
  onSelectTab,
  onRefresh,
}: {
  onboardingOpen: boolean;
  page: 'timeline' | 'chat' | 'graph';
  timelineTab: 'records' | 'observations' | 'reports';
  date: string;
  today?: string;
  memoryReady: boolean;
  calendar: boolean;
  canGoNextDate: boolean;
  pending: boolean;
  notice: number;
  dateButtonRef: RefObject<HTMLButtonElement | null>;
  returnTrailLabel?: string | null;
  onReturnTrail?: () => void;
  onCommitDate: (value: string) => void;
  onToggleCalendar: () => void;
  onSelectTab: (tab: 'records' | 'observations' | 'reports') => void;
  onRefresh: () => void;
}) {
  const viewsRef = useRef<HTMLDivElement>(null);
  const viewPillStyle = useSlidingIndicator(
    viewsRef,
    'button[aria-expanded="true"]',
    [timelineTab, onboardingOpen, page, memoryReady],
    'x',
  );
  return (
    <header className="top">
      {!onboardingOpen && returnTrailLabel && onReturnTrail && (
        <button
          type="button"
          className="nav-return-pill"
          data-testid="nav-return-pill"
          title={`${returnTrailLabel} (Alt+←)`}
          onClick={onReturnTrail}
        >
          <ArrowLeft size={13} strokeWidth={2.1} aria-hidden="true" />
          <span>{returnTrailLabel}</span>
        </button>
      )}
      {onboardingOpen ? <h1>使用引导</h1>
        : timelineTab === 'records' ? (
          <div className="date-stepper" role="group" aria-label="日期切换">
            <button type="button" className="date-step" aria-label="前一天" disabled={!date || !memoryReady} onClick={() => onCommitDate(shiftDay(date, -1))}>‹</button>
            <button type="button" ref={dateButtonRef} data-calendar-trigger className="date" aria-label={`当前日期 ${date}`} aria-expanded={calendar} aria-controls="work-calendar" title={!memoryReady ? '请先在“设置 → 记忆与资料”中开启工作记忆' : undefined} disabled={!date || !memoryReady} onClick={onToggleCalendar}>
              <AppIcon name="calendar" />
              <span>{formatDateTrigger(date)}</span>
              {today && date === today && <span className="tl-date-today-badge">今天</span>}
              <AppIcon name="chevronDown" />
            </button>
            <button type="button" className="date-step" aria-label="后一天" disabled={!canGoNextDate || !memoryReady} onClick={() => onCommitDate(shiftDay(date, 1))}>›</button>
            {today && date && date !== today && memoryReady && (
              <button type="button" className="date-today-pill" onClick={() => onCommitDate(today)}>今天</button>
            )}
          </div>
        ) : <div className="top-title-group"><h1>{timelineTab === 'observations' ? '原话观察' : '汇报产物'}</h1></div>}
      <div className="top-drag-spacer" data-tauri-drag-region aria-hidden="true" />
      <div className="top-actions">
        {!onboardingOpen && page === 'timeline' && (
          <>
            <div ref={viewsRef} className="timeline-views mw-sliding-host" role="group" aria-label="时间线视图">
              <span className="mw-sliding-pill" style={viewPillStyle} aria-hidden="true" />
              <button type="button" disabled={!memoryReady} title={!memoryReady ? '开启工作记忆后可查看工作记录' : undefined} aria-expanded={timelineTab === 'records'} onClick={() => onSelectTab('records')}>工作记录</button>
              <button type="button" disabled={!memoryReady} title={!memoryReady ? '开启工作记忆后可查看原话观察' : undefined} aria-expanded={timelineTab === 'observations'} onClick={() => onSelectTab('observations')}>原话观察</button>
              <button type="button" disabled={!memoryReady} title={!memoryReady ? '开启工作记忆后可查看汇报产物' : undefined} aria-expanded={timelineTab === 'reports'} onClick={() => onSelectTab('reports')}>汇报产物</button>
            </div>
            <button type="button" className="btn-ghost" disabled={!memoryReady || (timelineTab === 'records' && pending)} title={!memoryReady ? '请先开启工作记忆' : timelineTab === 'records' && notice > 0 ? `刷新 (${notice} 新)` : '刷新'} aria-label={timelineTab === 'records' && notice > 0 ? `刷新 (${notice} 新)` : '刷新'} onClick={onRefresh}>
              <RefreshCw size={14} strokeWidth={1.75} aria-hidden="true" />
              <span className="btn-refresh-label">{timelineTab === 'records' && notice > 0 ? `刷新 (${notice} 新)` : '刷新'}</span>
            </button>
          </>
        )}
      </div>
    </header>
  );
}
