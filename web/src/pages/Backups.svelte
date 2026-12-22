<script lang="ts">
  import Select from '../lib/Select.svelte';
  import { api, get, type Backup, type Backups as All, type Database, type Overview } from '../lib/api';
  import Backups from '../lib/Backups.svelte';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import { ago, every, size } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, poll } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  interface Place { id: string; name: string; endpoint: string; bucket: string; prefix: string }
  let places = $state<Place[]>([]);
  let all = $state<All>();
  let databases = $state<Database[]>([]);
  const load = () =>
    attempt(async () => {
      const [p, a, o] = await Promise.all([get<Place[]>('/backup-places'), get<All>('/backups'), get<Overview>('/overview')]);
      places = p;
      all = a;
      databases = o.databases;
    });
  $effect(() => poll(load, 8000));
  const others = $derived(all?.backups.filter((b) => b.kind !== 'server') ?? []);
  const last = (plan: string) => { const b = all?.backups.find((x) => x.plan === plan); return b ? `last ${ago(b.created_at)}` : 'not run yet'; };
  const names = $derived(Object.fromEntries((all?.backups ?? []).map((b) => [b.target, b.name])));
  const label = (kind: string, target: string) => (kind === 'server' ? 'hosty itself' : (databases.find((d) => d.id === target)?.name ?? names[target] ?? target));

  const empty = { name: '', endpoint: '', region: '', bucket: '', prefix: '', key: '', secret: '' };
  let form = $state({ ...empty });
  let add: Dialog;
  let drop: Dialog;
  let dropping = $state<Place>();
  let ask: Dialog;
  let password = $state('');
  let key = $state<{ key: string; file: string }>();
  let into: Dialog;
  let chosen = $state<Backup>();
  let target = $state('');
  const fits = $derived(databases.filter((d) => d.engine === chosen?.engine));
</script>

