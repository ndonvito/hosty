<script lang="ts">
  import Combobox from '../lib/Combobox.svelte';
  import Select from '../lib/Select.svelte';
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import Layers from '@lucide/svelte/icons/layers';
  import Rocket from '@lucide/svelte/icons/rocket';
  import UserRound from '@lucide/svelte/icons/user-round';
  import Brand from '../lib/Brand.svelte';
  import { api, get, type GitSource, type Overview, type Project, type Repo } from '../lib/api';
  import { parseEnv, repoName } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import NewTabs from '../lib/NewTabs.svelte';
  import { attempt, can, go } from '../lib/state.svelte';

  /** The project to start with, if one was chosen. */
  let { into }: { into: string } = $props();
  let projects = $state<Project[]>([]);
  let sources = $state<GitSource[]>([]);
  let project = $state('');
  type Kind = 'github' | 'git' | 'docker' | 'compose';
  let kind = $state<Kind>('github');
  const kinds = $derived<{ id: Kind; name: string }[]>([{ id: 'github', name: 'GitHub' }, { id: 'git', name: 'Git' }, { id: 'docker', name: 'Docker' }, ...(can.admin ? [{ id: 'compose' as const, name: 'Compose' }] : [])]);
  /** The id of a GitHub connection. */
  let account = $state('');
  let ready = $state(false);
  let repos = $state<Repo[] | null>(null);
  let url = $state('');
  let token = $state('');
  let branches = $state<string[]>([]);
  let branch = $state('');
  let branchError = $state('');
  let loading = $state(false);
  let image = $state('');
  let compose = $state('');
  /** Whether the repository has its own Compose file. */
  let composed = $state(false);
  let name = $state('');
  let named = false;
  let root = $state('');
  let auto = $state(true);
  let watch = $state('');
  let env = $state('');
  let busy = $state(false);

  const github = $derived(sources.filter((s) => s.kind === 'github_app'));
  const tokens = $derived(sources.filter((s) => s.kind === 'token'));
  const sourceId = $derived(kind === 'git' ? token || null : account);

  attempt(async () => {
    const [o, s] = await Promise.all([get<Overview>('/overview'), get<GitSource[]>('/git')]);
    projects = o.projects;
    project = (o.projects.find((p) => p.id === into) ?? o.projects[0])?.id ?? '';
    sources = s;
    ready = true;
    if (github[0]) choose(github[0].id);
  });
  function clear() {
    ask++;
    loading = false;
    url = branch = branchError = '';
    branches = [];
  }
  function pick(k: Kind) {
    kind = k;
    clear();
  }
  function choose(id: string) {
    account = id;
    clear();
    repos = null;
    get<Repo[]>(`/git/${id}/repos`).then((r) => account === id && (repos = r), (e) => account === id && (branchError = e.message));
  }
  function suggest(n: string) {
    if (!named) name = n;
  }
  let ask = 0;
  async function loadBranches() {
    const mine = ++ask;
    branches = [];
    branch = branchError = '';
    if (!url) return;
    suggest(repoName(url).split('/').pop() ?? '');
    loading = true;
    try {
      const b = await api<string[]>('POST', '/git/branches', { url, source_id: sourceId });
      if (mine !== ask) return;
      branches = b;
      branch = b[0] ?? '';
      if (!b.length) branchError = 'This repository has no branches yet. Push a commit first.';
    } catch (e) {
      if (mine === ask) branchError = (e as Error).message;
    } finally {
      if (mine === ask) loading = false;
    }
  }
  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    await attempt(async () => {
      const r = await api<{ id: string }>('POST', '/apps', {
        project_id: project, name, env: parseEnv(env),
        ...(kind === 'docker' ? { image } : kind === 'compose' ? { compose } : { repo_url: url, branch, root_dir: root, source_id: sourceId, build_type: composed ? 'compose' : 'auto', auto_deploy: auto, watch_paths: auto ? watch : '' }),
      });
      go(`/apps/${r.id}/deployments`);
    });
    busy = false;
  }
</script>

