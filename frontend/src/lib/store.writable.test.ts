import { beforeEach, describe, expect, it } from 'vitest';
import { applyEvent, initialClientState } from './reducer';
import { store } from './store.svelte';
import type { MotuState, ParamName } from './protocol';

function connect(writable: ParamName[]): void {
  store.socketOpen = true;
  applyEvent(store.c, { event: 'snapshot', state: {} as MotuState, session: { active_preset: null, modified: false, connection: 'online', writable } });
}

describe('the server decides what is writable', () => {
  beforeEach(() => {
    store.c = initialClientState();
    store.socketOpen = false;
  });

  it('locks what the server does not list, and only that', () => {
    connect(['dim', 'comp_ratio']);
    expect(store.unmapped('dim')).toBe(false);
    expect(store.locked('comp_ratio')).toBe(false);
    expect(store.unmapped('mono')).toBe(true);
    expect(store.locked('main_vol')).toBe(true);
  });

  it('shows the Reverb tab once the server can write reverb', () => {
    connect([]);
    expect(store.tabList(false)).not.toContain('reverb');
    connect(['reverb_decay']);
    expect(store.tabList(false)).toContain('reverb');
  });

  it('keeps the list across a session event', () => {
    connect(['mono']);
    applyEvent(store.c, { event: 'session', active_preset: 'a', modified: true, connection: 'online', writable: ['mono'] });
    expect(store.unmapped('mono')).toBe(false);
  });
});
