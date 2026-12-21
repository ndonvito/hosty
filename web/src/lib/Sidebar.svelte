<script lang="ts">
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import Box from '@lucide/svelte/icons/box';
  import Cpu from '@lucide/svelte/icons/cpu';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Globe from '@lucide/svelte/icons/globe';
  import Hammer from '@lucide/svelte/icons/hammer';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import LayoutDashboard from '@lucide/svelte/icons/layout-dashboard';
  import LayoutGrid from '@lucide/svelte/icons/layout-grid';
  import LogOut from '@lucide/svelte/icons/log-out';
  import Rocket from '@lucide/svelte/icons/rocket';
  import ScrollText from '@lucide/svelte/icons/scroll-text';
  import Search from '@lucide/svelte/icons/search';
  import Settings from '@lucide/svelte/icons/settings';
  import Shield from '@lucide/svelte/icons/shield';
  import Sliders from '@lucide/svelte/icons/sliders-horizontal';
  import User from '@lucide/svelte/icons/user-round';
  import Variable from '@lucide/svelte/icons/variable';
  import type { Component } from 'svelte';
  import { api } from './api';
  import { attempt, can, shared } from './state.svelte';

  let { find }: { find: () => void } = $props();
  type Item = [href: string, name: string, icon: Component];
  const parts = $derived(shared.path.split('/').filter(Boolean));
  const inApp = $derived(parts[0] === 'apps' && !!parts[1]);
  const groups = $derived.by((): [string, Item[]][] => {
    if (!inApp)
      return [
        ['', [['/', 'Dashboard', LayoutDashboard]]],
        ['Infrastructure', [['/protection', 'Protection', Shield], ['/settings/git', 'Git connections', GitBranch]]],
        ['Manage', [['/settings', 'Server settings', Settings], ['/settings/account', 'Account', User]]],
      ];
    const a = `/apps/${parts[1]}`;
    const edit = (...i: Item[]) => (can.deploy ? i : []);
    return [
      ['', [[a, 'General', LayoutGrid]]],
      ['Configuration', [
        ...edit([`${a}/source`, 'Source and build', Hammer]),
        [`${a}/domains`, 'Domains', Globe],
        ...edit([`${a}/variables`, 'Environment variables', Variable]),
        [`${a}/storage`, 'Storage', HardDrive],
        ...edit([`${a}/resources`, 'Health and resources', Cpu], [`${a}/protection`, 'Protection', Shield], [`${a}/advanced`, 'Advanced', Sliders]),
      ]],
      ['Deploy', [[`${a}/deployments`, 'Deployments', Rocket]]],
      ['Observe', [[`${a}/logs`, 'Logs', ScrollText]]],
    ];
  });
  const active = (href: string) => shared.path === href || (href === '/' && parts[0] === 'new');
</script>

<div class="flex h-full flex-col bg-side">
  <a href="/" class="flex items-center gap-2.5 px-3.5 pt-4 pb-3.5">
    <img src="/icon.svg" alt="" class="size-7" />
    <span class="font-semibold">hosty</span><span class="font-mono text-[0.6875rem] text-dim">v{shared.version}</span>
  </a>
  <div class="px-2">
    <button class="flex min-h-8 w-full items-center gap-2 rounded-lg border border-edge bg-sunk px-2.5 text-dim pointer-coarse:min-h-10" onclick={find}>
      <Search class="size-4" /> Search <kbd class="ml-auto rounded border border-line bg-card px-1.5 font-mono text-[0.6875rem] pointer-coarse:hidden">Ctrl K</kbd>
    </button>
  </div>
  <nav aria-label={inApp ? 'App' : 'Main'} class="flex-1 overflow-y-auto px-2 py-2.5">
    {#if inApp}
      <a href="/" class="flex items-center gap-2 rounded-lg px-2 py-1.5 text-dim hover:text-ink"><ArrowLeft class="size-4" /> Dashboard</a>
      <div class="flex items-center gap-2.5 px-1.5 pt-1.5 pb-3">
        <span class="tile tile-on"><Box /></span>
        <div class="min-w-0"><p class="truncate font-medium">{shared.app?.name ?? ''}</p><p class="truncate text-xs text-dim">{shared.app?.project ?? ''}</p></div>
      </div>
    {/if}
    {#each groups as [group, items] (group)}
      {#if group}<p class="px-2 pt-3 pb-1 text-xs text-dim">{group}</p>{/if}
      <ul class="flex flex-col gap-0.5">
        {#each items as [href, name, Icon] (href)}
          <li>
            <a {href} aria-current={active(href) ? 'page' : undefined}
              class="flex min-h-8.5 items-center gap-2.5 rounded-lg px-1.5 pointer-coarse:min-h-10 {active(href) ? 'bg-on font-medium' : 'hover:bg-on/60'}">
              <span class="tile {active(href) ? 'tile-on' : ''}"><Icon /></span>{name}
            </a>
          </li>
        {/each}
      </ul>
    {/each}
  </nav>
  <div class="flex items-center gap-2.5 border-t border-line px-3.5 py-3">
    <span class="flex size-7 flex-none items-center justify-center rounded-lg bg-main/15 text-xs font-semibold text-main-text uppercase" aria-hidden="true">{shared.user?.email.slice(0, 2)}</span>
    <div class="min-w-0 flex-1"><p class="truncate text-[0.8125rem] font-medium">{shared.user?.email}</p><p class="text-xs text-dim capitalize">{shared.user?.role}</p></div>
    <button class="btn-icon" aria-label="Sign out" title="Sign out" onclick={() => attempt(async () => { await api('POST', '/logout'); shared.user = null; })}><LogOut /></button>
  </div>
</div>
