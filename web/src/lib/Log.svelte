<script lang="ts">
  import { follow } from './api';

  /** `live` logs carry timestamps and reconnect after the app restarts. */
  let { path, live = false, onend }: { path: string; live?: boolean; onend?: () => void } = $props();
  const MAX = 3000;
  let lines = $state.raw<string[]>([]);
  let filter = $state('');
  let stick = true;
  let box: HTMLDivElement;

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
  const shown = $derived(filter ? lines.filter((l) => l.toLowerCase().includes(filter.toLowerCase())) : lines);
  $effect(() => {
    void shown;
    if (stick) box.scrollTop = box.scrollHeight;
  });
  // eslint-disable-next-line no-control-regex
  const clean = (s: string) => s.replace(/\x1b\[[0-9;?]*[A-Za-z]/g, '');
  const split = (s: string) => {
    const m = live && /^(\d{4}-\d\d-\d\dT[\d:.]+Z) ?(.*)$/.exec(s);
    return m ? { time: new Date(m[1]).toLocaleTimeString([], { hour12: false }), text: clean(m[2]) } : { time: '', text: clean(s) };
  };
</script>

<div>
  {#if live}
    <div class="border-b border-line p-3"><input class="input max-w-sm" type="search" placeholder="Filter lines" aria-label="Filter log lines" bind:value={filter} /></div>
  {/if}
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
      <div class="wrap-anywhere whitespace-pre-wrap {l.text.startsWith('==>') ? 'mt-2 font-semibold' : ''}">
        {#if l.time}<span class="mr-2 text-dim select-none">{l.time}</span>{/if}{l.text}
      </div>
    {:else}
      <p class="text-dim">{filter ? 'No line matches.' : 'Waiting for output.'}</p>
    {/each}
  </div>
</div>
