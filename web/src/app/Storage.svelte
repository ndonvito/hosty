<script lang="ts">
  import { api, type Detail, type Volume } from '../lib/api';
  import Backups from '../lib/Backups.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import { attempt, can } from '../lib/state.svelte';

  let { d, load, apply }: { d: Detail; load: () => Promise<void>; apply: () => Promise<unknown> } = $props();
  let add: Dialog;
  let remove: Dialog;
  let path = $state('');
  let chosen = $state<Volume>();
  let changed = $state(false);
</script>

{#if changed && d.app.live_deployment}
  <div class="note flex flex-wrap items-center justify-between gap-3">
    <p>Restart the app to use the new volumes.</p>
    <button class="btn btn-main" onclick={() => attempt(async () => { await apply(); changed = false; })}>Restart now</button>
  </div>
{/if}
<Frame title="Volumes" main flush>
  {#snippet actions()}{#if can.deploy}<button class="btn" onclick={() => { path = ''; add.open(); }}>Add volume</button>{/if}{/snippet}
{#if d.volumes.length}
  <ul class="rows">
    {#each d.volumes as v (v.id)}
      <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
        <div class="min-w-0">
          <p class="font-mono font-medium wrap-anywhere">{v.mount_path}</p>
          <p class="text-sm text-dim wrap-anywhere">Docker volume {v.docker_name}</p>
        </div>
        {#if can.admin}<button class="btn" onclick={() => { chosen = v; remove.open(); }}>Detach</button>{/if}
      </li>
    {/each}
  </ul>
{:else}<p class="px-4 py-3.5 text-dim">No volumes. Add one if the app saves files or uses SQLite.</p>{/if}
</Frame>
  {#if d.volumes.length && d.app.strategy === 'auto'}
    <p class="hint">With a volume, the old version stops before the new one starts, so two copies never write to the same files. Expect a short pause during deployments.</p>
  {/if}
{#each d.volumes as v (v.id)}
  <Backups kind="volume" target={v.docker_name} title="Backups of {v.mount_path}" warning="The app stops for a moment. What is there now is backed up first, then replaced." />
{/each}

<Dialog bind:this={add} title="Add volume" action="Add volume" onsubmit={async () => { await api('POST', `/apps/${d.app.id}/volumes`, { mount_path: path }); changed = true; await load(); }}>
  <div class="field">
    <label for="mount">Folder inside the container</label>
    <input class="input font-mono" id="mount" required pattern="/.+" placeholder="/app/data" autocapitalize="none" autocomplete="off" spellcheck="false" bind:value={path} />
    <p class="hint">The full path where the app saves its files.</p>
  </div>
</Dialog>
<Dialog bind:this={remove} bad title="Detach {chosen?.mount_path}?" action="Detach volume" onsubmit={async () => { await api('DELETE', `/apps/${d.app.id}/volumes/${chosen?.id}`); changed = true; await load(); }}>
  <p>The app loses access to these files at its next start. The data stays on the server as the Docker volume <span class="font-mono wrap-anywhere">{chosen?.docker_name}</span>.</p>
</Dialog>
