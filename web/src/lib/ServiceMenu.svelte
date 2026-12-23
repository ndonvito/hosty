<script lang="ts">
  import ExternalLink from '@lucide/svelte/icons/external-link';
  import Play from '@lucide/svelte/icons/play';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import Square from '@lucide/svelte/icons/square';
  import Trash from '@lucide/svelte/icons/trash-2';
  import { api } from './api';
  import Menu, { type Item } from './Menu.svelte';
  import Remove from './Remove.svelte';
  import { attempt, can } from './state.svelte';

  /** What can be done with an app or a database, wherever it is shown. */
  let { kind, id, name, project, running, ready, data, url, onchange, ondelete = onchange }: {
    kind: 'app' | 'database'; id: string; name: string; project: string;
    /** Whether it is meant to run. */
    running: boolean;
    /** Whether it can be started and stopped at all. */
    ready: boolean;
    data: boolean; url?: string;
    onchange: () => unknown; ondelete?: () => unknown;
  } = $props();
  let remove: Remove;
  const act = (a: string, done: string) => attempt(async () => { await api('POST', `/${kind}s/${id}/actions/${a}`); await onchange(); }, done);
  const items = $derived.by(() => {
    const v: Item[] = [];
    if (url) v.push({ text: 'Open', icon: ExternalLink, href: url });
    if (can.deploy && ready) {
      if (running) v.push({ text: 'Restart', icon: RotateCw, run: () => act('restart', `${name} ${kind === 'app' ? 'was restarted' : 'is restarting'}`) }, { text: 'Stop', icon: Square, run: () => act('stop', `${name} was stopped`) });
      else v.push({ text: 'Resume', icon: Play, run: () => act('start', `${name} is running again`) });
    }
    if (can.remove(project)) v.push({ text: 'Delete', icon: Trash, bad: true, run: () => remove.open() });
    return v;
  });
</script>

<Menu label="Actions for {name}" {items} />
<Remove bind:this={remove} {kind} {id} {name} {data} ondone={ondelete} />
