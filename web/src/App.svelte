<script lang="ts">
  import { get, whenSignedOut, type AppSummary, type Overview, type State } from './lib/api';
  import { attempt, go, links, shared } from './lib/state.svelte';
  import AppPage from './pages/App.svelte';
  import Auth from './pages/Auth.svelte';
  import Home from './pages/Home.svelte';
  import NewApp from './pages/New.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import Page from './lib/Page.svelte';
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
  let sheet: HTMLDialogElement | undefined = $state();
  $effect(() => {
    if (shared.menu) sheet?.showModal();
    else sheet?.close();
  });

  let finder: HTMLDialogElement | undefined = $state();
  let query = $state('');
  let apps = $state<AppSummary[]>([]);
  async function find() {
    query = '';
    sheet?.close();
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
  <div class="lg:grid lg:grid-cols-[16rem_minmax(0,1fr)]">
    <aside class="sticky top-0 hidden h-dvh border-r border-line lg:block"><Sidebar {find} /></aside>
    <div class="min-w-0">
      {#if parts.length === 0}<Home />
      {:else if parts[0] === 'new'}<NewApp into={parts[1] ?? ''} />
      {:else if parts[0] === 'apps' && parts[1]}
        {#key parts[1]}<AppPage id={parts[1]} tab={parts[2] ?? ''} />{/key}
      {:else if parts[0] === 'protection'}<Protection />
      {:else if parts[0] === 'settings'}<Settings tab={parts[1] ?? ''} />
      {:else}<Page title="Page not found"><p><a class="link" href="/">Go to your apps</a></p></Page>{/if}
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
      <input class="w-full bg-transparent px-4 py-3 text-base outline-none" type="search" placeholder="Go to an app or a setting" aria-label="Search" autofocus bind:value={query} />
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
