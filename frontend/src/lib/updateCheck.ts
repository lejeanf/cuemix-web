// "Check for updates" next to the version: POST /api/update/check, then wait for the root
// side's new answer in GET /api/update. Pure (fetches and timers are passed in) so the flow and
// the button states are unit-tested; updates.svelte.ts supplies the real ones.
import { S } from './strings';
import { apiUrl, UPDATE_HEADER, type UpdateInfo } from './update';

/** Answer of `POST /api/update/check` (2xx). */
export interface CheckAnswer {
  /** A check was queued (or joined one already waiting). */
  requested: boolean;
  /** A check request is waiting for the root side. */
  pending?: boolean;
  /** Inside the server's cooldown: seconds until a new check is accepted. */
  retry_after?: number;
  /** `checked_at` of the status file when the request was answered. */
  checked_at?: string | null;
}

export type CheckResult = { kind: 'available' } | { kind: 'current' } | { kind: 'error'; message: string };

/** What the button shows. `available` hands over to the update badge and the Version tab. */
export type CheckPhase = 'idle' | 'checking' | 'current' | 'error';

/** How long the "Up to date" / error state stays before the button is plain again. */
export const RESULT_MS = 2000;
export const ERROR_MS = 4000;
export const CHECK_POLL_MS = 1500;
/** A check makes two GitHub calls and normally ends within seconds. */
export const CHECK_TIMEOUT_MS = 45_000;

/** The button is offered when the server's root side runs a check on request. */
export function canCheck(info: UpdateInfo | null): boolean {
  return !!info?.enabled && info.check_now === true;
}

export function checkRequest(loc?: Pick<Location, 'pathname'>): { url: string; init: RequestInit } {
  return { url: apiUrl('api/update/check', loc), init: { method: 'POST', headers: { ...UPDATE_HEADER } } };
}

/** True once the status file holds a newer check than `baseAt` and no request is waiting. */
export function checkFinished(baseAt: string | null, info: UpdateInfo | null): boolean {
  if (!info || info.check_pending) return false;
  return (info.status?.checked_at ?? null) !== baseAt;
}

export interface CheckDeps {
  post: () => Promise<Response>;
  /** Re-reads GET /api/update; returns the new answer, or null when it failed. */
  refresh: () => Promise<UpdateInfo | null>;
  sleep: (ms: number) => Promise<void>;
  now: () => number;
  pollMs?: number;
  timeoutMs?: number;
}

const verdict = (info: UpdateInfo): CheckResult => ({ kind: info.update_available ? 'available' : 'current' });

/** Asks for a check and waits for its result. Never throws. */
export async function runCheck(d: CheckDeps): Promise<CheckResult> {
  let answer: CheckAnswer;
  try {
    const r = await d.post();
    if (!r.ok) return { kind: 'error', message: (await r.text()).trim() || S.update.checkFailed };
    answer = (await r.json()) as CheckAnswer;
  } catch {
    return { kind: 'error', message: S.update.checkFailed };
  }
  const base = answer.checked_at ?? null;
  if (!answer.requested && !answer.pending) {
    // Inside the cooldown: the last answer is fresh enough.
    const info = await d.refresh();
    return info ? verdict(info) : { kind: 'error', message: S.update.checkFailed };
  }
  const deadline = d.now() + (d.timeoutMs ?? CHECK_TIMEOUT_MS);
  for (;;) {
    await d.sleep(d.pollMs ?? CHECK_POLL_MS);
    const info = await d.refresh();
    if (checkFinished(base, info) && info) return verdict(info);
    if (d.now() >= deadline) return { kind: 'error', message: S.update.checkTimeout };
  }
}

export interface CheckButtonView {
  icon: 'arrow' | 'check' | 'error';
  label: string;
  title: string;
  busy: boolean;
}

/** Icon, accessible name and tooltip of the button. */
export function checkButtonView(phase: CheckPhase, opts: { locked?: boolean; message?: string; checkedAt?: string } = {}): CheckButtonView {
  switch (phase) {
    case 'checking':
      return { icon: 'arrow', label: S.update.checkNow, title: S.update.checking, busy: true };
    case 'current':
      return { icon: 'check', label: S.update.checkNow, title: S.update.upToDate, busy: false };
    case 'error':
      return { icon: 'error', label: S.update.checkNow, title: opts.message || S.update.checkFailed, busy: false };
    default:
      return {
        icon: 'arrow',
        label: S.update.checkNow,
        title: opts.locked ? S.admin.locked : opts.checkedAt ? `${S.update.checkNow} (${S.update.checked(opts.checkedAt)})` : S.update.checkNow,
        busy: false,
      };
  }
}
