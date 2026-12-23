<script lang="ts">
  import { untrack } from 'svelte';
  import MultiSelect from './MultiSelect.svelte';
  import Select from './Select.svelte';
  import { api, get, type Channel, type Overview, type Project } from './api';
  import Dialog from './Dialog.svelte';
  import { count } from './format';
  import Frame from './Frame.svelte';
  import { attempt, shared } from './state.svelte';

  /** Who hears about what. With `project`, only the channels that hear about it. */
  let { project = '', add = '' }: { project?: string; /** A kind of channel to add right away. */ add?: string } = $props();
  let channels = $state<Channel[]>();
  let projects = $state<Project[]>([]);
  const load = () => attempt(async () => { [channels, { projects }] = await Promise.all([get<Channel[]>('/channels'), get<Overview>('/overview')]); });
  load();
  const shown = $derived(channels?.filter((c) => !project || !c.projects || c.projects.includes(project)));

  const kinds: Record<string, string> = { discord: 'Discord', slack: 'Slack', telegram: 'Telegram', email: 'Email', webhook: 'Webhook' };
  /** The last ones are about the server, so a project's channel never gets them. */
  const events: [id: string, text: string, server?: boolean][] = [
    ['deploy_started', 'A deployment starts or is canceled'],
    ['deployed', 'A deployment worked'],
    ['deploy_failed', 'A deployment failed'],
    ['down', 'An app or database is down, or back again'],
    ['certificate', 'A certificate cannot be renewed'],
    ['cron', 'A cron job fails, or works again'],
    ['backup', 'A backup failed'],
    ['backup_done', 'A backup was made'],
    ['disk', 'An app or database uses more disk space than you allowed'],
    ['server', 'The server needs attention: disk, memory, failed upgrades', true],
    ['security', 'Somebody may be breaking in: new addresses, guessed passwords, new SSH keys', true],
    ['news', 'The server restarted, hosty was upgraded, or a new version is out', true],
  ];
  const usual = ['deployed', 'deploy_failed', 'down', 'certificate', 'backup', 'disk', 'server', 'security', 'news'];
  /** Mail services with their server. `user`: the name is the same for everybody. */
  const mail: { name: string; smtp: string; user?: string; hint: string }[] = [
    { name: 'Other', smtp: '', hint: 'Your mail provider lists its server under SMTP or outgoing mail.' },
    { name: 'Gmail', smtp: 'smtp.gmail.com:465', hint: 'Needs an app password, not your usual one. You make it in your Google account under Security, with two-step verification on.' },
    { name: 'iCloud', smtp: 'smtp.mail.me.com:587', hint: 'Needs an app-specific password from account.apple.com.' },
    { name: 'Fastmail', smtp: 'smtp.fastmail.com:465', hint: 'Needs an app password from the Fastmail settings.' },
    { name: 'Brevo', smtp: 'smtp-relay.brevo.com:587', hint: 'Use the login and the SMTP key that Brevo shows under SMTP. It has to know the sender address.' },
    { name: 'Resend', smtp: 'smtp.resend.com:465', user: 'resend', hint: 'The password is an API key. The sender has to use a domain that you added at Resend.' },
  ];
  let service = $state('0');
  function pick(i: string) {
    service = i;
    const m = mail[Number(i)];
    form.smtp = m.smtp;
    form.username = m.user ?? '';
  }
  const empty = { kind: 'discord', name: '', url: '', secret: '', to: '', from: '', smtp: '', username: '' };
  let form = $state({ ...empty });
  let on = $state<string[]>([]);
  let limited = $state(false);
  let only = $state<string[]>([]);
  let edit: Dialog;
  let drop: Dialog;
  let chosen = $state<Channel>();
  const offered = $derived(events.filter((e) => !limited || !e[2]));

  function open(c?: Channel) {
    chosen = c;
    form = { ...empty, name: c?.name ?? '' };
    on = [...(c?.events ?? usual)];
    limited = c ? !!c.projects : !!project;
    only = c ? [...(c.projects ?? [])] : project ? [project] : [];
    service = '0';
    edit.open();
  }
  $effect(() => {
    if (!kinds[add]) return;
    untrack(() => {
      open();
      form = { ...form, kind: add, name: kinds[add], to: add === 'email' ? (shared.user?.email ?? '') : '' };
    });
  });
  async function save() {
    const scope = { events: on.filter((e) => offered.some((o) => o[0] === e)), projects: limited ? only : null };
    if (limited && !only.length) throw new Error('Choose at least one project.');
    if (!scope.events.length) throw new Error('Choose at least one event.');
    await (chosen ? api('PUT', `/channels/${chosen.id}`, { name: form.name, ...scope }) : api('POST', '/channels', { ...form, ...scope }));
    await load();
  }
  const about = (c: Channel) => (c.projects ? projects.filter((p) => c.projects?.includes(p.id)).map((p) => p.name).join(', ') || 'No project' : 'All projects and the server');
</script>