{#snippet view()}{#if /^https?:\/\/[^/]+\/./.test(url)}<a class="link inline-flex items-center gap-1.5 text-[0.8125rem] text-dim [&>svg]:size-3.5" href={url} target="_blank" rel="noreferrer"><ExternalLink /> View repository</a>{/if}{/snippet}

<Page title="New app" sub="Choose the code and hosty does the rest." crumbs={[{ name: 'Dashboard', href: '/' }]}>
<NewTabs {into} />
<form onsubmit={submit} class="flex max-w-3xl flex-col gap-6">
  <Frame title="Source" main sub="Where is the code?">
  <div class="flex flex-col gap-5">
  <fieldset class="grid grid-cols-2 gap-2 {can.admin ? 'sm:grid-cols-4' : 'sm:grid-cols-3'}">
    <legend class="sr-only">Where is the code?</legend>
    {#each kinds as k (k.id)}
      <label class="flex min-h-11 cursor-pointer items-center justify-center gap-2 rounded-lg border border-edge px-3 font-medium text-dim hover:bg-sunk hover:text-ink has-checked:border-main has-checked:bg-main/6 has-checked:text-ink has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-main [&>svg]:size-4 [&>svg]:flex-none">
        <input class="sr-only" type="radio" name="from" checked={kind === k.id} onchange={() => pick(k.id)} />
        {#if k.id === 'compose'}<Layers />{:else}<Brand name={k.id} />{/if}{k.name}
      </label>
    {/each}
  </fieldset>

  {#if kind === 'docker'}
    <div class="field">
      <label for="image">Image</label>
      <input class="input font-mono" id="image" required placeholder="ghcr.io/me/app:latest" autocapitalize="none" spellcheck="false" bind:value={image}
        onchange={() => suggest(image.split('/').pop()?.split(/[:@]/)[0] ?? '')} />
    </div>
  {:else if kind === 'compose'}
    <div class="field">
      <label for="compose">Compose file</label>
      <textarea class="input py-2 font-mono text-sm" id="compose" rows="14" required placeholder={'services:\n  web:\n    image: ghcr.io/me/app\n    ports: ["3000"]'} spellcheck="false" bind:value={compose}></textarea>
      <p class="hint">The first service with a port gets the address. You can choose another one later.</p>
    </div>
  {:else if kind === 'github' && !github.length}
    <div class="note flex flex-wrap items-center justify-between gap-3">
      {#if ready}<p class="min-w-0 flex-1 basis-60">Connect GitHub to pick from your repositories and deploy on every push. For a public repository, its address under Git is enough.</p>
        {#if can.admin}<a class="btn flex-none" href="/settings/git">Connect GitHub</a>{/if}
      {:else}<p class="text-dim">Loading</p>{/if}
    </div>
  {:else}
    {#if kind === 'github'}
      {#if github.length > 1}
        <div class="field">
          <label for="account">Account</label>
          <Select id="account" icon={UserRound} options={github.map((g) => ({ value: g.id, label: g.name }))} bind:value={() => account, choose} />
        </div>
      {/if}
      <div class="field">
        <div class="flex flex-wrap items-baseline justify-between gap-x-4"><label class="font-medium" for="repo">Repository</label>{@render view()}</div>
        <Combobox id="repo" required disabled={!repos} placeholder={repos ? 'Choose a repository' : 'Loading'} options={(repos ?? []).map((r) => ({ value: r.url, label: r.private ? `${r.name} (private)` : r.name }))} bind:value={url} onchange={loadBranches} />
      </div>
    {:else}
      <div class="field">
        <div class="flex flex-wrap items-baseline justify-between gap-x-4"><label class="font-medium" for="url">Repository address</label>{@render view()}</div>
        <input class="input" id="url" type="url" required placeholder="https://gitlab.com/me/site" spellcheck="false" bind:value={url} onchange={loadBranches} />
        <p class="hint">GitLab, Bitbucket, Gitea or any other place that Git can reach.</p>
      </div>
      {#if tokens.length}
        <div class="field">
          <label for="token">Account</label>
          <Select id="token" options={[{ value: '', label: 'None, it is public' }, ...tokens.map((t) => ({ value: t.id, label: `${t.name} (${t.host})` }))]} bind:value={token} onchange={loadBranches} />
        </div>
      {/if}
    {/if}
    <div class="grid gap-5 sm:grid-cols-2">
      <div class="field">
        <label for="branch">Branch</label>
        <Combobox id="branch" required mono={!!branch} disabled={!branches.length} describedby={branchError ? 'branch-note' : undefined} placeholder={loading ? 'Loading branches' : 'Choose a repository first'} options={branches.map((b) => ({ value: b, label: b }))} bind:value={branch} />
      </div>
      <div class="field">
        <label for="root">Folder</label>
        <input class="input font-mono" id="root" placeholder="/" autocapitalize="none" spellcheck="false" aria-describedby="root-note" bind:value={root} />
      </div>
      <p id="branch-note" class="-mt-3 text-[0.8125rem] text-bad empty:hidden sm:col-span-2" role="status">{branchError}</p>
      <p id="root-note" class="hint -mt-3 sm:col-span-2">Change the folder only when the app is not at the top of the repository, for example to apps/web.</p>
    </div>
    <label class="flex items-start justify-between gap-4">
      <span class="font-medium">Deploy on every push<span class="hint block font-normal">{kind === 'github' ? 'Every push to this branch goes live.' : 'Needs a webhook in the repository. You find its address in the settings of the app, under Source.'}</span></span>
      <input class="switch" type="checkbox" role="switch" bind:checked={auto} />
    </label>
    {#if auto}
      <div class="field">
        <label for="watch">Only when these folders change</label>
        <textarea class="input py-2 font-mono text-sm" id="watch" rows="2" placeholder="apps/web" autocapitalize="none" spellcheck="false" bind:value={watch}></textarea>
        <p class="hint">One per line. Leave it empty to deploy on every change.</p>
      </div>
    {/if}
  {/if}
  </div>
  </Frame>

  <Frame title="App" main>
  <div class="flex flex-col gap-5">
  <div class="field">
    <label for="name">Name</label>
    <input class="input" id="name" required maxlength="60" autocomplete="off" bind:value={name} oninput={() => (named = true)} />
  </div>
  {#if projects.length > 1}
    <div class="field">
      <label for="project">Project</label>
      <Select id="project" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={project} />
    </div>
  {/if}

  <details class="group">
    <summary class="font-medium">Advanced</summary>
    <div class="mt-4 flex flex-col gap-6">
      {#if can.admin && (kind === 'github' || kind === 'git')}
        <label class="flex items-start gap-2.5"><input class="mt-0.5" type="checkbox" bind:checked={composed} /><span>Use the Compose file of this repository<span class="hint block">Starts every service in it, instead of building one app.</span></span></label>
      {/if}
      <div class="field">
        <label for="env">Variables</label>
        <textarea class="input py-2 font-mono text-sm" id="env" rows="6" placeholder={'DATABASE_URL=postgres://...\nAPI_KEY=...'} spellcheck="false" bind:value={env}></textarea>
        <p class="hint">Paste your .env file. Values are stored encrypted.</p>
      </div>
    </div>
  </details>
  <div><button class="btn btn-main" disabled={busy || (kind === 'github' && !github.length)}><Rocket /> Deploy</button></div>
  </div>
  </Frame>
</form>
</Page>
