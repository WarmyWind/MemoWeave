import { useCallback, useEffect, useRef, useState } from 'react';
import { BarChart3, RefreshCw } from 'lucide-react';
import { getUsageTelemetry, type UsageTelemetrySummary } from '../../bridge';
import { InlineAlert } from '../../components/ui/InlineAlert';
import { subscribeStateChange } from '../../lib/useEventSync';
import {
  formatLatencyMs,
  formatTokenCount,
  formatWarmHitRate,
  USAGE_PERIOD_OPTIONS,
  usageHarnessLabel,
} from './usageTelemetryHelpers';
import './usage-telemetry.css';

export function UsageTelemetryCard({
  connected,
  refreshRevision,
}: {
  connected: boolean;
  refreshRevision: number;
}) {
  const [days, setDays] = useState<number>(14);
  const [summary, setSummary] = useState<UsageTelemetrySummary | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState('');
  const alive = useRef(true);

  const load = useCallback(async (targetDays: number) => {
    if (!connected) return;
    setLoading(true);
    setError('');
    try {
      const res = await getUsageTelemetry(targetDays);
      if (alive.current) setSummary(res);
    } catch (e) {
      if (alive.current) setError((e as Error).message || '无法读取对话用量统计。');
    } finally {
      if (alive.current) setLoading(false);
    }
  }, [connected]);

  useEffect(() => {
    alive.current = true;
    if (!connected) {
      setSummary(null);
      return () => { alive.current = false; };
    }
    void load(days);
    const unsub = subscribeStateChange(['agent'], () => void load(days));
    return () => { alive.current = false; unsub(); };
  }, [connected, days, refreshRevision, load]);

  return (
    <section className="memory-settings usage-telemetry-card" aria-labelledby="usage-telemetry-title">
      <div className="settings-card-head">
        <div>
          <h3 id="usage-telemetry-title" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
            <BarChart3 size={15} strokeWidth={1.85} aria-hidden="true" />
            用量与延迟统计
          </h3>
          <p>仅记录各代理的调用轮次、Token 消耗、耗时与热进程命中情况，不保存对话正文。</p>
        </div>
        <div className="usage-card-controls">
          <div className="usage-period-pills" role="group" aria-label="统计周期">
            {USAGE_PERIOD_OPTIONS.map(opt => (
              <button
                key={opt.days}
                type="button"
                className="usage-period-pill"
                aria-pressed={days === opt.days}
                disabled={!connected || loading}
                onClick={() => setDays(opt.days)}
              >
                {opt.label}
              </button>
            ))}
          </div>
          <button
            type="button"
            className="btn-secondary usage-refresh-btn"
            disabled={!connected || loading}
            onClick={() => void load(days)}
          >
            <RefreshCw size={12.5} className={loading ? 'spin' : undefined} aria-hidden="true" />
            刷新
          </button>
        </div>
      </div>

      {error && <div style={{ marginTop: 10 }}><InlineAlert message={error} /></div>}

      {!connected ? (
        <p className="usage-empty">工作服务尚未连接，暂不可读取本机用量统计。</p>
      ) : loading && !summary ? (
        <p className="usage-empty">正在读取近 {days} 天用量统计…</p>
      ) : summary && summary.total_turns === 0 ? (
        <p className="usage-empty">暂无对话用量记录（仅记录耗时与 Token 数，不保存对话正文）</p>
      ) : summary ? (
        <>
          <div className="usage-kpi-grid" role="list" aria-label="核心用量指标">
            <div className="usage-kpi-tile" role="listitem">
              <span className="usage-kpi-label">总轮次</span>
              <strong className="usage-kpi-value">{summary.succeeded_turns} / {summary.total_turns}</strong>
              <span className="usage-kpi-sub">成功 / 总计</span>
            </div>
            <div className="usage-kpi-tile" role="listitem">
              <span className="usage-kpi-label">Token 消耗</span>
              <strong className="usage-kpi-value">
                {formatTokenCount(summary.total_input_tokens)} / {formatTokenCount(summary.total_output_tokens)}
              </strong>
              <span className="usage-kpi-sub">输入 / 输出</span>
            </div>
            <div className="usage-kpi-tile" role="listitem">
              <span className="usage-kpi-label">中位耗时</span>
              <strong className="usage-kpi-value">{formatLatencyMs(summary.median_latency_ms)}</strong>
              <span className="usage-kpi-sub">近 {summary.days} 天响应中位数</span>
            </div>
            <div className="usage-kpi-tile" role="listitem">
              <span className="usage-kpi-label">热进程命中率</span>
              <strong className="usage-kpi-value">{formatWarmHitRate(summary.warm_reused_turns, summary.total_turns)}</strong>
              <span className="usage-kpi-sub">{summary.warm_reused_turns} / {summary.total_turns} 轮热复用</span>
            </div>
          </div>

          {summary.by_harness.length > 0 && (
            <div className="usage-table-wrap">
              <table className="usage-harness-table" aria-label="各代理用量明细">
                <thead>
                  <tr>
                    <th>代理</th>
                    <th className="num">轮次 (成功/总)</th>
                    <th className="num">Token (输入/输出)</th>
                    <th className="num">中位耗时</th>
                    <th className="num">热复用</th>
                  </tr>
                </thead>
                <tbody>
                  {summary.by_harness.map((row, idx) => (
                    <tr key={`${row.harness}:${row.model ?? ''}:${idx}`}>
                      <td>
                        <div className="usage-harness-cell">
                          <strong>{usageHarnessLabel(row.harness)}</strong>
                          {row.model && <span className="usage-harness-model">{row.model}</span>}
                        </div>
                      </td>
                      <td className="num">{row.succeeded_turns} / {row.turns}</td>
                      <td className="num">
                        {formatTokenCount(row.input_tokens)} / {formatTokenCount(row.output_tokens)}
                      </td>
                      <td className="num">{formatLatencyMs(row.median_latency_ms)}</td>
                      <td className="num">
                        {row.warm_reused_turns} ({formatWarmHitRate(row.warm_reused_turns, row.turns)})
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </>
      ) : null}
    </section>
  );
}
