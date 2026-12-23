import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { UpdateInfo } from './update';
import { progress } from './updateProgress';
import { JOB_KEY, WAIT_TIMEOUT_MS, updates } from './updates.svelte';

const OLD = '0.10.1';
const NEW = '1.0.0';

const info = (over: Partial<UpdateInfo> = {}): UpdateInfo => ({
  installed: OLD,
  channel: 'stable',
  enabled: true,
  pending: false,
  status: null,
  last_result: { code: 0, outcome: 'ok', at: 'before' },
  ...over,
});
const result = (outcome: string, code: number) => ({ code, outcome, at: 'after', version: `v${NEW}` });

let server: UpdateInfo;
let down: boolean;
let stored: Map<string, string>;

beforeEach(async () => {
  vi.useFakeTimers();
  down = false;
  server = info();
  stored = new Map();
  vi.stubGlobal('location', { pathname: '/' });
  vi.stubGlobal('sessionStorage', {
    getItem: (k: string) => stored.get(k) ?? null,
    setItem: (k: string, v: string) => void stored.set(k, v),
    removeItem: (k: string) => void stored.delete(k),
  });
  vi.stubGlobal(
    'fetch',
    vi.fn(async (_url: string, init?: RequestInit) => {
      if (down) throw new Error('down');
      if (init?.method === 'POST') return { ok: true, text: async () => '' };
      const body = structuredClone(server);
      return { ok: true, json: async () => body };
    }),
  );
  updates.dismiss();
  await updates.refresh();
});
afterEach(() => {
  updates.dismiss();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const view = (socketOpen = true) => progress(updates.job!, socketOpen);
const states = (socketOpen = true) => view(socketOpen).steps.map((s) => s.state);
const poll = () => vi.advanceTimersByTimeAsync(1000);
const start = async () => {
  server = info({ pending: true });
  expect(await updates.install(`v${NEW}`)).toBeNull();
};

describe('update progress', () => {
  it('names the five steps in order', async () => {
    await start();
    expect(view().steps.map((s) => s.label)).toEqual([
      'Waiting for the installer',
      'Downloading and verifying',
      'Restarting',
      'Checking the new version',
      'Done',
    ]);
  });

  it('walks every step of a successful install', async () => {
    await start();
    await poll();
    expect(states()).toEqual(['now', 'next', 'next', 'next', 'next']);
    server = info();
    await poll();
    expect(states()).toEqual(['done', 'now', 'next', 'next', 'next']);
    down = true;
    updates.noteSocket(false);
    expect(states(false)).toEqual(['done', 'done', 'now', 'next', 'next']);
    down = false;
    server = info({ installed: NEW });
    updates.noteSocket(true);
    await poll();
    expect(states()).toEqual(['done', 'done', 'done', 'now', 'next']);
    expect(view().outcome).toBe('running');
    expect(updates.inProgress).toBe(true);
    server = info({ installed: NEW, last_result: result('ok', 0) });
    await poll();
    expect(states()).toEqual(['done', 'done', 'done', 'done', 'done']);
    expect(view().outcome).toBe('done');
    expect(updates.inProgress).toBe(false);
  });

  it('does not call a dropped connection finished before the installer answers', async () => {
    await start();
    server = info();
    updates.noteSocket(false);
    updates.noteSocket(true);
    await poll();
    expect(view().outcome).toBe('running');
    expect(updates.inProgress).toBe(true);
  });

  it('marks the check as failed when the new version is rolled back', async () => {
    await start();
    server = info({ installed: NEW });
    await poll();
    server = info({ last_result: result('rolled_back', 5) });
    await poll();
    expect(states()).toEqual(['done', 'done', 'done', 'fail', 'next']);
    expect(view().outcome).toBe('failed');
    expect(updates.inProgress).toBe(false);
  });

  it('marks the download as failed when nothing was installed', async () => {
    await start();
    server = info({ last_result: result('failed', 1) });
    await poll();
    expect(states()).toEqual(['done', 'fail', 'next', 'next', 'next']);
    expect(view().outcome).toBe('failed');
  });

  it('gives up after the wait timeout and stops polling', async () => {
    await start();
    server = info();
    await vi.advanceTimersByTimeAsync(WAIT_TIMEOUT_MS + 1000);
    expect(view().outcome).toBe('timeout');
    expect(updates.inProgress).toBe(false);
    const calls = vi.mocked(fetch).mock.calls.length;
    await vi.advanceTimersByTimeAsync(5000);
    expect(vi.mocked(fetch).mock.calls.length).toBe(calls);
  });

  it('survives a page reload in the middle of an install', async () => {
    await start();
    server = info({ installed: NEW });
    await poll();
    const saved = stored.get(JOB_KEY)!;
    updates.dismiss();
    stored.set(JOB_KEY, saved);
    updates.restore();
    expect(states()).toEqual(['done', 'done', 'done', 'now', 'next']);
    server = info({ installed: NEW, last_result: result('ok', 0) });
    await poll();
    expect(view().outcome).toBe('done');
  });

  it('ignores a damaged saved job', () => {
    for (const bad of ['{', 'null', '{"from":1}', '[]']) {
      stored.set(JOB_KEY, bad);
      updates.restore();
      expect(updates.job).toBeNull();
    }
  });

  it('dismiss forgets a finished job', async () => {
    await start();
    server = info({ last_result: result('ok', 0) });
    await poll();
    updates.dismiss();
    expect(updates.job).toBeNull();
    expect(stored.has(JOB_KEY)).toBe(false);
  });

  it('a refused install opens no job', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => ({ ok: false, text: async () => 'no' })));
    expect(await updates.install(`v${NEW}`)).toBe('no');
    expect(updates.job).toBeNull();
  });
});
