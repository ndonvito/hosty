<script lang="ts">
  import { api, get } from './api';
  import Copy from './Copy.svelte';
  import Dialog from './Dialog.svelte';
  import { ago } from './format';
  import Frame from './Frame.svelte';
  import Select from './Select.svelte';
  import { attempt } from './state.svelte';

  interface Token { id: string; name: string; read_only: boolean; created_at: number; last_used: number }
  let tokens = $state<Token[]>();
  const load = () => attempt(async () => (tokens = await get<Token[]>('/account/tokens')));
  load();

  let add: Dialog;
  let drop: Dialog;
  let chosen = $state<Token>();
  let name = $state('');
  let access = $state('read');
  let password = $state('');
  let made = $state('');

  const address = `${location.origin}/mcp`;
  // Without a domain the panel has a certificate of its own, which assistants refuse.
  const bare = /^[\d.]+$|^\[/.test(location.hostname);
  const command = $derived(`claude mcp add --transport http hosty ${address} --header "Authorization: Bearer ${made}"`);
</script>

<Frame title="AI assistants" sub="Claude and other assistants can read and manage your apps over MCP, as far as your role allows." flush>
  {#snippet actions()}<button class="btn" onclick={() => { name = password = ''; access = 'read'; add.open(); }}>Create token</button>{/snippet}
  <div class="flex flex-col gap-2 border-b border-line px-4 py-3.5">
    <p class="flex flex-wrap items-center gap-3"><span class="text-dim">Server address</span><span class="font-mono text-[0.8125rem] wrap-anywhere">{address}</span><Copy value={address} /></p>
    {#if bare}<p class="hint text-warn">Assistants do not accept the certificate of this address. Give the panel a domain under Server settings and connect through it.</p>{/if}
    {#if made}
      <!-- The list may be far down the page, and the token is shown only once. -->
      <div class="note mt-1 flex scroll-my-20 flex-col gap-2" {@attach (el: Element) => el.scrollIntoView({ block: 'nearest' })}>
        <p class="font-medium">Your new token. It is shown only now.</p>
        <p class="flex flex-wrap items-center gap-3"><span class="font-mono text-[0.8125rem] wrap-anywhere">{made}</span><Copy value={made} label="Copy token" /><Copy value={command} label="Copy Claude Code command" /></p>
      </div>
    {/if}
  </div>
  <ul class="rows">
    {#each tokens ?? [] as t (t.id)}
      <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
        <div class="min-w-0"><p class="font-medium wrap-anywhere">{t.name}</p><p class="text-[0.8125rem] text-dim">{t.read_only ? 'Read only' : 'Full access'} · {t.last_used ? `used ${ago(t.last_used)}` : 'never used'}</p></div>
        <button class="btn" onclick={() => { chosen = t; drop.open(); }}>Remove</button>
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">{tokens ? 'No tokens.' : 'Loading'}</li>{/each}
  </ul>
</Frame>

<Dialog bind:this={add} title="Create token" action="Create token" onsubmit={async () => {
  made = (await api<{ token: string }>('POST', '/account/tokens', { name, read_only: access === 'read', password })).token;
  await load();
}}>
  <div class="field"><label for="token-name">Name</label><input class="input" id="token-name" required maxlength="60" autocomplete="off" placeholder="Claude on my laptop" bind:value={name} /></div>
  <div class="field">
    <label for="token-access">Access</label>
    <Select id="token-access" options={[{ value: 'read', label: 'Read only' }, { value: 'full', label: 'Full: the assistant can change things' }]} bind:value={access} />
    <p class="hint">Deleting apps or data, secrets, people and the server itself always stay in the browser. Logs can hold text written by strangers, which may try to steer an assistant.</p>
  </div>
  <div class="field"><label for="token-password">Your password</label><input class="input" id="token-password" type="password" required autocomplete="current-password" bind:value={password} /></div>
</Dialog>
<Dialog bind:this={drop} bad title="Remove {chosen?.name}?" action="Remove token" onsubmit={async () => { await api('DELETE', `/account/tokens/${chosen?.id}`); made = ''; await load(); }}>
  <p>Assistants using it lose access at once.</p>
</Dialog>
