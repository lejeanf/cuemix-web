import { S } from './strings';
import { apiUrl, installRequest, prefsRequest, type UpdateInfo } from './update';
import { checkRequest, runCheck, type CheckResult } from './updateCheck';
import { observe, outcomeOf, parseJob, type Job } from './updateProgress';

export const WAIT_TIMEOUT_MS = 10 * 60 * 1000;
export const JOB_KEY = 'cuemix.updateJob';
const POLL_MS = 1000;

class Updates {
  info = $state<UpdateInfo | null>(null);
  requesting = $state(false);
  job = $state<Job | null>(null);
  loadFailed = $state(false);
  checking = $state(false);

  private timer: ReturnType<typeof setTimeout> | null = null;
  private poll: ReturnType<typeof setInterval> | null = null;

  constructor() {
    this.restore();
  }

  private get running(): Job | null {
    return this.job && outcomeOf(this.job) === 'running' ? this.job : null;
  }
  get inProgress(): boolean {
    return this.requesting || this.running !== null || !!this.info?.pending;
  }
  get installingVersion(): string | null {
    return this.running?.target ?? this.info?.pending_version ?? null;
  }

  async refresh(): Promise<void> {
    try {
      const r = await fetch(apiUrl('api/update'), { cache: 'no-store' });
      if (r.ok) {
        this.info = (await r.json()) as UpdateInfo;
        this.loadFailed = false;
        const job = this.running;
        if (job) this.keep(observe(job, this.info));
      } else this.loadFailed = true;
    } catch {
      this.loadFailed = true;
    }
  }

  noteSocket(open: boolean): void {
    const job = this.running;
    if (!job) return;
    if (open) void this.refresh();
    else this.keep({ ...job, pickedUp: true });
  }

  private keep(job: Job): void {
    this.job = job;
    try {
      sessionStorage.setItem(JOB_KEY, JSON.stringify(job));
    } catch {
      return;
    } finally {
      if (outcomeOf(job) !== 'running') this.stop();
    }
  }

  private stop(): void {
    if (this.timer) clearTimeout(this.timer);
    if (this.poll) clearInterval(this.poll);
    this.timer = this.poll = null;
  }

  private follow(job: Job): void {
    this.stop();
    this.keep(job);
    if (!this.running) return;
    const left = Math.max(0, job.startedAt + WAIT_TIMEOUT_MS - Date.now());
    this.timer = setTimeout(() => {
      const late = this.running;
      if (late) this.keep({ ...late, timedOut: true });
    }, left);
    this.poll = setInterval(() => void this.refresh(), POLL_MS);
  }

  restore(): void {
    let saved: Job | null = null;
    try {
      saved = parseJob(sessionStorage.getItem(JOB_KEY));
    } catch {
      saved = null;
    }
    this.stop();
    if (saved) this.follow(saved);
    else this.job = null;
  }

  dismiss(): void {
    this.stop();
    this.job = null;
    try {
      sessionStorage.removeItem(JOB_KEY);
    } catch {
      return;
    }
  }

  setHidden(hidden: boolean): void {
    if (this.job) this.keep({ ...this.job, hidden });
  }

  async install(version?: string): Promise<string | null> {
    this.requesting = true;
    if (version === undefined && this.info?.version_pinning && this.info.latest?.tag) {
      version = this.info.latest.tag;
    }
    const { url, init } = installRequest(version);
    const before = this.info;
    try {
      const r = await fetch(url, init);
      if (!r.ok) return (await r.text()) || S.update.requestFailed;
      this.follow({
        baseAt: before?.last_result?.at ?? null,
        from: before?.installed ?? '',
        target: version ?? before?.latest?.tag ?? null,
        startedAt: Date.now(),
        pickedUp: false,
        sawNew: false,
        result: null,
        timedOut: false,
        hidden: false,
      });
      return null;
    } catch {
      return S.update.requestFailed;
    } finally {
      this.requesting = false;
    }
  }

  async checkNow(): Promise<CheckResult> {
    if (this.checking) return { kind: 'error', message: S.update.checking };
    this.checking = true;
    try {
      const { url, init } = checkRequest();
      return await runCheck({
        post: () => fetch(url, init),
        refresh: async () => {
          await this.refresh();
          return this.loadFailed ? null : this.info;
        },
        sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
        now: () => Date.now(),
      });
    } finally {
      this.checking = false;
    }
  }

  async setShowPrerelease(on: boolean): Promise<string | null> {
    if (this.info) this.info.show_prerelease = on;
    const { url, init } = prefsRequest(on);
    let err: string | null = null;
    try {
      const r = await fetch(url, init);
      if (!r.ok) err = (await r.text()) || S.update.requestFailed;
    } catch {
      err = S.update.requestFailed;
    }
    await this.refresh();
    return err;
  }
}

export const updates = new Updates();
