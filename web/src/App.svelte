<script lang="ts">
  import { get, whenSignedOut, type Overview, type State } from './lib/api';
  import { attempt, can, go, links, shared } from './lib/state.svelte';
  import AppPage from './pages/App.svelte';
  import Auth from './pages/Auth.svelte';
  import Activity from './pages/Activity.svelte';
  import Analytics from './pages/Analytics.svelte';
  import Backups from './pages/Backups.svelte';
  import DatabasePage from './pages/Database.svelte';
  import Home from './pages/Home.svelte';
  import Invite from './pages/Invite.svelte';
  import Monitoring from './pages/Monitoring.svelte';
  import NewApp from './pages/New.svelte';
  import NewDatabase from './pages/NewDatabase.svelte';
  import Notifications from './pages/Notifications.svelte';
  import Team from './pages/Team.svelte';
  import Templates from './pages/Templates.svelte';
  import Upgrades from './pages/Upgrades.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import Page from './lib/Page.svelte';
  import Projects from './pages/Projects.svelte';
  import Protection from './pages/Protection.svelte';
  import Security from './pages/Security.svelte';
  import SecurityLog from './pages/SecurityLog.svelte';
  import Settings from './pages/Settings.svelte';

  let ready = $state(false);
  let failed = $state('');
  let setup = $state(false);
  async function load() {
    try {
      const s = await get<State>('/state');
      setup = s.setup_needed;
      shared.user = s.user;
      shared.version = s.version;
      shared.upgrade = s.upgrade;
      ready = true;
      failed = '';
    } catch (e) {
      failed = (e as Error).message;
    }
  }
  load();
  whenSignedOut(() => (shared.user = null));

  // Signing in happens at /_login, and leads back to where one was.
  let back = '/';
  $effect.pre(() => {
    if (!ready || shared.path.startsWith('/invite')) return;
    if (!shared.user && shared.path !== '/_login') {
      back = shared.path;
      history.replaceState(null, '', (shared.path = '/_login'));
    } else if (shared.user && shared.path === '/_login') history.replaceState(null, '', (shared.path = back));
  });

  // Going somewhere refreshes the projects in the sidebar. Pages report failures themselves.
  $effect(() => {
    void shared.path;
    if (shared.user) get<Overview>('/overview').then((o) => (shared.overview = o), () => {});
    else shared.overview = null;
  });

  const parts = $derived(shared.path.split('/').filter(Boolean));
  let sheet: HTMLDialogElement | undefined = $state();
  $effect(() => {
    if (shared.menu) sheet?.showModal();
    else sheet?.close();
  });

  let finder: HTMLDialogElement | undefined = $state();
  let query = $state('');
  const all = $derived(shared.overview);
  async function find() {
    query = '';
    sheet?.close();
    finder?.showModal();
    await attempt(async () => (shared.overview = await get<Overview>('/overview')));
  }
  const places = $derived(
    [
      ...(all?.apps ?? []).map((a) => ({ name: a.name, note: a.host ?? '', href: `/apps/${a.id}` })),
      ...(all?.databases ?? []).map((d) => ({ name: d.name, note: 'Database', href: `/databases/${d.id}` })),
      ...(all?.projects ?? []).map((p) => ({ name: p.name, note: 'Project', href: `/projects/${p.id}` })),
      { name: 'Projects', note: '', href: '/projects' },
      ...(can.create ? [{ name: 'New app', note: '', href: '/new' }, { name: 'Templates', note: 'WordPress, n8n, Umami and more', href: '/templates' }, { name: 'New database', note: '', href: '/new-database' }] : []),
      { name: 'Analytics', note: 'Visitors of all sites', href: '/analytics' },
      ...(can.whole ? [{ name: 'Monitoring', note: 'What uses CPU, memory and disk', href: '/monitoring' }, { name: 'Protection', note: 'Blocked visitors', href: '/protection' }, { name: 'Server settings', note: 'Restart the server, hosty or Docker', href: '/settings' }, { name: 'Git connections', note: 'GitHub, GitLab', href: '/settings/git' }] : []),
      ...(can.admin ? [{ name: 'Security', note: 'Firewall, updates, SSH keys, fail2ban', href: '/settings/security' }, { name: 'Security log', note: 'Visits, failed sign-ins, SSH logins, break-ins', href: '/settings/security-log' }, { name: 'Backups', note: 'S3 storage and hosty itself', href: '/backups' }, { name: 'Upgrades', note: 'Restore points', href: '/settings/upgrades' }, { name: 'Cloudflare', note: 'DNS', href: '/settings/cloudflare' }, { name: 'Notifications', note: 'Discord, Slack, email and more', href: '/settings/notifications' }, { name: 'Team', note: 'Invite people', href: '/settings/team' }, { name: 'Activity', note: 'Who did what', href: '/settings/activity' }] : []),
      { name: 'Account', note: 'Password, two-factor login, signed-in browsers', href: '/settings/account' },
    ].filter((p) => (p.name + p.note).toLowerCase().includes(query.toLowerCase())),
  );
  function open(href: string) {
    finder?.close();
    go(href);
  }
  function keys(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key === 'k' && shared.user) {
      e.preventDefault();
      find();
    }
  }
