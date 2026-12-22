<script lang="ts">
  import { get, type Sample } from './api';
  import Chart from './Chart.svelte';
  import Choice from './Choice.svelte';
  import { size } from './format';
  import Frame from './Frame.svelte';
  import { poll } from './state.svelte';

  /** CPU, memory and disk use of the server, an app or a database. */
  let { path, disk = false, memory, note = '' }: { path: string; disk?: boolean; memory?: number; note?: string } = $props();
  let hours = $state(24);
  let rows = $state.raw<Sample[]>();
  $effect(() => {
    const p = `${path}?hours=${hours}`;
    return poll(() => get<Sample[]>(p).then((r) => (rows = r), () => {}), 60000);
  });
  const step = $derived(Math.max(60, (hours * 3600) / 180));
  const text = (n: number) => size(n).join(' ');
  const percent = (n: number) => `${n.toFixed(n < 10 ? 1 : 0)} %`;
</script>

<Frame title="Use over time" main sub={note}>
  {#snippet actions()}<Choice label="Period" options={[[1, 'Hour'], [24, 'Day'], [168, 'Week']]} bind:value={hours} />{/snippet}
  {#if rows}
    <div class="grid gap-x-8 gap-y-6 lg:grid-cols-2">
      <div class="min-w-0"><Chart label="CPU, of one core" {step} format={percent} points={rows.map((r) => [r[0], r[1]])} /></div>
      <div class="min-w-0"><Chart label="Memory" {step} format={text} bytes max={memory} points={rows.map((r) => [r[0], r[2]])} /></div>
      {#if disk}<div class="min-w-0"><Chart label="Disk" {step} format={text} bytes points={rows.map((r) => [r[0], r[3]])} /></div>{/if}
    </div>
  {/if}
</Frame>
