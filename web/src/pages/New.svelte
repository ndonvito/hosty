<script lang="ts">
  import { api, get, type GitSource, type Overview, type Project, type Repo } from '../lib/api';
  import { parseEnv, repoName } from '../lib/format';
  import { attempt, go } from '../lib/state.svelte';

  let projects = $state<Project[]>([]);
  let sources = $state<GitSource[]>([]);
  let project = $state('');
  /** 'image', 'url', or the id of a GitHub connection. */
  let from = $state('url');
  let repos = $state<Repo[] | null>(null);
  let url = $state('');
  let token = $state('');
  let branches = $state<string[]>([]);
  let branch = $state('');
  let branchError = $state('');
  let loading = $state(false);
  let image = $state('');
  let name = $state('');
  let named = false;
  let root = $state('');
  let env = $state('');
  let busy = $state(false);

  const github = $derived(sources.filter((s) => s.kind === 'github_app'));
  const tokens = $derived(sources.filter((s) => s.kind === 'token'));
  const sourceId = $derived(from === 'url' ? token || null : from);

  attempt(async () => {
    const [o, s] = await Promise.all([get<Overview>('/overview'), get<GitSource[]>('/git')]);
    projects = o.projects;
    project = o.projects[0]?.id ?? '';
    sources = s;
    if (github[0]) choose(github[0].id);
  });
  function choose(f: string) {
    from = f;
    url = branch = branchError = '';
    branches = [];
    repos = null;
    if (f !== 'url' && f !== 'image')
      get<Repo[]>(`/git/${f}/repos`).then((r) => from === f && (repos = r), (e) => (branchError = e.message));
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
      const isImage = from === 'image';
      const r = await api<{ id: string }>('POST', '/apps', {
        project_id: project, name, env: parseEnv(env), root_dir: root,
        ...(isImage ? { image } : { repo_url: url, branch, source_id: sourceId }),
      });
      go(`/apps/${r.id}`);
    });
    busy = false;
  }
</script>

<h1>New app</h1>
<form onsubmit={submit} class="mt-6 flex max-w-xl flex-col gap-6">
  <fieldset class="flex flex-col gap-2">
    <legend class="mb-2 font-medium">Where is the code?</legend>
    {#each github as g (g.id)}
      <label class="flex items-center gap-2.5"><input type="radio" name="from" checked={from === g.id} onchange={() => choose(g.id)} /> GitHub, {g.name}</label>
    {/each}
    <label class="flex items-center gap-2.5"><input type="radio" name="from" checked={from === 'url'} onchange={() => choose('url')} /> Git address</label>
    <label class="flex items-center gap-2.5"><input type="radio" name="from" checked={from === 'image'} onchange={() => choose('image')} /> Docker image</label>
    {#if !github.length}<p class="hint"><a class="link" href="/settings/git">Connect GitHub</a> to pick from your repositories and deploy on every push.</p>{/if}
  </fieldset>

  {#if from === 'image'}
    <div class="field">
      <label for="image">Image</label>
      <input class="input font-mono" id="image" required placeholder="ghcr.io/me/app:latest" autocapitalize="none" spellcheck="false" bind:value={image}
        onchange={() => suggest(image.split('/').pop()?.split(/[:@]/)[0] ?? '')} />
    </div>
  {:else}
    {#if from === 'url'}
      <div class="field">
        <label for="url">Repository address</label>
        <input class="input" id="url" type="url" required placeholder="https://gitlab.com/me/site" spellcheck="false" bind:value={url} onchange={loadBranches} />
      </div>
      {#if tokens.length}
        <div class="field">
          <label for="token">Access</label>
          <select class="input" id="token" bind:value={token} onchange={loadBranches}>
            <option value="">Public repository</option>
            {#each tokens as t (t.id)}<option value={t.id}>{t.name} ({t.host})</option>{/each}
          </select>
        </div>
      {/if}
    {:else}
      <div class="field">
        <label for="repo">Repository</label>
        <select class="input" id="repo" required bind:value={url} onchange={loadBranches} disabled={!repos}>
          <option value="">{repos ? 'Choose a repository' : 'Loading'}</option>
          {#each repos ?? [] as r (r.url)}<option value={r.url}>{r.name}{r.private ? ' (private)' : ''}</option>{/each}
        </select>
      </div>
    {/if}
    <div class="field">
      <label for="branch">Branch</label>
      <select class="input" id="branch" required bind:value={branch} disabled={!branches.length} aria-describedby="branch-note">
        {#each branches as b (b)}<option>{b}</option>{:else}<option value="">{loading ? 'Loading branches' : 'Choose a repository first'}</option>{/each}
      </select>
      <p id="branch-note" class="hint {branchError ? 'text-bad' : ''}" role="status">{branchError || 'Every push to this branch deploys.'}</p>
    </div>
  {/if}

  <div class="field">
    <label for="name">Name</label>
    <input class="input" id="name" required maxlength="60" autocomplete="off" bind:value={name} oninput={() => (named = true)} />
  </div>
  {#if projects.length > 1}
    <div class="field">
      <label for="project">Project</label>
      <select class="input" id="project" bind:value={project}>{#each projects as p (p.id)}<option value={p.id}>{p.name}</option>{/each}</select>
    </div>
  {/if}

  <details class="group">
    <summary class="font-medium">Advanced</summary>
    <div class="mt-4 flex flex-col gap-6">
      {#if from !== 'image'}
        <div class="field">
          <label for="root">Folder in the repository</label>
          <input class="input font-mono" id="root" placeholder="apps/web" autocapitalize="none" spellcheck="false" bind:value={root} />
          <p class="hint">Only needed when the app is not at the top of the repository.</p>
        </div>
      {/if}
      <div class="field">
        <label for="env">Variables</label>
        <textarea class="input py-2 font-mono text-sm" id="env" rows="6" placeholder={'DATABASE_URL=postgres://...\nAPI_KEY=...'} spellcheck="false" bind:value={env}></textarea>
        <p class="hint">Paste your .env file. Values are stored encrypted.</p>
      </div>
    </div>
  </details>
  <div><button class="btn btn-main" disabled={busy}>Deploy</button></div>
</form>
