<script lang="ts">
  import Sessions from '../lib/Sessions.svelte';
  import Tokens from '../lib/Tokens.svelte';
  import { api, get, type Dns, type GitSource } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt, can, setTheme, shared, theme, type Theme } from '../lib/state.svelte';
  import Kept from '../lib/Kept.svelte';
  import Services from '../lib/Services.svelte';
  import Status from '../lib/Status.svelte';

  let { tab }: { tab: string } = $props();

  interface Server { public_ip: string; docker: { Ok?: string; Err?: string }; panel_domain: string; root_redirect: string; panel_ready: boolean; panel_error: string | null; panel_dns: Dns | null }
  let server = $state<Server>();
  let domain = $state('');
  let redirect = $state('');
  const loadServer = () => attempt(async () => { server = await get<Server>('/server'); domain = server.panel_domain; redirect = server.root_redirect; });

  let sources = $state<GitSource[]>([]);
  const loadGit = () => attempt(async () => (sources = await get('/git')));
  $effect(() => {
    if (tab === '') loadServer();
    if (tab === 'git') loadGit();
    if (tab === 'cloudflare') loadCf();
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
  let cf = $state<{ connected: boolean }>();
  let zones = $state<{ id: string; name: string }[]>([]);
  const loadCf = () => attempt(async () => { cf = await get('/cloudflare'); zones = cf?.connected ? await get('/cloudflare/zones') : []; });
  let cfToken = $state('');
  let cfOff: Dialog;
  let addToken: Dialog;
  let t = $state({ name: '', host: 'gitlab.com', username: '', token: '' });
  let drop: Dialog;
  let dropping = $state<GitSource>();

  let look = $state(theme());
  const looks: [Theme, string][] = [['light dark', 'Same as the device'], ['light', 'Light'], ['dark', 'Dark']];
  let current = $state('');
  let next = $state('');
  let totp = $state<{ secret: string; svg: string; sealed: string } | null>(null);
  let code = $state('');
  let off: Dialog;
  let signedIn = $state<Sessions>();
  let password = $state('');
  const image = $derived(totp ? 'data:image/svg+xml;utf8,' + encodeURIComponent(totp.svg) : '');
</script>

{#snippet second()}
  {#if shared.user?.totp}<button class="btn" onclick={() => { password = ''; off.open(); }}>Turn off</button>
  {:else}<button class="btn" onclick={() => attempt(async () => (password = '', totp = await api('POST', '/account/totp')))}>Set up</button>{/if}
{/snippet}
{#snippet scan()}
  <form class="flex max-w-md flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/account/totp', { sealed: totp?.sealed, code, password }); if (shared.user) shared.user.totp = true; totp = null; code = password = ''; await signedIn?.load(); }, 'Two-factor login is on. Other devices were signed out.'); }}>
    <p>Scan this with your authenticator app, then enter the code it shows.</p>
    <img src={image} alt="QR code for your authenticator app" class="w-52 rounded-md border border-line bg-white p-2" />
    <p class="hint">Cannot scan? Enter this key: <span class="font-mono wrap-anywhere">{totp!.secret}</span></p>
    <div class="field"><label for="code">Code</label><input class="input font-mono" id="code" required inputmode="numeric" autocomplete="one-time-code" pattern="\d{'{6}'}" maxlength="6" bind:value={code} /></div>
    <input class="hidden" type="email" autocomplete="username" value={shared.user?.email} readonly />
    <div class="field"><label for="tp">Your password</label><input class="input" id="tp" type="password" required autocomplete="current-password" bind:value={password} /></div>
    <div><button class="btn btn-main">Turn on</button></div>
  </form>
{/snippet}

{#if tab === 'git'}
<Page title="Git connections" sub="Give hosty access to private repositories.">
  {#snippet actions()}{#if can.admin}
    <button class="btn" onclick={() => { t = { name: '', host: 'gitlab.com', username: '', token: '' }; addToken.open(); }}>Add access token</button>
    <button class="btn btn-main" onclick={connectGithub}>Connect GitHub</button>
  {/if}{/snippet}
  <Frame title="Connections" main flush>
  <ul class="rows">
    {#each sources as s (s.id)}
      <li class="flex items-center justify-between gap-3 px-4 py-3.5">
        <div><p class="font-medium">{s.name}</p><p class="text-sm text-dim">{s.kind === 'github_app' ? 'GitHub App, deploys on push automatically' : `Access token for ${s.host}`}</p></div>
        {#if can.admin}<button class="btn" onclick={() => { dropping = s; drop.open(); }}>Remove</button>{/if}
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">No connections. Public repositories work without one.</li>{/each}
  </ul>
  </Frame>
  {#if can.admin}
    <p class="hint max-w-prose">Connecting GitHub creates a private GitHub App on your account that can only read the repositories you choose. It keeps working when the account or a repository gets another name.</p>
  {/if}
</Page>
{:else if tab === 'cloudflare'}
<Page title="Cloudflare" sub="Hosty creates DNS records for you, and certificates also work behind Cloudflare's proxy.">
  {#if cf?.connected}
    <Frame title="Domains" main flush>
      {#snippet actions()}<button class="btn" onclick={() => cfOff.open()}>Disconnect</button>{/snippet}
      <ul class="rows">{#each zones as z (z.id)}<li class="px-4 py-3 font-medium">{z.name}</li>{:else}<li class="px-4 py-3 text-dim">Loading</li>{/each}</ul>
    </Frame>
    <p class="hint">Add a domain to an app, and hosty offers to create its record. It never touches records it did not create.</p>
  {:else if cf}
    <Frame title="Connect" main>
      <form class="flex max-w-xl flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/cloudflare', { token: cfToken }); cfToken = ''; await loadCf(); }, 'Connected'); }}>
        <ol class="ml-5 list-decimal space-y-1.5">
          <li>Open <a class="link" href="https://dash.cloudflare.com/profile/api-tokens" target="_blank" rel="noreferrer">API tokens</a> at Cloudflare and create a custom token.</li>
          <li>Give it the permissions Zone: Read and DNS: Edit. Zone Settings: Read is optional and lets hosty warn about a wrong SSL mode.</li>
          <li>Limit it to the domains you want to use here.</li>
        </ol>
        <div class="field"><label for="cft">Token</label><input class="input font-mono" id="cft" type="password" required autocomplete="off" bind:value={cfToken} /></div>
        <div><button class="btn btn-main">Connect</button></div>
      </form>
    </Frame>
  {/if}
</Page>
{:else if tab === 'account'}
<Page title="Account" sub={shared.user?.email}>
  <Frame title="Appearance">
    <fieldset class="flex flex-wrap gap-2">
      <legend class="sr-only">Appearance</legend>
      {#each looks as [value, name] (value)}<label class="choice"><input type="radio" {value} bind:group={look} onchange={() => setTheme(look)} /> {name}</label>{/each}
    </fieldset>
  </Frame>
  <Frame title="Password">
  {#snippet actions()}<button class="btn btn-main" form="password">Change password</button>{/snippet}
  <form id="password" class="flex max-w-md flex-col gap-5" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('POST', '/account/password', { current, new: next }); current = next = ''; await signedIn?.load(); }, 'Password changed. Other devices were signed out.'); }}>
    <input class="hidden" type="email" autocomplete="username" value={shared.user?.email} readonly />
    <div class="field"><label for="cur">Current password</label><input class="input" id="cur" type="password" required autocomplete="current-password" bind:value={current} /></div>
    <div class="field"><label for="new">New password</label><input class="input" id="new" type="password" required minlength="10" autocomplete="new-password" bind:value={next} /><p class="hint">At least 10 characters.</p></div>
  </form>
  </Frame>
  <Frame title="Two-factor login" sub={shared.user?.totp ? 'On. Signing in needs a code from your authenticator app.' : 'Adds a code from your phone to the password.'}
    actions={totp && !shared.user?.totp ? undefined : second} children={totp && !shared.user?.totp ? scan : undefined} />
  <Sessions bind:this={signedIn} />
  <Tokens />
</Page>
{:else if server}
<Page title="Server settings">
  <Frame title="Server" main flush>
  <dl class="rows">
    {#each [['Address', server.public_ip], ['Docker', server.docker.Ok ?? ''], ['Hosty', shared.version]] as [k, v] (k)}
      <div class="grid grid-cols-[8rem_1fr] px-4 py-3"><dt class="text-dim">{k}</dt><dd>{#if k === 'Docker' && server.docker.Err}<span class="text-bad">{server.docker.Err}</span>{:else}{v}{/if}</dd></div>
    {/each}
  </dl>
  </Frame>
  {#if can.admin}
    <Services />
    <Kept />
    <Frame title="Panel address">
    {#snippet actions()}<button class="btn btn-main" form="panel-address">Save</button>{/snippet}
    <form id="panel-address" class="flex max-w-xl flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/server', { panel_domain: domain }); await loadServer(); }, 'Saved'); }}>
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
            <button type="button" class="btn mt-3" onclick={loadServer}>Check again</button>
          </div>
        {/if}
      {/if}
    </form>
    </Frame>
    <Frame title="Visitors who are not signed in">
    {#snippet actions()}<button class="btn btn-main" form="root-redirect">Save</button>{/snippet}
    <form id="root-redirect" class="flex max-w-xl flex-col gap-4" onsubmit={(e) => { e.preventDefault(); attempt(async () => { await api('PUT', '/server', { root_redirect: redirect }); await loadServer(); }, 'Saved'); }}>
      <div class="field">
        <label for="rr">Send them to</label>
        <input class="input" id="rr" type="url" placeholder="https://example.com" autocapitalize="none" spellcheck="false" bind:value={redirect} />
        <p class="hint">Then you sign in at <span class="font-mono">{location.origin}/_login</span>, so bookmark it. Leave empty to show the sign-in page to everyone.</p>
      </div>
    </form>
    </Frame>
  {/if}
</Page>
{/if}

<Dialog bind:this={addToken} title="Add access token" action="Add token" onsubmit={async () => { await api('POST', '/git', t); await loadGit(); }}>
  <div class="field"><label for="tn">Name</label><input class="input" id="tn" required maxlength="60" placeholder="My GitLab" bind:value={t.name} /></div>
  <div class="field"><label for="th">Git server</label><input class="input" id="th" required autocapitalize="none" spellcheck="false" bind:value={t.host} /></div>
  <div class="field"><label for="tu">Username</label><input class="input" id="tu" autocomplete="off" autocapitalize="none" bind:value={t.username} /><p class="hint">Needed for Bitbucket and Gitea. Leave empty for GitLab.</p></div>
  <div class="field"><label for="tt">Token</label><input class="input font-mono" id="tt" type="password" required autocomplete="off" bind:value={t.token} /><p class="hint">Read access to repositories is enough.</p></div>
</Dialog>
<Dialog bind:this={cfOff} bad title="Disconnect Cloudflare?" action="Disconnect" onsubmit={async () => { await api('DELETE', '/cloudflare'); await loadCf(); }}>
  <p>The records stay as they are, but hosty no longer changes them. Certificates for domains behind the proxy and wildcards can then not be renewed.</p>
</Dialog>
<Dialog bind:this={drop} bad title="Remove {dropping?.name}?" action="Remove connection" onsubmit={async () => { await api('DELETE', `/git/${dropping?.id}`); await loadGit(); }}>
  <p>Apps that use it keep running, but private repositories can no longer deploy.{#if dropping?.kind === 'github_app'} You can delete the app itself in your GitHub settings.{/if}</p>
</Dialog>
<Dialog bind:this={off} bad title="Turn off two-factor login?" action="Turn off" onsubmit={async () => { await api('DELETE', '/account/totp', { password }); if (shared.user) shared.user.totp = false; }}>
  <div class="field"><label for="pw">Your password</label><input class="input" id="pw" type="password" required autocomplete="current-password" bind:value={password} /></div>
</Dialog>
