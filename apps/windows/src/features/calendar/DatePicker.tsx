import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { kbQueryTimeline, request, type CalendarDay } from '../../bridge';
import { iso, monthCells, monthDays, parseCivil, shiftDay, shiftMonth } from './dates';

type Level = 'days' | 'months' | 'years';

export function DatePicker({
  selected,
  today,
  connected,
  onCommit,
  onDismiss,
}: {
  selected: string;
  today: string;
  connected: boolean;
  onCommit: (date: string) => void;
  onDismiss: () => void;
}) {
  const initial = parseCivil(selected);
  const limit = parseCivil(today);
  const [browse, setBrowse] = useState({ year: initial.year, month: initial.month });
  const [level, setLevel] = useState<Level>('days');
  const [focus, setFocus] = useState(selected);
  const [stats, setStats] = useState<CalendarDay[]>([]);
  const [kbActiveDates, setKbActiveDates] = useState<Set<string>>(() => new Set());
  const dialog = useRef<HTMLDivElement>(null);
  const focusPending = useRef(false);

  useEffect(() => {
    const current = parseCivil(focus);
    if (level === 'days' && (current.year !== browse.year || current.month !== browse.month)) {
      setFocus(iso(browse.year, browse.month, Math.min(current.day, monthDays(browse.year, browse.month))));
    }
  }, [browse.year, browse.month, level, focus]);

  useEffect(() => {
    function outside(e: MouseEvent) {
      if ((e.target as Element).closest?.('[data-calendar-trigger]')) return;
      if (dialog.current && !dialog.current.contains(e.target as Node)) onDismiss();
    }
    function key(e: globalThis.KeyboardEvent) {
      if (e.key === 'Escape') {
        e.preventDefault();
        onDismiss();
      }
    }
    const timer = setTimeout(() => document.addEventListener('mousedown', outside), 0);
    document.addEventListener('keydown', key);
    return () => {
      clearTimeout(timer);
      document.removeEventListener('mousedown', outside);
      document.removeEventListener('keydown', key);
    };
  }, [onDismiss]);

  useEffect(() => {
    let active = true;
    setStats([]);
    if (connected) {
      request({ kind: 'calendar_overview', year: browse.year, month: level === 'days' ? browse.month : null })
        .then(v => {
          if (active && v.kind === 'calendar') setStats(v.days);
        })
        .catch(() => {});
      const monthStr = level === 'days' ? `${browse.year}-${String(browse.month).padStart(2, '0')}` : null;
      kbQueryTimeline({ month: monthStr, archive_mode: 'active' })
        .then(snap => {
          if (active) setKbActiveDates(new Set(snap.active_dates));
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [browse.year, browse.month, level, connected]);

  useEffect(() => {
    if (focusPending.current) {
      dialog.current?.querySelector<HTMLButtonElement>(`[data-day="${focus}"]`)?.focus();
      focusPending.current = false;
    }
  }, [focus, browse, level]);

  function commit(day: string) {
    if (day <= today) {
      onCommit(day);
      onDismiss();
    }
  }

  function moveDay(day: string) {
    if (day < '1900-01-01' || day > today) return;
    const next = parseCivil(day);
    setBrowse({ year: next.year, month: next.month });
    setFocus(day);
    focusPending.current = true;
  }

  function keyDay(e: KeyboardEvent, day: string) {
    const shifts: Record<string, number> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -7, ArrowDown: 7 };
    if (e.key in shifts) {
      e.preventDefault();
      moveDay(shiftDay(day, shifts[e.key]));
      return;
    }
    if (e.key === 'Home' || e.key === 'End') {
      e.preventDefault();
      const d = parseCivil(day);
      const dow = (new Date(Date.UTC(d.year, d.month - 1, d.day)).getUTCDay() + 6) % 7;
      moveDay(shiftDay(day, e.key === 'Home' ? -dow : 6 - dow));
    }
    if (e.key === 'PageUp' || e.key === 'PageDown') {
      e.preventDefault();
      const d = parseCivil(day);
      const m = shiftMonth(d, e.key === 'PageUp' ? -1 : 1);
      moveDay(iso(m.year, m.month, Math.min(d.day, monthDays(m.year, m.month))));
    }
  }

  const cells = monthCells(browse.year, browse.month);
  const firstYear = Math.floor(browse.year / 12) * 12;
  const previous = level === 'days' ? shiftMonth(browse, -1) : { ...browse, year: browse.year - (level === 'years' ? 12 : 1) };
  const next = level === 'days' ? shiftMonth(browse, 1) : { ...browse, year: browse.year + (level === 'years' ? 12 : 1) };
  const canNext = level === 'days' ? iso(next.year, next.month, 1) <= today : next.year <= limit.year;

  return (
    <div className="calendar-popover" id="work-calendar" role="dialog" aria-label="选择工作日期" ref={dialog}>
      <div className="calendar-heading">
        <button type="button" aria-label="浏览上一页日历" disabled={previous.year < 1900} onClick={() => setBrowse(previous)}>‹</button>
        <div>
          <button type="button" aria-label="选择年份" onClick={() => setLevel('years')}>{browse.year}年</button>
          {level === 'days' && <button type="button" aria-label="选择月份" onClick={() => setLevel('months')}>{browse.month}月</button>}
          {level === 'years' && <span className="calendar-range">{firstYear}—{firstYear + 11}</span>}
        </div>
        <button type="button" aria-label="浏览下一页日历" disabled={!canNext} onClick={() => setBrowse(next)}>›</button>
      </div>
      {level === 'days' ? (
        <>
          <div className="weekdays" aria-hidden="true">{'一二三四五六日'.split('').map(d => <span key={d}>{d}</span>)}</div>
          <div role="grid" aria-label={`${browse.year}年${browse.month}月`} className="calendar-days">
            {Array.from({ length: cells.length / 7 }, (_, week) => (
              <div role="row" key={week}>
                {cells.slice(week * 7, week * 7 + 7).map((day, i) => {
                  if (!day) return <span role="gridcell" key={`blank-${i}`} />;
                  const stat = stats.find(s => s.date === day);
                  const future = day > today;
                  const hasKb = kbActiveDates.has(day);
                  const count = Math.max(stat?.records ?? 0, hasKb ? 1 : 0);
                  const hasRecords = count > 0;
                  return (
                    <div role="gridcell" key={day} aria-selected={day === selected} className="calendar-cell">
                      <button
                        data-day={day}
                        type="button"
                        tabIndex={day === focus ? 0 : -1}
                        disabled={future}
                        aria-label={`${day}，${future ? '未来日期' : hasRecords ? `${count}条工作记录` : '暂无工作记录'}`}
                        aria-current={day === today ? 'date' : undefined}
                        className={`calendar-day-btn${day === selected ? ' picked' : ''}${hasRecords ? ' has-records' : ''}`}
                        onFocus={() => setFocus(day)}
                        onKeyDown={e => keyDay(e, day)}
                        onClick={() => commit(day)}
                      >
                        <span className="calendar-day-num">{parseCivil(day).day}</span>
                      </button>
                      <i aria-hidden="true" className={hasRecords ? 'heat' : 'no-heat'} />
                    </div>
                  );
                })}
              </div>
            ))}
          </div>
        </>
      ) : (
        <div className="calendar-choices" aria-label={level === 'months' ? '月份' : '年份'}>
          {Array.from({ length: 12 }, (_, i) => {
            const year = level === 'years' ? firstYear + i : browse.year;
            const month = level === 'months' ? i + 1 : browse.month;
            const disabled = year < 1900 || year > limit.year || (level === 'months' && iso(year, month, 1) > today);
            const prefix = `${year}-${String(month).padStart(2, '0')}`;
            const statTotal = stats.filter(d => d.date.startsWith(prefix)).reduce((n, d) => n + d.records, 0);
            const kbCount = [...kbActiveDates].filter(d => d.startsWith(prefix)).length;
            const total = Math.max(statTotal, kbCount);
            return (
              <button
                type="button"
                key={i}
                disabled={disabled}
                onClick={() => {
                  setBrowse({ year, month });
                  setLevel(level === 'years' ? 'months' : 'days');
                }}
              >
                {level === 'years' ? `${year}年` : `${month}月`}
                {level === 'months' && total > 0 && <small>{total} 天有记录</small>}
              </button>
            );
          })}
        </div>
      )}
      <div className="calendar-footer">
        <span className="calendar-legend-item"><i className="heat-legend-dot" aria-hidden="true" />绿点表示当天有工作记录</span>
        <button type="button" onClick={() => commit(today)}>回到今天</button>
      </div>
    </div>
  );
}
