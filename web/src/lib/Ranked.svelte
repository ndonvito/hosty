<script lang="ts">
  import type { Named } from './api';
  /** The most frequent values, with a bar behind each. */
  let { rows, empty = 'Nothing yet.', value = (r: Named) => r.count.toLocaleString(), size = (r: Named) => r.count }: {
    rows: Named[]; empty?: string; value?: (r: Named) => string; size?: (r: Named) => number;
  } = $props();
  const most = $derived(Math.max(1, ...rows.map(size)));
</script>

<ul class="flex flex-col gap-1">
  {#each rows as r (r.name)}
    <li class="relative flex min-h-7 items-center justify-between gap-4 px-2 text-[0.8125rem]">
      <div class="absolute inset-y-0 left-0 rounded-r bg-chart/14" style:width="{(size(r) / most) * 100}%" aria-hidden="true"></div>
      <span class="relative truncate" title={r.name}>{r.name}</span><span class="relative tabular-nums">{value(r)}</span>
    </li>
  {:else}<li class="text-dim">{empty}</li>{/each}
</ul>
