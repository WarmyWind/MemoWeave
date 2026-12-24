import type {
  AudioInputOption,
  BatchSelection,
  ImportUse,
  ScreenWindowOption,
  View,
} from '../bridge';

export type ExternalAgentsSnapshot = Extract<View, { kind: 'external_agents' }>;

export interface AudioPickerCache {
  options: AudioInputOption[];
  policy: number | null;
  selected: string;
  matchVoice: boolean;
}

export interface ScreenPickerCache {
  options: ScreenWindowOption[];
  policy: number | null;
  selected: string;
}

export interface StagedImportCache {
  selection: BatchSelection;
  purpose: ImportUse;
  expiresAtMs: number;
}

let audioCache: AudioPickerCache = { options: [], policy: null, selected: '', matchVoice: false };
let screenCache: ScreenPickerCache = { options: [], policy: null, selected: '' };
let stagedImportCache: StagedImportCache | null = null;
let externalAgentsCache: ExternalAgentsSnapshot | null = null;

export function getAudioPickerCache(): AudioPickerCache {
  return audioCache;
}
export function setAudioPickerCache(next: Partial<AudioPickerCache>) {
  audioCache = { ...audioCache, ...next };
}

export function getScreenPickerCache(): ScreenPickerCache {
  return screenCache;
}
export function setScreenPickerCache(next: Partial<ScreenPickerCache>) {
  screenCache = { ...screenCache, ...next };
}

export function getStagedImportCache(): { selection: BatchSelection; purpose: ImportUse } | null {
  if (!stagedImportCache) return null;
  if (Date.now() >= stagedImportCache.expiresAtMs) {
    stagedImportCache = null;
    return null;
  }
  return { selection: stagedImportCache.selection, purpose: stagedImportCache.purpose };
}
export function setStagedImportCache(selection: BatchSelection | null, purpose: ImportUse = 'background') {
  if (!selection) {
    stagedImportCache = null;
    return;
  }
  stagedImportCache = {
    selection,
    purpose,
    expiresAtMs: Date.now() + Math.max(60, selection.expires_in_seconds) * 1000,
  };
}
export function setStagedImportPurpose(purpose: ImportUse) {
  if (stagedImportCache) stagedImportCache.purpose = purpose;
}

export function getExternalAgentsCache(): ExternalAgentsSnapshot | null {
  return externalAgentsCache;
}
export function setExternalAgentsCache(view: ExternalAgentsSnapshot | null) {
  externalAgentsCache = view;
}
