<script lang="ts">
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';

  /** Pictures next to each other: swipe, or use the buttons. Broken ones are left out. */
  let { srcs, name }: { srcs: string[]; name: string } = $props();
  let broken = $state<string[]>([]);
  let loaded = $state<string[]>([]);
  const shown = $derived(srcs.filter((s) => !broken.includes(s)));
  let track = $state<HTMLDivElement>();
  let before = $state<HTMLButtonElement>();
  let after = $state<HTMLButtonElement>();
  let at = $state(0);
  const now = $derived(Math.min(at, shown.length - 1));
  function move(to: number) {
    if (!track) return;
    to = Math.max(0, Math.min(shown.length - 1, to));
    at = to;
    track.scrollTo({ left: to * track.clientWidth, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
    // A button that is turned off at the end would lose the focus.
    if (to === 0 && document.activeElement === before) after?.focus();
    if (to === shown.length - 1 && document.activeElement === after) before?.focus();
  }
  let settle: ReturnType<typeof setTimeout>;
  function scrolled() {
    clearTimeout(settle);
    settle = setTimeout(() => track && (at = Math.round(track.scrollLeft / track.clientWidth)), 100);
  }
</script>

{#if shown.length}
  <section aria-roledescription="carousel" aria-label="Pictures of {name}">
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div bind:this={track} role="group" aria-label="Pictures" tabindex={shown.length > 1 ? 0 : undefined} onscroll={scrolled}
      class="flex snap-x snap-mandatory [scrollbar-width:none] overflow-x-auto overscroll-x-contain rounded-lg border border-line bg-sunk">
      {#each shown as s, i (s)}
        <div role="group" aria-roledescription="slide" aria-label="{i + 1} of {shown.length}" class="flex aspect-16/10 w-full flex-none snap-center items-center justify-center {loaded.includes(s) ? '' : 'motion-safe:animate-pulse'}">
          <img src={s} alt="{name}, picture {i + 1}" class="size-full object-contain" onload={() => loaded.push(s)} onerror={() => broken.push(s)} />
        </div>
      {/each}
    </div>
    {#if shown.length > 1}
      <div class="mt-2 flex items-center justify-center gap-2">
        <button bind:this={before} type="button" class="btn-icon disabled:opacity-40" aria-label="Previous picture" disabled={now === 0} onclick={() => move(now - 1)}><ChevronLeft /></button>
        <p class="text-xs text-dim tabular-nums" role="status">{now + 1} of {shown.length}</p>
        <button bind:this={after} type="button" class="btn-icon disabled:opacity-40" aria-label="Next picture" disabled={now === shown.length - 1} onclick={() => move(now + 1)}><ChevronRight /></button>
      </div>
    {/if}
  </section>
{/if}
