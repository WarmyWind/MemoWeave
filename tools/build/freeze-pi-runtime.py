"""Pin the private verified Node and current Pi worker installation inputs."""
from pathlib import Path
import hashlib, json
ROOT = Path(__file__).resolve().parents[2]
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()
paths = [
    'workers/agent/package-lock.json',
    'workers/agent/probe.mjs',
    'workers/agent/host.mjs',
    'workers/agent/protocol.mjs',
    'workers/agent/model-routing.mjs',
    'workers/agent/catalog.mjs',
    'workers/agent/proxy.mjs',
    'workers/agent/oauth.mjs',
    'workers/agent/failure-diagnostics.mjs',
    'workers/agent/text-buffer.mjs',
    'workers/agent/node_modules/@earendil-works/pi-ai/package.json',
    'workers/agent/node_modules/@earendil-works/pi-agent-core/package.json',
    'workers/agent/node_modules/undici/package.json',
]
for name in ['pi-ai', 'pi-agent-core']:
    assert json.loads((ROOT / f'workers/agent/node_modules/@earendil-works/{name}/package.json').read_text(encoding='utf8'))['version'] == '1.10.0'
value = {'schema_version': 1, 'pi_version': '1.10.0', 'node_version': '22.23.5', 'node_sha256': sha(ROOT / '.tools/agent-node/node.exe'), 'files': {p: sha(ROOT / p) for p in paths}}
(ROOT / 'specs/models/pi-runtime.json').write_text(json.dumps(value, indent=2) + '\n', encoding='utf8')
print(json.dumps({'pi_version': '1.10.0', 'node_version': '22.23.5', 'files': len(paths)}))
