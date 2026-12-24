"""Conservative v1 contract compatibility gate; additions must be optional."""
from __future__ import annotations
import argparse
import json
from pathlib import Path

def changes(old,new,path='$'):
    errors=[]
    if not isinstance(old,dict) or not isinstance(new,dict):
        return [] if old==new else [path+': changed schema structure']
    for key in ('type','$ref','enum','const','oneOf','anyOf','not','pattern','format'):
        if old.get(key)!=new.get(key):errors.append(path+'.'+key+': changed contract semantics')
    if set(new.get('required',[]))-set(old.get('required',[])):errors.append(path+': new required field')
    if set(old.get('required',[]))-set(new.get('required',[])):errors.append(path+': removed required guarantee')
    for key in ('minimum','minLength','maximum','maxLength'):
        a,b=old.get(key),new.get(key)
        if a!=b:errors.append(path+'.'+key+': changed bound; explicit version review required')
    for group in ('definitions','properties'):
        for key,value in old.get(group,{}).items():
            target=new.get(group,{})
            if key not in target:errors.append(path+'.'+group+'.'+key+': removed field/type')
            else:errors+=changes(value,target[key],path+'.'+group+'.'+key)
    return errors

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('old');p.add_argument('new');a=p.parse_args()
    errors=changes(json.loads(Path(a.old).read_text(encoding='utf8')),json.loads(Path(a.new).read_text(encoding='utf8')))
    print(json.dumps({'compatible':not errors,'errors':errors},indent=2));raise SystemExit(bool(errors))
