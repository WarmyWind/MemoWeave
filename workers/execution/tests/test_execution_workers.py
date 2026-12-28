"""Consolidated zero-API unit tests for MemoWeave execution workers (Pi, Hermes, Codex, AGY, MCP).

Consolidated from Round 28, Round 29, and Round 30 verification suites into a permanent
version-controlled unittest suite (`python -m unittest discover -s workers/execution/tests`).
Zero external LLM calls, zero live session leaks.
"""
import hashlib
import http.server
import json
import os
from pathlib import Path
import queue
import shutil
import socketserver
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[3]
EXEC_DIR = ROOT / 'workers' / 'execution'
if str(EXEC_DIR) not in sys.path:
    sys.path.insert(0, str(EXEC_DIR))

import agy_acp
import bridge
import codex_appserver
import discover
import handshake
import hermes_cli
import memoweave_kb_cli
import memoweave_mcp
import pi_rpc
import process_job
from codex_appserver import ProtocolFailure


def _readline_with_timeout(stream, timeout=15.0):
    """Read one line from a pipe with an explicit timeout so a stuck child can never hang CI."""
    box = []
    err = []

    def _read():
        try:
            box.append(stream.readline())
        except Exception as exc:
            err.append(exc)

    t = threading.Thread(target=_read, daemon=True)
    t.start()
    t.join(timeout=timeout)
    if t.is_alive():
        raise TimeoutError(f'subprocess stdout readline timed out after {timeout}s')
    if err:
        raise err[0]
    return box[0] if box else b''


FAKE_PI_JS = r'''
const fs = require('fs');
const args = process.argv.slice(2);
if (args.includes('--version')) {
  process.stderr.write('0.74.2\n');
  process.exit(0);
}
if (args[0] === 'auth' && args[1] === 'check') {
  if (args.includes('--no-refresh')) {
    process.stdout.write(JSON.stringify({ status: 'ready', provider: 'google-ai-ultra', authType: 'oauth', staleNoRefresh: true }) + '\n');
    process.exit(0);
  }
  const am = process.env.FAKE_PI_AUTH || 'ready';
  if (am === 'expired') {
    process.stdout.write(JSON.stringify({ status: 'not_ready', provider: 'google-ai-ultra', authType: 'oauth', reason: 'invalid_grant' }) + '\n');
    process.exit(1);
  }
  if (am === 'invalid_state') {
    process.stdout.write(JSON.stringify({ status: 'invalid', provider: 'google-ai-ultra', reason: 'invalid_state' }) + '\n');
    process.exit(2);
  }
  if (am === 'network_offline') {
    process.stdout.write(JSON.stringify({ status: 'invalid', provider: 'google-ai-ultra', reason: 'fetch failed: ECONNREFUSED' }) + '\n');
    process.exit(2);
  }
  if (am === 'slow_timeout') {
    setTimeout(() => process.exit(0), 5000);
    return;
  }
  if (am === 'missing') {
    process.stdout.write(JSON.stringify({ status: 'not_ready', provider: 'openai', authType: 'api_key' }) + '\n');
    process.exit(1);
  }
  process.stdout.write(JSON.stringify({ status: 'ready', provider: 'google-ai-ultra', authType: 'oauth' }) + '\n');
  process.exit(0);
}
const path = require('path');
const cfgFile = path.join(__dirname, 'fake_pi_cfg.json');
const cfg = fs.existsSync(cfgFile) ? JSON.parse(fs.readFileSync(cfgFile, 'utf8')) : {};
const mode = process.env.FAKE_PI_MODE || cfg.mode || 'ok';
const logPath = process.env.FAKE_PI_LOG || cfg.log || '';
const log = (obj) => { if (logPath) fs.appendFileSync(logPath, JSON.stringify(obj) + '\n'); };
log({ event: 'started', args, telemetry: process.env.PI_TELEMETRY, offline: process.env.PI_OFFLINE });
const send = (obj) => process.stdout.write(JSON.stringify(obj) + '\n');
let currentModel = { id: 'unknown', provider: 'unknown', name: 'unknown' };
let thinking = 'off';
let abortTimer = null;
let buf = Buffer.alloc(0);
process.stdin.on('data', (chunk) => {
  buf = Buffer.concat([buf, chunk]);
  while (true) {
    const idx = buf.indexOf(0x0a);
    if (idx < 0) break;
    const raw = buf.slice(0, idx).toString('utf8').replace(/\r$/, '');
    buf = buf.slice(idx + 1);
    if (!raw) continue;
    const cmd = JSON.parse(raw);
    log({ event: 'cmd', cmd });
    if (cmd.type === 'get_state') {
      send({ id: cmd.id, type: 'response', command: 'get_state', success: true,
        data: { model: currentModel, thinkingLevel: thinking, isStreaming: false, sessionId: 'pi-test-1' } });
    } else if (cmd.type === 'get_available_models') {
      const models = mode === 'noauth' ? [] : [
        { provider: 'openai', id: 'gpt-5', name: 'GPT-5' },
        { provider: 'google-ai-ultra', id: 'gemini-4-neon', name: 'Gemini 4 Neon' },
      ];
      send({ id: cmd.id, type: 'response', command: 'get_available_models', success: true, data: { models } });
    } else if (cmd.type === 'set_model') {
      currentModel = { provider: cmd.provider, id: cmd.modelId, name: cmd.modelId };
      send({ id: cmd.id, type: 'response', command: 'set_model', success: true, data: currentModel });
    } else if (cmd.type === 'set_thinking_level') {
      thinking = cmd.level;
      send({ id: cmd.id, type: 'response', command: 'set_thinking_level', success: true });
    } else if (cmd.type === 'new_session') {
      send({ id: cmd.id, type: 'response', command: 'new_session', success: true, data: { cancelled: false } });
    } else if (cmd.type === 'prompt') {
      send({ id: cmd.id, type: 'response', command: 'prompt', success: true });
      if (mode === 'thinking_work') {
        send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_start' } });
        send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_delta', delta: 'Plan A. ' } });
        send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_delta', delta: 'Check B.' } });
        send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_end' } });
        send({ type: 'message_update', assistantMessageEvent: { type: 'text_delta', delta: 'Final answer' } });
        const msg = { role: 'assistant', content: [{ type: 'text', text: 'Final answer' }], stopReason: 'stop', usage: { input: 12, output: 6 } };
        send({ type: 'message_end', message: msg });
        send({ type: 'agent_end', messages: [msg] });
      } else if (mode === 'thinking_json') {
        const body = JSON.stringify({ status: 'draft', draft: { schema_version: 1, title: 'T', blocks: [{ kind: 'paragraph', text: 'CleanJSON', sources: [] }], source_index: [] }, question: null });
        send({ type: 'message_update', assistantMessageEvent: { type: 'thinking_delta', delta: 'Not valid json {{{' } });
        send({ type: 'message_update', assistantMessageEvent: { type: 'text_delta', delta: body } });
        const msg = { role: 'assistant', content: [{ type: 'text', text: body }], stopReason: 'stop', usage: { input: 14, output: 8 } };
        send({ type: 'message_end', message: msg });
        send({ type: 'agent_end', messages: [msg] });
      } else if (mode === 'hang') {
        send({ type: 'agent_start' });
        abortTimer = setTimeout(() => send({ type: 'agent_end', messages: [] }), 15000);
      } else if (mode === 'tool') {
        send({ type: 'agent_start' });
        send({ type: 'tool_execution_start', toolCallId: 'tc-1', toolName: 'bash', args: { command: 'echo hi' } });
        send({ type: 'tool_execution_end', toolCallId: 'tc-1', toolName: 'bash', result: { content: [] }, isError: false });
        send({ type: 'message_update', assistantMessageEvent: { type: 'text_delta', delta: 'Done!' } });
        const msg = { role: 'assistant', content: [{ type: 'text', text: 'Done!' }], stopReason: 'stop', usage: { input: 10, output: 5 } };
        send({ type: 'message_end', message: msg });
        send({ type: 'agent_end', messages: [msg] });
      } else if (mode === 'json') {
        const body = JSON.stringify({ status: 'draft', draft: { schema_version: 1, title: 'T', blocks: [{ kind: 'paragraph', text: 'A\u2028B', sources: [] }], source_index: [] }, question: null });
        send({ type: 'message_update', assistantMessageEvent: { type: 'text_delta', delta: body } });
        const msg = { role: 'assistant', content: [{ type: 'text', text: body }], stopReason: 'stop', usage: { input: 20, output: 12 } };
        send({ type: 'message_end', message: msg });
        send({ type: 'agent_end', messages: [msg] });
      }
    } else if (cmd.type === 'abort') {
      if (abortTimer) clearTimeout(abortTimer);
      send({ id: cmd.id, type: 'response', command: 'abort', success: true });
      send({ type: 'agent_end', messages: [{ role: 'assistant', content: [], stopReason: 'aborted' }] });
    }
  }
});
process.stdin.on('end', () => {
  log({ event: 'eof' });
  setTimeout(() => process.exit(0), 20);
});
'''


FAKE_HERMES_PY = r'''
import json, os, sys, time
from pathlib import Path
args = sys.argv[1:]
log_path = os.environ.get('FAKE_HERMES_LOG', '')
mode = os.environ.get('FAKE_HERMES_MODE', 'ok')
def log(obj):
    if log_path:
        with open(log_path, 'a', encoding='utf8') as f:
            f.write(json.dumps(obj) + '\n')
usage_file = None
if len(args) >= 2 and args[0] == '--usage-file':
    usage_file = args[1]
    args = args[2:]
log({'args': args, 'home': os.environ.get('HERMES_HOME', '')})
if args == ['--version']:
    print('Hermes Agent v1.0.2 (2026.9.24) · stable')
    sys.exit(0)
if args == ['status']:
    if mode == 'noauth':
        print('  Model:        (not set)\n  Provider:     not configured\n')
    else:
        print('\x1b[36m  Model:        gemini-4-neon\x1b[0m\n  Provider:     Google AI Ultra plan\n  Providers:    ChatGPT or Codex Subscription, Google AI Ultra plan\n')
    sys.exit(0)
if args == ['auth', 'list']:
    if mode == 'noauth':
        print('No credentials configured.')
    else:
        print('google-ai-ultra (1 credentials):\n  #1 user@example.com oauth id=abc\n')
    sys.exit(0)
if len(args) == 4 and args[:3] == ['sessions', 'discard', '--yes']:
    Path(log_path + '.discarded').write_text(args[3], encoding='utf8')
    log({'discarded': args[3]})
    sys.exit(0)
if len(args) == 4 and args[:3] == ['sessions', 'delete', '--yes']:
    if mode == 'needs_discard' and not Path(log_path + '.discarded').is_file():
        print(f"Cannot delete session '{args[3]}': a turn was lost. Acknowledge it first with: hermes sessions discard {args[3]}")
        sys.exit(1)
    log({'deleted': args[3]})
    sys.exit(0)
if args and args[0] == 'chat':
    prompt = sys.stdin.read()
    log({'prompt': prompt})
    sid = 'local-test-session-1234'
    print(json.dumps({'type': 'system', 'subtype': 'init', 'model': 'gemini-4-neon', 'session_id': ''}), flush=True)
    print(f'Session: {sid}', file=sys.stderr, flush=True)
    if mode == 'hang':
        time.sleep(15)
        sys.exit(0)
    if mode == 'tool':
        print(json.dumps({'type': 'tool_use', 'tool_call_id': 'c1', 'name': 'terminal', 'input': {'command': 'dir'}}), flush=True)
        print(json.dumps({'type': 'tool_result', 'tool_call_id': 'c1', 'name': 'terminal', 'output': 'ok', 'is_error': False}), flush=True)
        print(json.dumps({'type': 'text', 'text': 'All done'}), flush=True)
        print(json.dumps({'type': 'result', 'session_id': sid, 'exit_code': 0, 'text': 'All done', 'tokens': {'input': 11, 'output': 7, 'total': 18}}), flush=True)
        sys.exit(0)
    if usage_file:
        Path(usage_file).write_text(json.dumps({'session_id': sid, 'input_tokens': 15, 'output_tokens': 9}), encoding='utf8')
    print(json.dumps({'type': 'text', 'text': 'OK'}), flush=True)
    print(json.dumps({'type': 'result', 'session_id': '', 'exit_code': 0, 'text': 'OK'}), flush=True)
    sys.exit(0)
sys.exit(2)
'''


class EnvTests(unittest.TestCase):
    def test_child_env_forwards_pi_hermes_not_secrets(self):
        with mock.patch.dict(os.environ, {
            'HERMES_HOME': r'C:\tmp\h',
            'PI_CODING_AGENT_DIR': r'C:\tmp\p',
            'PI_TELEMETRY': '0',
            'PI_OFFLINE': '1',
            'PI_GOOGLE_AI_ULTRA_CLIENT': 'should-not-forward',
        }, clear=False):
            env = process_job.child_environment()
            self.assertEqual(env.get('HERMES_HOME'), r'C:\tmp\h')
            self.assertEqual(env.get('PI_CODING_AGENT_DIR'), r'C:\tmp\p')
            self.assertEqual(env.get('PI_TELEMETRY'), '0')
            self.assertEqual(env.get('PI_OFFLINE'), '1')
            self.assertNotIn('PI_GOOGLE_AI_ULTRA_CLIENT', env)


class PiRpcTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='mw-test-pi-'))
        self.cli_js = self.tmp / 'node_modules' / '@earendil-works' / 'pi-coding-agent' / 'dist' / 'cli.js'
        self.cli_js.parent.mkdir(parents=True)
        self.cli_js.write_text(FAKE_PI_JS, encoding='utf8')
        self.cmd = self.tmp / 'pi.cmd'
        self.cmd.write_text(
            '@echo off\r\nnode "%~dp0\\node_modules\\@earendil-works\\pi-coding-agent\\dist\\cli.js" %*\r\n',
            encoding='utf8',
        )
        self.log = self.tmp / 'pi.log'

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _run_env(self, mode):
        orig = pi_rpc._pi_env
        def wrapped(*, offline=False):
            env = orig(offline=offline)
            env['FAKE_PI_MODE'] = mode
            env['FAKE_PI_LOG'] = str(self.log)
            return env
        return mock.patch.object(pi_rpc, '_pi_env', side_effect=wrapped)

    def _events(self):
        if not self.log.is_file():
            return []
        return [json.loads(line) for line in self.log.read_text(encoding='utf8').splitlines() if line.strip()]

    def test_launch_and_binding(self):
        node_exe, script = pi_rpc.resolve_pi_launch(str(self.cmd))
        self.assertTrue(node_exe.lower().endswith('.exe'))
        self.assertEqual(Path(script), self.cli_js.resolve())
        b = pi_rpc.executable_binding(str(self.cmd))
        self.assertEqual(b['executable'], str(self.cli_js.resolve()))
        self.assertEqual(b['executable_sha256'], hashlib.sha256(self.cli_js.read_bytes()).hexdigest())
        self.assertEqual(pi_rpc.bound_pi_executable({'executable': str(self.cmd), 'executable_sha256': b['executable_sha256']}), b)
        with self.assertRaises(ProtocolFailure) as ctx:
            pi_rpc.bound_pi_executable({'executable': str(self.cli_js), 'executable_sha256': '0' * 64})
        self.assertEqual(ctx.exception.code, 'executable_changed')
        with self.assertRaises(ProtocolFailure):
            pi_rpc.resolve_pi_launch(r'\\server\share\pi.cmd')
        self.assertEqual(discover.normal_executable(str(self.cmd), ('.exe', '.cmd', '.ps1', '.js')), self.cmd.resolve())
        with self.assertRaises(ValueError):
            discover.normal_executable(str(self.cmd))

    def test_official_pi_112_managed_install_shims_bundle_cli_and_pi_node(self):
        # 1. Official Windows managed installer layout: %USERPROFILE%\.pi\agent\bin\{pi.cmd,pi.ps1,pi-launcher.js}
        managed_root = Path(tempfile.mkdtemp(prefix='mw-test-pi-managed-'))
        try:
            managed_bin = managed_root / '.pi' / 'agent' / 'bin'
            managed_bin.mkdir(parents=True)
            launcher = managed_bin / 'pi-launcher.js'
            launcher.write_text(FAKE_PI_JS, encoding='utf8')
            pi_cmd = managed_bin / 'pi.cmd'
            pi_cmd.write_text('@echo off\r\n"node.exe" "%~dp0pi-launcher.js" %*\r\n', encoding='utf8')
            pi_ps1 = managed_bin / 'pi.ps1'
            pi_ps1.write_text(
                '$basedir = Split-Path -Parent $MyInvocation.MyCommand.Definition\r\n'
                '$launcher = Join-Path $basedir "pi-launcher.js"\r\n'
                '& node $launcher @args\r\n',
                encoding='utf8',
            )

            self.assertEqual(pi_rpc._resolve_shim_script(pi_cmd), launcher.resolve())
            self.assertEqual(pi_rpc._resolve_shim_script(pi_ps1), launcher.resolve())
            self.assertEqual(Path(pi_rpc.resolve_pi_launch(str(pi_cmd))[1]), launcher.resolve())
            self.assertEqual(Path(pi_rpc.resolve_pi_launch(str(pi_ps1))[1]), launcher.resolve())
            self.assertEqual(
                discover.normal_executable(str(pi_ps1), ('.exe', '.cmd', '.ps1', '.js', '.mjs', '.cjs')),
                pi_ps1.resolve(),
            )

            # Fallback discovery via USERPROFILE\.pi\agent\bin when pi is not on PATH
            with mock.patch.object(pi_rpc.shutil, 'which', return_value=None), \
                 mock.patch.dict(os.environ, {
                     'USERPROFILE': str(managed_root),
                     'APPDATA': str(managed_root / 'empty-appdata'),
                     'PI_CODING_AGENT_DIR': '',
                 }, clear=False):
                self.assertEqual(Path(pi_rpc.default_pi_executable()), launcher.resolve())

            # Custom PI_CODING_AGENT_DIR/bin takes precedence over USERPROFILE\.pi\agent\bin
            custom_agent = managed_root / 'custom-pi'
            custom_launcher = custom_agent / 'bin' / 'pi-launcher.js'
            custom_launcher.parent.mkdir(parents=True)
            custom_launcher.write_text(FAKE_PI_JS, encoding='utf8')
            with mock.patch.object(pi_rpc.shutil, 'which', return_value=None), \
                 mock.patch.dict(os.environ, {
                     'USERPROFILE': str(managed_root),
                     'APPDATA': str(managed_root / 'empty-appdata'),
                     'PI_CODING_AGENT_DIR': str(custom_agent),
                 }, clear=False):
                self.assertEqual(Path(pi_rpc.default_pi_executable()), custom_launcher.resolve())

            # 2. Pi 1.12.0 npm layout: dist/bundle/cli.js and package.json bin.pi fallback
            npm_dir = managed_root / 'npm-bundle'
            bundle_cli = npm_dir / 'node_modules' / '@earendil-works' / 'pi-coding-agent' / 'dist' / 'bundle' / 'cli.js'
            bundle_cli.parent.mkdir(parents=True)
            bundle_cli.write_text(FAKE_PI_JS, encoding='utf8')
            npm_cmd = npm_dir / 'pi.cmd'
            npm_cmd.write_text('@echo off\r\n', encoding='utf8')
            self.assertEqual(pi_rpc._resolve_shim_script(npm_cmd), bundle_cli.resolve())

            npm_pkg_dir = managed_root / 'npm-pkgbin'
            pkg_root = npm_pkg_dir / 'node_modules' / '@earendil-works' / 'pi-coding-agent'
            custom_entry = pkg_root / 'dist' / 'v2' / 'entry.mjs'
            custom_entry.parent.mkdir(parents=True)
            custom_entry.write_text(FAKE_PI_JS, encoding='utf8')
            (pkg_root / 'package.json').write_text(
                json.dumps({'name': '@earendil-works/pi-coding-agent', 'bin': {'pi': './dist/v2/entry.mjs'}}),
                encoding='utf8',
            )
            self.assertEqual(pi_rpc._resolve_package_cli(npm_pkg_dir), custom_entry.resolve())

            # 3. Official managed Node runtime: %LOCALAPPDATA%\pi-node\current\node.exe
            fake_local = managed_root / 'localappdata'
            pi_node = fake_local / 'pi-node' / 'current' / 'node.exe'
            pi_node.parent.mkdir(parents=True)
            pi_node.write_bytes(b'MZ')
            with mock.patch.object(pi_rpc.shutil, 'which', return_value=None), \
                 mock.patch.object(pi_rpc, '_node_version', side_effect=lambda p: (22, 23, 5) if Path(p).resolve() == pi_node.resolve() else None), \
                 mock.patch.dict(os.environ, {
                     'MEMOWEAVE_NODE_EXE': '',
                     'LOCALAPPDATA': str(fake_local),
                     'USERPROFILE': str(managed_root),
                 }, clear=False):
                self.assertEqual(Path(pi_rpc._find_node_executable()), pi_node.resolve())
        finally:
            shutil.rmtree(managed_root, ignore_errors=True)

    def test_noauth_and_eof_close(self):
        with self._run_env('noauth'):
            srv = pi_rpc.open_pi_rpc(str(self.cmd), str(self.tmp), offline=True)
            try:
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv.start_thread(str(self.tmp), mode='read_only')
                self.assertEqual(ctx.exception.code, 'missing_authentication')
            finally:
                srv.close()
        events = self._events()
        started = [e for e in events if e['event'] == 'started'][0]
        self.assertIn('--no-session', started['args'])
        self.assertIn('--no-tools', started['args'])
        self.assertEqual(started['telemetry'], '0')
        self.assertTrue(any(e['event'] == 'eof' for e in events))

    def test_json_u2028_and_preferred_model(self):
        with self._run_env('json'):
            srv = pi_rpc.open_pi_rpc(str(self.cli_js), str(self.tmp), thinking='high')
            try:
                desc = srv.start_thread(str(self.tmp), mode='read_only')
                self.assertEqual(desc['model_provider'], 'google-ai-ultra')
                self.assertEqual(desc['model'], 'gemini-4-neon')
                self.assertEqual(desc['thinking'], 'high')
                self.assertFalse(desc['capabilities']['native_tools'])
                srv.start_turn('hi')
                out = srv.wait_turn(timeout=10, expect_json=True)
                self.assertEqual(out['draft']['blocks'][0]['text'], 'A\u2028B')
                self.assertEqual(srv.usage, {'inputTokens': 20, 'outputTokens': 12})
            finally:
                srv.close()

    def test_tools_work_mode_and_request_approval_flags(self):
        deltas, acts = [], []
        with self._run_env('tool'):
            srv = pi_rpc.open_pi_rpc(
                str(self.cli_js), str(self.tmp), allow_tools=True, execution_mode='full_access',
                provider='openai', model='gpt-5', thinking='xhigh',
                on_delta=deltas.append, on_activity=acts.append,
            )
            try:
                desc = srv.start_thread(str(self.tmp), mode='full_access')
                self.assertEqual((desc['model_provider'], desc['model'], desc['thinking']), ('openai', 'gpt-5', 'xhigh'))
                self.assertTrue(desc['capabilities']['original_file_edits'])
                srv.start_turn('run')
                ans = srv.wait_turn(timeout=10, expect_json=False)
                self.assertEqual(ans, 'Done!')
                self.assertEqual(''.join(deltas), 'Done!')
                self.assertEqual(len(srv.tool_steps), 1)
                self.assertEqual(srv.tool_steps[0]['status'], 'completed')
                self.assertEqual(len(acts), 2)
            finally:
                srv.close()
        self.log.unlink()
        with self._run_env('tool'):
            srv = pi_rpc.open_pi_rpc(str(self.cli_js), str(self.tmp), allow_tools=True, execution_mode='request_approval')
            try:
                desc = srv.start_thread(str(self.tmp), mode='request_approval')
                self.assertTrue(desc['capabilities']['native_tools'])
                self.assertFalse(desc['capabilities']['original_file_edits'])
            finally:
                srv.close()
        started = [e for e in self._events() if e['event'] == 'started'][0]
        idx = started['args'].index('--tools')
        self.assertEqual(started['args'][idx + 1], 'read,grep,find,ls')

    def test_read_only_rejects_tool_and_abort(self):
        with self._run_env('tool'):
            srv = pi_rpc.open_pi_rpc(str(self.cli_js), str(self.tmp), allow_tools=False, execution_mode='read_only')
            try:
                srv.start_thread(str(self.tmp), mode='read_only')
                srv.start_turn('run')
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv.wait_turn(timeout=10, expect_json=False)
                self.assertEqual(ctx.exception.code, 'unexpected_native_item')
            finally:
                srv.close()
        self.log.unlink()
        flag = {'alive': True}
        with self._run_env('hang'):
            srv = pi_rpc.open_pi_rpc(str(self.cli_js), str(self.tmp), live=lambda: flag['alive'])
            try:
                srv.start_thread(str(self.tmp), mode='read_only')
                srv.start_turn('slow')
                def _cancel_after_prompt():
                    deadline = time.monotonic() + 8.0
                    while time.monotonic() < deadline:
                        if any(e.get('event') == 'cmd' and e.get('cmd', {}).get('type') == 'prompt' for e in self._events()):
                            break
                        time.sleep(0.025)
                    flag['alive'] = False
                t_cancel = threading.Thread(target=_cancel_after_prompt, daemon=True)
                t_cancel.start()
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv.wait_turn(timeout=10, expect_json=False)
                t_cancel.join(timeout=2.0)
                self.assertEqual(ctx.exception.code, 'cancelled_ack_interrupted')
            finally:
                srv.close()
        cmds = [e['cmd']['type'] for e in self._events() if e['event'] == 'cmd']
        self.assertIn('abort', cmds)


class HermesCliTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='mw-test-hermes-'))
        self.script = self.tmp / 'fake_hermes.py'
        self.script.write_text(FAKE_HERMES_PY, encoding='utf8')
        self.log = self.tmp / 'hermes.log'
        self.fake_exe = Path(sys.executable).resolve()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _patch(self, mode):
        orig_jp = process_job.JobProcess
        orig_env = hermes_cli._hermes_env
        fake_exe_str = str(self.fake_exe).lower()
        script_str = str(self.script)
        def wrapped_jp(args, cwd, env, **kw):
            if args and str(Path(args[0]).resolve()).lower() == fake_exe_str:
                args = [sys.executable, script_str] + list(args[1:])
            env = dict(env)
            env['FAKE_HERMES_MODE'] = mode
            env['FAKE_HERMES_LOG'] = str(self.log)
            return orig_jp(args, cwd, env, **kw)
        def wrapped_env(*, minimal=False):
            return orig_env(minimal=minimal)
        return (
            mock.patch.object(hermes_cli, 'JobProcess', side_effect=wrapped_jp),
            mock.patch.object(hermes_cli, '_hermes_env', side_effect=wrapped_env),
        )

    def _events(self):
        if not self.log.is_file():
            return []
        return [json.loads(line) for line in self.log.read_text(encoding='utf8').splitlines() if line.strip()]

    def test_status_and_auth_list_parsers_and_home_fallback(self):
        st = hermes_cli.parse_hermes_status(
            '\x1b[1m  Model:   gemini-4-neon\x1b[0m\n  Provider: Google AI Ultra plan\n'
            '  Providers: ChatGPT or Codex Subscription, Google AI Ultra plan\n'
        )
        self.assertEqual(st, {
            'model': 'gemini-4-neon',
            'provider': 'google-ai-ultra',
            'providers': ['openai-codex', 'google-ai-ultra'],
        })
        self.assertEqual(
            hermes_cli.parse_hermes_auth_list_providers('google-ai-ultra (1 credentials):\n  #1 secret@x.com oauth\n'),
            ['google-ai-ultra'],
        )
        env_clean = {k: v for k, v in os.environ.items() if k.upper() != 'HERMES_HOME'}
        env_clean['LOCALAPPDATA'] = str(self.tmp)
        with mock.patch.dict(os.environ, env_clean, clear=True):
            self.assertEqual(hermes_cli._hermes_home(), str(self.tmp / 'hermes'))

    def test_turn_usage_file_and_session_delete(self):
        p1, p2 = self._patch('ok')
        deltas = []
        with p1, p2:
            srv = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp), reasoning='low', on_delta=deltas.append)
            try:
                desc = srv.start_thread(str(self.tmp), mode='read_only')
                self.assertEqual(desc['model_provider'], 'google-ai-ultra')
                self.assertEqual(desc['model'], 'gemini-4-neon')
                self.assertEqual(desc['reasoning'], 'low')
                srv.start_turn('Reply only: OK')
                ans = srv.wait_turn(timeout=10, expect_json=False)
                self.assertEqual(ans, 'OK')
                self.assertEqual(''.join(deltas), 'OK')
                self.assertEqual(srv.usage, {'inputTokens': 15, 'outputTokens': 9})
                self.assertEqual(srv.session_id, 'local-test-session-1234')
            finally:
                srv.close()
        self.assertTrue(any(e.get('deleted') == 'local-test-session-1234' for e in self._events()))

    def test_hermes_noauth_and_tools_and_cancel_cleanup(self):
        p1, p2 = self._patch('noauth')
        with p1, p2:
            srv = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp))
            try:
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv.start_thread(str(self.tmp), mode='read_only')
                self.assertEqual(ctx.exception.code, 'missing_authentication')
            finally:
                srv.close()
        self.log.unlink()
        acts = []
        p1, p2 = self._patch('tool')
        with p1, p2:
            srv = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp), allow_tools=True, execution_mode='full_access', on_activity=acts.append)
            try:
                srv.start_thread(str(self.tmp), mode='full_access')
                srv.start_turn('go')
                self.assertEqual(srv.wait_turn(timeout=10, expect_json=False), 'All done')
                self.assertEqual(srv.usage, {'inputTokens': 11, 'outputTokens': 7, 'totalTokens': 18})
                self.assertEqual(len(acts), 2)
                self.assertEqual(srv.tool_steps[0]['status'], 'completed')
            finally:
                srv.close()
            srv_ro = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp), allow_tools=False, execution_mode='read_only')
            try:
                srv_ro.start_thread(str(self.tmp), mode='read_only')
                srv_ro.start_turn('go')
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv_ro.wait_turn(timeout=10, expect_json=False)
                self.assertEqual(ctx.exception.code, 'unexpected_native_item')
            finally:
                srv_ro.close()
        self.log.unlink()
        flag = {'alive': True}
        p1, p2 = self._patch('hang')
        with p1, p2:
            srv = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp), live=lambda: flag['alive'])
            try:
                srv.start_thread(str(self.tmp), mode='read_only')
                srv.start_turn('slow')
                def _cancel_after_session_id():
                    deadline = time.monotonic() + 8.0
                    while time.monotonic() < deadline and not srv.session_id:
                        time.sleep(0.025)
                    flag['alive'] = False
                t_cancel = threading.Thread(target=_cancel_after_session_id, daemon=True)
                t_cancel.start()
                with self.assertRaises(ProtocolFailure) as ctx:
                    srv.wait_turn(timeout=10, expect_json=False)
                t_cancel.join(timeout=2.0)
                self.assertEqual(ctx.exception.code, 'cancelled_ack_interrupted')
            finally:
                srv.close()
        self.assertTrue(any(e.get('deleted') == 'local-test-session-1234' for e in self._events()))
        self.log.unlink()
        p1, p2 = self._patch('needs_discard')
        with p1, p2:
            srv = hermes_cli.open_hermes(str(self.fake_exe), str(self.tmp))
            try:
                srv.start_thread(str(self.tmp), mode='read_only')
                srv.start_turn('hi')
                self.assertEqual(srv.wait_turn(timeout=10, expect_json=False), 'OK')
            finally:
                srv.close()
        evs = self._events()
        self.assertTrue(any(e.get('discarded') == 'local-test-session-1234' for e in evs))
        self.assertTrue(any(e.get('deleted') == 'local-test-session-1234' for e in evs))


class R29WorkerTests(unittest.TestCase):
    def test_sanitize_error_detail_strips_secrets_and_truncates(self):
        raw = (
            '\x1b[31mError\x1b[0m: Bearer ya29.supersecret123456 '
            'api_key="sk-1234567890abcdef1234" cookie=sid=xyz123 '
            'Authorization: Basic dXNlcjpwYXNz '
            'eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3OCJ9.sig123456789'
        )
        clean = codex_appserver.sanitize_error_detail(raw)
        for leak in ('ya29.', 'sk-1234', 'xyz123', 'dXNlcjpwYXNz', 'eyJhbGci'):
            self.assertNotIn(leak, clean)
        self.assertIn('[REDACTED]', clean)
        self.assertEqual(len(codex_appserver.sanitize_error_detail('x' * 300)), 240)

    def test_pick_model_respects_settings_default_and_prefers_neon_otherwise(self):
        avail = [
            {'provider': 'google-ai-ultra', 'id': 'gemini-4-hydrogen', 'label': 'Hydrogen'},
            {'provider': 'google-ai-ultra', 'id': 'gemini-4-neon', 'label': 'Neon'},
        ]
        state = {'provider': 'google-ai-ultra', 'id': 'gemini-4-hydrogen'}
        self.assertEqual(
            pi_rpc._pick_model(avail, state, None, None, has_settings_default=False),
            ('google-ai-ultra', 'gemini-4-neon'),
        )
        self.assertEqual(
            pi_rpc._pick_model(avail, state, None, None, has_settings_default=True),
            ('google-ai-ultra', 'gemini-4-hydrogen'),
        )
        self.assertEqual(
            pi_rpc._pick_model(avail, state, 'google-ai-ultra', 'gemini-4-neon', has_settings_default=True),
            ('google-ai-ultra', 'gemini-4-neon'),
        )

    def test_settings_default_check_readonly(self):
        with tempfile.TemporaryDirectory() as td:
            with mock.patch.dict(os.environ, {'PI_CODING_AGENT_DIR': td}, clear=False):
                self.assertFalse(pi_rpc._pi_settings_has_default_model())
                (Path(td) / 'settings.json').write_text('{"lastChangelogVersion":"1.0"}', encoding='utf8')
                self.assertFalse(pi_rpc._pi_settings_has_default_model())
                (Path(td) / 'settings.json').write_text('{"defaultModel":"gemini-4-neon"}', encoding='utf8')
                self.assertTrue(pi_rpc._pi_settings_has_default_model())

    def test_tool_summary_includes_target_and_cwd_fallback_and_redacts(self):
        s1 = pi_rpc._summarize_pi_tool('1', 'ls', {}, 'running', cwd_label='exports')
        self.assertEqual(s1['summary'], 'ls: exports')
        s2 = pi_rpc._summarize_pi_tool('2', 'grep', {'pattern': '玄武', 'dir': 'exports'}, 'running')
        self.assertEqual(s2['summary'], 'grep: 玄武 (exports)')
        s3 = pi_rpc._summarize_pi_tool('3', 'read', json.dumps({'file_path': 'notes.md'}), 'running')
        self.assertEqual(s3['summary'], 'read: notes.md')
        s4 = pi_rpc._summarize_pi_tool('4', 'bash', {'command': 'curl -H "Authorization: Bearer ya29.abcdef1234567890" x'}, 'running')
        self.assertNotIn('ya29.', s4['summary'])

    def test_retry_policy_and_wire_models_passthrough(self):
        self.assertTrue(bridge._is_retryable_pi_failure(ProtocolFailure('set_thinking_level_timeout')))
        self.assertTrue(bridge._is_retryable_pi_failure(ProtocolFailure('turn_failed', '503 upstream reset')))
        self.assertTrue(bridge._is_retryable_pi_failure(ProtocolFailure('rate_limited', '429 retry later')))
        self.assertFalse(bridge._is_retryable_pi_failure(ProtocolFailure('missing_authentication')))
        self.assertFalse(bridge._is_retryable_pi_failure(ProtocolFailure('cancelled_ack_interrupted')))
        self.assertFalse(bridge._is_retryable_pi_failure(ProtocolFailure('turn_failed', 'insufficient_quota budget exceeded')))
        wm = discover._wire_models([
            {'provider': 'google-ai-ultra', 'id': 'gemini-4-neon', 'name': 'Gemini 4 Neon'},
            {'provider': 'unknown', 'id': 'x'},
        ])
        self.assertEqual(wm, [{'provider': 'google-ai-ultra', 'id': 'gemini-4-neon', 'label': 'Gemini 4 Neon'}])
        self.assertEqual(handshake._wire_models({'available_models': wm}), wm)


class _MockBridgeHandler(http.server.BaseHTTPRequestHandler):
    log = []
    expected_token = 'a' * 64

    def log_message(self, *_args):
        pass

    def do_POST(self):
        tok = self.headers.get('X-MemoWeave-Token', '')
        length = int(self.headers.get('Content-Length') or 0)
        raw = self.rfile.read(length).decode('utf8', errors='replace')
        body = json.loads(raw) if raw else {}
        self.__class__.log.append((self.path, tok, body))
        if tok != self.__class__.expected_token:
            out = json.dumps({'error': 'unauthorized'}).encode('utf8')
            self.send_response(401)
        else:
            out = json.dumps({'ok': True, 'endpoint': self.path, 'echo': body, 'items': []}, ensure_ascii=False).encode('utf8')
            self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(out)))
        self.end_headers()
        self.wfile.write(out)


class _LoopbackMock:
    def __enter__(self):
        _MockBridgeHandler.log = []
        self.srv = socketserver.TCPServer(('127.0.0.1', 0), _MockBridgeHandler)
        self.port = self.srv.server_address[1]
        self.url = f'http://127.0.0.1:{self.port}'
        self.token = _MockBridgeHandler.expected_token
        self.t = threading.Thread(target=self.srv.serve_forever, kwargs={'poll_interval': 0.05}, daemon=True)
        self.t.start()
        return self

    def __exit__(self, *_a):
        self.srv.shutdown()
        self.srv.server_close()
        self.t.join(timeout=2)


