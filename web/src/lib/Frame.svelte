<script lang="ts">
  import type { Snippet } from 'svelte';
  /** A titled section: a grey frame around a white card. `flush` leaves out the inner padding. */
  let { title, sub = '', flush = false, actions, children }: {
    title: string; sub?: string; flush?: boolean; actions?: Snippet; children: Snippet;
  } = $props();
  const id = $props.id();
</script>

<section aria-labelledby={id} class="rounded-2xl border border-line bg-frame p-1">
  <header class="flex min-h-9 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-3 pt-1.5 pb-2">
    <div class="min-w-0">
      <h2 {id} class="inline-block border-b border-edge wrap-anywhere">{title}</h2>
      {#if sub}<p class="mt-0.5 text-xs text-dim">{sub}</p>{/if}
    </div>
    {#if actions}<div class="flex items-center gap-1">{@render actions()}</div>{/if}
  </header>
  <div class="card {flush ? 'overflow-hidden' : 'p-4 sm:p-5'}">{@render children()}</div>
</section>
