<script lang="ts">
  import { api, get } from '../lib/api';
  import Dialog from '../lib/Dialog.svelte';
  import Frame from '../lib/Frame.svelte';
  import Page from '../lib/Page.svelte';
  import { attempt } from '../lib/state.svelte';

  interface Channel { id: string; kind: string; name: string; events: string[] }
  let channels = $state<Channel[]>();
  const load = () => attempt(async () => (channels = await get('/channels')));
  load();
  const kinds: Record<string, string> = { discord: 'Discord', slack: 'Slack', telegram: 'Telegram', email: 'Email', webhook: 'Webhook' };
  const events: [string, string][] = [['deploy_failed', 'A deployment failed'], ['deployed', 'A deployment worked'], ['down', 'An app or database is down, or back again'], ['backup', 'A backup failed'], ['server', 'The server needs attention: disk, memory, certificates, upgrades']];
  const usual = ['deploy_failed', 'down', 'backup', 'server'];
  const empty = { kind: 'discord', name: '', url: '', secret: '', to: '', from: '', smtp: '', username: '' };
  let form = $state({ ...empty });
  let on = $state<string[]>([]);
  let add: Dialog;
  let change: Dialog;
  let chosen = $state<Channel>();
</script>

{#snippet choose()}
  <fieldset class="flex flex-col gap-2"><legend class="mb-1.5 font-medium">Tell me when</legend>
    {#each events as [v, text] (v)}<label class="flex items-start gap-2.5"><input class="mt-0.5" type="checkbox" value={v} bind:group={on} /> {text}</label>{/each}
  </fieldset>
{/snippet}

<Page title="Notifications" sub="Hosty writes to you when something needs attention.">
  {#snippet actions()}<button class="btn btn-main" onclick={() => { form = { ...empty }; on = [...usual]; add.open(); }}>Add channel</button>{/snippet}
  <Frame title="Channels" flush>
    <ul class="rows">
      {#each channels ?? [] as c (c.id)}
        <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
          <div class="min-w-0"><p class="font-medium">{c.name}</p><p class="text-[0.8125rem] text-dim">{kinds[c.kind]} · {c.events.length} of {events.length} events</p></div>
          <div class="flex flex-wrap gap-2">
            <button class="btn" onclick={() => attempt(() => api('POST', `/channels/${c.id}`), 'Test message sent')}>Send test</button>
            <button class="btn" onclick={() => { chosen = c; on = [...c.events]; change.open(); }}>Events</button>
            <button class="btn" onclick={() => attempt(async () => { await api('DELETE', `/channels/${c.id}`); await load(); }, 'Removed')}>Remove</button>
          </div>
        </li>
      {:else}<li class="px-4 py-3.5 text-dim">{channels ? 'No channels. Add one to hear about failed deployments and outages.' : 'Loading'}</li>{/each}
    </ul>
  </Frame>
</Page>

<Dialog bind:this={add} title="Add channel" action="Test and add" onsubmit={async () => { await api('POST', '/channels', { ...form, events: on }); await load(); }}>
  <div class="field"><label for="ck">Service</label><select class="input" id="ck" bind:value={form.kind}>{#each Object.entries(kinds) as [v, name] (v)}<option value={v}>{name}</option>{/each}</select></div>
  <div class="field"><label for="cn">Name</label><input class="input" id="cn" required maxlength="60" placeholder="My alerts" bind:value={form.name} /></div>
  {#if form.kind === 'telegram'}
    <div class="field"><label for="cs">Bot token</label><input class="input font-mono" id="cs" type="password" required autocomplete="off" bind:value={form.secret} /><p class="hint">BotFather gives you one when you create a bot.</p></div>
    <div class="field"><label for="ct">Chat id</label><input class="input font-mono" id="ct" required autocomplete="off" bind:value={form.to} /></div>
  {:else if form.kind === 'email'}
    <div class="field"><label for="cm">Mail server</label><input class="input" id="cm" required placeholder="smtp.example.com:587" autocapitalize="none" spellcheck="false" bind:value={form.smtp} /></div>
    <div class="grid gap-4 sm:grid-cols-2">
      <div class="field"><label for="cu">Username</label><input class="input" id="cu" autocomplete="off" autocapitalize="none" bind:value={form.username} /></div>
      <div class="field"><label for="cp">Password</label><input class="input" id="cp" type="password" autocomplete="off" bind:value={form.secret} /></div>
    </div>
    <div class="field"><label for="cf">From</label><input class="input" id="cf" type="email" required bind:value={form.from} /></div>
    <div class="field"><label for="co">To</label><input class="input" id="co" type="email" required bind:value={form.to} /></div>
  {:else}
    <div class="field"><label for="cw">Webhook address</label><input class="input" id="cw" type="url" required autocomplete="off" spellcheck="false" bind:value={form.url} />
      {#if form.kind === 'webhook'}<p class="hint">Receives a POST request with the event, title and text as JSON.</p>{/if}</div>
  {/if}
  {@render choose()}
</Dialog>
<Dialog bind:this={change} title="Events for {chosen?.name}" action="Save" onsubmit={async () => { await api('PUT', `/channels/${chosen?.id}`, { events: on }); await load(); }}>{@render choose()}</Dialog>