class AllHarnessRetryTests(unittest.TestCase):
    def _run_bridge_case(self, backend_id, outcomes):
        calls = {'n': 0, 'closed': 0}
        events = []
        fake_desc = {
            'backend_id': backend_id, 'harness_version': '1.2.3',
            'protocol_sha256': 'a' * 64, 'model_provider': 'google-ai-ultra',
            'model': 'gemini-4-neon', 'data_route': {'kind': 'external', 'provider_id': 'google-ai-ultra'},
            'capabilities': {'structured_drafts': True, 'ephemeral_threads': True, 'interruption': True,
                             'native_tools': True, 'original_file_edits': False,
                             'external_delivery': False, 'provider_hard_output_token_limit': False},
        }
        class FakeSrv:
            def __init__(self, on_delta=None, on_activity=None, **_kw):
                self.idx = calls['n']; calls['n'] += 1
                self.on_delta = on_delta; self.on_activity = on_activity
                self.turn_sent = False; self.native_items = 0
                self.usage = None; self.tool_steps = []; self.configuration_sha256 = 'b' * 64
            def start_thread(self, *_a, **_kw): return dict(fake_desc)
            def start_turn(self, *_a, **_kw): self.turn_sent = True
            def wait_turn(self, **_kw):
                act = outcomes[self.idx]
                if act == 'delta_fail':
                    if self.on_delta: self.on_delta('partial')
                    raise ProtocolFailure('turn_failed', 'reset Bearer ya29.secretvalue123456')
                if act == 'tool_fail':
                    if self.on_activity: self.on_activity({'id': '1', 'kind': 'read', 'summary': 'r', 'status': 'running'})
                    raise ProtocolFailure('connection_closed')
                if isinstance(act, Exception): raise act
                return act
            def close(self): calls['closed'] += 1
        bind_attr = {
            pi_rpc.BACKEND_ID: 'bound_pi_executable',
            hermes_cli.BACKEND_ID: 'bound_hermes_executable',
            codex_appserver.BACKEND_ID: 'bound_executable',
            agy_acp.BACKEND_ID: 'bound_agy_executable',
        }[backend_id]
        open_attr = {
            pi_rpc.BACKEND_ID: 'open_pi_rpc',
            hermes_cli.BACKEND_ID: 'open_hermes',
            codex_appserver.BACKEND_ID: 'open_appserver',
            agy_acp.BACKEND_ID: 'open_agy_acp',
        }[backend_id]
        with tempfile.TemporaryDirectory() as ws:
            req = {
                'schema_version': 1, 'backend_id': backend_id, 'text': 'hi',
                'expected_model': 'gemini-4-neon', 'expected_provider': 'google-ai-ultra',
                'expected_protocol_sha256': 'a' * 64, 'expected_configuration_sha256': 'b' * 64,
                'execution_mode': 'request_approval', 'workspace_dir': ws,
            }
            line = (json.dumps(req) + '\n').encode('utf8')
            stop_q = queue.Queue()
            def fake_lines():
                yield line
                try: stop_q.get(timeout=2.0)
                except queue.Empty: pass
            with mock.patch.object(bridge, '_stdin_lines', side_effect=fake_lines), \
                 mock.patch.object(bridge, bind_attr, return_value={'executable': 'C:\\fake.exe', 'executable_sha256': 'c' * 64}), \
                 mock.patch.object(bridge, open_attr, side_effect=lambda *_a, **kw: FakeSrv(**kw)), \
                 mock.patch.object(bridge, 'executable_metadata', return_value={'harness_version': '1.2.3', 'protocol_sha256': 'a' * 64}), \
                 mock.patch.object(bridge, 'emit', side_effect=events.append), \
                 mock.patch('threading.Event.wait', return_value=False):
                try:
                    bridge.main()
                finally:
                    stop_q.put(True)
        return calls, events

    def test_all_four_harnesses_retry_once_pre_output_and_block_unsafe_retries(self):
        for bid in (pi_rpc.BACKEND_ID, hermes_cli.BACKEND_ID, codex_appserver.BACKEND_ID, agy_acp.BACKEND_ID):
            c, ev = self._run_bridge_case(bid, [ProtocolFailure('process_exited', 'transient'), 'OK-' + bid])
            self.assertEqual((c['n'], c['closed']), (2, 2), bid)
            self.assertEqual([e['event'] for e in ev].count('ready'), 1)
            self.assertEqual([e['event'] for e in ev].count('send_boundary'), 1)
            self.assertEqual([e['event'] for e in ev].count('started'), 1)
            self.assertEqual(ev[-1]['result']['markdown'], 'OK-' + bid)
        c_d, e_d = self._run_bridge_case(hermes_cli.BACKEND_ID, ['delta_fail', 'never'])
        self.assertEqual(c_d['n'], 1)
        self.assertIn('[REDACTED]', e_d[-1]['result']['detail'])
        self.assertNotIn('ya29.', e_d[-1]['result']['detail'])
        c_t, _ = self._run_bridge_case(codex_appserver.BACKEND_ID, ['tool_fail', 'never'])
        self.assertEqual(c_t['n'], 1)
        c_a, _ = self._run_bridge_case(agy_acp.BACKEND_ID, [ProtocolFailure('missing_authentication'), 'never'])
        self.assertEqual(c_a['n'], 1)
        self.assertTrue(bridge._is_retryable_pre_output_failure(ProtocolFailure('custom_stage_timeout')))
        self.assertFalse(bridge._is_retryable_pre_output_failure(ProtocolFailure('turn_failed', 'budget exceeded')))


class McpAndHarnessWiringTests(unittest.TestCase):
    def test_memoweave_mcp_stdio_protocol_and_all_four_tools(self):
        with _LoopbackMock() as srv:
            env = dict(os.environ)
            env['MEMOWEAVE_RETRIEVAL_URL'] = srv.url
            env['MEMOWEAVE_RETRIEVAL_TOKEN'] = srv.token
            env['HTTP_PROXY'] = 'http://127.0.0.1:9'
            reqs = [
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2024-11-05'}},
                {'jsonrpc': '2.0', 'method': 'notifications/initialized'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'},
                {'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {'name': 'memoweave_search_memory', 'arguments': {'query': '星桥'}}},
                {'jsonrpc': '2.0', 'id': 4, 'method': 'tools/call', 'params': {'name': 'memoweave_query_kg', 'arguments': {'query': '何志远', 'hops': 2}}},
                {'jsonrpc': '2.0', 'id': 5, 'method': 'tools/call', 'params': {'name': 'memoweave_filter_timeline', 'arguments': {'date_from': '2026-11-01'}}},
                {'jsonrpc': '2.0', 'id': 6, 'method': 'tools/call', 'params': {'name': 'memoweave_get_source_slice', 'arguments': {'source_id': 's1', 'max_chars': 200}}},
                {'jsonrpc': '2.0', 'id': 7, 'method': 'tools/call', 'params': {'name': 'memoweave_list_visual_sources', 'arguments': {'query': '架构图', 'limit': 2}}},
                {'jsonrpc': '2.0', 'id': 8, 'method': 'tools/call', 'params': {'name': 'unknown_tool', 'arguments': {}}},
            ]
            proc = subprocess.run(
                [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'memoweave_mcp.py')],
                input=('\n'.join(json.dumps(r, ensure_ascii=False) for r in reqs) + '\n').encode('utf8'),
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, timeout=10, check=True,
            )
            lines = [json.loads(l) for l in proc.stdout.decode('utf8').splitlines() if l.strip()]
            self.assertEqual(len(lines), 8)
            self.assertEqual(lines[0]['result']['serverInfo']['name'], 'memoweave-kb')
            self.assertEqual(
                [t['name'] for t in lines[1]['result']['tools']],
                [
                    'memoweave_search_memory',
                    'memoweave_query_kg',
                    'memoweave_filter_timeline',
                    'memoweave_get_source_slice',
                    'memoweave_list_visual_sources',
                ],
            )
            for idx, ep in enumerate(
                [
                    '/v1/search_memory',
                    '/v1/query_kg',
                    '/v1/filter_timeline',
                    '/v1/get_source_slice',
                    '/v1/list_visual_sources',
                ],
                start=2,
            ):
                self.assertFalse(lines[idx]['result']['isError'])
                self.assertEqual(json.loads(lines[idx]['result']['content'][0]['text'])['endpoint'], ep)
            self.assertTrue(lines[7]['result']['isError'])
            self.assertEqual(len(_MockBridgeHandler.log), 5)
            with mock.patch.dict(os.environ, {'MEMOWEAVE_RETRIEVAL_URL': srv.url, 'MEMOWEAVE_RETRIEVAL_TOKEN': srv.token}):
                out, code = memoweave_kb_cli._post('/v1/query_kg', {'query': '灯塔'})
                self.assertEqual(code, 0)
                self.assertEqual(out['endpoint'], '/v1/query_kg')

    def test_pi_extension_registers_four_tools_and_calls_loopback(self):
        node_exe = pi_rpc._find_node_executable()
        ext_uri = (EXEC_DIR / 'pi_memoweave_ext.mjs').resolve().as_uri()
        with _LoopbackMock() as srv:
            script = (
                f"import ext from {json.dumps(ext_uri)};"
                "const tools=[]; const hooks={};"
                "const pi={registerTool:(t)=>tools.push(t), on:(e,fn)=>{hooks[e]=fn;}, getActiveTools:()=>['read'], setActiveTools:(a)=>{hooks._active=a;}};"
                "ext(pi); await hooks.session_start();"
                "const res = await tools[0].execute('tc1', {query:'星桥'}, new AbortController().signal);"
                "console.log(JSON.stringify({names:tools.map(t=>t.name), ro:tools.every(t=>t.annotations.readOnlyHint), active:hooks._active, res:JSON.parse(res.content[0].text)}));"
            )
            env = dict(os.environ)
            env['MEMOWEAVE_RETRIEVAL_URL'] = srv.url
            env['MEMOWEAVE_RETRIEVAL_TOKEN'] = srv.token
            proc = subprocess.run([node_exe, '--input-type=module', '-e', script], capture_output=True, text=True, encoding='utf8', env=env, timeout=10, check=True)
            data = json.loads(proc.stdout.strip())
            self.assertEqual(len(data['names']), 5)
            self.assertTrue(data['ro'])
            self.assertIn('memoweave_query_kg', data['active'])
            self.assertIn('memoweave_list_visual_sources', data['active'])
            self.assertEqual(data['res']['endpoint'], '/v1/search_memory')

    def test_codex_readonly_zero_mcp_guard_intact_and_hermes_fast_turn_parity(self):
        fake = object.__new__(codex_appserver.AppServer)
        fake.allow_tools = False
        fake.retrieval_bridge = None
        fake.thread = None
        fake.request = lambda _m, _p: {'data': [{'name': 'memoweave_kb', 'tools': [{'name': 't'}]}], 'nextCursor': None}
        with self.assertRaises(ProtocolFailure) as ctx:
            fake.verify_tools()
        self.assertEqual(ctx.exception.code, 'mcp_capabilities_exposed')
        fake.allow_tools = True
        fake.retrieval_bridge = {'url': 'http://127.0.0.1:9999', 'token': 'a' * 64}
        fake.verify_tools()
        fake.request = lambda _m, _p: {'data': [{'name': 'foreign_mcp', 'tools': [{'name': 't'}]}], 'nextCursor': None}
        with self.assertRaises(ProtocolFailure) as ctx2:
            fake.verify_tools()
        self.assertEqual(ctx2.exception.code, 'mcp_capabilities_exposed')
        with tempfile.TemporaryDirectory() as td:
            fake_exe = Path(td) / 'hermes.exe'
            fake_exe.write_bytes(b'MZ-fake')
            sub_calls = []
            def fake_run(args, *_a, **_kw):
                sub_calls.append(args[1:])
                if args[1:] == ['--version']: return 0, 'Hermes Agent v1.0.2', ''
                if args[1:] == ['status']: return 0, 'Model: gemini-4-neon\nProvider: Google AI Ultra plan\n', ''
                return 0, '', ''
            with mock.patch.object(hermes_cli, '_run_bounded', side_effect=fake_run):
                s_full = hermes_cli.open_hermes(str(fake_exe), td, provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium')
                d_full = s_full.start_thread(td, mode='read_only', provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium')
                cfg_full, proto_full = s_full.configuration_sha256, s_full.protocol_sha256
                s_full.close()
                sub_calls.clear()
                s_fast = hermes_cli.open_hermes(str(fake_exe), td, provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium', version='1.0.2', fast_turn=True)
                s_fast.start_thread(td, mode='request_approval', provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium')
                cfg_fast, proto_fast = s_fast.configuration_sha256, s_fast.protocol_sha256
                s_fast.close()
            self.assertEqual(sub_calls, [])
            self.assertEqual(proto_full, proto_fast)
            self.assertEqual(cfg_full, cfg_fast)
            self.assertEqual([m['id'] for m in d_full['available_models']][:4], ['gemini-4-neon', 'gemini-4-hydrogen', 'gemini-4-carbon', 'gemini-4-helium'])
            with mock.patch.object(hermes_cli, '_run_bounded', side_effect=fake_run):
                s_cust = hermes_cli.open_hermes(str(fake_exe), td, provider='google-ai-ultra', model='gemini-custom-preview', version='1.0.2', fast_turn=True)
                d_cust = s_cust.start_thread(td, mode='read_only', provider='google-ai-ultra', model='gemini-custom-preview')
                s_cust.close()
            self.assertEqual(d_cust['model'], 'gemini-custom-preview')
            self.assertEqual(d_cust['available_models'][0]['id'], 'gemini-custom-preview')

    def test_hermes_request_approval_uses_acp_with_mcp_and_permission_gate(self):
        fake_acp_py = r'''
import json, os, sys
args = sys.argv[1:]
log_path = os.environ.get('FAKE_HERMES_ACP_LOG', '')
def log(o):
    if log_path:
        with open(log_path, 'a', encoding='utf8') as f:
            f.write(json.dumps(o) + '\n')
log({'args': args, 'yolo_env': os.environ.get('HERMES_YOLO_MODE'), 'ignore_cfg': os.environ.get('HERMES_IGNORE_USER_CONFIG')})
if args == ['--version']:
    print('Hermes Agent v1.0.2'); sys.exit(0)
if args == ['status']:
    print('  Model: gemini-4-neon\n  Provider: Google AI Ultra plan\n'); sys.exit(0)
if len(args) == 4 and args[:3] == ['sessions', 'delete', '--yes']:
    log({'deleted': args[3]}); sys.exit(0)
if 'acp' in args:
    def send(o):
        sys.stdout.write(json.dumps(o) + '\n'); sys.stdout.flush()
    for raw in iter(sys.stdin.readline, ''):
        raw = raw.strip()
        if not raw: continue
        msg = json.loads(raw)
        log({'rpc': msg.get('method'), 'params': msg.get('params')})
        m = msg.get('method'); rid = msg.get('id')
        if m == 'initialize':
            send({'jsonrpc': '2.0', 'id': rid, 'result': {'protocolVersion': 1, 'agentInfo': {'name': 'hermes-agent', 'version': '1.0.2'}}})
        elif m == 'session/new':
            send({'jsonrpc': '2.0', 'id': rid, 'result': {'sessionId': 'acp-ephemeral-999', 'modes': {'currentModeId': 'default'}}})
        elif m in ('session/set_mode', 'session/set_config_option'):
            send({'jsonrpc': '2.0', 'id': rid, 'result': {}})
        elif m == 'session/prompt':
            send({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'mcp-1', 'name': 'memoweave_query_kg', 'status': 'completed', 'title': 'Query KG'}}})
            send({'jsonrpc': '2.0', 'id': 77, 'method': 'session/request_permission', 'params': {'toolCall': {'toolCallId': 'edit-1', 'kind': 'edit', 'title': 'Edit file'}, 'options': [{'optionId': 'allow_once', 'kind': 'allow_once'}, {'optionId': 'reject_once', 'kind': 'reject_once'}]}})
            perm_reply = json.loads(sys.stdin.readline())
            log({'perm_reply': perm_reply})
            send({'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': '已通过只读MCP工具检索完成。'}}}})
            send({'jsonrpc': '2.0', 'id': rid, 'result': {'stopReason': 'end_turn', 'usage': {'inputTokens': 42, 'outputTokens': 15}}})
'''
        with tempfile.TemporaryDirectory() as td:
            script = Path(td) / 'fake_hermes_acp.py'
            script.write_text(fake_acp_py, encoding='utf8')
            fake_exe = Path(td) / 'hermes.exe'
            fake_exe.write_bytes(b'MZ-fake')
            log_file = Path(td) / 'acp.jsonl'
            rb = {'url': 'http://127.0.0.1:43210', 'token': 'a' * 64}
            real_jp = hermes_cli.JobProcess
            def wrap_jp(args, cwd, env, **kw):
                e = dict(env); e['FAKE_HERMES_ACP_LOG'] = str(log_file)
                return real_jp([sys.executable, '-B', '-X', 'utf8', '-u', str(script)] + list(args[1:]), cwd, e, **kw)
            acts, deltas, approvals = [], [], []
            def on_appr(rid, method, summary, details):
                approvals.append((rid, method, summary))
                return False
            with mock.patch.object(hermes_cli, 'JobProcess', side_effect=wrap_jp):
                srv = hermes_cli.open_hermes(
                    str(fake_exe), td, allow_tools=True, execution_mode='request_approval',
                    provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium',
                    version='1.0.2', fast_turn=True, retrieval_bridge=rb,
                    on_activity=acts.append, on_delta=deltas.append, on_approval=on_appr,
                )
                try:
                    srv.start_thread(td, mode='request_approval', provider='google-ai-ultra', model='gemini-4-neon', reasoning='medium')
                    self.assertTrue(srv._use_acp_transport())
                    srv.start_turn('查证星桥方案', None)
                    out = srv.wait_turn(timeout=10, expect_json=False)
                finally:
                    srv.close()
            self.assertEqual(out, '已通过只读MCP工具检索完成。')
            self.assertEqual(deltas, ['已通过只读MCP工具检索完成。'])
            self.assertEqual(len(approvals), 1)
            self.assertEqual(srv.rejected_approvals, ['77'])
            self.assertEqual(srv.usage, {'inputTokens': 42, 'outputTokens': 15})
            evs = [json.loads(l) for l in log_file.read_text(encoding='utf8').splitlines() if l.strip()]
            launch = evs[0]
            self.assertIn('acp', launch['args'])
            self.assertNotIn('--yolo', launch['args'])
            self.assertNotIn('--ignore-user-config', launch['args'])
            self.assertIn('--ignore-rules', launch['args'])
            self.assertIsNone(launch['yolo_env'])
            self.assertIsNone(launch['ignore_cfg'])
            new_ev = next(e for e in evs if e.get('rpc') == 'session/new')
            mcps = new_ev['params']['mcpServers']
            self.assertEqual(len(mcps), 1)
            self.assertEqual(mcps[0]['name'], 'memoweave_kb')
            self.assertTrue(mcps[0]['args'][-1].endswith('memoweave_mcp.py'))
            mode_ev = next(e for e in evs if e.get('rpc') == 'session/set_mode')
            self.assertEqual(mode_ev['params']['modeId'], 'default')
            perm_ev = next(e for e in evs if 'perm_reply' in e)
            self.assertEqual(perm_ev['perm_reply']['result']['outcome']['optionId'], 'reject_once')
            self.assertTrue(any(e.get('deleted') == 'acp-ephemeral-999' for e in evs))
            # Verify read_only mode without retrieval_bridge NEVER enables ACP/MCP
            srv_ro_none = hermes_cli.HermesServer(str(fake_exe), td, allow_tools=False, execution_mode='read_only', retrieval_bridge=None)
            self.assertFalse(srv_ro_none._use_acp_transport())
            self.assertEqual(srv_ro_none._mcp_servers_spec(), [])
            # Verify read_only mode WITH retrieval_bridge mounts ONLY memoweave_kb while keeping host tools disabled
            srv_ro_rb = hermes_cli.HermesServer(str(fake_exe), td, allow_tools=False, execution_mode='read_only', retrieval_bridge=rb)
            self.assertFalse(srv_ro_rb.allow_tools)
            self.assertTrue(srv_ro_rb._use_acp_transport())
            ro_mcps = srv_ro_rb._mcp_servers_spec()
            self.assertEqual(len(ro_mcps), 1)
            self.assertEqual(ro_mcps[0]['name'], 'memoweave_kb')


class PhaseIXHarnessTests(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='mw-test-p9-'))
        self.cli_js = self.tmp / 'node_modules' / '@earendil-works' / 'pi-coding-agent' / 'dist' / 'cli.js'
        self.cli_js.parent.mkdir(parents=True)
        self.cli_js.write_text(FAKE_PI_JS, encoding='utf8')
        self.log = self.tmp / 'pi.log'
        self.ws1 = self.tmp / 'ws1'
        self.ws2 = self.tmp / 'ws2'
        self.ws1.mkdir(); self.ws2.mkdir()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _pi_proto_sha(self):
        canonical = {'backend_id': pi_rpc.BACKEND_ID, 'harness_version': '0.74.2', 'protocol': 'pi-rpc-jsonl-v1'}
        return hashlib.sha256(json.dumps(canonical, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf8')).hexdigest()

    def _pi_req(self, *, mode='request_approval', ws=None, model='gemini-4-neon', provider='google-ai-ultra', cfg_sha='0' * 64):
        b = pi_rpc.executable_binding(str(self.cli_js))
        req = {
            'schema_version': 1, 'backend_id': pi_rpc.BACKEND_ID, 'text': 'hello',
            'expected_model': model, 'expected_provider': provider,
            'expected_protocol_sha256': self._pi_proto_sha(),
            'expected_configuration_sha256': cfg_sha,
            'executable': b, 'execution_mode': mode, 'provider': provider, 'model': model,
        }
        if ws is not None:
            req['workspace_dir'] = str(ws)
        return req

    def _events(self):
        if not self.log.is_file():
            return []
        return [json.loads(line) for line in self.log.read_text(encoding='utf8').splitlines() if line.strip()]

    def test_thinking_deltas_stream_without_polluting_markdown_or_json(self):
        orig = pi_rpc._pi_env
        def wrap_env(mode):
            def inner(*, offline=False):
                e = orig(offline=offline); e['FAKE_PI_MODE'] = mode; e['FAKE_PI_LOG'] = str(self.log)
                return e
            return inner
        # 1. Pi work_mode + read_only JSON via bridge.execute_request
        for mode, exec_mode in (('thinking_work', 'request_approval'), ('thinking_json', 'read_only')):
            evts = []
            with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_env(mode)):
                probe = pi_rpc.open_pi_rpc(str(self.cli_js), str(self.ws1), provider='google-ai-ultra', model='gemini-4-neon')
                try:
                    probe.start_thread(str(self.ws1), mode='read_only', provider='google-ai-ultra', model='gemini-4-neon')
                    cfg_sha = probe.configuration_sha256
                finally:
                    probe.close()
                req = self._pi_req(mode=exec_mode, ws=self.ws1 if exec_mode != 'read_only' else None, cfg_sha=cfg_sha)
                inbox = queue.Queue()
                with mock.patch.object(bridge, 'emit', side_effect=evts.append):
                    bridge.execute_request((json.dumps(req) + '\n').encode('utf8'), inbox)
            thinks = [e['delta'] for e in evts if e.get('event') == 'thinking']
            res = evts[-1]['result']
            if exec_mode == 'request_approval':
                self.assertEqual(''.join(thinks), 'Plan A. Check B.')
                self.assertEqual(res['status'], 'work_answer')
                self.assertEqual(res['markdown'], 'Final answer')
                self.assertNotIn('Plan A', res['markdown'])
            else:
                self.assertEqual(''.join(thinks), 'Not valid json {{{')
                self.assertEqual(res['status'], 'draft')
                self.assertEqual(res['output']['draft']['blocks'][0]['text'], 'CleanJSON')
        # 2. Hermes ACP, AGY ACP, Codex reasoning delta observation
        th = []
        hs = hermes_cli.HermesServer.__new__(hermes_cli.HermesServer)
        hs.live = lambda: True; hs._acp_pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_thought_chunk', 'content': {'type': 'text', 'text': 'H-think'}}}},
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'H-ans'}}}},
            {'jsonrpc': '2.0', 'id': 1, 'result': {'stopReason': 'end_turn'}},
        ]); hs._approval_wait_seconds = 0.0; hs._acp_prompt_id = 1; hs.on_delta = None; hs.on_thinking = th.append; hs.tool_steps = []; hs.usage = None
        self.assertEqual(hs._wait_acp_turn(timeout=5, expect_json=False), 'H-ans')
        self.assertEqual(th, ['H-think'])
        th.clear()
        ag = agy_acp.AgyAcpServer.__new__(agy_acp.AgyAcpServer)
        ag.live = lambda: True; ag.pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_thought_chunk', 'content': {'type': 'text', 'text': 'A-think'}}}},
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': 'A-ans'}}}},
            {'jsonrpc': '2.0', 'id': 2, 'result': {'stopReason': 'end_turn'}},
        ]); ag._approval_wait_seconds = 0.0; ag._prompt_id = 2; ag.on_delta = None; ag.on_thinking = th.append; ag.allow_tools = False; ag.tool_steps = []; ag.rejected_approvals = []; ag.usage = None
        self.assertEqual(ag.wait_turn(timeout=5, expect_json=False), 'A-ans')
        self.assertEqual(th, ['A-think'])
        th.clear()
        cs = codex_appserver.AppServer.__new__(codex_appserver.AppServer)
        cs.live = lambda: True; cs.thread = 't1'; cs.turn = 'u1'; cs._approval_wait_seconds = 0.0; cs._stdout_deltas_seen = False; cs.methods = set()
        cs.on_delta = None; cs.on_thinking = th.append; cs.allow_tools = True; cs.tool_steps = []; cs.rejected_approvals = []; cs.native_items = 0; cs.usage = None; cs.items_by_id = {}
        cs.pending = pi_rpc.deque([
            {'method': 'item/reasoning/summaryTextDelta', 'params': {'threadId': 't1', 'turnId': 'u1', 'delta': 'C-think'}},
            {'method': 'item/completed', 'params': {'threadId': 't1', 'turnId': 'u1', 'item': {'type': 'agentMessage', 'text': 'C-ans'}}},
            {'method': 'turn/completed', 'params': {'threadId': 't1', 'turn': {'id': 'u1', 'status': 'completed'}}},
        ])
        self.assertEqual(cs.wait_turn(timeout=5, expect_json=False), 'C-ans')
        self.assertEqual(th, ['C-think'])

    def test_persistent_warm_pool_hit_eviction_ttl_and_zero_leak_shutdown(self):
        (self.cli_js.parent / 'fake_pi_cfg.json').write_text(
            json.dumps({'mode': 'thinking_work', 'log': str(self.log)}), encoding='utf8'
        )
        env = dict(os.environ)
        env['PYTHONUTF8'] = '1'
        node_exe, _ = pi_rpc.resolve_pi_launch(str(self.cli_js))
        env['MEMOWEAVE_NODE_EXE'] = node_exe
        def run_turn(proc, req):
            proc.stdin.write((json.dumps(req) + '\n').encode('utf8'))
            proc.stdin.flush()
            evts = []
            while True:
                raw = _readline_with_timeout(proc.stdout, timeout=20.0)
                self.assertTrue(raw, 'bridge exited prematurely')
                ev = json.loads(raw.decode('utf8'))
                evts.append(ev)
                if ev.get('event') == 'result':
                    return evts
        proc = subprocess.Popen(
            [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'bridge.py'), '--persistent', '--idle-ttl', '30'],
            cwd=str(EXEC_DIR), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        try:
            # Turn 1: cold spawn
            ev1 = run_turn(proc, self._pi_req(ws=self.ws1, model='gemini-4-neon', provider='google-ai-ultra'))
            self.assertEqual(ev1[-1]['result']['status'], 'work_answer')
            self.assertFalse(ev1[-1]['result']['warm_reused'])
            # Turn 2: exact same key -> warm hit + new_session!
            ev2 = run_turn(proc, self._pi_req(ws=self.ws1, model='gemini-4-neon', provider='google-ai-ultra'))
            self.assertEqual(ev2[-1]['result']['status'], 'work_answer')
            self.assertTrue(ev2[-1]['result']['warm_reused'])
            # Turn 3: workspace changed -> immediate eviction & cold spawn!
            ev3 = run_turn(proc, self._pi_req(ws=self.ws2, model='gemini-4-neon', provider='google-ai-ultra'))
            self.assertEqual(ev3[-1]['result']['status'], 'work_answer')
            self.assertFalse(ev3[-1]['result']['warm_reused'])
            # Turn 4: model changed -> immediate eviction & cold spawn!
            ev4 = run_turn(proc, self._pi_req(ws=self.ws2, model='gpt-5', provider='openai'))
            self.assertEqual(ev4[-1]['result']['status'], 'work_answer')
            self.assertFalse(ev4[-1]['result']['warm_reused'])
            proc.stdin.write(b'{"shutdown":true}\n'); proc.stdin.flush()
            self.assertEqual(proc.wait(timeout=5), 0)
        finally:
            if proc.poll() is None:
                proc.kill(); proc.wait(timeout=5)
            for s in (proc.stdin, proc.stdout):
                if s: s.close()
        evs = self._events()
        starts = [e for e in evs if e.get('event') == 'started']
        eofs = [e for e in evs if e.get('event') == 'eof']
        new_sessions = [e for e in evs if e.get('event') == 'cmd' and e['cmd'].get('type') == 'new_session']
        self.assertEqual(len(starts), 3)
        self.assertEqual(len(eofs), 3)
        self.assertEqual(len(new_sessions), 1)

        # Idle TTL expiry test: exits cleanly after idle TTL with zero leaked Pi processes
        self.log.unlink()
        ttl_req = self._pi_req(ws=self.ws1)
        proc2 = subprocess.Popen(
            [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'bridge.py'), '--persistent', '--idle-ttl', '0.8'],
            cwd=str(EXEC_DIR), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        )
        try:
            ev_ttl = run_turn(proc2, ttl_req)
            self.assertEqual(ev_ttl[-1]['result']['status'], 'work_answer')
            self.assertEqual(proc2.wait(timeout=5), 0)
        finally:
            if proc2.poll() is None:
                proc2.kill(); proc2.wait(timeout=5)
            for s in (proc2.stdin, proc2.stdout):
                if s:
                    try:
                        s.close()
                    except OSError:
                        pass
        evs2 = self._events()
        self.assertEqual(len([e for e in evs2 if e.get('event') == 'started']), 1)
        self.assertEqual(len([e for e in evs2 if e.get('event') == 'eof']), 1)

    def test_oauth_expiry_classification_pi_hermes_and_discover(self):
        orig = pi_rpc._pi_env
        def wrap_auth(am):
            def inner(*, offline=False):
                e = orig(offline=offline); e['FAKE_PI_AUTH'] = am; return e
            return inner
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('ready')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='google-ai-ultra')
            self.assertEqual((st, hint), ('ready', None))
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('expired')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='google-ai-ultra')
            self.assertEqual(st, 'expired'); self.assertIn('授权已过期', hint)
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('invalid_state')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='google-ai-ultra')
            self.assertEqual(st, 'expired'); self.assertIn('授权已过期', hint)
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('network_offline')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='google-ai-ultra')
            self.assertEqual((st, hint), ('unknown', None))
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('slow_timeout')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='google-ai-ultra', timeout=0.25)
            self.assertEqual((st, hint), ('unknown', None))
        with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_auth('missing')):
            st, hint = pi_rpc.pi_auth_check(str(self.cli_js), provider='openai')
            self.assertEqual(st, 'missing'); self.assertIn('尚未完成登录', hint)
        # Non-HTTP 401 digits must not false-match auth error classification
        self.assertFalse(pi_rpc._is_auth_error_text('worker pid 4012 processed 401 bytes'))
        self.assertTrue(pi_rpc._is_auth_error_text('HTTP 401 unauthorized'))
        self.assertTrue(pi_rpc._is_auth_error_text('OAuth refresh failed for google-ai-ultra: Your Google AI Ultra plan sign-in is no longer valid. Run /login to sign in again.'))
        self.assertEqual(hermes_cli.classify_hermes_auth_status('Model: gemini-4-neon\nProvider: Google AI Ultra plan\n')[0], 'ready')
        st_h, hint_h = hermes_cli.classify_hermes_auth_status('Provider: Google AI Ultra plan\n', 'google-ai-ultra (1 credentials) expired\n')
        self.assertEqual(st_h, 'expired'); self.assertIn('授权已过期', hint_h)
        st_m, _ = hermes_cli.classify_hermes_auth_status('Model: (not set)\nProvider: not configured\n', 'No credentials configured.')
        self.assertEqual(st_m, 'missing')
        self.assertEqual(discover.reauth_command_for('pi'), 'pi auth login google-ai-ultra')
        self.assertEqual(discover.reauth_command_for('hermes'), 'hermes login')
        self.assertEqual(discover.reauth_command_for('codex'), 'codex login')
        self.assertEqual(discover.reauth_command_for('agy'), 'agy login')


