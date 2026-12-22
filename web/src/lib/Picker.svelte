<script module lang="ts">
  export interface Option<T> { value: T; label: string }
</script>

<script lang="ts" generics="T extends string | number | null">
  /**
   * The list behind Select, Combobox and MultiSelect. Use one of those.
   * The list is a popover, so dialogs and cards do not cut it off.
   */
  import Check from '@lucide/svelte/icons/check';
  import ChevronsUpDown from '@lucide/svelte/icons/chevrons-up-down';
  import type { Component } from 'svelte';
  import type { HTMLButtonAttributes } from 'svelte/elements';

  let { options, chosen, onpick, multiple = false, search = false, id, label, placeholder = 'Choose', disabled = false, required = false, describedby, mono = false, icon: Icon, compact = false, extra }: {
    options: Option<T>[];
    chosen: T[];
    onpick: (value: T) => void;
    multiple?: boolean;
    search?: boolean;
    id?: string;
    /** For a picker without a visible label. */
    label?: string;
    placeholder?: string;
    disabled?: boolean;
    required?: boolean;
    describedby?: string;
    mono?: boolean;
    icon?: Component;
    /** Show only the icon. */
    compact?: boolean;
    /** More attributes for the button. */
    extra?: HTMLButtonAttributes;
  } = $props();
  const uid = $props.id();

  let button: HTMLButtonElement;
  let panel: HTMLDivElement;
  let field = $state<HTMLInputElement>();
  let open = $state(false);
  let query = $state('');
  let active = $state(0);
  let typed = '';
  let forget: ReturnType<typeof setTimeout>;

  const shown = $derived(query ? options.filter((o) => o.label.toLowerCase().includes(query.trim().toLowerCase())) : options);
  const picked = $derived(options.filter((o) => chosen.includes(o.value)));
  const text = $derived(picked.map((o) => o.label).join(', '));
  const current = $derived(open && shown[active] ? `${uid}-${active}` : undefined);

  function place() {
    const r = button.getBoundingClientRect();
    const below = innerHeight - r.bottom - 12;
    const up = below < 240 && r.top - 12 > below;
    const width = Math.min(Math.max(r.width, 224), innerWidth - 16);
    Object.assign(panel.style, {
      width: `${width}px`,
      left: `${Math.max(8, Math.min(r.left, innerWidth - width - 8))}px`,
      top: up ? 'auto' : `${r.bottom + 4}px`,
      bottom: up ? `${innerHeight - r.top + 4}px` : 'auto',
      maxHeight: `${Math.min(320, up ? r.top - 12 : below)}px`,
    });
  }
  function toggled(e: ToggleEvent) {
    open = e.newState === 'open';
    if (!open) return;
    query = '';
    active = Math.max(0, options.findIndex((o) => chosen.includes(o.value)));
    place();
    requestAnimationFrame(() => {
      field?.focus();
      show();
    });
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
  const show = () => document.getElementById(`${uid}-${active}`)?.scrollIntoView({ block: 'nearest' });
  function move(to: number) {
    active = Math.max(0, Math.min(shown.length - 1, to));
    requestAnimationFrame(show);
  }
  function close() {
    panel.hidePopover();
    button.focus();
  }
  function pick(o: Option<T>) {
    onpick(o.value);
    if (!multiple) close();
  }
  function keys(e: KeyboardEvent) {
    if (!open) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        panel.showPopover();
      }
      return;
    }
    const to: Record<string, number> = { ArrowDown: active + 1, ArrowUp: active - 1, PageDown: active + 8, PageUp: active - 8, ...(search ? {} : { Home: 0, End: shown.length - 1 }) };
    if (e.key in to) move(to[e.key]);
    else if (e.key === 'Enter' || (e.key === ' ' && !search)) {
      if (shown[active]) pick(shown[active]);
    } else if (e.key === 'Escape') close();
    else if (e.key === 'Tab') return void panel.hidePopover();
    else {
      if (!search && e.key.length === 1) {
        clearTimeout(forget);
        forget = setTimeout(() => (typed = ''), 600);
        typed += e.key.toLowerCase();
        const i = shown.findIndex((o) => o.label.toLowerCase().startsWith(typed));
        if (i >= 0) move(i);
      }
      return;
    }
    // Also keeps Escape from closing a dialog around the picker.
    e.preventDefault();
  }
</script>

<div class="relative min-w-0">
  <button
    {...extra}
    bind:this={button}
    type="button"
    {id}
    class={compact ? 'btn-icon' : `input flex cursor-pointer items-center justify-between gap-2 text-left disabled:cursor-not-allowed ${mono ? 'font-mono' : ''}`}
    popovertarget="{uid}-panel"
    role={search ? undefined : 'combobox'}
    aria-haspopup="listbox"
    aria-expanded={open}
    aria-controls={search ? undefined : `${uid}-list`}
    aria-activedescendant={search ? undefined : current}
    aria-label={label && `${label}: ${text || placeholder}`}
    aria-describedby={describedby}
    {disabled}
    onkeydown={keys}
    onkeyup={(e) => e.key === ' ' && open && e.preventDefault()}
  >
    {#if Icon}<Icon class="size-4 flex-none text-dim" />{/if}
    {#if !compact}
      <span class="truncate {Icon ? 'flex-1' : ''} {text ? '' : 'text-dim'}">{text || placeholder}</span>
      <ChevronsUpDown class="size-3.5 flex-none text-dim" />
    {/if}
  </button>
  {#if required}
    <!-- Lets the browser refuse an empty choice, as it does for a native list. -->
    <input class="pointer-events-none absolute bottom-0 left-1/2 size-px opacity-0" tabindex="-1" aria-hidden="true" autocomplete="off" required value={picked.length ? 'chosen' : ''} onfocus={() => button.focus()} />
  {/if}
  <div bind:this={panel} id="{uid}-panel" popover="auto" class="card fixed inset-auto m-0 flex-col overflow-hidden p-0 text-ink shadow-lg [&:popover-open]:flex" ontoggle={toggled}>
    {#if search}
      <input
        bind:this={field}
        class="w-full flex-none border-b border-line bg-transparent px-3 py-2 text-base outline-none sm:text-sm"
        type="text"
        role="combobox"
        aria-expanded={open}
        aria-controls="{uid}-list"
        aria-activedescendant={current}
        aria-label="Search {label ?? 'options'}"
        placeholder="Search"
        autocomplete="off"
        autocapitalize="none"
        spellcheck="false"
        bind:value={query}
        oninput={() => move(0)}
        onkeydown={keys}
      />
    {/if}
    <ul id="{uid}-list" role="listbox" aria-multiselectable={multiple} aria-label={label ?? 'Options'} class="min-h-0 overflow-y-auto p-1">
      {#each shown as o, i (o.value)}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <li
          id="{uid}-{i}"
          role="option"
          tabindex="-1"
          aria-selected={chosen.includes(o.value)}
          class="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 pointer-coarse:py-2.5 {i === active ? 'bg-on' : ''} {mono ? 'font-mono' : ''}"
          onpointermove={() => (active = i)}
          onmousedown={(e) => e.preventDefault()}
          onclick={() => pick(o)}
        >
          <Check class="size-3.5 flex-none text-main-text {chosen.includes(o.value) ? '' : 'invisible'}" />
          <span class="min-w-0 wrap-anywhere">{o.label}</span>
        </li>
      {:else}<li class="px-2 py-1.5 text-dim" role="presentation">Nothing matches.</li>{/each}
    </ul>
  </div>
</div>
