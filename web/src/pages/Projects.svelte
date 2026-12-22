<script lang="ts">
  import FolderKanban from '@lucide/svelte/icons/folder-kanban';
  import Plus from '@lucide/svelte/icons/plus';
  import { api, get, type Overview, type Project } from '../lib/api';
  import Channels from '../lib/Channels.svelte';
  import { databaseHealth, health } from '../lib/deployment';
  import Dialog from '../lib/Dialog.svelte';
  import { count } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, can, go, poll, shared } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';
  import Things from '../lib/Things.svelte';

  /** All projects, or the one with this id. */
  let { id }: { id: string } = $props();
  let data = $state<Overview>();
  const load = () => attempt(async () => (shared.overview = data = await get<Overview>('/overview')));
  $effect(() => poll(load, 4000));
  const all = $derived(
    (data?.projects ?? []).map((p) => {
      const apps = data!.apps.filter((a) => a.project_id === p.id && !a.parent_id);
      const databases = data!.databases.filter((d) => d.project_id === p.id);
      const states = [...apps.map((a) => health(a, a.latest?.status)), ...databases.map((d) => databaseHealth(d))];
      const bad = states.filter((s) => s.kind === 'bad').length;
      const busy = states.filter((s) => s.kind === 'warn').length;
      const good = states.filter((s) => s.kind === 'good').length;
      const sum: [text: string, kind: 'good' | 'warn' | 'bad'][] = [];
      if (bad) sum.push([`${bad} with problems`, 'bad']);
      if (busy) sum.push([`${busy} starting`, 'warn']);
      if (good) sum.push([`${good} running`, 'good']);
      return { p, apps, databases, sum };
    }),
  );
  const one = $derived(all.find((x) => x.p.id === id));
  const holds = (x: (typeof all)[number]) => [count(x.apps.length, 'app'), count(x.databases.length, 'database')].join(' · ');

  let form: Dialog;
  let drop: Dialog;
  let chosen = $state<Project>();
  let name = $state('');
  function edit(p?: Project) {
    chosen = p;
    name = p?.name ?? '';
    form.open();
  }
</script>

{#if id && data && !one}
  <Page title="This project does not exist"><p><a class="link" href="/projects">Go to your projects</a></p></Page>
{:else if id && one}
  {const empty = $derived(!one.apps.length && !one.databases.length)}
  <Page title={one.p.name} sub={holds(one)} crumbs={[{ name: 'Projects', href: '/projects' }]}>
    {#snippet actions()}
      {#if can.admin}<button class="btn" onclick={() => edit(one.p)}>Rename</button>{/if}
      {#if can.create}<a class="btn" href="/new-database/{id}">New database</a><a class="btn btn-main" href="/new/{id}"><Plus /> New app</a>{/if}
    {/snippet}
    <Frame title="Apps and databases" main sub="They can reach each other by name." flush={!empty}>
      {#if empty}<p class="text-dim">This project is empty.</p>{:else}<Things apps={one.apps} databases={one.databases} />{/if}
    </Frame>
    {#if can.admin}
      {#key one.p.name}<Channels project={id} />{/key}
      {#if all.length > 1}
        <Frame title="Delete project" sub={empty ? 'Nothing else is deleted, because it is empty.' : 'Delete its apps and databases first.'}>
          {#snippet actions()}<button class="btn btn-bad" disabled={!empty} onclick={() => { chosen = one.p; drop.open(); }}>Delete project</button>{/snippet}
        </Frame>
      {/if}
    {/if}
  </Page>
{:else if !id}
  <Page title="Projects" sub="Apps and databases that belong together. They can reach each other, but not those of other projects.">
    {#snippet actions()}{#if can.admin}<button class="btn btn-main" onclick={() => edit()}><Plus /> New project</button>{/if}{/snippet}
    {#if data}
      <Frame title="All projects" main flush>
        <ul class="rows">
          {#each all as x (x.p.id)}
            <li class="relative flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3.5 hover:bg-sunk/60">
              <span class="tile size-9 rounded-lg [&>svg]:size-4"><FolderKanban /></span>
              <div class="min-w-0 flex-1 basis-40">
                <a href="/projects/{x.p.id}" class="block truncate font-medium after:absolute after:inset-0 focus-visible:outline-none focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-main">{x.p.name}</a>
                <p class="text-[0.8125rem] text-dim">{holds(x)}</p>
              </div>
              <div class="flex flex-wrap gap-1.5">{#each x.sum as [text, kind] (kind)}<Status {kind} {text} />{/each}</div>
            </li>
          {:else}<li class="px-4 py-3.5 text-dim">No projects yet.</li>{/each}
        </ul>
      </Frame>
    {/if}
  </Page>
{/if}

<Dialog bind:this={form} title={chosen ? 'Rename project' : 'New project'} action="Save" onsubmit={async () => {
  if (chosen) await api('PUT', `/projects/${chosen.id}`, { name });
  const made = chosen ? null : await api<{ id: string }>('POST', '/projects', { name });
  await load();
  if (made) go(`/projects/${made.id}`);
}}>
  <div class="field"><label for="project">Name</label><input class="input" id="project" required maxlength="60" autocomplete="off" bind:value={name} /></div>
</Dialog>
<Dialog bind:this={drop} bad title="Delete {chosen?.name}?" action="Delete project" onsubmit={async () => { await api('DELETE', `/projects/${chosen?.id}`); go('/projects'); }}>
  <p>This cannot be undone.</p>
</Dialog>
