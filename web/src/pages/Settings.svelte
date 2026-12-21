<script lang="ts">
  import { api, get, type Dns, type GitSource } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import { attempt, can, shared } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { tab }: { tab: string } = $props();
  const tabs = [['', 'Server'], ['git', 'Git connections'], ['account', 'Account']];

  interface Server { public_ip: string; docker: { Ok?: string; Err?: string }; panel_domain: string; panel_ready: boolean; panel_error: string | null; panel_dns: Dns | null }
  let server = $state<Server>();
  let domain = $state('');
  const loadServer = () => attempt(async () => { server = await get<Server>('/server'); domain = server.panel_domain; });

  let sources = $state<GitSource[]>([]);
  const loadGit = () => attempt(async () => (sources = await get('/git')));
  $effect(() => {
    if (tab === '') loadServer();
    if (tab === 'git') loadGit();
  });

  /** GitHub expects a form sent from the browser. */
  async function connectGithub() {
    await attempt(async () => {
      const r = await api<{ manifest: unknown; state: string }>('POST', '/git/github', { origin: location.origin });
      const f = document.createElement('form');
      f.method = 'post';
      f.action = 'https://github.com/settings/apps/new?state=' + encodeURIComponent(r.state);
      const i = document.createElement('input');
      i.type = 'hidden';
      i.name = 'manifest';
      i.value = JSON.stringify(r.manifest);
      f.append(i);
      document.body.append(f);
      f.submit();
    });
  }
  let addToken: Dialog;
  let t = $state({ name: '', host: 'gitlab.com', username: '', token: '' });
  let drop: Dialog;
  let dropping = $state<GitSource>();

  let current = $state('');
  let next = $state('');
  let totp = $state<{ secret: string; svg: string; sealed: string } | null>(null);
  let code = $state('');
  let off: Dialog;
  let password = $state('');
  const image = $derived(totp ? 'data:image/svg+xml;utf8,' + encodeURIComponent(totp.svg) : '');
</script>

