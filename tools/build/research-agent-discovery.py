"""Pin primary external-Agent references, keeping downloaded source copies private."""
from pathlib import Path
import hashlib
import json
import urllib.request
import truststore

truststore.inject_into_ssl()
ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / '.local/research-agent-discovery'


def get(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'MemoWeave-metadata-research'})
    with urllib.request.urlopen(request, timeout=30) as response:
        body = response.read(4 * 1024 * 1024 + 1)
    assert len(body) <= 4 * 1024 * 1024
    return body


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    commit = json.loads(get('https://api.github.com/repos/deepseek-ai/deepseek-harness/commits/master'))['sha']
    references = []
    for name, url in [
        ('claude-headless.html', 'https://code.claude.com/docs/en/headless'),
        ('opencode-cli.html', 'https://opencode.ai/docs/cli/'),
        ('deepseek-harness-cli.md', f'https://raw.githubusercontent.com/deepseek-ai/deepseek-harness/{commit}/docs/cli-help.md'),
    ]:
        body = get(url)
        (OUT / name).write_bytes(body)
        references.append({'file': name, 'url': url, 'sha256': hashlib.sha256(body).hexdigest(), 'bytes': len(body)})
    result = {'read_date': '2026-11-15', 'references': references, 'deepseek_harness_commit': commit,
              'DSH_identity': 'Vendor DeepSeek Harness is the documented candidate; matching the dsh command name alone does not verify vendor identity.',
              'installed_probe': 'Actual local executable and generated public Codex protocol hashes are separately recorded in the delivery evidence.',
              'limits': 'Metadata discovery only. No upstream code installed/copied into the product; no Claude/DSH/OpenCode adapter or three-mode execution support inferred from documentation.'}
    (ROOT / 'specs/agent/external-agent-research.json').write_text(json.dumps(result, indent=2)+'\n', encoding='utf8')
    print(json.dumps({'references': len(references), 'dsh_commit': commit}))


if __name__ == '__main__':
    main()
