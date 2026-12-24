"""Sample one explicitly owned process tree; never collect commands or content."""
from pathlib import Path
import argparse,json,math,time,statistics
import psutil
parser=argparse.ArgumentParser();parser.add_argument('--pid',type=int,required=True);parser.add_argument('--out',type=Path,required=True);parser.add_argument('--stop',type=Path,required=True);parser.add_argument('--seconds',type=float,default=180);parser.add_argument('--details',action='store_true');args=parser.parse_args()
assert args.pid>0 and 1<=args.seconds<=3600
root=psutil.Process(args.pid);created=root.create_time();start=time.monotonic();cpu_high={};rows=[]
args.out.parent.mkdir(parents=True,exist_ok=True)
with args.out.open('w',encoding='utf8',buffering=1) as log:
    while not args.stop.exists() and time.monotonic()-start<args.seconds:
        try:
            if root.create_time()!=created:break
            processes=[root,*root.children(recursive=True)]
        except (psutil.NoSuchProcess,psutil.AccessDenied):break
        rss=0;unavailable=0;handles=0;details=[]
        for process in processes:
            try:
                identity=(process.pid,process.create_time());memory=process.memory_info();rss+=memory.rss
                times=process.cpu_times();cpu_high[identity]=max(cpu_high.get(identity,0),times.user+times.system)
                handles+=process.num_handles()
                if args.details:details.append({'pid':process.pid,'created_seconds':identity[1],'parent_pid':process.ppid(),'name':process.name(),'rss_bytes':memory.rss,'private_bytes':getattr(memory,'private',None)})
            except (psutil.NoSuchProcess,psutil.AccessDenied):unavailable+=1
        row={'utc_ms':time.time()*1000,'elapsed_seconds':time.monotonic()-start,'tree_rss_bytes':rss,'tree_handles':handles,'observed_cpu_seconds_lower_bound':sum(cpu_high.values()),'processes':len(processes),'unavailable_processes':unavailable}
        if args.details:row['observed_processes']=details
        rows.append(row);log.write(json.dumps(row)+'\n');time.sleep(.2)
values=sorted(row['tree_rss_bytes'] for row in rows)
summary={'root_pid':args.pid,'root_created_seconds':created,'samples':len(rows),'elapsed_seconds':time.monotonic()-start,'rss_p50_bytes':statistics.median(values) if values else None,'rss_p95_bytes':values[max(0,math.ceil(len(values)*.95)-1)] if values else None,'rss_max_bytes':max(values) if values else None,'observed_cpu_seconds_lower_bound':sum(cpu_high.values()),'unavailable_process_samples':sum(row['unavailable_processes'] for row in rows),'scope':'owned native application, WebView2 and observed descendants; excludes separately launched fixture processes; sampled CPU lower bound and inclusive RSS, not engine-only metrics'}
args.out.with_suffix('.summary.json').write_text(json.dumps(summary,indent=2)+'\n',encoding='utf8')
