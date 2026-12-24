"""Scalar-only reconciliation of one completed, pinned actual WASAPI run."""
from pathlib import Path
import argparse,collections,hashlib,json,math
from datetime import datetime
ROOT=Path(__file__).resolve().parents[2]
def percentile(values,q):
    ordered=sorted(values);return ordered[min(len(ordered)-1,max(0,math.ceil(len(ordered)*q)-1))]
def describe(values):return {'n':len(values),'p50':percentile(values,.5),'p95':percentile(values,.95),'max':max(values)}


def playback_overlaps(folder, players, phases):
    counts = collections.Counter()
    for player in players:
        clips = {clip['id']: clip for clip in player['sources']}
        intervals = [(datetime.fromisoformat(p['capture']['capture_started_at']).timestamp(),
                      datetime.fromisoformat(p['capture']['capture_stopped_at']).timestamp())
                     for p in phases if p['public_process'] == player['pid']]
        start = None
        for line in (folder / f"player-{player['slot']}-timeline.jsonl").read_text(encoding='utf-8').splitlines():
            row = json.loads(line)
            if row['kind'] == 'play_start':
                assert start is None and row['sha256'] == clips[row['id']]['sha256']
                start = row
            else:
                assert row['kind'] == 'play_end' and start and row['id'] == start['id']
                assert row['utc_seconds'] >= start['utc_seconds']
                if any(max(low, start['utc_seconds']) < min(high, row['utc_seconds']) for low, high in intervals):
                    counts[clips[row['id']].get('kind', 'public_speech')] += 1
                start = None
    return dict(counts)


