<script module lang="ts">
  import type { Component } from 'svelte';
  export interface Item {
    text: string; icon: Component;
    /** Opens in a new tab. */
    href?: string;
    run?: () => void;
    bad?: boolean;
  }
</script>

<script lang="ts">
  import Ellipsis from '@lucide/svelte/icons/ellipsis';

  /** Actions behind three dots. */
  let { label, items }: { label: string; items: Item[] } = $props();
  const uid = $props.id();
  let button = $state() as HTMLButtonElement;
  let panel = $state() as HTMLDivElement;
  let open = $state(false);
  /** Opened with the keyboard, so the focus moves into the menu. */
  let enter = false;

  const all = () => [...panel.querySelectorAll<HTMLElement>('[role=menuitem]')];
  function place() {
    const r = button.getBoundingClientRect();
    const up = innerHeight - r.bottom < panel.offsetHeight + 12 && r.top > panel.offsetHeight + 12;
    panel.style.left = `${Math.max(8, Math.min(r.right - panel.offsetWidth, innerWidth - panel.offsetWidth - 8))}px`;
    panel.style.top = `${up ? r.top - panel.offsetHeight - 4 : r.bottom + 4}px`;
  }
  function toggled(e: ToggleEvent) {
    open = e.newState === 'open';
    if (!open) return;
    place();
    if (enter) all()[0]?.focus();
    enter = false;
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
  function close() {
    button.focus();
    panel.hidePopover();
  }
  function keys(e: KeyboardEvent) {
    const list = all();
    const at = list.indexOf(document.activeElement as HTMLElement);
    if (e.key === 'Tab') return void panel.hidePopover();
    if (e.key === 'Escape') close();
    else if (e.key === 'ArrowDown') list[(at + 1) % list.length].focus();
    else if (e.key === 'ArrowUp') list[(at - 1 + list.length) % list.length].focus();
    else if (e.key === 'Home') list[0].focus();
    else if (e.key === 'End') list[list.length - 1].focus();
    else return;
    e.preventDefault();
  }
  function trigger(e: KeyboardEvent) {
    if (e.key === 'Enter' || e.key === ' ') enter = !open;
    else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (open) return all()[0]?.focus();
      enter = true;
      panel.showPopover();
    }
  }
  function choose(i: Item) {
    close();
    i.run?.();
  }
  const look = (i: Item) => `flex w-full items-center gap-2.5 rounded-md px-2.5 py-1.5 text-left outline-none focus:bg-on pointer-coarse:py-2.5 [&>svg]:size-4 [&>svg]:flex-none ${i.bad ? 'text-bad' : '[&>svg]:text-dim'}`;
</script>

{#if items.length}
  <!-- Above the link that covers a whole card. -->
  <button bind:this={button} type="button" class="btn-icon relative z-1" aria-label={label} title={label} aria-haspopup="menu" aria-expanded={open} popovertarget="{uid}-menu" onkeydown={trigger}><Ellipsis /></button>
  <div bind:this={panel} id="{uid}-menu" popover="auto" role="menu" tabindex="-1" aria-label={label} class="card fixed inset-auto m-0 min-w-44 p-1 text-ink shadow-lg" ontoggle={toggled} onkeydown={keys}>
    {#each items as i (i.text)}
      {#if i.href}<a role="menuitem" tabindex="-1" class={look(i)} href={i.href} target="_blank" rel="noreferrer" onpointermove={(e) => e.currentTarget.focus()} onclick={close}><i.icon /> {i.text}</a>
      {:else}<button type="button" role="menuitem" tabindex="-1" class={look(i)} onpointermove={(e) => e.currentTarget.focus()} onclick={() => choose(i)}><i.icon /> {i.text}</button>{/if}
    {/each}
  </div>
{/if}
