<script lang="ts">
  import Eye from '@lucide/svelte/icons/eye';
  import Network from '@lucide/svelte/icons/network';
  import Timer from '@lucide/svelte/icons/timer';
  import Users from '@lucide/svelte/icons/users-round';
  import { get, type Named, type Report } from './api';
  import Chart from './Chart.svelte';
  import Choice from './Choice.svelte';
  import { reason } from './deployment';
  import { size } from './format';
  import Frame from './Frame.svelte';
  import Ranked from './Ranked.svelte';
  import { poll } from './state.svelte';
  import Stats, { type Stat } from './Stats.svelte';

  /** Analytics of one app, or of all. */
  let { path }: { path: string } = $props();
  let days = $state(7);
  let r = $state.raw<Report>();
  $effect(() => {
    const p = `${path}?days=${days}`;
    return poll(() => get<Report>(p).then((x) => (r = x), () => {}), 60000);
  });
  let show = $state<'visitors' | 'views'>('visitors');
  const n = (x: number) => x.toLocaleString();
  const ms = (x: number | null) => (x === null ? '–' : x >= 1000 ? `${(x / 1000).toFixed(1)} s` : `${x} ms`);
  const against = (x: number, before: number) =>
    !before ? 'no earlier numbers' : `${x >= before ? '+' : '−'}${Math.abs(Math.round(((x - before) / before) * 100))} % against the ${days === 1 ? 'day' : `${days} days`} before`;
  const errors = $derived(r && r.total.requests ? (r.total.s5 / r.total.requests) * 100 : 0);
  const stats = $derived.by((): Stat[] => {
    if (!r) return [];
    const [v, u] = size(r.total.bytes);
    const [t, tu] = ms(r.latency.p50).split(' ');
    return [
      { label: 'Visitors', icon: Users, value: n(r.total.visitors), note: against(r.total.visitors, r.before.visitors) },
      { label: 'Page views', icon: Eye, value: n(r.total.views), note: against(r.total.views, r.before.views) },
      { label: 'Typical response', icon: Timer, value: t, unit: tu, note: `95 % within ${ms(r.latency.p95)}, 99 % within ${ms(r.latency.p99)}` },
      { label: 'Sent', icon: Network, value: v, unit: u, note: `${n(r.total.requests)} requests, ${n(r.total.bots)} by bots` },
    ];
  });
  // Charts end now, not at the end of the running hour or day.
  const line = $derived((r?.timeline ?? []).filter((s) => s.at * 1000 <= Date.now()));
  const country = (c: string) => { try { return new Intl.DisplayNames(['en'], { type: 'region' }).of(c) ?? c; } catch { return c; } };
  const list = (k: string) => r?.lists[k] ?? [];
  const status = $derived<Named[]>(r ? ([['Worked (2xx)', r.total.s2], ['Redirected (3xx)', r.total.s3], ['Not found or refused (4xx)', r.total.s4], ['Server error (5xx)', r.total.s5]] as const).map(([name, count]) => ({ name, count })) : []);
</script>

<div><Choice label="Period" options={[[1, 'Day'], [7, 'Week'], [30, 'Month'], [90, '3 months']]} bind:value={days} /></div>
{#if r}
  <Stats {stats} />
  <Frame title="Over time" main sub={r.deploys.length ? 'Dotted lines are deployments.' : ''}>
    {#snippet actions()}<Choice label="Show" options={[['visitors', 'Visitors'], ['views', 'Page views']]} bind:value={show} />{/snippet}
    <Chart label={show === 'visitors' ? 'Visitors' : 'Page views'} step={r.step} zero format={(x) => n(Math.round(x))} points={line.map((s) => [s.at, s[show]])}
      marks={r.deploys.map((x) => ({ at: x.at, text: x.message || reason(x) }))} />
  </Frame>
  <div class="grid gap-6 lg:grid-cols-2 lg:[&>:last-child:nth-child(odd)]:col-span-2">
    <Frame title="Pages"><Ranked rows={list('page')} /></Frame>
    <Frame title="Where visitors come from"><Ranked rows={list('referrer')} empty="No links from other sites yet." /></Frame>
    <Frame title="Browsers"><Ranked rows={list('browser')} /></Frame>
    <Frame title="Devices"><Ranked rows={list('device')} /></Frame>
    <Frame title="Systems"><Ranked rows={list('system')} /></Frame>
    <Frame title="Answers" sub={`${errors.toFixed(errors < 1 ? 2 : 1)} % server errors`}><Ranked rows={status} /></Frame>
    <Frame title="Countries"><Ranked rows={list('country').map((c) => ({ ...c, name: country(c.name) }))} empty="Known only for domains behind Cloudflare's proxy." /></Frame>
    <Frame title="Slowest pages" sub="Average time to answer"><Ranked rows={list('slow')} value={(x) => ms(x.ms ?? 0)} size={(x) => x.ms ?? 0} /></Frame>
    <Frame title="Pages with errors"><Ranked rows={list('error')} empty="None." /></Frame>
  </div>
  <p class="hint">Counted by the server without cookies or scripts. Pages that load without a request to the server, such as steps inside a single-page app, are not seen.</p>
{/if}
