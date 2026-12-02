<script lang="ts">
  import { onDestroy } from 'svelte';
  import { updates } from '../lib/updates.svelte';
  import { admin } from '../lib/admin.svelte';
  import { store } from '../lib/store.svelte';
  import { S } from '../lib/strings';
  import { canCheck, checkButtonView, ERROR_MS, RESULT_MS, type CheckPhase } from '../lib/updateCheck';

  // Icon-only "check for updates now" next to the version (POST /api/update/check). It only
  // checks: a newer release shows the update badge and opens the Version tab, where installs are.
  let phase = $state<CheckPhase>('idle');
  let message = $state('');
  let timer: ReturnType<typeof setTimeout> | null = null;

  const shown = $derived(canCheck(updates.info));
  const checkedAt = $derived.by(() => {
    const d = new Date(updates.info?.status?.checked_at ?? '');
    return Number.isNaN(d.getTime()) ? undefined : d.toLocaleString();
  });
  const view = $derived(checkButtonView(updates.checking ? 'checking' : phase, { locked: admin.locked, message, checkedAt }));
  /** Not `disabled` while checking, so keyboard focus stays on the button. */
  const inert = $derived(view.busy || admin.locked);

  function settle(next: CheckPhase, ms: number) {
    phase = next;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      phase = 'idle';
      message = '';
      timer = null;
    }, ms);
  }

  async function check() {
    if (inert) return;
    if (timer) clearTimeout(timer);
    timer = null;
    message = '';
    phase = 'checking';
    const r = await updates.checkNow();
    if (r.kind === 'available') {
      phase = 'idle';
      store.openAdvanced('version');
    } else if (r.kind === 'current') {
      settle('current', RESULT_MS);
    } else {
      message = r.message;
      settle('error', ERROR_MS);
    }
  }

  onDestroy(() => {
    if (timer) clearTimeout(timer);
  });
</script>

{#if shown}
  <button
    type="button"
    class="chk"
    class:busy={view.busy}
    class:ok={view.icon === 'check'}
    class:err={view.icon === 'error'}
    aria-label={view.label}
    title={view.title}
    aria-busy={view.busy}
    aria-disabled={inert}
    data-phase={updates.checking ? 'checking' : phase}
    onclick={check}
  >
    <svg viewBox="0 0 24 24" aria-hidden="true">
      {#if view.icon === 'check'}
        <path d="M5 12.5l4.5 4.5L19 7.5" />
      {:else if view.icon === 'error'}
        <path d="M12 6.5v7" /><path d="M12 17.5h.01" />
      {:else}
        <path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3" /><path d="M19.5 4.5v4.2h-4.2" />
      {/if}
    </svg>
  </button>
  {#if phase === 'error'}<span class="msg" title={message}>{S.update.checkFailed}</span>{/if}
  <span class="sr" role="status">{phase === 'current' ? S.update.upToDate : phase === 'error' ? message : ''}</span>
{/if}

<style>
  .chk {
    position: relative;
    flex: none;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 20px;
    height: 20px;
    padding: 0;
    margin: -2px 0;
    background: none;
    color: var(--text-dim);
    border: 0;
    border-radius: 50%;
    cursor: pointer;
  }
  /* 44 px hit area on touch screens without making the footer taller. */
  .chk::before {
    content: '';
    position: absolute;
    inset: -4px;
  }
  @media (pointer: coarse) {
    .chk::before {
      inset: -12px;
    }
  }
  .chk:hover:not([aria-disabled='true']),
  .chk:focus-visible {
    color: var(--text);
    background: var(--card);
  }
  .chk[aria-disabled='true'] {
    cursor: default;
  }
  .chk[aria-disabled='true']:not(.busy) {
    opacity: 0.45;
  }
  .chk.ok {
    color: var(--meter-green);
  }
  .chk.err {
    color: var(--amber);
  }
  svg {
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 2.2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .busy svg {
    animation: spin 0.9s linear infinite;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .msg {
    color: var(--amber);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
