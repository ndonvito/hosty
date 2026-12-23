<script lang="ts">
  import { api, get } from './api';
  import Dialog from './Dialog.svelte';
  import { ago, size } from './format';
  import Frame from './Frame.svelte';

  /** Data that stayed when its app or database was deleted. */
  interface Item { key: string; label: string | null; at: number | null; size: number }
  let all = $state<Item[]>();
  let error = $state('');
  const load = () => get<Item[]>('/kept').then((r) => { all = r; error = ''; }, (e) => { error = (e as Error).message; });
  load();
  let drop: Dialog;
  let chosen = $state<Item>();
  const total = $derived(all?.reduce((n, k) => n + k.size, 0) ?? 0);
</script>

<Frame title="Kept data" sub={total ? `${size(total).join(' ')} that nothing uses any more.` : 'What stays when you delete an app or a database without its data.'} flush>
  <ul class="rows">
    {#each all ?? [] as k (k.key)}
      <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
        <div class="min-w-0 flex-1 basis-48">
          <p class="font-medium wrap-anywhere">{k.label ?? 'Unknown origin'}</p>
          <p class="text-[0.8125rem] wrap-anywhere text-dim">{size(k.size).join(' ')}{k.at ? ` · deleted ${ago(k.at)}` : ''} · <span class="font-mono text-xs">{k.key}</span></p>
        </div>
        <button class="btn flex-none" aria-label="Delete the data of {k.label ?? k.key}" onclick={() => { chosen = k; drop.open(); }}>Delete</button>
      </li>
    {:else}<li class="px-4 py-3.5 {error ? 'text-bad' : 'text-dim'}">{error || (all ? 'Nothing. No data is left over.' : 'Loading')}</li>{/each}
  </ul>
</Frame>
<Dialog bind:this={drop} bad title="Delete this data?" action="Delete data" onsubmit={async () => { await api('DELETE', `/kept/${encodeURIComponent(chosen?.key ?? '')}`); await load(); }}>
  <p><strong class="wrap-anywhere">{chosen?.label ?? chosen?.key}</strong>, {chosen && size(chosen.size).join(' ')}. It cannot be brought back.</p>
</Dialog>
