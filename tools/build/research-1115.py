"""Read only, pin upstream reference files; store sources privately, publish metadata."""
from pathlib import Path
import hashlib,json,urllib.request
import truststore
truststore.inject_into_ssl()
ROOT=Path(__file__).resolve().parents[2]
OUT=ROOT/'.local/research-1115';OUT.mkdir(parents=True,exist_ok=True)
def get(url):
    request=urllib.request.Request(url,headers={'User-Agent':'MemoWeave-public-design-research','Accept':'application/vnd.github+json'})
    with urllib.request.urlopen(request,timeout=60) as r:return r.read()
def main():
    result=[]
    for repo in ['screenpipe/screenpipe','0xCoach/TaoSheng']:
        commit=json.loads(get(f'https://api.github.com/repos/{repo}/commits/main'))['sha']
        tree=json.loads(get(f'https://api.github.com/repos/{repo}/git/trees/{commit}?recursive=1'))
        assert not tree.get('truncated')
        paths=[v['path'] for v in tree['tree'] if v['type']=='blob']
        if repo.startswith('screenpipe'):
            selected=['docs/TESTING.md']+[p for p in paths if p.endswith('.rs') and any(k in p.lower() for k in ['paired_capture','windows_ocr'])][:3]
        else:
            selected=[p for p in paths if p.endswith('.kt') and any(k in p.lower() for k in ['voiceprintmatcher','speakeridentifier','speakerresolver','speakerprofile','voiceprintrepository','speakerrecognizer'])][:6]
            if not selected:selected=[p for p in paths if p.endswith('.kt') and any(k in p.lower() for k in ['voiceprint','speaker'])][:6]
        selected+= [p for p in paths if p in ['LICENSE','LICENSE.md','LICENSE.txt']][:1]
        files=[]
        for p in selected:
            url=f'https://raw.githubusercontent.com/{repo}/{commit}/{p}'
            content=get(url);target=OUT/repo.replace('/','__')/p;target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(content)
            files.append(dict(path=p,url=url,sha256=hashlib.sha256(content).hexdigest(),bytes=len(content)))
        result.append(dict(repository=repo,commit=commit,files=files))
    p=ROOT/'specs/operations/research-1115.json'
    p.write_text(json.dumps({'read_date':'2026-11-15','upstream':result,'pi':{'package_version':'1.5.2','lockfile':'workers/agent/package-lock.json','docs':'https://github.com/earendil-works/pi'},'limits':'Reference code only, no upstream performance or quality claim. Source copies in ignored .local; implementation and license decisions documented separately.'},indent=2)+'\n',encoding='utf8')
    print(json.dumps(result,indent=2))
if __name__=='__main__':main()
