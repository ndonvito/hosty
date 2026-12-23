<script lang="ts">
  import { api } from './api';
  import Dialog from './Dialog.svelte';
  import { say } from './state.svelte';

  /** Deletes an app, a database or a whole project. Asks to type the name only when data is lost. */
  let { kind, id, name, data, holds = '', ondone }: {
    kind: 'app' | 'database' | 'project'; id: string; name: string;
    /** Whether there may be data to keep. */
    data: boolean;
    /** What a project contains, in words. */
    holds?: string;
    ondone: () => unknown;
  } = $props();
  let dialog: Dialog;
  let wipe = $state(false);
  let typed = $state('');
  export function open() {
    wipe = false;
    typed = '';
    dialog.open();
  }
  const exactly = $derived(name.replace(/[\\^$.*+?()[\]{}|/]/g, '\\$&'));
</script>

<Dialog bind:this={dialog} bad title="Delete {name}?" action="Delete {kind}" onsubmit={async () => {
  await api('DELETE', `/${kind}s/${id}?delete_data=${wipe}`);
  say(`${name} was deleted`);
  await ondone();
}}>
  {#if kind === 'project'}<p>{#if holds}Everything in it stops and is deleted: <strong>{holds}</strong>.{:else}It is empty, so nothing else is deleted.{/if}</p>
  {:else if kind === 'app'}<p>The app stops, and its domains, variables and deployments are deleted.</p>
  {:else}<p>Apps that use this database stop working.</p>{/if}
  {#if data}
    <label class="flex items-start gap-2.5"><input class="mt-1" type="checkbox" bind:checked={wipe} /><span>Also delete the data<span class="hint block">Otherwise it stays on the server, listed under Kept data in the server settings. Backups stay either way.</span></span></label>
    {#if wipe}
      <div class="field"><label for="{id}-type">The data cannot be brought back. Type <strong>{name}</strong> to confirm.</label><input class="input" id="{id}-type" required pattern={exactly} title={name} autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={typed} /></div>
    {/if}
  {/if}
</Dialog>
