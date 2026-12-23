<script lang="ts">
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import Play from '@lucide/svelte/icons/play';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import Square from '@lucide/svelte/icons/square';
  import Crons from '../app/Crons.svelte';
  import Deployments from '../app/Deployments.svelte';
  import Domains from '../app/Domains.svelte';
  import General from '../app/General.svelte';
  import Options from '../app/Options.svelte';
  import Storage from '../app/Storage.svelte';
  import Variables from '../app/Variables.svelte';
  import { ApiError, api, get, type Detail } from '../lib/api';
  import { health } from '../lib/deployment';
  import { repoName } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import History from '../lib/History.svelte';
  import Log from '../lib/Log.svelte';
  import Page from '../lib/Page.svelte';
  import Redeploy from '../lib/Redeploy.svelte';
  import Report from '../lib/Report.svelte';
  import { attempt, can, go, poll, say, shared } from '../lib/state.svelte';
  import ServiceMenu from '../lib/ServiceMenu.svelte';
  import Status from '../lib/Status.svelte';
  import Terminal from '../lib/Terminal.svelte';

  let { id, tab }: { id: string; tab: string } = $props();
  let d = $state<Detail>();
  let gone = $state(false);
  async function load() {
    try {
      d = await get<Detail>(`/apps/${id}`);
      shared.app = { name: d.app.name, project: d.project, compose: d.app.build_type === 'compose' || d.app.source_kind === 'compose' };
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) gone = true;
      else say((e as Error).message, true);
    }
  }
  $effect(() => {
    const stop = poll(load, 3000);
    return () => {
      stop();
      shared.app = null;
    };
  });

  const titles: Record<string, [string, string]> = {
    source: ['Source and build', 'Where the code comes from and how it is built.'],
    domains: ['Domains', 'Certificates are requested and renewed automatically.'],
    variables: ['Environment variables', 'Stored encrypted and given to the app when it starts.'],
    storage: ['Storage', 'Folders that survive deployments, restarts and rollbacks. Everything else in the container is replaced each time.'],
    resources: ['Health and resources', 'How the app starts, when it counts as ready and how much it may use.'],
    protection: ['Protection', 'How strictly visitors of this app are limited.'],
    advanced: ['Advanced', ''],
    deployments: ['Deployments', 'The last versions can be rolled back to in seconds.'],
    analytics: ['Analytics', 'Visitors of this app, counted by the server without cookies.'],
    monitoring: ['Monitoring', 'One value a minute, kept for a week.'],
    crons: ['Cron jobs', 'Commands that run inside the app at fixed times.'],
    terminal: ['Terminal', ''],
    logs: ['Logs', 'What the app prints, live.'],
  };
  const act = (a: string, done?: string) =>
    attempt(async () => {
      await api('POST', `/apps/${id}/actions/${a}`);
      await load();
      if (a === 'deploy' || a === 'rebuild' || a === 'apply') go(`/apps/${id}/deployments`);
    }, done);
  /** The same version again. It can take a while to stop. */
  let restarting = $state(false);
  async function restart() {
    restarting = true;
    await act('restart', 'Restarted');
    restarting = false;
  }
  const compose = $derived(d?.app.source_kind === 'compose' || d?.app.build_type === 'compose');
  /** Where to go when the app is deleted: its project, or the app a preview belongs to. */
  const home = $derived(d?.app.parent_id ? `/apps/${d.app.parent_id}` : `/projects/${d?.app.project_id}`);
  const busy = $derived(d?.deployments.some((x) => x.status === 'running' || x.status === 'queued'));
  const main = $derived([...(d?.domains ?? [])].filter((x) => !x.redirect_to).sort((a, b) => +b.cert - +a.cert || +a.https - +b.https)[0]);
</script>

{#if gone}
  <Page title="This app does not exist"><p><a class="link" href="/">Go to your apps</a></p></Page>
{:else if d}
  {const [title, sub] = $derived(titles[tab] ?? [d.app.name, d.app.source_kind === 'git' ? `${repoName(d.app.repo_url)} (${d.app.branch})` : d.app.source_kind === 'compose' ? 'Compose file' : d.app.image])}
  <Page {title} {sub} crumbs={[{ name: d.project, href: `/projects/${d.app.project_id}` }, ...(titles[tab] ? [{ name: d.app.name, href: `/apps/${id}` }] : [])]}>
    {#snippet bar()}
      <Status {...health({ up: d!.up, desired: d!.app.desired, deployed: !!d!.app.container_id }, busy ? 'running' : d!.deployments[0]?.status)} />
      <div class="flex flex-wrap gap-2 sm:ml-auto">
        {#if main}<a class="btn" href="{main.cert ? 'https' : 'http'}://{main.host}" target="_blank" rel="noreferrer"><ExternalLink /> Open</a>{/if}
        {#if can.deploy}
          {#if d!.app.container_id && !busy}
            {#if d!.app.desired === 'running'}
              <button class="btn" disabled={restarting} onclick={restart}><RotateCw class={restarting ? 'motion-safe:animate-spin' : ''} /> {restarting ? 'Restarting' : 'Restart'}</button>
              <button class="btn" disabled={restarting} onclick={() => act('stop', 'Stopped')}><Square /> Stop</button>
            {:else}<button class="btn" onclick={() => act('start', 'Running again')}><Play /> Resume</button>{/if}
          {/if}
          <Redeploy text={d!.app.live_deployment ? 'Redeploy' : 'Deploy'} builds={d!.app.source_kind !== 'image'} onrun={(clear) => act(clear ? 'rebuild' : 'deploy')} />
        {/if}
        <ServiceMenu kind="app" {id} name={d!.app.name} project={d!.app.project_id} running={d!.app.desired === 'running'} ready={!!d!.app.container_id && !busy} data={!!d!.volumes.length || compose} onchange={load} ondelete={() => go(home)} />
      </div>
    {/snippet}
    {#if tab === 'logs'}
      <Frame title="Output" main flush={!!d.app.container_id}>
        {#if d.app.container_id}
          {#key d.app.container_id}<Log path="/apps/{id}/logs" live />{/key}
        {:else}<p class="text-dim">Logs appear here after the first successful deployment.</p>{/if}
      </Frame>
    {:else if tab === 'analytics'}<Report path="/apps/{id}/analytics" />
    {:else if tab === 'monitoring'}<History path="/apps/{id}/history" disk memory={d.app.mem_limit_mb ? d.app.mem_limit_mb * 1048576 : undefined} />
    {:else if tab === 'crons'}<Crons {id} />
    {:else if tab === 'terminal'}
      {const up = $derived(!!d.app.container_id && d.app.desired === 'running')}
      {#key d.app.container_id}<Terminal path={up ? `/apps/${id}/terminal` : ''} waiting={up ? '' : 'The app has to run first.'} />{/key}
    {:else if tab === 'variables'}<Variables {id} apply={() => act('apply')} canApply={!!d.app.live_deployment} />
    {:else if tab === 'domains'}<Domains {d} {load} />
    {:else if tab === 'storage'}<Storage {d} {load} apply={() => act('apply')} />
    {:else if tab === 'deployments'}<Deployments {d} {load} />
    {:else if tab === 'source' || tab === 'resources' || tab === 'protection' || tab === 'advanced'}
      {#key tab}<Options {d} {load} part={tab} />{/key}
    {:else}<General {d} address={main?.host} />{/if}
  </Page>
{/if}
