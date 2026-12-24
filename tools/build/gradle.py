"""Explicit, hash-checked Gradle 8.9 deployment for the frozen Android/JVM build."""
from pathlib import Path
import hashlib
import urllib.request
import zipfile
import truststore
truststore.inject_into_ssl()
ROOT=Path(__file__).resolve().parents[2]
version='8.9'
base=f'https://services.gradle.org/distributions/gradle-{version}-bin.zip'
with urllib.request.urlopen(base+'.sha256',timeout=60) as r:expected=r.read().decode().strip()
path=ROOT/f'.tools/downloads/gradle-{version}-bin.zip'
def sha(p):
    h=hashlib.sha256()
    with p.open('rb') as f:
        for b in iter(lambda:f.read(4<<20),b''):h.update(b)
    return h.hexdigest()
if not path.exists() or sha(path)!=expected:
    part=path.with_suffix('.partial')
    with urllib.request.urlopen(base,timeout=120) as r,part.open('wb') as f:
        while b:=r.read(4<<20):f.write(b)
    if sha(part)!=expected:raise RuntimeError('Gradle checksum mismatch')
    part.replace(path)
dest=ROOT/'.tools'
with zipfile.ZipFile(path) as z:
    for entry in z.infolist():
        if not (dest/entry.filename).resolve().is_relative_to(dest.resolve()):raise RuntimeError('Unsafe archive path')
    z.extractall(dest)
print(f'Installed Gradle {version}; sha256 {expected}')
