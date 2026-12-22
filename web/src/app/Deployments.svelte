<script lang="ts">
  import { api, type Deployment, type Detail } from '../lib/api';
  import { deployment, reason } from '../lib/deployment';
  import { ago, took } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Log from '../lib/Log.svelte';
  import { attempt, can } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { d, load }: { d: Detail; load: () => Promise<void> } = $props();
  let opened = $state<string | null>(null);
  // Follow a deployment that is under way without being asked.
  const active = $derived((d.deployments.find((x) => x.status === 'running') ?? d.deployments.find((x) => x.status === 'queued'))?.id);
  $effect(() => {
    if (active) opened = active;
  });
  const act = (x: Deployment, a: string) =>
    attempt(async () => {
      await api('POST', `/deployments/${x.id}/${a}`);
      await load();
    });
</script>

<Frame title="History" main flush>
  <ul class="rows">
    {#each d.deployments as x (x.id)}
      <li class="px-4 py-3.5">
        <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
          <div class="min-w-0 flex-1 basis-60">
            <p class="truncate font-medium">{x.commit_msg || reason(x)}</p>
            <p class="text-[0.8125rem] text-dim">
              {[x.commit_msg && reason(x), x.commit_sha && x.commit_sha.slice(0, 7), ago(x.created_at), took(x)].filter(Boolean).join(' · ')}
            </p>
          </div>
          <Status {...deployment(x)} />
          <div class="flex gap-2">
            {#if can.deploy && (x.status === 'running' || x.status === 'queued')}
              <button class="btn" onclick={() => act(x, 'cancel')}>Cancel</button>
            {:else if can.deploy && x.status === 'superseded' && x.can_rollback}
              <button class="btn" onclick={() => act(x, 'rollback')}>Roll back</button>
            {/if}
            <button class="btn" aria-expanded={opened === x.id} onclick={() => (opened = opened === x.id ? null : x.id)}>
              {opened === x.id ? 'Hide log' : 'Log'}
            </button>
          </div>
        </div>
        {#if x.error}
          <div class="strip">
            <p class="font-medium wrap-anywhere text-bad">{x.error}</p>
            {#if x.hint}<p class="mt-1">{x.hint}</p>{/if}
          </div>
        {/if}
        {#if opened === x.id && x.status !== 'queued'}
          <div class="strip p-0"><Log path="/deployments/{x.id}/log" onend={load} /></div>
        {/if}
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">No deployments yet.</li>{/each}
  </ul>
</Frame>
