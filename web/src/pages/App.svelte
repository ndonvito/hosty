<script lang="ts">
  import Domains from '../app/Domains.svelte';
  import Options from '../app/Options.svelte';
  import Overview from '../app/Overview.svelte';
  import Storage from '../app/Storage.svelte';
  import Variables from '../app/Variables.svelte';
  import { ApiError, api, get, type Detail } from '../lib/api';
  import Log from '../lib/Log.svelte';
  import { attempt, can, go, poll, say } from '../lib/state.svelte';
  import Status from '../lib/Status.svelte';

  let { id, tab }: { id: string; tab: string } = $props();
  let d = $state<Detail>();
  let gone = $state(false);
  async function load() {
    try {
      d = await get<Detail>(`/apps/${id}`);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) gone = true;
      else say((e as Error).message, true);
    }
  }
  $effect(() => poll(load, 3000));

  const tabs = $derived([
    ['', 'Deployments'], ['logs', 'Logs'],
    ...(can.deploy ? [['variables', 'Variables']] : []),
    ['domains', 'Domains'], ['storage', 'Storage'],
    ...(can.deploy ? [['settings', 'Settings']] : []),
  ]);
  const act = (a: string, done?: string) =>
    attempt(async () => {
      await api('POST', `/apps/${id}/actions/${a}`);
      await load();
      if (a === 'deploy' || a === 'apply') go(`/apps/${id}`);
    }, done);
  const busy = $derived(d?.deployments.some((x) => x.status === 'running' || x.status === 'queued'));
  const main = $derived([...(d?.domains ?? [])].filter((x) => !x.redirect_to).sort((a, b) => +b.cert - +a.cert || +a.https - +b.https)[0]);
</script>

{#if gone}
  <h1>This app does not exist</h1>
  <p class="mt-2"><a class="link" href="/">Go to your apps</a></p>
{:else if d}
  <div class="flex flex-wrap items-start justify-between gap-4">
    <div class="min-w-0">
      <h1 class="wrap-anywhere">{d.app.name}</h1>
      <div class="mt-1.5 flex flex-wrap items-center gap-x-4 gap-y-1">
        {#if busy}<Status kind="warn" text="Deploying" />
        {:else if d.up}<Status kind="good" text="Running" />
        {:else if d.app.desired === 'stopped' && d.app.container_id}<Status kind="dim" text="Stopped" />
        {:else if d.app.container_id}<Status kind="bad" text="Down" />
        {:else}<Status kind="dim" text="Not deployed" />{/if}
        {#if main}<a class="link wrap-anywhere" href="{main.cert ? 'https' : 'http'}://{main.host}" target="_blank" rel="noreferrer">{main.host}</a>{/if}
      </div>
    </div>
    {#if can.deploy}
      <div class="flex gap-2">
        {#if d.app.container_id && !busy}
          {#if d.app.desired === 'running'}<button class="btn" onclick={() => act('stop', 'Stopped')}>Stop</button>
          {:else}<button class="btn" onclick={() => act('start', 'Started')}>Start</button>{/if}
        {/if}
        <button class="btn btn-main" onclick={() => act('deploy')}>Deploy</button>
      </div>
    {/if}
  </div>

  <nav aria-label={d.app.name} class="mt-6 mb-6 flex gap-5 overflow-x-auto border-b border-line">
    {#each tabs as [t, name] (t)}
      <a href="/apps/{id}{t && '/' + t}" aria-current={tab === t ? 'page' : undefined}
        class="-mb-px border-b-2 pb-2.5 whitespace-nowrap {tab === t ? 'border-ink font-medium' : 'border-transparent text-dim hover:text-ink'}">{name}</a>
    {/each}
  </nav>

  {#if tab === 'logs'}
    {#if d.app.container_id}
      {#key d.app.container_id}<Log path="/apps/{id}/logs" live />{/key}
    {:else}<p class="text-dim">Logs appear here after the first successful deployment.</p>{/if}
  {:else if tab === 'variables'}<Variables {id} apply={() => act('apply')} canApply={!!d.app.live_deployment} />
  {:else if tab === 'domains'}<Domains {d} {load} />
  {:else if tab === 'storage'}<Storage {d} {load} apply={() => act('apply')} />
  {:else if tab === 'settings'}<Options {d} {load} />
  {:else}<Overview {d} {load} />{/if}
{/if}
