export const FONT_SIZE_MIN_PX = 12;
export const FONT_SIZE_MAX_PX = 22;
export const FONT_SIZE_DEFAULT_PX = 14;

export const fontSizePresets = [
  { id: 'small', label: '紧凑', px: 13 },
  { id: 'standard', label: '标准', px: 14 },
  { id: 'comfortable', label: '舒适', px: 16 },
  { id: 'large', label: '大号', px: 18 },
  { id: 'xlarge', label: '超大', px: 20 },
] as const;

export type Appearance = {
  shape: 'stacked' | 'cut' | 'round';
  mode: 'light' | 'dark' | 'system';
  primary: string;
  secondary: string;
  font_size_px: number;
};

export function clampFontSizePx(value: unknown): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return FONT_SIZE_DEFAULT_PX;
  return Math.max(FONT_SIZE_MIN_PX, Math.min(FONT_SIZE_MAX_PX, Math.round(value)));
}

export function resolvedAppearanceMode(mode: Appearance['mode']): 'light' | 'dark' {
  if (mode === 'system') {
    return typeof window !== 'undefined' && window.matchMedia?.('(prefers-color-scheme: dark)').matches
      ? 'dark'
      : 'light';
  }
  return mode;
}

const storageKey = 'memoweave.desktop.appearance.v4';
const migrationKey = 'memoweave.desktop.appearance.migrated.v1';
const aeroMigrationKey = 'memoweave.desktop.appearance.aero.v1';

export const appearancePalettes = [
  { label: '织靛青', primary: '#3B66F5', secondary: '#0D9488' },
  { label: '经典蓝', primary: '#1D6FD8', secondary: '#0F7B6C' },
  { label: '松石青', primary: '#0F7B6C', secondary: '#2383E2' },
  { label: '琥珀金', primary: '#C98518', secondary: '#0F7B6C' },
  { label: '石墨灰', primary: '#475569', secondary: '#3B66F5' },
  { label: '极简墨', primary: '#2F2F2F', secondary: '#5A6673' },
  { label: '静谧紫', primary: '#6940A5', secondary: '#AD1A72' },
] as const;

export const defaultAppearance: Appearance = {
  shape: 'stacked',
  mode: 'light',
  primary: appearancePalettes[0].primary,
  secondary: appearancePalettes[0].secondary,
  font_size_px: FONT_SIZE_DEFAULT_PX,
};

const surfaces = {
  light: {
    ink: '#0F172A',
    muted: '#556377',
    background: '#FFFFFF',
    paper: '#FFFFFF',
    surface: '#F4F6FA',
    'surface-alt': '#EBF0F7',
    line: '#E6EAF2',
    'control-border': '#D7DFEC',
    'control-base': '#E6EBF3',
    'control-rim': '#FFFFFF',
    'nav-bg': '#F6F8FC',
    'nav-ink': '#475569',
    'nav-hover': '#E8EEF9',
    'nav-focus': '#3B66F5',
    danger: '#D44C47',
    'danger-surface': '#FDEBEC',
    'danger-border': '#F3C5C4',
    warning: '#9A5B0B',
    'warning-surface': '#FBF3DB',
    'warning-border': '#EDD7A1',
    positive: '#0F766E',
    'positive-surface': '#ECFDF8',
    'positive-border': '#A7E8DC',
    'shadow-color': '#0F172A',
  },
  dark: {
    ink: '#F1F5F9',
    muted: '#96A5BF',
    background: '#111521',
    paper: '#161B29',
    surface: '#1B2133',
    'surface-alt': '#242C42',
    line: '#2A344D',
    'control-border': '#354261',
    'control-base': '#0A0D16',
    'control-rim': '#263047',
    'nav-bg': '#0D111C',
    'nav-ink': '#94A3B8',
    'nav-hover': '#1D253B',
    'nav-focus': '#688EFF',
    danger: '#EB5757',
    'danger-surface': '#361E1E',
    'danger-border': '#6E3636',
    warning: '#E7B97B',
    'warning-surface': '#302616',
    'warning-border': '#664E27',
    positive: '#2DD4BF',
    'positive-surface': '#102B29',
    'positive-border': '#1F5C56',
    'shadow-color': '#000000',
  },
} as const;

export function normalizeColor(value: string): string | null {
  const digits = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(value.trim())?.[1].toUpperCase();
  if (!digits) return null;
  return '#' + (digits.length === 3 ? [...digits].map(digit => digit.repeat(2)).join('') : digits);
}

