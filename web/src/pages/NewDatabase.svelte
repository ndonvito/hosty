<script lang="ts">
  import Select from '../lib/Select.svelte';
  import { api, get, type Overview, type Project } from '../lib/api';
  import { engines } from '../lib/deployment';
  import Frame from '../lib/Frame.svelte';
  import NewTabs from '../lib/NewTabs.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, go } from '../lib/state.svelte';

  let { into }: { into: string } = $props();
  let projects = $state<Project[]>([]);
  let project = $state('');
  let all = $state<{ id: string; versions: string[] }[]>([]);
  let engine = $state('postgres');
  let version = $state('');
  let name = $state('');
  let busy = $state(false);
  // Measured with an empty database.
  const about: Record<string, string> = { postgres: 'The usual choice. About 40 MB of memory.', mysql: 'About 270 MB of memory.', mariadb: 'Works like MySQL. About 120 MB of memory.', mongodb: 'Documents. About 170 MB of memory.', redis: 'Cache and queues. About 7 MB of memory.' };
  attempt(async () => {
    const [o, e] = await Promise.all([get<Overview>('/overview'), get<typeof all>('/engines')]);
    projects = o.projects;
    project = (o.projects.find((p) => p.id === into) ?? o.projects[0])?.id ?? '';
    all = e;
    version = e[0].versions[0];
  });
  const versions = $derived(all.find((e) => e.id === engine)?.versions ?? []);
</script>

<Page title="New database" sub="Apps in the same project can reach it. Nobody else can." crumbs={[{ name: 'Dashboard', href: '/' }]}>
  <NewTabs {into} />
  <form class="flex max-w-3xl flex-col gap-6" onsubmit={async (e) => { e.preventDefault(); busy = true; await attempt(async () => go(`/databases/${(await api<{ id: string }>('POST', '/databases', { project_id: project, name: name || engines[engine], engine, version })).id}`)); busy = false; }}>
    <Frame title="Type" main>
      <fieldset class="grid gap-3 sm:grid-cols-2"><legend class="sr-only">Type</legend>
        {#each all as e (e.id)}<label class="choice"><input type="radio" value={e.id} bind:group={engine} onchange={() => (version = e.versions[0])} /><span>{engines[e.id]}<span class="hint">{about[e.id]}</span></span></label>{/each}
      </fieldset>
    </Frame>
    <Frame title="Database" main>
      <div class="grid gap-5 sm:grid-cols-2">
        <div class="field"><label for="name">Name</label><input class="input" id="name" maxlength="60" autocomplete="off" placeholder={engines[engine]} bind:value={name} /></div>
        <div class="field"><label for="version">Version</label><Select id="version" options={versions.map((v) => ({ value: v, label: v }))} bind:value={version} /></div>
        {#if projects.length > 1}<div class="field"><label for="project">Project</label><Select id="project" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={project} /></div>{/if}
      </div>
      <div class="mt-5"><button class="btn btn-main" disabled={busy || !all.length}>Create database</button></div>
    </Frame>
  </form>
</Page>
