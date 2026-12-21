<script lang="ts">
  import { api, get } from '../lib/api';
  import { attempt, can, poll } from '../lib/state.svelte';

  interface Shield {
    lists: { allow: string[]; block: string[]; block_bad_bots: boolean };
    bans: { ip: string; reason: string; seconds_left: number }[];
    limited: number;
    blocked: number;
  }
  let s = $state<Shield>();
  let allow = $state('');
  let block = $state('');
  let bots = $state(false);
  let busy = $state(false);
  const load = () =>
    attempt(async () => {
      const first = !s;
      s = await get<Shield>('/shield');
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

<h1>Protection</h1>
{#if s}
  <p class="mt-2 max-w-prose text-dim">
    Since hosty last started, it slowed down {s.limited.toLocaleString()} requests and blocked {s.blocked.toLocaleString()}. Each app has its own level in its settings.
  </p>
  <section class="mt-8">
    <h2 class="mb-2">Banned now</h2>
    {#if s.bans.length}
      <ul class="card rows max-h-96 overflow-auto">
        {#each s.bans as b (b.ip)}
          <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
            <div class="min-w-0"><p class="font-mono wrap-anywhere">{b.ip}</p><p class="text-sm text-dim">For {b.reason}, {left(b.seconds_left)} left</p></div>
            {#if can.deploy}<button class="btn min-h-8 px-2.5 text-sm" onclick={() => attempt(async () => { await api('DELETE', `/shield/bans/${b.ip}`); await load(); })}>Unban</button>{/if}
          </li>
        {/each}
      </ul>
    {:else}<p class="card px-4 py-3.5 text-dim">Nobody is banned.</p>{/if}
  </section>
  {#if can.admin}
    <form onsubmit={save} class="mt-10 flex max-w-xl flex-col gap-5">
      <h2>Your rules</h2>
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
      <label class="flex items-start gap-2.5"><input class="mt-1" type="checkbox" bind:checked={bots} /><span>Block SEO crawlers and attack tools<span class="hint block">Google, Bing and other search engines are not affected.</span></span></label>
      <div><button class="btn btn-main" disabled={busy}>Save</button></div>
    </form>
  {/if}
{/if}
