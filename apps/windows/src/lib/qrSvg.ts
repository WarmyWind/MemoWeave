/**
 * Minimal zero-dependency ISO/IEC 18004 QR Code (Byte mode, ECC Level L, Versions 1..40)
 * SVG generator for local LAN pairing codes.
 */

// ECC Level L parameters per version (1..40): [totalCodewords, ecPerBlock, blocksG1, dataG1, blocksG2, dataG2]
const VERSION_L: ReadonlyArray<readonly [number, number, number, number, number, number]> = [
  [0, 0, 0, 0, 0, 0], // placeholder v0
  [26, 7, 1, 19, 0, 0],
  [44, 10, 1, 34, 0, 0],
  [70, 15, 1, 55, 0, 0],
  [100, 20, 1, 80, 0, 0],
  [134, 26, 1, 108, 0, 0],
  [172, 18, 2, 68, 0, 0],
  [196, 20, 2, 78, 0, 0],
  [242, 24, 2, 97, 0, 0],
  [292, 30, 2, 116, 0, 0],
  [346, 18, 2, 68, 2, 69],
  [404, 20, 4, 81, 0, 0],
  [466, 24, 2, 92, 2, 93],
  [532, 26, 4, 107, 0, 0],
  [581, 30, 3, 115, 1, 116],
  [655, 22, 5, 87, 1, 88],
  [733, 24, 5, 98, 1, 99],
  [815, 28, 1, 107, 5, 108],
  [901, 30, 5, 120, 1, 121],
  [991, 28, 3, 113, 4, 114],
  [1085, 28, 3, 107, 5, 108],
  [1156, 28, 4, 116, 4, 117],
  [1258, 28, 2, 111, 7, 112],
  [1364, 30, 4, 121, 5, 122],
  [1474, 30, 6, 117, 4, 118],
  [1588, 26, 8, 106, 4, 107],
  [1706, 28, 10, 114, 2, 115],
  [1828, 30, 8, 122, 4, 123],
  [1921, 30, 3, 117, 10, 118],
  [2051, 30, 7, 116, 7, 117],
  [2185, 30, 5, 115, 10, 116],
  [2323, 30, 13, 115, 3, 116],
  [2465, 30, 17, 115, 0, 0],
  [2611, 30, 17, 115, 1, 116],
  [2761, 30, 13, 115, 6, 116],
  [2876, 30, 12, 121, 7, 122],
  [3034, 30, 6, 121, 14, 122],
  [3196, 30, 17, 122, 4, 123],
  [3362, 30, 4, 122, 18, 123],
  [3532, 30, 20, 117, 4, 118],
  [3706, 30, 19, 118, 6, 119],
];

const ALIGN_POS: ReadonlyArray<readonly number[]> = [
  [],
  [],
  [6, 18],
  [6, 22],
  [6, 26],
  [6, 30],
  [6, 34],
  [6, 22, 38],
  [6, 24, 42],
  [6, 26, 46],
  [6, 28, 50],
  [6, 30, 54],
  [6, 32, 58],
  [6, 34, 62],
  [6, 26, 46, 66],
  [6, 26, 48, 70],
  [6, 26, 50, 74],
  [6, 30, 54, 78],
  [6, 30, 56, 82],
  [6, 30, 58, 86],
  [6, 34, 62, 90],
  [6, 28, 50, 72, 94],
  [6, 26, 50, 74, 98],
  [6, 30, 54, 78, 102],
  [6, 28, 54, 80, 106],
  [6, 32, 58, 84, 110],
  [6, 30, 58, 86, 114],
  [6, 34, 62, 90, 118],
  [6, 26, 50, 74, 98, 122],
  [6, 30, 54, 78, 102, 126],
  [6, 26, 52, 78, 104, 130],
  [6, 30, 56, 82, 108, 134],
  [6, 34, 60, 86, 112, 138],
  [6, 30, 58, 86, 114, 142],
  [6, 34, 62, 90, 118, 146],
  [6, 30, 54, 78, 102, 126, 150],
  [6, 24, 50, 76, 102, 128, 154],
  [6, 28, 54, 80, 106, 132, 158],
  [6, 32, 58, 84, 110, 136, 162],
  [6, 26, 54, 82, 110, 138, 166],
  [6, 30, 58, 86, 114, 142, 170],
];

