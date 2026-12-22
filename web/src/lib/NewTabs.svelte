<script lang="ts">
  import { shared } from './state.svelte';
  /** The things that can be created. `into` is the project. */
  let { into }: { into: string } = $props();
  const tabs = $derived(([['/new', 'App'], ['/templates', 'Ready-made app'], ['/new-database', 'Database']] as const).map(([p, name]) => ({ name, href: into ? `${p}/${into}` : p, on: shared.path.split('/')[1] === p.slice(1) })));
</script>

<nav aria-label="What to create" class="flex gap-1 overflow-x-auto border-b border-line">
  {#each tabs as t (t.name)}<a href={t.href} aria-current={t.on ? 'page' : undefined} class="-mb-px border-b-2 px-3 pt-1 pb-2.5 whitespace-nowrap {t.on ? 'border-main font-medium' : 'border-transparent text-dim hover:text-ink'}">{t.name}</a>{/each}
</nav>
