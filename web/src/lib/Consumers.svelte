<script lang="ts">
  import Down from '@lucide/svelte/icons/arrow-down';
  import { get, type Consumer, type Consumers } from './api';
  import { size } from './format';
  import Frame from './Frame.svelte';
  import { can, poll } from './state.svelte';

  /** `few` is how many rows are shown at first; 0 shows all. */
  let { few = 0 }: { few?: number } = $props();

  type Row = Omit<Consumer, 'kind'> & { kind: string; key: string; cpu?: number };
  let rows = $state<Row[]>([]);
  let rest = $state<{ cpu?: number; memory?: number }>({});
  let total = $state(0);
  $effect(() => {
    let last: Consumers | undefined;
    const key = (i: Consumer) => `${i.kind} ${i.id}`;
    const read = () =>
      get<Consumers>('/consumers').then((now) => {
        // Counters begin again when something restarts.
        const time = last && now.at > last.at ? (now.at - last.at) * now.cores : 0;
        const share = (a?: number | null, b?: number | null) => (time && a != null && b != null && b >= a ? Math.min(1, (b - a) / time) : undefined);
        const old = new Map(last?.items.map((i) => [key(i), i.cpu_usec]));
        rows = now.items
          .map((i) => ({ ...i, key: key(i), cpu: share(old.get(key(i)), i.cpu_usec) }))
          // Nothing is being built most of the time.
          .filter((i) => i.kind !== 'build' || i.memory > 8e6 || (i.cpu ?? 0) > 0.001);
        const sum = (f: (r: Row) => number) => rows.reduce((n, r) => n + f(r), 0);
        const all = share(last?.cpu_usec, now.cpu_usec);
        total = now.memory?.[1] ?? 0;
        rest = {
          cpu: all === undefined ? undefined : Math.max(0, all - sum((r) => r.cpu ?? 0)),
          memory: now.memory ? Math.max(0, now.memory[0] - sum((r) => r.memory)) : undefined,
        };
        last = now;
      }, () => {});
    // CPU use is the difference between two readings, so take the second one soon.
    const soon = setTimeout(read, 1500);
    const stop = poll(read, 5000);
    return () => { clearTimeout(soon); stop(); };
  });

  type Column = 'name' | 'cpu' | 'memory';
  const columns: [Column, string][] = [['name', 'Name'], ['cpu', 'CPU'], ['memory', 'Memory']];
  let by = $state<Column>('memory');
  let up = $state(false);
  let said = $state('');
  function sort(c: Column, label: string) {
    // The largest numbers are the interesting ones.
    up = by === c ? !up : c === 'name';
    by = c;
    said = `Sorted by ${label}, ${up ? 'ascending' : 'descending'}`;
  }
  const names = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });
  const sorted = $derived(
    rows.toSorted((a, b) => {
      const d = by === 'name' ? names.compare(title(a), title(b)) : by === 'cpu' ? (a.cpu ?? 0) - (b.cpu ?? 0) : a.memory - b.memory;
      return (up ? d : -d) || names.compare(a.key, b.key);
    }),
  );
  let all = $state(false);
  const shown = $derived(few && !all ? sorted.slice(0, few) : sorted);

  const programs: Record<string, [string, string]> = {
    hosty: ['hosty', 'Panel and proxy'], docker: ['Docker', 'Runs the containers'], fail2ban: ['fail2ban', 'Blocks attackers'], build: ['Build', 'Running now'],
  };
  const own = (r: Row) => (r.kind === 'service' || r.kind === 'build' ? programs[r.id] : undefined);
  const title = (r: Row) => own(r)?.[0] ?? r.name;
  const note = (r: Row) => own(r)?.[1] ?? (r.kind === 'container' ? 'Container' : `${r.kind === 'app' ? 'App' : 'Database'}${r.project ? ` in ${r.project}` : ''}`);
  const percent = (n?: number) => (n === undefined ? '–' : `${(n * 100).toFixed(1)} %`);
</script>

{#snippet amount(text: string, part: number)}
  <span class="block text-right">{text}</span>
  <span class="mt-1 block h-1 overflow-hidden rounded-full bg-on" aria-hidden="true"><span class="block h-full rounded-full bg-chart" style:width="{Math.min(1, part) * 100}%"></span></span>
{/snippet}
{#snippet line(name: string, about: string, href: string, cpu?: number, memory?: number)}
  <th scope="row" class="py-2 pr-2 pl-4 sm:pr-3 text-left font-normal">
    {#if href}<a {href} class="line-clamp-2 font-medium wrap-anywhere hover:underline" title={name}>{name}</a>{:else}<span class="line-clamp-2 font-medium wrap-anywhere" title={name}>{name}</span>{/if}
    <span class="line-clamp-2 text-xs text-dim" title={about}>{about}</span>
  </th>
  <td class="px-2 py-2 sm:px-3">{@render amount(percent(cpu), cpu ?? 0)}</td>
  <td class="py-2 pr-4 pl-2 sm:pl-3">{@render amount(memory === undefined ? '–' : size(memory).join(' '), total ? (memory ?? 0) / total : 0)}</td>
{/snippet}

{#if rows.length}
<Frame title="What uses the server" sub="Bars show the share of the whole server." flush>
  {#snippet actions()}{#if can.admin && few}<a class="btn" href="/settings">Restart a service</a>{/if}{/snippet}
  <table class="w-full table-fixed text-[0.8125rem] tabular-nums">
    <caption class="sr-only">What uses the server</caption>
    <colgroup><col /><col class="w-19 sm:w-44" /><col class="w-25 sm:w-48" /></colgroup>
    <thead class="border-b border-line text-xs text-dim">
      <tr>
        {#each columns as [c, label] (c)}
          <th scope="col" class="p-0 font-normal" aria-sort={by === c ? (up ? 'ascending' : 'descending') : undefined}>
            <button type="button" title="Sort by {label}" class="flex min-h-9 w-full items-center gap-1 -outline-offset-2 hover:text-ink {c === 'name' ? 'pr-3 pl-4' : 'justify-end px-2 sm:px-3'} {c === 'memory' ? 'pr-4' : ''} {by === c ? 'font-medium text-ink' : ''}" onclick={() => sort(c, label)}>
              {label}{#if by === c}<Down class="size-3 {up ? 'rotate-180' : ''}" aria-hidden="true" />{/if}
            </button>
          </th>
        {/each}
      </tr>
    </thead>
    <tbody class="rows">
      {#each shown as r (r.key)}
        <tr>{@render line(title(r), note(r), r.kind === 'app' ? `/apps/${r.id}` : r.kind === 'database' ? `/databases/${r.id}` : '', r.cpu, r.memory)}</tr>
      {/each}
      <tr>{@render line('Everything else', 'Mostly Linux', '', rest.cpu, rest.memory)}</tr>
    </tbody>
  </table>
  {#if few && sorted.length > few}
    <div class="border-t border-line p-2"><button class="btn w-full border-transparent shadow-none" aria-expanded={all} onclick={() => (all = !all)}>{all ? 'Show less' : `Show ${sorted.length - few} more`}</button></div>
  {/if}
  <p class="sr-only" role="status">{said}</p>
</Frame>
{/if}
