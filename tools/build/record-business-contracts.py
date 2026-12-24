from pathlib import Path
import json
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
raw=(ROOT/'.local/ret-task-report-contracts.log').read_text(encoding='utf8');assert raw.count('3 passed; 0 failed')>=3 and 'FAILED' not in raw
text='cargo test -p memoweave-retrieval -p memoweave-tasks -p memoweave-reporting\nRepeated upstream OpenSSL PDB diagnostics omitted.\n'+'\n'.join(line for line in raw.splitlines() if 'LNK4099' not in line and 'linker stdout:' not in line)+'\n'
for card in ('RET-001','TSK-001','RPT-001'):
    dest=ROOT/'docs/交付记录'/card/'evidence';dest.mkdir(parents=True,exist_ok=True);(dest/'tests.log').write_text(text,encoding='utf8')
for package,binary,kind,path in [('memoweave-retrieval','retrieval-schema','query','specs/retrieval/query.schema.json'),('memoweave-retrieval','retrieval-schema','context-package','specs/retrieval/context-package.schema.json'),('memoweave-tasks','task-schema','task','specs/tasks/task.schema.json'),('memoweave-tasks','task-schema','transitions','specs/tasks/transitions.json'),('memoweave-reporting','report-schema','report','specs/reporting/report.schema.json'),('memoweave-reporting','report-schema','report-ast','specs/reporting/report-ast.schema.json')]:
    result=subprocess.run([sys.executable,str(ROOT/'tools/build/run.py'),'cargo','run','-q','-p',package,'--bin',binary,'--',kind],cwd=ROOT,capture_output=True);assert result.returncode==0;json.loads(result.stdout);dest=ROOT/path;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_text(result.stdout.decode('utf8'),encoding='utf8')