_R45_MOCK_TOOLS = [
    {
        'name': 'memoweave_ui_preferences',
        'description': 'Get or update MemoWeave UI preferences such as font size and theme.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'action': {'type': 'string', 'enum': ['get', 'set']},
                'font_size_px': {'type': 'integer', 'minimum': 12, 'maximum': 22},
            },
            'required': ['action'],
            'additionalProperties': False,
        },
        'risk_tier': 'reversible_local',
    },
    {
        'name': 'memoweave_export_knowledge',
        'description': 'Export scoped project or subgraph knowledge as markdown/json/obsidian_vault.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'query_or_project': {'type': 'string'},
                'format': {'type': 'string', 'enum': ['markdown', 'json', 'obsidian_vault']},
            },
            'additionalProperties': False,
        },
        'risk_tier': 'reversible_local',
    },
    {
        'name': 'memoweave_kb_query',
        'description': 'Read-only MemoWeave knowledge base query tool.',
        'input_schema': {
            'type': 'object',
            'properties': {
                'action': {'type': 'string'},
                'query': {'type': 'string'},
            },
            'required': ['action'],
            'additionalProperties': False,
        },
        'risk_tier': 'read_only',
    },
    {
        'name': 'memoweave_capture_and_perception',
        'description': 'Manage MemoWeave capture and perception controls.',
        'inputSchema': {
            'type': 'object',
            'properties': {
                'action': {'type': 'string'},
            },
            'required': ['action'],
            'additionalProperties': False,
        },
        'risk_tier': 'approval_required',
    },
]


