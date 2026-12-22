<script lang="ts">
  import '@xterm/xterm/css/xterm.css';
  import type { Terminal } from '@xterm/xterm';

  let { path }: { path: string } = $props();
  let box: HTMLDivElement;
  let open = $state(false);
  let ended = $state(false);
  let stop = () => {};

  async function start() {
    stop();
    open = true;
    ended = false;
    let gone = false;
    stop = () => (gone = true);
    // Only loaded when someone opens a terminal.
    const [{ Terminal }, { FitAddon }] = await Promise.all([import('@xterm/xterm'), import('@xterm/addon-fit')]);
    if (gone) return;
    const css = getComputedStyle(document.documentElement);
    const t: Terminal = new Terminal({ fontFamily: css.getPropertyValue('--font-mono'), fontSize: 13, cursorBlink: true, theme: { background: '#16151a', foreground: '#ededf0' } });
    const fit = new FitAddon();
    t.loadAddon(fit);
    box.replaceChildren();
    t.open(box);
    fit.fit();
    const ws = new WebSocket(`wss://${location.host}/api${path}`);
    ws.binaryType = 'arraybuffer';
    const size = () => ws.readyState === 1 && ws.send(JSON.stringify({ columns: t.cols, rows: t.rows }));
    ws.onopen = () => { size(); t.focus(); };
    ws.onmessage = (e) => t.write(typeof e.data === 'string' ? e.data : new Uint8Array(e.data));
    ws.onclose = () => { t.write('\r\n\x1b[2mThe session has ended.\x1b[0m\r\n'); ended = true; };
    const text = new TextEncoder();
    t.onData((d) => ws.readyState === 1 && ws.send(text.encode(d)));
    t.onBinary((d) => ws.readyState === 1 && ws.send(Uint8Array.from(d, (c) => c.charCodeAt(0))));
    t.onResize(size);
    const watch = new ResizeObserver(() => fit.fit());
    watch.observe(box);
    stop = () => { ws.onclose = null; ws.close(); watch.disconnect(); t.dispose(); };
  }
  $effect(() => () => stop());
</script>

{#if !open || ended}
  <div class="flex flex-wrap items-center gap-3 {open ? 'mb-3' : ''}">
    <button class="btn btn-main" onclick={start}>{open ? 'Open again' : 'Open terminal'}</button>
    {#if !open}<p class="text-dim">Opens a shell inside the container. What you change there is lost with the next deployment, except in volumes.</p>{/if}
  </div>
{/if}
<div bind:this={box} class={open ? 'h-[min(34rem,65vh)] overflow-hidden rounded-lg bg-[#16151a] p-3' : ''}></div>
