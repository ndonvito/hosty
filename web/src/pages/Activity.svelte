<script lang="ts">
  import { get } from '../lib/api';
  import { ago } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt } from '../lib/state.svelte';

  interface Entry { at: number; user: string; ip: string; action: string; target: string }
  let rows = $state<Entry[]>();
  attempt(async () => (rows = await get('/audit')));
</script>

<Page title="Activity" sub="Who did what on this server.">
  <Frame title="Last 200 entries" main flush>
    <ul class="rows">
      {#each rows ?? [] as r, i (i)}
        <li class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 px-4 py-2.5">
          <p class="wrap-anywhere"><span class="font-medium">{r.user}</span> {r.action} {#if r.target}<span class="font-medium">{r.target}</span>{/if}</p>
          <p class="text-xs text-dim" title={new Date(r.at * 1000).toLocaleString()}>{ago(r.at)} from {r.ip}</p>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">{rows ? 'Nothing yet.' : 'Loading'}</li>{/each}
    </ul>
  </Frame>
</Page>