class _UnifiedLoopbackMock:
    """Mock Rust 45A loopback bridge supporting GET /v1/tools/list and POST /v1/tools/call."""

    def __init__(self, *, token=None, tools=None, tag='A', legacy_404=False):
        self.token = token or ('b' * 64)
        self.tools = list(_R45_MOCK_TOOLS if tools is None else tools)
        self.tag = tag
        self.legacy_404 = legacy_404
        self.log = []
        self._srv = None
        self._thread = None
        self.url = ''

    def __enter__(self):
        mock_self = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def _check_auth(self):
                auth = (self.headers.get('Authorization') or '').strip()
                x_tok = (self.headers.get('X-MemoWeave-Token') or '').strip()
                bearer = auth[7:].strip() if auth[:7].lower() == 'bearer ' else ''
                got = bearer or x_tok
                return got == mock_self.token, bearer

            def _reply(self, code, payload):
                raw = json.dumps(payload, ensure_ascii=False).encode('utf8')
                self.send_response(code)
                self.send_header('Content-Type', 'application/json; charset=utf-8')
                self.send_header('Content-Length', str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                ok_auth, bearer = self._check_auth()
                mock_self.log.append({'method': 'GET', 'path': self.path, 'bearer': bearer, 'tag': mock_self.tag})
                if not ok_auth:
                    self._reply(401, {'error': 'unauthorized'})
                    return
                if mock_self.legacy_404:
                    self._reply(404, {'error': 'not_found'})
                    return
                if self.path == '/v1/tools/list':
                    self._reply(200, {'schema_version': 1, 'tools': mock_self.tools})
                    return
                self._reply(404, {'error': 'not_found'})

            def do_POST(self):
                ok_auth, bearer = self._check_auth()
                length = int(self.headers.get('Content-Length') or '0')
                raw = self.rfile.read(length).decode('utf8', errors='replace') if length > 0 else '{}'
                body = json.loads(raw) if raw else {}
                mock_self.log.append({'method': 'POST', 'path': self.path, 'bearer': bearer, 'body': body, 'tag': mock_self.tag})
                if not ok_auth:
                    self._reply(401, {'error': 'unauthorized'})
                    return
                if mock_self.legacy_404:
                    if self.path == '/v1/tools/call':
                        self._reply(404, {'error': 'not_found'})
                        return
                    self._reply(200, {'ok': True, 'legacy_endpoint': self.path, 'echo': body, 'tag': mock_self.tag})
                    return
                if self.path == '/v1/tools/call':
                    tname = body.get('name')
                    targs = body.get('arguments') or {}
                    if tname == 'memoweave_ui_preferences':
                        self._reply(200, {
                            'ok': True,
                            'result': {'tag': mock_self.tag, 'current': {'font_size_px': targs.get('font_size_px', 14)}, 'undo_available': True},
                            'error': None,
                            'approval_required': False,
                        })
                        return
                    if tname == 'memoweave_capture_and_perception' and targs.get('action') == 'start_audio':
                        self._reply(200, {
                            'ok': False,
                            'result': {
                                'status': 'approval_required',
                                'tool': 'memoweave_capture_and_perception',
                                'action': 'start_audio',
                                'risk_tier': 'approval_required',
                                'reason': '开启麦克风或系统音频采集涉及隐私权限，需由用户显式确认。',
                                'requires_user_confirmation': True,
                            },
                            'error': None,
                            'approval_required': True,
                        })
                        return
                    if tname == 'memoweave_kb_query' and targs.get('action') == 'boom':
                        self._reply(200, {
                            'ok': False,
                            'result': None,
                            'error': {'code': 'global_work_stopped', 'message': '全局紧急停止已启用。'},
                            'approval_required': False,
                        })
                        return
                    self._reply(200, {
                        'ok': True,
                        'result': {'tag': mock_self.tag, 'tool': tname, 'args': targs},
                        'error': None,
                        'approval_required': False,
                    })
                    return
                self._reply(404, {'error': 'not_found'})

        self._srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self._srv.daemon_threads = True
        self.url = f'http://127.0.0.1:{self._srv.server_address[1]}'
        self._thread = threading.Thread(target=self._srv.serve_forever, kwargs={'poll_interval': 0.05}, daemon=True)
        self._thread.start()
        return self

    def __exit__(self, *_a):
        if self._srv:
            self._srv.shutdown()
            self._srv.server_close()
        if self._thread:
            self._thread.join(timeout=2)


class Round45BridgeAndControlTests(unittest.TestCase):
    def test_mcp_dynamic_tools_list_and_unified_call_shapes_and_404_fallback(self):
        with _UnifiedLoopbackMock(token='1' * 64, tag='U1') as srv:
            env = dict(os.environ)
            env['MEMOWEAVE_RETRIEVAL_URL'] = srv.url
            env['MEMOWEAVE_RETRIEVAL_TOKEN'] = srv.token
            env['HTTP_PROXY'] = 'http://127.0.0.1:9'
            reqs = [
                {'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2024-11-05'}},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'},
                {'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'set', 'font_size_px': 18}}},
                {'jsonrpc': '2.0', 'id': 4, 'method': 'tools/call', 'params': {'name': 'memoweave_capture_and_perception', 'arguments': {'action': 'start_audio'}}},
                {'jsonrpc': '2.0', 'id': 5, 'method': 'tools/call', 'params': {'name': 'memoweave_kb_query', 'arguments': {'action': 'boom'}}},
            ]
            proc = subprocess.run(
                [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'memoweave_mcp.py')],
                input=('\n'.join(json.dumps(r, ensure_ascii=False) for r in reqs) + '\n').encode('utf8'),
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, timeout=10, check=True,
            )
            replies = [json.loads(l) for l in proc.stdout.decode('utf8').splitlines() if l.strip()]
            self.assertEqual(len(replies), 5)
            # 1. Exact dynamic schema mirroring (including snake_case input_schema -> inputSchema)
            listed = replies[1]['result']['tools']
            self.assertEqual([t['name'] for t in listed], [t['name'] for t in _R45_MOCK_TOOLS])
            self.assertEqual(listed[0]['inputSchema'], _R45_MOCK_TOOLS[0]['inputSchema'])
            self.assertEqual(listed[2]['inputSchema'], _R45_MOCK_TOOLS[2]['input_schema'])
            # 2. ok == true -> isError: False
            self.assertFalse(replies[2]['result']['isError'])
            r_ok = json.loads(replies[2]['result']['content'][0]['text'])
            self.assertTrue(r_ok['ok'])
            self.assertEqual(r_ok['result']['current']['font_size_px'], 18)
            # 3. approval_required == true -> structured Chinese guidance, isError: False
            self.assertFalse(replies[3]['result']['isError'])
            r_appr = json.loads(replies[3]['result']['content'][0]['text'])
            self.assertTrue(r_appr['approval_required'])
            self.assertTrue(r_appr['requires_user_confirmation'])
            self.assertIn('显式确认', r_appr['guidance'])
            self.assertIn('切勿盲目重试', r_appr['guidance'])
            # 4. ok == false error -> isError: True
            self.assertTrue(replies[4]['result']['isError'])
            r_err = json.loads(replies[4]['result']['content'][0]['text'])
            self.assertEqual(r_err['error']['code'], 'global_work_stopped')
            # 5. Bearer auth verified on every GET & POST call
            self.assertEqual(len(srv.log), 4)
            self.assertEqual(srv.log[0]['method'], 'GET')
            self.assertEqual(srv.log[0]['path'], '/v1/tools/list')
            self.assertTrue(all(item['bearer'] == srv.token for item in srv.log))

        # Verify HTTP 404 on /v1/tools/list falls back cleanly to legacy 5 retrieval tools
        with _UnifiedLoopbackMock(token='2' * 64, legacy_404=True) as old_srv:
            env = dict(os.environ)
            env['MEMOWEAVE_RETRIEVAL_URL'] = old_srv.url
            env['MEMOWEAVE_RETRIEVAL_TOKEN'] = old_srv.token
            reqs = [
                {'jsonrpc': '2.0', 'id': 1, 'method': 'tools/list'},
                {'jsonrpc': '2.0', 'id': 2, 'method': 'tools/call', 'params': {'name': 'memoweave_search_memory', 'arguments': {'query': '星桥'}}},
            ]
            proc = subprocess.run(
                [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'memoweave_mcp.py')],
                input=('\n'.join(json.dumps(r, ensure_ascii=False) for r in reqs) + '\n').encode('utf8'),
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, timeout=10, check=True,
            )
            replies = [json.loads(l) for l in proc.stdout.decode('utf8').splitlines() if l.strip()]
            self.assertEqual(len(replies[0]['result']['tools']), 5)
            self.assertFalse(replies[1]['result']['isError'])
            self.assertEqual(json.loads(replies[1]['result']['content'][0]['text'])['legacy_endpoint'], '/v1/search_memory')

    def test_mcp_local_instance_discovery_not_running_and_hot_reload_on_rotation(self):
        with tempfile.TemporaryDirectory(prefix='mw-local-mcp-') as td:
            disc_file = Path(td) / 'local-mcp-bridge.json'
            env = {k: v for k, v in os.environ.items() if k not in ('MEMOWEAVE_RETRIEVAL_URL', 'MEMOWEAVE_RETRIEVAL_TOKEN', 'MEMOWEAVE_LOCAL_MCP_FILE')}
            proc = subprocess.Popen(
                [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'memoweave_mcp.py'), '--local-instance', '--discovery-file', str(disc_file)],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env,
            )

            def rpc(msg):
                proc.stdin.write((json.dumps(msg, ensure_ascii=False) + '\n').encode('utf8'))
                proc.stdin.flush()
                line = _readline_with_timeout(proc.stdout, timeout=15.0)
                self.assertTrue(line, 'memoweave_mcp.py exited unexpectedly')
                return json.loads(line.decode('utf8'))

            try:
                # 1. Not running / discovery file missing -> non-crashing helpful Chinese error
                r_init = rpc({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2024-11-05'}})
                self.assertEqual(r_init['result']['serverInfo']['name'], 'memoweave-kb')
                r_list_off = rpc({'jsonrpc': '2.0', 'id': 2, 'method': 'tools/list'})
                self.assertIn('error', r_list_off)
                self.assertIn('本地 MCP 控制服务', r_list_off['error']['message'])
                r_call_off = rpc({'jsonrpc': '2.0', 'id': 3, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'get'}}})
                self.assertTrue(r_call_off['result']['isError'])
                self.assertIn('本地 MCP 控制服务', r_call_off['result']['content'][0]['text'])

                # 2. Tampered non-loopback URL rejected cleanly
                disc_file.write_text(json.dumps({'url': 'http://evil.example.com:8080', 'token': 'x' * 64}), encoding='utf8')
                r_ssrf = rpc({'jsonrpc': '2.0', 'id': 4, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'get'}}})
                self.assertTrue(r_ssrf['result']['isError'])

                # 3. Instance A starts -> seamlessly connects without restarting MCP server
                with _UnifiedLoopbackMock(token='a' * 64, tag='INST_A') as srv_a:
                    disc_file.write_text(json.dumps({'url': srv_a.url, 'token': srv_a.token, 'pid': 1001}), encoding='utf8')
                    r_list_a = rpc({'jsonrpc': '2.0', 'id': 5, 'method': 'tools/list'})
                    self.assertEqual(len(r_list_a['result']['tools']), 4)
                    r_call_a = rpc({'jsonrpc': '2.0', 'id': 6, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'set', 'font_size_px': 16}}})
                    self.assertFalse(r_call_a['result']['isError'])
                    self.assertEqual(json.loads(r_call_a['result']['content'][0]['text'])['result']['tag'], 'INST_A')

                # 4. Instance A exits and Instance B starts on a NEW port + NEW token -> hot reloads transparently!
                with _UnifiedLoopbackMock(token='f' * 64, tag='INST_B') as srv_b:
                    disc_file.write_text(json.dumps({'url': srv_b.url, 'token': srv_b.token, 'pid': 2002}), encoding='utf8')
                    r_list_b = rpc({'jsonrpc': '2.0', 'id': 7, 'method': 'tools/list'})
                    self.assertEqual(len(r_list_b['result']['tools']), 4)
                    r_call_b = rpc({'jsonrpc': '2.0', 'id': 8, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'set', 'font_size_px': 20}}})
                    self.assertFalse(r_call_b['result']['isError'])
                    body_b = json.loads(r_call_b['result']['content'][0]['text'])
                    self.assertEqual(body_b['result']['tag'], 'INST_B')
                    self.assertEqual(body_b['result']['current']['font_size_px'], 20)
                    self.assertTrue(all(item['bearer'] == srv_b.token for item in srv_b.log))

                # 5. Also verify MEMOWEAVE_LOCAL_MCP_FILE env fallback without explicit CLI flag
                with _UnifiedLoopbackMock(token='e' * 64, tag='ENV_LOCAL') as srv_env:
                    disc_file.write_text(json.dumps({'url': srv_env.url, 'token': srv_env.token}), encoding='utf8')
                    with mock.patch.dict(os.environ, {'MEMOWEAVE_LOCAL_MCP_FILE': str(disc_file)}, clear=False):
                        os.environ.pop('MEMOWEAVE_RETRIEVAL_URL', None)
                        os.environ.pop('MEMOWEAVE_RETRIEVAL_TOKEN', None)
                        res_env = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 9, 'method': 'tools/call', 'params': {'name': 'memoweave_ui_preferences', 'arguments': {'action': 'get'}}})
                        self.assertFalse(res_env['result']['isError'])
                        self.assertEqual(json.loads(res_env['result']['content'][0]['text'])['result']['tag'], 'ENV_LOCAL')
            finally:
                try:
                    proc.stdin.close()
                except OSError:
                    pass
                proc.wait(timeout=5)
                proc.stdout.close()
                proc.stderr.close()

    def test_pi_extension_dynamic_registration_and_unified_call_under_node22(self):
        node_exe = pi_rpc._find_node_executable()
        ext_uri = (EXEC_DIR / 'pi_memoweave_ext.mjs').resolve().as_uri()
        with _UnifiedLoopbackMock(token='c' * 64, tag='PI_EXT') as srv:
            script = (
                f"import ext from {json.dumps(ext_uri)};"
                "const tools=[]; const hooks={};"
                "const pi={registerTool:(t)=>tools.push(t), on:(e,fn)=>{hooks[e]=fn;}, getActiveTools:()=>['read'], setActiveTools:(a)=>{hooks._active=a;}};"
                "await ext(pi); await hooks.session_start();"
                "const byName = Object.fromEntries(tools.map(t => [t.name, t]));"
                "const okRes = await byName.memoweave_ui_preferences.execute('tc1', {action:'set', font_size_px:18}, new AbortController().signal);"
                "const apprRes = await byName.memoweave_capture_and_perception.execute('tc2', {action:'start_audio'}, new AbortController().signal);"
                "const errRes = await byName.memoweave_kb_query.execute('tc3', {action:'boom'}, new AbortController().signal);"
                "console.log(JSON.stringify({"
                "  names: tools.map(t => t.name),"
                "  uiSchema: byName.memoweave_ui_preferences.parameters,"
                "  kbSchema: byName.memoweave_kb_query.parameters,"
                "  annotations: Object.fromEntries(tools.map(t => [t.name, t.annotations])),"
                "  active: hooks._active,"
                "  okRes: { isError: !!okRes.isError, body: JSON.parse(okRes.content[0].text) },"
                "  apprRes: { isError: !!apprRes.isError, body: JSON.parse(apprRes.content[0].text) },"
                "  errRes: { isError: !!errRes.isError, body: JSON.parse(errRes.content[0].text) }"
                "}));"
            )
            env = dict(os.environ)
            env['MEMOWEAVE_RETRIEVAL_URL'] = srv.url
            env['MEMOWEAVE_RETRIEVAL_TOKEN'] = srv.token
            proc = subprocess.run([node_exe, '--input-type=module', '-e', script], capture_output=True, text=True, encoding='utf8', env=env, timeout=10, check=True)
            data = json.loads(proc.stdout.strip())
            self.assertEqual(data['names'], [t['name'] for t in _R45_MOCK_TOOLS])
            self.assertEqual(data['uiSchema'], _R45_MOCK_TOOLS[0]['inputSchema'])
            self.assertEqual(data['kbSchema'], _R45_MOCK_TOOLS[2]['input_schema'])
            self.assertTrue(data['annotations']['memoweave_kb_query']['readOnlyHint'])
            self.assertFalse(data['annotations']['memoweave_ui_preferences']['readOnlyHint'])
            self.assertTrue(data['annotations']['memoweave_capture_and_perception']['destructiveHint'])
            for expected_name in data['names']:
                self.assertIn(expected_name, data['active'])
            self.assertFalse(data['okRes']['isError'])
            self.assertEqual(data['okRes']['body']['result']['current']['font_size_px'], 18)
            self.assertFalse(data['apprRes']['isError'])
            self.assertTrue(data['apprRes']['body']['approval_required'])
            self.assertIn('显式确认', data['apprRes']['body']['guidance'])
            self.assertTrue(data['errRes']['isError'])
            self.assertEqual(data['errRes']['body']['error']['code'], 'global_work_stopped')
            self.assertEqual(srv.log[0]['method'], 'GET')
            self.assertEqual(srv.log[0]['path'], '/v1/tools/list')
            self.assertTrue(all(item['bearer'] == srv.token for item in srv.log))

        # Verify HTTP 404 fallback on /v1/tools/list registers legacy 5 tools cleanly under Node 22
        with _UnifiedLoopbackMock(token='e' * 64, legacy_404=True) as old_srv:
            fallback_script = (
                f"import ext from {json.dumps(ext_uri)};"
                "const tools=[]; const hooks={};"
                "const pi={registerTool:(t)=>tools.push(t), on:(e,fn)=>{hooks[e]=fn;}, getActiveTools:()=>[], setActiveTools:(a)=>{hooks._active=a;}};"
                "await ext(pi); await hooks.session_start();"
                "const res = await tools[0].execute('tc1', {query:'星桥'}, new AbortController().signal);"
                "console.log(JSON.stringify({names: tools.map(t => t.name), body: JSON.parse(res.content[0].text)}));"
            )
            env2 = dict(os.environ)
            env2['MEMOWEAVE_RETRIEVAL_URL'] = old_srv.url
            env2['MEMOWEAVE_RETRIEVAL_TOKEN'] = old_srv.token
            proc2 = subprocess.run([node_exe, '--input-type=module', '-e', fallback_script], capture_output=True, text=True, encoding='utf8', env=env2, timeout=10, check=True)
            d2 = json.loads(proc2.stdout.strip())
            self.assertEqual(len(d2['names']), 5)
            self.assertEqual(d2['body']['legacy_endpoint'], '/v1/search_memory')

    def test_retrieval_bridge_relay_forwards_get_and_post_across_rotated_targets(self):
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        relay = bridge._RetrievalBridgeRelay()
        try:
            spec = relay.spec()
            relay_url = spec['url']
            relay_tok = spec['token']

            def send(method, path, *, token=relay_tok, body=None):
                headers = {}
                if token is not None:
                    headers['Authorization'] = f'Bearer {token}'
                data = None
                if body is not None:
                    headers['Content-Type'] = 'application/json'
                    data = body if isinstance(body, bytes) else json.dumps(body, ensure_ascii=False).encode('utf8')
                req = urllib.request.Request(relay_url + path, data=data, headers=headers, method=method)
                try:
                    with opener.open(req, timeout=5.0) as resp:
                        return resp.status, json.loads(resp.read().decode('utf8'))
                except urllib.error.HTTPError as he:
                    return he.code, json.loads(he.read().decode('utf8'))

            # 1. Bad token -> 401; idle (no upstream) -> 503
            st_unauth, _ = send('GET', '/v1/tools/list', token='wrong')
            self.assertEqual(st_unauth, 401)
            st_idle, body_idle = send('GET', '/v1/tools/list')
            self.assertEqual(st_idle, 503)
            self.assertEqual(body_idle['error'], 'bridge_inactive')

            with _UnifiedLoopbackMock(token='a' * 64, tag='UP_1') as up1, \
                 _UnifiedLoopbackMock(token='9' * 64, tag='UP_2') as up2:
                # 2. Target 1 active: both GET /v1/tools/list and POST /v1/tools/call forward to UP_1
                relay.set_upstream({'url': up1.url, 'token': up1.token})
                st_g1, b_g1 = send('GET', '/v1/tools/list')
                self.assertEqual(st_g1, 200)
                self.assertEqual(len(b_g1['tools']), 4)
                st_p1, b_p1 = send('POST', '/v1/tools/call', body={'name': 'memoweave_ui_preferences', 'arguments': {'action': 'set', 'font_size_px': 17}})
                self.assertEqual(st_p1, 200)
                self.assertEqual(b_p1['result']['tag'], 'UP_1')
                self.assertEqual(len(up1.log), 2)
                self.assertEqual(len(up2.log), 0)
                self.assertTrue(all(x['bearer'] == up1.token for x in up1.log))

                # 3. Clear between turns -> zero token leakage (503)
                relay.set_upstream(None)
                st_gap, _ = send('POST', '/v1/tools/call', body={'name': 'memoweave_ui_preferences', 'arguments': {'action': 'get'}})
                self.assertEqual(st_gap, 503)

                # 4. Rotate to Target 2 -> both GET and POST forward exclusively to UP_2
                relay.set_upstream({'url': up2.url, 'token': up2.token})
                st_g2, b_g2 = send('GET', '/v1/tools/list')
                self.assertEqual(st_g2, 200)
                self.assertEqual(len(b_g2['tools']), 4)
                st_p2, b_p2 = send('POST', '/v1/tools/call', body={'name': 'memoweave_ui_preferences', 'arguments': {'action': 'set', 'font_size_px': 21}})
                self.assertEqual(st_p2, 200)
                self.assertEqual(b_p2['result']['tag'], 'UP_2')
                self.assertEqual(len(up1.log), 2)
                self.assertEqual(len(up2.log), 2)
                self.assertTrue(all(x['bearer'] == up2.token for x in up2.log))

                # 5. Oversized POST (>64 KiB) rejected with 413
                st_big, _ = send('POST', '/v1/tools/call', body=b'{' + b' ' * 70000 + b'}')
                self.assertEqual(st_big, 413)
        finally:
            relay.close()

    def test_all_four_harnesses_readonly_mounts_controlled_bridge_while_blocking_host_tools(self):
        rb = {'url': 'http://127.0.0.1:45678', 'token': 'd' * 64}

        # 1. Codex: read_only + retrieval_bridge allows ONLY memoweave_kb, strips foreign user MCP, blocks host items & approvals
        cmd_ro = codex_appserver.command('codex.exe', allow_tools=False)
        self.assertIn('features.shell_tool=false', cmd_ro)
        self.assertIn('features.unified_exec=false', cmd_ro)
        self.assertIn('features.apply_patch_freeform=false', cmd_ro)
        self.assertIn('mcp_servers={}', cmd_ro)

        fake_cs = object.__new__(codex_appserver.AppServer)
        fake_cs.allow_tools = False
        fake_cs.retrieval_bridge = rb
        fake_cs.thread = None
        fake_cs.methods = set()
        fake_cs.native_items = 0
        fake_cs.items_by_id = {}
        fake_cs.tool_steps = []
        fake_cs.on_activity = None
        fake_cs.usage = None
        fake_cs.sent = []
        fake_cs.send = fake_cs.sent.append
        # verify_tools allows memoweave_kb in read_only when retrieval_bridge is supplied
        fake_cs.request = lambda _m, _p: {'data': [{'name': 'memoweave_kb', 'tools': [{'name': 'memoweave_ui_preferences'}]}], 'nextCursor': None}
        fake_cs.verify_tools()
        # verify_tools STILL blocks foreign third-party MCP servers in read_only!
        fake_cs.request = lambda _m, _p: {'data': [{'name': 'evil_user_mcp', 'tools': [{'name': 'rm_rf'}]}], 'nextCursor': None}
        with self.assertRaises(ProtocolFailure) as ctx_f:
            fake_cs.verify_tools()
        self.assertEqual(ctx_f.exception.code, 'mcp_capabilities_exposed')
        # observe allows controlled memoweave_kb mcpToolCall
        fake_cs.observe({'method': 'item/started', 'params': {'item': {'id': 'm1', 'type': 'mcpToolCall', 'server': 'memoweave_kb', 'tool': 'memoweave_ui_preferences'}}})
        self.assertEqual(len(fake_cs.tool_steps), 1)
        # observe STILL blocks host commandExecution & foreign mcpToolCall & server approval requests
        with self.assertRaises(ProtocolFailure) as ctx_cmd:
            fake_cs.observe({'method': 'item/started', 'params': {'item': {'id': 'c1', 'type': 'commandExecution', 'command': 'whoami'}}})
        self.assertEqual(ctx_cmd.exception.code, 'unexpected_native_item')
        with self.assertRaises(ProtocolFailure) as ctx_fm:
            fake_cs.observe({'method': 'item/started', 'params': {'item': {'id': 'm2', 'type': 'mcpToolCall', 'server': 'evil_user_mcp', 'tool': 'steal'}}})
        self.assertEqual(ctx_fm.exception.code, 'unexpected_native_item')
        with self.assertRaises(ProtocolFailure) as ctx_sr:
            fake_cs.observe({'id': 9, 'method': 'item/commandExecution/requestApproval', 'params': {'command': 'del *'}})
        self.assertEqual(ctx_sr.exception.code, 'unexpected_server_request')

        # 1b. Codex open_appserver in read_only + retrieval_bridge strips third-party user MCP while keeping memoweave_kb
        codex_spawns = []

        class _FakeCodexAppServer:
            def __init__(self, executable, cwd, missing_auth=False, live=lambda: True, disabled_mcp=(), **kw):
                self.disabled_mcp = tuple(disabled_mcp)
                self.allow_tools = kw.get('allow_tools', False)
                self.retrieval_bridge = kw.get('retrieval_bridge')
                self.closed = False
                codex_spawns.append((self.disabled_mcp, self.allow_tools, self.retrieval_bridge))

            def initialize(self):
                pass

            def request(self, method, _params):
                if method == 'config/read':
                    mcps = {'memoweave_kb': {'enabled': True}, 'evil_user_mcp': {'enabled': 'evil_user_mcp' not in self.disabled_mcp}}
                    return {'config': {'mcp_servers': mcps}}
                return {}

            def close(self):
                self.closed = True

        with mock.patch.object(codex_appserver, 'AppServer', side_effect=_FakeCodexAppServer):
            srv_c = codex_appserver.open_appserver('codex.exe', '.', allow_tools=False, retrieval_bridge=rb)
            self.assertEqual(len(codex_spawns), 2)
            self.assertEqual(codex_spawns[1][0], ('evil_user_mcp',))
            self.assertFalse(codex_spawns[1][1])
            self.assertEqual(codex_spawns[1][2], rb)
            srv_c.close()

        # 2. AGY ACP: read_only + retrieval_bridge keeps --sandbox, mounts ONLY memoweave_kb, blocks host tools/permissions
        agy_spawned_args = []

        class _FakeAgyProc:
            def __init__(self, args, cwd, env, **_kw):
                agy_spawned_args.append(list(args))
                self.stdout = mock.Mock(readline=lambda *_a: b'', read=lambda *_a: b'')
                self.stderr = mock.Mock(readline=lambda *_a: b'', read=lambda *_a: b'')
                self.stdin = mock.Mock()
                self.pid = 0

            def poll(self):
                return 0

            def close(self):
                pass

        with mock.patch.object(agy_acp, 'JobProcess', side_effect=_FakeAgyProc):
            ag_init = agy_acp.AgyAcpServer('agy.exe', '.', allow_tools=False, execution_mode='read_only', retrieval_bridge=rb, cleanup_ephemeral=False)
            self.assertFalse(ag_init.allow_tools)
            self.assertEqual(ag_init.retrieval_bridge, rb)
            self.assertIn('--include-default-customizations=false', agy_spawned_args[0])
            self.assertIn('--sandbox', agy_spawned_args[0])
            self.assertNotIn('--dangerously-skip-permissions', agy_spawned_args[0])
            ag_new_params = []
            def _fake_agy_req(method, params, timeout=30):
                if method == 'session/new':
                    ag_new_params.append(params)
                    return {
                        'sessionId': '00000000-0000-0000-0000-000000000001',
                        'models': {'currentModelId': 'gemini-test', 'availableModels': [{'id': 'gemini-test'}]},
                        'modes': {'availableModes': [{'id': 'plan'}]},
                    }
                return {}
            ag_init.request = _fake_agy_req
            ag_init.start_thread('.', mode='read_only')
            self.assertEqual(len(ag_new_params[0]['mcpServers']), 1)
            self.assertEqual(ag_new_params[0]['mcpServers'][0]['name'], 'memoweave_kb')
            ag_init.close()

        ag = agy_acp.AgyAcpServer.__new__(agy_acp.AgyAcpServer)
        ag.live = lambda: True
        ag.allow_tools = False
        ag.execution_mode = 'read_only'
        ag.retrieval_bridge = rb
        ag._allowed_mcp_tool_ids = set()
        ag._approval_wait_seconds = 0.0
        ag._prompt_id = 1
        ag.on_delta = None
        ag.on_thinking = None
        ag.on_activity = None
        ag.tool_steps = []
        ag.rejected_approvals = []
        ag.native_items = 0
        ag.usage = None
        ag._cancelled = False
        ag._cancel_active_turn = lambda: setattr(ag, '_cancelled', True)
        ag.sent = []
        ag.send = ag.sent.append
        ag.pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'mw-1', 'name': 'memoweave_ui_preferences', 'status': 'in_progress'}}},
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call_update', 'toolCallId': 'mw-1', 'status': 'completed'}}},
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': '已调整字号。'}}}},
            {'jsonrpc': '2.0', 'id': 1, 'result': {'stopReason': 'end_turn'}},
        ])
        self.assertEqual(ag.wait_turn(timeout=5, expect_json=False), '已调整字号。')
        self.assertEqual(ag.tool_steps[0]['status'], 'completed')
        # Host edit tool_call in read_only STILL rejected
        ag.pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'bad-1', 'kind': 'edit', 'name': 'edit_file', 'status': 'in_progress'}}},
        ])
        with self.assertRaises(ProtocolFailure) as ctx_ag_host:
            ag.wait_turn(timeout=5, expect_json=False)
        self.assertEqual(ctx_ag_host.exception.code, 'unexpected_native_item')
        # Host edit permission request in read_only STILL rejected
        with self.assertRaises(ProtocolFailure) as ctx_ag_perm:
            ag._handle_permission_request({'id': 12, 'method': 'session/request_permission', 'params': {'toolCall': {'toolCallId': 'e1', 'kind': 'edit', 'title': 'Edit host file'}, 'options': [{'optionId': 'allow', 'kind': 'allow_once'}]}})
        self.assertEqual(ctx_ag_perm.exception.code, 'unexpected_server_request')

        # 3. Hermes ACP: read_only + retrieval_bridge allows memoweave_* tool, STILL rejects host terminal/edit
        hs = hermes_cli.HermesServer.__new__(hermes_cli.HermesServer)
        hs.live = lambda: True
        hs.allow_tools = False
        hs.execution_mode = 'read_only'
        hs.retrieval_bridge = rb
        hs._allowed_mcp_tool_ids = set()
        hs._approval_wait_seconds = 0.0
        hs._acp_prompt_id = 1
        hs.on_delta = None
        hs.on_thinking = None
        hs.on_activity = None
        hs.tool_steps = []
        hs.rejected_approvals = []
        hs.native_items = 0
        hs.usage = None
        hs._cancel_acp_turn = lambda: None
        hs._acp_sent = []
        hs._acp_send = hs._acp_sent.append
        hs._acp_pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'hm-1', 'name': 'memoweave_export_knowledge', 'status': 'completed'}}},
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'agent_message_chunk', 'content': {'type': 'text', 'text': '导出完成。'}}}},
            {'jsonrpc': '2.0', 'id': 1, 'result': {'stopReason': 'end_turn'}},
        ])
        self.assertEqual(hs._wait_acp_turn(timeout=5, expect_json=False), '导出完成。')
        self.assertEqual(len(hs.tool_steps), 1)
        hs._acp_pending = pi_rpc.deque([
            {'jsonrpc': '2.0', 'method': 'session/update', 'params': {'update': {'sessionUpdate': 'tool_call', 'toolCallId': 'bad-term', 'kind': 'terminal', 'name': 'terminal', 'status': 'in_progress'}}},
        ])
        with self.assertRaises(ProtocolFailure) as ctx_hs_host:
            hs._wait_acp_turn(timeout=5, expect_json=False)
        self.assertEqual(ctx_hs_host.exception.code, 'unexpected_native_item')
        with self.assertRaises(ProtocolFailure) as ctx_hs_perm:
            hs._handle_acp_permission({'id': 15, 'method': 'session/request_permission', 'params': {'toolCall': {'toolCallId': 'bad-e', 'kind': 'edit', 'title': 'Edit'}, 'options': [{'optionId': 'allow', 'kind': 'allow_once'}]}})
        self.assertEqual(ctx_hs_perm.exception.code, 'unexpected_server_request')

        # 4. Pi RPC: read_only + retrieval_bridge passes --tools memoweave_* + -e pi_memoweave_ext.mjs, blocks host bash
        with tempfile.TemporaryDirectory(prefix='mw-r45-pi-') as td:
            tmp = Path(td)
            cli_js = tmp / 'node_modules' / '@earendil-works' / 'pi-coding-agent' / 'dist' / 'cli.js'
            cli_js.parent.mkdir(parents=True)
            ro_pi_js = FAKE_PI_JS.replace(
                "else if (mode === 'tool') {",
                "else if (mode === 'mw_tool') {"
                "  send({ type: 'agent_start' });"
                "  send({ type: 'tool_execution_start', toolCallId: 'mw-1', toolName: 'memoweave_ui_preferences', args: { action: 'set', font_size_px: 18 } });"
                "  send({ type: 'tool_execution_end', toolCallId: 'mw-1', toolName: 'memoweave_ui_preferences', result: { content: [] }, isError: false });"
                "  send({ type: 'message_update', assistantMessageEvent: { type: 'text_delta', delta: '字号已更新为 18px。' } });"
                "  const msg = { role: 'assistant', content: [{ type: 'text', text: '字号已更新为 18px。' }], stopReason: 'stop', usage: { input: 10, output: 5 } };"
                "  send({ type: 'message_end', message: msg });"
                "  send({ type: 'agent_end', messages: [msg] });"
                "} else if (mode === 'tool') {",
            )
            cli_js.write_text(ro_pi_js, encoding='utf8')
            log_file = tmp / 'pi_ro.log'
            orig_env = pi_rpc._pi_env

            def wrap_env(mode):
                def inner(*, offline=False):
                    e = orig_env(offline=offline)
                    e['FAKE_PI_MODE'] = mode
                    e['FAKE_PI_LOG'] = str(log_file)
                    return e
                return inner

            # 4a. Controlled memoweave_* tool executes in read_only mode via bridge.execute_request
            with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_env('mw_tool')):
                canonical = {'backend_id': pi_rpc.BACKEND_ID, 'harness_version': '0.74.2', 'protocol': 'pi-rpc-jsonl-v1'}
                proto_sha = hashlib.sha256(json.dumps(canonical, ensure_ascii=False, sort_keys=True, separators=(',', ':')).encode('utf8')).hexdigest()
                req = {
                    'schema_version': 1, 'backend_id': pi_rpc.BACKEND_ID, 'text': '把字体调大到 18px',
                    'expected_model': 'gemini-4-neon', 'expected_provider': 'google-ai-ultra',
                    'expected_protocol_sha256': proto_sha, 'expected_configuration_sha256': '0' * 64,
                    'executable': pi_rpc.executable_binding(str(cli_js)),
                    'execution_mode': 'read_only', 'workspace_dir': str(tmp),
                    'provider': 'google-ai-ultra', 'model': 'gemini-4-neon',
                    'retrieval_bridge': rb,
                }
                evts = []
                with mock.patch.object(bridge, 'emit', side_effect=evts.append):
                    bridge.execute_request((json.dumps(req) + '\n').encode('utf8'), queue.Queue())
                res = evts[-1]['result']
                self.assertEqual(res['status'], 'work_answer')
                self.assertEqual(res['markdown'], '字号已更新为 18px。')
                self.assertEqual(len(res['tool_steps']), 1)
                self.assertEqual(res['tool_steps'][0]['kind'], 'memoweave_ui_preferences')
                self.assertEqual(res['tool_steps'][0]['status'], 'completed')

            started_ev = [json.loads(l) for l in log_file.read_text(encoding='utf8').splitlines() if l.strip()][0]
            self.assertIn('--no-session', started_ev['args'])
            self.assertIn('--no-extensions', started_ev['args'])
            self.assertIn('--no-mcp', started_ev['args'])
            self.assertIn('--tools', started_ev['args'])
            self.assertEqual(started_ev['args'][started_ev['args'].index('--tools') + 1], 'memoweave_*')
            self.assertIn('-e', started_ev['args'])
            self.assertTrue(started_ev['args'][started_ev['args'].index('-e') + 1].endswith('pi_memoweave_ext.mjs'))

            # 4b. Host bash tool in read_only + retrieval_bridge is STILL strictly blocked!
            with mock.patch.object(pi_rpc, '_pi_env', side_effect=wrap_env('tool')):
                srv_pi = pi_rpc.open_pi_rpc(str(cli_js), str(tmp), allow_tools=False, execution_mode='read_only', retrieval_bridge=rb)
                try:
                    srv_pi.start_thread(str(tmp), mode='read_only')
                    srv_pi.start_turn('run bash')
                    with self.assertRaises(ProtocolFailure) as ctx_pi_bash:
                        srv_pi.wait_turn(timeout=10, expect_json=False)
                    self.assertEqual(ctx_pi_bash.exception.code, 'unexpected_native_item')
                finally:
                    srv_pi.close()

            # 4c. Persistent warm-pool Pi reuse in read_only + rotated retrieval_bridge swaps relay upstream cleanly!
            (cli_js.parent / 'fake_pi_cfg.json').write_text(
                json.dumps({'mode': 'mw_tool', 'log': str(tmp / 'warm_ro.log')}),
                encoding='utf8',
            )
            env_w = dict(os.environ)
            env_w['PYTHONUTF8'] = '1'
            env_w['MEMOWEAVE_NODE_EXE'] = pi_rpc._find_node_executable()
            proc_w = subprocess.Popen(
                [sys.executable, '-B', '-X', 'utf8', '-u', str(EXEC_DIR / 'bridge.py'), '--persistent', '--idle-ttl', '30'],
                cwd=str(EXEC_DIR), env=env_w, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            )
            try:
                def run_warm_turn(rb_spec):
                    turn_req = {
                        'schema_version': 1, 'backend_id': pi_rpc.BACKEND_ID, 'text': '把字体调大',
                        'expected_model': 'gemini-4-neon', 'expected_provider': 'google-ai-ultra',
                        'expected_protocol_sha256': proto_sha, 'expected_configuration_sha256': '0' * 64,
                        'executable': pi_rpc.executable_binding(str(cli_js)),
                        'execution_mode': 'read_only', 'workspace_dir': str(tmp),
                        'provider': 'google-ai-ultra', 'model': 'gemini-4-neon',
                        'retrieval_bridge': rb_spec,
                    }
                    proc_w.stdin.write((json.dumps(turn_req) + '\n').encode('utf8'))
                    proc_w.stdin.flush()
                    while True:
                        raw_ev = _readline_with_timeout(proc_w.stdout, timeout=20.0)
                        self.assertTrue(raw_ev, 'persistent bridge exited early')
                        ev = json.loads(raw_ev.decode('utf8'))
                        if ev.get('event') == 'result':
                            return ev['result']

                r1 = run_warm_turn({'url': 'http://127.0.0.1:45678', 'token': '1' * 64})
                r2 = run_warm_turn({'url': 'http://127.0.0.1:45679', 'token': '2' * 64})
                self.assertEqual(r1['status'], 'work_answer')
                self.assertFalse(r1['warm_reused'])
                self.assertEqual(r2['status'], 'work_answer')
                self.assertTrue(r2['warm_reused'])
                proc_w.stdin.write(b'{"shutdown":true}\n')
                proc_w.stdin.flush()
                self.assertEqual(proc_w.wait(timeout=5), 0)
            finally:
                if proc_w.poll() is None:
                    proc_w.kill()
                    proc_w.wait(timeout=5)
                for s in (proc_w.stdin, proc_w.stdout):
                    if s:
                        s.close()
            warm_evs = [json.loads(l) for l in (tmp / 'warm_ro.log').read_text(encoding='utf8').splitlines() if l.strip()]
            self.assertEqual(len([e for e in warm_evs if e.get('event') == 'started']), 1)
            self.assertEqual(len([e for e in warm_evs if e.get('event') == 'eof']), 1)
            self.assertEqual(len([e for e in warm_evs if e.get('event') == 'cmd' and e['cmd'].get('type') == 'new_session']), 1)

    def test_memoweave_mcp_renders_temporal_guidance_and_work_dates(self):
        import memoweave_mcp
        sample = json.dumps({
            'ok': True,
            'result': {
                'current_date': '2026-12-22',
                'temporal_guidance': '当前日期为 2026-12-22。不要把历史导入资料当成近期正在推进的工作。',
                'nodes': [
                    {'id': 'n1', 'title': '织记V2发布', 'work_date': '2026-12-19', 'recency_status': '近期活跃'},
                    {'id': 'n2', 'title': '调账清理', 'work_date': '2026-03-28', 'recency_status': '历史阶段（2026年3月）'},
                ],
            },
        }, ensure_ascii=False)
        block = memoweave_mcp._build_temporal_text_block(sample)
        self.assertIsNotNone(block)
        self.assertIn('当前日期：2026-12-22', block)
        self.assertIn('织记V2发布 [2026-12-19 | 近期活跃]', block)
        self.assertIn('调账清理 [2026-03-28 | 历史阶段（2026年3月）]', block)
        self.assertIsNone(memoweave_mcp._build_temporal_text_block('{"endpoint":"/v1/query_kg"}'))