export function normalizeAppearance(raw: Partial<Record<keyof Appearance, unknown>> | null | undefined): Appearance {
  if (!raw || typeof raw !== 'object') return { ...defaultAppearance };
  const shape = raw.shape === 'stacked' || raw.shape === 'cut' || raw.shape === 'round'
    ? raw.shape
    : defaultAppearance.shape;
  const mode = raw.mode === 'light' || raw.mode === 'dark' || raw.mode === 'system'
    ? raw.mode
    : defaultAppearance.mode;
  const primary = typeof raw.primary === 'string'
    ? (normalizeColor(raw.primary) ?? defaultAppearance.primary)
    : defaultAppearance.primary;
  const secondary = typeof raw.secondary === 'string'
    ? (normalizeColor(raw.secondary) ?? defaultAppearance.secondary)
    : defaultAppearance.secondary;
  const font_size_px = clampFontSizePx(raw.font_size_px);
  return { shape, mode, primary, secondary, font_size_px };
}

export function isDefaultAppearance(value: Appearance): boolean {
  return (
    value.shape === defaultAppearance.shape &&
    value.mode === defaultAppearance.mode &&
    value.primary.toUpperCase() === defaultAppearance.primary.toUpperCase() &&
    value.secondary.toUpperCase() === defaultAppearance.secondary.toUpperCase() &&
    clampFontSizePx(value.font_size_px) === defaultAppearance.font_size_px
  );
}

export function appearancesEqual(a: Appearance, b: Appearance): boolean {
  return (
    a.shape === b.shape &&
    a.mode === b.mode &&
    a.primary.toUpperCase() === b.primary.toUpperCase() &&
    a.secondary.toUpperCase() === b.secondary.toUpperCase() &&
    clampFontSizePx(a.font_size_px) === clampFontSizePx(b.font_size_px)
  );
}

export function hasAppearanceMigrated(): boolean {
  try {
    return localStorage.getItem(migrationKey) === '1';
  } catch {
    return false;
  }
}

export function markAppearanceMigrated(): void {
  try {
    localStorage.setItem(migrationKey, '1');
  } catch {
    // Storage can be disabled by the webview host.
  }
}

export function isLegacyDefaultPalette(value: Pick<Appearance, 'primary' | 'secondary'>): boolean {
  const p = value.primary.toUpperCase();
  const s = value.secondary.toUpperCase();
  return (p === '#1D6FD8' && s === '#0F7B6C') || (p === '#0F766E' && s === '#2563EB');
}

export function hasAeroPaletteMigrated(): boolean {
  try {
    return localStorage.getItem(aeroMigrationKey) === '1';
  } catch {
    return false;
  }
}

export function markAeroPaletteMigrated(): void {
  try {
    localStorage.setItem(aeroMigrationKey, '1');
  } catch {
    // Storage can be disabled by the webview host.
  }
}

export function readAppearance(): Appearance {
  try {
    const stored = JSON.parse(localStorage.getItem(storageKey) ?? 'null');
    if (stored && typeof stored === 'object') {
      return normalizeAppearance(stored);
    }
  } catch {
    // Storage can be disabled by the webview host.
  }
  return { ...defaultAppearance };
}

export function saveAppearance(value: Appearance) {
  try {
    localStorage.setItem(storageKey, JSON.stringify(normalizeAppearance(value)));
  } catch {
    // Storage can be disabled by the webview host.
  }
}

const black = '#000000';
const white = '#FFFFFF';

function rgb(hex: string) {
  return [1, 3, 5].map(offset => parseInt(hex.slice(offset, offset + 2), 16));
}

function mix(start: string, end: string, weight: number) {
  const target = rgb(end);
  return '#' + rgb(start).map((channel, index) =>
    Math.round(channel + (target[index] - channel) * weight).toString(16).padStart(2, '0')
  ).join('');
}

function luminance(hex: string) {
  const [red, green, blue] = rgb(hex).map(channel => {
    const unit = channel / 255;
    return unit <= .04045 ? unit / 12.92 : ((unit + .055) / 1.055) ** 2.4;
  });
  return red * .2126 + green * .7152 + blue * .0722;
}

function contrast(first: string, second: string) {
  const left = luminance(first) + .05;
  const right = luminance(second) + .05;
  return Math.max(left, right) / Math.min(left, right);
}

