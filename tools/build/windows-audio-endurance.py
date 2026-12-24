"""Pin and run real two-route WASAPI + encrypted ING + AppContainer VAD/ASR; preserve wall-clock evidence."""
from pathlib import Path
import argparse,hashlib,json,os,shutil,subprocess,sys,time,uuid
import psutil
ROOT=Path(__file__).resolve().parents[2];sys.path.insert(0,str(ROOT/'tools/build'));from run import environment
parser=argparse.ArgumentParser();parser.add_argument('--seconds',type=int,default=7200);parser.add_argument('--phase',type=int,default=900)
parser.add_argument('--binary', type=Path, default=ROOT/'target/debug/examples/continuous-audio.exe')
parser.add_argument('--work-manifest', type=Path)
args=parser.parse_args();assert 30<=args.seconds<=7500 and 0<args.phase<=args.seconds
program = args.binary.resolve(strict=True)
player_script = ROOT/'tools/build/audio-work-script-player.py'
fixture_args = ['--work-manifest', str(args.work_manifest.resolve(strict=True))] if args.work_manifest else []
player_env = dict(os.environ, PYTHONPATH=str(ROOT/'.venv/Lib/site-packages')) if fixture_args else None
folder=ROOT/'.local'/('windows-audio-endurance-'+str(uuid.uuid4()));folder.mkdir();binary=folder/'continuous-audio.exe';shutil.copyfile(program,binary)
trace={'requested_seconds':args.seconds,'phase_seconds':args.phase,'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest(),'sources':{p.relative_to(ROOT).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in (ROOT/'crates/capture-audio-windows').rglob('*.rs')},'model_manifests':{name:hashlib.sha256((ROOT/f'data/models/{name}/manifest.json').read_bytes()).hexdigest() for name in ['vad','asr']},'cpu':psutil.cpu_count(),'started_utc_seconds':time.time()}
trace.update({'binary_input': str(program), 'driver_sha256': hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
              'player_sha256': hashlib.sha256(player_script.read_bytes()).hexdigest()})
if args.work_manifest:
    trace['work_manifest_sha256'] = hashlib.sha256(args.work_manifest.read_bytes()).hexdigest()
(folder/'input-trace.json').write_text(json.dumps(trace,indent=2)+'\n',encoding='utf8');players=[];capture=None
try:
    start=time.time()+3
    for slot in [0,1]:
        with (folder/f'player-{slot}-process.log').open('wb') as player_log:
            players.append(subprocess.Popen([sys._base_executable,str(player_script),'--folder',str(folder),'--slot',str(slot),'--phase',str(args.phase),'--start',str(start),'--seconds',str(args.seconds+90),*fixture_args],cwd=ROOT,env=player_env,stdout=player_log,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW))
    deadline=time.monotonic()+10
    while not all((folder/f'player-{slot}.json').exists() for slot in [0,1]):
        if any(player.poll() is not None for player in players):
            raise RuntimeError(f'Public playback preparation failed. See {folder}/player-*-process.log')
        if time.monotonic() >= deadline:
            raise TimeoutError(f'Public playback preparation timed out. See {folder}/player-*-process.log')
        time.sleep(.05)
    identities=[json.loads((folder/f'player-{slot}.json').read_text(encoding='utf8')) for slot in [0,1]];assert all(row['public_fixture'] for row in identities)
    env=environment();env['MEMOWEAVE_BASE_PYTHON']=sys._base_executable
    with (folder/'capture.log').open('wb') as log,(folder/'resources.jsonl').open('w',encoding='utf8',buffering=1) as resources:
        capture=subprocess.Popen([str(binary),str(folder),*[str(row['pid']) for row in identities],str(args.seconds),str(args.phase)],cwd=ROOT,env=env,stdout=log,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
        began=time.monotonic();root_process=psutil.Process(capture.pid)
        (folder/'control.json').write_text(json.dumps({'pid':capture.pid,'public_players':identities,'requested_seconds':args.seconds,'started_utc_seconds':time.time()},indent=2)+'\n',encoding='utf8');print(json.dumps({'running_folder':str(folder),'capture_pid':capture.pid,'requested_seconds':args.seconds}),flush=True)
        while capture.poll() is None:
            assert time.monotonic()-began<args.seconds+900,'endurance hard deadline exceeded'
            processes = [root_process, *root_process.children(recursive=True)]
            capture_rss = None
            worker_rss = 0
            cpu = 0
            unavailable = 0
            for process in processes:
                try:
                    rss = process.memory_info().rss
                    if process.pid == root_process.pid:
                        capture_rss = rss
                    else:
                        worker_rss += rss
                    times = process.cpu_times()
                    cpu += times.user + times.system
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    unavailable += 1
            row = {'elapsed_seconds': time.monotonic() - began,
                   'process_tree_rss_bytes': (capture_rss or 0) + worker_rss,
                   'capture_rss_bytes': capture_rss, 'child_processes_rss_bytes': worker_rss,
                   'process_tree_cpu_seconds': cpu, 'processes': len(processes), 'unavailable_processes': unavailable,
                   'phase_files': len(list(folder.glob('phase-*.json'))),
                   'committed_chunks': sum(1 for _ in (folder/'chunks.jsonl').open(encoding='utf8')) if (folder/'chunks.jsonl').exists() else 0}
            resources.write(json.dumps(row) + '\n')
            (folder/'host-status.json').write_text(json.dumps(row, indent=2)+'\n', encoding='utf8')
            time.sleep(10)
        assert capture.returncode==0,{'exit':capture.returncode,'log':str(folder/'capture.log')}
    result=json.loads((folder/'result.json').read_text(encoding='utf8'));assert result['actual_wasapi'] and result['actual_appcontainer_silero_sensevoice'] and result['wall_seconds']>=args.seconds and result['sources']==result['committed_chunks'] and result['transcript_commits']>0
    print(json.dumps({'folder':str(folder),'passed':True,'sources':result['sources'],'transcript_commits':result['transcript_commits']}),flush=True)
finally:
    if capture and capture.poll() is None:capture.terminate();capture.wait(timeout=10)
    (folder/'player-exit-before-cleanup.json').write_text(json.dumps([{'pid':player.pid,'exit':player.poll()} for player in players],indent=2)+'\n',encoding='utf8')
    for player in players:
        if player.poll() is None:player.terminate();player.wait(timeout=5)
