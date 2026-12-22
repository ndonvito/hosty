<script lang="ts">
  import { api, get, type Detail, type Dns, type Domain } from '../lib/api';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import { attempt, can } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { d, load }: { d: Detail; load: () => Promise<void> } = $props();
  let dns = $state<Record<string, Dns>>({});
  const waiting = $derived(d.domains.filter((x) => x.https && !x.cert).map((x) => x.id).join());
  const managed = $derived(d.domains.filter((x) => x.dns_by_hosty).map((x) => x.id).join());
  // While a certificate is missing, keep checking what DNS says.
  $effect(() => {
    // Domains at Cloudflare have settings to show even when all is well.
    const ids = [...new Set([...waiting.split(','), ...managed.split(',')])].filter(Boolean);
    if (!ids.length) return;
    const check = () => {
      for (const id of ids) get<Dns>(`/apps/${d.app.id}/domains/${id}`).then((r) => (dns[id] = r), () => {});
    };
    check();
    const t = setInterval(check, 15000);
    return () => clearInterval(t);
  });

  let add: Dialog;
  let host = $state('');
  let to = $state('');
  let zones = $state<{ id: string; name: string }[]>([]);
  if (can.create) get<typeof zones>('/cloudflare/zones').then((z) => (zones = z), () => {});
  let record = $state(true);
  let proxied = $state(false);
  const clean = $derived(host.trim().toLowerCase().replace(/^https?:\/\//, '').replace(/^\*\./, '').replace(/\/.*$/, ''));
  const zone = $derived(zones.find((z) => clean === z.name || clean.endsWith('.' + z.name)));
  let remove: Dialog;
  let chosen = $state<Domain>();
  const path = $derived(`/apps/${d.app.id}/domains`);
  const act = (f: () => Promise<unknown>, done?: string) => attempt(async () => { await f(); await load(); }, done);
  const label = (h: string) => (h.split('.').length > 2 ? h.split('.').slice(0, -2).join('.') : '@');
</script>

<Frame title="Addresses" flush>
  {#snippet actions()}{#if can.deploy}<button class="btn" onclick={() => { host = to = ''; add.open(); }}>Add domain</button>{/if}{/snippet}
<ul class="rows">
  {#each d.domains as x (x.id)}
    {const r = $derived(dns[x.id])}
    <li class="px-4 py-3.5">
      <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div class="min-w-0">
          <a class="link font-medium wrap-anywhere" href="{x.cert ? 'https' : 'http'}://{x.host}" target="_blank" rel="noreferrer">{x.host}</a>
          {#if x.redirect_to}<p class="text-sm text-dim">Redirects to {x.redirect_to}</p>{/if}
        </div>
        <div class="flex flex-wrap items-center gap-2">
          {#if x.cert}<Status kind="good" text="Secure" />
          {:else if x.https}<Status kind="warn" text={r && !r.ok ? 'Waiting for DNS' : 'Getting certificate'} />
          {:else}<Status kind="dim" text="Without HTTPS" />{/if}
          {#if can.deploy}
            {#if !x.https}<button class="btn" onclick={() => act(() => api('PATCH', `${path}/${x.id}`, { https: true }))}>Turn on HTTPS</button>{/if}
            <button class="btn" onclick={() => { chosen = x; remove.open(); }}>Remove</button>
          {/if}
        </div>
      </div>
      {#if x.dns_by_hosty}
        <p class="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[0.8125rem] text-dim">DNS record managed by hosty at Cloudflare{#if r?.proxied != null}, proxy {r.proxied ? 'on' : 'off'}
          {#if can.create}<button class="link" onclick={() => act(async () => { await api('PATCH', `${path}/${x.id}`, { proxied: !r.proxied }); dns[x.id] = { ...r, proxied: !r.proxied }; }, 'Changed at Cloudflare')}>{r.proxied ? 'Turn off' : 'Turn on'}</button>{/if}{/if}</p>
      {/if}
      {#if r?.ssl_mode === 'flexible'}
        <p class="strip">Cloudflare connects to this server without encryption (SSL mode "Flexible"), which causes endless redirects. Change it to "Full (strict)" in Cloudflare under SSL/TLS.</p>
      {/if}
      {#if x.https && !x.cert}
        <div class="strip">
          {#if r && !r.ok}
            <p>{r.found.length ? `This domain points to ${r.found.join(', ')}.` : 'This domain has no DNS record yet.'} Add this record where you manage the domain:</p>
            <dl class="mt-2 grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-1">
              <dt class="text-dim">Type</dt><dd class="font-mono">{r.expected.includes(':') ? 'AAAA' : 'A'}</dd>
              <dt class="text-dim">Name</dt><dd class="font-mono">{label(x.host)}</dd>
              <dt class="text-dim">Value</dt><dd class="flex items-center gap-3 font-mono">{r.expected} <Copy value={r.expected} /></dd>
            </dl>
            <p class="hint mt-2">DNS changes can take a while. This page checks every few seconds.</p>
          {:else if x.cert_error}
            <p class="wrap-anywhere">{x.cert_error}</p>
          {:else}<p>DNS is right. The certificate usually arrives within a minute.</p>{/if}
          {#if can.deploy && (x.cert_error || r?.ok)}
            <button class="btn mt-3" onclick={() => act(() => api('PATCH', `${path}/${x.id}`, {}), 'Trying again')}>Try again now</button>
          {/if}
        </div>
      {/if}
    </li>
  {:else}<li class="px-4 py-3.5 text-dim">No domains. Add one to make the app reachable.</li>{/each}
</ul>
</Frame>

<Dialog bind:this={add} title="Add domain" action="Add domain" onsubmit={async () => { await api('POST', path, { host, redirect_to: to, ...(zone ? { create_dns: record, proxied: record && proxied } : {}) }); await load(); }}>
  <div class="field">
    <label for="host">Domain</label>
    <input class="input" id="host" required placeholder="www.example.com" autocapitalize="none" autocomplete="off" spellcheck="false" bind:value={host} />
    {#if zones.length}<p class="hint">At Cloudflare: {zones.slice(0, 6).map((z) => z.name).join(', ')}{zones.length > 6 ? ' and more' : ''}. Names such as *.{zones[0].name} work too.</p>{/if}
  </div>
  {#if zone}
    <label class="flex items-start gap-2.5"><input class="mt-0.5" type="checkbox" bind:checked={record} /><span>Create the DNS record at Cloudflare</span></label>
    {#if record}<label class="flex items-start gap-2.5"><input class="mt-0.5" type="checkbox" bind:checked={proxied} /><span>Use Cloudflare's proxy<span class="hint block">Hides the server's address, stops large attacks and shows visitor countries.</span></span></label>{/if}
  {/if}
  {#if d.domains.some((x) => x.https && !x.redirect_to)}
    <div class="field">
      <label for="to">Visitors</label>
      <select class="input" id="to" bind:value={to}>
        <option value="">See the app</option>
        {#each d.domains.filter((x) => x.https && !x.redirect_to) as x (x.id)}<option value={x.host}>Are sent to {x.host}</option>{/each}
      </select>
    </div>
  {/if}
</Dialog>
<Dialog bind:this={remove} bad title="Remove {chosen?.host}?" action="Remove domain" onsubmit={async () => { await api('DELETE', `${path}/${chosen?.id}`); await load(); }}>
  <p>The app stops answering at this address.</p>
</Dialog>
