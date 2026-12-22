import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { store } from './store.svelte';

describe('asking for a fresh speaker plug state', () => {
  let sent: string[];
  let onDocument: Map<string, () => void>;
  let onWindow: Map<string, () => void>;
  let socket: FakeSocket;
  const asked = () => sent.filter((s) => s === '{"cmd":"refresh_speaker_plug"}').length;

  class FakeSocket {
    static OPEN = 1;
    readyState = 1;
    onopen: (() => void) | null = null;
    onmessage: ((m: unknown) => void) | null = null;
    onclose: (() => void) | null = null;
    onerror: (() => void) | null = null;
    constructor() {
      socket = this;
    }
    send(s: string) {
      sent.push(s);
    }
    close() {}
  }

  beforeEach(() => {
    sent = [];
    onDocument = new Map();
    onWindow = new Map();
    vi.stubGlobal('WebSocket', FakeSocket);
    vi.stubGlobal('location', { protocol: 'http:', host: 'example.lan', pathname: '/', search: '', hash: '' });
    vi.stubGlobal('document', {
      visibilityState: 'visible',
      addEventListener: (n: string, f: () => void) => void onDocument.set(n, f),
      removeEventListener: () => {},
    });
    vi.stubGlobal('window', {
      addEventListener: (n: string, f: () => void) => void onWindow.set(n, f),
      removeEventListener: () => {},
    });
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, json: async () => ({}) })));
    store.start();
    socket.onopen?.();
  });
  afterEach(() => {
    store.advancedOpen = false;
    store.stop();
    vi.unstubAllGlobals();
  });

  it('asks when the socket opens', () => {
    expect(asked()).toBe(1);
  });
  it('asks when Settings opens and when its plug tab is picked', () => {
    sent.length = 0;
    store.openAdvanced('version');
    expect(asked()).toBe(1);
    store.setAdvancedTab('plug');
    expect(asked()).toBe(2);
  });
  it('asks when the window gets focus', () => {
    sent.length = 0;
    onWindow.get('focus')?.();
    expect(asked()).toBe(1);
  });
  it('asks when the app comes back to the foreground, not when it leaves', () => {
    sent.length = 0;
    onDocument.get('visibilitychange')?.();
    expect(asked()).toBe(1);
    vi.stubGlobal('document', { visibilityState: 'hidden', removeEventListener: () => {} });
    onDocument.get('visibilitychange')?.();
    expect(asked()).toBe(1);
  });
});
