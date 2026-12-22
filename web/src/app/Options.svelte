<script lang="ts">
  import Combobox from '../lib/Combobox.svelte';
  import Select from '../lib/Select.svelte';
  import { untrack } from 'svelte';
  import { api, get, type Detail, type GitSource } from '../lib/api';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import { attempt, can, go } from '../lib/state.svelte';

  let { d, load, part }: { d: Detail; load: () => Promise<void>; part: 'source' | 'resources' | 'protection' | 'advanced' } = $props();
  // The page refreshes in the background; keep what is being typed.
  let a = $state(untrack(() => ({ ...d.app })));
  const git = $derived(a.source_kind === 'git');
  const compose = $derived(a.source_kind === 'compose' || a.build_type === 'compose');
  let sources = $state<GitSource[]>([]);
  let branches = $state<string[]>([]);
  let hook = $state<{ url: string; secret: string }>();
  attempt(async () => (sources = await get('/git')));
  const viaApp = $derived(sources.some((s) => s.id === a.source_id && s.kind === 'github_app'));
  $effect(() => {
    if (!git || part !== 'source') return;
    api<string[]>('POST', '/git/branches', { url: untrack(() => a.repo_url), source_id: untrack(() => a.source_id) }).then((b) => (branches = b), () => {});
    get<{ url: string; secret: string }>(`/apps/${untrack(() => a.id)}/webhook`).then((h) => (hook = h), () => {});
  });
  let busy = $state(false);
  async function save(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    await attempt(async () => {
      const num = (v: unknown) => (v === '' || v === undefined ? null : v);
      await api('PATCH', `/apps/${a.id}`, { ...a, port: num(a.port), cpu_limit: num(a.cpu_limit), mem_limit_mb: num(a.mem_limit_mb) });
      await load();
    }, part === 'source' || part === 'resources' ? 'Saved. This applies with the next deployment.' : 'Saved');
    busy = false;
  }
  const methods = [['auto', 'Detect automatically'], ['dockerfile', 'Dockerfile'], ['railpack', 'Railpack'], ['static', 'Static site'], ['compose', 'Docker Compose']].map(([value, label]) => ({ value, label }));
  const strategies = [['auto', 'Choose automatically'], ['rolling', 'Keep the old one until the new one answers'], ['recreate', 'Stop the old one first']].map(([value, label]) => ({ value, label }));
  let remove: Dialog;
  let data = $state(false);
  let confirm = $state('');
</script>

