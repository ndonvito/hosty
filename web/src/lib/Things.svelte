<script lang="ts">
  import Box from '@lucide/svelte/icons/box';
  import Boxes from '@lucide/svelte/icons/boxes';
  import DatabaseIcon from '@lucide/svelte/icons/database';
  import type { AppSummary, Database } from './api';
  import { databaseHealth, engines, health } from './deployment';
  import { ago, repoName } from './format';
  import ServiceMenu from './ServiceMenu.svelte';
  import Status from './Status.svelte';

  /** Apps and databases side by side. Fills a flush Frame. */
  let { apps, databases, onchange }: { apps: AppSummary[]; databases: Database[]; onchange: () => unknown } = $props();
</script>

<!-- Lines instead of gaps: the outermost ones lie outside and are cut off. -->
<ul class="-mr-px -mb-px grid sm:grid-cols-2 xl:grid-cols-3">
  {#each apps as a (a.id)}
    <li class="relative flex flex-col gap-4 border-r border-b border-line p-4 hover:bg-sunk/60">
      <div class="flex items-start gap-3">
        <span class="tile size-9 rounded-lg [&>svg]:size-4">{#if a.source_kind === 'compose'}<Boxes />{:else}<Box />{/if}</span>
        <div class="min-w-0 flex-1">
          <a href="/apps/{a.id}" class="block truncate font-medium after:absolute after:inset-0 focus-visible:outline-none focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-main">{a.name}</a>
          <p class="truncate text-[0.8125rem] text-dim">{a.source_kind === 'git' ? `${repoName(a.repo_url)} (${a.branch})` : a.image || 'Compose file'}</p>
        </div>
        <div class="-mt-1 -mr-1.5"><ServiceMenu kind="app" id={a.id} name={a.name} project={a.project_id} running={a.desired === 'running'} ready={a.deployed} data={!!a.volumes || a.source_kind === 'compose'} url={a.host ? `${a.https ? 'https' : 'http'}://${a.host}` : undefined} {onchange} /></div>
      </div>
      <p class="truncate text-[0.8125rem]">
        {#if a.host}<a class="link relative z-1" href="{a.https ? 'https' : 'http'}://{a.host}" target="_blank" rel="noreferrer">{a.host}</a>{:else}<span class="text-dim">No domain</span>{/if}
      </p>
      <div class="mt-auto flex items-center justify-between gap-2">
        <p class="truncate text-xs text-dim">{a.latest ? a.latest.status === 'failed' && a.up ? `Last deploy failed ${ago(a.latest.created_at)}` : ago(a.latest.created_at) : ''}</p>
        <Status {...health(a, a.latest?.status)} />
      </div>
    </li>
  {/each}
  {#each databases as x (x.id)}
    <li class="relative flex flex-col gap-4 border-r border-b border-line p-4 hover:bg-sunk/60">
      <div class="flex items-start gap-3">
        <span class="tile size-9 rounded-lg [&>svg]:size-4"><DatabaseIcon /></span>
        <div class="min-w-0 flex-1">
          <a href="/databases/{x.id}" class="block truncate font-medium after:absolute after:inset-0 focus-visible:outline-none focus-visible:after:outline-2 focus-visible:after:-outline-offset-2 focus-visible:after:outline-main">{x.name}</a>
          <p class="truncate text-[0.8125rem] text-dim">{engines[x.engine] ?? x.engine} {x.version}</p>
        </div>
        <div class="-mt-1 -mr-1.5"><ServiceMenu kind="database" id={x.id} name={x.name} project={x.project_id} running={x.desired === 'running'} ready={x.state !== 'creating'} data {onchange} /></div>
      </div>
      <div class="mt-auto flex items-center justify-between gap-2"><p class="truncate text-xs text-dim">{x.public_port ? `Open on port ${x.public_port}` : 'Private'}</p><Status {...databaseHealth(x)} /></div>
    </li>
  {/each}
</ul>
