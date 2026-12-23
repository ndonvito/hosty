<script lang="ts">
  import Ban from '@lucide/svelte/icons/ban';
  import Check from '@lucide/svelte/icons/check';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import Clock from '@lucide/svelte/icons/clock';
  import LoaderCircle from '@lucide/svelte/icons/loader-circle';
  import X from '@lucide/svelte/icons/x';
  import { api, type Deployment, type Detail } from '../lib/api';
  import { deployment, reason } from '../lib/deployment';
  import { ago, took } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Log from '../lib/Log.svelte';
  import { attempt, can } from '../lib/state.svelte';

  let { d, load }: { d: Detail; load: () => Promise<void> } = $props();
  let opened = $state<string | null>(null);
  const waits = (x: Deployment) => x.status === 'running' || x.status === 'queued';
  const now = $derived(d.deployments.filter(waits));
  const live = $derived(d.deployments.filter((x) => x.status === 'live'));
  const past = $derived(d.deployments.filter((x) => !waits(x) && x.status !== 'live'));
  // Follow a deployment that is under way without being asked.
  const active = $derived((now.find((x) => x.status === 'running') ?? now[0])?.id);
  $effect(() => {
    if (active) opened = active;
  });
  const act = (x: Deployment, a: string) =>
    attempt(async () => {
      await api('POST', `/deployments/${x.id}/${a}`);
      await load();
    });
  const icons = { live: Check, superseded: Check, failed: X, canceled: Ban, running: LoaderCircle, queued: Clock };
  const colors = { good: 'text-good', warn: 'text-warn', bad: 'text-bad', dim: 'text-dim' };
</script>

{#snippet action(x: Deployment, look: string)}
  {#if can.deploy && waits(x)}<button class="btn {look}" onclick={() => act(x, 'cancel')}>Cancel</button>
  {:else if can.deploy && x.status === 'superseded' && x.can_rollback}<button class="btn {look}" onclick={() => act(x, 'rollback')}>Roll back</button>{/if}
{/snippet}

{#snippet list(items: Deployment[])}
  <ul class="flex flex-col gap-3">
    {#each items as x (x.id)}
      {const s = $derived(deployment(x))}
      {const open = $derived(opened === x.id)}
      {const Icon = $derived(icons[x.status])}
      {const title = $derived(x.commit_msg || reason(x))}
      <li class="overflow-hidden rounded-lg border bg-sunk/50 {x.status === 'live' ? 'border-good/35' : 'border-line'}">
        <div class="flex items-center gap-3 p-3.5 sm:gap-4">
          <span class="grid size-7 flex-none place-items-center rounded-full bg-sunk [&>svg]:size-3.5 {colors[s.kind]}"><Icon class={x.status === 'running' ? 'motion-safe:animate-spin' : ''} /></span>
          <div class="min-w-0 flex-1">
            <p class="line-clamp-2 font-medium wrap-anywhere">{title}</p>
            <p class="mt-0.5 text-[0.8125rem] text-dim">
              <!-- That an old version was replaced goes without saying. -->
              {#if x.status !== 'superseded'}<span class="font-medium {colors[s.kind]}">{s.text}</span>{/if}
              {#if x.status !== 'superseded' && (x.commit_msg || x.commit_sha)}<span aria-hidden="true"> · </span>{/if}
              {[x.commit_msg && reason(x), x.commit_sha.slice(0, 7)].filter(Boolean).join(' · ')}
              <span class="block sm:hidden">{[ago(x.created_at), took(x)].filter(Boolean).join(' · ')}</span>
            </p>
          </div>
          <div class="hidden flex-none text-right tabular-nums sm:block">
            <p>{ago(x.created_at)}</p>
            {#if took(x)}<p class="mt-0.5 text-[0.8125rem] text-dim">{took(x)}</p>{/if}
          </div>
          {@render action(x, 'max-sm:hidden')}
          <button type="button" class="btn-icon -mr-1" aria-expanded={open} aria-controls="log-{x.id}" aria-label="Log of {title}" title="Log" onclick={() => (opened = open ? null : x.id)}>
            <ChevronDown class="transition-transform motion-reduce:transition-none {open ? 'rotate-180' : ''}" />
          </button>
        </div>
        {#if x.error && x.error !== 'canceled'}
          <div class="px-3.5 pb-3.5 pl-13.5 sm:pl-14.5">
            <p class="wrap-anywhere first-letter:uppercase {x.status === 'failed' ? 'text-bad' : 'text-dim'}">{x.error}</p>
            {#if x.hint}<p class="hint mt-1">{x.hint}</p>{/if}
          </div>
        {/if}
        <div id="log-{x.id}" hidden={!open}>
          {#if open}
            <div class="px-3.5 pb-3.5 empty:hidden sm:hidden">{@render action(x, '')}</div>
            {#if x.status === 'queued'}<p class="hint border-t border-line px-3.5 py-3">The log starts with the deployment.</p>
            {:else}<div class="border-t border-line bg-card"><Log path="/deployments/{x.id}/log" onend={load} /></div>{/if}
          {/if}
        </div>
      </li>
    {/each}
  </ul>
{/snippet}

{#if now.length}<Frame title="In progress" main>{@render list(now)}</Frame>{/if}
<Frame title="Live" main>
  {#if live.length}{@render list(live)}{:else}<p class="text-dim">{d.deployments.length ? 'No version is live.' : 'No deployments yet.'}</p>{/if}
</Frame>
{#if past.length}<Frame title="History" main>{@render list(past)}</Frame>{/if}
