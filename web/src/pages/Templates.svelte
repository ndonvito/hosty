<script lang="ts">
  import Select from '../lib/Select.svelte';
  import { api, get, type Overview, type Project } from '../lib/api';
  import { engines } from '../lib/deployment';
  import Dialog from '../lib/Dialog.svelte';
  import NewTabs from '../lib/NewTabs.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, go, say } from '../lib/state.svelte';

  let { into }: { into: string } = $props();
  interface Template { id: string; name: string; text: string; website: string; image: string; database: string; note: string }
  let all = $state<Template[]>([]);
  let projects = $state<Project[]>([]);
  let project = $state('');
  let query = $state('');
  attempt(async () => {
    const [o, t] = await Promise.all([get<Overview>('/overview'), get<Template[]>('/templates')]);
    projects = o.projects;
    project = (o.projects.find((p) => p.id === into) ?? o.projects[0])?.id ?? '';
    all = t;
  });
  const shown = $derived(all.filter((t) => (t.name + t.text).toLowerCase().includes(query.toLowerCase())));
  let install: Dialog;
  let chosen = $state<Template>();
  let name = $state('');
</script>

<Page title="Ready-made apps" sub="Installed with their database and storage in one step." crumbs={[{ name: 'Dashboard', href: '/' }]}>
  <NewTabs {into} />
  <input class="input max-w-sm" type="search" placeholder="Search" aria-label="Search ready-made apps" bind:value={query} />
  <ul class="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
    {#each shown as t (t.id)}
      <li class="card flex flex-col gap-3 p-4">
        <div class="flex-1"><h2>{t.name}</h2><p class="mt-0.5 text-[0.8125rem] text-dim">{t.text}</p></div>
        <div class="flex items-center justify-between gap-3"><a class="link text-[0.8125rem] text-dim" href={t.website} target="_blank" rel="noreferrer">Website</a><button class="btn" aria-label="Install {t.name}" onclick={() => { chosen = t; name = t.name; install.open(); }}>Install</button></div>
      </li>
    {:else}<li class="text-dim">{all.length ? 'Nothing matches.' : 'Loading'}</li>{/each}
  </ul>
</Page>

<Dialog bind:this={install} title="Install {chosen?.name}" action="Install" onsubmit={async () => {
  const r = await api<{ id: string }>('POST', `/templates/${chosen?.id}`, { project_id: project, name });
  say('Installing. The first start can take a few minutes.');
  go(`/apps/${r.id}`);
}}>
  {#if chosen?.note}<p class="note">{chosen.note}</p>{/if}
  {#if chosen?.database}<p class="text-dim">Comes with its own {engines[chosen.database]} database.</p>{/if}
  <div class="field"><label for="tn">Name</label><input class="input" id="tn" required maxlength="60" autocomplete="off" bind:value={name} /></div>
  {#if projects.length > 1}<div class="field"><label for="tp">Project</label><Select id="tp" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={project} /></div>{/if}
</Dialog>