</script>

<svelte:window onkeydown={keys} />
<svelte:document onclick={links} />

{#if failed}
  <main class="mx-auto max-w-md p-8 pt-24">
    <h1>hosty is not answering</h1>
    <p class="my-3 text-dim">{failed}</p>
    <button class="btn" onclick={load}>Try again</button>
  </main>
{:else if ready && parts[0] === 'invite'}
  <Invite ondone={load} />
{:else if ready && !shared.user}
  <Auth {setup} ondone={load} />
{:else if ready}
  <div class="lg:grid {shared.narrow ? 'lg:grid-cols-[3.75rem_minmax(0,1fr)]' : 'lg:grid-cols-[16rem_minmax(0,1fr)]'}">
    <aside class="sticky top-0 z-20 hidden h-dvh overflow-hidden border-r border-line lg:block"><Sidebar {find} narrow={shared.narrow} fold /></aside>
    <div class="min-w-0">
      {#if parts.length === 0}<Home />
      {:else if parts[0] === 'projects'}{#key parts[1]}<Projects id={parts[1] ?? ''} />{/key}
      {:else if parts[0] === 'new'}<NewApp into={parts[1] ?? ''} />
      {:else if parts[0] === 'apps' && parts[1]}
        {#key parts[1]}<AppPage id={parts[1]} tab={parts[2] ?? ''} />{/key}
      {:else if parts[0] === 'databases' && parts[1]}
        {#key parts[1]}<DatabasePage id={parts[1]} tab={parts[2] ?? ''} />{/key}
      {:else if parts[0] === 'templates'}<Templates into={parts[1] ?? ''} />
      {:else if parts[0] === 'new-database'}<NewDatabase into={parts[1] ?? ''} />
      {:else if parts[0] === 'analytics'}<Analytics />
      {:else if parts[0] === 'monitoring'}<Monitoring />
      {:else if parts[0] === 'backups'}<Backups />
      {:else if shared.path === '/settings/team'}<Team />
      {:else if shared.path === '/settings/security'}<Security />
      {:else if shared.path === '/settings/security-log'}<SecurityLog />
      {:else if parts[0] === 'settings' && parts[1] === 'notifications'}<Notifications add={parts[2] ?? ''} />
      {:else if shared.path === '/settings/upgrades'}<Upgrades />
      {:else if shared.path === '/settings/activity'}<Activity />
      {:else if parts[0] === 'protection'}<Protection />
      {:else if parts[0] === 'settings'}<Settings tab={parts[1] ?? ''} />
      {:else}<Page title="This page does not exist" sub="The link may be old, or the address has a typing mistake.">
        <div class="flex flex-wrap gap-2"><a class="btn btn-main" href="/">Go to the dashboard</a><button class="btn" onclick={find}>Search</button></div>
      </Page>{/if}
    </div>
  </div>
  <dialog bind:this={sheet} closedby="any" aria-label="Menu" onclose={() => (shared.menu = false)} class="m-0 h-dvh max-h-none w-72 max-w-[85vw] border-r border-line text-ink">
    <Sidebar {find} />
  </dialog>
  <dialog bind:this={finder} closedby="any" aria-label="Search" class="card mx-auto mt-[12vh] overflow-hidden p-0 w-[min(34rem,calc(100vw-2rem))] text-ink">
    <form
      onsubmit={(e) => {
        e.preventDefault();
        if (places[0]) open(places[0].href);
      }}
    >
      <!-- svelte-ignore a11y_autofocus -->
      <input class="w-full bg-transparent px-4 py-3 text-base outline-none" type="search" placeholder="Go to an app, a database or a setting" aria-label="Search" autofocus bind:value={query} />
    </form>
    <ul class="rows max-h-80 overflow-auto border-t border-line">
      {#each places as p (p.href)}
        <li>
          <button class="flex w-full items-baseline justify-between gap-4 px-4 py-2.5 text-left hover:bg-sunk focus-visible:bg-sunk focus-visible:outline-none" onclick={() => open(p.href)}>
            <span class="font-medium">{p.name}</span><span class="truncate text-sm text-dim">{p.note}</span>
          </button>
        </li>
      {:else}<li class="px-4 py-3 text-dim">Nothing matches.</li>{/each}
    </ul>
  </dialog>
{/if}

<div role="status" class="pointer-events-none fixed inset-x-4 bottom-4 z-10 flex justify-center">
  {#if shared.toast}
    <p class="card pointer-events-auto max-w-lg border-edge px-4 py-3 shadow-lg {shared.toast.bad ? 'text-bad' : ''}">{shared.toast.text}</p>
  {/if}
</div>
