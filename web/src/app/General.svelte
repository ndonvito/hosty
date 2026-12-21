<script lang="ts">
  import Cpu from '@lucide/svelte/icons/cpu';
  import MemoryStick from '@lucide/svelte/icons/memory-stick';
  import Network from '@lucide/svelte/icons/network';
  import Rocket from '@lucide/svelte/icons/rocket';
  import { get, type Detail, type Usage } from '../lib/api';
  import { deployment, reason } from '../lib/deployment';
  import { ago, repoName, size, took } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import { poll } from '../lib/state.svelte';
  import Stats, { type Stat } from '../lib/Stats.svelte';
  import Status from '../lib/Status.svelte';

  let { d, address }: { d: Detail; address?: string } = $props();
  let use = $state<Usage | null>(null);
  let cpu = $state<number>();
  let last: { at: number; usec: number } | undefined;
  $effect(() => {
    const load = () =>
      get<Usage | null>(`/apps/${d.app.id}/usage`).then((u) => {
        use = u;
        const at = performance.now();
        const usec = u?.cpu_usec ?? undefined;
        // A restarted container counts from zero again.
        if (usec !== undefined && last && usec >= last.usec) cpu = (usec - last.usec) / (at - last.at) / 10;
        else cpu = undefined;
        last = usec === undefined ? undefined : { at, usec };
      }, () => {});
    // CPU use is the difference between two readings, so take the second one soon.
    const soon = setTimeout(load, 1000);
    const stop = poll(load, 5000);
    return () => { clearTimeout(soon); stop(); };
  });

  const limit = $derived((d.app.mem_limit_mb ?? 0) * 1048576);
  const cores = $derived(d.app.cpu_limit ?? 1);
  const stats = $derived.by((): Stat[] => {
    const mem = use?.memory == null ? undefined : size(use.memory);
    const net = use?.network?.map((n) => size(n).join(' '));
    const x = d.deployments[0];
    return [
      { label: 'CPU', icon: Cpu, value: cpu?.toFixed(1) ?? '–', unit: '%', part: (cpu ?? 0) / 100 / cores, note: d.app.cpu_limit ? `limited to ${d.app.cpu_limit} cores` : 'of one core' },
      { label: 'Memory', icon: MemoryStick, value: mem?.[0] ?? '–', unit: mem?.[1], part: limit ? (use?.memory ?? 0) / limit : undefined, note: limit ? `of ${size(limit).join(' ')}` : 'no limit set' },
      { label: 'Network', icon: Network, value: net?.[0].split(' ')[0] ?? '–', unit: net?.[0].split(' ')[1], note: net ? `received, ${net[1]} sent` : 'received' },
      { label: 'Last deploy', icon: Rocket, value: x ? took(x) || '–' : '–', note: x ? ago(x.created_at) : 'never' },
    ];
  });
  const methods: Record<string, string> = { auto: 'Detected', dockerfile: 'Dockerfile', railpack: 'Railpack', static: 'Static site' };
  const facts = $derived(
    (d.app.source_kind === 'git'
      ? [['Repository', repoName(d.app.repo_url)], ['Branch', d.app.branch], ['Build', methods[d.app.build_type] ?? d.app.build_type]]
      : [['Image', d.app.image]]
    ).concat([
      ['Port', String(d.app.port ?? d.app.live_port ?? 'Detected')],
      ['Health check', d.app.health_path || 'Accepts connections'],
      ['Domain', address ?? 'None'],
      ['Name inside the project', d.app.slug],
      ['Volumes', String(d.volumes.length)],
      ['Created', new Date(d.created_at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })],
    ]),
  );
</script>

<Stats {stats} />

<Frame title="Configuration">
  <dl class="grid gap-x-6 gap-y-5 sm:grid-cols-2 lg:grid-cols-3">
    {#each facts as [k, v] (k)}
      <div class="min-w-0"><dt class="caps">{k}</dt><dd class="mt-1 font-mono text-[0.8125rem] wrap-anywhere">{v}</dd></div>
    {/each}
  </dl>
</Frame>

<Frame title="Activity" flush>
  {#snippet actions()}<a class="link text-xs text-dim" href="/apps/{d.app.id}/deployments">All deployments</a>{/snippet}
  <ul class="rows">
    {#each d.deployments.slice(0, 5) as x (x.id)}
      <li class="flex items-center gap-3 px-4 py-3">
        <span class="tile"><Rocket /></span>
        <div class="min-w-0 flex-1">
          <p class="truncate font-medium">{x.commit_msg || reason(x)}</p>
          <p class="truncate text-xs {x.error ? 'text-bad' : 'text-dim'}">{x.error || ago(x.created_at)}</p>
        </div>
        <Status {...deployment(x)} />
      </li>
    {:else}<li class="px-4 py-3 text-dim">No deployments yet.</li>{/each}
  </ul>
</Frame>
