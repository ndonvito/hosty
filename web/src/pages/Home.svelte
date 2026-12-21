<script lang="ts">
  import { api, get, type AppSummary, type Overview } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import { ago, repoName } from '../lib/format';
  import { attempt, can, poll } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let data = $state<Overview>();
  const load = () => attempt(async () => (data = await get<Overview>('/overview')));
  $effect(() => poll(load, 4000));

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
  function status(a: AppSummary): { kind: 'good' | 'warn' | 'bad' | 'dim'; text: string } {
    const s = a.latest?.status;
    if (s === 'running' || s === 'queued') return { kind: 'warn', text: 'Deploying' };
    if (a.desired === 'stopped' && a.deployed) return { kind: 'dim', text: 'Stopped' };
    if (a.up) return { kind: 'good', text: s === 'failed' ? 'Running, last deploy failed' : 'Running' };
    if (s === 'failed') return { kind: 'bad', text: 'Deploy failed' };
    return a.deployed ? { kind: 'bad', text: 'Down' } : { kind: 'dim', text: 'Not deployed' };
  }
</script>

<div class="flex flex-wrap items-center justify-between gap-3">
  <h1>Apps</h1>
  <div class="flex gap-2">
    {#if can.admin}<button class="btn" onclick={() => edit('', '')}>New project</button>{/if}
    {#if can.deploy}<a class="btn btn-main" href="/new">New app</a>{/if}
  </div>
</div>

{#if data}
  {#if data.apps.length === 0}
    <section class="card mt-6 p-8">
      <h2>Deploy your first app</h2>
      <p class="mt-1 max-w-prose text-dim">Choose a Git repository and a branch. Hosty builds it, gives it an address and deploys again on every push.</p>
      {#if can.deploy}<a class="btn btn-main mt-5" href="/new">New app</a>{/if}
    </section>
  {/if}
  {#each data.projects as p (p.id)}
    {const apps = $derived(data.apps.filter((a) => a.project_id === p.id))}
    {#if apps.length || data.projects.length > 1}
      <section class="mt-8" aria-labelledby="p-{p.id}">
        <div class="mb-2 flex items-center gap-3">
          <h2 id="p-{p.id}">{p.name}</h2>
          {#if can.admin}<button class="link text-sm text-dim" onclick={() => edit(p.id, p.name)}>Rename</button>{/if}
          {#if can.admin && !apps.length && data.projects.length > 1}
            <button class="link text-sm text-dim" onclick={() => attempt(async () => { await api('DELETE', `/projects/${p.id}`); await load(); })}>Delete</button>
          {/if}
        </div>
        {#if apps.length}
          <ul class="card rows">
            {#each apps as a (a.id)}
              {const s = $derived(status(a))}
              <li class="relative grid gap-x-4 gap-y-1 px-4 py-3.5 hover:bg-sunk sm:grid-cols-[1.3fr_1.6fr_auto] sm:items-center">
                <div class="min-w-0">
                  <a href="/apps/{a.id}" class="font-medium after:absolute after:inset-0">{a.name}</a>
                  <p class="truncate text-sm text-dim">{a.source_kind === 'git' ? `${repoName(a.repo_url)} (${a.branch})` : a.image}</p>
                </div>
                <p class="min-w-0 truncate">
                  {#if a.host}<a class="link relative z-1" href="{a.https ? 'https' : 'http'}://{a.host}" target="_blank" rel="noreferrer">{a.host}</a>{/if}
                </p>
                <div class="sm:text-right">
                  <Status {...s} />
                  <p class="text-sm text-dim">{a.latest ? ago(a.latest.created_at) : ''}</p>
                </div>
              </li>
            {/each}
          </ul>
        {:else}<p class="text-dim">No apps in this project.</p>{/if}
      </section>
    {/if}
  {/each}
{/if}

<Dialog bind:this={dialog} title={editing ? 'Rename project' : 'New project'} action="Save" onsubmit={save}>
  <div class="field">
    <label for="project">Name</label>
    <input class="input" id="project" required maxlength="60" autocomplete="off" bind:value={name} />
    <p class="hint">Apps in the same project can reach each other by name.</p>
  </div>
</Dialog>
