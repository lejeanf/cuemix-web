import { describe, expect, it } from 'vitest';
import { S } from './strings';
import type { UpdateInfo } from './update';
import { canCheck, checkButtonView, checkFinished, checkRequest, runCheck, type CheckDeps } from './updateCheck';

const OLD = '2026-11-25T10:00:00Z';
const NEW = '2026-12-02T09:00:00Z';

function info(over: Partial<UpdateInfo> = {}, checkedAt: string = OLD): UpdateInfo {
  return {
    installed: '0.7.2',
    channel: 'stable',
    enabled: true,
    pending: false,
    status: { checked_at: checkedAt },
    last_result: null,
    check_now: true,
    check_pending: false,
    update_available: false,
    ...over,
  };
}

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });

/** Deps with a fake clock: each sleep advances it; `answers` are the successive GET results. */
function deps(post: () => Promise<Response>, answers: (UpdateInfo | null)[]): CheckDeps & { refreshes: () => number; slept: number[] } {
  let t = 0;
  let i = 0;
  const slept: number[] = [];
  return {
    post,
    refresh: async () => answers[Math.min(i++, answers.length - 1)],
    sleep: async (ms) => {
      slept.push(ms);
      t += ms;
    },
    now: () => t,
    pollMs: 1000,
    timeoutMs: 5000,
    refreshes: () => i,
    slept,
  };
}

describe('update check', () => {
  it('is offered only when the root side checks on request', () => {
    expect(canCheck(null)).toBe(false);
    expect(canCheck(info())).toBe(true);
    expect(canCheck(info({ enabled: false }))).toBe(false);
    expect(canCheck(info({ check_now: false }))).toBe(false);
    expect(canCheck(info({ check_now: undefined }))).toBe(false);
  });

  it('posts with the update header, relative to the page', () => {
    const { url, init } = checkRequest({ pathname: '/mixer/' });
    expect(url).toBe('/mixer/api/update/check');
    expect(init.method).toBe('POST');
    expect(init.body).toBeUndefined();
    expect((init.headers as Record<string, string>)['x-cuemix-update']).toBe('1');
  });

  it('is finished once checked_at moves and no request waits', () => {
    expect(checkFinished(OLD, info())).toBe(false);
    expect(checkFinished(OLD, info({}, NEW))).toBe(true);
    expect(checkFinished(OLD, info({ check_pending: true }, NEW))).toBe(false);
    expect(checkFinished(null, info({}, NEW))).toBe(true);
    expect(checkFinished(OLD, null)).toBe(false);
  });

  it('waits for the new answer, then reports an available update', async () => {
    const d = deps(async () => json(202, { requested: true, pending: true, checked_at: OLD }), [
      info({ check_pending: true }),
      info(),
      info({ update_available: true }, NEW),
    ]);
    expect(await runCheck(d)).toEqual({ kind: 'available' });
    expect(d.refreshes()).toBe(3);
    expect(d.slept).toEqual([1000, 1000, 1000]);
  });

  it('reports up to date when the new answer has nothing newer', async () => {
    const d = deps(async () => json(202, { requested: true, checked_at: OLD }), [info({}, NEW)]);
    expect(await runCheck(d)).toEqual({ kind: 'current' });
  });

  it('reuses the last answer inside the server cooldown, without polling', async () => {
    const d = deps(async () => json(200, { requested: false, pending: false, retry_after: 12, checked_at: OLD }), [info({ update_available: true })]);
    expect(await runCheck(d)).toEqual({ kind: 'available' });
    expect(d.slept).toEqual([]);
    expect(d.refreshes()).toBe(1);
  });

  it('keeps waiting when a request from the cooldown is still pending', async () => {
    const d = deps(async () => json(200, { requested: false, pending: true, checked_at: OLD }), [info({ check_pending: true }), info({}, NEW)]);
    expect(await runCheck(d)).toEqual({ kind: 'current' });
    expect(d.slept.length).toBe(2);
  });

  it('gives up after the timeout', async () => {
    const d = deps(async () => json(202, { requested: true, checked_at: OLD }), [info()]);
    expect(await runCheck(d)).toEqual({ kind: 'error', message: S.update.checkTimeout });
    expect(d.slept.length).toBe(5);
  });

  it('shows the server refusal, or a generic message', async () => {
    const paired = deps(async () => new Response('this device is not paired', { status: 401 }), []);
    expect(await runCheck(paired)).toEqual({ kind: 'error', message: 'this device is not paired' });
    const empty = deps(async () => new Response('', { status: 503 }), []);
    expect(await runCheck(empty)).toEqual({ kind: 'error', message: S.update.checkFailed });
    const offline = deps(async () => {
      throw new TypeError('network');
    }, []);
    expect(await runCheck(offline)).toEqual({ kind: 'error', message: S.update.checkFailed });
    const garbage = deps(async () => new Response('<html>', { status: 200 }), []);
    expect(await runCheck(garbage)).toEqual({ kind: 'error', message: S.update.checkFailed });
    const lost = deps(async () => json(200, { requested: false }), [null]);
    expect(await runCheck(lost)).toEqual({ kind: 'error', message: S.update.checkFailed });
  });

  it('button states: arrow, spinning, check mark, error', () => {
    const idle = checkButtonView('idle');
    expect(idle).toEqual({ icon: 'arrow', label: S.update.checkNow, title: S.update.checkNow, busy: false });
    expect(checkButtonView('idle', { checkedAt: 'today' }).title).toBe(`${S.update.checkNow} (${S.update.checked('today')})`);
    expect(checkButtonView('idle', { locked: true }).title).toBe(S.admin.locked);
    const busy = checkButtonView('checking');
    expect(busy.busy).toBe(true);
    expect(busy.icon).toBe('arrow');
    expect(busy.title).toBe(S.update.checking);
    expect(checkButtonView('current')).toMatchObject({ icon: 'check', title: S.update.upToDate, busy: false });
    expect(checkButtonView('error', { message: 'GitHub down' })).toMatchObject({ icon: 'error', title: 'GitHub down' });
    expect(checkButtonView('error').title).toBe(S.update.checkFailed);
    // The accessible name never changes: the state is in the title / live region.
    for (const p of ['idle', 'checking', 'current', 'error'] as const) expect(checkButtonView(p).label).toBe('Check for updates');
  });
});
