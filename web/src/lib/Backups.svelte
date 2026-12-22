<script lang="ts">
  import Select from './Select.svelte';
  import { api, get, type Backup, type Backups, type Plan } from './api';
  import Dialog from './Dialog.svelte';
  import { ago, every, size } from './format';
  import Frame from './Frame.svelte';
  import Schedule from './Schedule.svelte';
  import { attempt, can, poll, say } from './state.svelte';
  import Status from './Status.svelte';

  let { kind, target = '', main = false, title = 'Backups', warning = 'What is there now is backed up first, then replaced.' }: {
    kind: Backup['kind']; target?: string; main?: boolean; title?: string; warning?: string;
  } = $props();
  let d = $state<Backups>();
  const query = $derived(`kind=${kind}&target=${encodeURIComponent(target)}`);
  let watching = false;
  async function load() {
    const n = await get<Backups>(`/backups?${query}`).catch(() => undefined);
    if (!n) return;
    if (watching && n.restore?.state !== 'running') {
      watching = false;
      if (n.restore?.state === 'failed') say(n.restore.error, true);
      else say('Restored');
    }
    d = n;
  }
  $effect(() => poll(load, 3000));
  const busy = $derived(d?.backups.some((b) => b.status === 'running') || d?.restore?.state === 'running');
  const where = (id: string) => (id ? (d?.places.find((p) => p.id === id)?.name ?? 'Removed storage') : 'This server');

  let now: Dialog;
  let plan: Dialog;
  let back: Dialog;
  let drop: Dialog;
  let chosen = $state<Backup>();
  let place = $state('');
  let schedule = $state('0 3 * * *');
  let keep = $state(7);
  const remove = (p: Plan) => attempt(async () => { await api('DELETE', `/backup-plans/${p.id}`); await load(); }, 'Schedule removed');
</script>

{#snippet places()}
  <div class="field">
    <label for="place-{kind}-{target}">Where</label>
    <Select id="place-{kind}-{target}" options={[{ value: '', label: 'This server' }, ...(d?.places ?? []).map((p) => ({ value: p.id, label: p.name }))]} bind:value={place} />
    {#if !place}<p class="hint">A backup on the same server does not help when the server is lost. {#if can.admin}<a class="link" href="/backups">Add S3 storage</a>{/if}</p>{/if}
  </div>
{/snippet}

<Frame {title} {main} flush>
  {#snippet actions()}
    {#if can.admin}<button class="btn" onclick={() => { place = d?.plans[0]?.place ?? d?.places[0]?.id ?? ''; plan.open(); }}>Schedule</button>{/if}
    {#if can.deploy}<button class="btn" disabled={busy} onclick={() => { place = d?.places[0]?.id ?? ''; now.open(); }}>Back up now</button>{/if}
  {/snippet}
  {#if d}
    {#if d.restore?.state === 'running'}<p class="border-b border-line px-4 py-3.5"><Status kind="warn" text="Restoring" /></p>
    {:else if d.restore?.state === 'failed'}<p class="border-b border-line px-4 py-3.5 wrap-anywhere text-bad">The last restore failed: {d.restore.error}</p>{/if}
    {#each d.plans as p (p.id)}
      <div class="flex flex-wrap items-center justify-between gap-3 border-b border-line bg-sunk/60 px-4 py-3">
        <p>{every(p.schedule)} to {where(p.place)}. The last {p.keep} are kept.{#if p.next}<span class="hint block">Next: {new Date(p.next * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })}</span>{/if}</p>
        {#if can.admin}<button class="btn" onclick={() => remove(p)}>Stop</button>{/if}
      </div>
    {/each}
    <ul class="rows">
      {#each d.backups as b (b.id)}
        <li class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 py-3">
          <div class="min-w-0">
            <p class="font-medium">{new Date(b.created_at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })}</p>
            <p class="text-[0.8125rem] text-dim">{[where(b.place), b.status === 'done' && size(b.size).join(' '), b.plan ? 'scheduled' : 'by hand', ago(b.created_at)].filter(Boolean).join(' · ')}</p>
            {#if b.error}<p class="mt-1 text-[0.8125rem] wrap-anywhere text-bad">{b.error}</p>{/if}
            {#if b.note}<p class="mt-1 text-[0.8125rem] wrap-anywhere text-dim">{b.note}</p>{/if}
          </div>
          <div class="flex flex-wrap items-center gap-2">
            {#if b.status === 'running'}<Status kind="warn" text="Running" />{:else if b.status === 'failed'}<Status kind="bad" text="Failed" />{/if}
            {#if can.admin && b.status === 'done'}
              <a class="btn" href="/api/backups/{b.id}/download" download>Download</a>
              {#if kind !== 'server'}<button class="btn" disabled={busy} onclick={() => { chosen = b; back.open(); }}>Restore</button>{/if}
            {/if}
            {#if can.admin && b.status !== 'running'}<button class="btn" onclick={() => { chosen = b; drop.open(); }}>Delete</button>{/if}
          </div>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">No backups yet.</li>{/each}
    </ul>
  {/if}
</Frame>

<Dialog bind:this={now} title="Back up now" action="Start backup" onsubmit={async () => { await api('POST', '/backups', { kind, target, place }); await load(); }}>
  {@render places()}
</Dialog>
<Dialog bind:this={plan} title="Schedule backups" action="Save schedule" onsubmit={async () => { await api('PUT', '/backup-plans', { kind, target, place, schedule, keep }); await load(); }}>
  {@render places()}
  <Schedule bind:value={schedule} />
  <div class="field"><label for="keep-{kind}-{target}">Backups to keep</label><input class="input" id="keep-{kind}-{target}" type="number" min="1" max="365" required bind:value={keep} /><p class="hint">Older scheduled backups are deleted. Backups made by hand stay.</p></div>
</Dialog>
<Dialog bind:this={back} bad title="Restore this backup?" action="Restore" onsubmit={async () => { await api('POST', `/backups/${chosen?.id}/restore`, {}); watching = true; await load(); }}>
  <p>The state of {chosen && new Date(chosen.created_at * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' })} comes back. {warning}</p>
</Dialog>
<Dialog bind:this={drop} bad title="Delete this backup?" action="Delete backup" onsubmit={async () => { await api('DELETE', `/backups/${chosen?.id}`); await load(); }}>
  <p>{chosen?.place ? 'The file is also removed from the storage.' : 'The file is removed from the server.'} This cannot be undone.</p>
</Dialog>