{#snippet reveal()}<button class="btn" onclick={() => { password = ''; ask.open(); }}>Show the key</button>{/snippet}
{#snippet shown()}
  <p class="flex flex-wrap items-center gap-3"><span class="font-mono text-[0.8125rem] wrap-anywhere">{key!.key}</span><Copy value={key!.key} /></p>
  <p class="hint mt-3">To restore hosty on a new server: install it, write this key to {key!.file}, then run <span class="font-mono">sudo hosty restore-backup FILE</span></p>
{/snippet}

<Page title="Backups" sub="Databases and volumes have their own backup page. Here you find all of them, and hosty itself.">
  <Frame title="Storage" sub="Any S3-compatible service: AWS, Cloudflare R2, Backblaze B2, Hetzner, MinIO." main flush>
    {#snippet actions()}<button class="btn" onclick={() => { form = { ...empty }; add.open(); }}>Add storage</button>{/snippet}
    <ul class="rows">
      {#each places as p (p.id)}
        <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
          <div class="min-w-0"><p class="font-medium">{p.name}</p><p class="text-[0.8125rem] wrap-anywhere text-dim">{p.bucket}{p.prefix && `/${p.prefix}`} at {p.endpoint.replace('https://', '')}</p></div>
          <button class="btn" onclick={() => { dropping = p; drop.open(); }}>Remove</button>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">Only this server. Add storage somewhere else, so your data survives if the server is lost.</li>{/each}
    </ul>
  </Frame>

  <Backups kind="server" title="hosty itself" />
  <Frame title="Encryption key" sub="These backups hold your settings, apps and passwords, encrypted. Without the key they are useless, so keep a copy outside this server." actions={key ? undefined : reveal} children={key ? shown : undefined} />

  {#if all}
    <Frame title="Schedules" flush>
      <ul class="rows">
        {#each all.plans as p (p.id)}
          <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
            <p><span class="font-medium">{label(p.kind, p.target)}</span> <span class="text-dim">{every(p.schedule)}</span></p>
            <p class="text-[0.8125rem] text-dim">{last(p.id)}</p>
          </li>
        {:else}<li class="px-4 py-3.5 text-dim">Nothing is backed up automatically yet.</li>{/each}
      </ul>
    </Frame>
    <Frame title="Databases and volumes" flush>
      <ul class="rows">
        {#each others as b (b.id)}
          <li class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 py-3">
            <div class="min-w-0">
              <p class="font-medium wrap-anywhere">{b.name}</p>
              <p class="text-[0.8125rem] text-dim">{[b.kind === 'volume' ? 'Volume' : 'Database', b.place ? places.find((p) => p.id === b.place)?.name : 'This server', b.status === 'done' && size(b.size).join(' '), ago(b.created_at)].filter(Boolean).join(' · ')}</p>
            </div>
            <div class="flex items-center gap-2">
              {#if b.status === 'running'}<Status kind="warn" text="Running" />{:else if b.status === 'failed'}<Status kind="bad" text="Failed" />
              {:else}
                <a class="btn" href="/api/backups/{b.id}/download" download>Download</a>
                {#if b.kind === 'database'}<button class="btn" onclick={() => { chosen = b; target = databases.some((d) => d.id === b.target) ? b.target : (databases.find((d) => d.engine === b.engine)?.id ?? ''); into.open(); }}>Restore</button>{/if}
              {/if}
            </div>
          </li>
        {:else}<li class="px-4 py-3.5 text-dim">No backups yet.</li>{/each}
      </ul>
    </Frame>
  {/if}
</Page>

<Dialog bind:this={add} title="Add storage" action="Test and add" onsubmit={async () => { await api('POST', '/backup-places', { ...form, region: form.region || 'auto' }); await load(); }}>
  <div class="field"><label for="pn">Name</label><input class="input" id="pn" required maxlength="60" placeholder="Backblaze" bind:value={form.name} /></div>
  <div class="field"><label for="pe">Endpoint</label><input class="input" id="pe" type="url" required placeholder="https://s3.eu-central-1.amazonaws.com" spellcheck="false" bind:value={form.endpoint} /></div>
  <div class="grid gap-4 sm:grid-cols-2">
    <div class="field"><label for="pb">Bucket</label><input class="input" id="pb" required autocapitalize="none" spellcheck="false" bind:value={form.bucket} /></div>
    <div class="field"><label for="pr">Region</label><input class="input" id="pr" placeholder="auto" autocapitalize="none" spellcheck="false" bind:value={form.region} /></div>
  </div>
  <div class="field"><label for="pp">Folder</label><input class="input" id="pp" placeholder="Top of the bucket" autocapitalize="none" spellcheck="false" bind:value={form.prefix} /></div>
  <div class="field"><label for="pk">Access key</label><input class="input font-mono" id="pk" required autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={form.key} /></div>
  <div class="field"><label for="ps">Secret key</label><input class="input font-mono" id="ps" type="password" required autocomplete="off" bind:value={form.secret} /><p class="hint">Needs to read, write and delete files in this bucket only.</p></div>
</Dialog>
<Dialog bind:this={drop} bad title="Remove {dropping?.name}?" action="Remove storage" onsubmit={async () => { await api('DELETE', `/backup-places/${dropping?.id}`); await load(); }}>
  <p>The files stay in the bucket, but hosty forgets them and can no longer restore them by itself.</p>
</Dialog>
<Dialog bind:this={ask} title="Show the encryption key" action="Show" onsubmit={async () => { key = await api('POST', '/master-key', { password }); }}>
  <div class="field"><label for="mp">Your password</label><input class="input" id="mp" type="password" required autocomplete="current-password" bind:value={password} /></div>
</Dialog>
<Dialog bind:this={into} bad title="Restore {chosen?.name}?" action="Restore" onsubmit={async () => { if (!target) throw new Error('Create a database of the same type first.'); await api('POST', `/backups/${chosen?.id}/restore`, { into: target }); }}>
  <div class="field"><label for="ri">Into</label><Select id="ri" required placeholder="No database of this type" options={fits.map((x) => ({ value: x.id, label: x.name }))} bind:value={target} /></div>
  <p>What is in this database now is backed up first, then replaced.</p>
</Dialog>