const GF_EXP = new Uint8Array(512);
const GF_LOG = new Uint8Array(256);
(() => {
  let x = 1;
  for (let i = 0; i < 255; i++) {
    GF_EXP[i] = x;
    GF_LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) GF_EXP[i] = GF_EXP[i - 255];
})();

function gfMul(a: number, b: number): number {
  if (a === 0 || b === 0) return 0;
  return GF_EXP[GF_LOG[a] + GF_LOG[b]];
}

function rsGenerator(degree: number): Uint8Array {
  let poly = new Uint8Array([1]);
  for (let i = 0; i < degree; i++) {
    const next = new Uint8Array(poly.length + 1);
    const factor = GF_EXP[i];
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= gfMul(poly[j], factor);
    }
    poly = next;
  }
  return poly;
}

function rsRemainder(data: Uint8Array, ecCount: number): Uint8Array {
  const gen = rsGenerator(ecCount);
  const rem = new Uint8Array(ecCount);
  for (let i = 0; i < data.length; i++) {
    const factor = data[i] ^ rem[0];
    rem.copyWithin(0, 1);
    rem[ecCount - 1] = 0;
    if (factor !== 0) {
      for (let j = 0; j < ecCount; j++) {
        rem[j] ^= gfMul(gen[j + 1], factor);
      }
    }
  }
  return rem;
}

function encodeBits(bytes: Uint8Array, version: number): Uint8Array {
  const [, , b1, d1, b2, d2] = VERSION_L[version];
  const totalData = b1 * d1 + b2 * d2;
  const bits: number[] = [];
  const push = (val: number, len: number) => {
    for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1);
  };
  // Byte mode indicator 0100
  push(0b0100, 4);
  push(bytes.length, version <= 9 ? 8 : 16);
  for (let i = 0; i < bytes.length; i++) push(bytes[i], 8);
  const capBits = totalData * 8;
  const term = Math.min(4, capBits - bits.length);
  for (let i = 0; i < term; i++) bits.push(0);
  while (bits.length % 8 !== 0) bits.push(0);
  const out = new Uint8Array(totalData);
  let pos = 0;
  for (let i = 0; i < bits.length; i += 8) {
    let b = 0;
    for (let j = 0; j < 8; j++) b = (b << 1) | bits[i + j];
    out[pos++] = b;
  }
  const pads = [0xec, 0x11];
  let pi = 0;
  while (pos < totalData) {
    out[pos++] = pads[pi];
    pi ^= 1;
  }
  return out;
}

function interleave(data: Uint8Array, version: number): Uint8Array {
  const [totalCw, ecPerBlock, b1, d1, b2, d2] = VERSION_L[version];
  const dataBlocks: Uint8Array[] = [];
  const ecBlocks: Uint8Array[] = [];
  let offset = 0;
  for (let i = 0; i < b1; i++) {
    const blk = data.subarray(offset, offset + d1);
    dataBlocks.push(blk);
    ecBlocks.push(rsRemainder(blk, ecPerBlock));
    offset += d1;
  }
  for (let i = 0; i < b2; i++) {
    const blk = data.subarray(offset, offset + d2);
    dataBlocks.push(blk);
    ecBlocks.push(rsRemainder(blk, ecPerBlock));
    offset += d2;
  }
  const result = new Uint8Array(totalCw);
  let outIdx = 0;
  const maxD = Math.max(d1, d2);
  for (let i = 0; i < maxD; i++) {
    for (const blk of dataBlocks) {
      if (i < blk.length) result[outIdx++] = blk[i];
    }
  }
  for (let i = 0; i < ecPerBlock; i++) {
    for (const ec of ecBlocks) {
      result[outIdx++] = ec[i];
    }
  }
  return result;
}

