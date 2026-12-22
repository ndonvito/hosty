<script lang="ts">
  /** One value over time, drawn as a line. A break in the data stays a break. */
  let { label, points, format, step, max, marks = [], zero = false, bytes = false }: {
    label: string;
    points: [at: number, value: number][];
    format: (n: number) => string;
    /** Seconds between two points. */
    step: number;
    /** The top of the scale, when it is known. */
    max?: number;
    marks?: { at: number; text: string }[];
    /** Whether missing points mean zero instead of unknown. */
    zero?: boolean;
    /** Whether the values are sizes, whose round numbers are different. */
    bytes?: boolean;
  } = $props();
  const H = 150;
  let width = $state(600);
  let at = $state<number | null>(null);
  let table = $state(false);

  const from = $derived(points[0]?.[0] ?? 0);
  const to = $derived(Math.max(points.at(-1)?.[0] ?? 1, from + step));
  /** A round number at or above the highest value. */
  const top = $derived.by(() => {
    if (max) return max;
    const m = Math.max(...points.map((p) => p[1]), 0);
    // Half of it is on the axis too, so it has to be a round number as well.
    if (m <= 2) return 2;
    const base = bytes ? 1024 ** Math.floor(Math.log2(m) / 10) : 1;
    const unit = base * 10 ** Math.floor(Math.log10(m / base));
    return [1, 2, 4, 6, 8, 10].map((f) => f * unit).find((n) => n >= m) ?? m;
  });
  const x = (t: number) => ((t - from) / (to - from)) * width;
  const y = (v: number) => H - (Math.min(v, top) / top) * (H - 8);
  const runs = $derived.by(() => {
    const out: [number, number][][] = [];
    let last = -Infinity;
    for (const p of points) {
      if (!out.length || (!zero && p[0] - last > step * 2.5)) out.push([]);
      out.at(-1)!.push(p);
      last = p[0];
    }
    return out;
  });
  const line = (r: [number, number][]) => r.map((p, i) => `${i ? 'L' : 'M'}${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}`).join('');
  const area = (r: [number, number][]) => `${line(r)}L${x(r.at(-1)![0]).toFixed(1)},${H}L${x(r[0][0]).toFixed(1)},${H}Z`;
  const day = $derived(step >= 86400);
  const time = (t: number, full = false) =>
    new Date(t * 1000).toLocaleString([], day ? { day: 'numeric', month: 'short', timeZone: 'UTC' } : { ...(full || to - from > 90000 ? { day: 'numeric', month: 'short' } : {}), hour: '2-digit', minute: '2-digit' });
  /** A label always belongs to a point. */
  const ticks = $derived.by(() => {
    const n = Math.min(width < 420 ? 2 : 4, points.length - 1);
    return Array.from({ length: n + 1 }, (_, i) => points[Math.round((i * (points.length - 1)) / n)][0]);
  });

  function near(px: number) {
    const t = from + (px / width) * (to - from);
    let best = 0;
    points.forEach((p, i) => { if (Math.abs(p[0] - t) < Math.abs(points[best][0] - t)) best = i; });
    at = best;
  }
  function keys(e: KeyboardEvent) {
    const move = { ArrowLeft: -1, ArrowRight: 1 }[e.key];
    if (!move) return;
    e.preventDefault();
    at = Math.max(0, Math.min(points.length - 1, (at ?? (move > 0 ? -1 : points.length)) + move));
  }
  const p = $derived(at === null ? undefined : points[at]);
  const mark = $derived(p && marks.find((m) => Math.abs(m.at - p[0]) <= step / 2 + (zero ? step / 2 : 0)));
</script>

<div class="flex items-center justify-between gap-3">
  <h3 class="text-[0.8125rem] font-medium">{label}</h3>
  <button type="button" class="link text-xs text-dim" onclick={() => (table = !table)}>{table ? 'Show chart' : 'Show table'}</button>
</div>
{#if table}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="mt-2 h-48 overflow-auto" tabindex="0" role="region" aria-label="{label}, table">
    <table class="w-full text-[0.8125rem]"><thead class="sticky top-0 bg-card text-left text-dim"><tr><th class="py-1 font-normal" scope="col">Time</th><th class="py-1 text-right font-normal" scope="col">{label}</th></tr></thead>
      <tbody>{#each points.toReversed() as q (q[0])}<tr class="border-t border-line"><td class="py-1">{time(q[0], true)}</td><td class="py-1 text-right tabular-nums">{format(q[1])}</td></tr>{/each}</tbody></table>
  </div>
{:else if points.length < 2}
  <p class="grid h-48 place-items-center text-dim">Nothing recorded yet.</p>
{:else}
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div class="relative mt-2 touch-pan-y" bind:clientWidth={width} tabindex="0" role="application" aria-label="{label}. Use the arrow keys to read single values."
    onpointermove={(e) => near(e.clientX - e.currentTarget.getBoundingClientRect().left)} onpointerleave={() => (at = null)} onkeydown={keys} onblur={() => (at = null)}>
    <svg {width} height={H + 22} class="block overflow-visible" aria-hidden="true">
      {#each [0, 0.5, 1] as f (f)}
        <line x1="0" x2={width} y1={y(top * f)} y2={y(top * f)} stroke="var(--color-line)" />
        {#if f}<text x="0" y={y(top * f) + 12} class="fill-dim stroke-card text-[0.6875rem] tabular-nums" stroke-width="4" paint-order="stroke">{format(top * f)}</text>{/if}
      {/each}
      {#each marks.filter((m) => m.at >= from && m.at <= to) as m, i (i)}
        <line x1={x(m.at)} x2={x(m.at)} y1="4" y2={H} stroke="var(--color-dim)" stroke-dasharray="2 3" opacity="0.6" />
      {/each}
      {#each runs as r, i (i)}
        <path d={area(r)} fill="var(--color-chart)" opacity="0.1" />
        <path d={line(r)} fill="none" stroke="var(--color-chart)" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" />
      {/each}
      {#each ticks as t, i (i)}
        <text x={x(t)} y={H + 17} text-anchor={i === 0 ? 'start' : i === ticks.length - 1 ? 'end' : 'middle'} class="fill-dim text-[0.6875rem] tabular-nums">{time(t)}</text>
      {/each}
      {#if p}
        <line x1={x(p[0])} x2={x(p[0])} y1="0" y2={H} stroke="var(--color-dim)" />
        <circle cx={x(p[0])} cy={y(p[1])} r="4.5" fill="var(--color-chart)" stroke="var(--color-card)" stroke-width="2" />
      {/if}
    </svg>
    {#if p}
      <div role="status" class="card pointer-events-none absolute top-1 z-1 max-w-56 px-2.5 py-1.5 text-xs shadow-md" style={x(p[0]) > width / 2 ? `right:${width - x(p[0]) + 10}px` : `left:${x(p[0]) + 10}px`}>
        <p class="text-dim">{time(p[0], true)}</p>
        <p class="font-medium tabular-nums">{format(p[1])}</p>
        {#if mark}<p class="mt-1 truncate text-dim">Deployed: {mark.text}</p>{/if}
      </div>
    {/if}
  </div>
{/if}