function colorOn(seed: string, backgrounds: string[], minimum: number, anchor: string) {
  const readable = (color: string) => backgrounds.every(background => contrast(color, background) >= minimum);
  if (readable(seed)) return seed;
  let low = 0;
  let high = 1;
  for (let step = 0; step < 10; step += 1) {
    const fraction = (low + high) / 2;
    if (readable(mix(seed, anchor, fraction))) high = fraction;
    else low = fraction;
  }
  return mix(seed, anchor, high);
}

export function appearanceTokens({ mode, primary, secondary }: Appearance) {
  const effective = resolvedAppearanceMode(mode);
  const base = surfaces[effective];
  const light = effective === 'light';
  const readableAnchor = light ? black : white;
  const background = base.background;
  const paper = base.paper;
  const surface = base.surface;
  const surfaceAlt = base['surface-alt'];
  const chrome = base.background;
  const nav = base['nav-bg'];
  const navHover = base['nav-hover'];
  const mainTint = mix(paper, primary, light ? .09 : .20);
  const secondaryTint = mix(paper, secondary, light ? .08 : .18);
  const planes = [background, paper, surface, surfaceAlt, chrome];
  const textPlanes = [...planes, mainTint, secondaryTint];
  const useWhiteOnAccent = luminance(primary) <= 0.36;
  const onAccent = useWhiteOnAccent ? white : '#191919';
  const accentFill = useWhiteOnAccent
    ? colorOn(primary, [white], 4.55, black)
    : colorOn(primary, ['#191919'], 4.55, white);
  const buttonShade = useWhiteOnAccent ? black : white;
  return {
    ...base,
    background,
    paper,
    surface,
    'surface-alt': surfaceAlt,
    chrome,
    ink: colorOn(base.ink, textPlanes, 4.55, readableAnchor),
    muted: colorOn(base.muted, textPlanes, 4.55, readableAnchor),
    line: base.line,
    'control-border': base['control-border'],
    'control-base': base['control-base'],
    'nav-bg': nav,
    'nav-hover': navHover,
    'nav-ink': colorOn(base['nav-ink'], [nav, navHover], 4.55, readableAnchor),
    'nav-focus': colorOn(primary, [nav, navHover], light ? 3.05 : 4.6, readableAnchor),
    accent: colorOn(primary, textPlanes, light ? 4.55 : 6.2, readableAnchor),
    'accent-fill': accentFill,
    'accent-hover': mix(accentFill, buttonShade, .12),
    'on-accent': onAccent,
    'accent-soft': mainTint,
    'accent-base': mix(accentFill, black, .32),
    'accent-rim': mix(accentFill, white, .34),
    focus: colorOn(primary, textPlanes, light ? 3.05 : 4.6, readableAnchor),
    secondary: colorOn(secondary, textPlanes, light ? 4.55 : 6.2, readableAnchor),
    'secondary-soft': secondaryTint,
    'secondary-border': colorOn(secondary, textPlanes, light ? 3.05 : 4.6, readableAnchor),
    'graph-thread': colorOn(secondary, planes, 3.05, readableAnchor),
    'graph-active-thread': colorOn(primary, planes, 3.05, readableAnchor),
    'graph-dot': light ? '#D7E0F2' : '#26314A',
  };
}

export type AppearanceTokens = ReturnType<typeof appearanceTokens>;

export function applyAppearance(
  appearance: Appearance,
  tokens: AppearanceTokens,
  targetRoot?: { dataset: Record<string, string | undefined>; style: { fontSize: string; setProperty: (name: string, value: string) => void } },
) {
  const root = targetRoot ?? (typeof document !== 'undefined' ? document.documentElement : null);
  if (!root) return;
  const px = clampFontSizePx(appearance.font_size_px);
  const scale = px / FONT_SIZE_DEFAULT_PX;
  root.dataset.appearanceShape = appearance.shape;
  root.dataset.appearanceMode = resolvedAppearanceMode(appearance.mode);
  root.dataset.fontSizePx = String(px);
  root.style.setProperty('--mw-font-size', `${px}px`);
  root.style.setProperty('--mw-font-scale', String(scale));
  root.style.fontSize = `${px}px`;
  for (const [name, value] of Object.entries(tokens)) root.style.setProperty('--' + name, value);
}
