<script lang="ts">
  import { tick } from 'svelte';
  import Frame from './Frame.svelte';
  import '@xterm/xterm/css/xterm.css';
  import type { Terminal } from '@xterm/xterm';

  /** `path` is empty while there is nothing to open a shell in; `waiting` says why. */
  let { path, waiting = '' }: { path: string; waiting?: string } = $props();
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
    // The screen appears with `open`.
    await tick();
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
  // Gone or replaced container: the old session is over.
  $effect(() => {
    void path;
    return () => {
      stop();
      open = false;
    };
  });
</script>

{#snippet screen()}
  <div bind:this={box} class="h-[min(34rem,65vh)] overflow-hidden bg-[#16151a] p-4"></div>
{/snippet}

<Frame title="Shell" main flush sub={waiting || (open ? '' : 'Opens a shell inside the container. What you change there is lost with the next deployment, except in volumes.')} children={open ? screen : undefined}>
  {#snippet actions()}
    {#if path && (!open || ended)}<button class="btn btn-main" onclick={start}>{open ? 'Open again' : 'Open terminal'}</button>{/if}
  {/snippet}
</Frame>
