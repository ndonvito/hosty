<script lang="ts">
  import { api, get } from '../lib/api';
  import Ban from '@lucide/svelte/icons/ban';
  import Gauge from '@lucide/svelte/icons/gauge';
  import Shield from '@lucide/svelte/icons/shield';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import Stats from '../lib/Stats.svelte';
  import { attempt, can, poll } from '../lib/state.svelte';

  interface Rules {
    lists: { allow: string[]; block: string[]; block_bad_bots: boolean };
    bans: { ip: string; reason: string; seconds_left: number }[];
    limited: number;
    blocked: number;
  }
  let s = $state<Rules>();
  let allow = $state('');
  let block = $state('');
  let bots = $state(false);
  let busy = $state(false);
  const load = () =>
    attempt(async () => {
      const first = !s;
      s = await get<Rules>('/shield');
      if (first) {
        allow = s.lists.allow.join('\n');
        block = s.lists.block.join('\n');
        bots = s.lists.block_bad_bots;
      }
    });
  $effect(() => poll(load, 5000));
  const list = (t: string) => t.split(/[\s,]+/).filter(Boolean);
  async function save(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    await attempt(() => api('PUT', '/shield', { allow: list(allow), block: list(block), block_bad_bots: bots }), 'Saved');
    busy = false;
  }
  const left = (n: number) => (n < 60 ? 'under a minute' : n < 3600 ? `${Math.round(n / 60)} min` : `${Math.round(n / 3600)} h`);
</script>

<Page title="Protection" sub="Stops floods, form spam and scanners before they reach your apps. Each app has its own level.">
{#if s}
  <Stats stats={[
    { label: 'Slowed down', icon: Gauge, value: s.limited.toLocaleString(), note: 'requests since hosty started' },
    { label: 'Blocked', icon: Shield, value: s.blocked.toLocaleString(), note: 'requests since hosty started' },
    { label: 'Banned now', icon: Ban, value: String(s.bans.length), note: 'addresses, for a limited time' },
  ]} />
  <Frame title="Banned addresses" main flush>
    {#if s.bans.length}
      <ul class="rows max-h-96 overflow-auto">
        {#each s.bans as b (b.ip)}
          <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
            <div class="min-w-0"><p class="font-mono wrap-anywhere">{b.ip}</p><p class="text-sm text-dim">For {b.reason}, {left(b.seconds_left)} left</p></div>
            {#if can.deploy}<button class="btn" onclick={() => attempt(async () => { await api('DELETE', `/shield/bans/${b.ip}`); await load(); })}>Unban</button>{/if}
          </li>
        {/each}
      </ul>
    {:else}<p class="px-4 py-3.5 text-dim">Nobody is banned.</p>{/if}
  </Frame>
  {#if can.admin}
    <Frame title="Your rules">
    {#snippet actions()}<button class="btn btn-main" form="rules" disabled={busy}>Save</button>{/snippet}
    <form id="rules" onsubmit={save} class="grid gap-5 sm:grid-cols-2">
      <div class="field">
        <label for="block">Always block</label>
        <textarea class="input py-2 font-mono text-sm" id="block" rows="3" placeholder="203.0.113.7" bind:value={block}></textarea>
        <p class="hint">Addresses or ranges such as 203.0.113.0/24, one per line.</p>
      </div>
      <div class="field">
        <label for="allow">Never limit</label>
        <textarea class="input py-2 font-mono text-sm" id="allow" rows="3" placeholder="198.51.100.20" bind:value={allow}></textarea>
        <p class="hint">For example your office, or a monitoring service.</p>
      </div>
      <label class="flex items-start gap-2.5 sm:col-span-2"><input class="mt-1" type="checkbox" bind:checked={bots} /><span>Block SEO crawlers and attack tools<span class="hint block">Google, Bing and other search engines are not affected.</span></span></label>
    </form>
    </Frame>
  {/if}
{/if}
</Page>