def main():
    parser=argparse.ArgumentParser();parser.add_argument('folder',type=Path)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--expected-seconds', type=int, default=7200)
    parser.add_argument('--require-cold-readback', action='store_true')
    parser.add_argument('--capture-binary', type=Path, help='Use the retained byte-identical capture executable')
    args=parser.parse_args();folder=args.folder.resolve();assert folder.is_relative_to(ROOT/'.local')
    result=json.loads((folder/'result.json').read_text());trace=json.loads((folder/'input-trace.json').read_text());control=json.loads((folder/'control.json').read_text())
    assert result['actual_wasapi'] and result['actual_appcontainer_silero_sensevoice'] and result['wall_seconds']>=trace['requested_seconds']>=args.expected_seconds
    binary = args.capture_binary or folder / 'continuous-audio.exe'
    assert hashlib.sha256(binary.read_bytes()).hexdigest() == trace['binary_sha256']
    chunks=[json.loads(l) for l in (folder/'chunks.jsonl').read_text().splitlines()];resources=[json.loads(l) for l in (folder/'resources.jsonl').read_text().splitlines()];phases=result['phases']
    assert len(chunks)==result['sources']==result['committed_chunks'] and len({r['source_entity'] for r in chunks})==len(chunks)
    assert len({(r['stream'],r['sequence']) for r in chunks})==len(chunks) and all(r['stored'] for r in chunks)
    assert sum(r['transcript_commits'] for r in chunks)==result['transcript_commits']
    assert len(phases) == math.ceil(trace['requested_seconds'] / trace['phase_seconds'])
    assert len({p['stream'] for p in phases})==len(phases) and len({p['public_process'] for p in phases})==2
    assert all(p['capture']['native_stop_succeeded'] and not p['capture']['gap_metadata_overflow'] for p in phases)
    gaps=[g for p in phases for g in p['capture']['gaps']];reasons=collections.Counter(g['reason'] for g in gaps)
    unknown=[g for g in gaps if g['end_frame'] is None];known=[g for g in gaps if g['end_frame'] is not None]
    lost=sum(g['end_frame']-g['first_frame'] for g in known);captured=sum(p['capture']['frames'] for p in phases);end=sum(p['capture']['captured_end_frame'] for p in phases)
    gap_frames=collections.Counter();
    for gap in known:gap_frames[gap['reason']]+=gap['end_frame']-gap['first_frame']
    stored_frames=sum(c['frames'] for c in chunks);backpressure_frames=gap_frames['backpressure'];clock_frames=gap_frames['qpc_timestamp_jump']
    # Backpressure gaps are captured-but-not-stored frames, so subtracting
    # every gap from native packet frames would count those frames twice.
    assert end==captured+clock_frames and stored_frames+backpressure_frames==captured
    assert all(g['end_frame']>=g['first_frame'] for g in known)
    def utc(text):return datetime.fromisoformat(text.replace('Z','+00:00'))
    capture_seconds=sum((utc(p['capture']['capture_stopped_at'])-utc(p['capture']['capture_started_at'])).total_seconds() for p in phases)
    transitions=[(utc(b['capture']['capture_started_at'])-utc(a['capture']['capture_stopped_at'])).total_seconds() for a,b in zip(phases,phases[1:])]
    cpu_intervals = [(after['elapsed_seconds'] - before['elapsed_seconds'],
                      after['process_tree_cpu_seconds'] - before['process_tree_cpu_seconds'])
                     for before, after in zip(resources, resources[1:])]
    cpu_reset_count = sum(cpu < 0 for _, cpu in cpu_intervals)
    cpu_rates = [cpu / wall for wall, cpu in cpu_intervals if wall > 0 and cpu >= 0]
    positive_cpu_seconds = sum(max(0, cpu) for _, cpu in cpu_intervals)
    sampled_seconds = resources[-1]['elapsed_seconds'] - resources[0]['elapsed_seconds']
    peak_frames = [phase['capture']['budget']['peak_frames'] for phase in phases]
    peak_bytes = [phase['capture']['budget']['peak_bytes'] for phase in phases]
    warm = [r['process_tree_rss_bytes']/1048576 for r in resources if 600<=r['elapsed_seconds']<1200]
    cold_file = folder / 'cold-readback.json'
    cold = json.loads(cold_file.read_text(encoding='utf-8')) if cold_file.exists() else None
    if args.require_cold_readback or cold:
        assert cold and cold['actual_new_process_sqlcipher_dpapi_blob_readback'] and cold['public_fixture']
        assert cold['sources'] == len(chunks) and cold['verified_raw_bytes'] > 0
    summary={'scope':result['scope'],
      'requested_wall_seconds':trace['requested_seconds'],'actual_wall_seconds':result['wall_seconds'],'first_native_start_utc':phases[0]['capture']['capture_started_at'],'last_native_stop_utc':phases[-1]['capture']['capture_stopped_at'],
      'native_capture_intervals_seconds':capture_seconds,'inter_phase_seconds':transitions,'phases':len(phases),'distinct_player_processes':2,'unique_sources':len(chunks),'transcript_commits':result['transcript_commits'],
      'completed_playback_slots_intersecting_their_capture_route':playback_overlaps(folder, control['public_players'], phases),
      'independent_cold_readback':cold,
      'native_frames':captured,'native_timeline_end_frames':end,'known_gap_frames':lost,'unknown_length_gaps':len(unknown),'gap_count':len(gaps),'gap_reasons':dict(reasons),
      'known_gap_timeline_fraction':lost/end if end else None,'gap_frames_by_reason':dict(gap_frames),'stored_native_frames':stored_frames,'native_frame_reconciliation_delta':end-captured-clock_frames,'storage_frame_reconciliation_delta':captured-stored_frames-backpressure_frames,'native_packets':sum(p['capture']['packets'] for p in phases),
      'queue_drop_gaps':reasons['backpressure'],'captured_but_not_stored_fraction':backpressure_frames/captured,'stored_timeline_fraction':stored_frames/end,
      'maximum_shared_reserved_frames':max(peak_frames),
      'maximum_shared_reserved_bytes':max(peak_bytes),
      'phase_peak_reserved_frames':describe(peak_frames),
      'phase_peak_reserved_bytes':describe(peak_bytes),
      'raw_commit_ms':describe([r['raw_commit_ms'] for r in chunks]),'pipeline_ms':describe([r['pipeline_ms'] for r in chunks]),
      'pipeline_rtf_including_dsp_ing_vad_asr':describe([r['pipeline_ms']/(r['model_samples']/16) for r in chunks if r['model_samples']]),'model_audio_seconds':sum(r['model_samples'] for r in chunks)/16000,
      'resource_samples':len(resources),'pipeline_tree_rss_mib':describe([r['process_tree_rss_bytes']/1048576 for r in resources]),'observed_process_counts':sorted({r['processes'] for r in resources}),
      'rss_median_minutes_10_to_20_mib':percentile(warm,.5) if warm else None,'rss_median_final_10_minutes_mib':percentile([r['process_tree_rss_bytes']/1048576 for r in resources if r['elapsed_seconds']>=result['wall_seconds']-600],.5),
      'process_tree_cpu_counter_resets':cpu_reset_count,
      'positive_cpu_delta_seconds_lower_bound':positive_cpu_seconds,
      'sampled_mean_core_equivalents_lower_bound':positive_cpu_seconds/sampled_seconds if sampled_seconds > 0 else None,
      'sampled_interval_core_equivalents':describe(cpu_rates) if cpu_rates else None,
      'binary_sha256':trace['binary_sha256'],'vad_model':result['vad_model'],'asr_model':result['asr_model'],
      'limitations':['Capture uses controlled process audio. Acoustic and disconnected-device behavior are verified separately.','Repeated clips and variable ASR boundaries limit word-level quality comparisons here.','Native QPC jumps and inter-phase drain gaps retain their measured positions.','RSS covers the capture-process tree. CPU interval percentiles exclude counter drops and can miss work by children that exit between samples.','Reservation percentiles are computed across the peaks of completed phases.']}
    if not cold:
        summary['limitations'].append('Only in-process persistence was measured. A cold encrypted-profile readback has no result for this run.')
    for key in ('capture_rss_bytes', 'child_processes_rss_bytes'):
        values = [row[key] / 1048576 for row in resources if row.get(key) is not None]
        if values:
            summary[key.replace('_bytes', '_mib')] = describe(values)
    dest=args.output or ROOT/'docs/交付记录/WAC-004/evidence-progress'
    dest.mkdir(parents=True,exist_ok=args.output is None)
    (dest/('summary.json' if args.output else 'two-hour-summary.json')).write_text(json.dumps(summary,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    for name in ['result.json','input-trace.json','resources.jsonl','control.json','player-0.json','player-1.json','player-0-timeline.jsonl','player-1-timeline.jsonl','player-exit-before-cleanup.json']:(dest/name).write_bytes((folder/name).read_bytes())
    if cold:
        (dest/'cold-readback.json').write_bytes(cold_file.read_bytes())
    # No audio, model payloads, transcripts, profile keys or encrypted DB in git.
    print(json.dumps(summary,ensure_ascii=False,indent=2))
if __name__=='__main__':main()