function formatBits(mask: number): number {
  // ECC Level L = 01
  const data = (0b01 << 3) | (mask & 0b111);
  let rem = data << 10;
  const poly = 0b10100110111;
  for (let i = 14; i >= 10; i--) {
    if ((rem >>> i) & 1) rem ^= poly << (i - 10);
  }
  return ((data << 10) | rem) ^ 0b101010000010010;
}

function versionBits(version: number): number {
  let rem = version << 12;
  const poly = 0b1111100100101;
  for (let i = 17; i >= 12; i--) {
    if ((rem >>> i) & 1) rem ^= poly << (i - 12);
  }
  return (version << 12) | rem;
}

function buildMatrix(version: number, codewords: Uint8Array): { size: number; modules: Uint8Array } {
  const size = version * 4 + 17;
  const modules = new Uint8Array(size * size);
  const reserved = new Uint8Array(size * size);
  const set = (x: number, y: number, dark: boolean, func = true) => {
    if (x < 0 || y < 0 || x >= size || y >= size) return;
    const idx = y * size + x;
    modules[idx] = dark ? 1 : 0;
    if (func) reserved[idx] = 1;
  };

  // Finder patterns + separators
  const drawFinder = (cx: number, cy: number) => {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        const dark = dist !== 2 && dist !== 4;
        set(cx + dx, cy + dy, dark, true);
      }
    }
  };
  drawFinder(3, 3);
  drawFinder(size - 4, 3);
  drawFinder(3, size - 4);

  // Timing patterns
  for (let i = 8; i < size - 8; i++) {
    set(i, 6, i % 2 === 0, true);
    set(6, i, i % 2 === 0, true);
  }

  // Alignment patterns
  const aligns = ALIGN_POS[version];
  for (const ax of aligns) {
    for (const ay of aligns) {
      if ((ax === 6 && ay === 6) || (ax === 6 && ay === size - 7) || (ax === size - 7 && ay === 6)) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          const dist = Math.max(Math.abs(dx), Math.abs(dy));
          set(ax + dx, ay + dy, dist !== 1, true);
        }
      }
    }
  }

  // Reserve format info areas + dark module
  for (let i = 0; i <= 8; i++) {
    set(8, i, false, true);
    set(i, 8, false, true);
  }
  for (let i = 0; i < 8; i++) {
    set(size - 1 - i, 8, false, true);
    set(8, size - 1 - i, false, true);
  }
  set(8, size - 8, true, true);

  // Version info for version >= 7
  if (version >= 7) {
    const vb = versionBits(version);
    for (let i = 0; i < 18; i++) {
      const bit = ((vb >>> i) & 1) === 1;
      const a = Math.floor(i / 3);
      const b = (i % 3) + size - 11;
      set(b, a, bit, true);
      set(a, b, bit, true);
    }
  }

  // Place data bits in upward/downward zigzag
  let bitIdx = 0;
  const totalBits = codewords.length * 8;
  let upward = true;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let step = 0; step < size; step++) {
      const y = upward ? size - 1 - step : step;
      for (let dx = 0; dx < 2; dx++) {
        const x = right - dx;
        const idx = y * size + x;
        if (reserved[idx]) continue;
        let dark = false;
        if (bitIdx < totalBits) {
          dark = ((codewords[bitIdx >>> 3] >>> (7 - (bitIdx & 7))) & 1) === 1;
        }
        bitIdx++;
        modules[idx] = dark ? 1 : 0;
      }
    }
    upward = !upward;
  }

  // Evaluate masks 0..7 and select lowest penalty
  const maskFns: Array<(r: number, c: number) => boolean> = [
    (r, c) => (r + c) % 2 === 0,
    (r) => r % 2 === 0,
    (_, c) => c % 3 === 0,
    (r, c) => (r + c) % 3 === 0,
    (r, c) => (Math.floor(r / 2) + Math.floor(c / 3)) % 2 === 0,
    (r, c) => ((r * c) % 2) + ((r * c) % 3) === 0,
    (r, c) => (((r * c) % 2) + ((r * c) % 3)) % 2 === 0,
    (r, c) => (((r + c) % 2) + ((r * c) % 3)) % 2 === 0,
  ];

  const applyFormat = (buf: Uint8Array, mask: number) => {
    const fb = formatBits(mask);
    const put = (x: number, y: number, bit: boolean) => {
      buf[y * size + x] = bit ? 1 : 0;
    };
    for (let i = 0; i <= 5; i++) put(8, i, ((fb >>> i) & 1) === 1);
    put(8, 7, ((fb >>> 6) & 1) === 1);
    put(8, 8, ((fb >>> 7) & 1) === 1);
    put(7, 8, ((fb >>> 8) & 1) === 1);
    for (let i = 9; i < 15; i++) put(14 - i, 8, ((fb >>> i) & 1) === 1);
    for (let i = 0; i < 8; i++) put(size - 1 - i, 8, ((fb >>> i) & 1) === 1);
    for (let i = 8; i < 15; i++) put(8, size - 15 + i, ((fb >>> i) & 1) === 1);
    put(8, size - 8, true);
  };

  let bestPenalty = Infinity;
  let bestModules = modules;
  for (let m = 0; m < 8; m++) {
    const cand = new Uint8Array(modules);
    const fn = maskFns[m];
    for (let y = 0; y < size; y++) {
      for (let x = 0; x < size; x++) {
        const idx = y * size + x;
        if (!reserved[idx] && fn(y, x)) cand[idx] ^= 1;
      }
    }
    applyFormat(cand, m);
    let penalty = 0;
    for (let y = 0; y < size; y++) {
      let runLen = 1;
      for (let x = 1; x < size; x++) {
        if (cand[y * size + x] === cand[y * size + x - 1]) {
          runLen++;
          if (runLen === 5) penalty += 3;
          else if (runLen > 5) penalty += 1;
        } else {
          runLen = 1;
        }
      }
    }
    for (let x = 0; x < size; x++) {
      let runLen = 1;
      for (let y = 1; y < size; y++) {
        if (cand[y * size + x] === cand[(y - 1) * size + x]) {
          runLen++;
          if (runLen === 5) penalty += 3;
          else if (runLen > 5) penalty += 1;
        } else {
          runLen = 1;
        }
      }
    }
    for (let y = 0; y < size - 1; y++) {
      for (let x = 0; x < size - 1; x++) {
        const v = cand[y * size + x];
        if (
          v === cand[y * size + x + 1] &&
          v === cand[(y + 1) * size + x] &&
          v === cand[(y + 1) * size + x + 1]
        ) {
          penalty += 3;
        }
      }
    }
    // ISO/IEC 18004 Rule 3: finder-like 1:1:3:1:1 patterns (1011101 with 4 light modules)
    for (let y = 0; y < size; y++) {
      for (let x = 0; x <= size - 11; x++) {
        const base = y * size + x;
        const p1 =
          cand[base] === 1 && cand[base + 1] === 0 && cand[base + 2] === 1 && cand[base + 3] === 1 &&
          cand[base + 4] === 1 && cand[base + 5] === 0 && cand[base + 6] === 1 &&
          cand[base + 7] === 0 && cand[base + 8] === 0 && cand[base + 9] === 0 && cand[base + 10] === 0;
        const p2 =
          cand[base] === 0 && cand[base + 1] === 0 && cand[base + 2] === 0 && cand[base + 3] === 0 &&
          cand[base + 4] === 1 && cand[base + 5] === 0 && cand[base + 6] === 1 &&
          cand[base + 7] === 1 && cand[base + 8] === 1 && cand[base + 9] === 0 && cand[base + 10] === 1;
        if (p1 || p2) penalty += 40;
      }
    }
    for (let x = 0; x < size; x++) {
      for (let y = 0; y <= size - 11; y++) {
        const at = (dy: number) => cand[(y + dy) * size + x];
        const p1 =
          at(0) === 1 && at(1) === 0 && at(2) === 1 && at(3) === 1 && at(4) === 1 && at(5) === 0 && at(6) === 1 &&
          at(7) === 0 && at(8) === 0 && at(9) === 0 && at(10) === 0;
        const p2 =
          at(0) === 0 && at(1) === 0 && at(2) === 0 && at(3) === 0 &&
          at(4) === 1 && at(5) === 0 && at(6) === 1 && at(7) === 1 && at(8) === 1 && at(9) === 0 && at(10) === 1;
        if (p1 || p2) penalty += 40;
      }
    }
    // ISO/IEC 18004 Rule 4: dark/light balance around 50%
    let darkCount = 0;
    for (let i = 0; i < cand.length; i++) darkCount += cand[i];
    const pct = Math.floor((darkCount * 100) / cand.length);
    const prev5 = Math.abs(pct - (pct % 5) - 50) / 5;
    const next5 = Math.abs(pct + (5 - (pct % 5)) - 50) / 5;
    penalty += Math.min(prev5, next5) * 10;
    if (penalty < bestPenalty) {
      bestPenalty = penalty;
      bestModules = cand;
    }
  }
  return { size, modules: bestModules };
}

