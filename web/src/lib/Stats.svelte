<script module lang="ts">
  import type { Component } from 'svelte';
  export interface Stat { label: string; icon: Component; value: string; unit?: string; note: string; part?: number }
</script>

<script lang="ts">
  /** `part` draws a bar; it goes from 0 to 1. */
  let { stats }: { stats: Stat[] } = $props();
</script>

<dl class="card grid grid-cols-2 gap-px overflow-hidden bg-line {stats.length === 3 ? 'max-sm:[&>:last-child]:col-span-2 sm:grid-cols-3' : 'xl:grid-cols-4'}">
  {#each stats as s (s.label)}
    <div class="flex min-w-0 flex-col bg-card p-4">
      <dt class="caps flex items-center justify-between">{s.label} <s.icon class="size-4" /></dt>
      <dd class="mt-1.5 text-2xl font-semibold tracking-[-0.02em] tabular-nums">
        {s.value}{#if s.unit && s.value !== '–'}<span class="ml-1 text-sm font-normal tracking-normal text-dim">{s.unit}</span>{/if}
      </dd>
      {#if s.part !== undefined}
        <dd class="mt-2 h-1.5 overflow-hidden rounded-full bg-on" aria-hidden="true">
          <div class="h-full rounded-full {s.part > 0.9 ? 'bg-bad' : s.part > 0.75 ? 'bg-warn' : 'bg-good'}" style:width="{Math.min(1, s.part) * 100}%"></div>
        </dd>
      {/if}
      <dd class="mt-2 text-xs text-dim">{s.note}</dd>
    </div>
  {/each}
</dl>
