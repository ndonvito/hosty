<script lang="ts">
  import Copy from '@lucide/svelte/icons/copy';
  import Download from '@lucide/svelte/icons/download';
  import Eraser from '@lucide/svelte/icons/eraser';
  import Pause from '@lucide/svelte/icons/pause';
  import Play from '@lucide/svelte/icons/play';
  import { follow } from './api';
  import { clean, level, pretty, type Level } from './log';
  import { say } from './state.svelte';

  /** `live` logs carry timestamps and reconnect after the app restarts. */
  let { path, live = false, onend }: { path: string; live?: boolean; onend?: () => void } = $props();
  const MAX = 3000;
  let lines = $state.raw<string[]>([]);
  /** How many lines this connection has brought, also those no longer kept. */
  let total = $state(0);
  let filter = $state('');
  let stick = true;
  let box: HTMLDivElement;

  const saved = (key: string, usual: boolean) => (localStorage.getItem(key) ?? String(usual)) === 'true';
  let prettify = $state(saved('log-pretty', false));
  let color = $state(saved('log-color', true));
  $effect(() => {
    localStorage.setItem('log-pretty', String(prettify));
    localStorage.setItem('log-color', String(color));
  });

  // The same text again must not start the log again: pages read their data every few seconds.
  const at = $derived(path);

  $effect(() => {
    const from = at;
    let stop = () => {};
    let retry: ReturnType<typeof setTimeout>;
    let pending: string[] = [];
    let frame = 0;
    // Old lines stay until there are new ones, so nothing flashes.
    let fresh = true;
    // Many lines can arrive at once; draw them together.
    const add = (s: string) => {
      pending.push(...s.split('\n'));
      frame ||= requestAnimationFrame(() => {
        total = (fresh ? 0 : total) + pending.length;
        lines = (fresh ? pending : lines.concat(pending)).slice(-MAX);
        fresh = false;
        pending = [];
        frame = 0;
      });
    };
    const connect = () => {
      stop = follow(from, () => { fresh = true; pending = []; }, add, () => {
        onend?.();
        if (live) retry = setTimeout(connect, 3000);
      });
    };
    connect();
    return () => {
      stop();
      clearTimeout(retry);
      cancelAnimationFrame(frame);
    };
  });

  const stamp = /^(\d{4}-\d\d-\d\dT[\d:.]+Z) ?(.*)$/;
  // A log begins again after a reconnect, so clearing remembers where it was:
  // the time of the last line, or the number of lines.
  let cleared = $state({ time: '', count: 0 });
  const kept = $derived.by(() => {
    if (live) return cleared.time ? lines.filter((l) => (stamp.exec(l)?.[1] ?? '') > cleared.time) : lines;
    return lines.slice(Math.max(0, cleared.count - (total - lines.length)));
  });
  function clear() {
    cleared = { time: live ? (lines.findLast((l) => stamp.test(l))?.match(stamp)?.[1] ?? '') : '', count: total };
    frozen = null;
  }

  /** What was on screen when it was paused. Lines keep arriving behind it. */
  let frozen = $state.raw<string[] | null>(null);
  const visible = $derived(frozen ?? kept);
  const shown = $derived(filter ? visible.filter((l) => l.toLowerCase().includes(filter.toLowerCase())) : visible);
  $effect(() => {
    void shown;
    void prettify;
    if (stick) box.scrollTop = box.scrollHeight;
  });

  const split = (s: string) => {
    const m = live ? stamp.exec(s) : null;
    const text = clean(m ? m[2] : s);
    return { time: m ? new Date(m[1]).toLocaleTimeString([], { hour12: false }) : '', text: prettify ? pretty(text) : text, level: level(text) };
  };
  const tone: Record<Level, string> = { error: 'text-bad', warn: 'text-warn', info: 'text-info', debug: 'text-dim', '': '' };

  /** The lines on screen as text, with their full time. */
  const whole = () => shown.map((s) => {
    const t = clean(s);
    if (!prettify) return t;
    const m = live ? stamp.exec(t) : null;
    return m ? `${m[1]} ${pretty(m[2])}` : pretty(t);
  }).join('\n') + '\n';
  async function copy() {
    try {
      await navigator.clipboard.writeText(whole());
      say('Copied');
    } catch {
      say('Your browser did not allow copying. Download the log instead.', true);
    }
  }
  function download() {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([whole()], { type: 'text/plain' }));
    a.download = `hosty-${new Date().toISOString().slice(0, 19).replaceAll(':', '-')}.log`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
</script>

<div>
  <div class="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-line bg-card px-3 py-2.5">
    <input class="input max-w-xs flex-1 basis-40" type="search" placeholder="Filter lines" aria-label="Filter log lines" bind:value={filter} />
    <label class="flex cursor-pointer items-center gap-2"><input class="switch mt-0" type="checkbox" role="switch" bind:checked={prettify} /> Prettify</label>
    <label class="flex cursor-pointer items-center gap-2"><input class="switch mt-0" type="checkbox" role="switch" bind:checked={color} /> Color</label>
    <div class="ml-auto flex flex-wrap gap-2">
      <button type="button" class="btn" onclick={() => { frozen = frozen ? null : kept; stick ||= !frozen; }}>
        {#if frozen}<Play /> Resume{:else}<Pause /> Pause{/if}
      </button>
      <button type="button" class="btn" disabled={!visible.length} onclick={clear}><Eraser /> Clear</button>
      <button type="button" class="btn" disabled={!shown.length} onclick={copy}><Copy /> Copy</button>
      <button type="button" class="btn" disabled={!shown.length} onclick={download}><Download /> Download</button>
    </div>
  </div>
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    bind:this={box}
    onscroll={() => (stick = box.scrollHeight - box.scrollTop - box.clientHeight < 40)}
    class="{live ? 'h-[min(32rem,60vh)]' : 'max-h-[min(32rem,60vh)]'} overflow-auto bg-sunk px-4 py-3 font-mono text-[0.8125rem] leading-relaxed"
    tabindex="0"
    role="log"
    aria-live="off"
    aria-label="Log output"
  >
    {#each shown as line, i (i)}
      {const l = $derived(split(line))}
      <div class="wrap-anywhere whitespace-pre-wrap {color ? tone[l.level] : ''} {l.text.startsWith('==>') ? 'mt-2 font-semibold' : ''}">
        {#if l.time}<span class="mr-2 text-dim select-none">{l.time}</span>{/if}{l.text}
      </div>
    {:else}
      <p class="text-dim">{filter && visible.length ? 'No line matches.' : 'Waiting for output.'}</p>
    {/each}
  </div>
  {#if frozen}<p class="border-t border-line px-4 py-2 text-xs text-warn" role="status">Paused. New lines appear when you resume.</p>{/if}
</div>
