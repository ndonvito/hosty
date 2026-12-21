<script lang="ts">
  import { api, type Deployment, type Detail } from '../lib/api';
  import { ago, took } from '../lib/format';
  import Log from '../lib/Log.svelte';
  import { attempt, can } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { d, load }: { d: Detail; load: () => Promise<void> } = $props();
  let opened = $state<string | null>(null);
  // Follow a deployment that is under way without being asked.
  const active = $derived(d.deployments.find((x) => x.status === 'running')?.id);
  $effect(() => {
    if (active) opened = active;
  });
  const steps: Record<string, string> = {
    wait: 'Waiting for another build', clone: 'Downloading code', pull: 'Downloading image', build: 'Building', start: 'Starting', check: 'Waiting for the app to answer',
  };
  const reasons: Record<string, string> = { manual: 'Started by hand', push: 'Push', rollback: 'Rollback', settings: 'New settings', 'first deploy': 'First deploy' };
  function status(x: Deployment): { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string } {
    switch (x.status) {
      case 'live': return { kind: 'good', text: 'Live' };
      case 'running': return { kind: 'warn', text: steps[x.step] ?? 'Deploying' };
      case 'queued': return { kind: 'warn', text: 'Queued' };
      case 'failed': return { kind: 'bad', text: 'Failed' };
      case 'canceled': return { kind: 'dim', text: 'Canceled' };
      default: return { kind: 'dim', text: 'Replaced' };
    }
  }
  const act = (x: Deployment, a: string) =>
    attempt(async () => {
      await api('POST', `/deployments/${x.id}/${a}`);
      await load();
    });
</script>

{#if d.deployments.length}
  <ul class="card rows">
    {#each d.deployments as x (x.id)}
      {const s = $derived(status(x))}
      <li class="px-4 py-3.5">
        <div class="grid items-center gap-x-4 gap-y-2 sm:grid-cols-[1fr_auto_auto]">
          <div class="min-w-0">
            <p class="truncate font-medium">{x.commit_msg || reasons[x.reason] || x.reason}</p>
            <p class="text-sm text-dim">
              {[x.commit_msg && (reasons[x.reason] ?? x.reason), x.commit_sha && x.commit_sha.slice(0, 7), ago(x.created_at), took(x)].filter(Boolean).join(' · ')}
            </p>
          </div>
          <Status {...s} />
          <div class="flex gap-2">
            {#if can.deploy && (x.status === 'running' || x.status === 'queued')}
              <button class="btn min-h-8 px-2.5 text-sm" onclick={() => act(x, 'cancel')}>Cancel</button>
            {:else if can.deploy && x.status === 'superseded' && x.can_rollback}
              <button class="btn min-h-8 px-2.5 text-sm" onclick={() => act(x, 'rollback')}>Roll back</button>
            {/if}
            <button class="btn min-h-8 px-2.5 text-sm" aria-expanded={opened === x.id} onclick={() => (opened = opened === x.id ? null : x.id)}>
              {opened === x.id ? 'Hide log' : 'Log'}
            </button>
          </div>
        </div>
        {#if x.error}
          <div class="note mt-3">
            <p class="font-medium wrap-anywhere text-bad">{x.error}</p>
            {#if x.hint}<p class="mt-1">{x.hint}</p>{/if}
          </div>
        {/if}
        {#if opened === x.id && x.status !== 'queued'}
          <div class="mt-3"><Log path="/deployments/{x.id}/log" onend={load} /></div>
        {/if}
      </li>
    {/each}
  </ul>
{:else}<p class="text-dim">No deployments yet.</p>{/if}
