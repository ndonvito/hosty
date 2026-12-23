<script lang="ts">
  import Select from '../lib/Select.svelte';
  import Cpu from '@lucide/svelte/icons/cpu';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import MemoryStick from '@lucide/svelte/icons/memory-stick';
  import Network from '@lucide/svelte/icons/network';
  import Play from '@lucide/svelte/icons/play';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import Square from '@lucide/svelte/icons/square';
  import Trash from '@lucide/svelte/icons/trash-2';
  import { ApiError, api, get, type Database } from '../lib/api';
  import Backups from '../lib/Backups.svelte';
  import Copy from '../lib/Copy.svelte';
  import { databaseHealth, engines } from '../lib/deployment';
  import Dialog from '../lib/Dialog.svelte';
  import { size } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import History from '../lib/History.svelte';
  import Log from '../lib/Log.svelte';
  import Menu from '../lib/Menu.svelte';
  import Page from '../lib/Page.svelte';
  import Remove from '../lib/Remove.svelte';
  import { attempt, can, go, poll, say, shared } from '../lib/state.svelte';
  import Stats, { type Stat } from '../lib/Stats.svelte';
  import Status from '../lib/Status.svelte';
  import Terminal from '../lib/Terminal.svelte';
  import { usage } from '../lib/usage.svelte';

  let { id, tab }: { id: string; tab: string } = $props();
  interface Detail { database: Database; up: boolean; project: string; apps: { id: string; name: string }[] }
  let d = $state<Detail>();
  let gone = $state(false);
  async function load() {
    try {
      d = await get<Detail>(`/databases/${id}`);
      shared.app = { name: d.database.name, project: d.project };
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) gone = true;
      else say((e as Error).message, true);
    }
  }
  $effect(() => {
    const stop = poll(load, 3000);
    return () => { stop(); shared.app = null; };
  });
  const titles: Record<string, [string, string]> = {
    connection: ['Connection', 'How apps reach this database.'],
    backups: ['Backups', 'Copies you can go back to.'],
    monitoring: ['Monitoring', ''],
    logs: ['Logs', 'What the database prints, live.'],
    terminal: ['Terminal', ''],
    settings: ['Settings', ''],
  };
  const act = (a: string, done: string) => attempt(async () => { await api('POST', `/databases/${id}/actions/${a}`); await load(); }, done);

  const u = usage(() => `/databases/${id}/usage`);
  const limit = $derived((d?.database.mem_limit_mb ?? 0) * 1048576);
  const stats = $derived.by((): Stat[] => {
    const mem = u.now?.memory == null ? undefined : size(u.now.memory);
    const disk = d?.database.disk_used == null ? undefined : size(d.database.disk_used);
    const warn = (d?.database.disk_warn_mb ?? 0) * 1048576;
    const net = u.now?.network?.map((n) => size(n).join(' '));
    return [
      { label: 'CPU', icon: Cpu, value: u.cpu?.toFixed(1) ?? '–', unit: '%', part: (u.cpu ?? 0) / 100 / (d?.database.cpu_limit ?? 1), note: d?.database.cpu_limit ? `limited to ${d.database.cpu_limit} cores` : 'of one core' },
      { label: 'Memory', icon: MemoryStick, value: mem?.[0] ?? '–', unit: mem?.[1], part: limit ? (u.now?.memory ?? 0) / limit : undefined, note: limit ? `of ${size(limit).join(' ')}` : 'no limit set' },
      { label: 'Network', icon: Network, value: net?.[0].split(' ')[0] ?? '–', unit: net?.[0].split(' ')[1], note: net ? `received, ${net[1]} sent` : 'received' },
      { label: 'Disk', icon: HardDrive, value: disk?.[0] ?? '–', unit: disk?.[1], part: warn && d?.database.disk_used != null ? d.database.disk_used / warn : undefined, note: !disk ? 'not measured yet' : warn ? `message at ${size(warn).join(' ')}` : 'measured every hour' },
    ];
  });

  interface Connection { url: string; outside: string | null; host: string; port: number; user: string; password: string }
  let c = $state<Connection>();
  let show = $state(false);
  const port = $derived(d?.database.public_port);
  $effect(() => {
    void port;
    if ((tab === 'connection' || tab === '') && can.deploy) get<Connection>(`/databases/${id}/connection`).then((r) => (c = r), () => {});
  });
  const hide = (s: string) => (show || !c ? s : s.replaceAll(c.password, '••••••••').replaceAll(encodeURIComponent(c.password), '••••••••'));

  let link = $state<Dialog>();
  let app = $state('');
  let variable = $state('DATABASE_URL');
  let name = $state('');
  let mem = $state<number | null>(null);
  let cores = $state<number | null>(null);
  let warn = $state<number | null>(null);
  let open = $state<number | null>(null);
  let filled = '';
  $effect(() => {
    if (!d || filled === tab) return;
    filled = tab;
    ({ name, mem_limit_mb: mem, cpu_limit: cores, disk_warn_mb: warn, public_port: open } = d.database);
  });
  let remove = $state<Remove>();
