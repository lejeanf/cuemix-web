import { S } from './strings';
import type { UpdateInfo } from './update';

export interface Job {
  baseAt: string | null;
  from: string;
  target: string | null;
  startedAt: number;
  pickedUp: boolean;
  sawNew: boolean;
  result: UpdateInfo['last_result'];
  timedOut: boolean;
  hidden: boolean;
}

export interface Step {
  label: string;
  state: 'done' | 'now' | 'next' | 'fail';
}

export type Outcome = 'running' | 'done' | 'failed' | 'timeout';

export function outcomeOf(job: Job): Outcome {
  if (job.result) return job.result.outcome === 'ok' ? 'done' : 'failed';
  return job.timedOut ? 'timeout' : 'running';
}

export function observe(job: Job, info: UpdateInfo): Job {
  const sawNew = job.sawNew || (!!job.from && info.installed !== job.from);
  if ((info.last_result?.at ?? null) !== job.baseAt) return { ...job, sawNew, pickedUp: true, result: info.last_result };
  return { ...job, sawNew, pickedUp: job.pickedUp || !info.pending };
}

const WAITING = 0;
const DOWNLOADING = 1;
const RESTARTING = 2;
const CHECKING = 3;

function reached(job: Job, socketOpen: boolean): number {
  if (!socketOpen) return RESTARTING;
  if (job.sawNew) return CHECKING;
  return job.pickedUp ? DOWNLOADING : WAITING;
}

export function progress(job: Job, socketOpen: boolean): { steps: Step[]; outcome: Outcome } {
  const outcome = outcomeOf(job);
  const rolledBack = job.result?.outcome === 'rolled_back' || job.result?.outcome === 'rollback_failed';
  const at = outcome === 'failed' ? (rolledBack ? CHECKING : DOWNLOADING) : reached(job, socketOpen);
  const current = outcome === 'running' ? 'now' : 'fail';
  const steps = S.update.steps.map((label, i): Step => ({
    label,
    state: outcome === 'done' || i < at ? 'done' : i === at ? current : 'next',
  }));
  return { steps, outcome };
}

export function parseJob(text: string | null): Job | null {
  let v: unknown;
  try {
    v = JSON.parse(text ?? 'null');
  } catch {
    return null;
  }
  const j = v as Partial<Job> | null;
  const textOrNull = (x: unknown) => x === null || typeof x === 'string';
  const ok =
    !!j &&
    textOrNull(j.baseAt) &&
    textOrNull(j.target) &&
    typeof j.from === 'string' &&
    typeof j.startedAt === 'number' &&
    [j.pickedUp, j.sawNew, j.timedOut, j.hidden].every((b) => typeof b === 'boolean') &&
    (j.result === null || typeof j.result?.outcome === 'string');
  return ok ? (j as Job) : null;
}
