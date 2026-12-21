<script lang="ts">
  import { api, get, type Detail, type Dns, type Domain } from '../lib/api';
  import Copy from '../lib/Copy.svelte';
  import Dialog from '../lib/Dialog.svelte';
  import { attempt, can } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { d, load }: { d: Detail; load: () => Promise<void> } = $props();
  let dns = $state<Record<string, Dns>>({});
  const waiting = $derived(d.domains.filter((x) => x.https && !x.cert).map((x) => x.id).join());
  // While a certificate is missing, keep checking what DNS says.
  $effect(() => {
    if (!waiting) return;
    const check = () => {
      for (const id of waiting.split(',')) get<Dns>(`/apps/${d.app.id}/domains/${id}`).then((r) => (dns[id] = r), () => {});
    };
    check();
    const t = setInterval(check, 15000);
    return () => clearInterval(t);
  });

  let add: Dialog;
  let host = $state('');
  let to = $state('');
  let remove: Dialog;
  let chosen = $state<Domain>();
  const path = $derived(`/apps/${d.app.id}/domains`);
  const act = (f: () => Promise<unknown>, done?: string) => attempt(async () => { await f(); await load(); }, done);
  const label = (h: string) => (h.split('.').length > 2 ? h.split('.').slice(0, -2).join('.') : '@');
</script>

<div class="mb-4 flex items-center justify-between gap-3">
  <p class="text-dim">Certificates are requested and renewed automatically.</p>
  {#if can.deploy}<button class="btn" onclick={() => { host = to = ''; add.open(); }}>Add domain</button>{/if}
</div>
<ul class="card rows">
  {#each d.domains as x (x.id)}
    {const r = $derived(dns[x.id])}
    <li class="px-4 py-3.5">
      <div class="flex flex-wrap items-center justify-between gap-x-4 gap-y-2">
        <div class="min-w-0">
          <a class="link font-medium wrap-anywhere" href="{x.cert ? 'https' : 'http'}://{x.host}" target="_blank" rel="noreferrer">{x.host}</a>
          {#if x.redirect_to}<p class="text-sm text-dim">Redirects to {x.redirect_to}</p>{/if}
        </div>
        <div class="flex items-center gap-4">
          {#if x.cert}<Status kind="good" text="Secure" />
          {:else if x.https}<Status kind="warn" text={r && !r.ok ? 'Waiting for DNS' : 'Getting certificate'} />
          {:else}<Status kind="dim" text="Without HTTPS" />{/if}
          {#if can.deploy}
            {#if !x.https}<button class="btn min-h-8 px-2.5 text-sm" onclick={() => act(() => api('PATCH', `${path}/${x.id}`, { https: true }))}>Turn on HTTPS</button>{/if}
            <button class="btn min-h-8 px-2.5 text-sm" onclick={() => { chosen = x; remove.open(); }}>Remove</button>
          {/if}
        </div>
      </div>
      {#if x.https && !x.cert}
        <div class="note mt-3">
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
            <button class="btn mt-3 min-h-8 px-2.5 text-sm" onclick={() => act(() => api('PATCH', `${path}/${x.id}`, {}), 'Trying again')}>Try again now</button>
          {/if}
        </div>
      {/if}
    </li>
  {:else}<li class="px-4 py-3.5 text-dim">No domains. Add one to make the app reachable.</li>{/each}
</ul>

<Dialog bind:this={add} title="Add domain" action="Add domain" onsubmit={async () => { await api('POST', path, { host, redirect_to: to }); await load(); }}>
  <div class="field">
    <label for="host">Domain</label>
    <input class="input" id="host" required placeholder="www.example.com" autocapitalize="none" autocomplete="off" spellcheck="false" bind:value={host} />
  </div>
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
