"""Explicit, scoped extraction of verified Microsoft compiler/SDK payloads without machine installation."""
import hashlib
from pathlib import Path
import runpy
import os
import shutil
import sys
import urllib.request
import truststore
truststore.inject_into_ssl()

ROOT=Path(__file__).resolve().parents[2]
EXPECTED='1791cccca594ff083ce8d3e0a139e6156d2c312e24332a909e608010f0230a51'
URL='https://gist.githubusercontent.com/mmozeiko/7f3162ec2988e81e56d5c4e22cde9977/raw/49b58850aa5e5c1e65f090d4651ee76607883e11/portable-msvc.py'
script=ROOT/'.tools/downloads/portable-msvc.py';script.parent.mkdir(parents=True,exist_ok=True)
if not script.exists() or hashlib.sha256(script.read_bytes()).hexdigest()!=EXPECTED:
    with urllib.request.urlopen(URL,timeout=90) as response:data=response.read()
    if hashlib.sha256(data).hexdigest()!=EXPECTED:raise RuntimeError('Portable helper checksum mismatch')
    script.write_bytes(data)
scope=(ROOT/'.tools/portable-toolchain').resolve();scope.mkdir(parents=True,exist_ok=True)
os.chdir(scope)
original=shutil.rmtree
def scoped_remove(path,*args,**kwargs):
    resolved=Path(path).resolve()
    if resolved==scope or not resolved.is_relative_to(scope):raise RuntimeError('Refusing cleanup outside toolchain root')
    return original(path,*args,**kwargs)
shutil.rmtree=scoped_remove
sys.argv=[str(script),'--vs','2022','--msvc-version','14.44','--sdk-version','26100','--accept-license','--target','x64']
runpy.run_path(str(script),run_name='__main__')
