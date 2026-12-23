<script lang="ts">
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import Rocket from '@lucide/svelte/icons/rocket';

  /** Deploys at once. Apps that are built have one more choice behind the arrow. */
  let { text, builds, onrun }: { text: string; builds: boolean; onrun: (clear: boolean) => unknown } = $props();
  const uid = $props.id();
  let button = $state() as HTMLButtonElement;
  let panel = $state() as HTMLDivElement;
  let open = $state(false);
  let clear = $state(false);
  function place() {
    const r = button.getBoundingClientRect();
    panel.style.left = `${Math.max(8, Math.min(r.right - panel.offsetWidth, innerWidth - panel.offsetWidth - 8))}px`;
    panel.style.top = `${r.bottom + 6}px`;
  }
  $effect(() => {
    if (!open) return;
    addEventListener('scroll', place, true);
    addEventListener('resize', place);
    return () => {
      removeEventListener('scroll', place, true);
      removeEventListener('resize', place);
    };
  });
</script>

<div class="inline-flex">
  <button type="button" class="btn btn-main {builds ? 'rounded-r-none' : ''}" onclick={() => onrun(false)}><Rocket /> {text}</button>
  {#if builds}
    <button bind:this={button} type="button" class="btn btn-main rounded-l-none border-l-white/25 px-2" aria-label="{text} options" aria-expanded={open} popovertarget="{uid}-more"><ChevronDown /></button>
    <div bind:this={panel} id="{uid}-more" popover="auto" role="dialog" aria-label="{text} options" class="card fixed inset-auto m-0 w-75 max-w-[calc(100vw-1rem)] p-4 text-ink shadow-lg"
      ontoggle={(e) => { open = e.newState === 'open'; if (open) place(); else clear = false; }}>
      <label class="flex items-start justify-between gap-4">
        <span class="font-medium">Clear the build cache<span class="hint block font-normal">Builds everything again. Slower, but helps when a build keeps old files.</span></span>
        <input class="switch" type="checkbox" role="switch" bind:checked={clear} />
      </label>
      <button type="button" class="btn btn-main mt-4 w-full" onclick={() => { const c = clear; panel.hidePopover(); onrun(c); }}><Rocket /> {text}</button>
    </div>
  {/if}
</div>
