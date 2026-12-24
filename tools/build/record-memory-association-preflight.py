"""Freeze the failed MEM-006 build preflight; never count it as model validation."""
from datetime import datetime
from pathlib import Path
import ctypes
import hashlib
import json
import shutil

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / 'evals/modules/MEM/evidence-progress/association-preflight'


def digest(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n', encoding='utf8')


class MemoryStatus(ctypes.Structure):
    _fields_ = [('length', ctypes.c_ulong), ('load', ctypes.c_ulong)] + [
        (name, ctypes.c_ulonglong) for name in
        ['physical_total', 'physical_free', 'commit_limit', 'commit_free',
         'virtual_total', 'virtual_free', 'extended_virtual_free']
    ]


def main():
    if OUT.exists():
        raise SystemExit('Frozen preflight exists; record the next run separately.')
    failed = ROOT / '.local/1116-memory-association-actual.log'
    text = failed.read_text(encoding='utf8')
    assert 'os error 1455' in text and 'could not compile' in text
    node = ROOT / '.local/1116-pi-settings-node.log'
    assert '# pass 19' in node.read_text(encoding='utf8')
    assert '# fail 0' in node.read_text(encoding='utf8')
    memory = MemoryStatus()
    memory.length = ctypes.sizeof(memory)
    read_memory = ctypes.windll.kernel32.GlobalMemoryStatusEx
    read_memory.argtypes = [ctypes.POINTER(MemoryStatus)]
    read_memory.restype = ctypes.c_int
    if not read_memory(ctypes.byref(memory)):
        raise ctypes.WinError()
    inputs = [
        ('microsoft-PowerToys/doc/specs/FancyZones-DCR.md', 'related',
         'a28a1abe3cda24c6a1fe75b000561d5f32081aa6cd445f1286b11d486a1b2af3'),
        ('microsoft-PowerToys/doc/specs/readme.md', 'unrelated',
         '65dd360d959d8960f19cf4415638ded2ce520e5919581c78dd878d9f6e1b5d5c'),
        ('microsoft-terminal/doc/specs/issue-1043 - Set the initial position of the Terminal/spec.md',
         'unrelated', '64e0f05d8ab2e996e1a8ace33e304a43cb83af061c31e4262a25433dcfa1ece5'),
    ]
    manifest = []
    for relative, group, expected in inputs:
        file = ROOT / 'data/public/raw' / relative
        assert digest(file) == expected, relative
        manifest.append({'path': relative, 'group': group, 'sha256': expected,
                         'bytes': file.stat().st_size, 'public': True})
    sources = [
        'crates/app-runtime/src/desktop_imported_memory_tests.rs',
        'crates/app-runtime/src/desktop_root.rs', 'crates/memory/src/imported.rs',
        'apps/windows/src/features/settings/LlmSettingsPane.tsx',
        'workers/agent/model-routing.mjs',
        'tools/build/record-memory-association-preflight.py',
    ]
    OUT.mkdir(parents=True)
    shutil.copyfile(failed, OUT / 'compile-failure.log')
    shutil.copyfile(node, OUT / 'pi-node-regression.log')
    shutil.copyfile(ROOT / '.local/1116-pi-settings-boundaries.log', OUT / 'boundaries.log')
    write(OUT / 'public-inputs.json', manifest)
    write(OUT / 'source-sha256.json', {path: digest(ROOT / path) for path in sources})
    metrics = {
        'recorded_at': datetime.now().astimezone().isoformat(),
        'task': 'MEM-006', 'status': 'in_progress', 'compiled': False,
        'new_quality_tests_executed': 0, 'new_actual_model_requests': 0,
        'intended_model': 'gpt-6.1-sol', 'intended_provider': 'openai-codex',
        'public_work_documents': 3, 'authored_source_controls': 4,
        'prior_catalog_and_confirmed_budget_are_authored_controls': True,
        'independent_pi_node_tests_passed': 19,
        'compiler_failure': 'Windows commit exhaustion; rlib mmap os error 1455',
        'windows_commit_limit_bytes': memory.commit_limit,
        'windows_commit_free_bytes': memory.commit_free,
        'windows_physical_free_bytes': memory.physical_free,
        'limits': [
            'Preflight evidence only; V1/V2/V3 acceptance remains pending.',
            'Node checks are routing/protocol/admission regressions, not new live model quality tests.',
            'Memory snapshot is taken when this recorder runs, after the failed compile.',
            'Source hashes include later uncompiled test additions, not a successful build or an exact failed-build snapshot.',
            'No user process was stopped and no Windows pagefile setting was changed.',
        ],
    }
    write(OUT / 'metrics.json', metrics)
    print(json.dumps(metrics, ensure_ascii=False))


if __name__ == '__main__':
    main()
