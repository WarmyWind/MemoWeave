"""Enforce production module ownership and imports, without treating tests as production edges."""
from __future__ import annotations
import argparse
import json
from pathlib import Path
import re
import sys
import tomllib

ROOT=Path(__file__).resolve().parents[2]
REGISTRY=ROOT/'specs/common/module-registry.json'

def owner(path,modules):
    relative=path.resolve().relative_to(ROOT).as_posix()
    matches=[]
    for mid,module in modules.items():
        for prefix in module['paths']:
            if relative==prefix.rstrip('/') or (prefix.endswith('/') and relative.startswith(prefix)):
                matches.append(mid)
    if len(set(matches))>1:raise ValueError('Conflicting owners: '+relative+' '+str(matches))
    return matches[0] if matches else None

def validate_graph(modules,edges):
    errors=[]
    graph={mid:set() for mid in modules}
    for source,target,location in edges:
        if source==target:continue
        if target not in modules[source]['consumes']:
            errors.append(f'{location}: {source} cannot import {target}')
        graph[source].add(target)
    stack=set();done=set()
    def visit(node):
        if node in stack:errors.append('production cycle: '+node);return
        if node in done:return
        stack.add(node)
        for child in graph[node]:visit(child)
        stack.remove(node);done.add(node)
    for node in graph:visit(node)
    return errors

def ownership_conflicts(modules):
    errors=[];entries=[];tables={}
    for mid,module in modules.items():
        for path in module['paths']:
            for other,previous in entries:
                if other!=mid and (path==previous or (path.endswith('/') and previous.startswith(path)) or (previous.endswith('/') and path.startswith(previous))):
                    errors.append(f'ownership conflict: {mid}:{path} / {other}:{previous}')
            entries.append((mid,path))
        for table in module.get('tables',[]):
            if table in tables:errors.append(f'table ownership conflict: {table} {tables[table]} / {mid}')
            tables[table]=mid
    return errors

def scan(modules):
    errors=ownership_conflicts(modules);edges=[];manifests={}
    files=list((ROOT/'crates').glob('*/Cargo.toml'))+list((ROOT/'apps').glob('*/src-tauri/Cargo.toml'))
    for file in files:
        mid=owner(file,modules)
        if mid is None:errors.append('unowned manifest: '+str(file.relative_to(ROOT)));continue
        manifests[file.parent.resolve()]=mid
    for file in files:
        source=owner(file,modules)
        if source is None:continue
        manifest=tomllib.loads(file.read_text(encoding='utf8'))
        groups=[manifest.get('dependencies',{})]
        groups += [v.get('dependencies',{}) for v in manifest.get('target',{}).values()]
        for group in groups:
            for name,spec in group.items():
                if isinstance(spec,dict) and 'path' in spec:
                    target=manifests.get((file.parent/spec['path']).resolve())
                    if target is None:errors.append(f'{file}: unresolved owned dependency {name}')
                    else:edges.append((source,target,str(file.relative_to(ROOT))))
    errors+=validate_graph(modules,edges)
    # UI and worker processes communicate over ports. They never contain SQL or key handling.
    for base in [ROOT/'apps/windows',ROOT/'apps/android',ROOT/'workers']:
        if not base.exists():continue
        for file in base.rglob('*'):
            if not file.is_file() or file.suffix not in ('.rs','.ts','.tsx','.kt','.py'):continue
            if any(p in file.parts for p in ('node_modules','build','dist','.gradle')):continue
            text=file.read_text(encoding='utf8')
            if re.search(r'\b(?:rusqlite|sqlcipher_export|DatabaseKey|CryptUnprotectData)\b',text):
                errors.append(str(file.relative_to(ROOT))+': UI/worker accesses main database or key')
            if base.name!='android' and re.search(r'(?i)\b(?:INSERT\s+INTO|UPDATE\s+[a-z_]\w*\s+SET|DELETE\s+FROM)\b',text):
                errors.append(str(file.relative_to(ROOT))+': SQL write outside a domain module')
    return {'modules':len(modules),'production_edges':len(edges),'owned_manifests':len(manifests),'errors':errors}

def main():
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument('--check-registry-source',action='store_true');a=parser.parse_args()
    data=json.loads(REGISTRY.read_text(encoding='utf8'));modules=data['modules']
    report=scan(modules)
    if a.check_registry_source:
        plan=json.loads((ROOT/'docs/任务卡/_data/registry.json').read_text(encoding='utf8'))
        for module in plan['modules']:
            actual=modules[module['id']]
            for key in ('paths','consumes'):
                if actual[key]!=module[key]:report['errors'].append(module['id']+': plan/engineering registry drift '+key)
    print(json.dumps(report,ensure_ascii=False,indent=2));return bool(report['errors'])

if __name__=='__main__':
    sys.stdout.reconfigure(encoding='utf8');raise SystemExit(main())
