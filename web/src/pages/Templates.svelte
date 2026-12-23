<script lang="ts">
  import Info from '@lucide/svelte/icons/info';
  import Select from '../lib/Select.svelte';
  import { api, get, type Overview, type Project } from '../lib/api';
  import { engines } from '../lib/deployment';
  import Dialog from '../lib/Dialog.svelte';
  import Fit from '../lib/Fit.svelte';
  import NewTabs from '../lib/NewTabs.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, go, say } from '../lib/state.svelte';
  import TemplateInfo, { type Template } from '../lib/TemplateInfo.svelte';

  let { into }: { into: string } = $props();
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
  const shown = $derived(all.filter((t) => (!fitting || t.fits !== 'no') && (t.name + t.text + t.about).toLowerCase().includes(query.toLowerCase())));
  let fitting = $state(false);
  let info: TemplateInfo;
  let install: Dialog;
  let chosen = $state<Template>();
  let name = $state('');
  function start(t: Template) {
    chosen = t;
    name = t.name;
    install.open();
  }
</script>

<Page title="Templates" sub="Apps that are ready to install, with their database and storage." crumbs={[{ name: 'Dashboard', href: '/' }]}>
  <NewTabs {into} />
  <div class="flex flex-wrap items-center gap-x-5 gap-y-3">
    <input class="input max-w-sm" type="search" placeholder="Search" aria-label="Search templates" bind:value={query} />
    {#if all.some((t) => t.fits === 'no')}<label class="flex items-center gap-2.5"><input type="checkbox" bind:checked={fitting} /> Only what fits this server</label>{/if}
  </div>
  <ul class="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
    {#each shown as t (t.id)}
      <li class="card flex flex-col gap-4 p-4">
        <div class="flex-1">
          <div class="flex items-start justify-between gap-3"><h2 class="min-w-0 wrap-anywhere">{t.name}</h2><Fit {t} /></div>
          <p class="mt-0.5 text-[0.8125rem] text-dim">{t.text}</p>
        </div>
        <div class="flex items-center justify-end gap-2">
          <button class="btn-icon" aria-label="About {t.name}" title="About {t.name}" onclick={() => info.open(t)}><Info /></button>
          <button class="btn" aria-label="Install {t.name}" onclick={() => start(t)}>Install</button>
        </div>
      </li>
    {:else}<li class="text-dim">{all.length ? 'Nothing matches.' : 'Loading'}</li>{/each}
  </ul>
</Page>

<TemplateInfo bind:this={info} oninstall={start} />
<Dialog bind:this={install} title="Install {chosen?.name}" action="Install" onsubmit={async () => {
  const r = await api<{ id: string }>('POST', `/templates/${chosen?.id}`, { project_id: project, name });
  say('Installing. The first start can take a few minutes.');
  go(`/apps/${r.id}`);
}}>
  {#if chosen?.why}<p class="note {chosen.fits === 'no' ? 'text-bad' : 'text-warn'}">{chosen.why}</p>{/if}
  {#if chosen?.note}<p class="note">{chosen.note}</p>{/if}
  {#if chosen?.database}<p class="text-dim">Comes with its own {engines[chosen.database]} database.</p>{/if}
  <div class="field"><label for="tn">Name</label><input class="input" id="tn" required maxlength="60" autocomplete="off" bind:value={name} /></div>
  {#if projects.length > 1}<div class="field"><label for="tp">Project</label><Select id="tp" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={project} /></div>{/if}
</Dialog>
