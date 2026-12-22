<script lang="ts">
  import { api, get } from '../lib/api';
  import { formatEnv, parseEnv } from '../lib/format';
  import Frame from '../lib/Frame.svelte';
  import { attempt } from '../lib/state.svelte';

  let { id, apply, canApply }: { id: string; apply: () => Promise<unknown>; canApply: boolean } = $props();
  let text = $state<string>();
  let saved = $state('');
  let show = $state(false);
  let busy = $state(false);
  $effect(() => {
    attempt(async () => {
      saved = text = formatEnv(await get(`/apps/${id}/env`));
      // Nothing to hide yet, and hiding while someone types would be confusing.
      show = !text;
    });
  });
  const count = $derived(Object.keys(parseEnv(text ?? '')).length);
  async function save(restart: boolean) {
    busy = true;
    const ok = await attempt(async () => {
      await api('PUT', `/apps/${id}/env`, parseEnv(text ?? ''));
      saved = text ?? '';
    }, restart ? undefined : 'Saved. The next deployment uses these values.');
    if (ok && restart) await apply();
    busy = false;
  }
</script>

{#if text !== undefined}
  <Frame title="Variables" main>
    {#snippet actions()}
      <button class="btn" aria-pressed={show} onclick={() => (show = !show)}>{show ? 'Hide values' : 'Show values'}</button>
      <button class="btn {canApply ? '' : 'btn-main'}" disabled={busy || text === saved} onclick={() => save(false)}>{canApply ? 'Save only' : 'Save'}</button>
      {#if canApply}<button class="btn btn-main" disabled={busy || text === saved} onclick={() => save(true)}>Save and restart</button>{/if}
    {/snippet}
    <div class="flex flex-col gap-3">
      <label for="env" class="font-medium">One per line</label>
    {#if show}
      <textarea id="env" class="input min-h-72 py-2.5 font-mono text-sm leading-relaxed" placeholder={'DATABASE_URL=postgres://...\nAPI_KEY=...'} spellcheck="false" bind:value={text}></textarea>
    {:else}
      <div class="input min-h-72 overflow-auto py-2.5 font-mono text-sm leading-relaxed">
        {#each Object.keys(parseEnv(text)) as k (k)}<div>{k}=<span class="text-dim">••••••••</span></div>{/each}
      </div>
    {/if}
    <p class="hint">{count} {count === 1 ? 'variable' : 'variables'}. Hosty also sets PORT unless you do. Values used while building, such as VITE_ ones, need a full deployment.</p>
    </div>
  </Frame>
{/if}
