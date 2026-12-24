"""Current installed external harness/auth/protocol metadata only. Never starts a model turn."""
import json
import sys
import tempfile
from agy_acp import bound_agy_executable, open_agy_acp
from codex_appserver import executable_metadata, open_appserver, ProtocolFailure, bound_executable
from hermes_cli import bound_hermes_executable, open_hermes
from pi_rpc import bound_pi_executable, open_pi_rpc


_DESC_KEYS = (
    'backend_id', 'harness_version', 'protocol_sha256',
    'model_provider', 'model', 'data_route', 'capabilities',
)


def _wire_descriptor(desc):
    return {k: desc[k] for k in _DESC_KEYS if k in desc}


def _wire_models(desc):
    raw = desc.get('available_models') if isinstance(desc, dict) else None
    if not isinstance(raw, list):
        return []
    out = []
    for item in raw[:64]:
        if not isinstance(item, dict):
            continue
        prov = str(item.get('provider') or '').strip()
        mid = str(item.get('id') or '').strip()
        if not prov or not mid or prov == 'unknown' or mid == 'unknown':
            continue
        lbl = str(item.get('label') or item.get('name') or mid).strip() or mid
        out.append({'provider': prov[:256], 'id': mid[:256], 'label': lbl[:256]})
    return out


def _opt_str(payload, key):
    val = payload.pop(key, None)
    if val is None or val == '':
        return None
    if not isinstance(val, str):
        raise ProtocolFailure('invalid_binding')
    return val.strip() or None


def main():
    result = {'schema_version': 1, 'backend': None, 'configuration_sha256': None, 'executable': None, 'code': None, 'model_send': False}
    server = None
    try:
        raw = sys.stdin.buffer.readline(65537)
        if len(raw) > 65536:
            raise ProtocolFailure('invalid_binding')
        payload = json.loads(raw) if raw.strip() else None
        harness = 'codex'
        binding_input = None
        provider = model = thinking = reasoning = None
        if isinstance(payload, dict):
            harness = payload.pop('harness', 'codex')
            if harness not in ('codex', 'agy', 'pi', 'hermes'):
                raise ProtocolFailure('unsupported_harness')
            provider = _opt_str(payload, 'provider')
            model = _opt_str(payload, 'model')
            thinking = _opt_str(payload, 'thinking')
            reasoning = _opt_str(payload, 'reasoning')
            if payload:
                binding_input = payload
        elif payload is not None:
            raise ProtocolFailure('invalid_binding')

        if harness == 'agy':
            binding = bound_agy_executable(binding_input)
            executable = binding['executable']
            with tempfile.TemporaryDirectory(prefix='MemoWeave-agy-handshake-', ignore_cleanup_errors=True) as work:
                try:
                    server = open_agy_acp(executable, work)
                    descriptor = server.start_thread(work, mode='read_only')
                    bound_agy_executable(binding)
                    result.update(backend=_wire_descriptor(descriptor), configuration_sha256=server.configuration_sha256, executable=binding)
                finally:
                    if server:
                        server.close()
        elif harness == 'pi':
            binding = bound_pi_executable(binding_input)
            executable = binding['executable']
            eff_thinking = thinking if thinking is not None else reasoning
            with tempfile.TemporaryDirectory(prefix='MemoWeave-pi-handshake-', ignore_cleanup_errors=True) as work:
                try:
                    server = open_pi_rpc(executable, work, provider=provider, model=model, thinking=eff_thinking, offline=True)
                    descriptor = server.start_thread(work, mode='read_only', provider=provider, model=model, thinking=eff_thinking)
                    bound_pi_executable(binding)
                    result.update(backend=_wire_descriptor(descriptor), configuration_sha256=server.configuration_sha256, executable=binding)
                    models = _wire_models(descriptor)
                    if models:
                        result['available_models'] = models
                finally:
                    if server:
                        server.close()
        elif harness == 'hermes':
            binding = bound_hermes_executable(binding_input)
            executable = binding['executable']
            eff_reasoning = reasoning if reasoning is not None else thinking
            with tempfile.TemporaryDirectory(prefix='MemoWeave-hermes-handshake-', ignore_cleanup_errors=True) as work:
                try:
                    server = open_hermes(executable, work, provider=provider, model=model, reasoning=eff_reasoning)
                    descriptor = server.start_thread(work, mode='read_only', provider=provider, model=model, reasoning=eff_reasoning)
                    bound_hermes_executable(binding)
                    result.update(backend=_wire_descriptor(descriptor), configuration_sha256=server.configuration_sha256, executable=binding)
                    models = _wire_models(descriptor)
                    if models:
                        result['available_models'] = models
                finally:
                    if server:
                        server.close()
        else:
            binding = bound_executable(binding_input)
            executable = binding['executable']
            metadata = executable_metadata(executable)
            with tempfile.TemporaryDirectory(prefix='MemoWeave-codex-handshake-', ignore_cleanup_errors=True) as work:
                try:
                    server = open_appserver(executable, work)
                    descriptor = server.start_thread(work)
                    descriptor.update(metadata)
                    bound_executable(binding)
                    result.update(backend=_wire_descriptor(descriptor), configuration_sha256=server.configuration_sha256, executable=binding)
                finally:
                    if server:
                        server.close()
    except ProtocolFailure as error:
        result.update(backend=None, configuration_sha256=None, code=error.code)
        if getattr(error, 'detail', None):
            result['detail'] = error.detail
    except (OSError, ValueError, KeyError, TypeError):
        result.update(backend=None, configuration_sha256=None, code='handshake_unavailable')
    print(json.dumps(result, separators=(',', ':')), flush=True)


if __name__ == '__main__':
    sys.stdout.reconfigure(encoding='utf8')
    main()
