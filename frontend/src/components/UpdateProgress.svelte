<script lang="ts">
  import Dialog from './Dialog.svelte';
  import { store } from '../lib/store.svelte';
  import { updates } from '../lib/updates.svelte';
  import { S } from '../lib/strings';
  import { localDateTime } from '../lib/update';
  import { progress } from '../lib/updateProgress';

  const job = $derived(updates.job);
  const view = $derived(job ? progress(job, store.socketOpen) : null);
  const running = $derived(view?.outcome === 'running');

  function close() {
    if (running) updates.setHidden(true);
    else updates.dismiss();
  }
</script>

{#if job && view}
  <Dialog title={S.update.progressTitle(job.target)} titleId="update-progress-title" onclose={close}>
    <ol role="status">
      {#each view.steps as step (step.label)}
        <li class={step.state} aria-current={step.state === 'now' ? 'step' : undefined}>
          <span class="mark" aria-hidden="true"></span>{step.label}
        </li>
      {/each}
    </ol>
    {#if running}
      <p class="note">{S.update.restartNote}</p>
    {:else if view.outcome === 'done'}
      <p class="ok" role="status">{S.update.updated(updates.info?.installed ?? '')}</p>
    {:else if view.outcome === 'timeout'}
      <p class="warn" role="alert">{S.update.noAnswer}</p>
    {:else if job.result}
      <p class="warn" role="alert">{S.update.lastResult(job.result.outcome, job.result.code, job.result.version ?? null, localDateTime(job.result.at))}</p>
    {/if}
    <div class="row">
      <button type="button" class:primary={!running} onclick={close}>{running ? S.update.hide : S.dialog.close}</button>
    </div>
  </Dialog>
{/if}

<style>
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
    font-size: 14px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 10px;
  }
  .mark {
    flex: none;
    display: grid;
    place-items: center;
    width: 18px;
    height: 18px;
    box-sizing: border-box;
    border: 2px solid var(--border);
    border-radius: 50%;
    font-size: 11px;
    font-weight: 700;
    line-height: 1;
  }
  .next {
    color: var(--text-dim);
  }
  .now {
    font-weight: 600;
  }
  .now .mark {
    border-color: var(--cyan);
    border-top-color: transparent;
    animation: spin 0.9s linear infinite;
  }
  .done .mark {
    border-color: var(--meter-green);
    color: var(--meter-green);
  }
  .done .mark::before {
    content: '✓';
  }
  .fail {
    color: var(--amber);
  }
  .fail .mark {
    border-color: var(--amber);
  }
  .fail .mark::before {
    content: '!';
  }
  p {
    margin: 0;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .now .mark {
      animation: none;
    }
  }
</style>
