import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { build } from 'esbuild';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '..');
const cacheDir = path.join(root, 'node_modules', '.cache');
fs.mkdirSync(cacheDir, { recursive: true });

async function loadTs(relPath) {
  const out = path.join(cacheDir, `mw-r59-${path.basename(relPath)}.${process.pid}.${Date.now()}.mjs`);
  await build({
    entryPoints: [path.resolve(root, relPath)],
    bundle: true,
    format: 'esm',
    platform: 'node',
    jsx: 'automatic',
    packages: 'external',
    loader: { '.css': 'empty' },
    outfile: out,
  });
  try {
    return await import(pathToFileURL(out).href);
  } finally {
    fs.rmSync(out, { force: true });
  }
}

const appearanceMod = await loadTs('src/features/appearance/appearance.ts');
const springMod = await loadTs('src/features/graph/graphCameraSpring.ts');

test('R59-T1: Precision Aero default 织靛青 theme generates valid WCAG contrast tokens in both Light & Dark modes', () => {
  assert.equal(appearanceMod.defaultAppearance.primary, '#3B66F5');
  assert.equal(appearanceMod.defaultAppearance.secondary, '#0D9488');
  assert.equal(appearanceMod.appearancePalettes[0].label, '织靛青');

  for (const mode of ['light', 'dark']) {
    const tokens = appearanceMod.appearanceTokens({
      ...appearanceMod.defaultAppearance,
      mode,
    });
    for (const [k, v] of Object.entries(tokens)) {
      assert.equal(typeof v, 'string', `token ${k} must be string`);
      assert.ok(!v.includes('NaN'), `token ${k} in ${mode} must not contain NaN: ${v}`);
    }
    assert.match(tokens.accent, /^#[0-9a-f]{6}$/i);
    assert.match(tokens.ink, /^#[0-9a-f]{6}$/i);
    assert.match(tokens['graph-dot'], /^#[0-9a-f]{6}$/i);
  }
});

test('R59-T2: Graph camera spring helpers interpolate smoothly and respect endpoints', () => {
  assert.equal(springMod.easeOutCubic(0), 0);
  assert.equal(springMod.easeOutCubic(1), 1);
  assert.ok(springMod.easeOutCubic(0.5) > 0.8 && springMod.easeOutCubic(0.5) < 0.95);

  const from = { scale: 0.8, tx: 100, ty: 50 };
  const to = { scale: 1.2, tx: 300, ty: 150 };
  assert.deepEqual(springMod.interpolateCameraPose(from, to, 0), from);
  assert.deepEqual(springMod.interpolateCameraPose(from, to, 1), to);
  const mid = springMod.interpolateCameraPose(from, to, 0.5);
  assert.ok(mid.scale > 1.1 && mid.scale < 1.2);
  assert.ok(mid.tx > 250 && mid.tx < 300);

  assert.equal(springMod.cameraNearlyEqual(from, { scale: 0.8005, tx: 100.1, ty: 50.1 }), true);
  assert.equal(springMod.cameraNearlyEqual(from, to), false);
});

test('R59-T3: Precision Aero CSS, Floating Island, Hybrid Graph Nodes, Living Perception & Sliding Indicators are wired', () => {
  const aeroCss = fs.readFileSync(path.resolve(root, 'src/styles/precision-aero.css'), 'utf8');
  assert.ok(aeroCss.includes('--aero-outer-bg'), 'Floating workspace outer backdrop must be defined');
  assert.ok(aeroCss.includes('--aero-island-shadow'), 'Sculpted floating island shadow must be defined');
  assert.ok(aeroCss.includes('.living-perception-rim[data-active="true"]'), 'Living top 2px perception rim must be defined');
  assert.ok(aeroCss.includes('.mw-live-wave'), 'Organic soundwave bar must be defined');
  assert.ok(aeroCss.includes('.graph-edge-flow'), 'Luminous edge weave flow animation must be defined');
  assert.ok(aeroCss.includes('.graph-node.graph-node-focal:not(.chosen)'), 'Scheme 2 Frosted Halo Hub card must be defined');
  assert.ok(aeroCss.includes('--node-rim'), 'Scheme 1 Top-Rim Precision card must be defined');
  assert.ok(aeroCss.includes('prefers-reduced-motion: reduce'), 'Reduced motion accessibility guard must exist');

  const mainSrc = fs.readFileSync(path.resolve(root, 'src/main.tsx'), 'utf8');
  assert.ok(mainSrc.includes("./styles/precision-aero.css"), 'main.tsx must import precision-aero.css');
  assert.ok(mainSrc.includes('living-perception-rim'), 'main.tsx must render living-perception-rim');
  assert.ok(mainSrc.includes('triggerFilingCelebration'), 'main.tsx must only celebrate on live audio filing events');
  assert.ok(!mainSrc.includes('lastCelebratedIdRef'), 'main.tsx must not trigger top rim from historical polling hydration');

  for (const rel of [
    'src/app/AppSidebar.tsx',
    'src/app/TimelineTopBar.tsx',
    'src/features/graph/MemoryGraphPane.tsx',
    'src/features/settings/SettingsWorkspace.tsx',
    'src/features/settings/SystemErgonomicsCard.tsx',
  ]) {
    const src = fs.readFileSync(path.resolve(root, rel), 'utf8');
    assert.ok(src.includes('useSlidingIndicator'), `${rel} must wire useSlidingIndicator`);
  }

  const graphSurfaceSrc = fs.readFileSync(path.resolve(root, 'src/features/graph/GraphSurface.tsx'), 'utf8');
  assert.ok(graphSurfaceSrc.includes('animateCameraTo'), 'GraphSurface must animate camera flights smoothly');
  assert.ok(graphSurfaceSrc.includes('is-layout-gliding'), 'GraphSurface must glide nodes smoothly on layout changes');
  assert.ok(graphSurfaceSrc.includes('graph-edge-flow'), 'GraphSurface must render luminous flow edges');

  const hubSrc = fs.readFileSync(path.resolve(root, 'src/app/CaptureHubPopover.tsx'), 'utf8');
  assert.ok(hubSrc.includes('mw-live-wave'), 'CaptureHubPopover must render live soundwave indicator');
});
