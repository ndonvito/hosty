<script lang="ts">
  import type { Snippet } from 'svelte';
  /** A titled card whose surface reaches its edges. `flush` leaves out the padding, for lists and logs. */
  let { title, sub = '', flush = false, actions, children }: {
    title: string; sub?: string; flush?: boolean; actions?: Snippet; children: Snippet;
  } = $props();
  const id = $props.id();
</script>

<section aria-labelledby={id} class="min-w-0 rounded-xl border border-line bg-frame shadow-xs">
  <header class="flex min-h-9 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 py-2.5">
    <div class="min-w-0">
      <h2 {id} class="wrap-anywhere">{title}</h2>
      {#if sub}<p class="mt-0.5 text-xs text-dim">{sub}</p>{/if}
    </div>
    {#if actions}<div class="flex items-center gap-1">{@render actions()}</div>{/if}
  </header>
  <!-- Lies on the border of the section, so both share one line. -->
  <div class="-mx-px -mb-px rounded-xl border border-line bg-card {flush ? 'overflow-hidden' : 'p-4'}">{@render children()}</div>
</section>