export function encodePairingUri(code: string): string {
  const trimmed = code.trim();
  try {
    const parsed = JSON.parse(trimmed) as {
      schema_version?: number;
      endpoint?: string;
      certificate_der?: string;
      token?: string;
      expires_in_seconds?: number;
    };
    if (
      parsed &&
      parsed.schema_version === 1 &&
      typeof parsed.endpoint === 'string' &&
      typeof parsed.token === 'string' &&
      typeof parsed.certificate_der === 'string' &&
      typeof parsed.expires_in_seconds === 'number' &&
      !parsed.token.includes('~') &&
      !parsed.certificate_der.includes('~')
    ) {
      // Compact v2 URI avoids double-base64 overhead (~505 chars -> QR Version 15 instead of 22)
      const safeEndpoint = /^[A-Za-z0-9.:\[\]-]+$/.test(parsed.endpoint)
        ? parsed.endpoint
        : encodeURIComponent(parsed.endpoint);
      const exp36 = Math.max(1, Math.round(parsed.expires_in_seconds)).toString(36);
      return `memoweave://pair/2:${safeEndpoint}~${parsed.token}~${exp36}~${parsed.certificate_der}`;
    }
  } catch {
    // Fall back to legacy base64url envelope
  }
  const bytes = new TextEncoder().encode(trimmed);
  let binary = '';
  for (let i = 0; i < bytes.length; i++) binary += String.fromCharCode(bytes[i]);
  const b64 = btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  return `memoweave://pair/${b64}`;
}

