import { isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

type StateSubscriber = {
  topics: readonly string[];
  onSignal: () => void;
};

const stateSubscribers = new Set<StateSubscriber>();
let stateListenerInitialized = false;

const scopeSubscribers = new Set<() => void>();
let scopeListenerInitialized = false;

function ensureStateListener() {
  if (stateListenerInitialized || !isTauri()) return;
  stateListenerInitialized = true;
  void listen<{ topic?: string }>('memoweave-state-changed', event => {
    const topic = event.payload?.topic;
    for (const sub of [...stateSubscribers]) {
      if (!topic || sub.topics.includes(topic)) {
        sub.onSignal();
      }
    }
  }).catch(() => {
    stateListenerInitialized = false;
  });
}

function ensureScopeListener() {
  if (scopeListenerInitialized || !isTauri()) return;
  scopeListenerInitialized = true;
  void listen('memoweave-data-scope-changed', () => {
    for (const cb of [...scopeSubscribers]) {
      cb();
    }
  }).catch(() => {
    scopeListenerInitialized = false;
  });
}

export function subscribeStateChange(topics: readonly string[], onSignal: () => void): () => void {
  let active = true;
  const sub: StateSubscriber = {
    topics,
    onSignal: () => {
      if (active) onSignal();
    },
  };
  const onVisible = () => {
    if (active && !document.hidden) onSignal();
  };
  document.addEventListener('visibilitychange', onVisible);
  stateSubscribers.add(sub);
  ensureStateListener();
  return () => {
    active = false;
    stateSubscribers.delete(sub);
    document.removeEventListener('visibilitychange', onVisible);
  };
}

export function subscribeDataScopeChange(onChange: () => void): () => void {
  let active = true;
  const cb = () => {
    if (active) onChange();
  };
  scopeSubscribers.add(cb);
  ensureScopeListener();
  return () => {
    active = false;
    scopeSubscribers.delete(cb);
  };
}
