<script lang="ts">
  import Pencil from '@lucide/svelte/icons/pencil';
  import Trash from '@lucide/svelte/icons/trash-2';
  import type { AppSummary, Database, Project } from './api';
  import { count } from './format';
  import Menu, { type Item } from './Menu.svelte';
  import Remove from './Remove.svelte';
  import { can } from './state.svelte';

  let { project, apps, databases, onrename, ondelete }: { project: Project; apps: AppSummary[]; databases: Database[]; onrename: () => void; ondelete: () => unknown } = $props();
  let remove: Remove;
  const items = $derived.by(() => {
    const v: Item[] = [];
    if (can.admin) v.push({ text: 'Rename', icon: Pencil, run: onrename });
    if (can.remove(project.id)) v.push({ text: 'Delete', icon: Trash, bad: true, run: () => remove.open() });
    return v;
  });
  const domains = $derived(apps.reduce((n, a) => n + a.domains, 0));
  const holds = $derived([apps.length && count(apps.length, 'app'), databases.length && count(databases.length, 'database'), domains && count(domains, 'domain')].filter(Boolean).join(', '));
  const data = $derived(!!databases.length || apps.some((a) => a.volumes || a.source_kind === 'compose'));
</script>

<Menu label="Actions for {project.name}" {items} />
<Remove bind:this={remove} kind="project" id={project.id} name={project.name} {data} {holds} ondone={ondelete} />
