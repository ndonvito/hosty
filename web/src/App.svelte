<script lang="ts">
  import { api, get, whenSignedOut, type AppSummary, type Overview, type State } from './lib/api';
  import { attempt, go, links, shared } from './lib/state.svelte';
  import AppPage from './pages/App.svelte';
  import Auth from './pages/Auth.svelte';
  import Home from './pages/Home.svelte';
  import NewApp from './pages/New.svelte';
  import Protection from './pages/Protection.svelte';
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
      ready = true;
      failed = '';
    } catch (e) {
      failed = (e as Error).message;
    }
  }
  load();
  whenSignedOut(() => (shared.user = null));

  const parts = $derived(shared.path.split('/').filter(Boolean));
  const nav = [
    ['/', 'Apps'],
    ['/protection', 'Protection'],
    ['/settings', 'Settings'],
  ];
  const active = (href: string) =>
    href === '/' ? ['', 'apps', 'new'].includes(parts[0] ?? '') : shared.path.startsWith(href);

  let finder: HTMLDialogElement | undefined = $state();
  let query = $state('');
  let apps = $state<AppSummary[]>([]);
  async function find() {
    query = '';
    finder?.showModal();
    await attempt(async () => (apps = (await get<Overview>('/overview')).apps));
  }
  const places = $derived(
    [
      ...apps.map((a) => ({ name: a.name, note: a.host ?? '', href: `/apps/${a.id}` })),
      { name: 'New app', note: '', href: '/new' },
      { name: 'Protection', note: 'Blocked visitors', href: '/protection' },
      { name: 'Server settings', note: '', href: '/settings' },
      { name: 'Git connections', note: '', href: '/settings/git' },
      { name: 'Account', note: 'Password and two-factor login', href: '/settings/account' },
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
{:else if ready && !shared.user}
  <Auth {setup} ondone={load} />
{:else if ready}
  <header class="border-b border-line bg-card">
    <div class="mx-auto flex max-w-5xl flex-wrap items-center gap-x-6 px-4 sm:px-6">
      <a href="/" class="py-3 text-lg font-bold tracking-tight">hosty</a>
      <nav aria-label="Main" class="order-last flex w-full gap-5 sm:order-none sm:w-auto">
        {#each nav as [href, name] (href)}
          <a
            {href}
            aria-current={active(href) ? 'page' : undefined}
            class="border-b-2 py-3 {active(href) ? 'border-ink font-medium' : 'border-transparent text-dim hover:text-ink'}">{name}</a
          >
        {/each}
      </nav>
      <div class="ml-auto flex items-center gap-2">
        <button class="btn min-h-8 px-2.5 text-sm" onclick={find}>Search <kbd class="hidden text-dim sm:inline">Ctrl K</kbd></button>
        <button
          class="btn min-h-8 px-2.5 text-sm"
          onclick={() => attempt(async () => { await api('POST', '/logout'); shared.user = null; })}>Sign out</button
        >
      </div>
    </div>
  </header>
  <main class="mx-auto max-w-5xl px-4 py-8 sm:px-6">
    {#if parts.length === 0}<Home />
    {:else if parts[0] === 'new'}<NewApp />
    {:else if parts[0] === 'apps' && parts[1]}
      {#key parts[1]}<AppPage id={parts[1]} tab={parts[2] ?? ''} />{/key}
    {:else if parts[0] === 'protection'}<Protection />
    {:else if parts[0] === 'settings'}<Settings tab={parts[1] ?? ''} />
    {:else}
      <h1>Page not found</h1>
      <p class="mt-2"><a class="link" href="/">Go to your apps</a></p>
    {/if}
  </main>
  <dialog bind:this={finder} closedby="any" aria-label="Search" class="card mx-auto mt-[12vh] w-[min(34rem,calc(100vw-2rem))] text-ink">
    <form
      onsubmit={(e) => {
        e.preventDefault();
        if (places[0]) open(places[0].href);
      }}
    >
      <!-- svelte-ignore a11y_autofocus -->
      <input class="w-full bg-transparent px-4 py-3.5 text-base outline-none" type="search" placeholder="Go to an app or a setting" aria-label="Search" autofocus bind:value={query} />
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
