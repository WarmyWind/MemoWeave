const assert = require('node:assert/strict');
const fs = require('node:fs');
const net = require('node:net');
const path = require('node:path');
const {spawnSync} = require('node:child_process');
const {NativeSession, until, pause, sha} = require('../../modules/UIW/native-session-harness.cjs');

const root = path.resolve(__dirname, '../../..');
const corpus = path.resolve(process.argv[2]);
const output = path.resolve(process.argv[3]);
assert.equal(path.dirname(output), path.join(root, '.local'));
fs.mkdirSync(output);
const manifestPath = path.join(corpus, 'manifest.json');
const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
const expected = new Map(manifest.entries.map(entry => [path.basename(entry.path), entry]));
assert.equal(expected.size, manifest.files);
for (const entry of expected.values()) assert.equal(sha(path.join(corpus, entry.path)), entry.sha256);
const pythonHome = fs.readFileSync(path.join(root, '.venv/pyvenv.cfg'), 'utf8')
  .split(/\r?\n/).find(row => row.startsWith('home = ')).slice(7);
process.env.MEMOWEAVE_BASE_PYTHON ??= path.join(pythonHome, 'python.exe');

const program = path.join(root, 'target/release/memoweave-desktop.exe');

async function run() {
  const port = await new Promise((resolve, reject) => {
    const socket = net.createServer().on('error', reject);
    socket.listen(0, '127.0.0.1', () => {
      const address = socket.address();
      socket.close(() => resolve(address.port));
    });
  });
  const app = new NativeSession(root, 'workday-v1', port, output,
    ['--ocr-runtime-root', root, '--speech-runtime-root', root], null, program);
  const proof = {binary_sha256: sha(program), manifest_sha256: sha(manifestPath), local_models: {}, trials: []};
  try {
    await app.launch();
    const page = app.page;
    const button = name => page.getByRole('button', {name, exact: true});
    if (await button('全部跳过').isVisible()) await button('全部跳过').click();
    await button('设置').click();
    await button('记忆与数据').click();
    await until(async () => {
      const status = await app.request({kind: 'get_import_status'});
      proof.local_models = {parser: status.parser_ready, speech: status.speech_state, ocr: status.image_text_state};
      return status.parser_ready && status.speech_state === 'ready' && status.image_text_state === 'ready';
    }, 120000);
    assert((await app.request({kind: 'get_status'})).status.sources.every(source => source.state === 'not_ready'));
    await button('开启工作记忆').click();
    await until(async () => (await app.request({kind: 'get_memory_settings'})).settings.enabled);
    await button('选择文件夹').click();
    const input = path.join(corpus, '导入资料');
    const dialog = spawnSync('powershell.exe', [
      '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass',
      '-File', path.join(root, 'evals/modules/UIW/native-file-dialog.ps1'),
      '-OwnerProcessId', String(app.child.pid), '-SelectedPath', input, '-Folder',
    ], {windowsHide: true, encoding: 'utf8', timeout: 45000});
    assert.equal(dialog.status, 0, dialog.stderr + dialog.stdout);
    const preview = await page.locator('.batch-preview').innerText();
    assert(preview.includes('48 份候选，48 份可保存，0 份字节重复，0 项选择问题'), preview);
    proof.trials.push('48 个文件经 Windows 原生文件夹选择进入同一批次');
    await button('确认用途并在后台读取').click();
    const batch = await until(async () => await page.locator('.batch-detail').getAttribute('data-batch'), 120000);
    let settled = [];
    const deadline = Date.now() + 600000;
    while (Date.now() < deadline) {
      const progress = (await app.request({kind: 'get_import_batch_progress', batch})).batch;
      settled = progress.items.filter(item => ['parsed', 'partial', 'failed', 'missing_input'].includes(item.state));
      proof.results = settled.map(item => ({file: item.metadata?.name, state: item.state,
        units: item.result?.units ?? null, gaps: item.result?.gaps ?? null}));
      if (settled.length === manifest.files) break;
      await pause(1800);
    }
    assert.equal(settled.length, manifest.files, JSON.stringify(proof.results));
    for (const item of proof.results) {
      const fixture = expected.get(path.basename(item.file));
      assert(fixture, item.file);
      const full = item.state === 'parsed' && item.units > 0 && item.gaps === 0;
      const bilingualGap = fixture.id === 'AU03' && item.state === 'partial' && item.units > 0 && item.gaps > 0;
      assert(full || bilingualGap, JSON.stringify(item));
    }
    assert.deepEqual(app.errors, []);
    proof.trials.push('可搜索 PDF、截图 OCR 和本地语音转写有真实读取回执');
    proof.totals = {
      parsed: proof.results.filter(item => item.state === 'parsed').length,
      partial: proof.results.filter(item => item.state === 'partial').length,
      failed: 0,
    };
    await app.screenshot('batch-48.png');
    proof.success = true;
  } catch (error) {
    proof.success = false;
    proof.error = String(error);
    throw error;
  } finally {
    fs.writeFileSync(path.join(output, 'native-import.json'), JSON.stringify(proof, null, 2) + '\n');
    await app.close();
  }
}

run().catch(error => { console.error(error); process.exitCode = 1; });
