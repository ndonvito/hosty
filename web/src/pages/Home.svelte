<script lang="ts">
  import Box from '@lucide/svelte/icons/box';
  import Boxes from '@lucide/svelte/icons/boxes';
  import Clock from '@lucide/svelte/icons/clock';
  import Cpu from '@lucide/svelte/icons/cpu';
  import DatabaseIcon from '@lucide/svelte/icons/database';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import MemoryStick from '@lucide/svelte/icons/memory-stick';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Plus from '@lucide/svelte/icons/plus';
  import Trash from '@lucide/svelte/icons/trash-2';
  import { api, get, type Metrics, type Overview } from '../lib/api';
  import { databaseHealth, engines, health } from '../lib/deployment';
  import Dialog from '../lib/Dialog.svelte';
  import { ago, repoName, size, span } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, can, poll } from '../lib/state.svelte';
  import Stats, { type Stat } from '../lib/Stats.svelte';
  import Status from '../lib/Status.svelte';

  let data = $state<Overview>();
  const load = () => attempt(async () => (data = await get<Overview>('/overview')));
  $effect(() => poll(load, 4000));

  /** Previews are shown with the app they belong to. */
  const top = $derived(data?.apps.filter((a) => !a.parent_id) ?? []);
  let m = $state<Metrics>();
  let cpu = $state<number>();
  $effect(() => {
    if (!can.whole) return;
    let last: Metrics['cpu'] = null;
    const read = () =>
      get<Metrics>('/metrics').then((r) => {
        if (r.cpu && last && r.cpu[1] > last[1]) cpu = (r.cpu[0] - last[0]) / (r.cpu[1] - last[1]);
        last = r.cpu;
        m = r;
      }, () => {});
    // CPU use is the difference between two readings, so take the second one soon.
    const soon = setTimeout(read, 1000);
    const stop = poll(read, 5000);
    return () => { clearTimeout(soon); stop(); };
  });
  const stats = $derived.by((): Stat[] => {
    const pair = (label: string, icon: Stat['icon'], p?: [number, number] | null): Stat => {
      const [value, unit] = p ? size(p[0]) : ['–', undefined];
      return { label, icon, value, unit, part: p ? p[0] / p[1] : 0, note: p ? `of ${size(p[1]).join(' ')}` : 'not available' };
    };
    return [
      { label: 'CPU', icon: Cpu, value: cpu === undefined ? '–' : (cpu * 100).toFixed(1), unit: '%', part: cpu ?? 0, note: m ? `of ${m.cores} ${m.cores === 1 ? 'core' : 'cores'}` : '' },
      pair('Memory', MemoryStick, m?.memory),
      pair('Disk', HardDrive, m?.disk),
      { label: 'Uptime', icon: Clock, value: m?.uptime == null ? '–' : span(m.uptime), note: 'since the server started' },
    ];
  });

  let dialog: Dialog;
  let name = $state('');
  let editing = $state('');
  function edit(id: string, n: string) {
    editing = id;
    name = n;
    dialog.open();
  }
  async function save() {
    await (editing ? api('PUT', `/projects/${editing}`, { name }) : api('POST', '/projects', { name }));
    await load();
  }
  const count = (n: number, word: string) => `${n} ${word}${n === 1 ? '' : 's'}`;
</script>