export function generateQrMatrix(text: string): { size: number; modules: Uint8Array } | null {
  const bytes = new TextEncoder().encode(text);
  let version = 0;
  for (let v = 1; v < VERSION_L.length; v++) {
    const [, , b1, d1, b2, d2] = VERSION_L[v];
    const capBytes = b1 * d1 + b2 * d2;
    const headerBits = 4 + (v <= 9 ? 8 : 16);
    if (bytes.length * 8 + headerBits <= capBytes * 8) {
      version = v;
      break;
    }
  }
  if (!version) return null;
  const data = encodeBits(bytes, version);
  const codewords = interleave(data, version);
  return buildMatrix(version, codewords);
}

export function generateQrPathD(matrix: { size: number; modules: Uint8Array }, quiet = 4): {
  viewBoxSize: number;
  d: string;
} {
  const { size, modules } = matrix;
  const parts: string[] = [];
  for (let y = 0; y < size; y++) {
    let x = 0;
    while (x < size) {
      if (modules[y * size + x]) {
        const start = x;
        while (x < size && modules[y * size + x]) x++;
        const w = x - start;
        parts.push(`M${start + quiet},${y + quiet}h${w}v1h-${w}z`);
      } else {
        x++;
      }
    }
  }
  return { viewBoxSize: size + quiet * 2, d: parts.join('') };
}
