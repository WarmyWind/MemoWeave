"""Install a workspace-private official Node 22 compatible with pinned Pi."""
import hashlib,json,urllib.request,zipfile
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]

def get(url):
    with urllib.request.urlopen(url,timeout=90) as r: return r.read()

def main():
    dest=ROOT/'.tools/agent-node'
    if (dest/'node.exe').is_file():
        print(json.dumps({'installed':True,'path':str(dest/'node.exe')}));return
    index=json.loads(get('https://nodejs.org/dist/index.json'))
    version=next(v['version'] for v in index if v['version'].startswith('v22.') and tuple(map(int,v['version'][1:].split('.')))>=(22,19,0))
    filename=f'node-{version}-win-x64.zip'
    base=f'https://nodejs.org/dist/{version}/'
    sums=get(base+'SHASUMS256.txt').decode()
    digest=next(line.split()[0] for line in sums.splitlines() if line.split()[-1]==filename)
    content=get(base+filename)
    assert hashlib.sha256(content).hexdigest()==digest
    folder=ROOT/'.local/agent-node-install';folder.mkdir(parents=True,exist_ok=True)
    archive=folder/filename;archive.write_bytes(content)
    dest.mkdir(parents=True,exist_ok=True)
    prefix=f'node-{version}-win-x64/'
    with zipfile.ZipFile(archive) as z:
        for info in z.infolist():
            assert info.filename.startswith(prefix)
            rel=info.filename[len(prefix):]
            if not rel or info.is_dir():continue
            target=dest/rel
            assert target.resolve().is_relative_to(dest.resolve())
            target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(z.read(info))
    (dest/'install.json').write_text(json.dumps({'version':version,'url':base+filename,'sha256':digest},indent=2)+'\n',encoding='utf8')
    print(json.dumps({'installed':True,'version':version,'sha256':digest,'path':str(dest/'node.exe')}))

if __name__=='__main__':main()