<!-- A tab with one section has Save in its header; with several it is in the last one. -->
{#snippet submit()}<button class="btn btn-main" form="options" disabled={busy}>Save</button>{/snippet}

<form id="options" onsubmit={save} class="flex flex-col gap-6">
  {#if part === 'source'}
    <Frame title="Source" main save={!git && !compose ? submit : undefined}>
      <div class="grid gap-5 sm:grid-cols-2">
    {#if git}
      <div class="field sm:col-span-2"><label for="repo">Repository address</label><input class="input" id="repo" type="url" required bind:value={a.repo_url} /></div>
      <div class="field">
        <label for="source">Access</label>
        <Select id="source" options={[{ value: null, label: 'Public repository' }, ...sources.map((s) => ({ value: s.id, label: `${s.name} (${s.host})` }))]} bind:value={a.source_id} />
      </div>
      <div class="field">
        <label for="branch">Branch</label>
        <Combobox id="branch" required mono options={(branches.includes(a.branch) ? branches : [a.branch, ...branches]).map((b) => ({ value: b, label: b }))} bind:value={a.branch} />
      </div>
      <label class="flex items-center gap-2.5 sm:col-span-2"><input type="checkbox" bind:checked={a.auto_deploy} /> Deploy on every push to this branch</label>
      {#if a.auto_deploy && !viaApp && hook}
        <div class="note flex flex-col gap-2 sm:col-span-2">
          <p>To deploy on push, add this webhook in the repository's settings. Send push events as JSON.</p>
          <p class="flex flex-wrap items-center gap-2"><span class="font-mono text-sm wrap-anywhere">{hook.url}</span> <Copy value={hook.url} label="Copy address" /> <Copy value={hook.secret} label="Copy secret" /></p>
        </div>
      {/if}
      {#if a.auto_deploy}
        <div class="field sm:col-span-2">
          <label for="watch">Only when these folders change</label>
          <textarea class="input py-2 font-mono text-sm" id="watch" rows="2" placeholder="apps/web" bind:value={a.watch_paths}></textarea>
          <p class="hint">One per line. Leave empty to deploy on every change.</p>
        </div>
      {/if}
      {#if !compose && !a.parent_id}
        <label class="flex items-start gap-2.5 sm:col-span-2"><input class="mt-0.5" type="checkbox" bind:checked={a.previews} /><span>Preview every pull request<span class="hint block">Deploys a copy with this app's variables at its own address, and removes it when the pull request is closed. Up to 5 at a time, never for forks. {#if !viaApp}The webhook has to send pull request events too.{/if}</span></span></label>
      {/if}
    {:else if a.source_kind === 'compose'}
      <div class="field sm:col-span-2"><label for="compose">Compose file</label><textarea class="input py-2 font-mono text-sm" id="compose" rows="20" required disabled={!can.admin} spellcheck="false" bind:value={a.compose}></textarea><p class="hint">Only admins can change it, because a Compose file can reach the whole server. Hosty gives the site its address, so ports are not opened to the internet. To open one anyway, give the service the label hosty.publish: "true".</p></div>
    {:else}
      <div class="field"><label for="image">Image</label><input class="input font-mono" id="image" required bind:value={a.image} /></div>
    {/if}
      </div>
    </Frame>
    {#if git}
      <Frame title="Build" save={compose ? undefined : submit}>
        <div class="grid gap-5 sm:grid-cols-2">
      <div class="field">
        <label for="type">Method</label>
        <Select id="type" options={methods.filter((m) => m.value !== 'compose' || can.admin || a.build_type === 'compose')} bind:value={a.build_type} />
      </div>
      <div class="field"><label for="root">Folder in the repository</label><input class="input font-mono" id="root" placeholder="Top of the repository" bind:value={a.root_dir} /></div>
      {#if a.build_type === 'dockerfile' || a.build_type === 'auto'}
        <div class="field"><label for="df">Dockerfile</label><input class="input font-mono" id="df" required bind:value={a.dockerfile} /></div>
      {/if}
      {#if a.build_type !== 'dockerfile' && !compose}
        <div class="field"><label for="bc">Build command</label><input class="input font-mono" id="bc" placeholder="Detected" bind:value={a.build_cmd} /></div>
      {/if}
      {#if a.build_type === 'static'}
        <div class="field"><label for="sd">Folder with the finished site</label><input class="input font-mono" id="sd" placeholder={a.build_cmd ? 'dist' : 'Top of the repository'} bind:value={a.static_dir} /></div>
      {/if}
        </div>
      </Frame>
    {/if}
    {#if compose}
      <Frame title="Website" sub="Which service answers visitors." save={submit}>
        <div class="grid gap-5 sm:grid-cols-2">
          <div class="field"><label for="svc">Service</label><input class="input font-mono" id="svc" placeholder="Detected" autocapitalize="none" spellcheck="false" bind:value={a.service} /></div>
          <div class="field"><label for="cport">Port</label><input class="input" id="cport" type="number" min="1" max="65535" placeholder="Detected" bind:value={a.port} /></div>
        </div>
      </Frame>
    {/if}
  {:else if part === 'resources'}
    <Frame title="Run" main actions={submit}>
      <div class="flex flex-col gap-5">
    {#if !compose}<div class="field"><label for="sc">Start command</label><input class="input font-mono" id="sc" placeholder="Detected" bind:value={a.start_cmd} /></div>
    <div class="grid gap-5 sm:grid-cols-3">
      <div class="field"><label for="port">Port</label><input class="input" id="port" type="number" min="1" max="65535" placeholder="Detected" bind:value={a.port} /></div>
      <div class="field"><label for="mem">Memory limit (MB)</label><input class="input" id="mem" type="number" min="16" placeholder="None" bind:value={a.mem_limit_mb} /></div>
      <div class="field"><label for="cpu">CPU limit (cores)</label><input class="input" id="cpu" type="number" min="0.05" step="0.05" placeholder="None" bind:value={a.cpu_limit} /></div>
    </div>{/if}
    <div class="grid gap-5 sm:grid-cols-[2fr_1fr]">
      <div class="field"><label for="hp">Health check path</label><input class="input font-mono" id="hp" pattern="/.*" placeholder="/health" bind:value={a.health_path} /></div>
      <div class="field"><label for="ht">Start timeout (s)</label><input class="input" id="ht" type="number" min="5" max="900" required bind:value={a.health_timeout} /></div>
    </div>
    <p class="hint -mt-2">Without a path, the app counts as ready when it accepts connections.</p>
    {#if !compose}<div class="field">
      <label for="st">When a new version starts</label>
      <Select id="st" options={strategies} bind:value={a.strategy} />
    </div>{/if}
      </div>
    </Frame>
  {:else if part === 'protection'}
    <Frame title="Level" main actions={submit}>
    <fieldset class="grid gap-3 md:grid-cols-3">
      <legend class="sr-only">Level</legend>
      <label class="choice"><input type="radio" value="standard" bind:group={a.shield} /><span>Standard<span class="hint">Slows floods and form spam, bans scanners.</span></span></label>
      <label class="choice"><input type="radio" value="strict" bind:group={a.shield} /><span>Strict<span class="hint">Lower limits. Use it while someone is attacking the site.</span></span></label>
      <label class="choice"><input type="radio" value="off" bind:group={a.shield} /><span>Off<span class="hint">Only your block list applies.</span></span></label>
    </fieldset>
    </Frame>
  {:else}
    <Frame title="Name" main sub="How this app is labelled in the dashboard. Its address does not change." actions={submit}>
      <div class="field sm:max-w-md"><label for="name">Name</label><input class="input" id="name" required maxlength="60" bind:value={a.name} /></div>
    </Frame>
  {/if}
</form>

{#if part === 'advanced' && can.admin}
  <Frame title="Delete app" sub="Removes the app, its domains and its deployment history.">
    {#snippet actions()}<button class="btn btn-bad" onclick={() => { data = false; confirm = ''; remove.open(); }}>Delete app</button>{/snippet}
  </Frame>
{/if}
<Dialog bind:this={remove} bad title="Delete {d.app.name}?" action="Delete app"
  onsubmit={async () => { await api('DELETE', `/apps/${d.app.id}?delete_data=${data}`); go('/'); }}>
  {#if d.volumes.length}
    <label class="flex items-start gap-2.5"><input class="mt-1" type="checkbox" bind:checked={data} /><span>Also delete the data in {d.volumes.length === 1 ? 'its volume' : `its ${d.volumes.length} volumes`}<span class="hint block">This cannot be undone. Otherwise the volumes stay on the server.</span></span></label>
  {/if}
  <div class="field">
    <label for="confirm">Type <span class="font-mono">{d.app.slug}</span> to confirm</label>
    <input class="input font-mono" id="confirm" required pattern={d.app.slug} autocomplete="off" autocapitalize="none" bind:value={confirm} />
  </div>
</Dialog>
