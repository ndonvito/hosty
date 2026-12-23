<script lang="ts">
  import { api, get } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import { ago } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, poll, shared } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  interface Last { state: string; message: string; from: string; to: string; at: number }
  interface Point { id: string; reason: string; version: string; at: number }
  interface Info { version: string; last: Last | null; points: Point[]; offer: string | null; beta: boolean }
  let s = $state<Info>();
  /** Hosty restarts during an upgrade, so failed requests are normal then. */
  let away = $state(false);
  async function load() {
    try {
      s = await get<Info>('/upgrade');
      if (s.version !== shared.version) location.reload();
      away = false;
    } catch {
      away = busy;
    }
  }
  $effect(() => poll(load, 3000));
  const busy = $derived(s?.last?.state === 'running');
  let asked = $state<{ latest: string; newer: boolean }>();
  /** Hosty looks once a day by itself. */
  const found = $derived(asked ?? (s?.offer ? { latest: s.offer, newer: true } : undefined));
  let checking = $state(false);
  async function look() {
    checking = true;
    await attempt(async () => (asked = await get('/upgrade/latest')));
    checking = false;
  }
  async function beta(on: boolean) {
    await attempt(async () => { await api('PUT', '/upgrade', { beta: on }); asked = undefined; }, on ? 'Beta versions are offered too' : 'Only finished versions are offered');
    await load();
    shared.upgrade = s?.offer ?? null;
  }
  let up: Dialog;
  let back: Dialog;
  let chosen = $state<Point>();
  let saving = $state(false);
  const looks: Record<string, ['good' | 'warn' | 'bad' | 'dim', string]> = { done: ['good', 'Worked'], failed: ['bad', 'Failed'], running: ['warn', 'Running'], restored: ['warn', 'Went back'], broken: ['bad', 'Needs help'] };
</script>

{#snippet check()}
  {#if found?.newer}<button class="btn btn-main" disabled={busy} onclick={() => up.open()}>Upgrade to {found.latest}</button>
  {:else}<button class="btn" disabled={checking || busy} onclick={look}>{checking ? 'Checking' : 'Check for upgrades'}</button>{/if}
{/snippet}
{#snippet last()}
  {const l = $derived(looks[s!.last!.state] ?? ['dim', s!.last!.state])}
  <p class="flex flex-wrap items-center gap-3"><Status kind={l[0]} text={l[1]} /> <span class="text-[0.8125rem] text-dim">{ago(s!.last!.at)}</span></p>
  <p class="mt-2 wrap-anywhere">{s!.last!.message}</p>
  {#if away}<p class="hint mt-2">Hosty is restarting. This page continues by itself.</p>{/if}
{/snippet}

<Page title="Upgrades" sub="Your sites stay online while hosty is upgraded.">
  <Frame main title="hosty {s?.version ?? shared.version}" sub={found ? (found.newer ? `Version ${found.latest} is available.` : 'This is the newest version.') : 'Hosty looks for new versions once a day, and never upgrades without asking.'} actions={check} children={s?.last ? last : undefined} />
  <Frame title="Beta versions" sub="Try new things before everybody else.">
    <label class="flex max-w-prose items-start gap-2.5"><input class="mt-1" type="checkbox" disabled={!s || busy} checked={s?.beta} onchange={(e) => beta(e.currentTarget.checked)} />
      <span>Also offer me beta versions<span class="hint block">They are still being tested and can have faults, so leave this off on servers that matter. Nothing is installed without asking. When you turn it off, a beta that is installed stays until the next finished version.</span></span></label>
  </Frame>
  <Frame title="Restore points" sub="Saved before every upgrade: the program, its database and its settings. The last few are kept." flush>
    {#snippet actions()}<button class="btn" disabled={saving || busy} onclick={async () => { saving = true; await attempt(async () => { await api('POST', '/upgrade/points'); await load(); }, 'Restore point saved'); saving = false; }}>Save one now</button>{/snippet}
    <ul class="rows">
      {#each s?.points ?? [] as p (p.id)}
        <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
          <div><p class="font-medium">Version {p.version}</p><p class="text-[0.8125rem] text-dim">{new Date(p.at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })} · {p.reason}</p></div>
          <button class="btn" disabled={busy} onclick={() => { chosen = p; back.open(); }}>Go back to this</button>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">None yet.</li>{/each}
    </ul>
  </Frame>
  <p class="hint max-w-prose">If this panel does not open after an upgrade, sign in to the server and run <span class="font-mono">sudo hosty restore</span>. A version that does not start goes back by itself.</p>
</Page>

<Dialog bind:this={up} title="Upgrade to {found?.latest}?" action="Upgrade" onsubmit={async () => { await api('POST', '/upgrade'); await load(); }}>
  <p>Hosty saves a restore point, installs the new version and checks that it works. If it does not, the old version comes back by itself.</p>
  <p>This panel is away for a few seconds.</p>
</Dialog>
<Dialog bind:this={back} bad title="Go back to version {chosen?.version}?" action="Go back" onsubmit={async () => { await api('POST', `/upgrade/restore/${chosen?.id}`); await load(); }}>
  <p>Hosty's settings return to {chosen && new Date(chosen.at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })}. Apps, domains and variables added or changed since then are forgotten.</p>
  <p>The data in volumes and databases stays as it is now.</p>
</Dialog>
