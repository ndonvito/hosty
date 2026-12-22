<script lang="ts">
  import { api, get } from './api';
  import Dialog from './Dialog.svelte';
  import { count, span } from './format';
  import Frame from './Frame.svelte';
  import { attempt, poll, say } from './state.svelte';
  import Status from './Status.svelte';

  interface Info {
    services: { id: string; state: string; started: string }[];
    boot: string; uptime: number | null; keeps_apps: boolean;
    busy: { deployments: number; backups: number; restoring: boolean; upgrading: boolean };
  }
  const about: Record<string, [string, string]> = {
    server: ['Server', 'The whole machine, with everything on it'],
    hosty: ['hosty', 'This panel, the proxy in front of your sites, and deployments'],
    docker: ['Docker', 'Runs your apps and databases'],
    fail2ban: ['fail2ban', 'Blocks addresses that guess passwords'],
  };

  const full = (id: string) => (id === 'server' ? 'The server' : about[id][0]);
  let s = $state<Info>();
  /** What restarts now, and how it was before. */
  let waiting = $state<{ id: string; mark: string; since: number }>();
  let late = $state(false);
  /** Changes with every start of it. */
  const mark = (i: Info, id: string) => (id === 'server' ? i.boot : `${i.boot} ${i.services.find((x) => x.id === id)?.started}`);
  async function load() {
    try {
      const now = await get<Info>('/services');
      s = now;
      if (waiting && waiting.mark !== mark(now, waiting.id) && how(waiting.id) === 'active') {
        say(`${full(waiting.id)} is running again`);
        waiting = undefined;
      }
    } catch (e) {
      // It cannot answer while it restarts.
      if (!waiting && !s) say((e as Error).message, true);
    }
    late = !!waiting && Date.now() - waiting.since > 180_000;
  }
  $effect(() => poll(load, 3000));

  const how = (id: string) => (id === 'server' ? 'active' : (s?.services.find((x) => x.id === id)?.state ?? ''));
  const stopped = (id: string) => ['failed', 'inactive'].includes(how(id));
  const verb = (id: string) => (stopped(id) ? 'Start' : 'Restart');
  const rows = $derived(s ? ['server', ...s.services.map((x) => x.id)] : []);
  const looks: Record<string, ['good' | 'warn' | 'bad' | 'dim', string]> = { active: ['good', 'Running'], activating: ['warn', 'Starting'], deactivating: ['warn', 'Stopping'], reloading: ['warn', 'Reloading'], failed: ['bad', 'Failed'], inactive: ['dim', 'Stopped'] };
  function since(id: string): string {
    if (s?.uptime == null || how(id) !== 'active') return '';
    const started = id === 'server' ? 0 : Number(s.services.find((x) => x.id === id)?.started) / 1e6;
    return `for ${span(Math.max(0, s.uptime - started))}`;
  }

  let ask: Dialog;
  let chosen = $state('server');
  const name = $derived(about[chosen][0]);
  /** Work that would be cut off. */
  const lost = $derived(s && chosen !== 'fail2ban' ? [s.busy.deployments && count(s.busy.deployments, 'deployment'), s.busy.backups && count(s.busy.backups, 'backup')].filter(Boolean).join(' and ') : '');
  const wait = $derived(s?.busy.upgrading ? 'hosty is being upgraded. Wait until that is done.' : s?.busy.restoring ? 'A backup is being restored. Restarting is possible when that is done.' : '');

  async function restart() {
    const id = chosen;
    if (!s) return;
    waiting = { id, mark: mark(s, id), since: Date.now() };
    const sent = api('POST', `/services/${id}`);
    // The others answer when they are back, which can take a while.
    if (id === 'server' || id === 'hosty') await sent.catch((e) => { waiting = undefined; throw e; });
    else attempt(() => sent, `${about[id][0]} is running again`).then(() => { waiting = undefined; load(); });
  }
</script>

<Frame title="Services" sub="Restart one when something hangs, or after a system update." flush>
  <ul class="rows">
    {#each rows as id (id)}
      {const [kind, text] = $derived(waiting?.id === id ? (['warn', 'Restarting'] as const) : (looks[how(id)] ?? (['dim', how(id)] as const)))}
      <li class="flex items-center justify-between gap-4 px-4 py-3.5">
        <div class="min-w-0">
          <p class="flex flex-wrap items-center gap-x-2.5 gap-y-1"><span class="font-medium">{about[id][0]}</span> <Status {kind} {text} /> {#if waiting?.id !== id}<span class="text-xs text-dim">{since(id)}</span>{/if}</p>
          <p class="mt-0.5 text-[0.8125rem] text-dim">{about[id][1]}</p>
        </div>
        <button class="btn flex-none" disabled={!!waiting} aria-label="{verb(id)} {about[id][0]}" onclick={() => { chosen = id; ask.open(); }}>{verb(id)}</button>
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">Loading</li>{/each}
  </ul>
  {#if waiting}
    <p class="border-t border-line bg-sunk px-4 py-3" role="status">
      {#if late}{full(waiting.id)} is not back yet. This page keeps trying. If it stays away, open the console at your server's provider.
      {:else}{full(waiting.id)} is restarting. This page continues by itself.{/if}
    </p>
  {/if}
</Frame>

<Dialog bind:this={ask} bad={chosen !== 'fail2ban'} title="{verb(chosen)} {chosen === 'server' ? 'the server' : name}?" action="{verb(chosen)} {chosen === 'server' ? 'server' : name}" onsubmit={restart}>
  {#if wait && chosen !== 'fail2ban'}<p class="note">{wait}</p>{/if}
  {#if lost}<p class="note">{lost} running now will be cut off.</p>{/if}
  {#if chosen === 'server'}
    <p>All sites, databases and this panel are away until it is back, usually for a minute or two. They start again by themselves.</p>
  {:else if chosen === 'hosty'}
    <p>Your apps keep running. Requests wait for a moment while the proxy starts, and open WebSockets are closed.</p>
  {:else if chosen === 'docker'}
    {#if s?.keeps_apps || stopped('docker')}<p>Your apps and databases keep running. Deployments, logs and terminals do not work until Docker is back.</p>
    {:else}<p>Docker on this server stops its containers when it restarts, so all apps and databases are away for a moment.</p>{/if}
  {:else}
    <p>Your sites are not affected. SSH and the panel are without this protection for a few seconds, and blocked addresses stay blocked afterwards.</p>
  {/if}
</Dialog>