<h1>Settings</h1>
<nav aria-label="Settings" class="mt-5 mb-6 flex gap-5 overflow-x-auto border-b border-line">
  {#each tabs as [id, name] (id)}
    <a href="/settings{id && '/' + id}" aria-current={tab === id ? 'page' : undefined}
      class="-mb-px border-b-2 pb-2.5 whitespace-nowrap {tab === id ? 'border-ink font-medium' : 'border-transparent text-dim hover:text-ink'}">{name}</a>
  {/each}
</nav>

{#if tab === 'git'}
  <ul class="card rows">
    {#each sources as s (s.id)}
      <li class="flex items-center justify-between gap-3 px-4 py-3.5">
        <div><p class="font-medium">{s.name}</p><p class="text-sm text-dim">{s.kind === 'github_app' ? 'GitHub App, deploys on push automatically' : `Access token for ${s.host}`}</p></div>
        {#if can.admin}<button class="btn min-h-8 px-2.5 text-sm" onclick={() => { dropping = s; drop.open(); }}>Remove</button>{/if}
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">No connections. Public repositories work without one.</li>{/each}
  </ul>
  {#if can.admin}
    <div class="mt-4 flex flex-wrap gap-2">
      <button class="btn btn-main" onclick={connectGithub}>Connect GitHub</button>
      <button class="btn" onclick={() => { t = { name: '', host: 'gitlab.com', username: '', token: '' }; addToken.open(); }}>Add access token</button>
    </div>
    <p class="hint mt-3 max-w-prose">Connecting GitHub creates a private GitHub App on your account that can only read the repositories you choose.</p>
  {/if}
{:else if tab === 'account'}
  <form class="flex max-w-sm flex-col gap-5" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('POST', '/account/password', { current, new: next }); current = next = ''; }, 'Password changed. Other devices were signed out.'); }}>
    <h2>Change password</h2>
    <input class="hidden" type="email" autocomplete="username" value={shared.user?.email} readonly />
    <div class="field"><label for="cur">Current password</label><input class="input" id="cur" type="password" required autocomplete="current-password" bind:value={current} /></div>
    <div class="field"><label for="new">New password</label><input class="input" id="new" type="password" required minlength="10" autocomplete="new-password" bind:value={next} /><p class="hint">At least 10 characters.</p></div>
    <div><button class="btn btn-main">Change password</button></div>
  </form>
  <section class="mt-10 max-w-sm">
    <h2>Two-factor login</h2>
    {#if shared.user?.totp}
      <p class="mt-1 mb-4 text-dim">On. Signing in needs a code from your authenticator app.</p>
      <button class="btn" onclick={() => { password = ''; off.open(); }}>Turn off</button>
    {:else if totp}
      <form class="mt-3 flex flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/account/totp', { sealed: totp?.sealed, code }); if (shared.user) shared.user.totp = true; totp = null; code = ''; }, 'Two-factor login is on'); }}>
        <p>Scan this with your authenticator app, then enter the code it shows.</p>
        <img src={image} alt="QR code for your authenticator app" class="w-52 rounded-md border border-line bg-white p-2" />
        <p class="hint">Cannot scan? Enter this key: <span class="font-mono wrap-anywhere">{totp.secret}</span></p>
        <div class="field"><label for="code">Code</label><input class="input font-mono" id="code" required inputmode="numeric" autocomplete="one-time-code" pattern="\d{'{6}'}" maxlength="6" bind:value={code} /></div>
        <div><button class="btn btn-main">Turn on</button></div>
      </form>
    {:else}
      <p class="mt-1 mb-4 text-dim">Adds a code from your phone to the password.</p>
      <button class="btn" onclick={() => attempt(async () => (totp = await api('POST', '/account/totp')))}>Set up</button>
    {/if}
  </section>
{:else if server}
  <dl class="card rows">
    {#each [['Address', server.public_ip], ['Docker', server.docker.Ok ?? ''], ['Hosty', shared.version]] as [k, v] (k)}
      <div class="grid grid-cols-[8rem_1fr] px-4 py-3"><dt class="text-dim">{k}</dt><dd>{#if k === 'Docker' && server.docker.Err}<span class="text-bad">{server.docker.Err}</span>{:else}{v}{/if}</dd></div>
    {/each}
  </dl>
  {#if can.admin}
    <form class="mt-8 flex max-w-xl flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/server', { panel_domain: domain }); await loadServer(); }, 'Saved'); }}>
      <h2>Panel address</h2>
      <div class="field">
        <label for="pd">Domain</label>
        <input class="input" id="pd" placeholder="panel.example.com" autocapitalize="none" spellcheck="false" bind:value={domain} />
        <p class="hint">Opens this panel with a trusted certificate. The address https://{server.public_ip}:8443 keeps working.</p>
      </div>
      {#if server.panel_domain}
        {#if server.panel_ready}<Status kind="good" text="Secure" />
        {:else}
          <div class="note">
            {#if server.panel_dns && !server.panel_dns.ok}<p>Point {server.panel_domain} to <span class="font-mono">{server.panel_dns.expected}</span> with an {server.panel_dns.expected.includes(':') ? 'AAAA' : 'A'} record. {server.panel_dns.found.length ? `It points to ${server.panel_dns.found.join(', ')} now.` : 'It has no record yet.'}</p>
            {:else}<p>{server.panel_error || 'DNS is right. The certificate usually arrives within a minute.'}</p>{/if}
            <button type="button" class="btn mt-3 min-h-8 px-2.5 text-sm" onclick={loadServer}>Check again</button>
          </div>
        {/if}
      {/if}
      <div><button class="btn btn-main">Save</button></div>
    </form>
  {/if}
{/if}

<Dialog bind:this={addToken} title="Add access token" action="Add token" onsubmit={async () => { await api('POST', '/git', t); await loadGit(); }}>
  <div class="field"><label for="tn">Name</label><input class="input" id="tn" required maxlength="60" placeholder="My GitLab" bind:value={t.name} /></div>
  <div class="field"><label for="th">Git server</label><input class="input" id="th" required autocapitalize="none" spellcheck="false" bind:value={t.host} /></div>
  <div class="field"><label for="tu">Username</label><input class="input" id="tu" autocomplete="off" autocapitalize="none" bind:value={t.username} /><p class="hint">Needed for Bitbucket and Gitea. Leave empty for GitLab.</p></div>
  <div class="field"><label for="tt">Token</label><input class="input font-mono" id="tt" type="password" required autocomplete="off" bind:value={t.token} /><p class="hint">Read access to repositories is enough.</p></div>
</Dialog>
<Dialog bind:this={drop} bad title="Remove {dropping?.name}?" action="Remove connection" onsubmit={async () => { await api('DELETE', `/git/${dropping?.id}`); await loadGit(); }}>
  <p>Apps that use it keep running, but private repositories can no longer deploy.{#if dropping?.kind === 'github_app'} You can delete the app itself in your GitHub settings.{/if}</p>
</Dialog>
<Dialog bind:this={off} bad title="Turn off two-factor login?" action="Turn off" onsubmit={async () => { await api('DELETE', '/account/totp', { password }); if (shared.user) shared.user.totp = false; }}>
  <div class="field"><label for="pw">Your password</label><input class="input" id="pw" type="password" required autocomplete="current-password" bind:value={password} /></div>
</Dialog>
