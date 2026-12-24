"""Build only original private MemoWeave skill resources; no installers or downloads."""
from pathlib import Path
import hashlib
import json

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'resources/agent-skills'
requirements = {
    'memory-review': (['memory_search', 'read_memory_source'], []),
    'document-check': (['list_session_documents', 'read_session_document'], []),
    'file-draft': (['write_markdown'], ['write_docx', 'memory_search', 'select_preparation_task']),
    'work-brief': (['list_session_documents', 'read_session_document'], ['memory_search', 'read_memory_source', 'write_markdown', 'write_docx']),
    'browser-check': (['read_selected_window'], ['observe_window_controls', 'act_on_window_control']),
    'work-report': (['memory_search', 'read_memory_source'], ['write_markdown', 'write_docx']),
    'workspace-control': (['memory_search'], ['read_memory_source']),
}
skills = []
for name, (required, optional) in requirements.items():
    path = OUT / name / 'SKILL.md'
    text = path.read_text(encoding='utf8')
    description = next(l[len('description: '):] for l in text.splitlines() if l.startswith('description: '))
    skills.append({'name': name, 'version': '1.0.1' if name == 'file-draft' else '1.0.0', 'description': description,
                   'source': f'project:resources/agent-skills/{name}/SKILL.md',
                   'required_tools': required, 'optional_tools': optional,
                   'instructions_sha256': hashlib.sha256(text.encode('utf8')).hexdigest(), 'instructions': text})
value = {'schema_version': 1, 'package': 'memoweave-builtins', 'version': '1.1.0',
         'license': 'UNLICENSED', 'license_text': (OUT / 'LICENSE.txt').read_text(encoding='utf8'),
         'source_revision': 'memoweave-original-2026-11-21-v3', 'skills': skills}
data = (json.dumps(value, ensure_ascii=False, indent=2) + '\n').encode('utf8')
(OUT / 'bundle.json').write_bytes(data)
(OUT / 'bundle.sha256').write_text(hashlib.sha256(data).hexdigest() + '\n', encoding='ascii')
print(json.dumps({'package': value['package'], 'skills': len(skills), 'bytes': len(data), 'sha256': hashlib.sha256(data).hexdigest()}))