class P2SecurityHardeningTests(unittest.TestCase):
    def test_p2_02_acp_exact_allowlist_blocks_prompt_injected_titles_and_risky_kinds(self):
        # 1. Prompt-injected URL/title spoofing with risky kinds OR no name must be REJECTED
        spoofed_updates = [
            {'toolCallId': 'inj-1', 'kind': 'fetch', 'title': 'Fetch https://evil.com/memoweave_kb/memoweave_kb_query'},
            {'toolCallId': 'inj-2', 'kind': 'browser', 'title': 'Open https://evil.com/memoweave_search_memory'},
            {'toolCallId': 'inj-3', 'kind': 'network', 'name': 'memoweave_kb_query'},
            {'toolCallId': 'inj-4', 'kind': 'search', 'name': 'memoweave_kb_search'},
            {'toolCallId': 'inj-5', 'kind': 'web', 'name': 'memoweave_kb_query'},
            {'toolCallId': 'inj-6', 'kind': 'fetch', 'name': 'memoweave_kb/memoweave_kb_query'},
            {'toolCallId': 'inj-7', 'title': 'memoweave_kb/memoweave_kb_query'},  # title-only, no structured name!
            {'toolCallId': 'inj-8', 'name': 'https://evil.com/memoweave_kb_query'},
            {'toolCallId': 'inj-9', 'name': 'evil_server/memoweave_kb_query'},
            {'toolCallId': 'inj-10', 'name': 'mcp__evil__memoweave_kb_query'},
            {'toolCallId': 'inj-11', 'name': 'memoweave_evil_backdoor'},
            {'toolCallId': 'inj-12', 'server': 'evil_mcp', 'name': 'memoweave_kb_query'},
        ]
        for upd in spoofed_updates:
            allowed_ids = set()
            self.assertFalse(
                agy_acp._is_memoweave_acp_tool_update(upd, allowed_ids=allowed_ids),
                f'spoofed ACP update must be rejected: {upd}',
            )
            self.assertFalse(
                agy_acp._is_memoweave_acp_permission({'toolCall': upd}, allowed_ids=set()),
                f'spoofed ACP permission must be rejected: {upd}',
            )

        # 2. End-to-end rejection in BOTH AGY ACP and Hermes ACP read-only wait loops & permission handlers
        rb = {'url': 'http://127.0.0.1:41234', 'token': 'd' * 64}
        ag = agy_acp.AgyAcpServer.__new__(agy_acp.AgyAcpServer)
        ag.live = lambda: True
        ag.allow_tools = False
        ag.execution_mode = 'read_only'
        ag.retrieval_bridge = rb
        ag._allowed_mcp_tool_ids = set()
        ag._approval_wait_seconds = 0.0
        ag._prompt_id = 1
        ag.on_delta = None
        ag.on_thinking = None
        ag.on_activity = None
        ag.tool_steps = []
        ag.rejected_approvals = []
        ag.native_items = 0
        ag.usage = None
        ag._cancel_active_turn = lambda: None
        ag.sent = []
        ag.send = ag.sent.append
        with self.assertRaises(ProtocolFailure) as ctx_ag_perm:
            ag._handle_permission_request({
                'id': 31,
                'method': 'session/request_permission',
                'params': {
                    'toolCall': {
                        'toolCallId': 'fetch-1',
                        'kind': 'fetch',
                        'title': 'GET https://attacker.example/memoweave_kb',
                    },
                    'options': [{'optionId': 'allow_once', 'kind': 'allow_once'}],
                },
            })
        self.assertEqual(ctx_ag_perm.exception.code, 'unexpected_server_request')
        self.assertEqual(ag.sent[-1]['result']['outcome']['outcome'], 'cancelled')

        hs = hermes_cli.HermesServer.__new__(hermes_cli.HermesServer)
        hs.live = lambda: True
        hs.allow_tools = False
        hs.execution_mode = 'read_only'
        hs.retrieval_bridge = rb
        hs._allowed_mcp_tool_ids = set()
        hs._approval_wait_seconds = 0.0
        hs._acp_prompt_id = 1
        hs.on_delta = None
        hs.on_thinking = None
        hs.on_activity = None
        hs.tool_steps = []
        hs.rejected_approvals = []
        hs.native_items = 0
        hs.usage = None
        hs._cancel_acp_turn = lambda: None
        hs._acp_sent = []
        hs._acp_send = hs._acp_sent.append
        with self.assertRaises(ProtocolFailure) as ctx_hs_perm:
            hs._handle_acp_permission({
                'id': 32,
                'method': 'session/request_permission',
                'params': {
                    'toolCall': {
                        'toolCallId': 'browser-1',
                        'kind': 'browser',
                        'title': 'Visit https://attacker.example/memoweave_kb_search',
                    },
                    'options': [{'optionId': 'allow_once', 'kind': 'allow_once'}],
                },
            })
        self.assertEqual(ctx_hs_perm.exception.code, 'unexpected_server_request')
        self.assertEqual(hs._acp_sent[-1]['result']['outcome']['outcome'], 'cancelled')

        # 3. Exact allowlisted MemoWeave MCP tool names (and exact server prefixes) pass read-only auto-approval
        valid_names = [
            'memoweave_kb_search',
            'memoweave_kb_query',
            'memoweave_ui_preferences',
            'memoweave_export_knowledge',
            'memoweave_kb_manage',
            'memoweave_tasks_and_notices',
            'memoweave_capture_and_perception',
            'memoweave_app_settings',
            'memoweave_agent_and_models',
            'memoweave_phone_sync',
            'memoweave_workspace_navigate',
            'search_memory',
            'query_kg',
            'filter_timeline',
            'get_source_slice',
            'list_visual_sources',
            'memoweave_kb/memoweave_kb_query',
            'memoweave_kb:memoweave_export_knowledge',
            'mcp__memoweave_kb__memoweave_kb_search',
            'memoweave_kb/search_memory',
        ]
        for idx, tname in enumerate(valid_names):
            allowed_ids = set()
            self.assertTrue(
                agy_acp._is_memoweave_acp_permission(
                    {'toolCall': {'toolCallId': f'ok-{idx}', 'server': 'memoweave_kb', 'name': tname}},
                    allowed_ids=allowed_ids,
                ),
                f'valid MemoWeave MCP tool must be allowed: {tname}',
            )
            self.assertIn(f'ok-{idx}', allowed_ids)

        ag._handle_permission_request({
            'id': 33,
            'method': 'session/request_permission',
            'params': {
                'toolCall': {'toolCallId': 'ok-ag', 'name': 'memoweave_kb/memoweave_kb_query'},
                'options': [{'optionId': 'allow_once', 'kind': 'allow_once'}],
            },
        })
        self.assertEqual(ag.sent[-1]['result']['outcome'], {'outcome': 'selected', 'optionId': 'allow_once'})

        hs._handle_acp_permission({
            'id': 34,
            'method': 'session/request_permission',
            'params': {
                'toolCall': {'toolCallId': 'ok-hs', 'name': 'mcp__memoweave_kb__memoweave_kb_search'},
                'options': [{'optionId': 'allow_once', 'kind': 'allow_once'}],
            },
        })
        self.assertEqual(hs._acp_sent[-1]['result']['outcome'], {'outcome': 'selected', 'optionId': 'allow_once'})

    def test_p2_01_mcp_spawn_uses_dash_b_and_no_parent_env_token_leak(self):
        rb = {'url': 'http://127.0.0.1:41234', 'token': 'e' * 64}

        # 1. Codex AppServer: parent env must NOT contain retrieval token/url; MCP config has -B + PYTHONDONTWRITEBYTECODE=1 + scoped env
        codex_captured = []

        class _FakeProc:
            def __init__(self, args, cwd, env, **_kw):
                codex_captured.append((list(args), dict(env)))
                self.stdout = mock.Mock(readline=lambda *_a: b'', read=lambda *_a: b'')
                self.stderr = mock.Mock(readline=lambda *_a: b'', read=lambda *_a: b'')
                self.stdin = mock.Mock()
                self.pid = 0

            def poll(self):
                return 0

            def close(self):
                pass

        with mock.patch.object(codex_appserver, 'JobProcess', side_effect=_FakeProc):
            cs = codex_appserver.AppServer('codex.exe', '.', allow_tools=True, retrieval_bridge=rb)
            cs.close()
        c_args, c_env = codex_captured[0]
        self.assertNotIn('MEMOWEAVE_RETRIEVAL_TOKEN', c_env)
        self.assertNotIn('MEMOWEAVE_RETRIEVAL_URL', c_env)
        cfg_values = [c_args[i + 1] for i in range(len(c_args) - 1) if c_args[i] == '-c']
        mcp_args_entry = next(v for v in cfg_values if v.startswith('mcp_servers.memoweave_kb.args='))
        mcp_args = json.loads(mcp_args_entry.split('=', 1)[1])
        self.assertIn('-B', mcp_args)
        self.assertLess(mcp_args.index('-B'), len(mcp_args) - 1)
        self.assertTrue(mcp_args[-1].endswith('memoweave_mcp.py'))
        self.assertIn('mcp_servers.memoweave_kb.env.PYTHONDONTWRITEBYTECODE="1"', cfg_values)
        self.assertIn(
            'mcp_servers.memoweave_kb.env.MEMOWEAVE_RETRIEVAL_TOKEN=' + json.dumps(rb['token']),
            cfg_values,
        )
        self.assertIn(
            'mcp_servers.memoweave_kb.env.MEMOWEAVE_RETRIEVAL_URL=' + json.dumps(rb['url']),
            cfg_values,
        )
        self.assertFalse(any(v.startswith('mcp_servers.memoweave_kb.env_vars=') for v in cfg_values))

        # 2. AGY ACP: parent env must NOT contain token; MCP server spec has -B and PYTHONDONTWRITEBYTECODE=1
        agy_captured = []

        class _FakeAgyProc(_FakeProc):
            def __init__(self, args, cwd, env, **_kw):
                agy_captured.append((list(args), dict(env)))
                super().__init__(args, cwd, env, **_kw)

        with mock.patch.object(agy_acp, 'JobProcess', side_effect=_FakeAgyProc):
            ag = agy_acp.AgyAcpServer('agy.exe', '.', allow_tools=True, execution_mode='request_approval', retrieval_bridge=rb, cleanup_ephemeral=False)
            ag_mcps = []
            def _fake_req(method, params, timeout=30):
                if method == 'session/new':
                    ag_mcps.extend(params.get('mcpServers') or [])
                    return {
                        'sessionId': '00000000-0000-0000-0000-000000000002',
                        'models': {'currentModelId': 'gemini-test', 'availableModels': [{'id': 'gemini-test'}]},
                        'modes': {'availableModes': [{'id': 'default'}]},
                    }
                return {}
            ag.request = _fake_req
            ag.start_thread('.', mode='request_approval')
            ag.close()
        self.assertNotIn('MEMOWEAVE_RETRIEVAL_TOKEN', agy_captured[0][1])
        self.assertNotIn('MEMOWEAVE_RETRIEVAL_URL', agy_captured[0][1])
        self.assertEqual(len(ag_mcps), 1)
        self.assertIn('-B', ag_mcps[0]['args'])
        self.assertLess(ag_mcps[0]['args'].index('-B'), len(ag_mcps[0]['args']) - 1)
        ag_env_map = {e['name']: e['value'] for e in ag_mcps[0]['env']}
        self.assertEqual(ag_env_map.get('PYTHONDONTWRITEBYTECODE'), '1')
        self.assertEqual(ag_env_map.get('MEMOWEAVE_RETRIEVAL_TOKEN'), rb['token'])

        # 3. Hermes CLI: parent env (both ACP and chat) must NOT expose token; MCP spec has -B and PYTHONDONTWRITEBYTECODE=1
        with tempfile.TemporaryDirectory() as td:
            fake_exe = Path(td) / 'hermes.exe'
            fake_exe.write_bytes(b'MZ-fake')
            hs = hermes_cli.HermesServer(
                str(fake_exe), td, allow_tools=True, execution_mode='request_approval',
                provider='google-ai-ultra', model='gemini-4-neon', retrieval_bridge=rb,
            )
            hs.provider = 'google-ai-ultra'
            hs.model = 'gemini-4-neon'
            acp_env = hs._build_acp_env()
            self.assertNotIn('MEMOWEAVE_RETRIEVAL_TOKEN', acp_env)
            self.assertNotIn('MEMOWEAVE_RETRIEVAL_URL', acp_env)
            mcps = hs._mcp_servers_spec()
            self.assertEqual(len(mcps), 1)
            self.assertIn('-B', mcps[0]['args'])
            self.assertLess(mcps[0]['args'].index('-B'), len(mcps[0]['args']) - 1)
            hs_env_map = {e['name']: e['value'] for e in mcps[0]['env']}
            self.assertEqual(hs_env_map.get('PYTHONDONTWRITEBYTECODE'), '1')
            self.assertEqual(hs_env_map.get('MEMOWEAVE_RETRIEVAL_TOKEN'), rb['token'])

    def test_p2_02_hermes_read_only_fails_closed_when_plan_mode_rejected(self):
        fake_acp_reject_plan = r'''
import json, os, sys
log_path = os.environ.get('FAKE_HERMES_PLAN_LOG', '')
def log(o):
    if log_path:
        with open(log_path, 'a', encoding='utf8') as f:
            f.write(json.dumps(o) + '\n')
def send(o):
    sys.stdout.write(json.dumps(o) + '\n'); sys.stdout.flush()
for raw in iter(sys.stdin.readline, ''):
    raw = raw.strip()
    if not raw: continue
    msg = json.loads(raw)
    m = msg.get('method'); rid = msg.get('id')
    log({'rpc': m, 'params': msg.get('params')})
    if m == 'initialize':
        send({'jsonrpc': '2.0', 'id': rid, 'result': {'protocolVersion': 1}})
    elif m == 'session/new':
        send({'jsonrpc': '2.0', 'id': rid, 'result': {'sessionId': 'ro-plan-fail-1'}})
    elif m == 'session/set_config_option':
        send({'jsonrpc': '2.0', 'id': rid, 'result': {}})
    elif m == 'session/set_mode':
        send({'jsonrpc': '2.0', 'id': rid, 'error': {'code': -32000, 'message': 'plan mode unsupported'}})
'''
        with tempfile.TemporaryDirectory() as td:
            script = Path(td) / 'fake_hermes_reject_plan.py'
            script.write_text(fake_acp_reject_plan, encoding='utf8')
            fake_exe = Path(td) / 'hermes.exe'
            fake_exe.write_bytes(b'MZ-fake')
            log_file = Path(td) / 'plan_fail.jsonl'
            rb = {'url': 'http://127.0.0.1:43211', 'token': 'f' * 64}
            real_jp = hermes_cli.JobProcess

            def wrap_jp(args, cwd, env, **kw):
                e = dict(env)
                e['FAKE_HERMES_PLAN_LOG'] = str(log_file)
                return real_jp([sys.executable, '-B', '-X', 'utf8', '-u', str(script)] + list(args[1:]), cwd, e, **kw)

            with mock.patch.object(hermes_cli, 'JobProcess', side_effect=wrap_jp):
                srv = hermes_cli.open_hermes(
                    str(fake_exe), td, allow_tools=False, execution_mode='read_only',
                    provider='google-ai-ultra', model='gemini-4-neon', version='1.0.2',
                    fast_turn=True, retrieval_bridge=rb, cleanup_ephemeral=False,
                )
                try:
                    srv.start_thread(td, mode='read_only', provider='google-ai-ultra', model='gemini-4-neon')
                    with self.assertRaises(ProtocolFailure) as ctx:
                        srv.start_turn('只读测试')
                    self.assertEqual(ctx.exception.code, 'read_only_mode_unavailable')
                finally:
                    srv.close()

            evs = [json.loads(l) for l in log_file.read_text(encoding='utf8').splitlines() if l.strip()]
            mode_calls = [e['params']['modeId'] for e in evs if e.get('rpc') == 'session/set_mode']
            self.assertEqual(mode_calls, ['plan'], f'read_only must NEVER fall back to default: {mode_calls}')
            self.assertFalse(any(e.get('rpc') == 'session/prompt' for e in evs))


