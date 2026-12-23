<script lang="ts">
  import { shared } from './state.svelte';
  /** The things that can be created. `into` is the project. */
  let { into }: { into: string } = $props();
  const tabs = $derived(([['/new', 'App'], ['/templates', 'Template'], ['/new-database', 'Database']] as const).map(([p, name]) => ({ name, href: into ? `${p}/${into}` : p, on: shared.path.split('/')[1] === p.slice(1) })));
</script>

<!-- The line is a shadow: anything reaching over the edge would make this scroll up and down. -->
<nav aria-label="What to create" class="flex gap-1 overflow-x-auto [scrollbar-width:none] shadow-[inset_0_-1px_var(--color-line)]">
  {#each tabs as t (t.name)}<a href={t.href} aria-current={t.on ? 'page' : undefined} class="border-b-2 px-3 -outline-offset-2 pt-1 pb-2.5 whitespace-nowrap {t.on ? 'border-main font-medium' : 'border-transparent text-dim hover:text-ink'}">{t.name}</a>{/each}
</nav>
