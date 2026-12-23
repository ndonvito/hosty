<script lang="ts">
  import { api, get } from './api';
  import { ago, browser } from './format';
  import Frame from './Frame.svelte';
  import { attempt } from './state.svelte';

  /** Where this account is signed in. */
  interface Session { id: string; current: boolean; created_at: number; last_seen: number; ip: string; agent: string }
  let all = $state<Session[]>();
  export const load = () => attempt(async () => (all = await get('/account/sessions')));
  load();
  const end = (path: string, done: string) => attempt(async () => { await api('DELETE', '/account/sessions' + path); await load(); }, done);
</script>

{#snippet actions()}<button class="btn" onclick={() => end('', 'All other sign-ins were ended')}>End all others</button>{/snippet}
<Frame title="Signed in" sub="End what you do not recognise, then change your password." flush actions={(all?.length ?? 0) > 1 ? actions : undefined}>
  <ul class="rows">
    {#each all ?? [] as s (s.id)}
      <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
        <div class="min-w-0">
          <p class="font-medium" title={s.agent}>{browser(s.agent)}</p>
          <p class="text-[0.8125rem] wrap-anywhere text-dim">{#if s.ip}<span class="font-mono">{s.ip}</span>{' · '}{/if}{s.current ? 'This browser' : `last used ${ago(s.last_seen)}`} · since {new Date(s.created_at * 1000).toLocaleDateString()}</p>
        </div>
        {#if !s.current}<button class="btn" aria-label="End the sign-in of {browser(s.agent)} at {s.ip}" onclick={() => end('/' + s.id, 'This sign-in was ended')}>End</button>{/if}
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">Loading</li>{/each}
  </ul>
</Frame>
