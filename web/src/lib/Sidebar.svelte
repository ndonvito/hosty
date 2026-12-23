<script lang="ts">
  import Activity from '@lucide/svelte/icons/activity';
  import Archive from '@lucide/svelte/icons/archive';
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import Box from '@lucide/svelte/icons/box';
  import Bell from '@lucide/svelte/icons/bell';
  import ChartLine from '@lucide/svelte/icons/chart-line';
  import CircleArrowUp from '@lucide/svelte/icons/circle-arrow-up';
  import Clock from '@lucide/svelte/icons/clock';
  import Cloud from '@lucide/svelte/icons/cloud';
  import Cpu from '@lucide/svelte/icons/cpu';
  import DatabaseIcon from '@lucide/svelte/icons/database';
  import FolderKanban from '@lucide/svelte/icons/folder-kanban';
  import GitBranch from '@lucide/svelte/icons/git-branch';
  import Globe from '@lucide/svelte/icons/globe';
  import Hammer from '@lucide/svelte/icons/hammer';
  import Gauge from '@lucide/svelte/icons/gauge';
  import HardDrive from '@lucide/svelte/icons/hard-drive';
  import History from '@lucide/svelte/icons/history';
  import LayoutDashboard from '@lucide/svelte/icons/layout-dashboard';
  import LayoutGrid from '@lucide/svelte/icons/layout-grid';
  import LogOut from '@lucide/svelte/icons/log-out';
  import PanelLeftClose from '@lucide/svelte/icons/panel-left-close';
  import PanelLeftOpen from '@lucide/svelte/icons/panel-left-open';
  import Rocket from '@lucide/svelte/icons/rocket';
  import ScrollText from '@lucide/svelte/icons/scroll-text';
  import Search from '@lucide/svelte/icons/search';
  import Settings from '@lucide/svelte/icons/settings';
  import Shield from '@lucide/svelte/icons/shield';
  import ShieldAlert from '@lucide/svelte/icons/shield-alert';
  import ShieldCheck from '@lucide/svelte/icons/shield-check';
  import Sliders from '@lucide/svelte/icons/sliders-horizontal';
  import Terminal from '@lucide/svelte/icons/terminal';
  import User from '@lucide/svelte/icons/user-round';
  import Users from '@lucide/svelte/icons/users-round';
  import Variable from '@lucide/svelte/icons/variable';
  import type { Component } from 'svelte';
  import { api } from './api';
  import Picker from './Picker.svelte';
  import { attempt, can, go, setNarrow, shared } from './state.svelte';

  /** `fold`: offer to show only the icons, which is what `narrow` does. */
  let { find, narrow = false, fold = false }: { find: () => void; narrow?: boolean; fold?: boolean } = $props();
  type Item = [href: string, name: string, icon: Component];
  const parts = $derived(shared.path.split('/').filter(Boolean));
  const inApp = $derived(parts[0] === 'apps' && !!parts[1]);
  const inData = $derived(parts[0] === 'databases' && !!parts[1]);
  const groups = $derived.by((): [string, Item[]][] => {
    const some = (on: boolean, ...i: Item[]) => (on ? i : []);
    if (inData) {
      const a = `/databases/${parts[1]}`;
      return [
        ['', [[a, 'General', LayoutGrid], ...some(can.deploy, [`${a}/settings`, 'Settings', Sliders])]],
        ['Data', [[`${a}/backups`, 'Backups', Archive]]],
        ['Observe', [[`${a}/monitoring`, 'Monitoring', Gauge], [`${a}/logs`, 'Logs', ScrollText], ...some(can.deploy, [`${a}/terminal`, 'Terminal', Terminal])]],
      ];
    }
    if (!inApp)
      return [
        ['', [['/', 'Dashboard', LayoutDashboard], ['/projects', 'Projects', FolderKanban], ['/analytics', 'Analytics', ChartLine], ...some(can.whole, ['/monitoring', 'Monitoring', Gauge])]],
        ['Infrastructure', [
          ...some(can.whole, ['/protection', 'Protection', Shield]),
          ...some(can.admin, ['/backups', 'Backups', Archive]),
          ...some(can.whole, ['/settings/git', 'Git connections', GitBranch]),
          ...some(can.admin, ['/settings/cloudflare', 'Cloudflare', Cloud]),
        ]],
        ['Manage', [
          ...some(can.whole, ['/settings', 'Server settings', Settings]),
          ...some(can.admin, ['/settings/security', 'Security', ShieldCheck], ['/settings/security-log', 'Security log', ShieldAlert], ['/settings/upgrades', 'Upgrades', History], ['/settings/notifications', 'Notifications', Bell], ['/settings/team', 'Team', Users], ['/settings/activity', 'Activity', Activity]),
          ['/settings/account', 'Account', User],
        ]],
      ].filter((g): g is [string, Item[]] => g[1].length > 0);
    const a = `/apps/${parts[1]}`;
    const edit = (...i: Item[]) => (can.deploy ? i : []);
    // Commands in a Compose app may reach the server's own files.
    const command = (...i: Item[]) => (can.admin || !shared.app?.compose ? edit(...i) : []);
    return [
      ['', [[a, 'General', LayoutGrid]]],
      ['Configuration', [
        ...edit([`${a}/source`, 'Source and build', Hammer]),
        [`${a}/domains`, 'Domains', Globe],
        ...edit([`${a}/variables`, 'Environment variables', Variable]),
        [`${a}/storage`, 'Storage', HardDrive],
        ...command([`${a}/crons`, 'Cron jobs', Clock]),
        ...edit([`${a}/resources`, 'Health and resources', Cpu], [`${a}/protection`, 'Protection', Shield], [`${a}/advanced`, 'Advanced', Sliders]),
      ]],
      ['Deploy', [[`${a}/deployments`, 'Deployments', Rocket]]],
      ['Observe', [[`${a}/analytics`, 'Analytics', ChartLine], [`${a}/monitoring`, 'Monitoring', Gauge], [`${a}/logs`, 'Logs', ScrollText], ...command([`${a}/terminal`, 'Terminal', Terminal])]],
    ];
  });
  const active = (href: string) => shared.path === href || (href === '/projects' && parts[0] === 'projects') || (href === '/settings/notifications' && shared.path.startsWith(href)) || (href === '/' && ['new', 'templates', 'new-database'].includes(parts[0]));

  const projects = $derived([{ value: '', label: 'All projects' }, ...(shared.overview?.projects ?? []).map((p) => ({ value: p.id, label: p.name }))]);
  /** The project this page belongs to: empty for pages about all of them, undefined while unknown. */
  const project = $derived.by(() => {
    const [page, id] = parts;
    if (!id) return '';
    if (page === 'apps') return shared.overview?.apps.find((a) => a.id === id)?.project_id;
    if (page === 'databases') return shared.overview?.databases.find((d) => d.id === id)?.project_id;
    return ['projects', 'new', 'new-database', 'templates'].includes(page) ? id : '';
  });
  const projectName = $derived(projects.find((p) => p.value === project)?.label ?? 'Projects');

  /** The name of the icon under the pointer or with the focus. */
  let tip = $state<{ text: string; top: number } | null>(null);
  const names = (text: string) => {
    const show = (e: Event) => {
      if (!narrow) return;
      const r = (e.currentTarget as Element).getBoundingClientRect();
      tip = { text, top: r.top + r.height / 2 };
    };
    const hide = () => (tip = null);
    return { onpointerenter: show, onfocus: show, onpointerleave: hide, onblur: hide, onclick: hide };
  };
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (tip = null)} />
<div class="flex h-full flex-col bg-side">
  <div class="flex items-center gap-1 pt-3.5 pb-3 {narrow ? 'flex-col px-2' : 'px-2'}">
    <div class="min-w-0 {narrow ? '' : 'flex-1'}">
      <Picker search label="Project" placeholder="Projects" icon={FolderKanban} compact={narrow} extra={names(projectName)} options={projects} chosen={project === undefined ? [] : [project]} onpick={(id) => go(id ? `/projects/${id}` : '/projects')} />
    </div>
    {#if fold}
      {const label = $derived(narrow ? 'Expand sidebar' : 'Collapse sidebar')}
      {const n = $derived(names(label))}
      <button class="btn-icon" aria-label={label} aria-expanded={!narrow} title={narrow ? undefined : label} {...n} onclick={() => { n.onclick(); setNarrow(!narrow); }}>{#if narrow}<PanelLeftOpen />{:else}<PanelLeftClose />{/if}</button>
    {/if}
  </div>
  <div class={narrow ? 'flex justify-center' : 'px-2'}>
    {#if narrow}
      {const n = names('Search')}
      <button class="btn-icon" aria-label="Search" {...n} onclick={() => { n.onclick(); find(); }}><Search /></button>
    {:else}
      <button class="flex min-h-8 w-full items-center gap-2 rounded-lg border border-edge bg-sunk px-2.5 text-dim pointer-coarse:min-h-10" onclick={find}>
        <Search class="size-4" /> Search <kbd class="ml-auto rounded border border-line bg-card px-1.5 font-mono text-[0.6875rem] pointer-coarse:hidden">Ctrl K</kbd>
      </button>
    {/if}
  </div>
  <nav aria-label={inApp ? 'App' : inData ? 'Database' : 'Main'} class="flex flex-1 flex-col overflow-x-hidden overflow-y-auto px-2 pt-4 pb-6 {narrow ? 'gap-3' : 'gap-7'}" onscroll={() => (tip = null)}>
    {#if inApp || inData}
      <div class={narrow ? 'flex flex-col items-center gap-2' : '-mb-3'}>
        <a href="/" class="flex items-center gap-2 rounded-lg text-dim hover:text-ink {narrow ? 'btn-icon' : 'px-2 py-1.5'}" aria-label={narrow ? 'Dashboard' : undefined} {...names('Dashboard')}><ArrowLeft class="size-4" />{#if !narrow}Dashboard{/if}</a>
        {#if !narrow}
          <div class="flex items-center gap-2.5 px-1.5 pt-2 pb-1">
            <span class="tile tile-on">{#if inData}<DatabaseIcon />{:else}<Box />{/if}</span>
            <div class="min-w-0"><p class="truncate font-medium">{shared.app?.name ?? ''}</p><p class="truncate text-xs text-dim">{shared.app?.project ?? ''}</p></div>
          </div>
        {/if}
      </div>
    {/if}
    {#each groups as [group, items], i (group)}
      <div>
        {#if narrow}{#if i > 0 || inApp || inData}<div class="mx-2 mb-3 border-t border-line"></div>{/if}
        {:else if group}<p class="px-2 pb-2 text-xs text-dim">{group}</p>{/if}
        <ul class="flex flex-col gap-0.5" aria-label={group || undefined}>
          {#each items as [href, name, Icon] (href)}
            <li>
              <a {href} aria-current={active(href) ? 'page' : undefined} aria-label={narrow ? name : undefined} {...names(name)}
                class="flex min-h-8.5 items-center gap-2.5 rounded-lg px-1.5 -outline-offset-2 pointer-coarse:min-h-10 {narrow ? 'justify-center' : ''} {active(href) ? 'bg-on font-medium' : 'hover:bg-on/60'}">
                <span class="tile {active(href) ? 'tile-on' : ''}"><Icon /></span>{#if !narrow}<span class="truncate">{name}</span>{/if}
              </a>
            </li>
          {/each}
        </ul>
      </div>
    {/each}
  </nav>
  {#if shared.upgrade && can.admin}
    <div class="px-2 pb-3">
      <a href="/settings/upgrades" aria-label={narrow ? `Upgrade hosty to ${shared.upgrade}` : undefined} {...names(`Upgrade hosty to ${shared.upgrade}`)}
        class="flex min-h-8.5 items-center gap-2.5 rounded-lg border border-main/30 bg-main/12 text-main-text hover:bg-main/20 pointer-coarse:min-h-10 [&>svg]:size-4 [&>svg]:flex-none {narrow ? 'justify-center' : 'px-2.5'}">
        <CircleArrowUp />{#if !narrow}<span class="truncate font-medium">Upgrade to {shared.upgrade}</span>{/if}
      </a>
    </div>
  {/if}
  <div class="flex items-center gap-2.5 border-t border-line py-3 {narrow ? 'justify-center' : 'px-3.5'}">
    {#if !narrow}
      <span class="flex size-7 flex-none items-center justify-center rounded-lg bg-main/15 text-xs font-semibold text-main-text uppercase" aria-hidden="true">{shared.user?.email.slice(0, 2)}</span>
      <div class="min-w-0 flex-1"><p class="truncate text-[0.8125rem] font-medium">{shared.user?.email}</p><p class="text-xs text-dim capitalize">{shared.user?.role}</p></div>
    {/if}
    <button class="btn-icon" aria-label="Sign out" title={narrow ? undefined : 'Sign out'} {...names('Sign out')} onclick={() => attempt(async () => { await api('POST', '/logout'); shared.user = null; })}><LogOut /></button>
  </div>
</div>
{#if narrow && tip}
  <div class="pointer-events-none fixed left-[4.125rem] z-30 -translate-y-1/2 rounded-lg border border-line bg-card px-2.5 py-1 text-[0.8125rem] font-medium whitespace-nowrap shadow-md" style:top="{tip.top}px" aria-hidden="true">{tip.text}</div>
{/if}
