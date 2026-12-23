<script lang="ts">
  import { untrack } from 'svelte';
  import { api, type Detail, type Volume } from '../lib/api';
  import Backups from '../lib/Backups.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import { size } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import { attempt, can } from '../lib/state.svelte';

  let { d, load, apply }: { d: Detail; load: () => Promise<void>; apply: () => Promise<unknown> } = $props();
  let add: Dialog;
  let remove: Dialog;
  let path = $state('');
  let chosen = $state<Volume>();
  let changed = $state(false);
  // Filled once: the page refreshes in the background.
  let warn = $state(untrack(() => d.app.disk_warn_mb));
</script>

{#if changed && d.app.live_deployment}
  <div class="note flex flex-wrap items-center justify-between gap-3">
    <p>The app gets its changed volumes when you apply them.</p>
    <button class="btn btn-main" onclick={() => attempt(async () => { await apply(); changed = false; })}>Apply now</button>
  </div>
{/if}
<Frame title="Disk use" sub="Volumes and files that the app writes, measured every hour. Images are not counted.">
  <p class="text-2xl font-semibold tracking-[-0.02em] tabular-nums">{d.app.disk_used == null ? '–' : size(d.app.disk_used).join(' ')}</p>
  {#if d.app.disk_used == null}<p class="mt-1 text-xs text-dim">Not measured yet. The first value comes within the hour.</p>{/if}
  {#if can.deploy}
    <form class="mt-4 flex flex-wrap items-end gap-3" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PATCH', `/apps/${d.app.id}`, { disk_warn_mb: warn || null }); await load(); }, 'Saved'); }}>
      <div class="field"><label for="dw">Send a message above (MB)</label><input class="input w-44" id="dw" type="number" min="1" placeholder="Never" aria-describedby="dw-hint" bind:value={warn} /></div>
      <button class="btn">Save</button>
      <p id="dw-hint" class="hint basis-full">Your channels under Notifications then get one message. The app is not stopped.</p>
    </form>
  {/if}
</Frame>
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