<Frame title={project ? 'Notifications' : 'Channels'} sub={project ? 'Who hears about this project.' : ''} main={!project} flush>
  {#snippet actions()}<button class="btn" onclick={() => open()}>Add channel</button>{/snippet}
  <ul class="rows">
    {#each shown ?? [] as c (c.id)}
      <li class="flex flex-wrap items-center justify-between gap-3 px-4 py-3.5">
        <div class="min-w-0"><p class="font-medium wrap-anywhere">{c.name}</p><p class="text-[0.8125rem] wrap-anywhere text-dim">{kinds[c.kind]} · {about(c)} · {count(c.events.length, 'event')}</p></div>
        <div class="flex flex-wrap gap-2">
          <button class="btn" onclick={() => attempt(() => api('POST', `/channels/${c.id}`), 'Test message sent')}>Send test</button>
          <button class="btn" onclick={() => open(c)}>Edit</button>
          <button class="btn" onclick={() => { chosen = c; drop.open(); }}>Remove</button>
        </div>
      </li>
    {:else}<li class="px-4 py-3.5 text-dim">{channels ? 'No channels. Add a Discord webhook, or another one, to hear about deployments and outages.' : 'Loading'}</li>{/each}
  </ul>
</Frame>

<Dialog bind:this={edit} title={chosen ? `Edit ${chosen.name}` : 'Add channel'} action={chosen ? 'Save' : 'Test and add'} onsubmit={save}>
  {#if !chosen}<div class="field"><label for="ck">Service</label><Select id="ck" options={Object.entries(kinds).map(([value, label]) => ({ value, label }))} bind:value={form.kind} /></div>{/if}
  <div class="field"><label for="cn">Name</label><input class="input" id="cn" required maxlength="60" placeholder={form.kind === 'discord' ? '#deployments' : 'My alerts'} bind:value={form.name} /></div>
  {#if chosen}<!-- The address stays as it is: it is a secret and is never shown again. -->
  {:else if form.kind === 'telegram'}
    <div class="field"><label for="cs">Bot token</label><input class="input font-mono" id="cs" type="password" required autocomplete="off" bind:value={form.secret} /><p class="hint">BotFather gives you one when you create a bot.</p></div>
    <div class="field"><label for="ct">Chat id</label><input class="input font-mono" id="ct" required autocomplete="off" bind:value={form.to} /></div>
  {:else if form.kind === 'email'}
    <div class="field"><label for="cv">Mail service</label><Select id="cv" options={mail.map((m, i) => ({ value: String(i), label: m.name }))} bind:value={() => service, pick} /><p class="hint">{mail[Number(service)].hint}</p></div>
    <div class="field"><label for="cm">Mail server</label><input class="input" id="cm" required placeholder="smtp.example.com:587" autocapitalize="none" spellcheck="false" bind:value={form.smtp} /></div>
    <div class="grid gap-4 sm:grid-cols-2">
      <div class="field"><label for="cu">Username</label><input class="input" id="cu" autocomplete="off" autocapitalize="none" bind:value={form.username} /></div>
      <div class="field"><label for="cp">Password</label><input class="input" id="cp" type="password" autocomplete="off" bind:value={form.secret} /></div>
    </div>
    <div class="field"><label for="cf">From</label><input class="input" id="cf" type="email" required onfocus={() => { if (!form.from && form.username.includes('@')) form.from = form.username; }} bind:value={form.from} /></div>
    <div class="field"><label for="co">To</label><input class="input" id="co" type="email" required bind:value={form.to} /></div>
  {:else}
    <div class="field"><label for="cw">Webhook address</label><input class="input" id="cw" type="url" required autocomplete="off" spellcheck="false" placeholder={form.kind === 'discord' ? 'https://discord.com/api/webhooks/...' : ''} bind:value={form.url} />
      {#if form.kind === 'discord'}<p class="hint">In Discord, open the settings of the channel, then Integrations, then Webhooks. Create one and copy its URL.</p>
      {:else if form.kind === 'webhook'}<p class="hint">Receives a POST request with the event, project, title and text as JSON.</p>{/if}</div>
  {/if}
  <fieldset class="flex flex-col gap-2"><legend class="mb-1.5 font-medium">About</legend>
    <label class="flex items-center gap-2.5"><input type="radio" value={false} bind:group={limited} /> All projects and the server</label>
    <label class="flex items-center gap-2.5"><input type="radio" value={true} bind:group={limited} /> Only these projects</label>
    {#if limited}<MultiSelect label="Projects" required placeholder="Choose projects" options={projects.map((p) => ({ value: p.id, label: p.name }))} bind:value={only} />{/if}
  </fieldset>
  <div class="field"><label for="ce">Tell me when</label><MultiSelect id="ce" required placeholder="Choose events" options={offered.map(([value, label]) => ({ value, label }))} bind:value={on} /></div>
</Dialog>
<Dialog bind:this={drop} bad title="Remove {chosen?.name}?" action="Remove channel" onsubmit={async () => { await api('DELETE', `/channels/${chosen?.id}`); await load(); }}>
  <p>Hosty forgets the address and stops writing to it.</p>
</Dialog>