</script>

{#if gone}
  <Page title="This database does not exist"><p><a class="link" href="/">Go to the dashboard</a></p></Page>
{:else if d}
  {const x = $derived(d.database)}
  {const [title, sub] = $derived(titles[tab] ?? [x.name, `${engines[x.engine] ?? x.engine} ${x.version}`])}
  <Page {title} {sub} crumbs={[{ name: d.project, href: `/projects/${x.project_id}` }, ...(titles[tab] ? [{ name: x.name, href: `/databases/${id}` }] : [])]}>
    {#snippet bar()}
      <Status {...databaseHealth(x, d!.up)} />
      <div class="flex gap-2 sm:ml-auto">
        {#if can.deploy && x.state !== 'creating'}
          <button class="btn" onclick={() => act('restart', 'Restarting')}><RotateCw /> Restart</button>
          {#if x.desired === 'running'}<button class="btn" onclick={() => act('stop', 'Stopped')}><Square /> Stop</button>
          {:else}<button class="btn btn-main" onclick={() => act('start', 'Running again')}><Play /> Resume</button>{/if}
        {/if}
        {#if can.remove(x.project_id)}<Menu label="More actions" items={[{ text: 'Delete', icon: Trash, bad: true, run: () => remove?.open() }]} />{/if}
      </div>
    {/snippet}
    {#if x.error}<p class="note wrap-anywhere text-bad">{x.error}</p>{/if}
    {#if tab === 'backups'}<Backups main kind="database" target={id} />
    {:else if tab === 'monitoring'}<Stats {stats} /><History path="/databases/{id}/history" disk memory={limit || undefined} />
    {:else if tab === 'logs'}
      <Frame title="Output" main flush={!!x.container_id}>{#if x.container_id}{#key x.container_id}<Log path="/databases/{id}/logs" live />{/key}{:else}<p class="text-dim">Logs appear here when the database has started.</p>{/if}</Frame>
    {:else if tab === 'terminal'}
      {const up = $derived(!!x.container_id && d!.up)}
      {#key x.container_id}<Terminal path={up ? `/databases/${id}/terminal` : ''} waiting={up ? '' : 'Start the database first.'} />{/key}
    {:else if tab === 'settings'}
      {#snippet submit()}<button class="btn btn-main" form="db-settings">Save</button>{/snippet}
      <form class="flex flex-col gap-6" id="db-settings" onsubmit={(e) => { e.preventDefault(); attempt(async () => {
        await api('PATCH', `/databases/${id}`, { name, mem_limit_mb: mem || null, cpu_limit: cores || null, disk_warn_mb: warn || null, ...(can.admin ? { public_port: open || null } : {}) }); await load();
      }, 'Saved'); }}>
        <Frame title="General" main save={can.admin ? undefined : submit}>
          <div class="grid gap-5 sm:grid-cols-2">
            <div class="field"><label for="dn">Name</label><input class="input" id="dn" required maxlength="60" bind:value={name} /></div>
            <div class="field"><label for="dm">Memory limit (MB)</label><input class="input" id="dm" type="number" min="64" placeholder="None" bind:value={mem} /><p class="hint">Changing a limit restarts the database.</p></div>
            <div class="field"><label for="dc">CPU limit (cores)</label><input class="input" id="dc" type="number" min="0.05" step="0.05" placeholder="None" bind:value={cores} /></div>
            <div class="field"><label for="dw">Tell me when the disk use is above (MB)</label><input class="input" id="dw" type="number" min="1" placeholder="Never" bind:value={warn} /><p class="hint">Sends one message to your channels. The database is not stopped.</p></div>
          </div>
        </Frame>
        {#if can.admin}
          <Frame title="Access from outside" save={submit}>
            <div class="field sm:max-w-md"><label for="dp">Public port</label><input class="input" id="dp" type="number" min="1024" max="65535" placeholder="Closed" bind:value={open} />
              <p class="hint">Closed is safest: apps in the same project never need this. An open port can be reached by everyone, and the firewall of this server does not stop it. Only the password protects the data then.</p></div>
          </Frame>
        {/if}
      </form>
      {#if can.remove(x.project_id)}
        <Frame title="Delete database" sub="Apps that use it stop working.">
          {#snippet actions()}<button class="btn btn-bad" onclick={() => remove?.open()}>Delete database</button>{/snippet}
        </Frame>
      {/if}
    {:else}
      {#if tab !== 'connection'}<Stats {stats} />{/if}
      {#if can.deploy}
        {#snippet connect()}<button class="btn btn-main" onclick={() => { app = d!.apps[0].id; variable = x.engine === 'redis' ? 'REDIS_URL' : x.engine === 'mongodb' ? 'MONGODB_URI' : 'DATABASE_URL'; link?.open(); }}>Connect an app</button>{/snippet}
        {#snippet none()}<p class="text-dim">There is no app in this project yet. {#if can.create}<a class="link" href="/new/{x.project_id}">Create one</a>{/if}</p>{/snippet}
        <Frame title="Connect an app" sub="Adds the address of this database to the app's variables." actions={d.apps.length ? connect : undefined} children={d.apps.length ? undefined : none} />
        {#if c}
          <Frame title="Connection" main>
            {#snippet actions()}<button class="btn" aria-pressed={show} onclick={() => (show = !show)}>{show ? 'Hide password' : 'Show password'}</button>{/snippet}
            <dl class="flex flex-col gap-5">
              {#each [['Address for apps in the project', c.url], ...(c.outside ? [['Address from outside', c.outside]] : [])] as [k, v] (k)}
                <div><dt class="caps">{k}</dt><dd class="mt-1.5 flex flex-wrap items-center gap-3"><span class="font-mono text-[0.8125rem] wrap-anywhere">{hide(v)}</span><Copy value={v} /></dd></div>
              {/each}
              <div class="grid grid-cols-2 gap-5 sm:grid-cols-4">
                {#each [['Host', c.host], ['Port', String(c.port)], ['User', c.user], ['Password', hide(c.password)]] as [k, v] (k)}
                  <div class="min-w-0"><dt class="caps">{k}</dt><dd class="mt-1 font-mono text-[0.8125rem] wrap-anywhere">{v}</dd></div>
                {/each}
              </div>
            </dl>
          </Frame>
        {/if}
      {:else}<p class="text-dim">Your role does not show how to connect.</p>{/if}
    {/if}
  </Page>

  <Dialog bind:this={link} title="Connect an app" action="Connect" onsubmit={async () => {
    await api('POST', `/apps/${app}/link`, { database: id, name: variable });
    say('Added. The app uses it after its next deployment.');
    go(`/apps/${app}/variables`);
  }}>
    <div class="field"><label for="la">App</label><Select id="la" options={d.apps.map((a) => ({ value: a.id, label: a.name }))} bind:value={app} /></div>
    <div class="field"><label for="lv">Variable</label><input class="input font-mono" id="lv" required autocapitalize="none" spellcheck="false" autocomplete="off" bind:value={variable} /><p class="hint">The name under which the app looks for the address.</p></div>
  </Dialog>
  <Remove bind:this={remove} kind="database" {id} name={d.database.name} data ondone={() => go(`/projects/${d?.database.project_id}`)} />
{/if}
