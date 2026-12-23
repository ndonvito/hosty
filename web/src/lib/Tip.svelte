<script lang="ts">
  import type { Snippet } from 'svelte';

  /** Something small that explains itself: on hover, on focus and when tapped. */
  let { text, children }: { text: string; children: Snippet } = $props();
  const uid = $props.id();
  let button: HTMLButtonElement;
  let tip: HTMLDivElement;
  let open = $state(false);
  let wait: ReturnType<typeof setTimeout>;

  function place() {
    const r = button.getBoundingClientRect();
    const up = r.top > tip.offsetHeight + 12;
    tip.style.left = `${Math.max(8, Math.min(r.right - tip.offsetWidth, innerWidth - tip.offsetWidth - 8))}px`;
    tip.style.top = `${up ? r.top - tip.offsetHeight - 6 : r.bottom + 6}px`;
  }
  function show(after = 0) {
    clearTimeout(wait);
    wait = setTimeout(() => {
      if (!tip?.isConnected || open) return;
      tip.showPopover();
      place();
    }, after);
  }
  /** A moment later, so the pointer can move onto the text. */
  function hide(after = 0) {
    clearTimeout(wait);
    wait = setTimeout(() => tip?.isConnected && open && tip.hidePopover(), after);
  }
  $effect(() => {
    if (!open) return;
    const away = () => hide();
    const key = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      // Only the text closes, not a dialog around it.
      e.preventDefault();
      e.stopPropagation();
      hide();
    };
    const down = (e: PointerEvent) => { if (!button.contains(e.target as Node) && !tip.contains(e.target as Node)) hide(); };
    addEventListener('scroll', away, true);
    addEventListener('keydown', key, true);
    addEventListener('pointerdown', down);
    return () => {
      removeEventListener('scroll', away, true);
      removeEventListener('keydown', key, true);
      removeEventListener('pointerdown', down);
    };
  });
  $effect(() => () => clearTimeout(wait));
</script>

<button bind:this={button} type="button" class="flex-none cursor-help rounded-full pointer-coarse:py-1.5" aria-expanded={open} aria-controls="{uid}-tip"
  onpointerenter={(e) => e.pointerType === 'mouse' && show(150)} onpointerleave={(e) => e.pointerType === 'mouse' && hide(150)}
  onfocus={() => show()} onblur={() => hide()} onclick={() => show()}>{@render children()}</button>
<!-- The page moves it into place; "manual" because Safari does not know "hint". -->
<div bind:this={tip} id="{uid}-tip" role="tooltip" popover="manual" class="card fixed inset-auto m-0 w-max max-w-[min(18rem,calc(100vw-1rem))] px-3 py-2 text-[0.8125rem] text-ink shadow-lg"
  ontoggle={(e) => (open = e.newState === 'open')} onpointerenter={() => clearTimeout(wait)} onpointerleave={() => hide(150)}>{text}</div>
