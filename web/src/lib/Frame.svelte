<script lang="ts">
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import { flushSync, type Snippet } from 'svelte';
  import { closed, setClosed } from './state.svelte';

  /**
   * A titled card whose surface reaches its edges. `flush` leaves out the padding,
   * for lists and logs. Without children it is one row: title and actions.
   * A `main` section is what the page is about, and cannot be folded away.
   */
  let { title, sub = '', flush = false, main = false, actions, save, children }: {
    title: string; sub?: string; flush?: boolean; main?: boolean; actions?: Snippet; children?: Snippet;
    /** The button of a form over several sections: at the end of this one, or in its header while it is folded. */
    save?: Snippet;
  } = $props();
  const id = $props.id();
  const folds = $derived(!main && !!children);
  const shut = $derived(folds && closed.has(title));
</script>

<!-- A required field in a folded section opens it, or the browser could not point at it. -->
<section aria-labelledby={id} class="min-w-0 rounded-xl border border-line bg-frame shadow-xs" oninvalidcapture={() => shut && flushSync(() => setClosed(title, false))}>
  <header class="stuck sticky top-0 z-5 rounded-t-[0.6875rem] bg-frame sm:top-(--top,0px) {children && !shut ? '' : 'rounded-b-[0.6875rem]'}">
    <div class="flex min-h-9 flex-wrap items-center gap-x-4 gap-y-2 px-4 py-2.5">
      <div class="min-w-0 flex-1 basis-48">
        <h2 {id} class="wrap-anywhere">{title}</h2>
        {#if sub}<p class="mt-0.5 text-xs text-dim">{sub}</p>{/if}
      </div>
      {#if actions || folds}
        <div class="ml-auto flex flex-wrap items-center justify-end gap-2">
          {@render actions?.()}
          {#if shut}{@render save?.()}{/if}
          {#if folds}
            <button type="button" class="btn-icon -mr-2" aria-expanded={!shut} aria-controls="{id}-body" aria-label="{shut ? 'Show' : 'Hide'} {title}" onclick={() => setClosed(title, !shut)}>
              <ChevronDown class="transition-transform motion-reduce:transition-none {shut ? '-rotate-90' : ''}" />
            </button>
          {/if}
        </div>
      {/if}
    </div>
  </header>
  {#if children}
    <!-- Lies on the border of the section, so both share one line. Hidden, not removed: what is typed stays. -->
    <div id="{id}-body" hidden={shut} class="-mx-px -mb-px rounded-xl border border-line bg-card {flush ? 'overflow-hidden' : 'p-4'}">
      {@render children()}
      {#if save && !shut}<div class="mt-5">{@render save()}</div>{/if}
    </div>
  {/if}
</section>
