<script lang="ts">
  import Cpu from '@lucide/svelte/icons/cpu';
  import MemoryStick from '@lucide/svelte/icons/memory-stick';
  import Network from '@lucide/svelte/icons/network';
  import Rocket from '@lucide/svelte/icons/rocket';
  import { get, type Detail } from '../lib/api';
  import { deployment, reason } from '../lib/deployment';
  import { ago, repoName, size, took } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import { can, poll } from '../lib/state.svelte';
  import Stats, { type Stat } from '../lib/Stats.svelte';
  import Status from '../lib/Status.svelte';
  import { usage } from '../lib/usage.svelte';

  let { d, address }: { d: Detail; address?: string } = $props();
  const u = usage(() => `/apps/${d.app.id}/usage`);
  const use = $derived(u.now);
  const cpu = $derived(u.cpu);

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
  // Ready-made apps say how to sign in the first time.
  let note = $state('');
  $effect(() => {
    const image = d.app.source_kind === 'image' && d.app.image;
    if (image) get<{ image: string; note: string }[]>('/templates').then((t) => (note = t.find((x) => x.image === image)?.note ?? ''), () => {});
  });
  const methods: Record<string, string> = { auto: 'Detected', dockerfile: 'Dockerfile', railpack: 'Railpack', static: 'Static site', compose: 'Docker Compose' };
  const compose = $derived(d.app.source_kind === 'compose' || d.app.build_type === 'compose');
  interface Service { name: string; state: string; image: string; status: string }
  let services = $state<Service[]>([]);
  $effect(() => {
    if (compose && can.deploy) return poll(() => get<{ services: Service[] }>(`/apps/${d.app.id}/compose`).then((r) => (services = r.services), () => {}), 5000);
  });
  const facts = $derived(
    (d.app.source_kind === 'git'
      ? [['Repository', repoName(d.app.repo_url)], ['Branch', d.app.branch], ['Build', methods[d.app.build_type] ?? d.app.build_type]]
      : d.app.source_kind === 'compose' ? [['Source', 'Pasted Compose file']] : [['Image', d.app.image]]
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

{#if note}<Frame title="First steps"><p class="max-w-prose">{note}</p></Frame>{/if}

<Frame title="Configuration" main>
  <dl class="grid gap-x-6 gap-y-5 sm:grid-cols-2 lg:grid-cols-3">
    {#each facts as [k, v] (k)}
      <div class="min-w-0"><dt class="caps">{k}</dt><dd class="mt-1 font-mono text-[0.8125rem] wrap-anywhere">{v}</dd></div>
    {/each}
  </dl>
</Frame>

{#if services.length}
  <Frame title="Services" sub="The containers of this Compose file." flush>
    <ul class="rows">
      {#each services as x (x.name)}
        <li class="flex items-center justify-between gap-4 px-4 py-3">
          <div class="min-w-0"><p class="font-medium">{x.name}</p><p class="truncate text-xs text-dim">{x.image} · {x.status}</p></div>
          <Status kind={x.state === 'running' ? 'good' : 'dim'} text={x.state === 'running' ? 'Running' : x.state} />
        </li>
      {/each}
    </ul>
  </Frame>
{/if}
{#if d.previews.length}
  <Frame title="Previews" sub="One copy for each open pull request. They disappear when it is closed." flush>
    <ul class="rows">
      {#each d.previews as x (x.id)}<li class="flex items-center justify-between gap-4 px-4 py-3"><a class="link font-medium" href="/apps/{x.id}">{x.name}</a><span class="text-xs text-dim">Pull request {x.pr}</span></li>{/each}
    </ul>
  </Frame>
{/if}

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