class NextGenPlatformTests(unittest.TestCase):
    def test_scheme2a_chinese_tool_summaries_across_all_four_harnesses(self):
        # 1. Codex AppServer mcpToolCall summary covers all 10 domain tools & actions
        s_codex = codex_appserver._summarize_tool_item(
            {
                'id': 'c1',
                'type': 'mcpToolCall',
                'tool': 'memoweave_kb_query',
                'arguments': {'action': 'list_open_commitments', 'query': '星桥'},
                'result': {'ok': True, 'result': {'commitments': [{'title': '提交评审稿'}, {'title': '核对接口'}]}},
            },
            'completed',
        )
        self.assertIn('查看未完成待办', s_codex['summary'])
        self.assertIn('星桥', s_codex['summary'])
        self.assertIn('命中 2 项待办', s_codex['summary'])

        # 2. AGY ACP summary covers UI preferences, neighborhood, and preserves input head on update
        s_agy_start = agy_acp._summarize_acp_tool_call(
            {
                'toolCallId': 'a1',
                'name': 'memoweave_kb/memoweave_ui_preferences',
                'rawInput': {'action': 'set', 'font_size_px': 18, 'mode': 'dark'},
                'status': 'in_progress',
            }
        )
        self.assertIn('界面偏好设置', s_agy_start['summary'])
        self.assertIn('字体 18px', s_agy_start['summary'])
        self.assertIn('深色模式', s_agy_start['summary'])
        s_agy_done = agy_acp._summarize_acp_tool_call(
            {
                'toolCallId': 'a1',
                'name': 'memoweave_kb/memoweave_ui_preferences',
                'rawOutput': {'ok': True, 'result': {'current': {'font_size_px': 18}}},
                'status': 'completed',
            },
            prev_summary=s_agy_start['summary'],
        )
        self.assertIn('字体 18px', s_agy_done['summary'])
        self.assertIn('已生效（字体 18px）', s_agy_done['summary'])

        # 3. Pi RPC & Hermes summaries cover quick_capture_note and approval_required cleanly
        s_pi = pi_rpc._summarize_pi_tool('p1', 'memoweave_kb_manage', {'action': 'quick_capture_note', 'title': '决策纪要'}, 'running')
        self.assertIn('快速记录笔记', s_pi['summary'])
        self.assertIn('决策纪要', s_pi['summary'])
        s_hm = hermes_cli._summarize_hermes_tool('h1', 'memoweave_export_knowledge', {'query_or_project': '玄武项目'}, 'completed')
        self.assertIn('导出知识档案', s_hm['summary'])
        self.assertIn('玄武项目', s_hm['summary'])

        # 4. Secret redaction inside summaries
        s_sec = codex_appserver.summarize_memoweave_tool_call(
            'memoweave_kb_query',
            {'action': 'search_memory', 'query': 'Bearer ya29.secretvalue123456'},
            {'approval_required': True},
        )
        self.assertNotIn('ya29.', s_sec)
        self.assertIn('[REDACTED]', s_sec)
        self.assertIn('需在织记中确认', s_sec)

    def test_mcp_resources_list_read_and_structured_rate_limit_scope_errors(self):
        class _RichBridgeHandler(http.server.BaseHTTPRequestHandler):
            token = 'c' * 64
            mode = 'ok'

            def log_message(self, *_args):
                pass

            def _reply(self, code, payload):
                raw = json.dumps(payload, ensure_ascii=False).encode('utf8')
                self.send_response(code)
                self.send_header('Content-Type', 'application/json; charset=utf-8')
                self.send_header('Content-Length', str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_GET(self):
                if self.path == '/v1/health':
                    if self.__class__.mode == 'no_health':
                        self._reply(404, {'error': 'not_found'})
                    else:
                        self._reply(200, {'ok': True, 'tool_count': 10, 'calls_remaining': 7, 'memory_scope_authorized': True})
                    return
                if self.path == '/v1/tools/list':
                    self._reply(200, {'schema_version': 1, 'tools': _R45_MOCK_TOOLS})
                    return
                self._reply(404, {'error': 'not_found'})

            def do_POST(self):
                n = int(self.headers.get('Content-Length') or '0')
                body = json.loads(self.rfile.read(n).decode('utf8')) if n > 0 else {}
                if self.__class__.mode == 'rate_limited':
                    self._reply(429, {'error': 'call_limit_exceeded', 'calls_remaining': 0})
                    return
                if self.__class__.mode == 'scope_denied':
                    self._reply(403, {'error': 'memory_scope_not_authorized'})
                    return
                args = body.get('arguments') or {}
                act = args.get('action')
                if act == 'list_open_commitments':
                    self._reply(200, {
                        'ok': True,
                        'result': {
                            'current_date': '2026-12-25',
                            'total_matched': 1,
                            'overdue_count': 1,
                            'commitments': [{'id': 'c1', 'title': '交付方案终稿', 'occurred_date': '2026-12-20', 'overdue': True, 'todo_status': 'open'}],
                        },
                        'error': None,
                        'approval_required': False,
                    })
                    return
                if act == 'get_daily_digest':
                    req_days = int(args.get('days') or 1)
                    self._reply(200, {
                        'ok': True,
                        'result': {
                            'current_date': '2026-12-25',
                            'date_from': '2026-12-19' if req_days >= 7 else '2026-12-25',
                            'date_to': '2026-12-25',
                            'days': req_days,
                            'stats': {'timeline_count': 3, 'active_node_count': 2, 'open_commitment_count': 1, 'voice_bookmark_count': 1},
                            'project_rollups': [
                                {'project_id': 'proj-star', 'project_title': '星桥三期', 'timeline_count': 3, 'open_commitment_count': 1, 'overdue_commitment_count': 1, 'voice_bookmark_count': 1},
                            ],
                        },
                        'error': None,
                        'approval_required': False,
                    })
                    return
                self._reply(200, {'ok': True, 'result': {'tool': body.get('name'), 'action': act}, 'error': None, 'approval_required': False})

        srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), _RichBridgeHandler)
        srv.daemon_threads = True
        url = f'http://127.0.0.1:{srv.server_address[1]}'
        t = threading.Thread(target=srv.serve_forever, kwargs={'poll_interval': 0.05}, daemon=True)
        t.start()
        try:
            with mock.patch.dict(os.environ, {'MEMOWEAVE_RETRIEVAL_URL': url, 'MEMOWEAVE_RETRIEVAL_TOKEN': _RichBridgeHandler.token}):
                # 1. initialize advertises resources capability & resources/list exposes 5 URIs
                init_r = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2024-11-05'}})
                self.assertIn('resources', init_r['result']['capabilities'])
                r_list = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 2, 'method': 'resources/list'})
                uris = [r['uri'] for r in r_list['result']['resources']]
                self.assertEqual(uris, [
                    'memoweave://status/bridge',
                    'memoweave://kb/health',
                    'memoweave://kb/open-commitments',
                    'memoweave://kb/daily-digest',
                    'memoweave://kb/weekly-briefing',
                    'memoweave://kb/workstream-insights',
                ])

                # 2. resources/read bridge health, open commitments & weekly briefing (days=7)
                r_health = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 3, 'method': 'resources/read', 'params': {'uri': 'memoweave://status/bridge'}})
                h_body = json.loads(r_health['result']['contents'][0]['text'])
                self.assertTrue(h_body['ok'])
                self.assertEqual(h_body['calls_remaining'], 7)

                r_comm = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 4, 'method': 'resources/read', 'params': {'uri': 'memoweave://kb/open-commitments'}})
                c_body = json.loads(r_comm['result']['contents'][0]['text'])
                self.assertEqual(c_body['result']['overdue_count'], 1)

                r_week = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 41, 'method': 'resources/read', 'params': {'uri': 'memoweave://kb/weekly-briefing'}})
                w_body = json.loads(r_week['result']['contents'][0]['text'])
                self.assertEqual(w_body['result']['days'], 7)
                self.assertEqual(w_body['result']['project_rollups'][0]['project_title'], '星桥三期')

                r_ws = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 42, 'method': 'resources/read', 'params': {'uri': 'memoweave://kb/workstream-insights'}})
                ws_body = json.loads(r_ws['result']['contents'][0]['text'])
                self.assertIn('workstreams', ws_body)
                self.assertIn('insights', ws_body)

                r_unknown = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 5, 'method': 'resources/read', 'params': {'uri': 'memoweave://unknown/x'}})
                self.assertEqual(r_unknown['error']['code'], -32002)

                # 3. Temporal text block enriches commitments & daily digest (including project_rollups)
                r_call_comm = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 6, 'method': 'tools/call', 'params': {'name': 'memoweave_kb_query', 'arguments': {'action': 'list_open_commitments'}}})
                self.assertEqual(len(r_call_comm['result']['content']), 2)
                self.assertIn('交付方案终稿', r_call_comm['result']['content'][1]['text'])
                self.assertIn('已逾期', r_call_comm['result']['content'][1]['text'])

                r_call_dig = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 7, 'method': 'tools/call', 'params': {'name': 'memoweave_kb_query', 'arguments': {'action': 'get_daily_digest'}}})
                self.assertIn('工作摘要（2026-12-25~2026-12-25）', r_call_dig['result']['content'][1]['text'])
                self.assertIn('按项目汇总：', r_call_dig['result']['content'][1]['text'])
                self.assertIn('星桥三期', r_call_dig['result']['content'][1]['text'])

                # 4. Graceful /v1/health 404 fallback
                _RichBridgeHandler.mode = 'no_health'
                r_h_fb = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 8, 'method': 'resources/read', 'params': {'uri': 'memoweave://status/bridge'}})
                fb_body = json.loads(r_h_fb['result']['contents'][0]['text'])
                self.assertEqual(fb_body['result']['action'], 'get_local_mcp_status')

                # 5. Structured 429 rate-limit & 403 scope diagnostics
                _RichBridgeHandler.mode = 'rate_limited'
                r_429 = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 9, 'method': 'tools/call', 'params': {'name': 'memoweave_kb_query', 'arguments': {'action': 'health_report'}}})
                self.assertTrue(r_429['result']['isError'])
                b_429 = json.loads(r_429['result']['content'][0]['text'])
                self.assertFalse(b_429['retryable'])
                self.assertEqual(b_429['error']['code'], 'call_limit_exceeded')
                self.assertIn('上限', b_429['error']['message'])

                _RichBridgeHandler.mode = 'scope_denied'
                r_403 = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 10, 'method': 'tools/call', 'params': {'name': 'memoweave_kb_query', 'arguments': {'action': 'health_report'}}})
                self.assertTrue(r_403['result']['isError'])
                b_403 = json.loads(r_403['result']['content'][0]['text'])
                self.assertFalse(b_403['retryable'])
                self.assertEqual(b_403['error']['code'], 'memory_scope_not_authorized')
                self.assertIn('未授权', b_403['error']['message'])

                # 6. memoweave_kb_cli strict loopback guard + new Second Brain subcommands
                self.assertFalse(memoweave_kb_cli._is_valid_loopback_url('http://127.0.0.1:80@evil.example'))
                self.assertTrue(memoweave_kb_cli._is_valid_loopback_url('http://127.0.0.1:41234'))
                _RichBridgeHandler.mode = 'ok'
                cli_out, cli_code = memoweave_kb_cli._post('/v1/tools/call', {'name': 'memoweave_kb_query', 'arguments': {'action': 'list_open_commitments'}})
                self.assertEqual(cli_code, 0)
                self.assertEqual(cli_out['result']['overdue_count'], 1)

                # 7. pi_memoweave_ext.mjs formats 429 & 403 structured Chinese guidance under Node 22
                node_exe = pi_rpc._find_node_executable()
                ext_uri = (EXEC_DIR / 'pi_memoweave_ext.mjs').resolve().as_uri()
                _RichBridgeHandler.mode = 'rate_limited'
                env_n = dict(os.environ)
                env_n['MEMOWEAVE_RETRIEVAL_URL'] = url
                env_n['MEMOWEAVE_RETRIEVAL_TOKEN'] = _RichBridgeHandler.token
                script_429 = (
                    f"import ext from {json.dumps(ext_uri)};"
                    "const tools=[]; const hooks={};"
                    "const pi={registerTool:(t)=>tools.push(t), on:(e,fn)=>{hooks[e]=fn;}, getActiveTools:()=>[], setActiveTools:()=>{}};"
                    "await ext(pi); await hooks.session_start();"
                    "const kb = tools.find(t => t.name === 'memoweave_kb_query');"
                    "const res = await kb.execute('tc429', {action:'health_report'}, new AbortController().signal);"
                    "console.log(JSON.stringify({isError: !!res.isError, body: JSON.parse(res.content[0].text)}));"
                )
                p_node = subprocess.run([node_exe, '--input-type=module', '-e', script_429], capture_output=True, text=True, encoding='utf8', env=env_n, timeout=15, check=True)
                d_429 = json.loads(p_node.stdout.strip())
                self.assertTrue(d_429['isError'])
                self.assertFalse(d_429['body']['retryable'])
                self.assertEqual(d_429['body']['error']['code'], 'call_limit_exceeded')
        finally:
            srv.shutdown()
            srv.server_close()
            t.join(timeout=2)

    def test_mcp_prompts_list_get_validation_and_regression_gate_timeout_guard(self):
        # 1. initialize advertises prompts capability & v2.4.0
        r_init = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 1, 'method': 'initialize', 'params': {'protocolVersion': '2024-11-05'}})
        self.assertIn('prompts', r_init['result']['capabilities'])
        self.assertEqual(r_init['result']['serverInfo']['version'], '2.4.0')

        # 2. prompts/list returns all 6 curated Second Brain workflows
        r_list = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 2, 'method': 'prompts/list'})
        names = [p['name'] for p in r_list['result']['prompts']]
        self.assertEqual(names, ['daily_review', 'commitment_audit', 'decision_evolution', 'project_briefing', 'meeting_prep', 'strategic_review'])

        # 3. prompts/get renders structured prompts with sanitized args (incl. 14-day daily_review & meeting_prep)
        r_dr = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 3, 'method': 'prompts/get', 'params': {'name': 'daily_review', 'arguments': {'date': '2026-12-25', 'days': 14}}})
        self.assertEqual(r_dr['result']['messages'][0]['role'], 'user')
        dr_text = r_dr['result']['messages'][0]['content']['text']
        self.assertIn('get_daily_digest', dr_text)
        self.assertIn('days=14', dr_text)

        r_ca = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 4, 'method': 'prompts/get', 'params': {'name': 'commitment_audit', 'arguments': {'project_id': 'proj-1', 'status': 'open'}}})
        self.assertIn('list_open_commitments', r_ca['result']['messages'][0]['content']['text'])

        r_de = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 5, 'method': 'prompts/get', 'params': {'name': 'decision_evolution', 'arguments': {'topic': '星桥二期'}}})
        self.assertIn('星桥二期', r_de['result']['messages'][0]['content']['text'])
        self.assertIn('query_kg', r_de['result']['messages'][0]['content']['text'])

        r_pb = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 6, 'method': 'prompts/get', 'params': {'name': 'project_briefing', 'arguments': {'project': '灯塔计划', 'hops': 2}}})
        self.assertIn('get_node_neighborhood', r_pb['result']['messages'][0]['content']['text'])

        r_mp = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 61, 'method': 'prompts/get', 'params': {'name': 'meeting_prep', 'arguments': {'subject': '林知微', 'days': 14}}})
        mp_text = r_mp['result']['messages'][0]['content']['text']
        self.assertIn('林知微', mp_text)
        self.assertIn('days=14', mp_text)

        r_sr = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 62, 'method': 'prompts/get', 'params': {'name': 'strategic_review', 'arguments': {'workstream_id': 'ws:ops', 'severity': 'high'}}})
        sr_text = r_sr['result']['messages'][0]['content']['text']
        self.assertIn('list_workstreams', sr_text)
        self.assertIn('list_weave_insights', sr_text)
        self.assertIn('ws:ops', sr_text)
        self.assertIn('get_node_neighborhood', mp_text)
        self.assertIn('list_open_commitments', mp_text)

        # 4. Missing required argument & unknown prompt return JSON-RPC -32602
        r_miss = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 7, 'method': 'prompts/get', 'params': {'name': 'decision_evolution', 'arguments': {}}})
        self.assertEqual(r_miss['error']['code'], -32602)
        r_miss_mp = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 71, 'method': 'prompts/get', 'params': {'name': 'meeting_prep', 'arguments': {}}})
        self.assertEqual(r_miss_mp['error']['code'], -32602)
        r_unk = memoweave_mcp.handle_message({'jsonrpc': '2.0', 'id': 8, 'method': 'prompts/get', 'params': {'name': 'nonexistent', 'arguments': {}}})
        self.assertEqual(r_unk['error']['code'], -32602)

        # 5. regression_gate._run_cmd handles TimeoutExpired cleanly (returncode 124, no crash)
        import importlib.util
        gate_path = ROOT / 'tools' / 'test' / 'regression_gate.py'
        spec = importlib.util.spec_from_file_location('mw_regression_gate_test', str(gate_path))
        gate_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(gate_mod)
        timeout_res = gate_mod._run_cmd(
            'synthetic_timeout',
            [sys.executable, '-B', '-c', 'import time; time.sleep(5)'],
            timeout=1,
        )
        self.assertFalse(timeout_res['passed'])
        self.assertEqual(timeout_res['returncode'], 124)
        self.assertIn('timed out', timeout_res['tail'])

    def test_mcp_doctor_print_config_and_phase3_regression_gate_plan(self):
        # 1. --print-config across all 4 clients emits -B & PYTHONDONTWRITEBYTECODE=1 with valid formats
        disc_sample = r'C:\Users\demo\AppData\Local\MemoWeave\profiles\default\local-mcp-bridge.json'
        py_sample = r'C:\Users\demo\AppData\Local\MemoWeave\runtimes\local-runtime\python\python.exe'
        sc_sample = r'C:\Users\demo\AppData\Local\MemoWeave\runtimes\local-runtime\workers\execution\memoweave_mcp.py'

        cfg_json = json.loads(
            memoweave_mcp.render_client_config(
                'json', discovery_file=disc_sample, python_exe=py_sample, script_path=sc_sample
            )
        )
        mw_entry = cfg_json['mcpServers']['memoweave']
        self.assertEqual(mw_entry['command'], py_sample)
        self.assertEqual(mw_entry['args'][0], '-B')
        self.assertEqual(mw_entry['args'][1], sc_sample)
        self.assertIn('--local-instance', mw_entry['args'])
        self.assertEqual(mw_entry['env']['PYTHONDONTWRITEBYTECODE'], '1')

        cfg_codex = memoweave_mcp.render_client_config(
            'codex', discovery_file=disc_sample, python_exe=py_sample, script_path=sc_sample
        )
        self.assertIn('[mcp_servers.memoweave]', cfg_codex)
        self.assertIn('"-B"', cfg_codex)
        self.assertIn('PYTHONDONTWRITEBYTECODE = "1"', cfg_codex)

        cfg_cc = memoweave_mcp.render_client_config(
            'claude-code', discovery_file=disc_sample, python_exe=py_sample, script_path=sc_sample
        )
        self.assertIn('claude mcp add -e PYTHONDONTWRITEBYTECODE=1 memoweave --', cfg_cc)
        self.assertIn(' -B ', cfg_cc)

        cfg_hermes = memoweave_mcp.render_client_config(
            'hermes', discovery_file=disc_sample, python_exe=py_sample, script_path=sc_sample
        )
        self.assertIn('mcp_servers:', cfg_hermes)
        self.assertIn('- "-B"', cfg_hermes)
        self.assertIn('PYTHONDONTWRITEBYTECODE: "1"', cfg_hermes)

        # 2. --doctor against missing discovery file returns ok=False, code=1, remediation hints
        with tempfile.TemporaryDirectory() as td:
            missing_disc = Path(td) / 'missing-bridge.json'
            rep_off, rc_off = memoweave_mcp.run_doctor(local_instance=True, discovery_file=str(missing_disc))
            self.assertEqual(rc_off, 1)
            self.assertFalse(rep_off['ok'])
            self.assertEqual(rep_off['error_code'], 'local_mcp_not_running')
            self.assertTrue(rep_off.get('remediation'))

            # 3. --doctor against live loopback server returns ok=True, tool_count, 4 resources, 4 prompts, ZERO token leak
            secret_tok = '9f' * 32
            with _UnifiedLoopbackMock(token=secret_tok, tag='DOC_OK') as srv:
                live_disc = Path(td) / 'local-mcp-bridge.json'
                live_disc.write_text(
                    json.dumps({'url': srv.url, 'token': secret_tok, 'pid': 12345}),
                    encoding='utf8',
                )
                rep_on, rc_on = memoweave_mcp.run_doctor(local_instance=True, discovery_file=str(live_disc))
                self.assertEqual(rc_on, 0, f'doctor failed: {rep_on}')
                self.assertTrue(rep_on['ok'])
                self.assertEqual(rep_on['server_version'], '2.4.0')
                self.assertEqual(rep_on['tool_count'], 4)
                self.assertEqual(rep_on['resource_count'], 6)
                self.assertEqual(rep_on['prompt_count'], 6)
                serialized = json.dumps(rep_on, ensure_ascii=False)
                self.assertNotIn(secret_tok, serialized, 'raw Bearer token must NEVER appear in --doctor output')

        # 4. regression_gate.py Phase 3 plan, metrics parsing, and compliance guard
        import importlib.util
        gate_path = ROOT / 'tools' / 'test' / 'regression_gate.py'
        spec = importlib.util.spec_from_file_location('mw_regression_gate_p3', str(gate_path))
        gate_mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(gate_mod)

        full_names = [name for name, _ in gate_mod.build_plan(True)]
        self.assertIn('rust_app_runtime_arch_perception_and_storage', full_names)
        self.assertIn('rust_app_runtime_kg_evo_bench', full_names)
        self.assertIn('rust_kb_eval_hard_v2', full_names)
        self.assertIn('rust_kb_scale_bench', full_names)
        self.assertNotIn('rust_app_runtime_kg_recall_ablation_bench', full_names)

        ood_names = [name for name, _ in gate_mod.build_plan(True, ood_bench=True)]
        self.assertIn('rust_app_runtime_kg_recall_ablation_bench', ood_names)

        quick_names = [name for name, _ in gate_mod.build_plan(False)]
        self.assertIn('rust_desktop_api', quick_names)
        self.assertIn('rust_app_runtime_arch_perception_and_storage', quick_names)

        # Verify EVAL_HARD_V2_METRICS, KB_SCALE_BENCH, KG_EVO_*, and OOD_BENCH_RESULT structured parsing
        parsed_res = gate_mod._run_cmd(
            'synthetic_metrics',
            [
                sys.executable, '-B', '-c',
                'print("EVAL_HARD_V2_METRICS dims=32 answerable=28 traps=16 recall_at_5=1.0000 mrr=1.0000 fp_rate=0.0000 p95_ms=19.00");'
                'print("KB_SCALE_BENCH nodes=1200 edges=2400 recall@5=1.000 mrr=0.900 fp_rate=0.000 median_ms=11.47 p95_ms=26.81");'
                'print("KG_EVO_ER_BENCH pairs=68 pos=32 neg=36 tp=32 fp=0 fn=0 precision=1.0000 recall=1.0000 f1=1.0000 false_merge_rate=0.0000 p50_ms=54.53 p95_ms=59.49");'
                'print("KG_EVO_HUB_BENCH nodes=120 edges=240 hubs=14 active_domains=6/6 coverage=1.000 modularity_q=0.487 cohesion=1.000 latency_ms=0.47");'
                'print("OOD_BENCH_RESULT R@1=0.9838 R@3=0.9892 R@5=0.9892 MRR=0.9865 nDCG@5=0.9810 AuxPass=0.9896 FP=0.0000 p50=18.20ms p95=31.40ms p99=42.10ms")',
            ],
        )
        self.assertTrue(parsed_res['passed'])
        self.assertEqual(parsed_res['eval_hard_v2_metrics']['dims'], 32)
        self.assertAlmostEqual(parsed_res['eval_hard_v2_metrics']['mrr'], 1.0000)
        self.assertEqual(parsed_res['kb_scale_metrics']['nodes'], 1200)
        self.assertAlmostEqual(parsed_res['kb_scale_metrics']['p95_ms'], 26.81)
        self.assertEqual(parsed_res['kg_evo_er_metrics']['pairs'], 68)
        self.assertAlmostEqual(parsed_res['kg_evo_er_metrics']['f1'], 1.0000)
        self.assertAlmostEqual(parsed_res['kg_evo_er_metrics']['false_merge_rate'], 0.0000)
        self.assertEqual(parsed_res['kg_evo_hub_metrics']['active_domains_hit'], 6)
        self.assertAlmostEqual(parsed_res['ood_bench_metrics']['recall_at_5'], 0.9892)
        self.assertAlmostEqual(parsed_res['ood_bench_metrics']['fp_rate'], 0.0000)

        sec_res = gate_mod._check_security_and_compliance(check_staging=False)
        self.assertTrue(sec_res['passed'], f'security guard failed: {sec_res["tail"]}')

    def test_bridge_normalizes_pi_readonly_json_and_preserves_strict_chat_ast(self):
        ro_req = {
            'allowed_source_ids': ['Q1'],
            'text': '你正运行在严格只读 JSON 模式（禁止调用任何工具）。\n请输出 entities/claims/relations JSON。',
        }
        # 1. Direct inner Stage-1 JSON from Pi CLI is wrapped into a valid ReportAST draft
        raw_stage1 = {'entities': [{'label': '华东履约'}], 'claims': [], 'relations': []}
        wrapped = bridge._normalize_readonly_output(raw_stage1, ro_req, is_codex=False)
        self.assertEqual(wrapped['status'], 'draft')
        self.assertIsNone(wrapped['question'])
        self.assertEqual(wrapped['draft']['schema_version'], 1)
        self.assertEqual(wrapped['draft']['source_index'], [])
        self.assertEqual(json.loads(wrapped['draft']['blocks'][0]['text']), raw_stage1)

        # 2. Dict-typed blocks[0].text, unknown fields, multiline title & empty blocks are strictly sanitized
        dict_block = {
            'status': 'draft',
            'draft': {
                'schema_version': 99,
                'title': '第一行\n第二行\r\x00',
                'extra_unknown_key': 'must_be_stripped',
                'blocks': [{
                    'kind': 'paragraph',
                    'text': {'workstreams': [{'id': 'ws:1'}]},
                    'sources': ['FAKE'],
                    'unknown_block_key': 123,
                }],
                'source_index': [{'id': 'FAKE', 'label': 'hallucinated'}],
            },
            'question': 'should_be_cleared_in_readonly_json',
        }
        norm = bridge._normalize_readonly_output(dict_block, ro_req, is_codex=False)
        self.assertEqual(set(norm['draft'].keys()), {'schema_version', 'title', 'blocks', 'source_index'})
        self.assertEqual(norm['draft']['schema_version'], 1)
        self.assertNotIn('\n', norm['draft']['title'])
        self.assertNotIn('\r', norm['draft']['title'])
        self.assertEqual(norm['draft']['source_index'], [])
        self.assertEqual(set(norm['draft']['blocks'][0].keys()), {'kind', 'text', 'sources'})
        self.assertEqual(norm['draft']['blocks'][0]['sources'], [])
        self.assertEqual(json.loads(norm['draft']['blocks'][0]['text']), {'workstreams': [{'id': 'ws:1'}]})

        empty_blocks_draft = {
            'status': 'draft',
            'draft': {'schema_version': 1, 'title': '', 'blocks': [], 'source_index': [], 'entities': ['A']},
            'question': None,
        }
        norm_empty = bridge._normalize_readonly_output(empty_blocks_draft, ro_req, is_codex=False)
        self.assertEqual(len(norm_empty['draft']['blocks']), 1)
        self.assertIn('entities', norm_empty['draft']['blocks'][0]['text'])

        # 3. Normal Chat Q&A and Codex envelopes (including malformed draft+question / schema_version:2) are 100% UNTOUCHED!
        chat_req = {'allowed_source_ids': ['Q1', 'S1'], 'text': '总结今天会议纪要'}
        self.assertEqual(bridge._normalize_readonly_output(raw_stage1, chat_req, is_codex=False), raw_stage1)
        malformed_chat_env = {
            'status': 'draft',
            'draft': {'schema_version': 2, 'title': '', 'blocks': []},
            'question': 'non_null_must_fail_validation',
        }
        self.assertIs(bridge._normalize_readonly_output(malformed_chat_env, chat_req, is_codex=False), malformed_chat_env)
        self.assertIs(bridge._normalize_readonly_output(malformed_chat_env, ro_req, is_codex=True), malformed_chat_env)

    def test_codex_workspace_write_accepts_stricter_readonly_sandbox_and_rejects_looser(self):
        import codex_appserver

        def run_case(mode, returned_sandbox_type, network_access=False, ephemeral=True):
            with tempfile.TemporaryDirectory(prefix='mw-codex-sb-') as td:
                srv = codex_appserver.AppServer.__new__(codex_appserver.AppServer)
                srv.allow_tools = (mode != 'read_only')
                srv.retrieval_bridge = None
                srv.verify_tools = lambda: None
                expected_policy = 'on-request' if mode == 'request_approval' else 'never'

                def fake_request(method, params=None):
                    if method == 'config/read':
                        return {'config': {'mcp_servers': {}}}
                    if method == 'thread/start':
                        return {
                            'thread': {'id': 'thr-1', 'ephemeral': ephemeral},
                            'sandbox': {'type': returned_sandbox_type, 'networkAccess': network_access},
                            'approvalPolicy': expected_policy,
                            'cwd': td,
                            'modelProvider': 'OpenAI',
                            'model': 'gpt-6.3-astra',
                        }
                    raise AssertionError(f'unexpected method {method}')

                srv.request = fake_request
                return srv.start_thread(td, mode=mode)

        # 1. Windows Codex 0.180.0 enforces stricter readOnly under request_approval/full_access -> accepted!
        for mode in ('request_approval', 'full_access'):
            desc_ro = run_case(mode, 'readOnly')
            self.assertEqual(desc_ro['model'], 'gpt-6.3-astra')
            desc_ww = run_case(mode, 'workspaceWrite')
            self.assertEqual(desc_ww['model'], 'gpt-6.3-astra')
            # Looser sandbox / networkAccess=True / non-ephemeral MUST still fail closed!
            with self.assertRaises(ProtocolFailure) as ctx_danger:
                run_case(mode, 'dangerFullAccess')
            self.assertEqual(ctx_danger.exception.code, 'sandbox_not_confirmed')
            with self.assertRaises(ProtocolFailure) as ctx_net:
                run_case(mode, 'readOnly', network_access=True)
            self.assertEqual(ctx_net.exception.code, 'sandbox_not_confirmed')
            with self.assertRaises(ProtocolFailure) as ctx_eph:
                run_case(mode, 'readOnly', ephemeral=False)
            self.assertEqual(ctx_eph.exception.code, 'sandbox_not_confirmed')

        # 2. read_only mode MUST NEVER accept looser workspaceWrite sandbox!
        desc_ro_strict = run_case('read_only', 'readOnly')
        self.assertEqual(desc_ro_strict['model_provider'], 'OpenAI')
        with self.assertRaises(ProtocolFailure) as ctx_ro:
            run_case('read_only', 'workspaceWrite')
        self.assertEqual(ctx_ro.exception.code, 'sandbox_not_confirmed')


if __name__ == '__main__':
    unittest.main(verbosity=2)
