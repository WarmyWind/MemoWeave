"""Create a local source checkpoint after auditing ignored runtime data and secrets."""
import json
import argparse
from pathlib import Path
import subprocess
import sys
ROOT=Path(__file__).resolve().parents[2]
GIT=str(ROOT/'.tools/mingit/cmd/git.exe')
def run(args):return subprocess.run([GIT,*args],cwd=ROOT,stdout=subprocess.PIPE,stderr=subprocess.PIPE)
def main():
 parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--message',default='Establish modular MVP core, local inference and perception baseline');args=parser.parse_args()
 audit=subprocess.run([sys.executable,str(ROOT/'tools/build/checkpoint-audit.py')],cwd=ROOT,capture_output=True)
 if audit.returncode:raise SystemExit('Checkpoint audit failed; inspect paths before staging.')
 report=json.loads(audit.stdout);(ROOT/'.local/checkpoint-audit.json').write_text(json.dumps(report,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
 stage=run(['add','--all']);(ROOT/'.local/checkpoint-stage.log').write_bytes(stage.stdout+stage.stderr)
 if stage.returncode:raise SystemExit('Source staging failed; see .local/checkpoint-stage.log')
 if run(['diff','--cached','--quiet']).returncode!=0:
  result=run(['-c','user.name=Codex','-c','user.email=codex@local.invalid','commit','-m',args.message])
  (ROOT/'.local/checkpoint-commit.log').write_bytes(result.stdout+result.stderr)
  if result.returncode:raise SystemExit('Local commit failed; see .local/checkpoint-commit.log')
 head=run(['rev-parse','--short','HEAD']);print(json.dumps({'local_commit':head.stdout.decode().strip(),'audited_source_files':report['files'],'source_bytes':report['total_bytes'],'pushed':False}))
if __name__=='__main__':main()