<Page title="Dashboard" sub={data ? `${count(data.projects.length, 'project')} · ${count(top.length, 'app')} · ${count(data.databases.length, 'database')}` : ''}>
  {#snippet actions()}
    {#if can.admin}<button class="btn" onclick={() => edit('', '')}>New project</button>{/if}
    {#if can.create}<a class="btn btn-main" href="/new"><Plus /> New app</a>{/if}
  {/snippet}

  {#if can.whole}<Stats {stats} />{/if}
  {#if data}
    {#if data.apps.length === 0 && data.databases.length === 0}
      <Frame title="Deploy your first app">
        <p class="max-w-prose text-dim">Choose a Git repository and a branch. Hosty builds it, gives it an address and deploys again on every push.</p>
        {#if can.create}<div class="mt-4 flex flex-wrap gap-2"><a class="btn btn-main" href="/new"><Plus /> New app</a><a class="btn" href="/templates">Choose a ready-made app</a></div>{/if}
      </Frame>
    {/if}
    {#each data.projects as p (p.id)}
      {const apps = $derived(top.filter((a) => a.project_id === p.id))}
      {const databases = $derived(data.databases.filter((d) => d.project_id === p.id))}
      {#if apps.length || databases.length || data.projects.length > 1}
        <Frame title={p.name} sub={[count(apps.length, 'app'), databases.length && count(databases.length, 'database')].filter(Boolean).join(' · ')}>
          {#snippet actions()}
            {#if can.admin && !apps.length && !databases.length && data!.projects.length > 1}
              <button class="btn-icon" aria-label="Delete {p.name}" title="Delete project" onclick={() => attempt(async () => { await api('DELETE', `/projects/${p.id}`); await load(); })}><Trash /></button>
            {/if}
            {#if can.admin}<button class="btn-icon" aria-label="Rename {p.name}" title="Rename project" onclick={() => edit(p.id, p.name)}><Pencil /></button>{/if}
            {#if can.create}<a class="btn-icon" aria-label="New app in {p.name}" title="New app" href="/new/{p.id}"><Plus /></a>{/if}
          {/snippet}
          {#if apps.length || databases.length}
            <ul class="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
              {#each apps as a (a.id)}
                <li class="relative flex flex-col gap-4 rounded-xl border border-line p-4 shadow-xs hover:border-edge hover:bg-sunk/60">
                  <div class="flex items-start gap-3">
                    <span class="tile size-9 rounded-lg [&>svg]:size-4">{#if a.source_kind === 'compose'}<Boxes />{:else}<Box />{/if}</span>
                    <div class="min-w-0 flex-1">
                      <a href="/apps/{a.id}" class="block truncate font-medium after:absolute after:inset-0 after:rounded-xl">{a.name}</a>
                      <p class="truncate text-[0.8125rem] text-dim">{a.source_kind === 'git' ? `${repoName(a.repo_url)} (${a.branch})` : a.image || 'Compose file'}</p>
                    </div>
                  </div>
                  <p class="truncate text-[0.8125rem]">
                    {#if a.host}<a class="link relative z-1" href="{a.https ? 'https' : 'http'}://{a.host}" target="_blank" rel="noreferrer">{a.host}</a>{:else}<span class="text-dim">No domain</span>{/if}
                  </p>
                  <div class="mt-auto flex items-center justify-between gap-2">
                    <p class="truncate text-xs text-dim">{a.latest ? a.latest.status === 'failed' && a.up ? `Last deploy failed ${ago(a.latest.created_at)}` : ago(a.latest.created_at) : ''}</p>
                    <Status {...health(a, a.latest?.status)} />
                  </div>
                </li>
              {/each}
              {#each databases as x (x.id)}
                <li class="relative flex flex-col gap-4 rounded-xl border border-line p-4 shadow-xs hover:border-edge hover:bg-sunk/60">
                  <div class="flex items-start gap-3">
                    <span class="tile size-9 rounded-lg [&>svg]:size-4"><DatabaseIcon /></span>
                    <div class="min-w-0 flex-1">
                      <a href="/databases/{x.id}" class="block truncate font-medium after:absolute after:inset-0 after:rounded-xl">{x.name}</a>
                      <p class="truncate text-[0.8125rem] text-dim">{engines[x.engine] ?? x.engine} {x.version}</p>
                    </div>
                  </div>
                  <div class="mt-auto flex items-center justify-between gap-2"><p class="truncate text-xs text-dim">{x.public_port ? `Open on port ${x.public_port}` : 'Private'}</p><Status {...databaseHealth(x)} /></div>
                </li>
              {/each}
            </ul>
          {:else}<p class="text-dim">This project is empty.</p>{/if}
        </Frame>
      {/if}
    {/each}
  {/if}
</Page>

<Dialog bind:this={dialog} title={editing ? 'Rename project' : 'New project'} action="Save" onsubmit={save}>
  <div class="field">
    <label for="project">Name</label>
    <input class="input" id="project" required maxlength="60" autocomplete="off" bind:value={name} />
    <p class="hint">Apps in the same project can reach each other by name.</p>
  </div>
</Dialog>
